//! Target domain resolution, Zarr `target_domains.json` inspection, FDM active-mask
//! materialization, and FEM physical-ROI clipped-element nodal weight computation.
//!
//! Governing physics & mathematical contracts:
//! `docs/physics/1090-analysis-target-scope-and-fem-physical-roi-weighting.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use axum::http::StatusCode;
use fullmag_ir::FemCellTypeIR;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{
    fem_mesh_matches_fingerprint, read_fem_mode_support, read_small_local_json,
    run_manifest_near_trajectory, stage_field_path, SpatialAxisOrder,
    SpatialLayout, SpatialRoi, ZarrArrayMeta, ZarrSource, ZarrStoreIndex,
};
use crate::error::ApiError;
use crate::router_v2::handlers::data::fields::{magnetic_node_index_set, RunScopedFemMesh};
use crate::schemas::trajectory_postprocessing::{
    AnalysisTargetKind, AnalysisTargetScope, PhysicalRoiBoxM, ResolvedTargetScopeSummary,
    SimulationExecutionProvenance, TargetCatalogMethodSupport, TargetCatalogObjectEntry,
    TargetCatalogRegionEntry, TargetCoordinateFrame, TargetDiscretizationKind, TargetWeightRule,
    TrajectoryOperation, TrajectoryPipelineSpec, TrajectoryTargetCatalog,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct ZarrTargetObjectEntryDoc {
    pub object_id: String,
    pub name: String,
    #[serde(default)]
    pub presentation_type: Option<String>,
    #[serde(default)]
    pub layer_id: Option<String>,
    #[serde(default)]
    pub numeric_ids: Vec<u32>,
    #[serde(default)]
    pub element_markers: Vec<u32>,
    #[serde(default)]
    pub mesh_part_ids: Vec<String>,
    #[serde(default)]
    pub active_sample_count: usize,
    #[serde(default)]
    pub bounds_min_m: Option<[f64; 3]>,
    #[serde(default)]
    pub bounds_max_m: Option<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct ZarrTargetRegionEntryDoc {
    pub region_id: String,
    pub object_id: String,
    pub name: String,
    #[serde(default)]
    pub numeric_id: Option<u32>,
    #[serde(default)]
    pub priority: Option<i32>,
    #[serde(default)]
    pub element_markers: Vec<u32>,
    #[serde(default)]
    pub mesh_part_ids: Vec<String>,
    #[serde(default)]
    pub active_sample_count: usize,
    #[serde(default)]
    pub bounds_min_m: Option<[f64; 3]>,
    #[serde(default)]
    pub bounds_max_m: Option<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct ZarrTargetMultilayerEntryDoc {
    pub layer_id: String,
    pub object_id: String,
    pub name: String,
    pub native_grid: [usize; 3],
    pub native_cell_size_m: [f64; 3],
    pub native_origin_m: [f64; 3],
    pub value_offset: usize,
    pub value_count: usize,
    pub active_sample_count: usize,
    #[serde(default)]
    pub native_grid_fingerprint: Option<String>,
    #[serde(default)]
    pub membership_array_path: Option<String>,
    #[serde(default)]
    pub active_mask_array_path: Option<String>,
    #[serde(default)]
    pub region_legend: Vec<fullmag_ir::FdmRegionLegendEntryIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct ZarrTargetDomainsDoc {
    pub schema_version: String,
    pub discretization: String,
    #[serde(default)]
    pub topology_fingerprint: Option<String>,
    #[serde(default)]
    pub region_legend_fingerprint: Option<String>,
    #[serde(default)]
    pub sample_order: String,
    #[serde(default)]
    pub coordinate_frame: String,
    #[serde(default)]
    pub empty_cell_encoding: Option<String>,
    #[serde(default)]
    pub grid_cells: Option<[usize; 3]>,
    #[serde(default)]
    pub cell_size_m: Option<[f64; 3]>,
    #[serde(default)]
    pub origin_m: Option<[f64; 3]>,
    #[serde(default)]
    pub bounds_min_m: Option<[f64; 3]>,
    #[serde(default)]
    pub bounds_max_m: Option<[f64; 3]>,
    #[serde(default)]
    pub total_sample_count: usize,
    #[serde(default)]
    pub magnetic_sample_count: usize,
    #[serde(default)]
    pub membership_array_path: Option<String>,
    #[serde(default)]
    pub active_mask_array_path: Option<String>,
    #[serde(default)]
    pub objects: Vec<ZarrTargetObjectEntryDoc>,
    #[serde(default)]
    pub regions: Vec<ZarrTargetRegionEntryDoc>,
    #[serde(default)]
    pub layers: Vec<ZarrTargetMultilayerEntryDoc>,
}

#[derive(Debug, Clone)]
pub(super) struct LoadedTargetDomains {
    pub base_prefix: String,
    pub doc: ZarrTargetDomainsDoc,
}

#[derive(Debug, Clone)]
pub(super) struct MultilayerLayerSlice {
    pub layer_id: String,
    pub value_offset: usize,
    pub value_count: usize,
    pub native_grid: [usize; 3],
    pub native_cell_size_m: [f64; 3],
    pub native_origin_m: [f64; 3],
}

#[derive(Debug, Clone)]
pub(super) struct ResolvedExecutionTarget {
    /// Binary active mask in canonical `[nz_roi, ny_roi, nx_roi]` z-major order (FDM / FDM Multilayer).
    pub fdm_active_mask_roi: Option<Vec<u8>>,
    /// Continuous normalized weights `[n_nodes]` for FEM nodal trajectories (`sum == 1.0`, `0.0` outside target).
    pub fem_normalized_weights: Option<Vec<f64>>,
    /// Ordered canonical FEM active node indices (`w_i > 0`).
    pub fem_active_nodes: Option<Vec<usize>>,
    /// Optional multilayer native layer slice when a single layer/region is selected on `fdm_multilayer`.
    pub multilayer_slice: Option<MultilayerLayerSlice>,
    /// Public resolved summary attached to `TrajectoryPostprocessResult.resolved_target`.
    pub summary: ResolvedTargetScopeSummary,
}

#[derive(Debug, Clone)]
pub(super) struct FemClippedWeights {
    pub raw_volumes_m3: Vec<f64>,
    pub normalized_weights: Vec<f64>,
    pub active_nodes: Vec<usize>,
    pub total_volume_m3: f64,
    pub intersected_element_count: usize,
    pub clipped_element_count: usize,
    pub bounds_min_m: Option<[f64; 3]>,
    pub bounds_max_m: Option<[f64; 3]>,
}

fn join_rel(prefix: &str, rel: &str) -> String {
    if prefix.is_empty() {
        rel.to_string()
    } else {
        format!("{prefix}/{rel}")
    }
}

pub(super) fn read_zarr_target_domains(
    source: &mut ZarrSource,
    primary: &ZarrArrayMeta,
) -> Option<LoadedTargetDomains> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some((stage, _)) = stage_field_path(primary) {
        candidates.push(stage.to_string());
    }
    candidates.push(String::new());

    for prefix in candidates {
        let rel = join_rel(&prefix, "target_domains.json");
        // A stage-specific map shadows the store root. Only absence permits
        // fallback; an unreadable or older map cannot identify another stage.
        let doc: ZarrTargetDomainsDoc = match source {
            ZarrSource::Dir(root) => {
                let file = root.join(&rel);
                match std::fs::symlink_metadata(&file) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => return None,
                    Ok(_) => serde_json::from_value(read_small_local_json(&file)?).ok()?,
                }
            }
            ZarrSource::Zip { .. } => match source.read_optional_bytes(&rel).ok()? {
                None => continue,
                Some(bytes) => serde_json::from_slice(&bytes).ok()?,
            },
        };
        if doc.schema_version != "fullmag.zarr_target_domains.v1" {
            return None;
        }
        return Some(LoadedTargetDomains {
            base_prefix: prefix,
            doc,
        });
    }
    None
}

fn read_zarr_domain_bytes(
    source: &mut ZarrSource,
    base_prefix: &str,
    rel_array_path: &str,
    expected_dtype: &str,
    expected_len: usize,
) -> Result<Vec<u8>, ApiError> {
    let arr_prefix = join_rel(base_prefix, rel_array_path);
    let meta_bytes = source
        .read_optional_bytes(&format!("{arr_prefix}/.zarray"))?
        .ok_or_else(|| {
            ApiError::conflict_with_code(
                "target_domain_map_missing",
                format!("Missing Zarr domain array metadata at '{arr_prefix}/.zarray'."),
            )
        })?;
    let meta: Value = serde_json::from_slice(&meta_bytes).map_err(|e| {
        ApiError::conflict_with_code(
            "target_domain_map_corrupt",
            format!("Invalid domain array metadata '{arr_prefix}/.zarray': {e}"),
        )
    })?;
    let dtype = meta.get("dtype").and_then(Value::as_str).unwrap_or("");
    if dtype != expected_dtype {
        return Err(ApiError::conflict_with_code(
            "target_domain_map_corrupt",
            format!("Domain array '{arr_prefix}' dtype '{dtype}' != expected '{expected_dtype}'."),
        ));
    }
    let shape: Vec<usize> = meta
        .get("shape")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_u64().map(|n| n as usize))
                .collect()
        })
        .unwrap_or_default();
    let total_elems: usize = shape.iter().copied().product();
    if total_elems != expected_len {
        return Err(ApiError::conflict_with_code(
            "target_domain_map_mismatch",
            format!(
                "Domain array '{arr_prefix}' element count {total_elems} disagrees with expected {expected_len}."
            ),
        ));
    }
    let sep = meta
        .get("dimension_separator")
        .and_then(Value::as_str)
        .unwrap_or(".");
    let chunk_name = (0..shape.len().max(1))
        .map(|_| "0")
        .collect::<Vec<_>>()
        .join(sep);
    source
        .read_optional_bytes(&format!("{arr_prefix}/{chunk_name}"))?
        .ok_or_else(|| {
            ApiError::conflict_with_code(
                "target_domain_map_missing",
                format!("Missing Zarr domain array chunk '{arr_prefix}/{chunk_name}'."),
            )
        })
}

fn read_zarr_u32_domain_array(
    source: &mut ZarrSource,
    base_prefix: &str,
    rel_array_path: &str,
    expected_len: usize,
) -> Result<Vec<u32>, ApiError> {
    let bytes = read_zarr_domain_bytes(source, base_prefix, rel_array_path, "<u4", expected_len)?;
    if bytes.len() != expected_len * 4 {
        return Err(ApiError::conflict_with_code(
            "target_domain_map_corrupt",
            format!(
                "Domain u32 array '{}' byte length {} != expected {}.",
                rel_array_path,
                bytes.len(),
                expected_len * 4
            ),
        ));
    }
    Ok(bytes
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect())
}

fn read_zarr_u8_domain_array(
    source: &mut ZarrSource,
    base_prefix: &str,
    rel_array_path: &str,
    expected_len: usize,
) -> Result<Vec<u8>, ApiError> {
    let bytes = read_zarr_domain_bytes(source, base_prefix, rel_array_path, "|u1", expected_len)?;
    if bytes.len() != expected_len {
        return Err(ApiError::conflict_with_code(
            "target_domain_map_corrupt",
            format!(
                "Domain u8 array '{}' byte length {} != expected {}.",
                rel_array_path,
                bytes.len(),
                expected_len
            ),
        ));
    }
    Ok(bytes)
}

/// Extract simulation execution provenance separately from analysis compute telemetry.
pub(super) fn extract_simulation_provenance(
    path: &Path,
    primary: &ZarrArrayMeta,
    index: &ZarrStoreIndex,
    fem_nodal: bool,
    loaded_domains: Option<&LoadedTargetDomains>,
) -> SimulationExecutionProvenance {
    let prov = super::lookup_attr_value(primary, index, &["provenance"]);
    let run_manifest = run_manifest_near_trajectory(path);

    let requested_backend = prov
        .and_then(|p| {
            p.pointer("/execution_resolution/authored_request/backend")
                .or_else(|| p.get("requested_backend"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            run_manifest
                .as_ref()
                .and_then(|m| m.pointer("/requested/backend").and_then(Value::as_str))
        })
        .map(str::to_owned);

    let resolved_backend = prov
        .and_then(|p| {
            p.pointer("/execution_resolution/resolved_execution/backend")
                .or_else(|| p.get("execution_engine"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            run_manifest
                .as_ref()
                .and_then(|m| m.pointer("/resolved/backend").and_then(Value::as_str))
        })
        .map(str::to_owned);

    let requested_device = prov
        .and_then(|p| {
            p.pointer("/execution_resolution/authored_request/device")
                .or_else(|| p.get("requested_device"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            run_manifest
                .as_ref()
                .and_then(|m| m.pointer("/requested/device").and_then(Value::as_str))
        })
        .map(str::to_owned);

    let resolved_device = prov
        .and_then(|p| {
            p.pointer("/execution_resolution/resolved_execution/device")
                .or_else(|| p.get("resolved_device"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            run_manifest
                .as_ref()
                .and_then(|m| m.pointer("/resolved/device").and_then(Value::as_str))
        })
        .or_else(|| {
            resolved_backend.as_deref().and_then(|eng| {
                let lower = eng.to_ascii_lowercase();
                if lower.contains("gpu") || lower.contains("cuda") {
                    Some("gpu")
                } else if lower.contains("cpu") {
                    Some("cpu")
                } else {
                    None
                }
            })
        })
        .map(str::to_owned);

    let precision = prov
        .and_then(|p| {
            p.pointer("/execution_resolution/resolved_execution/precision")
                .or_else(|| p.get("precision"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            run_manifest
                .as_ref()
                .and_then(|m| m.pointer("/resolved/precision").and_then(Value::as_str))
        })
        .map(str::to_owned);

    let discretization = if let Some(ld) = loaded_domains {
        ld.doc.discretization.clone()
    } else if fem_nodal {
        "fem".to_string()
    } else if resolved_backend
        .as_deref()
        .is_some_and(|b| b.to_ascii_lowercase().contains("multilayer"))
    {
        "fdm_multilayer".to_string()
    } else {
        "fdm".to_string()
    };

    SimulationExecutionProvenance {
        discretization,
        requested_backend,
        resolved_backend,
        requested_device,
        resolved_device,
        precision,
    }
}

fn read_verified_origin_m(
    primary: &ZarrArrayMeta,
    index: &ZarrStoreIndex,
    loaded_domains: Option<&LoadedTargetDomains>,
) -> Option<[f64; 3]> {
    if let Some(origin) = loaded_domains.and_then(|ld| ld.doc.origin_m) {
        if origin.iter().all(|v| v.is_finite()) {
            return Some(origin);
        }
    }
    super::lookup_attr_value(primary, index, &["origin_m", "grid_origin_m"])
        .and_then(Value::as_array)
        .filter(|arr| arr.len() >= 3)
        .and_then(|arr| {
            let x = arr[0].as_f64()?;
            let y = arr[1].as_f64()?;
            let z = arr[2].as_f64()?;
            (x.is_finite() && y.is_finite() && z.is_finite()).then_some([x, y, z])
        })
}

fn build_method_support_matrix(
    discretization: TargetDiscretizationKind,
    allowed_kinds: &[AnalysisTargetKind],
    supports_index_roi: bool,
    supports_physical_roi: bool,
    supports_z_slice: bool,
    nx: usize,
    ny: usize,
) -> Vec<TargetCatalogMethodSupport> {
    let is_fem = discretization == TargetDiscretizationKind::FemNodal;
    let is_multilayer = discretization == TargetDiscretizationKind::FdmMultilayer;
    vec![
        TargetCatalogMethodSupport {
            operation: TrajectoryOperation::TemporalFft,
            allowed_target_kinds: allowed_kinds.to_vec(),
            supports_index_roi,
            supports_physical_roi,
            supports_z_slice,
            unavailable_reason: None,
        },
        TargetCatalogMethodSupport {
            operation: TrajectoryOperation::Stft,
            allowed_target_kinds: allowed_kinds.to_vec(),
            supports_index_roi,
            supports_physical_roi,
            supports_z_slice,
            unavailable_reason: None,
        },
        TargetCatalogMethodSupport {
            operation: TrajectoryOperation::Dispersion1d,
            allowed_target_kinds: if is_fem {
                Vec::new()
            } else if is_multilayer {
                vec![AnalysisTargetKind::Ferromagnet, AnalysisTargetKind::Region]
            } else {
                allowed_kinds.to_vec()
            },
            supports_index_roi: !is_fem && supports_index_roi,
            supports_physical_roi: !is_fem && supports_physical_roi,
            supports_z_slice: !is_fem && supports_z_slice,
            unavailable_reason: if is_fem {
                Some("Regular-grid 1D dispersion is unavailable on fem_nodal; use FEM dispersion.".to_string())
            } else if !is_multilayer && nx < 2 && ny < 2 {
                Some("1D dispersion requires at least 2 spatial cells along a propagation axis.".to_string())
            } else {
                None
            },
        },
        TargetCatalogMethodSupport {
            operation: TrajectoryOperation::Dispersion3d,
            allowed_target_kinds: if is_fem {
                Vec::new()
            } else if is_multilayer {
                vec![AnalysisTargetKind::Ferromagnet, AnalysisTargetKind::Region]
            } else {
                allowed_kinds.to_vec()
            },
            supports_index_roi: !is_fem && supports_index_roi,
            supports_physical_roi: !is_fem && supports_physical_roi,
            supports_z_slice: !is_fem && supports_z_slice,
            unavailable_reason: if is_fem {
                Some("Regular-grid 2D/3D dispersion is unavailable on fem_nodal; use FEM dispersion.".to_string())
            } else if !is_multilayer && (nx < 2 || ny < 2) {
                Some("2D/3D dispersion requires at least 2x2 spatial cells in XY.".to_string())
            } else {
                None
            },
        },
        TargetCatalogMethodSupport {
            operation: TrajectoryOperation::CoreTracking,
            allowed_target_kinds: if is_fem {
                Vec::new()
            } else if is_multilayer {
                vec![AnalysisTargetKind::Ferromagnet, AnalysisTargetKind::Region]
            } else {
                allowed_kinds.to_vec()
            },
            supports_index_roi: !is_fem && supports_index_roi,
            supports_physical_roi: !is_fem && supports_physical_roi,
            supports_z_slice: !is_fem && supports_z_slice,
            unavailable_reason: if is_fem {
                Some("Regular-grid core tracking is unavailable on fem_nodal.".to_string())
            } else if !is_multilayer && (nx < 2 || ny < 2) {
                Some("Core tracking requires at least a 2x2 spatial grid.".to_string())
            } else {
                None
            },
        },
    ]
}

fn fem_bounds_from_nodes(
    mesh: &fullmag_runner::FemMeshPayload,
    nodes: &BTreeSet<usize>,
) -> (Option<[f64; 3]>, Option<[f64; 3]>) {
    if nodes.is_empty() {
        return (None, None);
    }
    let mut bmin = [f64::INFINITY; 3];
    let mut bmax = [f64::NEG_INFINITY; 3];
    for &nid in nodes {
        if let Some(p) = mesh.nodes.get(nid) {
            for ax in 0..3 {
                bmin[ax] = bmin[ax].min(p[ax]);
                bmax[ax] = bmax[ax].max(p[ax]);
            }
        }
    }
    if bmin.iter().all(|v| v.is_finite()) && bmax.iter().all(|v| v.is_finite()) {
        (Some(bmin), Some(bmax))
    } else {
        (None, None)
    }
}

fn fem_part_nodes(
    mesh: &fullmag_runner::FemMeshPayload,
    part: &fullmag_runner::FemMeshPartPayload,
) -> BTreeSet<usize> {
    let mut nodes = BTreeSet::new();
    if !part.node_indices.is_empty() {
        for &nid in &part.node_indices {
            if (nid as usize) < mesh.nodes.len() {
                nodes.insert(nid as usize);
            }
        }
    } else {
        let start = part.node_start as usize;
        let end = start.saturating_add(part.node_count as usize).min(mesh.nodes.len());
        nodes.extend(start..end);
    }
    let es = part.element_start as usize;
    let ee = es.saturating_add(part.element_count as usize).min(mesh.cells.len());
    for eidx in es..ee {
        if let Some(elem) = mesh.cells.item_nodes(eidx) {
            for &nid in elem {
                if (nid as usize) < mesh.nodes.len() {
                    nodes.insert(nid as usize);
                }
            }
        }
    }
    nodes
}

/// Build the public `TrajectoryTargetCatalog` returned by `inspect_trajectory_on_disk`.
pub(super) fn build_target_catalog(
    path: &Path,
    source: &mut ZarrSource,
    index: &ZarrStoreIndex,
    primary: &ZarrArrayMeta,
    layout: SpatialLayout,
    fem_nodal: bool,
    cell_size_m: [f64; 3],
    loaded_domains: Option<&LoadedTargetDomains>,
) -> TrajectoryTargetCatalog {
    let total_samples = layout.nx * layout.ny * layout.nz;

    if fem_nodal {
        let fem_support = read_fem_mode_support(path, Some(&primary.name), None).ok();
        let mesh = fem_support.as_ref().and_then(|s| s.mesh.as_ref());
        let doc_opt = loaded_domains
            .map(|ld| &ld.doc)
            .filter(|d| d.discretization == "fem");
        let mut warnings = Vec::new();
        let topology_fingerprint = mesh
            .map(|m| m.topology_fingerprint.clone())
            .or_else(|| doc_opt.and_then(|d| d.topology_fingerprint.clone()))
            .or_else(|| fem_support.as_ref().and_then(|s| s.topology_fingerprint.clone()));

        if let (Some(mesh_ref), Some(doc)) = (mesh, doc_opt) {
            if let Some(doc_fp) = doc.topology_fingerprint.as_deref() {
                if !fem_mesh_matches_fingerprint(&mesh_ref.payload, &mesh_ref.topology_fingerprint, doc_fp) {
                    warnings.push(
                        "FEM target_domains.json topology_fingerprint disagrees with fem_mesh.json.".to_string(),
                    );
                }
            }
        }

        if let Some(mesh_ref) = mesh {
            let mag_nodes = magnetic_node_index_set(&mesh_ref.payload);
            let mag_count = if mag_nodes.is_empty() && mesh_ref.payload.element_markers.is_empty() {
                mesh_ref.payload.nodes.len()
            } else {
                mag_nodes.len()
            };
            let (bounds_min_m, bounds_max_m) = if !mag_nodes.is_empty() {
                fem_bounds_from_nodes(&mesh_ref.payload, &mag_nodes)
            } else {
                let all: BTreeSet<usize> = (0..mesh_ref.payload.nodes.len()).collect();
                fem_bounds_from_nodes(&mesh_ref.payload, &all)
            };

            let mut objects: Vec<TargetCatalogObjectEntry> = Vec::new();
            let mut regions: Vec<TargetCatalogRegionEntry> = Vec::new();
            let domain_source = if let Some(doc) = doc_opt {
                for obj in &doc.objects {
                    objects.push(TargetCatalogObjectEntry {
                        object_id: obj.object_id.clone(),
                        name: obj.name.clone(),
                        presentation_type: obj.presentation_type.clone(),
                        layer_id: None,
                        active_sample_count: obj.active_sample_count,
                        bounds_min_m: obj.bounds_min_m,
                        bounds_max_m: obj.bounds_max_m,
                        native_grid_shape: None,
                        native_cell_size_m: None,
                    });
                }
                for reg in &doc.regions {
                    regions.push(TargetCatalogRegionEntry {
                        region_id: reg.region_id.clone(),
                        object_id: reg.object_id.clone(),
                        name: reg.name.clone(),
                        active_sample_count: reg.active_sample_count,
                        bounds_min_m: reg.bounds_min_m,
                        bounds_max_m: reg.bounds_max_m,
                    });
                }
                "zarr_target_domains"
            } else {
                // Derive strictly from explicit object_id / mesh_parts in fem_mesh.json (never raw markers).
                let mut grouped: BTreeMap<String, (String, BTreeSet<usize>)> = BTreeMap::new();
                for part in &mesh_ref.payload.mesh_parts {
                    if part.role == "magnetic_object" {
                        if let Some(oid) = part.object_id.as_deref() {
                            let entry = grouped
                                .entry(oid.to_string())
                                .or_insert_with(|| (part.label.clone(), BTreeSet::new()));
                            entry.1.extend(fem_part_nodes(&mesh_ref.payload, part));
                        }
                    }
                }
                if grouped.is_empty() {
                    for seg in &mesh_ref.payload.object_segments {
                        if seg.object_id == "__air__" {
                            continue;
                        }
                        let mut nodes = BTreeSet::new();
                        let ns = seg.node_start as usize;
                        let ne = ns.saturating_add(seg.node_count as usize).min(mesh_ref.payload.nodes.len());
                        nodes.extend(ns..ne);
                        let es = seg.element_start as usize;
                        let ee = es.saturating_add(seg.element_count as usize).min(mesh_ref.payload.cells.len());
                        for eidx in es..ee {
                            if let Some(elem) = mesh_ref.payload.cells.item_nodes(eidx) {
                                nodes.extend(elem.iter().map(|&n| n as usize));
                            }
                        }
                        grouped.insert(seg.object_id.clone(), (seg.object_id.clone(), nodes));
                    }
                }
                for (oid, (label, nodes)) in grouped {
                    let (bmin, bmax) = fem_bounds_from_nodes(&mesh_ref.payload, &nodes);
                    objects.push(TargetCatalogObjectEntry {
                        object_id: oid,
                        name: label,
                        presentation_type: Some("ferromagnet".to_string()),
                        layer_id: None,
                        active_sample_count: nodes.len(),
                        bounds_min_m: bmin,
                        bounds_max_m: bmax,
                        native_grid_shape: None,
                        native_cell_size_m: None,
                    });
                }
                "zarr_fem_mesh"
            };

            let mut allowed_kinds = vec![
                AnalysisTargetKind::EntireMagneticDomain,
                AnalysisTargetKind::AllRecordedSamples,
                AnalysisTargetKind::CustomSelection,
            ];
            if !objects.is_empty() {
                allowed_kinds.push(AnalysisTargetKind::Ferromagnet);
            }
            if !regions.is_empty() {
                allowed_kinds.push(AnalysisTargetKind::Region);
            }
            let method_support = build_method_support_matrix(
                TargetDiscretizationKind::FemNodal,
                &allowed_kinds,
                false,
                true,
                false,
                layout.nx,
                layout.ny,
            );
            return TrajectoryTargetCatalog {
                discretization: TargetDiscretizationKind::FemNodal,
                domain_source: domain_source.to_string(),
                has_verified_magnetic_domain: true,
                topology_fingerprint,
                region_legend_fingerprint: None,
                coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
                origin_m: None,
                bounds_min_m,
                bounds_max_m,
                total_sample_count: mesh_ref.payload.nodes.len(),
                magnetic_sample_count: mag_count,
                default_target_kind: AnalysisTargetKind::EntireMagneticDomain,
                allowed_target_kinds: allowed_kinds,
                supports_index_roi: false,
                supports_physical_roi: true,
                supports_z_slice: false,
                objects,
                regions,
                method_support,
                warnings,
            };
        }

        // FEM trajectory without an available matching fem_mesh.json
        warnings.push(
            "No matching fem_mesh.json found; geometry-dependent FEM targeting and physical ROI are unavailable.".to_string(),
        );
        let allowed_kinds = vec![AnalysisTargetKind::AllRecordedSamples];
        let method_support = build_method_support_matrix(
            TargetDiscretizationKind::FemNodal,
            &allowed_kinds,
            false,
            false,
            false,
            layout.nx,
            layout.ny,
        );
        return TrajectoryTargetCatalog {
            discretization: TargetDiscretizationKind::FemNodal,
            domain_source: "fem_mesh_missing".to_string(),
            has_verified_magnetic_domain: false,
            topology_fingerprint,
            region_legend_fingerprint: None,
            coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
            origin_m: None,
            bounds_min_m: None,
            bounds_max_m: None,
            total_sample_count: total_samples,
            magnetic_sample_count: 0,
            default_target_kind: AnalysisTargetKind::AllRecordedSamples,
            allowed_target_kinds: allowed_kinds,
            supports_index_roi: false,
            supports_physical_roi: false,
            supports_z_slice: false,
            objects: Vec::new(),
            regions: Vec::new(),
            method_support,
            warnings,
        };
    }

    // FDM or FDM Multilayer with `target_domains.json`
    if let Some(ld) = loaded_domains {
        let doc = &ld.doc;
        if doc.discretization == "fdm_multilayer" {
            let layer_by_id: BTreeMap<&str, &ZarrTargetMultilayerEntryDoc> = doc
                .layers
                .iter()
                .map(|l| (l.layer_id.as_str(), l))
                .collect();
            let objects: Vec<TargetCatalogObjectEntry> = doc
                .objects
                .iter()
                .map(|obj| {
                    let layer = obj
                        .layer_id
                        .as_deref()
                        .and_then(|lid| layer_by_id.get(lid).copied());
                    TargetCatalogObjectEntry {
                        object_id: obj.object_id.clone(),
                        name: obj.name.clone(),
                        presentation_type: obj.presentation_type.clone(),
                        layer_id: obj.layer_id.clone(),
                        active_sample_count: obj.active_sample_count,
                        bounds_min_m: obj.bounds_min_m,
                        bounds_max_m: obj.bounds_max_m,
                        native_grid_shape: layer.map(|l| l.native_grid),
                        native_cell_size_m: layer.map(|l| l.native_cell_size_m),
                    }
                })
                .collect();
            let regions: Vec<TargetCatalogRegionEntry> = doc
                .regions
                .iter()
                .map(|r| TargetCatalogRegionEntry {
                    region_id: r.region_id.clone(),
                    object_id: r.object_id.clone(),
                    name: r.name.clone(),
                    active_sample_count: r.active_sample_count,
                    bounds_min_m: r.bounds_min_m,
                    bounds_max_m: r.bounds_max_m,
                })
                .collect();
            let mut allowed_kinds = vec![
                AnalysisTargetKind::EntireMagneticDomain,
                AnalysisTargetKind::AllRecordedSamples,
                AnalysisTargetKind::CustomSelection,
            ];
            if !objects.is_empty() {
                allowed_kinds.push(AnalysisTargetKind::Ferromagnet);
            }
            if !regions.is_empty() {
                allowed_kinds.push(AnalysisTargetKind::Region);
            }
            let method_support = build_method_support_matrix(
                TargetDiscretizationKind::FdmMultilayer,
                &allowed_kinds,
                true,
                true,
                true,
                layout.nx,
                layout.ny,
            );
            return TrajectoryTargetCatalog {
                discretization: TargetDiscretizationKind::FdmMultilayer,
                domain_source: "zarr_target_domains".to_string(),
                has_verified_magnetic_domain: true,
                topology_fingerprint: doc.topology_fingerprint.clone(),
                region_legend_fingerprint: doc.region_legend_fingerprint.clone(),
                coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
                origin_m: doc.origin_m,
                bounds_min_m: doc.bounds_min_m,
                bounds_max_m: doc.bounds_max_m,
                total_sample_count: doc.total_sample_count.max(total_samples),
                magnetic_sample_count: doc.magnetic_sample_count,
                default_target_kind: AnalysisTargetKind::EntireMagneticDomain,
                allowed_target_kinds: allowed_kinds,
                supports_index_roi: true,
                supports_physical_roi: true,
                supports_z_slice: true,
                objects,
                regions,
                method_support,
                warnings: Vec::new(),
            };
        }

        if doc.discretization == "fdm" {
            let objects: Vec<TargetCatalogObjectEntry> = doc
                .objects
                .iter()
                .map(|obj| TargetCatalogObjectEntry {
                    object_id: obj.object_id.clone(),
                    name: obj.name.clone(),
                    presentation_type: obj.presentation_type.clone(),
                    layer_id: obj.layer_id.clone(),
                    active_sample_count: obj.active_sample_count,
                    bounds_min_m: obj.bounds_min_m,
                    bounds_max_m: obj.bounds_max_m,
                    native_grid_shape: doc.grid_cells,
                    native_cell_size_m: doc.cell_size_m,
                })
                .collect();
            let regions: Vec<TargetCatalogRegionEntry> = doc
                .regions
                .iter()
                .map(|r| TargetCatalogRegionEntry {
                    region_id: r.region_id.clone(),
                    object_id: r.object_id.clone(),
                    name: r.name.clone(),
                    active_sample_count: r.active_sample_count,
                    bounds_min_m: r.bounds_min_m,
                    bounds_max_m: r.bounds_max_m,
                })
                .collect();
            let mut allowed_kinds = vec![
                AnalysisTargetKind::EntireMagneticDomain,
                AnalysisTargetKind::AllRecordedSamples,
                AnalysisTargetKind::CustomSelection,
            ];
            if !objects.is_empty() {
                allowed_kinds.push(AnalysisTargetKind::Ferromagnet);
            }
            if !regions.is_empty() {
                allowed_kinds.push(AnalysisTargetKind::Region);
            }
            let supports_physical_roi = doc.origin_m.is_some();
            let method_support = build_method_support_matrix(
                TargetDiscretizationKind::Fdm,
                &allowed_kinds,
                true,
                supports_physical_roi,
                layout.nz > 1,
                layout.nx,
                layout.ny,
            );
            return TrajectoryTargetCatalog {
                discretization: TargetDiscretizationKind::Fdm,
                domain_source: "zarr_target_domains".to_string(),
                has_verified_magnetic_domain: true,
                topology_fingerprint: doc.topology_fingerprint.clone(),
                region_legend_fingerprint: doc.region_legend_fingerprint.clone(),
                coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
                origin_m: doc.origin_m,
                bounds_min_m: doc.bounds_min_m,
                bounds_max_m: doc.bounds_max_m,
                total_sample_count: total_samples,
                magnetic_sample_count: doc.magnetic_sample_count,
                default_target_kind: AnalysisTargetKind::EntireMagneticDomain,
                allowed_target_kinds: allowed_kinds,
                supports_index_roi: true,
                supports_physical_roi,
                supports_z_slice: layout.nz > 1,
                objects,
                regions,
                method_support,
                warnings: Vec::new(),
            };
        }
    }

    // Legacy archive fallback without `target_domains.json`
    let _ = source;
    let origin_m = read_verified_origin_m(primary, index, None);
    let bounds = origin_m.map(|o| {
        (
            o,
            [
                o[0] + layout.nx as f64 * cell_size_m[0],
                o[1] + layout.ny as f64 * cell_size_m[1],
                o[2] + layout.nz as f64 * cell_size_m[2],
            ],
        )
    });
    let discretization = if total_samples > 1 {
        TargetDiscretizationKind::Fdm
    } else {
        TargetDiscretizationKind::SampleOnly
    };
    let allowed_kinds = vec![AnalysisTargetKind::AllRecordedSamples];
    let supports_index_roi = layout.nx > 1 || layout.ny > 1;
    let supports_physical_roi = origin_m.is_some();
    let supports_z_slice = layout.nz > 1;
    let method_support = build_method_support_matrix(
        discretization,
        &allowed_kinds,
        supports_index_roi,
        supports_physical_roi,
        supports_z_slice,
        layout.nx,
        layout.ny,
    );
    TrajectoryTargetCatalog {
        discretization,
        domain_source: "legacy_samples_only".to_string(),
        has_verified_magnetic_domain: false,
        topology_fingerprint: super::lookup_attr_value(primary, index, &["topology_fingerprint"])
            .and_then(Value::as_str)
            .map(str::to_owned),
        region_legend_fingerprint: None,
        coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
        origin_m,
        bounds_min_m: bounds.map(|b| b.0),
        bounds_max_m: bounds.map(|b| b.1),
        total_sample_count: total_samples,
        magnetic_sample_count: total_samples,
        default_target_kind: AnalysisTargetKind::AllRecordedSamples,
        allowed_target_kinds: allowed_kinds,
        supports_index_roi,
        supports_physical_roi,
        supports_z_slice,
        objects: Vec::new(),
        regions: Vec::new(),
        method_support,
        warnings: vec![
            "Archive has no verified target_domains.json; only all_recorded_samples is permitted.".to_string(),
        ],
    }
}

fn validate_physical_roi_box(
    roi_box: &PhysicalRoiBoxM,
    scope_frame: TargetCoordinateFrame,
    object_bounds: Option<([f64; 3], [f64; 3])>,
) -> Result<([f64; 3], [f64; 3]), ApiError> {
    if roi_box.coordinate_frame != scope_frame
        && scope_frame != TargetCoordinateFrame::WorldCartesianM
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "coordinate_frame_mismatch",
            "physical_roi_m.coordinate_frame disagrees with target_scope.coordinate_frame.",
        ));
    }
    for ax in 0..3 {
        let lo = roi_box.min_m[ax];
        let hi = roi_box.max_m[ax];
        if !lo.is_finite() || !hi.is_finite() || lo >= hi {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_physical_roi",
                format!(
                    "physical_roi_m axis {ax} must satisfy finite min_m < max_m (got [{lo}, {hi}])."
                ),
            ));
        }
    }
    match roi_box.coordinate_frame {
        TargetCoordinateFrame::WorldCartesianM => Ok((roi_box.min_m, roi_box.max_m)),
        TargetCoordinateFrame::ObjectLocalM => {
            let Some((obj_min, obj_max)) = object_bounds else {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "coordinate_frame_mismatch",
                    "object_local_m physical ROI requires a reference_object_id or target object_id with verified bounds.",
                ));
            };
            let center = [
                0.5 * (obj_min[0] + obj_max[0]),
                0.5 * (obj_min[1] + obj_max[1]),
                0.5 * (obj_min[2] + obj_max[2]),
            ];
            Ok((
                [
                    center[0] + roi_box.min_m[0],
                    center[1] + roi_box.min_m[1],
                    center[2] + roi_box.min_m[2],
                ],
                [
                    center[0] + roi_box.max_m[0],
                    center[1] + roi_box.max_m[1],
                    center[2] + roi_box.max_m[2],
                ],
            ))
        }
    }
}

fn sha256_mask_u8(mask: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"fullmag.target_mask_u8.v1|");
    hasher.update((mask.len() as u64).to_le_bytes());
    hasher.update(mask);
    format!("sha256:{:x}", hasher.finalize())
}

fn sha256_weights_f64(weights: &[f64]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"fullmag.target_weights_f64.v1|");
    hasher.update((weights.len() as u64).to_le_bytes());
    for &w in weights {
        let canonical = if w == 0.0 { 0.0f64.to_bits() } else { w.to_bits() };
        hasher.update(canonical.to_le_bytes());
    }
    format!("sha256:{:x}", hasher.finalize())
}

fn verify_requested_fingerprint(
    requested: Option<&str>,
    actual: Option<&str>,
    fem_mesh: Option<&fullmag_runner::FemMeshPayload>,
) -> Result<(), ApiError> {
    let Some(req_fp) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let Some(act_fp) = actual else {
        return Err(ApiError::conflict_with_code(
            "topology_fingerprint_mismatch",
            "target_scope specifies topology_fingerprint, but the archive has no verified topology fingerprint.",
        ));
    };
    let matches = if let Some(mesh) = fem_mesh {
        fem_mesh_matches_fingerprint(mesh, act_fp, req_fp)
    } else {
        act_fp == req_fp
            || act_fp.strip_prefix("sha256:") == req_fp.strip_prefix("sha256:")
    };
    if !matches {
        return Err(ApiError::conflict_with_code(
            "topology_fingerprint_mismatch",
            format!(
                "Requested topology_fingerprint '{req_fp}' does not match archive topology '{act_fp}'."
            ),
        ));
    }
    Ok(())
}

// ============================================================================
// Exact 3D Convex Half-Space Clipping & FEM Element Lumped-Volume Quadrature
// ============================================================================

#[inline]
fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn add3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
fn scale3(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
fn dot3_f(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross3_f(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn tet_signed_vol6(v0: [f64; 3], v1: [f64; 3], v2: [f64; 3], v3: [f64; 3]) -> f64 {
    dot3_f(sub3(v1, v0), cross3_f(sub3(v2, v0), sub3(v3, v0)))
}

#[inline]
fn dist_sq3(a: [f64; 3], b: [f64; 3]) -> f64 {
    let d = sub3(a, b);
    dot3_f(d, d)
}

fn dedup_points(pts: Vec<[f64; 3]>, eps: f64) -> Vec<[f64; 3]> {
    let eps2 = eps * eps;
    let mut unique: Vec<[f64; 3]> = Vec::with_capacity(pts.len());
    for p in pts {
        if !unique.iter().any(|&q| dist_sq3(p, q) <= eps2) {
            unique.push(p);
        }
    }
    unique
}

fn clip_convex_polyhedron_plane(
    faces: Vec<Vec<[f64; 3]>>,
    normal: [f64; 3],
    d: f64,
    eps: f64,
) -> Vec<Vec<[f64; 3]>> {
    // Classify all polyhedron vertices relative to the half-space `normal . x <= d`.
    // For a convex polyhedron:
    // - If no vertex is strictly outside (`s > eps`), the entire polyhedron already lies
    //   inside the half-space; return `faces` unchanged without emitting a duplicate cap!
    // - If no vertex is strictly inside (`s < -eps`), the intersection has zero volume.
    let mut has_strictly_inside = false;
    let mut has_strictly_outside = false;
    for poly in &faces {
        for &p in poly {
            let s = dot3_f(normal, p) - d;
            if s < -eps {
                has_strictly_inside = true;
            } else if s > eps {
                has_strictly_outside = true;
            }
        }
    }
    if !has_strictly_outside {
        return faces;
    }
    if !has_strictly_inside {
        return Vec::new();
    }

    let eps2 = eps * eps;
    let mut new_faces: Vec<Vec<[f64; 3]>> = Vec::with_capacity(faces.len() + 1);
    let mut cap_points: Vec<[f64; 3]> = Vec::new();

    for poly in faces {
        let m = poly.len();
        if m < 3 {
            continue;
        }
        let mut poly_has_strictly_inside = false;
        let mut out_poly: Vec<[f64; 3]> = Vec::with_capacity(m + 2);
        for i in 0..m {
            let a = poly[i];
            let b = poly[(i + 1) % m];
            let sa = dot3_f(normal, a) - d;
            let sb = dot3_f(normal, b) - d;
            let in_a = sa <= eps;

            if sa < -eps {
                poly_has_strictly_inside = true;
            }
            if sa.abs() <= eps {
                cap_points.push(a);
            }
            if in_a {
                if out_poly.last().is_none_or(|&prev| dist_sq3(prev, a) > eps2) {
                    out_poly.push(a);
                }
            }
            if (sa > eps && sb < -eps) || (sa < -eps && sb > eps) {
                let denom = sa - sb;
                if denom.abs() > 1.0e-300 {
                    let t = (sa / denom).clamp(0.0, 1.0);
                    let p = [
                        a[0] + t * (b[0] - a[0]),
                        a[1] + t * (b[1] - a[1]),
                        a[2] + t * (b[2] - a[2]),
                    ];
                    if out_poly.last().is_none_or(|&prev| dist_sq3(prev, p) > eps2) {
                        out_poly.push(p);
                    }
                    cap_points.push(p);
                }
            }
        }
        if out_poly.len() >= 2 && dist_sq3(*out_poly.first().unwrap(), *out_poly.last().unwrap()) <= eps2 {
            out_poly.pop();
        }
        if poly_has_strictly_inside && out_poly.len() >= 3 {
            new_faces.push(out_poly);
        }
    }

    // Build outward-oriented cap face on plane normal . x = d
    let mut cap = dedup_points(cap_points, eps);
    if cap.len() >= 3 {
        let mut centroid = [0.0f64; 3];
        for &p in &cap {
            centroid = add3(centroid, p);
        }
        centroid = scale3(centroid, 1.0 / (cap.len() as f64));

        // Orthonormal basis (u, v) on the plane such that u x v = +normal
        let ref_axis = if normal[0].abs() < 0.8 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let u_raw = cross3_f(normal, ref_axis);
        let u_len = dot3_f(u_raw, u_raw).sqrt();
        if u_len > 1.0e-15 {
            let u = scale3(u_raw, 1.0 / u_len);
            let v = cross3_f(normal, u);
            cap.sort_by(|&pa, &pb| {
                let da = sub3(pa, centroid);
                let db = sub3(pb, centroid);
                let ang_a = dot3_f(da, v).atan2(dot3_f(da, u));
                let ang_b = dot3_f(db, v).atan2(dot3_f(db, u));
                ang_a.total_cmp(&ang_b)
            });
            // Check non-zero cap area
            let mut area2 = 0.0f64;
            for k in 1..(cap.len() - 1) {
                let c = cross3_f(sub3(cap[k], cap[0]), sub3(cap[k + 1], cap[0]));
                area2 += dot3_f(c, normal);
            }
            if area2 > eps2 {
                new_faces.push(cap);
            }
        }
    }

    new_faces
}

/// Exact 3D convex half-space clipping of a tetrahedron against `[box_min, box_max]`.
/// Returns disjoint sub-tetrahedra whose union equals `tet ∩ box` to machine precision.
pub(super) fn clip_tet_to_box(
    verts: [[f64; 3]; 4],
    box_min: [f64; 3],
    box_max: [f64; 3],
) -> Vec<[[f64; 3]; 4]> {
    let mut v = verts;
    let vol6 = tet_signed_vol6(v[0], v[1], v[2], v[3]);
    if !vol6.is_finite() || vol6.abs() <= 1.0e-48 {
        return Vec::new();
    }
    if vol6 < 0.0 {
        v.swap(2, 3);
    }

    // Fast AABB disjoint / containment checks
    let mut tmin = [f64::INFINITY; 3];
    let mut tmax = [f64::NEG_INFINITY; 3];
    for p in &v {
        for ax in 0..3 {
            tmin[ax] = tmin[ax].min(p[ax]);
            tmax[ax] = tmax[ax].max(p[ax]);
        }
    }
    for ax in 0..3 {
        if tmax[ax] <= box_min[ax] || tmin[ax] >= box_max[ax] {
            return Vec::new();
        }
    }
    let fully_inside = (0..3).all(|ax| tmin[ax] >= box_min[ax] && tmax[ax] <= box_max[ax]);
    if fully_inside {
        return vec![v];
    }

    let diag = ((tmax[0] - tmin[0]).powi(2)
        + (tmax[1] - tmin[1]).powi(2)
        + (tmax[2] - tmin[2]).powi(2))
    .sqrt()
    .max(1.0e-18);
    let eps = diag * 1.0e-11;

    // 4 outward-oriented faces of positively oriented tetrahedron
    let mut faces: Vec<Vec<[f64; 3]>> = vec![
        vec![v[0], v[2], v[1]],
        vec![v[0], v[1], v[3]],
        vec![v[0], v[3], v[2]],
        vec![v[1], v[2], v[3]],
    ];

    let planes: [([f64; 3], f64); 6] = [
        ([-1.0, 0.0, 0.0], -box_min[0]),
        ([1.0, 0.0, 0.0], box_max[0]),
        ([0.0, -1.0, 0.0], -box_min[1]),
        ([0.0, 1.0, 0.0], box_max[1]),
        ([0.0, 0.0, -1.0], -box_min[2]),
        ([0.0, 0.0, 1.0], box_max[2]),
    ];

    for (n, d) in planes {
        faces = clip_convex_polyhedron_plane(faces, n, d, eps);
        if faces.len() < 4 {
            return Vec::new();
        }
    }

    let mut all_verts = Vec::new();
    for f in &faces {
        all_verts.extend(f.iter().copied());
    }
    let unique = dedup_points(all_verts, eps);
    if unique.len() < 4 {
        return Vec::new();
    }
    let mut center = [0.0f64; 3];
    for &p in &unique {
        center = add3(center, p);
    }
    center = scale3(center, 1.0 / (unique.len() as f64));

    let vol_tol = vol6.abs() * 1.0e-14;
    let mut sub_tets = Vec::new();
    for f in &faces {
        if f.len() < 3 {
            continue;
        }
        let p0 = f[0];
        for k in 1..(f.len() - 1) {
            let p1 = f[k];
            let p2 = f[k + 1];
            let sv6 = tet_signed_vol6(center, p0, p1, p2);
            if sv6.abs() > vol_tol {
                sub_tets.push([center, p0, p1, p2]);
            }
        }
    }
    sub_tets
}

fn invert_3x3(m: [[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let c00 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
    let c01 = -(m[1][0] * m[2][2] - m[1][2] * m[2][0]);
    let c02 = m[1][0] * m[2][1] - m[1][1] * m[2][0];
    let det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
    if !det.is_finite() || det.abs() <= 1.0e-48 {
        return None;
    }
    let inv_det = 1.0 / det;
    let c10 = -(m[0][1] * m[2][2] - m[0][2] * m[2][1]);
    let c11 = m[0][0] * m[2][2] - m[0][2] * m[2][0];
    let c12 = -(m[0][0] * m[2][1] - m[0][1] * m[2][0]);
    let c20 = m[0][1] * m[1][2] - m[0][2] * m[1][1];
    let c21 = -(m[0][0] * m[1][2] - m[0][2] * m[1][0]);
    let c22 = m[0][0] * m[1][1] - m[0][1] * m[1][0];
    Some([
        [c00 * inv_det, c10 * inv_det, c20 * inv_det],
        [c01 * inv_det, c11 * inv_det, c21 * inv_det],
        [c02 * inv_det, c12 * inv_det, c22 * inv_det],
    ])
}

/// Barycentric coordinates of point `p` inside tetrahedron `tet = [v0, v1, v2, v3]`.
fn tet_barycentric(tet: [[f64; 3]; 4], inv_mat: [[f64; 3]; 3], p: [f64; 3]) -> [f64; 4] {
    let r = sub3(p, tet[0]);
    let l1 = inv_mat[0][0] * r[0] + inv_mat[0][1] * r[1] + inv_mat[0][2] * r[2];
    let l2 = inv_mat[1][0] * r[0] + inv_mat[1][1] * r[1] + inv_mat[1][2] * r[2];
    let l3 = inv_mat[2][0] * r[0] + inv_mat[2][1] * r[1] + inv_mat[2][2] * r[2];
    let l0 = 1.0 - l1 - l2 - l3;
    let clamped = [
        l0.clamp(0.0, 1.0),
        l1.clamp(0.0, 1.0),
        l2.clamp(0.0, 1.0),
        l3.clamp(0.0, 1.0),
    ];
    let sum = clamped[0] + clamped[1] + clamped[2] + clamped[3];
    if sum > 1.0e-15 {
        [
            clamped[0] / sum,
            clamped[1] / sum,
            clamped[2] / sum,
            clamped[3] / sum,
        ]
    } else {
        [0.25; 4]
    }
}

fn tet_edge_matrix_inv(tet: [[f64; 3]; 4]) -> Option<[[f64; 3]; 3]> {
    let e1 = sub3(tet[1], tet[0]);
    let e2 = sub3(tet[2], tet[0]);
    let e3 = sub3(tet[3], tet[0]);
    // Columns are e1, e2, e3 -> row r is [e1[r], e2[r], e3[r]]
    invert_3x3([
        [e1[0], e2[0], e3[0]],
        [e1[1], e2[1], e3[1]],
        [e1[2], e2[2], e3[2]],
    ])
}

/// 18-point positive-weight Gauss-Legendre Duffy quadrature rule on the reference
/// tetrahedron, exact for all polynomials up to degree 3 (and strictly positive).
fn duffy_deg3_tet_rule() -> [([f64; 4], f64); 18] {
    const SQRT35: f64 = 0.774_596_669_241_483_4;
    const INV_SQRT3: f64 = 0.577_350_269_189_625_7;
    const GL3_X: [f64; 3] = [0.5 * (1.0 - SQRT35), 0.5, 0.5 * (1.0 + SQRT35)];
    const GL3_W: [f64; 3] = [5.0 / 18.0, 8.0 / 18.0, 5.0 / 18.0];
    const GL2_X: [f64; 2] = [0.5 * (1.0 - INV_SQRT3), 0.5 * (1.0 + INV_SQRT3)];
    const GL2_W: [f64; 2] = [0.5, 0.5];

    let mut out = [([0.25; 4], 0.0); 18];
    let mut idx = 0usize;
    for iu in 0..3 {
        let u = GL3_X[iu];
        let wu = GL3_W[iu];
        let one_u = 1.0 - u;
        for iv in 0..3 {
            let v = GL3_X[iv];
            let wv = GL3_W[iv];
            let one_v = 1.0 - v;
            for iw in 0..2 {
                let w = GL2_X[iw];
                let ww = GL2_W[iw];
                let r = u;
                let s = one_u * v;
                let t = one_u * one_v * w;
                let l0 = 1.0 - r - s - t;
                let weight = 6.0 * wu * wv * ww * one_u * one_u * one_v;
                out[idx] = ([l0, r, s, t], weight);
                idx += 1;
            }
        }
    }
    out
}

fn prism6_unclipped_nodal_volumes(coords: &[[f64; 3]; 6]) -> [f64; 6] {
    const A1: f64 = 0.816_847_572_980_459;
    const B1: f64 = 0.091_576_213_509_771;
    const W1: f64 = 0.109_951_743_655_322;
    const A2: f64 = 0.108_103_018_168_070;
    const B2: f64 = 0.445_948_490_915_965;
    const W2: f64 = 0.223_381_589_678_011;
    const TRI_BARY: [[f64; 3]; 6] = [
        [A1, B1, B1],
        [B1, A1, B1],
        [B1, B1, A1],
        [A2, B2, B2],
        [B2, A2, B2],
        [B2, B2, A2],
    ];
    const TRI_W: [f64; 6] = [W1, W1, W1, W2, W2, W2];
    const Z_SQRT35: f64 = 0.774_596_669_241_483_4;
    const ZETA_PTS: [f64; 3] = [-Z_SQRT35, 0.0, Z_SQRT35];
    const ZETA_W: [f64; 3] = [5.0 / 9.0, 8.0 / 9.0, 5.0 / 9.0];

    let mut lumped = [0.0f64; 6];
    for (ti, &[l0, l1, l2]) in TRI_BARY.iter().enumerate() {
        for (zi, &zeta) in ZETA_PTS.iter().enumerate() {
            let zm = 0.5 * (1.0 - zeta);
            let zp = 0.5 * (1.0 + zeta);
            let phi = [l0 * zm, l1 * zm, l2 * zm, l0 * zp, l1 * zp, l2 * zp];
            let dphi = [
                [-zm, -zm, -0.5 * l0],
                [zm, 0.0, -0.5 * l1],
                [0.0, zm, -0.5 * l2],
                [-zp, -zp, 0.5 * l0],
                [zp, 0.0, 0.5 * l1],
                [0.0, zp, 0.5 * l2],
            ];
            let mut jac = [[0.0f64; 3]; 3];
            for k in 0..6 {
                for row in 0..3 {
                    for col in 0..3 {
                        jac[row][col] += coords[k][row] * dphi[k][col];
                    }
                }
            }
            let det = jac[0][0] * (jac[1][1] * jac[2][2] - jac[1][2] * jac[2][1])
                - jac[0][1] * (jac[1][0] * jac[2][2] - jac[1][2] * jac[2][0])
                + jac[0][2] * (jac[1][0] * jac[2][1] - jac[1][1] * jac[2][0]);
            let dvol = det.abs() * (0.5 * TRI_W[ti] * ZETA_W[zi]);
            for k in 0..6 {
                lumped[k] += dvol * phi[k];
            }
        }
    }
    lumped
}

fn hex8_unclipped_nodal_volumes(coords: &[[f64; 3]; 8]) -> [f64; 8] {
    const G: f64 = 0.577_350_269_189_625_7;
    const GP: [f64; 2] = [-G, G];
    const SIGNS: [[f64; 3]; 8] = [
        [-1.0, -1.0, -1.0],
        [1.0, -1.0, -1.0],
        [1.0, 1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, -1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
    ];
    let mut lumped = [0.0f64; 8];
    for &xi in &GP {
        for &eta in &GP {
            for &zeta in &GP {
                let mut phi = [0.0f64; 8];
                let mut jac = [[0.0f64; 3]; 3];
                for k in 0..8 {
                    let [sx, sy, sz] = SIGNS[k];
                    let fx = 1.0 + sx * xi;
                    let fy = 1.0 + sy * eta;
                    let fz = 1.0 + sz * zeta;
                    phi[k] = 0.125 * fx * fy * fz;
                    let dphi = [
                        0.125 * sx * fy * fz,
                        0.125 * fx * sy * fz,
                        0.125 * fx * fy * sz,
                    ];
                    for row in 0..3 {
                        for col in 0..3 {
                            jac[row][col] += coords[k][row] * dphi[col];
                        }
                    }
                }
                let det = jac[0][0] * (jac[1][1] * jac[2][2] - jac[1][2] * jac[2][1])
                    - jac[0][1] * (jac[1][0] * jac[2][2] - jac[1][2] * jac[2][0])
                    + jac[0][2] * (jac[1][0] * jac[2][1] - jac[1][1] * jac[2][0]);
                let dvol = det.abs();
                for k in 0..8 {
                    lumped[k] += dvol * phi[k];
                }
            }
        }
    }
    lumped
}

#[inline]
fn prism6_phi(xi_ref: [f64; 3]) -> [f64; 6] {
    let l1 = xi_ref[0].clamp(0.0, 1.0);
    let l2 = xi_ref[1].clamp(0.0, 1.0);
    let l0 = (1.0 - l1 - l2).clamp(0.0, 1.0);
    let zm = 0.5 * (1.0 - xi_ref[2].clamp(-1.0, 1.0));
    let zp = 0.5 * (1.0 + xi_ref[2].clamp(-1.0, 1.0));
    let raw = [l0 * zm, l1 * zm, l2 * zm, l0 * zp, l1 * zp, l2 * zp];
    let s: f64 = raw.iter().sum();
    if s > 1.0e-15 {
        raw.map(|v| v / s)
    } else {
        [1.0 / 6.0; 6]
    }
}

#[inline]
fn hex8_phi(xi_ref: [f64; 3]) -> [f64; 8] {
    const SIGNS: [[f64; 3]; 8] = [
        [-1.0, -1.0, -1.0],
        [1.0, -1.0, -1.0],
        [1.0, 1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, -1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
    ];
    let xi = xi_ref[0].clamp(-1.0, 1.0);
    let eta = xi_ref[1].clamp(-1.0, 1.0);
    let zeta = xi_ref[2].clamp(-1.0, 1.0);
    let mut raw = [0.0f64; 8];
    let mut s = 0.0f64;
    for k in 0..8 {
        let [sx, sy, sz] = SIGNS[k];
        let v = (0.125 * (1.0 + sx * xi) * (1.0 + sy * eta) * (1.0 + sz * zeta)).max(0.0);
        raw[k] = v;
        s += v;
    }
    if s > 1.0e-15 {
        raw.map(|v| v / s)
    } else {
        [0.125; 8]
    }
}

/// Integrate parent shape functions on a clipped sub-tetrahedron using symmetric
/// reference-coordinate sub-tetrahedra and positive degree-3 Duffy quadrature.
fn integrate_subtet_clipped<const N: usize>(
    sub_tet: [[f64; 3]; 4],
    sub_ref: [[f64; 3]; 4],
    roi_box: ([f64; 3], [f64; 3]),
    eval_phi: impl Fn([f64; 3]) -> [f64; N],
    out_weights: &mut [f64; N],
) -> f64 {
    let Some(inv_mat) = tet_edge_matrix_inv(sub_tet) else {
        return 0.0;
    };
    let clipped = clip_tet_to_box(sub_tet, roi_box.0, roi_box.1);
    if clipped.is_empty() {
        return 0.0;
    }
    let rule = duffy_deg3_tet_rule();
    let mut total_vol = 0.0f64;
    for qtet in clipped {
        let vol = tet_signed_vol6(qtet[0], qtet[1], qtet[2], qtet[3]).abs() / 6.0;
        if vol <= 0.0 || !vol.is_finite() {
            continue;
        }
        total_vol += vol;
        let mut qref = [[0.0f64; 3]; 4];
        for r in 0..4 {
            let bary = tet_barycentric(sub_tet, inv_mat, qtet[r]);
            for ax in 0..3 {
                qref[r][ax] = bary[0] * sub_ref[0][ax]
                    + bary[1] * sub_ref[1][ax]
                    + bary[2] * sub_ref[2][ax]
                    + bary[3] * sub_ref[3][ax];
            }
        }
        for (ql, qw) in rule {
            let mut xi = [0.0f64; 3];
            for ax in 0..3 {
                xi[ax] = ql[0] * qref[0][ax]
                    + ql[1] * qref[1][ax]
                    + ql[2] * qref[2][ax]
                    + ql[3] * qref[3][ax];
            }
            let phi = eval_phi(xi);
            let dvol = vol * qw;
            for a in 0..N {
                out_weights[a] += dvol * phi[a];
            }
        }
    }
    total_vol
}

/// Compute exact (or degree-3 positive quadrature) lumped nodal volume weights for
/// a selected FEM element submesh optionally intersected with a physical ROI box.
pub(super) fn compute_fem_target_weights(
    mesh: &fullmag_runner::FemMeshPayload,
    selected_elements: &[usize],
    physical_roi_world: Option<([f64; 3], [f64; 3])>,
) -> Result<FemClippedWeights, ApiError> {
    let n_nodes = mesh.nodes.len();
    let mut raw_volumes = vec![0.0f64; n_nodes];
    let mut intersected_element_count = 0usize;
    let mut clipped_element_count = 0usize;

    for &eidx in selected_elements {
        let Some(&cell_type) = mesh.cells.types.get(eidx) else {
            continue;
        };
        let Some(elem_nodes) = mesh.cells.item_nodes(eidx) else {
            continue;
        };
        if elem_nodes.len() != cell_type.arity() {
            continue;
        }
        let mut emin = [f64::INFINITY; 3];
        let mut emax = [f64::NEG_INFINITY; 3];
        for &nid in elem_nodes {
            let Some(p) = mesh.nodes.get(nid as usize) else {
                return Err(ApiError::conflict("FEM element references out-of-bounds node index."));
            };
            for ax in 0..3 {
                emin[ax] = emin[ax].min(p[ax]);
                emax[ax] = emax[ax].max(p[ax]);
            }
        }

        let is_clipped = if let Some((bmin, bmax)) = physical_roi_world {
            if (0..3).any(|ax| emax[ax] <= bmin[ax] || emin[ax] >= bmax[ax]) {
                continue;
            }
            !(0..3).all(|ax| emin[ax] >= bmin[ax] && emax[ax] <= bmax[ax])
        } else {
            false
        };

        let elem_vol: f64 = match cell_type {
            FemCellTypeIR::Tet4 => {
                let coords = [
                    mesh.nodes[elem_nodes[0] as usize],
                    mesh.nodes[elem_nodes[1] as usize],
                    mesh.nodes[elem_nodes[2] as usize],
                    mesh.nodes[elem_nodes[3] as usize],
                ];
                if !is_clipped {
                    let vol = tet_signed_vol6(coords[0], coords[1], coords[2], coords[3]).abs() / 6.0;
                    if vol > 0.0 && vol.is_finite() {
                        let quarter = vol * 0.25;
                        for &nid in elem_nodes {
                            raw_volumes[nid as usize] += quarter;
                        }
                        vol
                    } else {
                        0.0
                    }
                } else {
                    let (bmin, bmax) = physical_roi_world.unwrap();
                    let Some(inv_mat) = tet_edge_matrix_inv(coords) else {
                        continue;
                    };
                    let clipped = clip_tet_to_box(coords, bmin, bmax);
                    let mut acc_vol = 0.0f64;
                    for qtet in clipped {
                        let vol = tet_signed_vol6(qtet[0], qtet[1], qtet[2], qtet[3]).abs() / 6.0;
                        if vol <= 0.0 || !vol.is_finite() {
                            continue;
                        }
                        acc_vol += vol;
                        let centroid = [
                            0.25 * (qtet[0][0] + qtet[1][0] + qtet[2][0] + qtet[3][0]),
                            0.25 * (qtet[0][1] + qtet[1][1] + qtet[2][1] + qtet[3][1]),
                            0.25 * (qtet[0][2] + qtet[1][2] + qtet[2][2] + qtet[3][2]),
                        ];
                        let bary = tet_barycentric(coords, inv_mat, centroid);
                        for a in 0..4 {
                            raw_volumes[elem_nodes[a] as usize] += vol * bary[a];
                        }
                    }
                    acc_vol
                }
            }
            FemCellTypeIR::Prism6 => {
                let coords = [
                    mesh.nodes[elem_nodes[0] as usize],
                    mesh.nodes[elem_nodes[1] as usize],
                    mesh.nodes[elem_nodes[2] as usize],
                    mesh.nodes[elem_nodes[3] as usize],
                    mesh.nodes[elem_nodes[4] as usize],
                    mesh.nodes[elem_nodes[5] as usize],
                ];
                if !is_clipped {
                    let lumped = prism6_unclipped_nodal_volumes(&coords);
                    let mut v = 0.0;
                    for a in 0..6 {
                        if lumped[a] > 0.0 && lumped[a].is_finite() {
                            raw_volumes[elem_nodes[a] as usize] += lumped[a];
                            v += lumped[a];
                        }
                    }
                    v
                } else {
                    let roi = physical_roi_world.unwrap();
                    const REF_V: [[f64; 3]; 6] = [
                        [0.0, 0.0, -1.0],
                        [1.0, 0.0, -1.0],
                        [0.0, 1.0, -1.0],
                        [0.0, 0.0, 1.0],
                        [1.0, 0.0, 1.0],
                        [0.0, 1.0, 1.0],
                    ];
                    let center = scale3(
                        coords.iter().copied().fold([0.0; 3], add3),
                        1.0 / 6.0,
                    );
                    let center_ref = [1.0 / 3.0, 1.0 / 3.0, 0.0];
                    let mut local_w = [0.0f64; 6];
                    let mut acc_vol = 0.0;
                    // 2 triangular faces -> 2 sub-tets
                    for [i0, i1, i2] in [[0usize, 1, 2], [3, 5, 4]] {
                        acc_vol += integrate_subtet_clipped(
                            [coords[i0], coords[i1], coords[i2], center],
                            [REF_V[i0], REF_V[i1], REF_V[i2], center_ref],
                            roi,
                            prism6_phi,
                            &mut local_w,
                        );
                    }
                    // 3 quad faces -> 4 symmetric sub-tets each (12 sub-tets)
                    for quad in [[0usize, 1, 4, 3], [1, 2, 5, 4], [2, 0, 3, 5]] {
                        let fc = scale3(
                            quad.iter().map(|&k| coords[k]).fold([0.0; 3], add3),
                            0.25,
                        );
                        let fc_ref = scale3(
                            quad.iter().map(|&k| REF_V[k]).fold([0.0; 3], add3),
                            0.25,
                        );
                        for e in 0..4 {
                            let ia = quad[e];
                            let ib = quad[(e + 1) % 4];
                            acc_vol += integrate_subtet_clipped(
                                [coords[ia], coords[ib], fc, center],
                                [REF_V[ia], REF_V[ib], fc_ref, center_ref],
                                roi,
                                prism6_phi,
                                &mut local_w,
                            );
                        }
                    }
                    for a in 0..6 {
                        raw_volumes[elem_nodes[a] as usize] += local_w[a];
                    }
                    acc_vol
                }
            }
            FemCellTypeIR::Pyramid5 => {
                let coords = [
                    mesh.nodes[elem_nodes[0] as usize],
                    mesh.nodes[elem_nodes[1] as usize],
                    mesh.nodes[elem_nodes[2] as usize],
                    mesh.nodes[elem_nodes[3] as usize],
                    mesh.nodes[elem_nodes[4] as usize],
                ];
                // Symmetric 4-tetrahedron decomposition around base centroid (diagonal-invariant).
                // On each sub-tet (v_a, v_b, base_center, apex), parent basis values at base_center are
                // [0.25, 0.25, 0.25, 0.25, 0.0], matching the exact analytic pyramid nodal integral.
                let base_c = scale3(
                    add3(add3(coords[0], coords[1]), add3(coords[2], coords[3])),
                    0.25,
                );
                let apex = coords[4];
                let mut acc_vol = 0.0f64;
                for e in 0..4 {
                    let ia = e;
                    let ib = (e + 1) % 4;
                    let sub_tet = [coords[ia], coords[ib], base_c, apex];
                    if !is_clipped {
                        let vol = tet_signed_vol6(sub_tet[0], sub_tet[1], sub_tet[2], sub_tet[3]).abs() / 6.0;
                        if vol <= 0.0 || !vol.is_finite() {
                            continue;
                        }
                        acc_vol += vol;
                        // Centroid barycentric coords are (0.25, 0.25, 0.25, 0.25):
                        // l_ia = 0.25 + 0.25*0.25, l_ib = 0.25 + 0.25*0.25, other two base = 0.25*0.25, apex = 0.25
                        raw_volumes[elem_nodes[ia] as usize] += vol * 0.25;
                        raw_volumes[elem_nodes[ib] as usize] += vol * 0.25;
                        for b in 0..4 {
                            raw_volumes[elem_nodes[b] as usize] += vol * 0.0625;
                        }
                        raw_volumes[elem_nodes[4] as usize] += vol * 0.25;
                    } else {
                        let (bmin, bmax) = physical_roi_world.unwrap();
                        let Some(inv_mat) = tet_edge_matrix_inv(sub_tet) else {
                            continue;
                        };
                        let clipped = clip_tet_to_box(sub_tet, bmin, bmax);
                        for qtet in clipped {
                            let vol = tet_signed_vol6(qtet[0], qtet[1], qtet[2], qtet[3]).abs() / 6.0;
                            if vol <= 0.0 || !vol.is_finite() {
                                continue;
                            }
                            acc_vol += vol;
                            let centroid = [
                                0.25 * (qtet[0][0] + qtet[1][0] + qtet[2][0] + qtet[3][0]),
                                0.25 * (qtet[0][1] + qtet[1][1] + qtet[2][1] + qtet[3][1]),
                                0.25 * (qtet[0][2] + qtet[1][2] + qtet[2][2] + qtet[3][2]),
                            ];
                            let bary = tet_barycentric(sub_tet, inv_mat, centroid);
                            raw_volumes[elem_nodes[ia] as usize] += vol * bary[0];
                            raw_volumes[elem_nodes[ib] as usize] += vol * bary[1];
                            let base_share = vol * bary[2] * 0.25;
                            for b in 0..4 {
                                raw_volumes[elem_nodes[b] as usize] += base_share;
                            }
                            raw_volumes[elem_nodes[4] as usize] += vol * bary[3];
                        }
                    }
                }
                acc_vol
            }
            FemCellTypeIR::Hex8 => {
                let coords = [
                    mesh.nodes[elem_nodes[0] as usize],
                    mesh.nodes[elem_nodes[1] as usize],
                    mesh.nodes[elem_nodes[2] as usize],
                    mesh.nodes[elem_nodes[3] as usize],
                    mesh.nodes[elem_nodes[4] as usize],
                    mesh.nodes[elem_nodes[5] as usize],
                    mesh.nodes[elem_nodes[6] as usize],
                    mesh.nodes[elem_nodes[7] as usize],
                ];
                if !is_clipped {
                    let lumped = hex8_unclipped_nodal_volumes(&coords);
                    let mut v = 0.0;
                    for a in 0..8 {
                        if lumped[a] > 0.0 && lumped[a].is_finite() {
                            raw_volumes[elem_nodes[a] as usize] += lumped[a];
                            v += lumped[a];
                        }
                    }
                    v
                } else {
                    let roi = physical_roi_world.unwrap();
                    const REF_V: [[f64; 3]; 8] = [
                        [-1.0, -1.0, -1.0],
                        [1.0, -1.0, -1.0],
                        [1.0, 1.0, -1.0],
                        [-1.0, 1.0, -1.0],
                        [-1.0, -1.0, 1.0],
                        [1.0, -1.0, 1.0],
                        [1.0, 1.0, 1.0],
                        [-1.0, 1.0, 1.0],
                    ];
                    let center = scale3(
                        coords.iter().copied().fold([0.0; 3], add3),
                        0.125,
                    );
                    let center_ref = [0.0, 0.0, 0.0];
                    let mut local_w = [0.0f64; 8];
                    let mut acc_vol = 0.0;
                    // 6 quad faces -> 4 symmetric sub-tets each (24 sub-tets)
                    for quad in [
                        [0usize, 1, 2, 3],
                        [4, 5, 6, 7],
                        [0, 1, 5, 4],
                        [1, 2, 6, 5],
                        [2, 3, 7, 6],
                        [3, 0, 4, 7],
                    ] {
                        let fc = scale3(
                            quad.iter().map(|&k| coords[k]).fold([0.0; 3], add3),
                            0.25,
                        );
                        let fc_ref = scale3(
                            quad.iter().map(|&k| REF_V[k]).fold([0.0; 3], add3),
                            0.25,
                        );
                        for e in 0..4 {
                            let ia = quad[e];
                            let ib = quad[(e + 1) % 4];
                            acc_vol += integrate_subtet_clipped(
                                [coords[ia], coords[ib], fc, center],
                                [REF_V[ia], REF_V[ib], fc_ref, center_ref],
                                roi,
                                hex8_phi,
                                &mut local_w,
                            );
                        }
                    }
                    for a in 0..8 {
                        raw_volumes[elem_nodes[a] as usize] += local_w[a];
                    }
                    acc_vol
                }
            }
        };

        if elem_vol > 0.0 {
            intersected_element_count += 1;
            if is_clipped {
                clipped_element_count += 1;
            }
        }
    }

    let total_volume_m3: f64 = raw_volumes.iter().copied().sum();
    if !total_volume_m3.is_finite() || total_volume_m3 <= 0.0 {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "empty_target_mask",
            "Selected FEM target scope / physical_roi_m contains zero magnetic volume.",
        ));
    }

    let weight_floor = total_volume_m3 * 1.0e-15;
    let mut active_nodes = Vec::new();
    let mut clean_sum = 0.0f64;
    for (nid, vol) in raw_volumes.iter_mut().enumerate() {
        if *vol <= weight_floor {
            *vol = 0.0;
        } else {
            active_nodes.push(nid);
            clean_sum += *vol;
        }
    }
    if active_nodes.is_empty() || clean_sum <= 0.0 {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "empty_target_mask",
            "Selected FEM target scope / physical_roi_m has zero active nodes.",
        ));
    }
    let normalized_weights: Vec<f64> = raw_volumes.iter().map(|&v| v / clean_sum).collect();
    let active_set: BTreeSet<usize> = active_nodes.iter().copied().collect();
    let (mut bmin, mut bmax) = fem_bounds_from_nodes(mesh, &active_set);
    if let (Some((rmin, rmax)), Some(bn), Some(bx)) = (physical_roi_world, bmin.as_mut(), bmax.as_mut()) {
        for ax in 0..3 {
            bn[ax] = bn[ax].max(rmin[ax]);
            bx[ax] = bx[ax].min(rmax[ax]);
        }
    }

    Ok(FemClippedWeights {
        raw_volumes_m3: raw_volumes,
        normalized_weights,
        active_nodes,
        total_volume_m3: clean_sum,
        intersected_element_count,
        clipped_element_count,
        bounds_min_m: bmin,
        bounds_max_m: bmax,
    })
}

fn select_fem_elements_for_scope(
    mesh: &fullmag_runner::FemMeshPayload,
    doc_opt: Option<&ZarrTargetDomainsDoc>,
    scope: &AnalysisTargetScope,
) -> Result<(Vec<usize>, Option<([f64; 3], [f64; 3])>), ApiError> {
    let n_elems = mesh.cells.len();
    let all_magnetic_elements = || -> Vec<usize> {
        let mut elems = BTreeSet::new();
        for part in &mesh.mesh_parts {
            if part.role == "magnetic_object" {
                let es = part.element_start as usize;
                let ee = es.saturating_add(part.element_count as usize).min(n_elems);
                elems.extend(es..ee);
            }
        }
        if !elems.is_empty() {
            return elems.into_iter().collect();
        }
        for seg in &mesh.object_segments {
            if seg.object_id != "__air__" {
                let es = seg.element_start as usize;
                let ee = es.saturating_add(seg.element_count as usize).min(n_elems);
                elems.extend(es..ee);
            }
        }
        if !elems.is_empty() {
            return elems.into_iter().collect();
        }
        if mesh.element_markers.is_empty() {
            return (0..n_elems).collect();
        }
        (0..n_elems)
            .filter(|&e| mesh.element_markers.get(e).copied().unwrap_or(0) != 0)
            .collect()
    };

    match scope.kind {
        AnalysisTargetKind::EntireMagneticDomain => {
            let elems = all_magnetic_elements();
            if elems.is_empty() {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "empty_target_mask",
                    "FEM mesh contains zero magnetic elements.",
                ));
            }
            let mag_nodes = magnetic_node_index_set(mesh);
            let bounds = if !mag_nodes.is_empty() {
                let (bn, bx) = fem_bounds_from_nodes(mesh, &mag_nodes);
                bn.zip(bx)
            } else {
                None
            };
            Ok((elems, bounds))
        }
        AnalysisTargetKind::Ferromagnet => {
            let object_id = scope
                .object_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "unknown_target_domain",
                        "target_scope.kind='ferromagnet' requires object_id.",
                    )
                })?;
            let mut elems = BTreeSet::new();
            if let Some(doc) = doc_opt {
                if let Some(obj) = doc.objects.iter().find(|o| o.object_id == object_id) {
                    if !obj.mesh_part_ids.is_empty() {
                        let pids: BTreeSet<&str> =
                            obj.mesh_part_ids.iter().map(String::as_str).collect();
                        for part in &mesh.mesh_parts {
                            if pids.contains(part.id.as_str()) {
                                let es = part.element_start as usize;
                                let ee = es.saturating_add(part.element_count as usize).min(n_elems);
                                elems.extend(es..ee);
                            }
                        }
                    }
                    if elems.is_empty() && !obj.element_markers.is_empty() {
                        let markers: BTreeSet<u32> = obj.element_markers.iter().copied().collect();
                        for (eidx, &m) in mesh.element_markers.iter().enumerate() {
                            if markers.contains(&m) {
                                elems.insert(eidx);
                            }
                        }
                    }
                }
            }
            if elems.is_empty() {
                for part in &mesh.mesh_parts {
                    if part.role == "magnetic_object"
                        && part.object_id.as_deref() == Some(object_id)
                    {
                        let es = part.element_start as usize;
                        let ee = es.saturating_add(part.element_count as usize).min(n_elems);
                        elems.extend(es..ee);
                    }
                }
            }
            if elems.is_empty() {
                for seg in &mesh.object_segments {
                    if seg.object_id == object_id && seg.object_id != "__air__" {
                        let es = seg.element_start as usize;
                        let ee = es.saturating_add(seg.element_count as usize).min(n_elems);
                        elems.extend(es..ee);
                    }
                }
            }
            if elems.is_empty() {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "unknown_target_domain",
                    format!("FEM object_id '{object_id}' not found in verified mesh domains."),
                ));
            }
            let mut nodes = BTreeSet::new();
            for &eidx in &elems {
                if let Some(en) = mesh.cells.item_nodes(eidx) {
                    nodes.extend(en.iter().map(|&n| n as usize));
                }
            }
            let (bn, bx) = fem_bounds_from_nodes(mesh, &nodes);
            Ok((elems.into_iter().collect(), bn.zip(bx)))
        }
        AnalysisTargetKind::Region => {
            let region_id = scope
                .region_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "unknown_target_domain",
                        "target_scope.kind='region' requires region_id.",
                    )
                })?;
            let req_object_id = scope
                .object_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let mut elems = BTreeSet::new();
            if let Some(doc) = doc_opt {
                if let Some(reg) = doc.regions.iter().find(|r| {
                    r.region_id == region_id
                        && req_object_id.is_none_or(|oid| r.object_id == oid)
                }) {
                    if !reg.mesh_part_ids.is_empty() {
                        let pids: BTreeSet<&str> =
                            reg.mesh_part_ids.iter().map(String::as_str).collect();
                        for part in &mesh.mesh_parts {
                            if pids.contains(part.id.as_str()) {
                                let es = part.element_start as usize;
                                let ee = es.saturating_add(part.element_count as usize).min(n_elems);
                                elems.extend(es..ee);
                            }
                        }
                    }
                    if elems.is_empty() && !reg.element_markers.is_empty() {
                        let markers: BTreeSet<u32> = reg.element_markers.iter().copied().collect();
                        for (eidx, &m) in mesh.element_markers.iter().enumerate() {
                            if markers.contains(&m) {
                                elems.insert(eidx);
                            }
                        }
                    }
                }
            }
            if elems.is_empty() {
                for part in &mesh.mesh_parts {
                    let matches_obj = req_object_id
                        .is_none_or(|oid| part.object_id.as_deref() == Some(oid));
                    let matches_reg = part.id == region_id
                        || part.id.ends_with(&format!(":{region_id}"));
                    if part.role == "magnetic_object" && matches_obj && matches_reg {
                        let es = part.element_start as usize;
                        let ee = es.saturating_add(part.element_count as usize).min(n_elems);
                        elems.extend(es..ee);
                    }
                }
            }
            if elems.is_empty() {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "unknown_target_domain",
                    format!("FEM region_id '{region_id}' not found in verified mesh domains."),
                ));
            }
            let mut nodes = BTreeSet::new();
            for &eidx in &elems {
                if let Some(en) = mesh.cells.item_nodes(eidx) {
                    nodes.extend(en.iter().map(|&n| n as usize));
                }
            }
            let (bn, bx) = fem_bounds_from_nodes(mesh, &nodes);
            Ok((elems.into_iter().collect(), bn.zip(bx)))
        }
        AnalysisTargetKind::AllRecordedSamples | AnalysisTargetKind::CustomSelection => {
            Ok((all_magnetic_elements(), None))
        }
    }
}

/// Resolve and validate `target_scope` for FEM nodal trajectories BEFORE any temporal compute.
pub(super) fn resolve_fem_execution_target(
    path: &Path,
    primary: &ZarrArrayMeta,
    layout: SpatialLayout,
    spec: &TrajectoryPipelineSpec,
    loaded_domains: Option<&LoadedTargetDomains>,
    preloaded_mesh: Option<&RunScopedFemMesh>,
) -> Result<ResolvedExecutionTarget, ApiError> {
    // Carbon #3: Explicitly reject index-based roi_box and regular-grid options on FEM!
    if spec.roi_box.is_some() {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "fem_index_roi_unsupported",
            "Index-based roi_box is unsupported for FEM nodal trajectories; specify target_scope.physical_roi_m in meters with coordinate_frame.",
        ));
    }
    if spec.z_range.is_some()
        || spec.roi_crop_absorber
        || spec.downsample_shape.is_some()
        || spec.strides.is_some_and(|[_, z, y, x]| [z, y, x] != [1, 1, 1])
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "fem_regular_grid_option_unsupported",
            "Regular-grid z_range, absorber crop, downsampling, and spatial strides are unsupported for FEM nodal trajectories.",
        ));
    }
    if spec.operation != TrajectoryOperation::TemporalFft
        && spec.operation != TrajectoryOperation::Stft
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "fem_operation_unsupported",
            "FEM nodal trajectory pipeline supports temporal_fft and stft; use the dedicated FEM dispersion endpoint for k-space dispersion.",
        ));
    }

    let fem_support = if preloaded_mesh.is_none() {
        read_fem_mode_support(path, Some(&primary.name), None).ok()
    } else {
        None
    };
    let mesh_opt: Option<&RunScopedFemMesh> =
        preloaded_mesh.or_else(|| fem_support.as_ref().and_then(|s| s.mesh.as_ref()));
    let doc_opt = loaded_domains
        .map(|ld| &ld.doc)
        .filter(|d| d.discretization == "fem");

    let requested_scope = spec.target_scope.clone().unwrap_or_else(|| AnalysisTargetScope {
        kind: if mesh_opt.is_some() {
            AnalysisTargetKind::EntireMagneticDomain
        } else {
            AnalysisTargetKind::AllRecordedSamples
        },
        object_id: None,
        region_id: None,
        layer_id: None,
        physical_roi_m: None,
        coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
        topology_fingerprint: None,
        weight_rule: TargetWeightRule::Auto,
        custom_indices: None,
    });

    if requested_scope.weight_rule == TargetWeightRule::FdmUniformActiveMask {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "incompatible_weight_rule",
            "weight_rule='fdm_uniform_active_mask' is invalid for FEM nodal trajectories.",
        ));
    }

    // Explicit `all_recorded_samples` without physical ROI works even when `fem_mesh.json` is missing.
    if requested_scope.kind == AnalysisTargetKind::AllRecordedSamples
        && requested_scope.physical_roi_m.is_none()
    {
        let actual_fp = mesh_opt
            .map(|m| m.topology_fingerprint.as_str())
            .or_else(|| doc_opt.and_then(|d| d.topology_fingerprint.as_deref()))
            .or_else(|| fem_support.as_ref().and_then(|s| s.topology_fingerprint.as_deref()));
        verify_requested_fingerprint(
            requested_scope.topology_fingerprint.as_deref(),
            actual_fp,
            mesh_opt.map(|m| &m.payload),
        )?;
        let n_nodes = layout.nx;
        if n_nodes == 0 {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "empty_target_mask",
                "FEM trajectory contains zero recorded samples.",
            ));
        }
        let inv = 1.0 / (n_nodes as f64);
        let weights = vec![inv; n_nodes];
        let active_nodes: Vec<usize> = (0..n_nodes).collect();
        let mask_hash = sha256_weights_f64(&weights);
        return Ok(ResolvedExecutionTarget {
            fdm_active_mask_roi: None,
            fem_normalized_weights: Some(weights),
            fem_active_nodes: Some(active_nodes),
            multilayer_slice: None,
            summary: ResolvedTargetScopeSummary {
                requested_scope,
                discretization: TargetDiscretizationKind::FemNodal,
                domain_source: if mesh_opt.is_some() {
                    "zarr_fem_mesh".to_string()
                } else {
                    "legacy_samples_only".to_string()
                },
                topology_fingerprint: actual_fp.map(str::to_owned),
                total_sample_count: n_nodes,
                active_sample_count: n_nodes,
                intersected_element_count: None,
                clipped_element_count: None,
                effective_volume_m3: None,
                weighting_rule: TargetWeightRule::UniformAllRecordedSamples,
                effective_bounds_min_m: None,
                effective_bounds_max_m: None,
                mask_sha256: Some(mask_hash),
            },
        });
    }

    // All geometry-dependent FEM scopes REQUIRE a verified matching FEM mesh!
    let mesh_ref = match mesh_opt {
        Some(m) => m,
        None => {
            let mesh_file_present = stage_field_path(primary)
                .is_some_and(|(stage, _)| path.join(stage).join("fem_mesh.json").is_file())
                || path.join("fem_mesh.json").is_file()
                || path.join("mesh/fem_mesh.json").is_file()
                || path.parent().is_some_and(|dir| {
                    dir.join("fem_mesh.json").is_file() || dir.join("mesh/fem_mesh.json").is_file()
                });
            if mesh_file_present {
                return Err(ApiError::conflict_with_code(
                    "topology_fingerprint_mismatch",
                    "FEM mesh file is present, but its topology_fingerprint disagrees with the trajectory metadata.",
                ));
            }
            return Err(ApiError::conflict_with_code(
                "fem_mesh_missing",
                "FEM target scope or physical_roi_m requires a verified fem_mesh.json with matching topology_fingerprint.",
            ));
        }
    };
    if mesh_ref.payload.nodes.len() != layout.nx {
        return Err(ApiError::conflict_with_code(
            "topology_fingerprint_mismatch",
            format!(
                "FEM mesh node count {} does not match trajectory sample width {}.",
                mesh_ref.payload.nodes.len(),
                layout.nx
            ),
        ));
    }
    if let Some(doc_fp) = doc_opt.and_then(|d| d.topology_fingerprint.as_deref()) {
        if !fem_mesh_matches_fingerprint(&mesh_ref.payload, &mesh_ref.topology_fingerprint, doc_fp) {
            return Err(ApiError::conflict_with_code(
                "topology_fingerprint_mismatch",
                "FEM target_domains.json topology_fingerprint disagrees with fem_mesh.json.",
            ));
        }
    }
    verify_requested_fingerprint(
        requested_scope.topology_fingerprint.as_deref(),
        Some(&mesh_ref.topology_fingerprint),
        Some(&mesh_ref.payload),
    )?;

    if requested_scope.kind == AnalysisTargetKind::CustomSelection {
        if requested_scope
            .topology_fingerprint
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty)
        {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "topology_fingerprint_required",
                "custom_selection requires an explicit topology_fingerprint.",
            ));
        }
        let custom = requested_scope.custom_indices.as_deref().unwrap_or(&[]);
        let mut custom_set = BTreeSet::new();
        for &idx in custom {
            let u = idx as usize;
            if u >= mesh_ref.payload.nodes.len() {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "invalid_custom_selection",
                    format!("Custom node index {u} exceeds FEM node count {}.", mesh_ref.payload.nodes.len()),
                ));
            }
            custom_set.insert(u);
        }
        let (base_elems, base_bounds) = select_fem_elements_for_scope(
            &mesh_ref.payload,
            doc_opt,
            &AnalysisTargetScope {
                kind: AnalysisTargetKind::EntireMagneticDomain,
                ..requested_scope.clone()
            },
        )?;
        let phys_roi = requested_scope
            .physical_roi_m
            .as_ref()
            .map(|r| validate_physical_roi_box(r, requested_scope.coordinate_frame, base_bounds))
            .transpose()?;
        let base_weights = compute_fem_target_weights(&mesh_ref.payload, &base_elems, phys_roi)?;
        let mut filtered_raw = vec![0.0f64; mesh_ref.payload.nodes.len()];
        let mut active_nodes = Vec::new();
        let mut vol_sum = 0.0f64;
        for &nid in &base_weights.active_nodes {
            if custom_set.contains(&nid) {
                filtered_raw[nid] = base_weights.raw_volumes_m3[nid];
                active_nodes.push(nid);
                vol_sum += filtered_raw[nid];
            }
        }
        if active_nodes.is_empty() || vol_sum <= 0.0 {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "empty_target_mask",
                "FEM custom_selection contains zero active magnetic nodes.",
            ));
        }
        let normalized: Vec<f64> = filtered_raw.iter().map(|&v| v / vol_sum).collect();
        let mask_hash = sha256_weights_f64(&normalized);
        let active_set: BTreeSet<usize> = active_nodes.iter().copied().collect();
        let (bmin, bmax) = fem_bounds_from_nodes(&mesh_ref.payload, &active_set);
        return Ok(ResolvedExecutionTarget {
            fdm_active_mask_roi: None,
            fem_normalized_weights: Some(normalized),
            fem_active_nodes: Some(active_nodes.clone()),
            multilayer_slice: None,
            summary: ResolvedTargetScopeSummary {
                requested_scope,
                discretization: TargetDiscretizationKind::FemNodal,
                domain_source: if doc_opt.is_some() {
                    "zarr_target_domains".to_string()
                } else {
                    "zarr_fem_mesh".to_string()
                },
                topology_fingerprint: Some(mesh_ref.topology_fingerprint.clone()),
                total_sample_count: mesh_ref.payload.nodes.len(),
                active_sample_count: active_nodes.len(),
                intersected_element_count: Some(base_weights.intersected_element_count),
                clipped_element_count: Some(base_weights.clipped_element_count),
                effective_volume_m3: Some(vol_sum),
                weighting_rule: TargetWeightRule::FemP1LumpedVolumeClipped,
                effective_bounds_min_m: bmin,
                effective_bounds_max_m: bmax,
                mask_sha256: Some(mask_hash),
            },
        });
    }

    let (selected_elements, object_bounds) =
        select_fem_elements_for_scope(&mesh_ref.payload, doc_opt, &requested_scope)?;
    let phys_roi = requested_scope
        .physical_roi_m
        .as_ref()
        .map(|r| {
            let ref_bounds = if r.coordinate_frame == TargetCoordinateFrame::ObjectLocalM {
                if let Some(ref_oid) = r.reference_object_id.as_deref() {
                    let (_, rb) = select_fem_elements_for_scope(
                        &mesh_ref.payload,
                        doc_opt,
                        &AnalysisTargetScope {
                            kind: AnalysisTargetKind::Ferromagnet,
                            object_id: Some(ref_oid.to_string()),
                            region_id: None,
                            layer_id: None,
                            physical_roi_m: None,
                            coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
                            topology_fingerprint: None,
                            weight_rule: TargetWeightRule::Auto,
                            custom_indices: None,
                        },
                    )?;
                    rb
                } else {
                    object_bounds
                }
            } else {
                object_bounds
            };
            validate_physical_roi_box(r, requested_scope.coordinate_frame, ref_bounds)
        })
        .transpose()?;

    let fem_weights = compute_fem_target_weights(&mesh_ref.payload, &selected_elements, phys_roi)?;
    let mask_hash = sha256_weights_f64(&fem_weights.normalized_weights);
    Ok(ResolvedExecutionTarget {
        fdm_active_mask_roi: None,
        fem_normalized_weights: Some(fem_weights.normalized_weights),
        fem_active_nodes: Some(fem_weights.active_nodes.clone()),
        multilayer_slice: None,
        summary: ResolvedTargetScopeSummary {
            requested_scope,
            discretization: TargetDiscretizationKind::FemNodal,
            domain_source: if doc_opt.is_some() {
                "zarr_target_domains".to_string()
            } else {
                "zarr_fem_mesh".to_string()
            },
            topology_fingerprint: Some(mesh_ref.topology_fingerprint.clone()),
            total_sample_count: mesh_ref.payload.nodes.len(),
            active_sample_count: fem_weights.active_nodes.len(),
            intersected_element_count: Some(fem_weights.intersected_element_count),
            clipped_element_count: Some(fem_weights.clipped_element_count),
            effective_volume_m3: Some(fem_weights.total_volume_m3),
            weighting_rule: TargetWeightRule::FemP1LumpedVolumeClipped,
            effective_bounds_min_m: fem_weights.bounds_min_m,
            effective_bounds_max_m: fem_weights.bounds_max_m,
            mask_sha256: Some(mask_hash),
        },
    })
}

/// Resolve and validate `target_scope` for FDM and FDM Multilayer trajectories BEFORE compute.
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_fdm_execution_target(
    source: &mut ZarrSource,
    index: &ZarrStoreIndex,
    primary: &ZarrArrayMeta,
    layout: SpatialLayout,
    cell_size_m: [f64; 3],
    spec: &TrajectoryPipelineSpec,
    loaded_domains: Option<&LoadedTargetDomains>,
) -> Result<(SpatialLayout, [f64; 3], SpatialRoi, ResolvedExecutionTarget), ApiError> {
    let doc_opt = loaded_domains.map(|ld| &ld.doc);
    let is_multilayer = doc_opt.is_some_and(|d| d.discretization == "fdm_multilayer");

    let requested_scope = spec.target_scope.clone().unwrap_or_else(|| AnalysisTargetScope {
        kind: if doc_opt.is_some() {
            AnalysisTargetKind::EntireMagneticDomain
        } else {
            AnalysisTargetKind::AllRecordedSamples
        },
        object_id: None,
        region_id: None,
        layer_id: None,
        physical_roi_m: None,
        coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
        topology_fingerprint: None,
        weight_rule: TargetWeightRule::Auto,
        custom_indices: None,
    });

    if requested_scope.weight_rule == TargetWeightRule::FemP1LumpedVolumeClipped {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "incompatible_weight_rule",
            "weight_rule='fem_p1_lumped_volume_clipped' is invalid for FDM regular-grid trajectories.",
        ));
    }

    let actual_fp = doc_opt
        .and_then(|d| d.topology_fingerprint.as_deref())
        .or_else(|| {
            super::lookup_attr_value(primary, index, &["topology_fingerprint"])
                .and_then(Value::as_str)
        });
    verify_requested_fingerprint(requested_scope.topology_fingerprint.as_deref(), actual_fp, None)?;

    // Branch 1: FDM Multilayer (concatenated native layers)
    if is_multilayer {
        let ld = loaded_domains.unwrap();
        let doc = &ld.doc;
        if matches!(
            requested_scope.kind,
            AnalysisTargetKind::Ferromagnet | AnalysisTargetKind::Region
        ) {
            let layer = if let Some(lid) = requested_scope.layer_id.as_deref().filter(|s| !s.is_empty()) {
                doc.layers.iter().find(|l| l.layer_id == lid)
            } else if let Some(oid) = requested_scope.object_id.as_deref().filter(|s| !s.is_empty()) {
                doc.layers.iter().find(|l| l.object_id == oid)
            } else if let Some(rid) = requested_scope.region_id.as_deref().filter(|s| !s.is_empty()) {
                let owner = doc
                    .regions
                    .iter()
                    .find(|r| r.region_id == rid)
                    .map(|r| r.object_id.as_str());
                owner.and_then(|oid| doc.layers.iter().find(|l| l.object_id == oid))
            } else {
                None
            }
            .ok_or_else(|| {
                ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "unknown_target_domain",
                    "Requested multilayer object_id / layer_id / region_id was not found in target_domains.json.",
                )
            })?;

            let [nx, ny, nz] = layer.native_grid;
            let n_cells = nx * ny * nz;
            let mut full_mask = if let Some(act_path) = layer.active_mask_array_path.as_deref() {
                read_zarr_u8_domain_array(source, &ld.base_prefix, act_path, n_cells)?
            } else {
                vec![1u8; n_cells]
            };

            if requested_scope.kind == AnalysisTargetKind::Region {
                let rid = requested_scope
                    .region_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        ApiError::with_status_and_code(
                            StatusCode::BAD_REQUEST,
                            "unknown_target_domain",
                            "target_scope.kind='region' requires region_id.",
                        )
                    })?;
                let reg_entry = doc
                    .regions
                    .iter()
                    .find(|r| r.region_id == rid && r.object_id == layer.object_id)
                    .ok_or_else(|| {
                        ApiError::with_status_and_code(
                            StatusCode::BAD_REQUEST,
                            "unknown_target_domain",
                            format!("Region '{rid}' not found on multilayer object '{}'.", layer.object_id),
                        )
                    })?;
                let target_num = reg_entry.numeric_id.ok_or_else(|| {
                    ApiError::conflict_with_code(
                        "target_domain_map_corrupt",
                        format!("Multilayer region '{rid}' has no numeric_id."),
                    )
                })?;
                let mem_path = layer.membership_array_path.as_deref().ok_or_else(|| {
                    ApiError::conflict_with_code(
                        "target_domain_map_missing",
                        "Multilayer layer is missing membership_array_path.",
                    )
                })?;
                let membership = read_zarr_u32_domain_array(source, &ld.base_prefix, mem_path, n_cells)?;
                for i in 0..n_cells {
                    if membership[i] != target_num {
                        full_mask[i] = 0;
                    }
                }
            }

            let layer_axis_order = match layout.axis_order {
                SpatialAxisOrder::FullmagSoaTCCell => SpatialAxisOrder::FullmagSoaTCCell,
                _ => SpatialAxisOrder::FlatTCellC,
            };
            let layer_layout = SpatialLayout {
                nt: layout.nt,
                nx,
                ny,
                nz,
                nc: layout.nc,
                axis_order: layer_axis_order,
            };
            let roi = super::compute_spatial_roi(
                layer_layout,
                spec.roi_crop_absorber,
                spec.absorber_margin_cells,
                spec.roi_box,
                spec.z_range,
            )?;

            let layer_bounds = (
                layer.native_origin_m,
                [
                    layer.native_origin_m[0] + nx as f64 * layer.native_cell_size_m[0],
                    layer.native_origin_m[1] + ny as f64 * layer.native_cell_size_m[1],
                    layer.native_origin_m[2] + nz as f64 * layer.native_cell_size_m[2],
                ],
            );
            let phys_roi = requested_scope
                .physical_roi_m
                .as_ref()
                .map(|r| validate_physical_roi_box(r, requested_scope.coordinate_frame, Some(layer_bounds)))
                .transpose()?;

            let (mask_roi, active_count, eff_bounds) = slice_and_filter_fdm_mask(
                &full_mask,
                nx,
                ny,
                roi,
                Some(layer.native_origin_m),
                layer.native_cell_size_m,
                phys_roi,
            )?;
            let cell_vol =
                layer.native_cell_size_m[0] * layer.native_cell_size_m[1] * layer.native_cell_size_m[2];
            let mask_hash = sha256_mask_u8(&mask_roi);
            let target = ResolvedExecutionTarget {
                fdm_active_mask_roi: Some(mask_roi),
                fem_normalized_weights: None,
                fem_active_nodes: None,
                multilayer_slice: Some(MultilayerLayerSlice {
                    layer_id: layer.layer_id.clone(),
                    value_offset: layer.value_offset,
                    value_count: layer.value_count,
                    native_grid: layer.native_grid,
                    native_cell_size_m: layer.native_cell_size_m,
                    native_origin_m: layer.native_origin_m,
                }),
                summary: ResolvedTargetScopeSummary {
                    requested_scope,
                    discretization: TargetDiscretizationKind::FdmMultilayer,
                    domain_source: "zarr_target_domains".to_string(),
                    topology_fingerprint: layer
                        .native_grid_fingerprint
                        .clone()
                        .or_else(|| doc.topology_fingerprint.clone()),
                    total_sample_count: doc.total_sample_count,
                    active_sample_count: active_count,
                    intersected_element_count: None,
                    clipped_element_count: None,
                    effective_volume_m3: Some(active_count as f64 * cell_vol),
                    weighting_rule: TargetWeightRule::FdmUniformActiveMask,
                    effective_bounds_min_m: eff_bounds.map(|b| b.0),
                    effective_bounds_max_m: eff_bounds.map(|b| b.1),
                    mask_sha256: Some(mask_hash),
                },
            };
            return Ok((layer_layout, layer.native_cell_size_m, roi, target));
        }

        // Whole-multilayer scope (`EntireMagneticDomain` / `AllRecordedSamples` / `CustomSelection`)
        if matches!(
            spec.operation,
            TrajectoryOperation::Dispersion1d
                | TrajectoryOperation::Dispersion3d
                | TrajectoryOperation::CoreTracking
        ) || spec.roi_box.is_some()
            || spec.z_range.is_some()
            || spec.downsample_shape.is_some()
        {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "multilayer_requires_layer_scope",
                "Spatial dispersion, core tracking, and index-based ROI/resampling on fdm_multilayer require selecting a single ferromagnet/layer target_scope (or use physical_roi_m).",
            ));
        }
        let total = layout.nx * layout.ny * layout.nz;
        let mut full_mask = vec![0u8; total];
        if requested_scope.kind == AnalysisTargetKind::AllRecordedSamples {
            full_mask.fill(1);
        } else {
            for layer in &doc.layers {
                let l_act = if let Some(act_path) = layer.active_mask_array_path.as_deref() {
                    read_zarr_u8_domain_array(source, &ld.base_prefix, act_path, layer.value_count)?
                } else {
                    vec![1u8; layer.value_count]
                };
                for (local_i, &a) in l_act.iter().enumerate() {
                    let g = layer.value_offset + local_i;
                    if g < total && a != 0 {
                        full_mask[g] = 1;
                    }
                }
            }
        }
        if let Some(phys_req) = requested_scope.physical_roi_m.as_ref() {
            let (bmin, bmax) =
                validate_physical_roi_box(phys_req, requested_scope.coordinate_frame, doc.bounds_min_m.zip(doc.bounds_max_m))?;
            for layer in &doc.layers {
                let [lnx, lny, lnz] = layer.native_grid;
                for iz in 0..lnz {
                    let cz = layer.native_origin_m[2] + (iz as f64 + 0.5) * layer.native_cell_size_m[2];
                    for iy in 0..lny {
                        let cy = layer.native_origin_m[1] + (iy as f64 + 0.5) * layer.native_cell_size_m[1];
                        for ix in 0..lnx {
                            let cx = layer.native_origin_m[0] + (ix as f64 + 0.5) * layer.native_cell_size_m[0];
                            let inside = cx >= bmin[0] && cx <= bmax[0]
                                && cy >= bmin[1] && cy <= bmax[1]
                                && cz >= bmin[2] && cz <= bmax[2];
                            let g = layer.value_offset + (iz * lny + iy) * lnx + ix;
                            if g < total && !inside {
                                full_mask[g] = 0;
                            }
                        }
                    }
                }
            }
        }
        if requested_scope.kind == AnalysisTargetKind::CustomSelection {
            if requested_scope.topology_fingerprint.as_deref().map(str::trim).is_none_or(str::is_empty) {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "topology_fingerprint_required",
                    "custom_selection requires an explicit topology_fingerprint.",
                ));
            }
            let keep: BTreeSet<usize> = requested_scope
                .custom_indices
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(|&i| i as usize)
                .collect();
            for (idx, v) in full_mask.iter_mut().enumerate() {
                if !keep.contains(&idx) {
                    *v = 0;
                }
            }
        }
        let active_count = full_mask.iter().filter(|&&a| a != 0).count();
        if active_count == 0 {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "empty_target_mask",
                "Selected multilayer target scope contains zero active cells.",
            ));
        }
        let roi = SpatialRoi {
            x0: 0,
            x1: layout.nx,
            y0: 0,
            y1: layout.ny,
            z0: 0,
            z1: layout.nz,
        };
        let mask_hash = sha256_mask_u8(&full_mask);
        let rule = if requested_scope.kind == AnalysisTargetKind::AllRecordedSamples
            && requested_scope.physical_roi_m.is_none()
        {
            TargetWeightRule::UniformAllRecordedSamples
        } else {
            TargetWeightRule::FdmUniformActiveMask
        };
        let target = ResolvedExecutionTarget {
            fdm_active_mask_roi: Some(full_mask),
            fem_normalized_weights: None,
            fem_active_nodes: None,
            multilayer_slice: None,
            summary: ResolvedTargetScopeSummary {
                requested_scope,
                discretization: TargetDiscretizationKind::FdmMultilayer,
                domain_source: "zarr_target_domains".to_string(),
                topology_fingerprint: doc.topology_fingerprint.clone(),
                total_sample_count: total,
                active_sample_count: active_count,
                intersected_element_count: None,
                clipped_element_count: None,
                effective_volume_m3: None,
                weighting_rule: rule,
                effective_bounds_min_m: doc.bounds_min_m,
                effective_bounds_max_m: doc.bounds_max_m,
                mask_sha256: Some(mask_hash),
            },
        };
        return Ok((layout, cell_size_m, roi, target));
    }

    // Branch 2: Single-grid FDM or Legacy archive
    let total = layout.nx * layout.ny * layout.nz;
    let absorber_hint = super::resolve_absorber_cells_attr(primary, index);
    let roi = super::compute_spatial_roi(
        layout,
        spec.roi_crop_absorber,
        spec.absorber_margin_cells.or(absorber_hint),
        spec.roi_box,
        spec.z_range,
    )?;

    let origin_m = read_verified_origin_m(primary, index, loaded_domains);
    let mut full_mask = vec![1u8; total];
    let mut domain_source = "legacy_samples_only";
    let mut object_bounds_opt: Option<([f64; 3], [f64; 3])> = None;

    match requested_scope.kind {
        AnalysisTargetKind::AllRecordedSamples => {
            if let Some(ld) = loaded_domains {
                domain_source = "zarr_target_domains";
                object_bounds_opt = ld.doc.bounds_min_m.zip(ld.doc.bounds_max_m);
            }
        }
        AnalysisTargetKind::EntireMagneticDomain => {
            let ld = loaded_domains.ok_or_else(|| {
                ApiError::conflict_with_code(
                    "target_domain_map_missing",
                    "Archive has no verified target_domains.json; use target_scope.kind='all_recorded_samples' for legacy archives.",
                )
            })?;
            domain_source = "zarr_target_domains";
            object_bounds_opt = ld.doc.bounds_min_m.zip(ld.doc.bounds_max_m);
            if let Some(act_path) = ld.doc.active_mask_array_path.as_deref() {
                full_mask = read_zarr_u8_domain_array(source, &ld.base_prefix, act_path, total)?;
            } else if let Some(mem_path) = ld.doc.membership_array_path.as_deref() {
                let mem = read_zarr_u32_domain_array(source, &ld.base_prefix, mem_path, total)?;
                full_mask = mem.into_iter().map(|v| u8::from(v != u32::MAX)).collect();
            }
        }
        AnalysisTargetKind::Ferromagnet => {
            let ld = loaded_domains.ok_or_else(|| {
                ApiError::conflict_with_code(
                    "target_domain_map_missing",
                    "Ferromagnet targeting requires a verified target_domains.json domain map.",
                )
            })?;
            domain_source = "zarr_target_domains";
            let object_id = requested_scope
                .object_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "unknown_target_domain",
                        "target_scope.kind='ferromagnet' requires object_id.",
                    )
                })?;
            let obj = ld
                .doc
                .objects
                .iter()
                .find(|o| o.object_id == object_id)
                .ok_or_else(|| {
                    ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "unknown_target_domain",
                        format!("Object '{object_id}' not found in target_domains.json."),
                    )
                })?;
            object_bounds_opt = obj.bounds_min_m.zip(obj.bounds_max_m);
            let mem_path = ld.doc.membership_array_path.as_deref().ok_or_else(|| {
                ApiError::conflict_with_code(
                    "target_domain_map_missing",
                    "target_domains.json is missing membership_array_path.",
                )
            })?;
            let membership = read_zarr_u32_domain_array(source, &ld.base_prefix, mem_path, total)?;
            let id_set: BTreeSet<u32> = obj.numeric_ids.iter().copied().collect();
            for i in 0..total {
                full_mask[i] = u8::from(membership[i] != u32::MAX && id_set.contains(&membership[i]));
            }
        }
        AnalysisTargetKind::Region => {
            let ld = loaded_domains.ok_or_else(|| {
                ApiError::conflict_with_code(
                    "target_domain_map_missing",
                    "Region targeting requires a verified target_domains.json domain map.",
                )
            })?;
            domain_source = "zarr_target_domains";
            let region_id = requested_scope
                .region_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "unknown_target_domain",
                        "target_scope.kind='region' requires region_id.",
                    )
                })?;
            let req_oid = requested_scope
                .object_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let reg = ld
                .doc
                .regions
                .iter()
                .find(|r| r.region_id == region_id && req_oid.is_none_or(|oid| r.object_id == oid))
                .ok_or_else(|| {
                    ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "unknown_target_domain",
                        format!("Region '{region_id}' not found in target_domains.json."),
                    )
                })?;
            object_bounds_opt = reg.bounds_min_m.zip(reg.bounds_max_m);
            let target_num = reg.numeric_id.ok_or_else(|| {
                ApiError::conflict_with_code(
                    "target_domain_map_corrupt",
                    format!("Region '{region_id}' has no numeric_id in target_domains.json."),
                )
            })?;
            let mem_path = ld.doc.membership_array_path.as_deref().ok_or_else(|| {
                ApiError::conflict_with_code(
                    "target_domain_map_missing",
                    "target_domains.json is missing membership_array_path.",
                )
            })?;
            let membership = read_zarr_u32_domain_array(source, &ld.base_prefix, mem_path, total)?;
            for i in 0..total {
                full_mask[i] = u8::from(membership[i] == target_num);
            }
        }
        AnalysisTargetKind::CustomSelection => {
            if requested_scope
                .topology_fingerprint
                .as_deref()
                .map(str::trim)
                .is_none_or(str::is_empty)
            {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "topology_fingerprint_required",
                    "custom_selection requires an explicit topology_fingerprint.",
                ));
            }
            if let Some(ld) = loaded_domains {
                domain_source = "zarr_target_domains";
                if let Some(act_path) = ld.doc.active_mask_array_path.as_deref() {
                    full_mask = read_zarr_u8_domain_array(source, &ld.base_prefix, act_path, total)?;
                }
            }
            let keep: BTreeSet<usize> = requested_scope
                .custom_indices
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(|&i| i as usize)
                .collect();
            for (idx, v) in full_mask.iter_mut().enumerate() {
                if !keep.contains(&idx) {
                    *v = 0;
                }
            }
        }
    }

    let phys_roi = if let Some(r) = requested_scope.physical_roi_m.as_ref() {
        if origin_m.is_none() {
            return Err(ApiError::conflict_with_code(
                "origin_metadata_missing",
                "physical_roi_m on FDM requires verified origin_m metadata in target_domains.json or Zarr attributes.",
            ));
        }
        let ref_bounds = if r.coordinate_frame == TargetCoordinateFrame::ObjectLocalM {
            if let (Some(ref_oid), Some(ld)) = (r.reference_object_id.as_deref(), loaded_domains) {
                ld.doc
                    .objects
                    .iter()
                    .find(|o| o.object_id == ref_oid)
                    .and_then(|o| o.bounds_min_m.zip(o.bounds_max_m))
            } else {
                object_bounds_opt
            }
        } else {
            object_bounds_opt
        };
        Some(validate_physical_roi_box(
            r,
            requested_scope.coordinate_frame,
            ref_bounds,
        )?)
    } else {
        None
    };

    let (mask_roi, active_count, eff_bounds) = slice_and_filter_fdm_mask(
        &full_mask,
        layout.nx,
        layout.ny,
        roi,
        origin_m,
        cell_size_m,
        phys_roi,
    )?;

    let cell_vol = cell_size_m[0] * cell_size_m[1] * cell_size_m[2];
    let mask_hash = sha256_mask_u8(&mask_roi);
    let all_active_in_roi = active_count == mask_roi.len();
    let rule = if requested_scope.kind == AnalysisTargetKind::AllRecordedSamples
        && phys_roi.is_none()
        && all_active_in_roi
    {
        TargetWeightRule::UniformAllRecordedSamples
    } else {
        TargetWeightRule::FdmUniformActiveMask
    };

    let target = ResolvedExecutionTarget {
        fdm_active_mask_roi: Some(mask_roi),
        fem_normalized_weights: None,
        fem_active_nodes: None,
        multilayer_slice: None,
        summary: ResolvedTargetScopeSummary {
            requested_scope,
            discretization: if total > 1 {
                TargetDiscretizationKind::Fdm
            } else {
                TargetDiscretizationKind::SampleOnly
            },
            domain_source: domain_source.to_string(),
            topology_fingerprint: actual_fp.map(str::to_owned),
            total_sample_count: total,
            active_sample_count: active_count,
            intersected_element_count: None,
            clipped_element_count: None,
            effective_volume_m3: Some(active_count as f64 * cell_vol),
            weighting_rule: rule,
            effective_bounds_min_m: eff_bounds.map(|b| b.0),
            effective_bounds_max_m: eff_bounds.map(|b| b.1),
            mask_sha256: Some(mask_hash),
        },
    };
    Ok((layout, cell_size_m, roi, target))
}

fn slice_and_filter_fdm_mask(
    full_mask: &[u8],
    nx_full: usize,
    ny_full: usize,
    roi: SpatialRoi,
    origin_m: Option<[f64; 3]>,
    cell_size_m: [f64; 3],
    phys_roi: Option<([f64; 3], [f64; 3])>,
) -> Result<(Vec<u8>, usize, Option<([f64; 3], [f64; 3])>), ApiError> {
    let nz = roi.nz();
    let ny = roi.ny();
    let nx = roi.nx();
    let mut mask_roi = vec![0u8; nz * ny * nx];
    let mut active_count = 0usize;
    let mut min_c = [usize::MAX; 3];
    let mut max_c = [0usize; 3];

    for iz in 0..nz {
        let gz = roi.z0 + iz;
        for iy in 0..ny {
            let gy = roi.y0 + iy;
            for ix in 0..nx {
                let gx = roi.x0 + ix;
                let full_idx = (gz * ny_full + gy) * nx_full + gx;
                let mut active = full_mask.get(full_idx).copied().unwrap_or(0) != 0;
                if active {
                    if let (Some(orig), Some((bmin, bmax))) = (origin_m, phys_roi) {
                        let cx = orig[0] + (gx as f64 + 0.5) * cell_size_m[0];
                        let cy = orig[1] + (gy as f64 + 0.5) * cell_size_m[1];
                        let cz = orig[2] + (gz as f64 + 0.5) * cell_size_m[2];
                        active = cx >= bmin[0]
                            && cx <= bmax[0]
                            && cy >= bmin[1]
                            && cy <= bmax[1]
                            && cz >= bmin[2]
                            && cz <= bmax[2];
                    }
                }
                if active {
                    mask_roi[(iz * ny + iy) * nx + ix] = 1;
                    active_count += 1;
                    min_c[0] = min_c[0].min(gx);
                    min_c[1] = min_c[1].min(gy);
                    min_c[2] = min_c[2].min(gz);
                    max_c[0] = max_c[0].max(gx + 1);
                    max_c[1] = max_c[1].max(gy + 1);
                    max_c[2] = max_c[2].max(gz + 1);
                }
            }
        }
    }

    if active_count == 0 {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "empty_target_mask",
            "Selected target scope / ROI intersection contains zero active cells.",
        ));
    }

    let bounds = origin_m.map(|orig| {
        (
            [
                orig[0] + min_c[0] as f64 * cell_size_m[0],
                orig[1] + min_c[1] as f64 * cell_size_m[1],
                orig[2] + min_c[2] as f64 * cell_size_m[2],
            ],
            [
                orig[0] + max_c[0] as f64 * cell_size_m[0],
                orig[1] + max_c[1] as f64 * cell_size_m[1],
                orig[2] + max_c[2] as f64 * cell_size_m[2],
            ],
        )
    });

    Ok((mask_roi, active_count, bounds))
}
