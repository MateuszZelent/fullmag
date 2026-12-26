use super::eigen_digest::{is_sha256_digest, shared_domain_content_digest};
use super::eigen_equilibrium_contract::{
    validate_certified_equilibrium_fields, AcceptedFemRelaxStageHandoff, LoadedEquilibriumArtifact,
};
use super::eigen_math::{cross, vector_norm};
use super::eigen_policy::resolved_demag_realization;
use super::eigen_reduction::validate_tangent_frame_transport_support;
use super::eigen_shared_domain::max_vector_field_difference;
use super::eigen_shared_domain_geometry::{
    shared_domain_modal_outer_boundary_for_k, shared_domain_robin_beta_m,
};
use super::eigen_types::AcceptedEquilibriumCriterion;
use crate::types::ExecutedRun;
use crate::types::RunError;
use crate::types::FEM_LINEARIZATION_FIELD_ABSOLUTE_TOLERANCE_A_PER_M;
use crate::types::FEM_LINEARIZATION_FIELD_RELATIVE_TOLERANCE;
use fullmag_engine::fem::FemLlgProblem;
use fullmag_engine::fem::MeshTopology;
use fullmag_engine::EffectiveFieldObservables;
use fullmag_engine::EffectiveFieldTerms;
use fullmag_engine::LlgConfig;
use fullmag_engine::MaterialParameters;
use fullmag_engine::TimeIntegrator;
use fullmag_engine::Vector3;
use fullmag_engine::{CubicAnisotropyConfig, UniaxialAnisotropyConfig};

// The reference and native FEM exchange operators compute the same weak
// stiffness action, but assemble and sum it through different sparse paths.
// For uniform magnetization the exact exchange field is zero; cancellation
// residue can become visible after nodal mass projection.  Use the existing
// linearization certificate floor only while both compared exchange fields
// are at that near-zero scale.  Resolved physical fields retain the stricter
// reference-check floor and its relative term.
const FIELD_HANDOFF_ABS_TOL_A_PER_M: f64 = 1.0e-7;
const FIELD_HANDOFF_REL_TOL: f64 = 1.0e-12;

pub(super) fn max_vector_field_difference_on_magnetic_nodes(
    left: &[Vector3],
    right: &[Vector3],
    magnetic_node_volumes: &[f64],
) -> Option<f64> {
    if left.len() != right.len()
        || left.len() != magnetic_node_volumes.len()
        || left
            .iter()
            .chain(right)
            .flatten()
            .any(|value| !value.is_finite())
        || magnetic_node_volumes
            .iter()
            .any(|volume| !volume.is_finite() || *volume < 0.0)
    {
        return None;
    }
    // Field extensions into air-only nodes are representation conventions,
    // not magnetic degrees of freedom. Validate every input value above,
    // then compare fields on the magnetic mass support only.
    let difference = left
        .iter()
        .zip(right)
        .zip(magnetic_node_volumes)
        .filter(|(_, volume)| **volume > 0.0)
        .map(|((left, right), _)| {
            (0..3)
                .map(|axis| (left[axis] - right[axis]).abs())
                .fold(0.0, f64::max)
        })
        .reduce(f64::max)?;
    difference.is_finite().then_some(difference)
}

fn max_vector_field_amplitude(left: &[Vector3], right: &[Vector3]) -> Option<f64> {
    if left.len() != right.len() {
        return None;
    }
    Some(
        left.iter()
            .chain(right)
            .flat_map(|field| field.iter().copied())
            .map(f64::abs)
            .fold(0.0, f64::max),
    )
}

fn max_vector_field_amplitude_on_magnetic_nodes(
    left: &[Vector3],
    right: &[Vector3],
    magnetic_node_volumes: &[f64],
) -> Option<f64> {
    if left.len() != right.len() || left.len() != magnetic_node_volumes.len() {
        return None;
    }
    Some(
        left.iter()
            .zip(right)
            .zip(magnetic_node_volumes)
            .filter(|(_, volume)| **volume > 0.0)
            .flat_map(|((left, right), _)| left.iter().chain(right).copied())
            .map(f64::abs)
            .fold(0.0, f64::max),
    )
}

fn field_handoff_tolerance(scale_a_per_m: f64) -> Option<f64> {
    if !scale_a_per_m.is_finite() {
        return None;
    }
    Some(FIELD_HANDOFF_ABS_TOL_A_PER_M + FIELD_HANDOFF_REL_TOL * scale_a_per_m.max(1.0))
}

fn exchange_field_handoff_tolerance(scale_a_per_m: f64) -> Option<f64> {
    if !scale_a_per_m.is_finite() || scale_a_per_m < 0.0 {
        return None;
    }
    let absolute_tolerance = if scale_a_per_m <= FEM_LINEARIZATION_FIELD_ABSOLUTE_TOLERANCE_A_PER_M {
        FEM_LINEARIZATION_FIELD_ABSOLUTE_TOLERANCE_A_PER_M
    } else {
        FIELD_HANDOFF_ABS_TOL_A_PER_M
    };
    Some(absolute_tolerance + FIELD_HANDOFF_REL_TOL * scale_a_per_m.max(1.0))
}

/// Computes the infinity norm `||(2 A_ex / (mu0 Ms)) M^{-1} |K_ex|||_inf` [A/m]
/// over magnetic nodes to bound floating-point cancellation when summing
/// `K_ex * m` through different sparse assembly/FMA orders (e.g. CUDA CSR vs
/// Rust reference) on thin-film tetrahedral meshes (`1/h_z^2` stiffness scale).
fn max_exchange_operator_row_scale_a_per_m(
    topology: &MeshTopology,
    a_ex: f64,
    ms: f64,
) -> f64 {
    if !a_ex.is_finite() || a_ex <= 0.0 || !ms.is_finite() || ms <= 0.0 {
        return 0.0;
    }
    let mu0 = 4.0e-7 * std::f64::consts::PI;
    let prefactor = 2.0 * a_ex / (mu0 * ms);
    let csr = &topology.magnetic_stiffness_csr;
    let mut max_row = 0.0_f64;
    for (row, &vol) in topology.magnetic_node_volumes.iter().enumerate() {
        if !vol.is_finite() || vol <= 0.0 || row + 1 >= csr.row_ptr.len() {
            continue;
        }
        let start = csr.row_ptr[row];
        let end = csr.row_ptr[row + 1].min(csr.values.len());
        if start > end {
            continue;
        }
        let row_l1: f64 = csr.values[start..end].iter().map(|v| v.abs()).sum();
        let row_scale = prefactor * (row_l1 / vol);
        if row_scale.is_finite() {
            max_row = max_row.max(row_scale);
        }
    }
    max_row
}

fn exchange_field_handoff_tolerance_with_operator_scale(
    scale_a_per_m: f64,
    operator_scale_a_per_m: f64,
) -> Option<f64> {
    let base = exchange_field_handoff_tolerance(scale_a_per_m)?;
    if !operator_scale_a_per_m.is_finite() || operator_scale_a_per_m < 0.0 {
        return None;
    }
    let stiffness_roundoff = 64.0 * f64::EPSILON * operator_scale_a_per_m;
    let certified_cap = FEM_LINEARIZATION_FIELD_ABSOLUTE_TOLERANCE_A_PER_M
        + FEM_LINEARIZATION_FIELD_RELATIVE_TOLERANCE * scale_a_per_m.max(1.0);
    Some(base.max(stiffness_roundoff.min(certified_cap)))
}
use fullmag_ir::EquilibriumSourceIR;
use fullmag_ir::FemEigenPlanIR;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

const MATERIALIZED_EQUILIBRIUM_CACHE_CAPACITY: usize = 4;

/// Immutable k-independent equilibrium state shared across all k-points of a
/// multi-k Floquet sweep.
pub(super) struct MaterializedEquilibrium {
    pub(super) problem: FemLlgProblem,
    pub(super) equilibrium: Vec<Vector3>,
    pub(super) relaxation_steps: u64,
    pub(super) observables: EffectiveFieldObservables,
    pub(super) source_artifact: Option<LoadedEquilibriumArtifact>,
}

static MATERIALIZED_EQUILIBRIUM_CACHE: LazyLock<
    Mutex<VecDeque<(String, Arc<MaterializedEquilibrium>)>>,
> = LazyLock::new(|| Mutex::new(VecDeque::with_capacity(MATERIALIZED_EQUILIBRIUM_CACHE_CAPACITY)));

static EQUILIBRIUM_MATERIALIZATION_EVAL_COUNT: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
pub(super) fn reset_materialized_equilibrium_cache_for_tests() {
    let mut cache = MATERIALIZED_EQUILIBRIUM_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.clear();
    EQUILIBRIUM_MATERIALIZATION_EVAL_COUNT.store(0, Ordering::SeqCst);
}

#[cfg(test)]
pub(super) fn materialized_equilibrium_eval_count_for_tests() -> u64 {
    EQUILIBRIUM_MATERIALIZATION_EVAL_COUNT.load(Ordering::SeqCst)
}

fn update_digest_f64(digest: &mut Sha256, value: f64) {
    let normalized = if value == 0.0 { 0.0 } else { value };
    digest.update(normalized.to_bits().to_le_bytes());
}

fn update_digest_vec3_slice(digest: &mut Sha256, slice: &[Vector3]) {
    digest.update((slice.len() as u64).to_le_bytes());
    for vec in slice {
        update_digest_f64(digest, vec[0]);
        update_digest_f64(digest, vec[1]);
        update_digest_f64(digest, vec[2]);
    }
}

/// Canonical SHA-256 fingerprint of all k-independent inputs to
/// `materialize_equilibrium`. Explicitly excludes `k_sampling`, `count`,
/// `target`, and solver controls so every k-point in a multi-k Floquet sweep
/// resolves the exact same key and reuses the immutable equilibrium state.
fn materialized_equilibrium_cache_key(
    plan: &FemEigenPlanIR,
    initial_magnetization: &[Vector3],
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
) -> Option<String> {
    let mut digest = Sha256::new();
    digest.update(b"fem_materialized_equilibrium_v1\0");

    // 1. Mesh geometry + topology (exact coordinates, markers, periodic pairs).
    if let Ok(mesh_fp) = plan.mesh.mixed_topology_fingerprint_v3() {
        digest.update(b"mesh_fp:");
        digest.update(mesh_fp.as_bytes());
        digest.update(b"\0");
    } else if let Ok(mesh_json) = serde_json::to_vec(&plan.mesh) {
        digest.update(b"mesh_json:");
        digest.update(&mesh_json);
        digest.update(b"\0");
    } else {
        return None;
    }
    update_digest_vec3_slice(&mut digest, &plan.mesh.nodes);
    digest.update((plan.mesh.element_markers.len() as u64).to_le_bytes());
    for marker in &plan.mesh.element_markers {
        digest.update(marker.to_le_bytes());
    }
    digest.update((plan.mesh.boundary_markers.len() as u64).to_le_bytes());
    for marker in &plan.mesh.boundary_markers {
        digest.update(marker.to_le_bytes());
    }
    digest.update((plan.mesh.periodic_node_pairs.len() as u64).to_le_bytes());
    if let Ok(pairs_json) = serde_json::to_vec(&plan.mesh.periodic_node_pairs) {
        digest.update(&pairs_json);
    }

    // 2. Material & k-independent physics terms.
    let material_json = serde_json::to_vec(&plan.material).ok()?;
    digest.update(b"mat:");
    digest.update(&material_json);
    digest.update(b"\0");
    update_digest_f64(&mut digest, plan.gyromagnetic_ratio);
    digest.update([plan.enable_exchange as u8, plan.enable_demag as u8]);
    match plan.external_field {
        Some(field) => {
            digest.update([1u8]);
            update_digest_f64(&mut digest, field[0]);
            update_digest_f64(&mut digest, field[1]);
            update_digest_f64(&mut digest, field[2]);
        }
        None => digest.update([0u8]),
    }
    match plan.dmi_interface_normal {
        Some(normal) => {
            digest.update([1u8]);
            update_digest_f64(&mut digest, normal[0]);
            update_digest_f64(&mut digest, normal[1]);
            update_digest_f64(&mut digest, normal[2]);
        }
        None => digest.update([0u8]),
    }
    match plan.interfacial_dmi {
        Some(d) => {
            digest.update([1u8]);
            update_digest_f64(&mut digest, d);
        }
        None => digest.update([0u8]),
    }
    match plan.bulk_dmi {
        Some(d) => {
            digest.update([1u8]);
            update_digest_f64(&mut digest, d);
        }
        None => digest.update([0u8]),
    }
    if let Ok(exchange_bc_json) = serde_json::to_vec(&plan.exchange_bc) {
        digest.update(b"exchange_bc:");
        digest.update(&exchange_bc_json);
        digest.update(b"\0");
    } else {
        return None;
    }
    if let Ok(demag_json) = serde_json::to_vec(&(
        resolved_demag_realization(plan),
        &plan.air_box_config,
        &plan.magnetostatic_bc,
        super::eigen_policy::open_airbox_k0_modal_requested(plan),
        &plan.operator.kind,
        &plan.spin_wave_bc,
    )) {
        digest.update(b"demag_bc:");
        digest.update(&demag_json);
        digest.update(b"\0");
    } else {
        return None;
    }
    if let Ok(mtj_json) = serde_json::to_vec(&plan.mtj_interfaces) {
        digest.update(b"mtj_interfaces:");
        digest.update(&mtj_json);
        digest.update(b"\0");
    } else {
        return None;
    }

    // 3. Equilibrium source (including live file content digest for artifacts).
    match &plan.equilibrium {
        EquilibriumSourceIR::Artifact { path } => {
            digest.update(b"eq_artifact:");
            digest.update(path.as_bytes());
            digest.update(b"\0");
            let raw_bytes = std::fs::read(path).ok()?;
            let mut file_digest = Sha256::new();
            file_digest.update(&raw_bytes);
            digest.update(file_digest.finalize());
        }
        other => {
            let other_json = serde_json::to_vec(other).ok()?;
            digest.update(b"eq_other:");
            digest.update(&other_json);
            digest.update(b"\0");
        }
    }
    update_digest_vec3_slice(&mut digest, initial_magnetization);

    // 4. Optional relax-stage handoff certificate & fields.
    match source_relax_handoff {
        Some(handoff) => {
            digest.update([1u8]);
            digest.update(handoff.content_sha256.as_bytes());
            digest.update(b"\0");
            digest.update(handoff.equilibrium_content_sha256.as_bytes());
            digest.update(b"\0");
            update_digest_vec3_slice(&mut digest, &handoff.certified_fields.h_ex_a_per_m);
            update_digest_vec3_slice(&mut digest, &handoff.certified_fields.h_demag_a_per_m);
            update_digest_vec3_slice(&mut digest, &handoff.certified_fields.h_ext_a_per_m);
            update_digest_vec3_slice(&mut digest, &handoff.certified_fields.h_eff_a_per_m);
            for optional_field in [
                &handoff.certified_fields.h_anisotropy_a_per_m,
                &handoff.certified_fields.h_cubic_anisotropy_a_per_m,
                &handoff.certified_fields.h_dmi_a_per_m,
                &handoff.certified_fields.h_bulk_dmi_a_per_m,
            ] {
                if let Some(field) = optional_field {
                    digest.update([1u8]);
                    update_digest_vec3_slice(&mut digest, field);
                } else {
                    digest.update([0u8]);
                }
            }
            if let Some(h_mtj) = &handoff.certified_fields.h_mtj_a_per_m {
                digest.update([1u8]);
                update_digest_vec3_slice(&mut digest, h_mtj);
            } else {
                digest.update([0u8]);
            }
        }
        None => digest.update([0u8]),
    }

    Some(format!("sha256:{:x}", digest.finalize()))
}

pub(super) fn prepare_single_k_stage_continuation(
    plan: &FemEigenPlanIR,
    handoff: &AcceptedFemRelaxStageHandoff,
) -> Result<FemEigenPlanIR, RunError> {
    handoff.validate_target_plan(plan)?;
    let mut prepared = plan.clone();
    prepared.equilibrium = EquilibriumSourceIR::Provided;
    prepared.equilibrium_magnetization = handoff.equilibrium_magnetization.clone();
    handoff.validate_provided_continuation_plan(&prepared)?;
    Ok(prepared)
}

pub(super) fn bind_stage_continuation_artifacts(
    run: &mut ExecutedRun,
    plan: &FemEigenPlanIR,
    handoff: &AcceptedFemRelaxStageHandoff,
) -> Result<(), RunError> {
    if run.initial_magnetization != handoff.equilibrium_magnetization
        || run.result.final_magnetization != handoff.equilibrium_magnetization
    {
        return Err(RunError {
            message: "relax_stage_handoff_consumed_equilibrium_mismatch".to_string(),
        });
    }
    let equilibrium_source = serde_json::json!({
        "kind": "relaxed_initial_state",
        "handoff": "stage_continuation",
        "content_sha256": handoff.content_sha256,
        "equilibrium_content_sha256": handoff.equilibrium_content_sha256,
    });
    let modal_source_mesh_topology =
        plan.mesh
            .mixed_topology_fingerprint_v3()
            .map_err(|error| RunError {
                message: format!("modal source mesh identity is invalid: {error}"),
            })?;
    let handoff_source_mesh_topology = handoff.source_mesh_topology_sha256.clone();
    let mut bound_summary = false;
    for artifact in &mut run.auxiliary_artifacts {
        let is_summary = artifact.relative_path == "eigen/metadata/eigen_summary.json";
        let is_spectrum = artifact.relative_path == "eigen/spectrum.json";
        let is_spectrum_bundle = matches!(
            artifact.relative_path.as_str(),
            "eigen/spectrum.v2.json" | "eigen/spectrum.v3.json"
        );
        let is_solver_diagnostics = artifact.relative_path == "eigen/diagnostics/solver.v1.json";
        let is_source = artifact.relative_path == "eigen/metadata/equilibrium_source.json";
        let is_mode = artifact.relative_path.starts_with("eigen/modes/")
            && artifact.relative_path.ends_with(".json");
        if !(is_summary
            || is_spectrum
            || is_spectrum_bundle
            || is_solver_diagnostics
            || is_source
            || is_mode)
        {
            continue;
        }
        let mut value: serde_json::Value =
            serde_json::from_slice(&artifact.bytes).map_err(|error| RunError {
                message: format!(
                    "relax_stage_handoff_invalid_json_artifact '{}': {error}",
                    artifact.relative_path
                ),
            })?;
        let relaxation_steps = value
            .get("relaxation_steps")
            .and_then(serde_json::Value::as_u64);
        if is_source {
            value = equilibrium_source.clone();
        } else if let Some(object) = value.as_object_mut() {
            if is_summary || is_spectrum {
                if relaxation_steps != Some(0) {
                    return Err(RunError {
                        message: "relax_stage_handoff_second_relaxation_detected".to_string(),
                    });
                }
                object.insert("equilibrium_source".to_string(), equilibrium_source.clone());
                let diagnostics = object
                    .entry("solver_diagnostics")
                    .or_insert_with(|| serde_json::json!({}));
                let diagnostics = diagnostics.as_object_mut().ok_or_else(|| RunError {
                    message: "relax_stage_handoff_solver_diagnostics_not_object".to_string(),
                })?;
                diagnostics.insert(
                    "relax_to_eigen_handoff_sha256".to_string(),
                    serde_json::json!(handoff.content_sha256),
                );
                diagnostics.insert(
                    "relax_to_eigen_source_mesh_topology_sha256".to_string(),
                    serde_json::json!(handoff_source_mesh_topology.clone()),
                );
                diagnostics.insert(
                    "source_mesh_topology_sha256".to_string(),
                    serde_json::json!(modal_source_mesh_topology.clone()),
                );
                diagnostics.insert(
                    "relax_to_eigen_handoff".to_string(),
                    handoff.provenance_json(),
                );
                if let Some(modes) = object
                    .get_mut("modes")
                    .and_then(serde_json::Value::as_array_mut)
                {
                    for mode in modes {
                        if let Some(mode) = mode.as_object_mut() {
                            mode.insert(
                                "relax_to_eigen_handoff_sha256".to_string(),
                                serde_json::json!(handoff.content_sha256),
                            );
                            mode.insert(
                                "relax_to_eigen_source_mesh_topology_sha256".to_string(),
                                serde_json::json!(handoff_source_mesh_topology.clone()),
                            );
                            mode.insert(
                                "source_mesh_topology_sha256".to_string(),
                                serde_json::json!(modal_source_mesh_topology.clone()),
                            );
                        }
                    }
                }
                bound_summary |= is_summary;
            } else if is_mode {
                object.insert(
                    "relax_to_eigen_handoff_sha256".to_string(),
                    serde_json::json!(handoff.content_sha256),
                );
                object.insert(
                    "equilibrium_content_sha256".to_string(),
                    serde_json::json!(handoff.equilibrium_content_sha256),
                );
                object.insert(
                    "relax_to_eigen_source_mesh_topology_sha256".to_string(),
                    serde_json::json!(handoff_source_mesh_topology.clone()),
                );
                object.insert(
                    "source_mesh_topology_sha256".to_string(),
                    serde_json::json!(modal_source_mesh_topology.clone()),
                );
            } else if is_solver_diagnostics {
                object.insert(
                    "relax_to_eigen_handoff_sha256".to_string(),
                    serde_json::json!(handoff.content_sha256),
                );
                object.insert(
                    "relax_to_eigen_source_mesh_topology_sha256".to_string(),
                    serde_json::json!(handoff_source_mesh_topology.clone()),
                );
                object.insert(
                    "source_mesh_topology_sha256".to_string(),
                    serde_json::json!(modal_source_mesh_topology.clone()),
                );
                if let Some(samples) = object
                    .get_mut("sample_solver_diagnostics")
                    .and_then(serde_json::Value::as_array_mut)
                {
                    for sample in samples {
                        if let Some(diagnostics) = sample
                            .get_mut("diagnostics")
                            .and_then(serde_json::Value::as_object_mut)
                        {
                            diagnostics.insert(
                                "relax_to_eigen_handoff_sha256".to_string(),
                                serde_json::json!(handoff.content_sha256),
                            );
                            diagnostics.insert(
                                "relax_to_eigen_source_mesh_topology_sha256".to_string(),
                                serde_json::json!(handoff_source_mesh_topology.clone()),
                            );
                            diagnostics.insert(
                                "source_mesh_topology_sha256".to_string(),
                                serde_json::json!(modal_source_mesh_topology.clone()),
                            );
                        }
                    }
                }
            } else if is_spectrum_bundle {
                if let Some(samples) = object
                    .get_mut("samples")
                    .and_then(serde_json::Value::as_array_mut)
                {
                    for sample in samples {
                        let Some(modes) = sample
                            .get_mut("modes")
                            .and_then(serde_json::Value::as_array_mut)
                        else {
                            continue;
                        };
                        for mode in modes {
                            if let Some(mode) = mode.as_object_mut() {
                                mode.insert(
                                    "relax_to_eigen_handoff_sha256".to_string(),
                                    serde_json::json!(handoff.content_sha256),
                                );
                                mode.insert(
                                    "relax_to_eigen_source_mesh_topology_sha256".to_string(),
                                    serde_json::json!(handoff_source_mesh_topology.clone()),
                                );
                                mode.insert(
                                    "source_mesh_topology_sha256".to_string(),
                                    serde_json::json!(modal_source_mesh_topology.clone()),
                                );
                            }
                        }
                    }
                }
            }
        }
        artifact.bytes = serde_json::to_vec_pretty(&value).map_err(|error| RunError {
            message: format!(
                "relax_stage_handoff_artifact_serialization_failed '{}': {error}",
                artifact.relative_path
            ),
        })?;
    }
    if !bound_summary {
        return Err(RunError {
            message: "relax_stage_handoff_missing_eigen_summary".to_string(),
        });
    }
    let has_published_linearization_state = run.auxiliary_artifacts.iter().any(|artifact| {
        matches!(
            artifact.relative_path.as_str(),
            "eigen/metadata/linearization_state.v6.json"
                | "eigen/metadata/linearization_state.v7.json"
        ) && !artifact.bytes.is_empty()
    });
    if handoff.verified_replay().is_some() && has_published_linearization_state {
        let identity_prefix = run.auxiliary_artifacts.iter().find_map(|artifact| {
            artifact
                .relative_path
                .strip_suffix("linearization_identity.v2.json")
                .filter(|prefix| prefix.starts_with("eigen/metadata/sample_") && !artifact.bytes.is_empty())
                .map(str::to_string)
        });
        let Some(identity_prefix) = identity_prefix else {
            return Err(RunError {
                message:
                    "relax_stage_handoff_verified_replay_sidecars_missing_after_modal_publication"
                        .to_string(),
            });
        };
        let has_triplet = [
            [
                "accepted_fem_equilibrium_fields.v1.json",
                "accepted_fem_equilibrium_fields.v2.json",
                "accepted_fem_equilibrium_fields.v3.json",
            ],
            [
                "certified_fem_equilibrium_fields.v1.json",
                "certified_fem_equilibrium_fields.v2.json",
                "certified_fem_equilibrium_fields.v3.json",
            ],
            [
                "recomputed_fem_linearization_certificate.v1.json",
                "recomputed_fem_linearization_certificate.v2.json",
                "recomputed_fem_linearization_certificate.v3.json",
            ],
        ]
        .into_iter()
        .all(|family| {
            family.into_iter().any(|filename| {
                let path = format!("{identity_prefix}{filename}");
                run.auxiliary_artifacts
                    .iter()
                    .any(|artifact| artifact.relative_path == path && !artifact.bytes.is_empty())
            })
        });
        if !has_triplet {
            return Err(RunError {
                message:
                    "relax_stage_handoff_verified_replay_sidecars_missing_after_modal_publication"
                        .to_string(),
            });
        }
    }
    Ok(())
}

pub(super) fn materialize_equilibrium_shared(
    plan: &FemEigenPlanIR,
    initial_magnetization: &[Vector3],
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
) -> Result<Arc<MaterializedEquilibrium>, RunError> {
    let cache_key =
        materialized_equilibrium_cache_key(plan, initial_magnetization, source_relax_handoff);
    if let Some(ref key) = cache_key {
        let mut cache = MATERIALIZED_EQUILIBRIUM_CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(pos) = cache.iter().position(|(cached_key, _)| cached_key == key) {
            let entry = cache.remove(pos).expect("position exists");
            let shared = Arc::clone(&entry.1);
            cache.push_front(entry);
            return Ok(shared);
        }
    }

    let (problem, equilibrium, relaxation_steps, observables, source_artifact) =
        materialize_equilibrium_uncached(plan, initial_magnetization, source_relax_handoff)?;
    EQUILIBRIUM_MATERIALIZATION_EVAL_COUNT.fetch_add(1, Ordering::SeqCst);
    let shared = Arc::new(MaterializedEquilibrium {
        problem,
        equilibrium,
        relaxation_steps,
        observables,
        source_artifact,
    });
    if let Some(key) = cache_key {
        let mut cache = MATERIALIZED_EQUILIBRIUM_CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !cache.iter().any(|(cached_key, _)| cached_key == &key) {
            if cache.len() >= MATERIALIZED_EQUILIBRIUM_CACHE_CAPACITY {
                cache.pop_back();
            }
            cache.push_front((key, Arc::clone(&shared)));
        }
    }
    Ok(shared)
}

pub(super) fn materialize_equilibrium(
    plan: &FemEigenPlanIR,
    initial_magnetization: &[Vector3],
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
) -> Result<
    (
        FemLlgProblem,
        Vec<Vector3>,
        u64,
        EffectiveFieldObservables,
        Option<LoadedEquilibriumArtifact>,
    ),
    RunError,
> {
    let shared =
        materialize_equilibrium_shared(plan, initial_magnetization, source_relax_handoff)?;
    Ok((
        shared.problem.clone(),
        shared.equilibrium.clone(),
        shared.relaxation_steps,
        shared.observables.clone(),
        shared.source_artifact.clone(),
    ))
}

fn materialize_equilibrium_uncached(
    plan: &FemEigenPlanIR,
    initial_magnetization: &[Vector3],
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
) -> Result<
    (
        FemLlgProblem,
        Vec<Vector3>,
        u64,
        EffectiveFieldObservables,
        Option<LoadedEquilibriumArtifact>,
    ),
    RunError,
> {
    let source_artifact = if let EquilibriumSourceIR::Artifact { path } = &plan.equilibrium {
        Some(load_certified_equilibrium_artifact(
            path,
            plan.mesh.nodes.len(),
        )?)
    } else {
        None
    };
    let equilibrium_guess = source_artifact
        .as_ref()
        .map(|artifact| artifact.m0.clone())
        .unwrap_or_else(|| initial_magnetization.to_vec());

    let topology = MeshTopology::from_ir(&plan.mesh).map_err(|error| RunError {
        message: format!("MeshTopology: {}", error),
    })?;
    let is_mixed_topology = topology.is_mixed_topology();
    let magnetic_node_volumes = topology.magnetic_node_volumes.clone();
    let exchange_operator_row_scale = max_exchange_operator_row_scale_a_per_m(
        &topology,
        plan.material.exchange_stiffness,
        plan.material.saturation_magnetisation,
    );
    validate_tangent_frame_transport_support(plan, &topology, &equilibrium_guess)?;
    let material = MaterialParameters::new(
        plan.material.saturation_magnetisation,
        plan.material.exchange_stiffness,
        plan.material.damping,
    )
    .map_err(|error| RunError {
        message: format!("Material: {}", error),
    })?;
    let dynamics = LlgConfig::new(plan.gyromagnetic_ratio, TimeIntegrator::RK23)
        .map_err(|error| RunError {
            message: format!("LLG: {}", error),
        })?
        .with_precession_enabled(false);
    // Keep anisotropy in its own field/energy channel. Honor Ku2 even when Ku1
    // is None/0, honor Kc2/Kc3 even when Kc1 is None/0, pass interfacial & bulk
    // DMI, and do NOT fail when ms_field is present (C-2).
    let ku1 = plan.material.uniaxial_anisotropy.unwrap_or(0.0);
    let ku2 = plan.material.uniaxial_anisotropy_k2.unwrap_or(0.0);
    let uniaxial_anisotropy = if ku1 != 0.0 || ku2 != 0.0 {
        let axis = super::eigen_math::normalize_vector(
            plan.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
        );
        Some(UniaxialAnisotropyConfig { ku1, ku2, axis })
    } else {
        None
    };
    let kc1 = plan.material.cubic_anisotropy_kc1.unwrap_or(0.0);
    let kc2 = plan.material.cubic_anisotropy_kc2.unwrap_or(0.0);
    let kc3 = plan.material.cubic_anisotropy_kc3.unwrap_or(0.0);
    let cubic_anisotropy = if kc1 != 0.0 || kc2 != 0.0 || kc3 != 0.0 {
        Some(CubicAnisotropyConfig {
            kc1,
            kc2,
            kc3,
            axis1: plan.material.cubic_anisotropy_axis1.unwrap_or([1.0, 0.0, 0.0]),
            axis2: plan.material.cubic_anisotropy_axis2.unwrap_or([0.0, 1.0, 0.0]),
        })
    } else {
        None
    };
    let interfacial_dmi = plan
        .interfacial_dmi
        .or(plan.material.interfacial_dmi)
        .filter(|d| d.is_finite() && *d != 0.0);
    let bulk_dmi = plan
        .bulk_dmi
        .or(plan.material.bulk_dmi)
        .filter(|d| d.is_finite() && *d != 0.0);
    let terms = EffectiveFieldTerms {
        exchange: plan.enable_exchange,
        demag: plan.enable_demag,
        external_field: plan.external_field,
        per_node_field: None,
        magnetoelastic: None,
        uniaxial_anisotropy,
        cubic_anisotropy,
        interfacial_dmi,
        rotated_interfacial_dmi: None,
        bulk_dmi,
        zhang_li_stt: None,
        slonczewski_stt: None,
        sot: None,
        oersted_cylinder: None,
    };
    let resolved_demag = resolved_demag_realization(plan);
    // Align static equilibrium demag outer BC with modal k=0 outer BC (R-1, R-10).
    let static_modal_bc = if plan.air_box_config.is_some() {
        shared_domain_modal_outer_boundary_for_k(plan, Some([0.0, 0.0, 0.0])).ok()
    } else {
        None
    };
    let use_dirichlet_demag = matches!(
        resolved_demag,
        Some(fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet)
    ) || matches!(static_modal_bc, Some(("dirichlet", _)));
    let robin_beta_factor = if !use_dirichlet_demag
        && matches!(
            resolved_demag,
            Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin)
        )
    {
        match static_modal_bc {
            Some(("robin", beta)) => Some(beta / topology.robin_beta),
            _ => shared_domain_robin_beta_m(plan)?.map(|beta| beta / topology.robin_beta),
        }
    } else {
        None
    };
    let mut problem = match resolved_demag {
        Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin)
        | Some(fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet) => {
            FemLlgProblem::with_terms_and_demag_airbox(
                topology,
                material,
                dynamics,
                terms,
                use_dirichlet_demag,
                robin_beta_factor,
            )
        }
        Some(r) => {
            return Err(RunError {
                message: format!(
                    "FEM eigen runner: demag model '{}' is not yet implemented",
                    r.model_name(),
                ),
            });
        }
        None => FemLlgProblem::with_terms(topology, material, dynamics, terms),
    };
    if let Some(normal) = plan.dmi_interface_normal {
        problem.set_dmi_interface_normal(normal);
    }
    let state = problem
        .new_state(equilibrium_guess)
        .map_err(|error| RunError {
            message: format!("State: {}", error),
        })?;

    let steps_taken = 0;

    let mut observables = problem.observe(&state).map_err(|error| RunError {
        message: format!("FEM eigen observables: {}", error),
    })?;
    // C-2: Honor per-node Ms, A_ex, and nodal anisotropy fields when computing
    // uncertified equilibrium observables instead of overwriting them with scalar Ms/A_ex.
    let has_spatial_material_fields = plan.material.ms_field.is_some()
        || plan.material.a_field.is_some()
        || plan.material.ku_field.is_some()
        || plan.material.ku2_field.is_some()
        || plan.material.kc1_field.is_some()
        || plan.material.kc2_field.is_some()
        || plan.material.kc3_field.is_some();
    if source_relax_handoff.is_none() && has_spatial_material_fields {
        let ms_scalar = plan.material.saturation_magnetisation.max(1e-30);
        let a_scalar = plan.material.exchange_stiffness.max(1e-30);
        for (i, (&vol, &m)) in magnetic_node_volumes
            .iter()
            .zip(state.magnetization().iter())
            .enumerate()
        {
            if vol <= 0.0 {
                continue;
            }
            let ms_i = plan
                .material
                .ms_field
                .as_ref()
                .and_then(|f| f.get(i).copied())
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(ms_scalar);
            let a_i = plan
                .material
                .a_field
                .as_ref()
                .and_then(|f| f.get(i).copied())
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or(a_scalar);
            let old_ex = observables.exchange_field[i];
            let ex_scale = (a_i / a_scalar) * (ms_scalar / ms_i);
            let new_ex = [
                old_ex[0] * ex_scale,
                old_ex[1] * ex_scale,
                old_ex[2] * ex_scale,
            ];
            let old_ani = super::eigen_anisotropy::volume_anisotropy_field(m, plan);
            let new_ani = super::eigen_anisotropy::volume_anisotropy_field_at_node(m, plan, i);
            observables.exchange_field[i] = new_ex;
            for c in 0..3 {
                observables.effective_field[i][c] +=
                    (new_ex[c] - old_ex[c]) + (new_ani[c] - old_ani[c]);
            }
        }
        observables.max_effective_field_amplitude = observables
            .effective_field
            .iter()
            .map(|field| vector_norm(*field))
            .fold(0.0_f64, f64::max);
        observables.max_torque_Apm = observables
            .magnetization
            .iter()
            .zip(&observables.effective_field)
            .map(|(m, h)| vector_norm(cross(*m, *h)))
            .fold(0.0_f64, f64::max);
    }
    if let Some(handoff) = source_relax_handoff {
        validate_certified_equilibrium_fields(
            &handoff.certified_fields,
            state.magnetization().len(),
        )?;
        let require_recomputed_match =
            |label: &str,
             accepted: &[Vector3],
             recomputed: &[Vector3],
             tolerance_for_scale: &dyn Fn(f64) -> Option<f64>| {
                let difference = max_vector_field_difference(accepted, recomputed).ok_or_else(|| {
                    RunError {
                        message: format!(
                            "relax_stage_handoff_{label}_recompute_mismatch: accepted and recomputed field shapes differ"
                        ),
                    }
                })?;
                let scale = max_vector_field_amplitude(accepted, recomputed).ok_or_else(|| {
                    RunError {
                        message: format!(
                            "relax_stage_handoff_{label}_recompute_mismatch: accepted and recomputed field shapes differ"
                        ),
                    }
                })?;
                let tolerance = tolerance_for_scale(scale).ok_or_else(|| RunError {
                    message: format!(
                        "relax_stage_handoff_{label}_recompute_mismatch: accepted/recomputed field scale is not finite"
                    ),
                })?;
                if !difference.is_finite() || difference > tolerance {
                    return Err(RunError {
                        message: format!(
                            "relax_stage_handoff_{label}_recompute_mismatch: accepted/recomputed maximum difference {difference:.3e} exceeds tolerance {tolerance:.3e} A/m (field scale {scale:.3e} A/m)"
                        ),
                    });
                }
                Ok(())
            };
        let matches_rust_reference_local_terms = !is_mixed_topology
            && plan.material.ms_field.is_none()
            && plan.material.a_field.is_none()
            && plan.mtj_interfaces.is_none();
        if matches_rust_reference_local_terms {
            require_recomputed_match(
                "h_ex0",
                &handoff.certified_fields.h_ex_a_per_m,
                &observables.exchange_field,
                &|scale| {
                    exchange_field_handoff_tolerance_with_operator_scale(
                        scale,
                        exchange_operator_row_scale,
                    )
                },
            )?;
        }
        let has_uniaxial_observable =
            crate::types::CertifiedFemEquilibriumFields::material_has_uniaxial_observable(
                &plan.material,
            );
        let has_cubic_observable =
            crate::types::CertifiedFemEquilibriumFields::material_has_cubic_observable(
                &plan.material,
            );
        let has_interfacial_dmi_observable =
            crate::types::CertifiedFemEquilibriumFields::plan_has_interfacial_dmi_observable(
                plan.interfacial_dmi,
                None,
                &plan.material,
            );
        let has_bulk_dmi_observable =
            crate::types::CertifiedFemEquilibriumFields::plan_has_bulk_dmi_observable(
                plan.bulk_dmi,
                None,
                &plan.material,
            );
        if handoff.certified_fields.h_anisotropy_a_per_m.is_some() != has_uniaxial_observable
            || handoff.certified_fields.h_cubic_anisotropy_a_per_m.is_some() != has_cubic_observable
            || handoff.certified_fields.h_dmi_a_per_m.is_some() != has_interfacial_dmi_observable
            || handoff.certified_fields.h_bulk_dmi_a_per_m.is_some() != has_bulk_dmi_observable
        {
            return Err(RunError {
                message: "relax_stage_handoff_anisotropy_schema_material_mismatch".to_string(),
            });
        }
        if let Some(accepted) = &handoff.certified_fields.h_anisotropy_a_per_m {
            let recomputed: Vec<Vector3> = state
                .magnetization()
                .iter()
                .zip(&magnetic_node_volumes)
                .enumerate()
                .map(|(i, (m, volume))| {
                    if *volume <= 0.0 {
                        return [0.0; 3];
                    }
                    super::eigen_anisotropy::uniaxial_anisotropy_field_at_node(*m, plan, i)
                })
                .collect();
            require_recomputed_match(
                "h_anisotropy0",
                accepted,
                &recomputed,
                &field_handoff_tolerance,
            )?;
        }
        if let Some(accepted) = &handoff.certified_fields.h_cubic_anisotropy_a_per_m {
            let recomputed: Vec<Vector3> = state
                .magnetization()
                .iter()
                .zip(&magnetic_node_volumes)
                .enumerate()
                .map(|(i, (m, volume))| {
                    if *volume <= 0.0 {
                        return [0.0; 3];
                    }
                    super::eigen_anisotropy::cubic_anisotropy_field_at_node(*m, plan, i)
                })
                .collect();
            require_recomputed_match(
                "h_cubic_anisotropy0",
                accepted,
                &recomputed,
                &field_handoff_tolerance,
            )?;
        }
        let h_ext_difference = max_vector_field_difference_on_magnetic_nodes(
            &handoff.certified_fields.h_ext_a_per_m,
            &observables.external_field,
            &magnetic_node_volumes,
        )
        .ok_or_else(|| RunError {
            message: "relax_stage_handoff_h_ext0_recompute_mismatch: accepted and recomputed field shapes differ or the mesh has no magnetic nodes".to_string(),
        })?;
        let h_ext_scale = max_vector_field_amplitude_on_magnetic_nodes(
            &handoff.certified_fields.h_ext_a_per_m,
            &observables.external_field,
            &magnetic_node_volumes,
        )
        .ok_or_else(|| RunError {
            message: "relax_stage_handoff_h_ext0_recompute_mismatch: accepted and recomputed field shapes differ or the mesh has no magnetic nodes".to_string(),
        })?;
        let h_ext_tolerance = field_handoff_tolerance(h_ext_scale).ok_or_else(|| RunError {
            message: "relax_stage_handoff_h_ext0_recompute_mismatch: accepted/recomputed field scale is not finite".to_string(),
        })?;
        if !h_ext_difference.is_finite() || h_ext_difference > h_ext_tolerance {
            return Err(RunError {
                message: format!(
                    "relax_stage_handoff_h_ext0_recompute_mismatch: accepted/recomputed maximum magnetic-node difference {h_ext_difference:.3e} exceeds tolerance {h_ext_tolerance:.3e} A/m (field scale {h_ext_scale:.3e} A/m)"
                ),
            });
        }
        // FemLlgProblem is a useful independent reference for the local terms,
        // but it does not implement the production periodic-airbox k=0 Poisson
        // reduction. Comparing its open/Robin demag field with a field certified
        // by the native periodic producer would reject two physically different
        // boundary-value problems. Keep the independent comparison for lanes
        // where both sides implement the same demag problem; the periodic lane
        // remains bound to the native producer's digest/decomposition contract.
        // The open-airbox K0 lane is bound the same way: its native shared-domain
        // operator is assembled from the certified fields, and the Rust reference
        // uses a different Robin airbox realization.
        let has_spatial_material_fields = !matches_rust_reference_local_terms
            || plan.material.ku_field.is_some()
            || plan.material.ku2_field.is_some()
            || plan.material.kc1_field.is_some()
            || plan.material.kc2_field.is_some()
            || plan.material.kc3_field.is_some()
            || plan.material.dind_field.is_some()
            || plan.material.dbulk_field.is_some();
        if matches_rust_reference_local_terms
            && plan.mesh.periodic_node_pairs.is_empty()
            && !super::eigen_policy::open_airbox_k0_modal_requested(plan)
            && !has_spatial_material_fields
        {
            require_recomputed_match(
                "h_demag0",
                &handoff.certified_fields.h_demag_a_per_m,
                &observables.demag_field,
                &field_handoff_tolerance,
            )?;
            require_recomputed_match(
                "h_eff0",
                &handoff.certified_fields.h_eff_a_per_m,
                &observables.effective_field,
                &|scale| {
                    exchange_field_handoff_tolerance_with_operator_scale(
                        scale,
                        exchange_operator_row_scale,
                    )
                },
            )?;
        }
        observables.magnetization = state.magnetization().to_vec();
        observables.exchange_field = handoff.certified_fields.h_ex_a_per_m.clone();
        observables.demag_field = handoff.certified_fields.h_demag_a_per_m.clone();
        observables.external_field = handoff.certified_fields.h_ext_a_per_m.clone();
        observables.effective_field = handoff.certified_fields.h_eff_a_per_m.clone();
        observables.max_effective_field_amplitude = observables
            .effective_field
            .iter()
            .map(|field| vector_norm(*field))
            .fold(0.0_f64, f64::max);
        observables.max_demag_field_amplitude = observables
            .demag_field
            .iter()
            .map(|field| vector_norm(*field))
            .fold(0.0_f64, f64::max);
        observables.max_torque_Apm = observables
            .magnetization
            .iter()
            .zip(&observables.effective_field)
            .map(|(m, h)| vector_norm(cross(*m, *h)))
            .fold(0.0_f64, f64::max);
    }
    if std::env::var_os("FULLMAG_TRACE_CONTINUATION").is_some() {
        let max_exchange = observables
            .exchange_field
            .iter()
            .map(|field| vector_norm(*field))
            .fold(0.0_f64, f64::max);
        let max_demag = observables
            .demag_field
            .iter()
            .map(|field| vector_norm(*field))
            .fold(0.0_f64, f64::max);
        let max_external = observables
            .external_field
            .iter()
            .map(|field| vector_norm(*field))
            .fold(0.0_f64, f64::max);
        eprintln!(
            "[fullmag-trace] materialize-equilibrium: max_torque_apm={:.6e} max_h_eff_apm={:.6e} max_torque_relative={:.6e} max_exchange={:.6e} max_demag={:.6e} max_external={:.6e} steps={}",
            observables.max_torque_Apm,
            observables.max_effective_field_amplitude,
            observables.max_torque_Apm
                / observables.max_effective_field_amplitude.max(1.0),
            max_exchange,
            max_demag,
            max_external,
            steps_taken,
        );
    }
    let equilibrium = if source_relax_handoff.is_some() {
        let normalization_delta =
            max_vector_field_difference(state.magnetization(), initial_magnetization)
                .unwrap_or(f64::INFINITY);
        if !normalization_delta.is_finite() || normalization_delta > 1.0e-8 {
            return Err(RunError {
                message: format!(
                    "relax_stage_handoff_equilibrium_normalization_drift: state normalization changed the accepted m0 by {normalization_delta:.3e}"
                ),
            });
        }
        // FemLlgState normalizes each vector on construction.  The accepted
        // relaxation handoff is a stronger identity contract than that
        // internal representation: preserve its exact m0 for stage
        // continuation while using the normalized state for observations.
        initial_magnetization.to_vec()
    } else {
        state.magnetization().to_vec()
    };

    Ok((
        problem,
        equilibrium,
        steps_taken,
        observables,
        source_artifact,
    ))
}

pub(super) fn load_certified_equilibrium_artifact(
    path: &str,
    expected_len: usize,
) -> Result<LoadedEquilibriumArtifact, RunError> {
    let raw = std::fs::read_to_string(path).map_err(|error| RunError {
        message: format!("failed to read equilibrium artifact '{}': {}", path, error),
    })?;
    let value: serde_json::Value = serde_json::from_str(&raw).map_err(|error| RunError {
        message: format!("failed to parse equilibrium artifact '{}': {}", path, error),
    })?;
    let object = value.as_object().ok_or_else(|| RunError {
        message: format!(
            "equilibrium artifact '{}' must be a certified equilibrium_artifact.v7/v8 object; raw vector payloads are rejected",
            path
        ),
    })?;
    let required_string = |name: &str| -> Result<&str, RunError> {
        object
            .get(name)
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| RunError {
                message: format!(
                    "equilibrium artifact '{}' is missing required equilibrium field '{}'",
                    path, name
                ),
            })
    };
    let schema_version = required_string("schema_version")?;
    if schema_version == "equilibrium_artifact.v6" {
        return Err(RunError {
            message: "equilibrium_artifact_v6_uncertified: rerun relaxation or migrate with source completion evidence"
                .to_string(),
        });
    }
    if !matches!(
        schema_version,
        "equilibrium_artifact.v7" | "equilibrium_artifact.v8"
    ) {
        return Err(RunError {
            message: format!(
                "equilibrium artifact '{}' must use schema equilibrium_artifact.v7 or equilibrium_artifact.v8",
                path
            ),
        });
    }
    if schema_version == "equilibrium_artifact.v8" {
        let valid_digest = |value: &str| {
            is_sha256_digest(value)
                && value[7..]
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        };
        if required_string("material_identity_kind")? != "canonical_equilibrium_material.v2"
            || required_string("material_provenance_scope")? != "materialization_plan"
            || !valid_digest(required_string("material_signature")?)
            || !valid_digest(required_string("material_provenance_signature")?)
        {
            return Err(RunError {
                message: "equilibrium_artifact_v8_material_identity_invalid".to_string(),
            });
        }
    } else if [
        "material_identity_kind",
        "material_provenance_signature",
        "material_provenance_scope",
    ]
    .iter()
    .any(|name| object.contains_key(*name))
    {
        return Err(RunError {
            message: "equilibrium_artifact_v7_cannot_advertise_canonical_material_identity"
                .to_string(),
        });
    }
    if object
        .get("accepted_for_linearization")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return Err(RunError {
            message: format!(
                "equilibrium artifact '{}' is not accepted for linearization",
                path
            ),
        });
    }
    for name in [
        "producer_run_id",
        "content_sha256",
        "equilibrium_id",
        "mesh_signature",
        "material_signature",
        "physics_signature",
        "boundary_signature",
        "static_demag_signature",
    ] {
        required_string(name)?;
    }
    let declared_content_sha256 = required_string("content_sha256")?.to_string();
    let declared_equilibrium_id = required_string("equilibrium_id")?.to_string();
    let mut digest_payload = value.clone();
    let digest_object = digest_payload
        .as_object_mut()
        .expect("the equilibrium artifact object was validated above");
    digest_object.remove("content_sha256");
    digest_object.remove("equilibrium_id");
    let recomputed_content_sha256 = shared_domain_content_digest(schema_version, &digest_payload)?;
    let expected_equilibrium_id = format!(
        "{}:{}",
        schema_version,
        recomputed_content_sha256
            .strip_prefix("sha256:")
            .unwrap_or(&recomputed_content_sha256)
    );
    if declared_content_sha256 != recomputed_content_sha256
        || declared_equilibrium_id != expected_equilibrium_id
    {
        return Err(RunError {
            message: format!(
                "equilibrium artifact '{}' has mismatched content_sha256 or equilibrium_id",
                path
            ),
        });
    }
    let acceptance_object = object
        .get("acceptance_certificate")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| RunError {
            message: format!(
                "equilibrium artifact '{}' is missing acceptance_certificate",
                path
            ),
        })?;
    let certificate_string = |name: &str| -> Result<&str, RunError> {
        acceptance_object
            .get(name)
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| RunError {
                message: format!(
                    "equilibrium artifact '{}' has invalid acceptance_certificate.{}",
                    path, name
                ),
            })
    };
    let criterion = certificate_string("criterion")?;
    let metric_kind = certificate_string("metric_kind")?;
    let unit = certificate_string("unit")?;
    let stop_reason = certificate_string("stop_reason")?;
    let coherent_certificate = matches!(
        (criterion, metric_kind, unit, stop_reason),
        ("torque", "max_torque_apm", "A/m", "torque")
            | ("energy", "total_energy_plateau_range_j", "J", "energy")
    );
    let metric_value = acceptance_object
        .get("metric_value")
        .and_then(serde_json::Value::as_f64);
    let threshold = acceptance_object
        .get("threshold")
        .and_then(serde_json::Value::as_f64);
    if !coherent_certificate
        || acceptance_object
            .get("status")
            .and_then(serde_json::Value::as_str)
            != Some("completed")
        || acceptance_object
            .get("converged")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
        || !matches!((metric_value, threshold), (Some(value), Some(limit)) if value.is_finite() && limit.is_finite() && limit >= 0.0 && value <= limit)
    {
        return Err(RunError {
            message: format!(
                "equilibrium artifact '{}' has an invalid or unsatisfied acceptance_certificate",
                path
            ),
        });
    }
    let completion_sha256 = certificate_string("completion_sha256")?;
    if !is_sha256_digest(completion_sha256)
        || object
            .get("completion_sha256")
            .and_then(serde_json::Value::as_str)
            != Some(completion_sha256)
    {
        return Err(RunError {
            message: format!(
                "equilibrium artifact '{}' has mismatched completion_sha256",
                path
            ),
        });
    }
    let acceptance_certificate: AcceptedEquilibriumCriterion = serde_json::from_value(
        serde_json::Value::Object(acceptance_object.clone()),
    )
    .map_err(|error| RunError {
        message: format!(
            "equilibrium artifact '{}' has invalid acceptance_certificate: {}",
            path, error
        ),
    })?;
    let observables = object
        .get("observables")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| RunError {
            message: format!("equilibrium artifact '{}' is missing observables", path),
        })?;
    for name in ["max_torque_Apm", "max_torque_T", "max_torque_relative"] {
        if observables
            .get(name)
            .and_then(serde_json::Value::as_f64)
            .is_none_or(|value| !value.is_finite())
        {
            return Err(RunError {
                message: format!(
                    "equilibrium artifact '{}' has invalid observable '{}'",
                    path, name
                ),
            });
        }
    }
    let representation_integrity = object
        .get("representation_integrity")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| RunError {
            message: format!(
                "equilibrium artifact '{}' is missing representation_integrity",
                path
            ),
        })?;
    let m0_norm_tolerance = representation_integrity
        .get("m0_norm_tolerance")
        .and_then(serde_json::Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .ok_or_else(|| RunError {
            message: format!(
                "equilibrium artifact '{}' has invalid representation_integrity.m0_norm_tolerance",
                path
            ),
        })?;
    let parse_vector_field = |name: &str| -> Result<Vec<Vector3>, RunError> {
        let values = object
            .get(name)
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| RunError {
                message: format!(
                    "equilibrium artifact '{}' is missing required v7 field '{}'",
                    path, name
                ),
            })?;
        if values.len() != expected_len {
            return Err(RunError {
                message: format!(
                    "equilibrium artifact '{}' has invalid '{}' vector field",
                    path, name
                ),
            });
        }
        values
            .iter()
            .map(|entry| {
                let vector = entry.as_array().ok_or_else(|| RunError {
                    message: format!(
                        "equilibrium artifact '{}' has invalid '{}' vector field",
                        path, name
                    ),
                })?;
                if vector.len() != 3
                    || vector
                        .iter()
                        .any(|value| value.as_f64().is_none_or(|value| !value.is_finite()))
                {
                    return Err(RunError {
                        message: format!(
                            "equilibrium artifact '{}' has invalid '{}' vector field",
                            path, name
                        ),
                    });
                }
                Ok([
                    vector[0].as_f64().unwrap(),
                    vector[1].as_f64().unwrap(),
                    vector[2].as_f64().unwrap(),
                ])
            })
            .collect()
    };
    let h_eff0 = parse_vector_field("h_eff0_a_per_m")?;
    let h_demag0 = parse_vector_field("h_demag0_a_per_m")?;
    let phi0_requirement = required_string("phi0_requirement")?;
    if phi0_requirement != "required_for_restart_or_provenance" {
        return Err(RunError {
            message: format!(
                "equilibrium artifact '{}' has unsupported phi0_requirement '{}'",
                path, phi0_requirement
            ),
        });
    }
    let phi0_values = object
        .get("phi0")
        .or_else(|| object.get("phi0_a"))
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| RunError {
            message: format!(
                "equilibrium artifact '{}' is missing required v6 phi0",
                path
            ),
        })?;
    if phi0_values.is_empty()
        || phi0_values
            .iter()
            .any(|value| value.as_f64().is_none_or(|value| !value.is_finite()))
    {
        return Err(RunError {
            message: format!("equilibrium artifact '{}' has invalid phi0", path),
        });
    }
    let certificate = object
        .get("periodic_mesh_certificate")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| RunError {
            message: format!(
                "equilibrium artifact '{}' is missing periodic mesh certificate",
                path
            ),
        })?;
    for name in ["certificate_id", "content_sha256"] {
        if certificate
            .get(name)
            .and_then(serde_json::Value::as_str)
            .is_none_or(str::is_empty)
        {
            return Err(RunError {
                message: format!(
                    "equilibrium artifact '{}' has incomplete periodic mesh certificate",
                    path
                ),
            });
        }
    }
    if certificate
        .get("schema_version")
        .and_then(serde_json::Value::as_str)
        != Some("periodic_mesh_certificate.v6")
    {
        return Err(RunError {
            message: format!(
                "equilibrium artifact '{}' requires periodic_mesh_certificate.v6",
                path
            ),
        });
    }
    if certificate
        .get("certificate")
        .and_then(serde_json::Value::as_object)
        .is_none()
    {
        return Err(RunError {
            message: format!(
                "equilibrium artifact '{}' has no complete periodic mesh certificate payload",
                path
            ),
        });
    }
    let certificate_id = certificate["certificate_id"].as_str().unwrap();
    let certificate_hash = certificate["content_sha256"].as_str().unwrap();
    let expected_certificate_id = format!(
        "periodic_mesh_certificate.v6:{}",
        certificate_hash.strip_prefix("sha256:").unwrap_or("")
    );
    if certificate_id != expected_certificate_id {
        return Err(RunError {
            message: format!(
                "equilibrium artifact '{}' has mismatched periodic mesh certificate identity",
                path
            ),
        });
    }
    let m0 = parse_vector_field("m0")?;
    let phi0 = phi0_values
        .iter()
        .map(|value| value.as_f64().unwrap())
        .collect::<Vec<_>>();
    let required_string_owned = |name: &str| required_string(name).map(str::to_string);
    let periodic_mesh_certificate = object
        .get("periodic_mesh_certificate")
        .cloned()
        .ok_or_else(|| RunError {
            message: format!(
                "equilibrium artifact '{}' is missing periodic mesh certificate",
                path
            ),
        })?;
    Ok(LoadedEquilibriumArtifact {
        value: value.clone(),
        m0,
        h_eff0,
        h_demag0,
        phi0,
        equilibrium_id: required_string_owned("equilibrium_id")?,
        producer_run_id: required_string_owned("producer_run_id")?,
        content_sha256: required_string_owned("content_sha256")?,
        mesh_signature: required_string_owned("mesh_signature")?,
        material_signature: required_string_owned("material_signature")?,
        physics_signature: required_string_owned("physics_signature")?,
        boundary_signature: required_string_owned("boundary_signature")?,
        static_demag_signature: required_string_owned("static_demag_signature")?,
        demag_model: object
            .get("demag_model")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .unwrap_or("poisson_robin")
            .to_string(),
        m0_norm_tolerance,
        phi0_requirement: phi0_requirement.to_string(),
        periodic_mesh_certificate,
        acceptance_certificate,
        completion_sha256: completion_sha256.to_string(),
    })
}

fn load_equilibrium_artifact(path: &str, expected_len: usize) -> Result<Vec<Vector3>, RunError> {
    Ok(load_certified_equilibrium_artifact(path, expected_len)?.m0)
}

#[cfg(test)]
mod magnetic_field_replay_tests {
    use super::{
        exchange_field_handoff_tolerance, exchange_field_handoff_tolerance_with_operator_scale,
        field_handoff_tolerance, max_vector_field_amplitude,
        max_vector_field_difference_on_magnetic_nodes, FIELD_HANDOFF_ABS_TOL_A_PER_M,
        FIELD_HANDOFF_REL_TOL,
    };
    use crate::types::{
        FEM_LINEARIZATION_FIELD_ABSOLUTE_TOLERANCE_A_PER_M,
        FEM_LINEARIZATION_FIELD_RELATIVE_TOLERANCE,
    };

    #[test]
    fn near_zero_exchange_uses_roundoff_floor_without_loosening_resolved_fields() {
        let accepted = [[1.948e-7_f64, 0.0, 0.0]];
        let recomputed = [[-0.767e-7, 0.0, 0.0]];
        let observed_difference = (accepted[0][0] - recomputed[0][0]).abs();
        let observed_scale = max_vector_field_amplitude(&accepted, &recomputed).unwrap();
        assert_eq!(observed_scale, 1.948e-7);
        let near_zero_tolerance = exchange_field_handoff_tolerance(observed_scale).unwrap();
        assert!(observed_difference <= near_zero_tolerance);

        let larger_mismatch = 1.0001e-6;
        assert!(larger_mismatch > exchange_field_handoff_tolerance(0.5001e-6).unwrap());

        let resolved_field_scale = 521_000.0;
        let resolved_tolerance = exchange_field_handoff_tolerance(resolved_field_scale).unwrap();
        assert_eq!(resolved_tolerance, field_handoff_tolerance(resolved_field_scale).unwrap());
        assert_eq!(
            resolved_tolerance,
            FIELD_HANDOFF_ABS_TOL_A_PER_M
                + FIELD_HANDOFF_REL_TOL * resolved_field_scale.max(1.0)
        );
        assert!(6.0e-7 <= resolved_tolerance);
        assert!(6.3e-7 > resolved_tolerance);
        assert_eq!(FEM_LINEARIZATION_FIELD_ABSOLUTE_TOLERANCE_A_PER_M, 1.0e-6);
    }

    #[test]
    fn thin_film_exchange_operator_cancellation_floor_respects_certified_cap() {
        // 1.7 nm CoFeB thin film with 90-degree hole corners:
        // ||(2 A_ex / (mu0 Ms)) M^{-1} |K_ex|||_inf ~ 3.2e10 A/m -> 1 ULP GPU/CPU
        // FMA cancellation difference ~ 3.663e-6 A/m at physical scale 1.544e5 A/m.
        let field_scale = 1.544e5_f64;
        let thin_film_op_scale = 3.2e10_f64;
        let tol = exchange_field_handoff_tolerance_with_operator_scale(
            field_scale,
            thin_film_op_scale,
        )
        .unwrap();
        let certified_cap = FEM_LINEARIZATION_FIELD_ABSOLUTE_TOLERANCE_A_PER_M
            + FEM_LINEARIZATION_FIELD_RELATIVE_TOLERANCE * field_scale;
        assert!(3.663e-6 <= tol, "1-ULP stiffness cancellation must pass: {tol:.3e}");
        assert!(tol <= certified_cap, "tolerance must never exceed certified cap");
        assert!(1.0e-2 > tol, "real physical mismatch must still be rejected");

        // Zero operator scale falls back exactly to base tolerance.
        assert_eq!(
            exchange_field_handoff_tolerance_with_operator_scale(field_scale, 0.0).unwrap(),
            exchange_field_handoff_tolerance(field_scale).unwrap()
        );
    }

    #[test]
    fn finite_air_extension_does_not_change_magnetic_comparison() {
        let stored = [[79577.47154594767, 0.0, 0.0]; 3];
        let replay = [stored[0], [0.0; 3], stored[2]];
        assert_eq!(
            max_vector_field_difference_on_magnetic_nodes(&stored, &replay, &[1.0, 0.0, 2.0]),
            Some(0.0),
        );
    }

    #[test]
    fn every_magnetic_node_and_component_is_compared_without_weight_scaling() {
        let stored = [[0.0; 3]; 3];
        let replay = [[0.0, 0.0, 2.0e-8], [79577.0, 0.0, 0.0], [0.0, 3.0e-8, 0.0]];
        let difference = max_vector_field_difference_on_magnetic_nodes(
            &stored,
            &replay,
            &[1.0e-27, 0.0, 2.0e-27],
        )
        .unwrap();
        assert_eq!(difference, 3.0e-8);
        assert!(difference > 1.0e-8);
    }

    #[test]
    fn mismatched_shapes_and_empty_magnetic_support_fail() {
        let fields = [[0.0; 3]; 2];
        assert_eq!(
            max_vector_field_difference_on_magnetic_nodes(&fields, &fields[..1], &[1.0, 0.0]),
            None
        );
        assert_eq!(
            max_vector_field_difference_on_magnetic_nodes(&fields, &fields, &[1.0]),
            None
        );
        assert_eq!(
            max_vector_field_difference_on_magnetic_nodes(&fields, &fields, &[0.0, 0.0]),
            None
        );
        assert_eq!(
            max_vector_field_difference_on_magnetic_nodes(&[], &[], &[]),
            None
        );
    }

    #[test]
    fn invalid_magnetic_weights_fail_even_at_air_nodes() {
        let fields = [[0.0; 3]; 2];
        for invalid in [-1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                max_vector_field_difference_on_magnetic_nodes(&fields, &fields, &[1.0, invalid]),
                None
            );
        }
    }

    #[test]
    fn nonfinite_fields_fail_on_both_sides_even_outside_magnetic_support() {
        let fields = [[0.0; 3]; 2];
        for node in 0..2 {
            for axis in 0..3 {
                for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                    let mut malformed = fields;
                    malformed[node][axis] = invalid;
                    assert_eq!(
                        max_vector_field_difference_on_magnetic_nodes(
                            &malformed,
                            &fields,
                            &[1.0, 0.0]
                        ),
                        None
                    );
                    assert_eq!(
                        max_vector_field_difference_on_magnetic_nodes(
                            &fields,
                            &malformed,
                            &[1.0, 0.0]
                        ),
                        None
                    );
                }
            }
        }
    }

    #[test]
    fn finite_input_subtraction_overflow_fails() {
        assert_eq!(
            max_vector_field_difference_on_magnetic_nodes(
                &[[f64::MAX, 0.0, 0.0]],
                &[[-f64::MAX, 0.0, 0.0]],
                &[1.0],
            ),
            None
        );
    }

    #[test]
    fn multi_k_floquet_sweep_reuses_materialized_equilibrium_once_per_sweep() {
        use super::{
            materialize_equilibrium_shared, materialized_equilibrium_eval_count_for_tests,
            reset_materialized_equilibrium_cache_for_tests,
        };
        use fullmag_ir::{
            EquilibriumSourceIR, FemConnectivityIR, FemFacetConnectivityIR, KSamplingIR, MeshIR,
            SpinWaveBoundaryConditionIR, SpinWaveBoundaryConfigIR, SpinWaveBoundaryKindIR,
        };

        reset_materialized_equilibrium_cache_for_tests();

        let mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "unit_tet_multi_k".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [10.0e-9, 0.0, 0.0],
                [0.0, 10.0e-9, 0.0],
                [0.0, 0.0, 10.0e-9],
            ],
            cells: FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        let initial_m = vec![[0.0, 0.0, 1.0]; 4];
        let mut base_plan = super::super::eigen_tests::minimal_native_modal_plan();
        base_plan.mesh = mesh;
        base_plan.equilibrium = EquilibriumSourceIR::Provided;
        base_plan.equilibrium_magnetization = initial_m.clone();
        base_plan.enable_exchange = true;
        base_plan.enable_demag = false;
        base_plan.external_field = Some([0.0, 0.0, 8.0e4]);
        base_plan.spin_wave_bc = SpinWaveBoundaryConditionIR::Config(SpinWaveBoundaryConfigIR {
            kind: SpinWaveBoundaryKindIR::Floquet,
            boundary_pair_id: None,
            pair_ids: Vec::new(),
            phase_convention: fullmag_ir::PhaseConventionIR::default(),
            surface_anisotropy_ks: None,
            surface_anisotropy_axis: None,
        });

        let k_points = [[0.0, 0.0, 0.0], [1.0e7, 0.0, 0.0], [2.5e7, 0.0, 0.0]];
        let mut first_ptr = None;
        for k_vec in k_points {
            let mut k_plan = base_plan.clone();
            k_plan.k_sampling = Some(KSamplingIR::Single { k_vector: k_vec });
            let shared = materialize_equilibrium_shared(&k_plan, &initial_m, None)
                .expect("multi-k equilibrium materialization must succeed");
            let ptr = std::sync::Arc::as_ptr(&shared);
            if let Some(expected) = first_ptr {
                assert_eq!(ptr, expected, "every k-point must share the same Arc");
            } else {
                first_ptr = Some(ptr);
            }
        }
        assert_eq!(
            materialized_equilibrium_eval_count_for_tests(),
            1,
            "multi-k Floquet sweep must evaluate equilibrium exactly once"
        );

        // Changing external_field (bias-field sweep) must NOT reuse the old equilibrium.
        let mut shifted_field_plan = base_plan.clone();
        shifted_field_plan.external_field = Some([0.0, 0.0, 1.2e5]);
        let shifted = materialize_equilibrium_shared(&shifted_field_plan, &initial_m, None)
            .expect("shifted-field equilibrium materialization must succeed");
        assert_ne!(
            std::sync::Arc::as_ptr(&shifted),
            first_ptr.unwrap(),
            "different bias field must materialize a distinct equilibrium"
        );
        assert_eq!(
            materialized_equilibrium_eval_count_for_tests(),
            2,
            "bias field change must trigger fresh equilibrium evaluation"
        );
    }
}
