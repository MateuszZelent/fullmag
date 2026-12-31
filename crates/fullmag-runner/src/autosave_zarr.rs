use crate::autosave_storage::{
    update_artifact_manifest, AutosaveTargetWriter, ContinuousIndexEntry, FieldSampleLayout,
    StageManifest, StageSampleCoordinate,
};
use fullmag_ir::AutosaveLayoutIR;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const ZARR_STAGE_BUFFER_CAPACITY_BYTES: usize = 256 * 1024;
const ZARR_STAGE_FLUSH_INTERVAL: Duration = Duration::from_secs(30);
/// Completed field chunks that may wait for their sync and shape publication.
const ZARR_FIELD_PENDING_CHUNKS: usize = 8;
/// One chunk file holds as many samples as fit here, so the number of files
/// follows the saved volume instead of the number of samples.
const ZARR_FIELD_CHUNK_TARGET_BYTES: usize = 16 * 1024 * 1024;
const ZARR_FIELD_CHUNK_MAX_ROWS: usize = 4096;

pub const ZARR_TARGET_DOMAINS_SCHEMA_VERSION: &str = "fullmag.zarr_target_domains.v1";

pub struct ZarrAutosaveWriter {
    root: PathBuf,
    current: Option<ZarrStage>,
    claimed_orbit: Option<String>,
    latest_provenance: Option<serde_json::Value>,
    // Current stage's immutable magnetic support, not inherited from a prior stage.
    fdm_texture_layout: Option<serde_json::Value>,
    fem_mesh: Option<Box<crate::types::FemMeshPayload>>,
    target_domains: Option<Box<ZarrTargetDomainsPayload>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ZarrTargetObjectEntry {
    pub object_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub numeric_ids: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_markers: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mesh_part_ids: Vec<String>,
    pub active_sample_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_min_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_max_m: Option<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ZarrTargetRegionEntry {
    pub region_id: String,
    pub object_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub numeric_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub element_markers: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mesh_part_ids: Vec<String>,
    pub active_sample_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_min_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_max_m: Option<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ZarrTargetMultilayerEntry {
    pub layer_id: String,
    pub object_id: String,
    pub name: String,
    pub native_grid: [usize; 3],
    pub native_cell_size_m: [f64; 3],
    pub native_origin_m: [f64; 3],
    pub value_offset: usize,
    pub value_count: usize,
    pub active_sample_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_grid_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub membership_array_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_mask_array_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub region_legend: Vec<fullmag_ir::FdmRegionLegendEntryIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ZarrTargetDomainsDocument {
    pub schema_version: String,
    pub discretization: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_legend_fingerprint: Option<String>,
    pub sample_order: String,
    pub coordinate_frame: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty_cell_encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_cells: Option<[usize; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell_size_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_min_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_max_m: Option<[f64; 3]>,
    pub total_sample_count: usize,
    pub magnetic_sample_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub membership_array_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_mask_array_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<ZarrTargetObjectEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<ZarrTargetRegionEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<ZarrTargetMultilayerEntry>,
}

#[derive(Debug, Clone)]
pub struct ZarrU32DomainArray {
    pub rel_path: String,
    pub shape_zyx: [usize; 3],
    pub data: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct ZarrU8DomainArray {
    pub rel_path: String,
    pub shape_zyx: [usize; 3],
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct ZarrTargetDomainsPayload {
    pub document: ZarrTargetDomainsDocument,
    pub membership_arrays: Vec<ZarrU32DomainArray>,
    pub active_mask_arrays: Vec<ZarrU8DomainArray>,
}

fn sanitize_zarr_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "layer".to_string()
    } else {
        out
    }
}

fn fdm_cell_bounds(
    indices: impl IntoIterator<Item = usize>,
    nx: usize,
    ny: usize,
    origin_m: [f64; 3],
    cell_size_m: [f64; 3],
) -> Option<([f64; 3], [f64; 3])> {
    let plane = nx.checked_mul(ny)?;
    if plane == 0 {
        return None;
    }
    let mut min_c = [usize::MAX; 3];
    let mut max_c = [0usize; 3];
    let mut any = false;
    for idx in indices {
        let ix = idx % nx;
        let iy = (idx / nx) % ny;
        let iz = idx / plane;
        min_c[0] = min_c[0].min(ix);
        min_c[1] = min_c[1].min(iy);
        min_c[2] = min_c[2].min(iz);
        max_c[0] = max_c[0].max(ix + 1);
        max_c[1] = max_c[1].max(iy + 1);
        max_c[2] = max_c[2].max(iz + 1);
        any = true;
    }
    if !any {
        return None;
    }
    Some((
        [
            origin_m[0] + min_c[0] as f64 * cell_size_m[0],
            origin_m[1] + min_c[1] as f64 * cell_size_m[1],
            origin_m[2] + min_c[2] as f64 * cell_size_m[2],
        ],
        [
            origin_m[0] + max_c[0] as f64 * cell_size_m[0],
            origin_m[1] + max_c[1] as f64 * cell_size_m[1],
            origin_m[2] + max_c[2] as f64 * cell_size_m[2],
        ],
    ))
}

fn fallback_fdm_fingerprint(
    origin_m: [f64; 3],
    counts: [usize; 3],
    cell_size_m: [f64; 3],
    membership: &[u32],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"fullmag.zarr_fdm_domains.v1|");
    for v in origin_m {
        hasher.update(v.to_le_bytes());
    }
    for n in counts {
        hasher.update((n as u64).to_le_bytes());
    }
    for d in cell_size_m {
        hasher.update(d.to_le_bytes());
    }
    for &m in membership {
        hasher.update(m.to_le_bytes());
    }
    format!("{:x}", hasher.finalize())
}

impl ZarrTargetDomainsPayload {
    pub fn from_problem_and_plan(
        problem: &fullmag_ir::ProblemIR,
        plan: &fullmag_ir::ExecutionPlanIR,
        fem_mesh: Option<&crate::types::FemMeshPayload>,
    ) -> Option<Self> {
        let magnet_names: BTreeMap<String, String> = problem
            .magnets
            .iter()
            .map(|m| {
                let id = m.object_id.clone().unwrap_or_else(|| m.name.clone());
                (id, m.name.clone())
            })
            .collect();
        let region_names: BTreeMap<(String, String), String> = problem
            .object_regions
            .iter()
            .map(|r| ((r.owner_object.clone(), r.region_id.clone()), r.name.clone()))
            .collect();

        match &plan.backend_plan {
            fullmag_ir::BackendPlanIR::Fdm(fdm) => {
                let nx = fdm.grid.cells[0] as usize;
                let ny = fdm.grid.cells[1] as usize;
                let nz = fdm.grid.cells[2] as usize;
                let total = nx.checked_mul(ny)?.checked_mul(nz)?;
                if total == 0 {
                    return None;
                }
                let mut active_u8 = vec![1u8; total];
                if let Some(mask) = fdm.active_mask.as_deref() {
                    if mask.len() == total {
                        for (dst, &active) in active_u8.iter_mut().zip(mask.iter()) {
                            *dst = u8::from(active);
                        }
                    }
                }
                let mut membership = vec![0u32; total];
                for idx in 0..total {
                    if active_u8[idx] == 0 {
                        membership[idx] = u32::MAX;
                    } else {
                        membership[idx] = fdm.region_mask.get(idx).copied().unwrap_or(0);
                    }
                }
                let active_indices: Vec<usize> = active_u8
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &a)| (a != 0).then_some(i))
                    .collect();
                let magnetic_sample_count = active_indices.len();
                let bounds = fdm_cell_bounds(
                    active_indices.iter().copied(),
                    nx,
                    ny,
                    fdm.origin_m,
                    fdm.cell_size,
                );
                let cert = fdm.grid_certificate.as_ref();
                let topology_fingerprint = cert
                    .map(|c| c.grid_fingerprint.clone())
                    .unwrap_or_else(|| {
                        fallback_fdm_fingerprint(
                            fdm.origin_m,
                            [nx, ny, nz],
                            fdm.cell_size,
                            &membership,
                        )
                    });
                let region_legend_fingerprint =
                    cert.and_then(|c| c.region_legend_fingerprint.clone());
                let legend = cert.map(|c| c.region_legend.as_slice()).unwrap_or(&[]);

                let mut objects = Vec::new();
                let mut regions = Vec::new();
                if !legend.is_empty() {
                    let mut by_object: BTreeMap<String, Vec<u32>> = BTreeMap::new();
                    for entry in legend {
                        by_object
                            .entry(entry.object_id.clone())
                            .or_default()
                            .push(entry.numeric_id);
                        let reg_cells: Vec<usize> = membership
                            .iter()
                            .enumerate()
                            .filter_map(|(i, &m)| (m == entry.numeric_id).then_some(i))
                            .collect();
                        let reg_bounds = fdm_cell_bounds(
                            reg_cells.iter().copied(),
                            nx,
                            ny,
                            fdm.origin_m,
                            fdm.cell_size,
                        );
                        let reg_name = region_names
                            .get(&(entry.object_id.clone(), entry.region_id.clone()))
                            .cloned()
                            .unwrap_or_else(|| entry.region_id.clone());
                        regions.push(ZarrTargetRegionEntry {
                            region_id: entry.region_id.clone(),
                            object_id: entry.object_id.clone(),
                            name: reg_name,
                            numeric_id: Some(entry.numeric_id),
                            priority: Some(entry.priority),
                            element_markers: Vec::new(),
                            mesh_part_ids: Vec::new(),
                            active_sample_count: reg_cells.len(),
                            bounds_min_m: reg_bounds.map(|b| b.0),
                            bounds_max_m: reg_bounds.map(|b| b.1),
                        });
                    }
                    for (object_id, mut numeric_ids) in by_object {
                        numeric_ids.sort_unstable();
                        numeric_ids.dedup();
                        let id_set: BTreeSet<u32> = numeric_ids.iter().copied().collect();
                        let obj_cells: Vec<usize> = membership
                            .iter()
                            .enumerate()
                            .filter_map(|(i, &m)| {
                                (m != u32::MAX && id_set.contains(&m)).then_some(i)
                            })
                            .collect();
                        let obj_bounds = fdm_cell_bounds(
                            obj_cells.iter().copied(),
                            nx,
                            ny,
                            fdm.origin_m,
                            fdm.cell_size,
                        );
                        let name = magnet_names
                            .get(&object_id)
                            .cloned()
                            .unwrap_or_else(|| object_id.clone());
                        objects.push(ZarrTargetObjectEntry {
                            object_id,
                            name,
                            presentation_type: Some("ferromagnet".to_string()),
                            layer_id: None,
                            numeric_ids,
                            element_markers: Vec::new(),
                            mesh_part_ids: Vec::new(),
                            active_sample_count: obj_cells.len(),
                            bounds_min_m: obj_bounds.map(|b| b.0),
                            bounds_max_m: obj_bounds.map(|b| b.1),
                        });
                    }
                } else if let Some(first_mag) = problem.magnets.first() {
                    let object_id = first_mag
                        .object_id
                        .clone()
                        .unwrap_or_else(|| first_mag.name.clone());
                    let present_ids: Vec<u32> = membership
                        .iter()
                        .copied()
                        .filter(|&m| m != u32::MAX)
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect();
                    objects.push(ZarrTargetObjectEntry {
                        object_id,
                        name: first_mag.name.clone(),
                        presentation_type: Some("ferromagnet".to_string()),
                        layer_id: None,
                        numeric_ids: present_ids,
                        element_markers: Vec::new(),
                        mesh_part_ids: Vec::new(),
                        active_sample_count: magnetic_sample_count,
                        bounds_min_m: bounds.map(|b| b.0),
                        bounds_max_m: bounds.map(|b| b.1),
                    });
                }

                Some(Self {
                    document: ZarrTargetDomainsDocument {
                        schema_version: "fullmag.zarr_target_domains.v1".to_string(),
                        discretization: "fdm".to_string(),
                        topology_fingerprint: Some(topology_fingerprint),
                        region_legend_fingerprint,
                        sample_order: "z_major_zyx".to_string(),
                        coordinate_frame: "world_cartesian_m".to_string(),
                        empty_cell_encoding: Some("u32_max_inactive".to_string()),
                        grid_cells: Some([nx, ny, nz]),
                        cell_size_m: Some(fdm.cell_size),
                        origin_m: Some(fdm.origin_m),
                        bounds_min_m: bounds.map(|b| b.0),
                        bounds_max_m: bounds.map(|b| b.1),
                        total_sample_count: total,
                        magnetic_sample_count,
                        membership_array_path: Some("domains/region_membership".to_string()),
                        active_mask_array_path: Some("domains/active_mask".to_string()),
                        objects,
                        regions,
                        layers: Vec::new(),
                    },
                    membership_arrays: vec![ZarrU32DomainArray {
                        rel_path: "domains/region_membership".to_string(),
                        shape_zyx: [nz, ny, nx],
                        data: membership,
                    }],
                    active_mask_arrays: vec![ZarrU8DomainArray {
                        rel_path: "domains/active_mask".to_string(),
                        shape_zyx: [nz, ny, nx],
                        data: active_u8,
                    }],
                })
            }
            fullmag_ir::BackendPlanIR::FdmMultilayer(ml) => {
                if ml.layers.is_empty() {
                    return None;
                }
                let mut value_offset = 0usize;
                let mut magnetic_sample_count = 0usize;
                let mut global_min = [f64::INFINITY; 3];
                let mut global_max = [f64::NEG_INFINITY; 3];
                let mut objects = Vec::new();
                let mut regions = Vec::new();
                let mut layers = Vec::new();
                let mut membership_arrays = Vec::new();
                let mut active_mask_arrays = Vec::new();
                let mut fp_hasher = Sha256::new();
                fp_hasher.update(b"fullmag.zarr_fdm_multilayer_domains.v1|");

                for (layer_idx, layer) in ml.layers.iter().enumerate() {
                    let nx = layer.native_grid[0] as usize;
                    let ny = layer.native_grid[1] as usize;
                    let nz = layer.native_grid[2] as usize;
                    let value_count = nx.checked_mul(ny)?.checked_mul(nz)?;
                    if value_count == 0 {
                        continue;
                    }
                    let mut active_u8 = vec![1u8; value_count];
                    if let Some(mask) = layer.native_active_mask.as_deref() {
                        if mask.len() == value_count {
                            for (dst, &active) in active_u8.iter_mut().zip(mask.iter()) {
                                *dst = u8::from(active);
                            }
                        }
                    }
                    let mut membership = vec![0u32; value_count];
                    for idx in 0..value_count {
                        if active_u8[idx] == 0 {
                            membership[idx] = u32::MAX;
                        } else {
                            membership[idx] = layer
                                .native_region_mask
                                .as_deref()
                                .and_then(|m| m.get(idx).copied())
                                .unwrap_or((layer_idx + 1) as u32);
                        }
                    }
                    let active_indices: Vec<usize> = active_u8
                        .iter()
                        .enumerate()
                        .filter_map(|(i, &a)| (a != 0).then_some(i))
                        .collect();
                    let layer_active_count = active_indices.len();
                    magnetic_sample_count += layer_active_count;
                    let layer_bounds = fdm_cell_bounds(
                        active_indices.iter().copied(),
                        nx,
                        ny,
                        layer.native_origin,
                        layer.native_cell_size,
                    );
                    if let Some((bmin, bmax)) = layer_bounds {
                        for ax in 0..3 {
                            global_min[ax] = global_min[ax].min(bmin[ax]);
                            global_max[ax] = global_max[ax].max(bmax[ax]);
                        }
                    }
                    let layer_fp = fallback_fdm_fingerprint(
                        layer.native_origin,
                        [nx, ny, nz],
                        layer.native_cell_size,
                        &membership,
                    );
                    fp_hasher.update(layer.layer_id.as_bytes());
                    fp_hasher.update(layer_fp.as_bytes());

                    let seg = format!("{:02}_{}", layer_idx, sanitize_zarr_segment(&layer.layer_id));
                    let mem_rel = format!("domains/layers/{seg}/region_membership");
                    let act_rel = format!("domains/layers/{seg}/active_mask");
                    let legend = layer.native_region_legend.clone().unwrap_or_default();
                    let numeric_ids: Vec<u32> = if !legend.is_empty() {
                        legend.iter().map(|e| e.numeric_id).collect()
                    } else {
                        vec![(layer_idx + 1) as u32]
                    };
                    for entry in &legend {
                        let reg_cells: Vec<usize> = membership
                            .iter()
                            .enumerate()
                            .filter_map(|(i, &m)| (m == entry.numeric_id).then_some(i))
                            .collect();
                        let reg_bounds = fdm_cell_bounds(
                            reg_cells.iter().copied(),
                            nx,
                            ny,
                            layer.native_origin,
                            layer.native_cell_size,
                        );
                        let reg_name = region_names
                            .get(&(entry.object_id.clone(), entry.region_id.clone()))
                            .cloned()
                            .unwrap_or_else(|| entry.region_id.clone());
                        regions.push(ZarrTargetRegionEntry {
                            region_id: entry.region_id.clone(),
                            object_id: entry.object_id.clone(),
                            name: reg_name,
                            numeric_id: Some(entry.numeric_id),
                            priority: Some(entry.priority),
                            element_markers: Vec::new(),
                            mesh_part_ids: Vec::new(),
                            active_sample_count: reg_cells.len(),
                            bounds_min_m: reg_bounds.map(|b| b.0),
                            bounds_max_m: reg_bounds.map(|b| b.1),
                        });
                    }
                    let obj_name = magnet_names
                        .get(&layer.object_id)
                        .cloned()
                        .unwrap_or_else(|| layer.magnet_name.clone());
                    objects.push(ZarrTargetObjectEntry {
                        object_id: layer.object_id.clone(),
                        name: obj_name.clone(),
                        presentation_type: Some("ferromagnet".to_string()),
                        layer_id: Some(layer.layer_id.clone()),
                        numeric_ids,
                        element_markers: Vec::new(),
                        mesh_part_ids: Vec::new(),
                        active_sample_count: layer_active_count,
                        bounds_min_m: layer_bounds.map(|b| b.0),
                        bounds_max_m: layer_bounds.map(|b| b.1),
                    });
                    layers.push(ZarrTargetMultilayerEntry {
                        layer_id: layer.layer_id.clone(),
                        object_id: layer.object_id.clone(),
                        name: obj_name,
                        native_grid: [nx, ny, nz],
                        native_cell_size_m: layer.native_cell_size,
                        native_origin_m: layer.native_origin,
                        value_offset,
                        value_count,
                        active_sample_count: layer_active_count,
                        native_grid_fingerprint: Some(layer_fp),
                        membership_array_path: Some(mem_rel.clone()),
                        active_mask_array_path: Some(act_rel.clone()),
                        region_legend: legend,
                    });
                    membership_arrays.push(ZarrU32DomainArray {
                        rel_path: mem_rel,
                        shape_zyx: [nz, ny, nx],
                        data: membership,
                    });
                    active_mask_arrays.push(ZarrU8DomainArray {
                        rel_path: act_rel,
                        shape_zyx: [nz, ny, nx],
                        data: active_u8,
                    });
                    value_offset += value_count;
                }

                let topology_fingerprint = ml
                    .grid_certificate
                    .as_ref()
                    .map(|c| c.grid_fingerprint.clone())
                    .unwrap_or_else(|| format!("{:x}", fp_hasher.finalize()));
                let has_bounds = global_min.iter().all(|v| v.is_finite())
                    && global_max.iter().all(|v| v.is_finite());

                Some(Self {
                    document: ZarrTargetDomainsDocument {
                        schema_version: "fullmag.zarr_target_domains.v1".to_string(),
                        discretization: "fdm_multilayer".to_string(),
                        topology_fingerprint: Some(topology_fingerprint),
                        region_legend_fingerprint: None,
                        sample_order: "concatenated_native_layers_z_major".to_string(),
                        coordinate_frame: "world_cartesian_m".to_string(),
                        empty_cell_encoding: Some("u32_max_inactive".to_string()),
                        grid_cells: None,
                        cell_size_m: None,
                        origin_m: None,
                        bounds_min_m: has_bounds.then_some(global_min),
                        bounds_max_m: has_bounds.then_some(global_max),
                        total_sample_count: value_offset,
                        magnetic_sample_count,
                        membership_array_path: None,
                        active_mask_array_path: None,
                        objects,
                        regions,
                        layers,
                    },
                    membership_arrays,
                    active_mask_arrays,
                })
            }
            fullmag_ir::BackendPlanIR::Fem(fem) => {
                let mesh = fem_mesh?;
                let topology_fingerprint = crate::types::fem_mesh_topology_fingerprint(mesh);
                let total_sample_count = mesh.nodes.len();
                let mut magnetic_nodes = BTreeSet::new();
                let mut obj_parts: BTreeMap<String, Vec<&crate::types::FemMeshPartPayload>> =
                    BTreeMap::new();
                for part in &mesh.mesh_parts {
                    if part.role == "magnetic_object" {
                        if let Some(oid) = part.object_id.as_deref() {
                            obj_parts.entry(oid.to_string()).or_default().push(part);
                        }
                    }
                }
                let mut objects = Vec::new();
                let mut regions = Vec::new();
                if !obj_parts.is_empty() {
                    for (object_id, parts) in obj_parts {
                        let mut obj_nodes = BTreeSet::new();
                        let mut markers = BTreeSet::new();
                        let mut part_ids = Vec::new();
                        for part in parts {
                            part_ids.push(part.id.clone());
                            if !part.node_indices.is_empty() {
                                for &nid in &part.node_indices {
                                    obj_nodes.insert(nid as usize);
                                }
                            } else {
                                let start = part.node_start as usize;
                                let end = start.saturating_add(part.node_count as usize);
                                for nid in start..end.min(total_sample_count) {
                                    obj_nodes.insert(nid);
                                }
                            }
                            let es = part.element_start as usize;
                            let ee = es.saturating_add(part.element_count as usize);
                            for eidx in es..ee.min(mesh.cells.len()) {
                                if let Some(&m) = mesh.element_markers.get(eidx) {
                                    if m != 0 {
                                        markers.insert(m);
                                    }
                                }
                                if let Some(nodes) = mesh.cells.item_nodes(eidx) {
                                    for &nid in nodes {
                                        obj_nodes.insert(nid as usize);
                                    }
                                }
                            }
                        }
                        magnetic_nodes.extend(obj_nodes.iter().copied());
                        let (bmin, bmax) = fem_node_bounds(&mesh.nodes, &obj_nodes);
                        let name = magnet_names
                            .get(&object_id)
                            .cloned()
                            .unwrap_or_else(|| object_id.clone());
                        objects.push(ZarrTargetObjectEntry {
                            object_id,
                            name,
                            presentation_type: Some("ferromagnet".to_string()),
                            layer_id: None,
                            numeric_ids: Vec::new(),
                            element_markers: markers.into_iter().collect(),
                            mesh_part_ids: part_ids,
                            active_sample_count: obj_nodes.len(),
                            bounds_min_m: bmin,
                            bounds_max_m: bmax,
                        });
                    }
                } else {
                    for seg in &mesh.object_segments {
                        if seg.object_id == "__air__" {
                            continue;
                        }
                        let mut obj_nodes = BTreeSet::new();
                        let mut markers = BTreeSet::new();
                        let ns = seg.node_start as usize;
                        let ne = ns.saturating_add(seg.node_count as usize);
                        for nid in ns..ne.min(total_sample_count) {
                            obj_nodes.insert(nid);
                        }
                        let es = seg.element_start as usize;
                        let ee = es.saturating_add(seg.element_count as usize);
                        for eidx in es..ee.min(mesh.cells.len()) {
                            if let Some(&m) = mesh.element_markers.get(eidx) {
                                if m != 0 {
                                    markers.insert(m);
                                }
                            }
                            if let Some(nodes) = mesh.cells.item_nodes(eidx) {
                                for &nid in nodes {
                                    obj_nodes.insert(nid as usize);
                                }
                            }
                        }
                        magnetic_nodes.extend(obj_nodes.iter().copied());
                        let (bmin, bmax) = fem_node_bounds(&mesh.nodes, &obj_nodes);
                        let name = magnet_names
                            .get(&seg.object_id)
                            .cloned()
                            .unwrap_or_else(|| seg.object_id.clone());
                        objects.push(ZarrTargetObjectEntry {
                            object_id: seg.object_id.clone(),
                            name,
                            presentation_type: Some("ferromagnet".to_string()),
                            layer_id: None,
                            numeric_ids: Vec::new(),
                            element_markers: markers.into_iter().collect(),
                            mesh_part_ids: Vec::new(),
                            active_sample_count: obj_nodes.len(),
                            bounds_min_m: bmin,
                            bounds_max_m: bmax,
                        });
                    }
                }

                // Map explicitly authored object_regions that match FEM region_materials / mesh_parts.
                for reg in &problem.object_regions {
                    if !reg.enabled {
                        continue;
                    }
                    let matching_parts: Vec<&crate::types::FemMeshPartPayload> = mesh
                        .mesh_parts
                        .iter()
                        .filter(|p| {
                            p.role == "magnetic_object"
                                && p.object_id.as_deref() == Some(reg.owner_object.as_str())
                                && (p.id == reg.region_id
                                    || p.id.ends_with(&format!(":{}", reg.region_id))
                                    || p.label == reg.name)
                        })
                        .collect();
                    let matching_markers: Vec<u32> = fem
                        .region_materials
                        .iter()
                        .filter(|rm| rm.object_id == reg.region_id)
                        .map(|rm| rm.element_marker)
                        .collect();
                    if matching_parts.is_empty() && matching_markers.is_empty() {
                        continue;
                    }
                    let mut reg_nodes = BTreeSet::new();
                    let mut markers: BTreeSet<u32> = matching_markers.into_iter().collect();
                    let mut part_ids = Vec::new();
                    for part in matching_parts {
                        part_ids.push(part.id.clone());
                        let es = part.element_start as usize;
                        let ee = es.saturating_add(part.element_count as usize);
                        for eidx in es..ee.min(mesh.cells.len()) {
                            if let Some(&m) = mesh.element_markers.get(eidx) {
                                if m != 0 {
                                    markers.insert(m);
                                }
                            }
                            if let Some(nodes) = mesh.cells.item_nodes(eidx) {
                                for &nid in nodes {
                                    reg_nodes.insert(nid as usize);
                                }
                            }
                        }
                    }
                    for (eidx, &m) in mesh.element_markers.iter().enumerate() {
                        if markers.contains(&m) {
                            if let Some(nodes) = mesh.cells.item_nodes(eidx) {
                                for &nid in nodes {
                                    reg_nodes.insert(nid as usize);
                                }
                            }
                        }
                    }
                    let (bmin, bmax) = fem_node_bounds(&mesh.nodes, &reg_nodes);
                    regions.push(ZarrTargetRegionEntry {
                        region_id: reg.region_id.clone(),
                        object_id: reg.owner_object.clone(),
                        name: reg.name.clone(),
                        numeric_id: None,
                        priority: Some(reg.priority),
                        element_markers: markers.into_iter().collect(),
                        mesh_part_ids: part_ids,
                        active_sample_count: reg_nodes.len(),
                        bounds_min_m: bmin,
                        bounds_max_m: bmax,
                    });
                }

                if magnetic_nodes.is_empty() {
                    for (eidx, &m) in mesh.element_markers.iter().enumerate() {
                        if m == 0 {
                            continue;
                        }
                        if let Some(nodes) = mesh.cells.item_nodes(eidx) {
                            for &nid in nodes {
                                magnetic_nodes.insert(nid as usize);
                            }
                        }
                    }
                }
                let (bmin, bmax) = fem_node_bounds(&mesh.nodes, &magnetic_nodes);

                Some(Self {
                    document: ZarrTargetDomainsDocument {
                        schema_version: "fullmag.zarr_target_domains.v1".to_string(),
                        discretization: "fem".to_string(),
                        topology_fingerprint: Some(topology_fingerprint),
                        region_legend_fingerprint: None,
                        sample_order: "fem_canonical_node_ordinal".to_string(),
                        coordinate_frame: "world_cartesian_m".to_string(),
                        empty_cell_encoding: None,
                        grid_cells: None,
                        cell_size_m: None,
                        origin_m: None,
                        bounds_min_m: bmin,
                        bounds_max_m: bmax,
                        total_sample_count,
                        magnetic_sample_count: magnetic_nodes.len(),
                        membership_array_path: None,
                        active_mask_array_path: None,
                        objects,
                        regions,
                        layers: Vec::new(),
                    },
                    membership_arrays: Vec::new(),
                    active_mask_arrays: Vec::new(),
                })
            }
            _ => None,
        }
    }
}

fn fem_node_bounds(nodes: &[[f64; 3]], indices: &BTreeSet<usize>) -> (Option<[f64; 3]>, Option<[f64; 3]>) {
    if indices.is_empty() {
        return (None, None);
    }
    let mut bmin = [f64::INFINITY; 3];
    let mut bmax = [f64::NEG_INFINITY; 3];
    for &idx in indices {
        if let Some(pt) = nodes.get(idx) {
            for ax in 0..3 {
                bmin[ax] = bmin[ax].min(pt[ax]);
                bmax[ax] = bmax[ax].max(pt[ax]);
            }
        }
    }
    if bmin.iter().all(|v| v.is_finite()) && bmax.iter().all(|v| v.is_finite()) {
        (Some(bmin), Some(bmax))
    } else {
        (None, None)
    }
}

fn write_zarr_u32_3d_array(stage_path: &Path, arr: &ZarrU32DomainArray) -> Result<(), String> {
    let dir = stage_path.join(&arr.rel_path);
    if let Some(parent) = dir.parent() {
        let mut cursor = stage_path.to_path_buf();
        if let Ok(rel_parent) = parent.strip_prefix(stage_path) {
            for comp in rel_parent.components() {
                cursor.push(comp);
                initialize_group(&cursor)?;
            }
        }
    }
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let [nz, ny, nx] = arr.shape_zyx;
    write_json(
        &dir.join(".zarray"),
        &json!({
            "zarr_format": 2,
            "shape": [nz, ny, nx],
            "chunks": [nz.max(1), ny.max(1), nx.max(1)],
            "dtype": "<u4",
            "compressor": null,
            "fill_value": u32::MAX,
            "order": "C",
            "filters": null,
            "dimension_separator": "."
        }),
    )?;
    write_json(
        &dir.join(".zattrs"),
        &json!({
            "dimension_order": ["z", "y", "x"],
            "empty_cell_encoding": "u32_max_inactive"
        }),
    )?;
    let mut bytes = Vec::with_capacity(arr.data.len() * std::mem::size_of::<u32>());
    for &v in &arr.data {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    write_bytes_atomic(&dir.join("0.0.0"), &bytes)
}

fn write_zarr_u8_3d_array(stage_path: &Path, arr: &ZarrU8DomainArray) -> Result<(), String> {
    let dir = stage_path.join(&arr.rel_path);
    if let Some(parent) = dir.parent() {
        let mut cursor = stage_path.to_path_buf();
        if let Ok(rel_parent) = parent.strip_prefix(stage_path) {
            for comp in rel_parent.components() {
                cursor.push(comp);
                initialize_group(&cursor)?;
            }
        }
    }
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let [nz, ny, nx] = arr.shape_zyx;
    write_json(
        &dir.join(".zarray"),
        &json!({
            "zarr_format": 2,
            "shape": [nz, ny, nx],
            "chunks": [nz.max(1), ny.max(1), nx.max(1)],
            "dtype": "|u1",
            "compressor": null,
            "fill_value": 0,
            "order": "C",
            "filters": null,
            "dimension_separator": "."
        }),
    )?;
    write_json(
        &dir.join(".zattrs"),
        &json!({
            "dimension_order": ["z", "y", "x"]
        }),
    )?;
    write_bytes_atomic(&dir.join("0.0.0"), &arr.data)
}

struct ZarrStage {
    manifest: StageManifest,
    path: PathBuf,
    table_samples: usize,
    table_pending_path: PathBuf,
    table_writer: Option<BufWriter<fs::File>>,
    table_last_flush: Option<Instant>,
    table_published: bool,
    append_failure: Option<String>,
    continuous_index_writer: Option<BufWriter<fs::File>>,
    continuous_index_last_flush: Option<Instant>,
    continuous_index_pending_path: PathBuf,
    continuous_index_entries: usize,
    continuous_index_published: bool,
    field_samples: std::collections::BTreeMap<String, usize>,
    field_times_s: std::collections::BTreeMap<String, Vec<f64>>,
    field_widths: std::collections::BTreeMap<String, usize>,
    field_metadata_published: std::collections::BTreeMap<String, usize>,
    field_chunks: std::collections::BTreeMap<String, FieldChunkBuffer>,
    field_layouts: std::collections::BTreeMap<String, FieldSampleLayout>,
    field_metadata_last_flush: Option<Instant>,
}

/// Samples of the chunk being filled. They stay in RAM until the chunk is
/// complete, the periodic flush is due, or the stage ends.
struct FieldChunkBuffer {
    chunk_rows: usize,
    chunk_index: usize,
    values: Vec<f64>,
    /// `values` holds samples that the chunk file does not contain yet.
    dirty: bool,
    /// The current chunk already exists on disk with fewer samples.
    partially_published: bool,
    unsynced_chunks: Vec<PathBuf>,
}

impl FieldChunkBuffer {
    fn new(chunk_rows: usize) -> Self {
        Self {
            chunk_rows,
            chunk_index: 0,
            values: Vec::new(),
            dirty: false,
            partially_published: false,
            unsynced_chunks: Vec::new(),
        }
    }

    fn is_full(&self, width: usize) -> bool {
        self.values.len() >= self.chunk_rows.saturating_mul(width)
    }

    /// Write the buffered samples. Unused rows of an incomplete chunk become a
    /// file hole, because Zarr v2 requires every chunk to have the full size.
    fn publish(&mut self, field: &Path, width: usize) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        let path = field.join(format!("{}.0", self.chunk_index));
        let full_values = self
            .chunk_rows
            .checked_mul(width)
            .ok_or_else(|| "Zarr field chunk size overflow".to_string())?;
        if self.partially_published {
            // Never expose a half-written chunk that the published shape uses.
            let temporary = field.join(format!(".{}.0.tmp", self.chunk_index));
            let _ = fs::remove_file(&temporary);
            write_f64_chunk(&temporary, &self.values, full_values)?
                .sync_all()
                .map_err(|error| {
                    format!(
                        "failed to sync Zarr field chunk '{}': {error}",
                        temporary.display()
                    )
                })?;
            replace_file_atomically(&temporary, &path)?;
        } else {
            write_f64_chunk(&path, &self.values, full_values)?;
            self.unsynced_chunks.push(path);
        }
        self.dirty = false;
        if self.is_full(width) {
            self.values.clear();
            self.chunk_index += 1;
            self.partially_published = false;
        } else {
            self.partially_published = true;
        }
        Ok(())
    }

    fn sync(&mut self) -> Result<(), String> {
        for chunk in &self.unsynced_chunks {
            OpenOptions::new()
                .write(true)
                .open(chunk)
                .and_then(|file| file.sync_all())
                .map_err(|error| {
                    format!(
                        "failed to sync Zarr field chunk '{}': {error}",
                        chunk.display()
                    )
                })?;
        }
        self.unsynced_chunks.clear();
        Ok(())
    }
}

fn field_chunk_rows(width: usize) -> usize {
    let row_bytes = width.max(1).saturating_mul(std::mem::size_of::<f64>());
    (ZARR_FIELD_CHUNK_TARGET_BYTES / row_bytes).clamp(1, ZARR_FIELD_CHUNK_MAX_ROWS)
}

struct StageClaimGuard {
    root: PathBuf,
    stage_dir: PathBuf,
    stage_path: PathBuf,
    committed: bool,
}

impl StageClaimGuard {
    fn commit(&mut self) {
        self.committed = true;
    }
}

impl Drop for StageClaimGuard {
    fn drop(&mut self) {
        if !self.committed && !path_entry_exists(&self.stage_path).unwrap_or(true) {
            remove_empty_staging_dirs(&self.root, &self.stage_dir.join("claim"));
        }
    }
}

impl ZarrAutosaveWriter {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            current: None,
            claimed_orbit: None,
            latest_provenance: None,
            fdm_texture_layout: None,
            fem_mesh: None,
            target_domains: None,
        }
    }

    pub(crate) fn with_fem_mesh(mut self, mesh: Option<Box<crate::types::FemMeshPayload>>) -> Self {
        self.fem_mesh = mesh;
        self
    }

    pub(crate) fn with_fdm_texture_layout(mut self, layout: Option<serde_json::Value>) -> Self {
        self.fdm_texture_layout = layout;
        self
    }

    pub fn with_target_domains(
        mut self,
        target_domains: Option<Box<ZarrTargetDomainsPayload>>,
    ) -> Self {
        self.target_domains = target_domains;
        self
    }

    pub fn store_path(&self, target: &str) -> PathBuf {
        self.root.join(format!("{target}.zarr"))
    }

    /// Reserve a fresh, single-run target. A stage claim alone does not
    /// protect root attributes, descriptors, or another stage's manifest.
    #[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
    pub(crate) fn claim_new_store(&mut self, target: &str) -> Result<PathBuf, String> {
        if self.claimed_orbit.is_some() || self.current.is_some() {
            return Err("An orbit writer may claim only one fresh store".into());
        }
        for path in [
            self.root.join(format!("{target}.autosave.json")),
            self.root.join(format!(".{target}.autosave.json.tmp")),
            self.root.join(".autosave-staging").join(target),
        ] {
            if path_entry_exists(&path)? {
                return Err(format!(
                    "Refusing to overwrite existing orbit metadata '{}'",
                    path.display()
                ));
            }
        }
        let store = self.store_path(target);
        fs::create_dir_all(&self.root).map_err(|error| error.to_string())?;
        fs::create_dir(&store)
            .map_err(|error| format!("Cannot claim orbit store '{}': {error}", store.display()))?;
        self.claimed_orbit = Some(target.to_owned());
        Ok(store)
    }

    pub fn update_provenance(&mut self, provenance: &serde_json::Value) -> Result<(), String> {
        self.latest_provenance = Some(provenance.clone());
        let root = self.root.clone();
        let current = self
            .current
            .as_mut()
            .ok_or_else(|| "Zarr autosave has no active stage".to_string())?;
        current.manifest.provenance = Some(provenance.clone());
        update_json_property(
            &root
                .join(format!("{}.zarr", current.manifest.target))
                .join(".zattrs"),
            "provenance",
            provenance.clone(),
        )?;
        update_json_property(
            &current.path.join("manifest.json"),
            "provenance",
            provenance.clone(),
        )?;
        for quantity in &current.manifest.field_quantities {
            let path = current.path.join("fields").join(quantity).join(".zattrs");
            if path.is_file() {
                update_json_property(&path, "provenance", provenance.clone())?;
                if let Ok(bytes) = fs::read(&path) {
                    if let Ok(mut attrs) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                        enrich_mechanical_zarr_attrs(&mut attrs, quantity, Some(provenance));
                        write_json(&path, &attrs)?;
                    }
                }
            }
        }
        if !current.manifest.table_quantities.is_empty() {
            update_json_property(
                &current.path.join("table").join(".zattrs"),
                "provenance",
                provenance.clone(),
            )?;
        }
        Ok(())
    }

    /// Returns whether new field samples were published.
    pub(crate) fn flush_field_metadata_due(&mut self, now: Instant) -> Result<bool, String> {
        let Some(current) = self.current.as_mut() else {
            return Ok(false);
        };
        let due = field_metadata_flush_due(current, now);
        if due {
            flush_field_metadata_at(current, now)?;
        }
        Ok(due)
    }

    pub(crate) fn flush_field_metadata_pending(&mut self) -> Result<(), String> {
        let Some(current) = self.current.as_mut() else {
            return Ok(());
        };
        flush_field_metadata_at(current, Instant::now())
    }

    /// Publish the last samples of the stage without padding. A later sample
    /// is still valid, but the stage then keeps the smaller chunks.
    pub(crate) fn flush_final_fields(&mut self) -> Result<(), String> {
        if let Some(current) = self.current.as_mut() {
            shrink_single_field_chunks(current);
        }
        self.flush_field_metadata_pending()
    }
}

fn update_json_property(
    path: &Path,
    property: &str,
    value: serde_json::Value,
) -> Result<(), String> {
    let mut document: serde_json::Value = serde_json::from_slice(
        &fs::read(path).map_err(|error| format!("failed to read '{}': {error}", path.display()))?,
    )
    .map_err(|error| format!("failed to decode '{}': {error}", path.display()))?;
    document[property] = value;
    write_json(path, &document)
}

impl AutosaveTargetWriter for ZarrAutosaveWriter {
    fn begin_stage(&mut self, manifest: &StageManifest) -> Result<(), String> {
        if self.current.is_some() {
            return Err("Zarr autosave already has an active stage".into());
        }
        if let Some(target) = &self.claimed_orbit {
            if &manifest.target != target
                || manifest.complete
                || manifest.field_sample_count != 0
                || manifest.table_sample_count != 0
                || !manifest.table_quantities.is_empty()
                || manifest.field_quantities.len() != 1
                || manifest.field_quantities[0] != "m"
            {
                return Err(
                    "A claimed orbit store requires a new magnetization stage for its target"
                        .into(),
                );
            }
        }
        let mut effective_manifest = manifest.clone();
        if effective_manifest.provenance.is_none() {
            effective_manifest.provenance = self.latest_provenance.clone();
        }
        // A continuous target may inherit execution provenance from a previous
        // stage. Its magnetic support must always come from the current plan.
        if let Some(layout) = self.fdm_texture_layout.as_ref() {
            let provenance = effective_manifest.provenance
                .get_or_insert_with(|| serde_json::json!({}));
            let object = provenance.as_object_mut()
                .ok_or("stage provenance must be an object")?;
            object.insert("layout".into(), layout.clone());
        } else if let Some(object) = effective_manifest.provenance.as_mut()
            .and_then(serde_json::Value::as_object_mut)
        {
            if object.get("layout").and_then(|v| v.get("backend"))
                .and_then(serde_json::Value::as_str)
                .is_some_and(|backend| matches!(backend, "fdm" | "fdm_multilayer"))
            {
                object.remove("layout");
            }
        }
        if let Some(provenance) = effective_manifest.provenance.clone() {
            self.latest_provenance = Some(provenance);
        }
        let store = self.store_path(&effective_manifest.target);
        let stage_path = store.join("stages").join(format!(
            "stage_{:04}_{}",
            effective_manifest.stage_index, effective_manifest.stage_id
        ));
        let mut stage_claim = claim_stage(&self.root, manifest, &stage_path)?;
        update_artifact_manifest(&self.root, &effective_manifest)?;
        initialize_group(&store)?;
        let mut root_attrs = json!({
            "schema_version": "fullmag.stage_autosave.v1",
            "target": effective_manifest.target,
        });
        if let Some(provenance) = effective_manifest.provenance.clone() {
            root_attrs["provenance"] = provenance;
        }
        write_json(&store.join(".zattrs"), &root_attrs)?;
        initialize_group(&store.join("stages"))?;
        initialize_group(&stage_path)?;
        let mut stage_attrs = serde_json::Map::new();
        if let Some(mesh) = self.fem_mesh.as_ref() {
            write_json_atomic(&stage_path.join("fem_mesh.json"), mesh)?;
            stage_attrs.insert(
                "topology_fingerprint".to_string(),
                json!(crate::types::fem_mesh_topology_fingerprint(mesh)),
            );
        }
        if let Some(domains) = self.target_domains.as_ref() {
            write_json_atomic(&stage_path.join("target_domains.json"), &domains.document)?;
            for arr in &domains.membership_arrays {
                write_zarr_u32_3d_array(&stage_path, arr)?;
            }
            for arr in &domains.active_mask_arrays {
                write_zarr_u8_3d_array(&stage_path, arr)?;
            }
            if let Some(fp) = domains.document.topology_fingerprint.as_ref() {
                stage_attrs
                    .entry("topology_fingerprint".to_string())
                    .or_insert_with(|| json!(fp));
            }
            if let Some(grid) = domains.document.grid_cells {
                stage_attrs.insert("grid_cells".to_string(), json!(grid));
            }
            if let Some(cell) = domains.document.cell_size_m {
                stage_attrs.insert("cell_size_m".to_string(), json!(cell));
            }
            if let Some(origin) = domains.document.origin_m {
                stage_attrs.insert("origin_m".to_string(), json!(origin));
            }
            stage_attrs.insert(
                "discretization".to_string(),
                json!(domains.document.discretization),
            );
            stage_attrs.insert(
                "target_domains_schema".to_string(),
                json!(domains.document.schema_version),
            );
        }
        if !stage_attrs.is_empty() {
            write_json_atomic(
                &stage_path.join(".zattrs"),
                &serde_json::Value::Object(stage_attrs),
            )?;
        }
        write_json(&stage_path.join("manifest.json"), &effective_manifest)?;
        if !effective_manifest.table_quantities.is_empty() {
            let table = stage_path.join("table");
            initialize_array(&table, 0, effective_manifest.table_quantities.len())?;
            let mut table_attrs = json!({
                "quantities": effective_manifest.table_quantities,
                "dimension_order": ["sample", "quantity"],
            });
            if let Some(provenance) = effective_manifest.provenance.clone() {
                table_attrs["provenance"] = provenance;
            }
            write_json(&table.join(".zattrs"), &table_attrs)?;
        }
        let fields = stage_path.join("fields");
        if !effective_manifest.field_quantities.is_empty() {
            initialize_group(&fields)?;
        }
        if effective_manifest.layout == AutosaveLayoutIR::Continuous {
            let continuous = store.join("continuous");
            initialize_group(&continuous)?;
            write_json(
                &continuous.join(".zattrs"),
                &json!({"payload_policy": "references_only", "index": "index.jsonl"}),
            )?;
        }
        self.current = Some(ZarrStage {
            manifest: effective_manifest,
            path: stage_path,
            table_samples: 0,
            table_pending_path: table_pending_path(&self.root, manifest),
            table_writer: None,
            table_last_flush: None,
            table_published: false,
            append_failure: None,
            continuous_index_writer: None,
            continuous_index_last_flush: None,
            continuous_index_pending_path: continuous_index_pending_path(&self.root, manifest),
            continuous_index_entries: 0,
            continuous_index_published: false,
            field_samples: std::collections::BTreeMap::new(),
            field_times_s: std::collections::BTreeMap::new(),
            field_widths: std::collections::BTreeMap::new(),
            field_metadata_published: std::collections::BTreeMap::new(),
            field_chunks: std::collections::BTreeMap::new(),
            field_layouts: std::collections::BTreeMap::new(),
            field_metadata_last_flush: None,
        });
        stage_claim.commit();
        Ok(())
    }

    fn append_table_row(
        &mut self,
        entry: &ContinuousIndexEntry,
        values: &[f64],
    ) -> Result<(), String> {
        let current = self.current_mut()?;
        ensure_append_healthy(current)?;
        if values.len() != current.manifest.table_quantities.len() {
            return Err("Zarr table row does not match declared quantity count".into());
        }
        ensure_table_writer(current)?;
        let next_sample_count = current
            .table_samples
            .checked_add(1)
            .ok_or_else(|| "Zarr table sample count overflow".to_string())?;
        if let Err(error) = write_f64_row(
            current
                .table_writer
                .as_mut()
                .expect("table writer initialized before row write"),
            values,
        ) {
            return Err(record_append_failure(current, error));
        }
        if let Err(error) = append_continuous_index(current, entry) {
            return Err(record_append_failure(current, error));
        }
        current.table_samples = next_sample_count;
        if let Err(error) = flush_table_if_due(current, Instant::now()) {
            return Err(record_append_failure(current, error));
        }
        Ok(())
    }

    fn append_field_sample(
        &mut self,
        entry: &ContinuousIndexEntry,
        quantity: &str,
        values: &[f64],
    ) -> Result<(), String> {
        let current = self.current_mut()?;
        ensure_append_healthy(current)?;
        if !current
            .manifest
            .field_quantities
            .iter()
            .any(|declared| declared == quantity)
        {
            return Err(format!(
                "Zarr field '{quantity}' was not declared for this stage"
            ));
        }
        let field = current.path.join("fields").join(quantity);
        let sample = *current.field_samples.get(quantity).unwrap_or(&0);
        if let Some(width) = current.field_widths.get(quantity) {
            if *width != values.len() {
                return Err(format!(
                    "Zarr field '{quantity}' has width {}, received {} values",
                    width,
                    values.len()
                ));
            }
        }
        if sample == 0 {
            let chunk_rows = field_chunk_rows(values.len());
            if let Err(error) =
                initialize_field_array(current, &field, quantity, values.len(), chunk_rows)
            {
                return Err(record_append_failure(current, error));
            }
            current
                .field_chunks
                .insert(quantity.to_string(), FieldChunkBuffer::new(chunk_rows));
        }
        let buffer = current
            .field_chunks
            .get_mut(quantity)
            .expect("field chunk buffer is created with the first sample");
        buffer.values.extend_from_slice(values);
        buffer.dirty = true;
        if buffer.is_full(values.len()) {
            if let Err(error) = buffer.publish(&field, values.len()) {
                return Err(record_append_failure(current, error));
            }
        }
        let sample_count = match sample.checked_add(1) {
            Some(sample_count) => sample_count,
            None => {
                return Err(record_append_failure(
                    current,
                    "Zarr field sample count overflow".into(),
                ));
            }
        };
        current
            .field_widths
            .entry(quantity.to_string())
            .or_insert(values.len());
        current
            .field_samples
            .insert(quantity.to_string(), sample_count);
        if let StageSampleCoordinate::PhysicalTime { time_s } = entry.coordinate {
            let times = current.field_times_s.entry(quantity.to_owned()).or_default();
            if times.len() == sample {
                times.push(time_s);
            }
        }
        if let Err(error) = append_continuous_index(current, entry) {
            return Err(record_append_failure(current, error));
        }
        let now = Instant::now();
        current.field_metadata_last_flush.get_or_insert(now);
        if field_metadata_flush_due(current, now) {
            flush_field_metadata_at(current, now)?;
        }
        if let Err(error) = flush_table_if_due(current, Instant::now()) {
            return Err(record_append_failure(current, error));
        }
        Ok(())
    }

    fn describe_field(&mut self, quantity: &str, layout: &FieldSampleLayout) {
        if let Some(current) = self.current.as_mut() {
            current
                .field_layouts
                .entry(quantity.to_string())
                .or_insert_with(|| layout.clone());
        }
    }

    fn finish_stage(&mut self, manifest: &StageManifest) -> Result<(), String> {
        let root = self.root.clone();
        let latest_provenance = self.latest_provenance.clone();
        let current = self
            .current
            .as_mut()
            .ok_or_else(|| "Zarr autosave has no active stage".to_string())?;
        ensure_append_healthy(current)?;
        let mut effective_manifest = manifest.clone();
        if effective_manifest.provenance.is_none() {
            effective_manifest.provenance =
                current.manifest.provenance.clone().or(latest_provenance);
        }
        if self.claimed_orbit.is_some() {
            let count = current.field_samples.get("m").copied().unwrap_or_default();
            let mut expected = current.manifest.clone();
            expected.complete = true;
            expected.completion = effective_manifest.completion.clone();
            expected.field_sample_count = count as u64;
            if count == 0 || effective_manifest != expected {
                return Err("Orbit completion differs from the claimed stage or its frames".into());
            }
        }
        let context = |part: &str, error: String| {
            format!("Zarr stage index {}: {part}: {error}", manifest.stage_index)
        };
        shrink_single_field_chunks(current);
        flush_field_metadata_at(current, Instant::now())
            .map_err(|error| context("flush field metadata", error))?;
        if self.claimed_orbit.is_some() {
            // The first field sync commits the chunks. The final .zarray
            // rename happens later and must precede the complete manifest.
            let fields = current.path.join("fields");
            sync_directory(&fields.join("m"))?;
            sync_directory(&fields)?;
        }
        publish_table(&root, current, &effective_manifest)
            .map_err(|error| context("publish table", error))?;
        publish_continuous_index(&root, current, &effective_manifest)
            .map_err(|error| context("publish continuous index", error))?;
        remove_empty_staging_dirs(&root, &current.table_pending_path);
        let stage_path = current.path.join("manifest.json");
        if let Some(target) = &self.claimed_orbit {
            let store = root.join(format!("{target}.zarr"));
            sync_directory(&current.path)?;
            sync_directory(&store.join("stages"))?;
            sync_directory(&store)?;

            // Only a sealed per-stage manifest can become a Floquet source.
            // Publish the artifact index first so an unreadable index or a
            // failed sync cannot leave a seemingly certified orbit behind.
            update_artifact_manifest(&root, &effective_manifest)
                .map_err(|error| context("update autosave manifest", error))?;
            let artifact = root.join(format!("{target}.autosave.json"));
            let seal = || -> Result<(), String> {
                OpenOptions::new()
                    .write(true)
                    .open(&artifact)
                    .and_then(|file| file.sync_all())
                    .map_err(|error| format!("failed to sync '{}': {error}", artifact.display()))?;
                sync_directory(&root)?;
                write_json(&stage_path, &effective_manifest)?;
                sync_directory(&current.path)
            };
            if let Err(failure) = seal() {
                let unseal = write_json(&stage_path, &current.manifest)
                    .and_then(|()| sync_directory(&current.path));
                let restore = update_artifact_manifest(&root, &current.manifest)
                    .and_then(|()| sync_directory(&root));
                if unseal.is_err() || restore.is_err() {
                    return Err(format!(
                        "{failure}; orbit rollback failed: stage={unseal:?}, index={restore:?}"
                    ));
                }
                return Err(failure);
            }
        } else {
            write_json(&stage_path, &effective_manifest)
                .map_err(|error| context("publish stage manifest", error))?;
            update_artifact_manifest(&root, &effective_manifest)
                .map_err(|error| context("update autosave manifest", error))?;
        }
        self.current = None;
        Ok(())
    }
}

impl ZarrAutosaveWriter {
    /// A certified orbit supplies an entire separate, single-field stage at
    /// once. Keep its shape at zero until all payloads and names are durable.
    #[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
    pub(crate) fn write_separate_field_frames(
        &mut self,
        quantity: &str,
        width: usize,
        frames: &[f64],
    ) -> Result<(), String> {
        use rayon::prelude::*;

        let current = self.current_mut()?;
        ensure_append_healthy(current)?;
        if current.manifest.layout != AutosaveLayoutIR::Separate
            || !current.manifest.table_quantities.is_empty()
            || current.manifest.field_quantities.len() != 1
            || current.manifest.field_quantities[0] != quantity
            || !current.field_samples.is_empty()
            || width == 0
            || frames.is_empty()
            || frames.len() % width != 0
        {
            return Err("Expected complete frames for a fresh separate single-field stage".into());
        }

        let field = current.path.join("fields").join(quantity);
        let samples = frames.len() / width;
        let chunk_rows = field_chunk_rows(width).min(samples);
        let chunk_values = chunk_rows * width;
        let chunk_count = samples.div_ceil(chunk_rows);
        let result = (|| {
            initialize_field_array(current, &field, quantity, width, chunk_rows)?;
            // Each worker owns disjoint, create-new files. Bound parallelism
            // and join every write before releasing the borrowed ABI buffer.
            frames
                .par_chunks(chunk_values)
                .with_min_len(chunk_count.div_ceil(4))
                .enumerate()
                .try_for_each(|(i, chunk)| {
                    let path = field.join(format!("{i}.0"));
                    write_f64_chunk(&path, chunk, chunk_values)?.sync_all().map_err(|error| {
                        format!(
                            "failed to sync Zarr field chunk '{}': {error}",
                            path.display()
                        )
                    })
                })?;
            sync_directory(&field)
        })();
        if let Err(error) = result {
            return Err(record_append_failure(current, error));
        }
        current.field_widths.insert(quantity.to_owned(), width);
        current.field_samples.insert(quantity.to_owned(), samples);
        let mut buffer = FieldChunkBuffer::new(chunk_rows);
        buffer.chunk_index = chunk_count;
        current.field_chunks.insert(quantity.to_owned(), buffer);
        flush_field_metadata_at(current, Instant::now())
    }

    fn current_mut(&mut self) -> Result<&mut ZarrStage, String> {
        self.current
            .as_mut()
            .ok_or_else(|| "Zarr autosave has no active stage".to_string())
    }

    pub fn flush_due(&mut self, now: Instant) -> Result<(), String> {
        let Some(current) = self.current.as_mut() else {
            return Ok(());
        };
        ensure_append_healthy(current)?;
        if let Err(error) = flush_table_if_due(current, now) {
            return Err(record_append_failure(current, error));
        }
        if let Err(error) = flush_continuous_index_if_due(current, now) {
            return Err(record_append_failure(current, error));
        }
        Ok(())
    }
}

fn initialize_group(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|error| error.to_string())?;
    write_json(&path.join(".zgroup"), &json!({"zarr_format": 2}))
}

fn initialize_field_array(
    current: &ZarrStage,
    field: &Path,
    quantity: &str,
    width: usize,
    chunk_rows: usize,
) -> Result<(), String> {
    initialize_array_with_chunk_rows(field, 0, width, chunk_rows)?;
    let mut attrs = json!({
        "quantity": quantity,
        "dimension_order": ["sample", "value"],
    });
    if let Some(provenance) = current.manifest.provenance.clone() {
        attrs["provenance"] = provenance;
    }
    if let Some(layout) = current.field_layouts.get(quantity) {
        attrs["component_count"] = json!(layout.component_count);
        attrs["component_order"] = json!(layout.component_order);
        attrs["storage_layout"] = json!(layout.storage_layout());
        attrs["location"] = json!(layout.location);
        attrs["scope"] = json!(layout.scope);
        if let Some(unit) = fullmag_quantities::quantity_spec(quantity).map(|spec| spec.unit) {
            attrs["unit"] = json!(unit);
        }
    }
    enrich_mechanical_zarr_attrs(&mut attrs, quantity, current.manifest.provenance.as_ref());
    write_json(&field.join(".zattrs"), &attrs)
}

fn initialize_array(path: &Path, sample_count: usize, width: usize) -> Result<(), String> {
    initialize_array_with_chunk_rows(path, sample_count, width, 1)
}

fn initialize_array_with_chunk_rows(
    path: &Path,
    sample_count: usize,
    width: usize,
    chunk_rows: usize,
) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|error| error.to_string())?;
    write_json(
        &path.join(".zarray"),
        &json!({
            "zarr_format": 2,
            "shape": [sample_count, width],
            "chunks": [chunk_rows.max(1), width.max(1)],
            "dtype": "<f8",
            "compressor": null,
            "fill_value": null,
            "order": "C",
            "filters": null,
            "dimension_separator": "."
        }),
    )
}

pub(crate) fn write_json_atomic(path: &Path, value: &impl serde::Serialize) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    write_bytes_atomic(path, &bytes)
}

/// Atomically replace metadata while preserving exact bytes for rollback.
/// Canonical `.zattrs` enrichment for mechanical & magnetoelastic Zarr field arrays.
///
/// Follows `docs/specs/output-naming-policy-magnetoelastic-v1.md`:
/// - `carrier_domain = "mechanical_domain"`
/// - `voigt_order = ["xx", "yy", "zz", "yz", "xz", "xy"]` for 6-component symmetric Voigt tensors
/// - `strain_storage = "tensor"` for `eps` and `gl_strain` (tensor shear $\varepsilon_{yz}$, never $2\varepsilon_{yz}$)
/// - `mech_node_indices` copied from `provenance.fem_mech_submesh_node_indices` when available
pub(crate) fn enrich_mechanical_zarr_attrs(
    attrs: &mut serde_json::Value,
    quantity: &str,
    provenance: Option<&serde_json::Value>,
) {
    let spec = fullmag_quantities::quantity_spec(quantity);
    let is_mech_carrier = spec
        .is_some_and(|s| s.domain == fullmag_quantities::QuantityDomain::MechanicalDomain)
        || (spec.is_none()
            && attrs
                .get("scope")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|s| s == "mech_submesh"));
    if !is_mech_carrier {
        return;
    }
    let Some(obj) = attrs.as_object_mut() else {
        return;
    };
    obj.insert("carrier_domain".into(), json!("mechanical_domain"));
    if matches!(quantity, "eps" | "sigma")
        || spec
            .and_then(|s| s.tensor_descriptor())
            .is_some_and(|t| t.supports_symmetric_voigt_6_projections())
    {
        obj.insert(
            "voigt_order".into(),
            json!(["xx", "yy", "zz", "yz", "xz", "xy"]),
        );
    }
    if matches!(quantity, "eps" | "gl_strain") {
        obj.insert("strain_storage".into(), json!("tensor"));
    }
    if let Some(indices) = provenance
        .and_then(|p| p.get("fem_mech_submesh_node_indices"))
        .filter(|v| v.as_array().is_some_and(|arr| !arr.is_empty()))
    {
        obj.insert("mech_node_indices".into(), indices.clone());
    }
}

pub(crate) fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    // Each concurrent publication must own its temporary file.
    let temporary = path.with_extension(format!(
        "tmp.{}.{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    // Identify the failing operation without exposing the host directory tree.
    let context = |operation: &str, error: String| {
        let name = path.file_name().unwrap_or_default();
        format!("atomic write {name:?}: {operation}: {error}")
    };
    let file = fs::File::create(&temporary)
        .map_err(|error| context("create temporary file", error.to_string()))?;
    let mut writer = BufWriter::new(file);
    writer
        .write_all(bytes)
        .map_err(|error| context("write bytes", error.to_string()))?;
    writer
        .flush()
        .map_err(|error| context("flush buffer", error.to_string()))?;
    writer
        .get_ref()
        .sync_all()
        .map_err(|error| context("sync file", error.to_string()))?;
    drop(writer);
    replace_file_atomically(&temporary, path).map_err(|error| context("replace destination", error))
}

#[cfg(not(windows))]
fn replace_file_atomically(temporary: &Path, destination: &Path) -> Result<(), String> {
    fs::rename(temporary, destination).map_err(|error| error.to_string())
}

#[cfg(windows)]
fn replace_file_atomically(temporary: &Path, destination: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    if !destination.exists() {
        return fs::rename(temporary, destination).map_err(|error| error.to_string());
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReplaceFileW(
            replaced: *const u16,
            replacement: *const u16,
            backup: *const u16,
            flags: u32,
            exclude: *mut std::ffi::c_void,
            reserved: *mut std::ffi::c_void,
        ) -> i32;
    }
    let replaced = destination
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let replacement = temporary
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let replaced_ok = unsafe {
        ReplaceFileW(
            replaced.as_ptr(),
            replacement.as_ptr(),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if replaced_ok == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<(), String> {
    write_json_atomic(path, value)
}

/// Create a chunk of `full_values` numbers whose tail past `values` is a hole.
fn write_f64_chunk(path: &Path, values: &[f64], full_values: usize) -> Result<fs::File, String> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| {
            format!(
                "failed to create Zarr field chunk '{}': {error}",
                path.display()
            )
        })?;
    let mut writer = BufWriter::with_capacity(
        ZARR_STAGE_BUFFER_CAPACITY_BYTES.min(std::mem::size_of_val(values)),
        file,
    );
    for value in values {
        writer.write_all(&value.to_le_bytes()).map_err(|error| {
            format!(
                "failed to write Zarr field chunk '{}': {error}",
                path.display()
            )
        })?;
    }
    let file = writer.into_inner().map_err(|error| {
        format!(
            "failed to flush Zarr field chunk '{}': {error}",
            path.display()
        )
    })?;
    if values.len() < full_values {
        let bytes = (full_values as u64).saturating_mul(std::mem::size_of::<f64>() as u64);
        file.set_len(bytes).map_err(|error| {
            format!(
                "failed to size Zarr field chunk '{}': {error}",
                path.display()
            )
        })?;
    }
    Ok(file)
}

/// A stage that fits in one unpublished chunk is stored without padding.
fn shrink_single_field_chunks(current: &mut ZarrStage) {
    for (quantity, buffer) in &mut current.field_chunks {
        let samples = current.field_samples.get(quantity).copied().unwrap_or(0);
        if buffer.chunk_index == 0 && !buffer.partially_published && samples > 0 {
            buffer.chunk_rows = samples;
        }
    }
}

fn unpublished_field_samples(current: &ZarrStage) -> bool {
    current.manifest.field_quantities.iter().any(|quantity| {
        current.field_samples.get(quantity).copied().unwrap_or(0)
            > current
                .field_metadata_published
                .get(quantity)
                .copied()
                .unwrap_or(0)
    })
}

fn field_metadata_flush_due(current: &ZarrStage, now: Instant) -> bool {
    let pending_chunks = current
        .field_chunks
        .values()
        .map(|buffer| buffer.unsynced_chunks.len())
        .sum::<usize>();
    pending_chunks >= ZARR_FIELD_PENDING_CHUNKS
        || (current.field_metadata_last_flush.is_some_and(|last_flush| {
            now.saturating_duration_since(last_flush) >= ZARR_STAGE_FLUSH_INTERVAL
        }) && unpublished_field_samples(current))
}

fn flush_field_metadata_at(current: &mut ZarrStage, now: Instant) -> Result<(), String> {
    ensure_append_healthy(current)?;
    if !unpublished_field_samples(current) {
        return Ok(());
    }

    let result = (|| {
        // Write buffered samples, then sync only the chunk files that are not
        // durable yet. The directory sync makes their names durable before the
        // new shape is visible.
        for (quantity, buffer) in &mut current.field_chunks {
            let width = current.field_widths.get(quantity).copied().unwrap_or(0);
            let field = current.path.join("fields").join(quantity);
            let had_new_data = buffer.dirty || !buffer.unsynced_chunks.is_empty();
            buffer.publish(&field, width)?;
            buffer.sync()?;
            if had_new_data {
                sync_directory(&field)?;
            }
        }

        // Publish shapes only after every newly referenced payload is durable.
        for quantity in &current.manifest.field_quantities {
            let sample_count = current.field_samples.get(quantity).copied().unwrap_or(0);
            let published_count = current
                .field_metadata_published
                .get(quantity)
                .copied()
                .unwrap_or(0);
            if sample_count <= published_count {
                continue;
            }
            let width =
                current.field_widths.get(quantity).copied().ok_or_else(|| {
                    format!("Zarr field '{quantity}' is missing its declared width")
                })?;
            let field = current.path.join("fields").join(quantity);
            let chunk_rows = current
                .field_chunks
                .get(quantity)
                .map_or(1, |buffer| buffer.chunk_rows);
            initialize_array_with_chunk_rows(&field, sample_count, width, chunk_rows)?;
            if let Some(times) = current
                .field_times_s
                .get(quantity)
                .filter(|times| times.len() == sample_count)
            {
                update_json_property(&field.join(".zattrs"), "time_s", json!(times))?;
            }
            current
                .field_metadata_published
                .insert(quantity.clone(), sample_count);
        }
        Ok(())
    })();

    if let Err(error) = result {
        return Err(record_append_failure(current, error));
    }
    current.field_metadata_last_flush = Some(now);
    Ok(())
}

fn table_pending_path(root: &Path, manifest: &StageManifest) -> PathBuf {
    stage_staging_dir(root, manifest).join("table.bin")
}

fn continuous_index_pending_path(root: &Path, manifest: &StageManifest) -> PathBuf {
    stage_staging_dir(root, manifest).join("continuous-index.jsonl")
}

fn stage_staging_dir(root: &Path, manifest: &StageManifest) -> PathBuf {
    root.join(".autosave-staging")
        .join(&manifest.target)
        .join(format!(
            "stage_{:04}_{}",
            manifest.stage_index, manifest.stage_id
        ))
}

fn path_entry_exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("failed to inspect '{}': {error}", path.display())),
    }
}

fn claim_stage(
    root: &Path,
    manifest: &StageManifest,
    stage_path: &Path,
) -> Result<StageClaimGuard, String> {
    let stage_dir = stage_staging_dir(root, manifest);
    if path_entry_exists(stage_path)? || path_entry_exists(&stage_dir)? {
        return Err(format!(
            "Zarr autosave stage '{}' already has published or pending data; refusing to overwrite it",
            stage_path.display()
        ));
    }
    let parent = stage_dir
        .parent()
        .ok_or_else(|| "Zarr stage claim path has no parent".to_string())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    fs::create_dir(&stage_dir).map_err(|error| {
        format!(
            "failed to claim Zarr autosave stage '{}': {error}",
            stage_path.display()
        )
    })?;
    Ok(StageClaimGuard {
        root: root.to_path_buf(),
        stage_dir,
        stage_path: stage_path.to_path_buf(),
        committed: false,
    })
}

fn ensure_append_healthy(current: &ZarrStage) -> Result<(), String> {
    if let Some(error) = &current.append_failure {
        return Err(format!(
            "Zarr autosave stage is poisoned after an append failure and cannot append or publish: {error}"
        ));
    }
    Ok(())
}

fn record_append_failure(current: &mut ZarrStage, error: String) -> String {
    let error = current.append_failure.get_or_insert(error);
    format!("Zarr autosave stage was poisoned after an append failure: {error}")
}

fn ensure_table_writer(current: &mut ZarrStage) -> Result<(), String> {
    if current.table_writer.is_some() {
        return Ok(());
    }
    let parent = current
        .table_pending_path
        .parent()
        .ok_or_else(|| "Zarr table staging path has no parent".to_string())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&current.table_pending_path)
        .map_err(|error| {
            format!(
                "failed to create Zarr table staging file '{}': {error}",
                current.table_pending_path.display()
            )
        })?;
    current.table_writer = Some(BufWriter::with_capacity(
        ZARR_STAGE_BUFFER_CAPACITY_BYTES,
        file,
    ));
    current.table_last_flush = Some(Instant::now());
    Ok(())
}

fn write_f64_row(writer: &mut impl Write, values: &[f64]) -> Result<(), String> {
    for value in values {
        writer
            .write_all(&value.to_le_bytes())
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn flush_table_if_due(current: &mut ZarrStage, now: Instant) -> Result<(), String> {
    let Some(writer) = current.table_writer.as_mut() else {
        return Ok(());
    };
    if writer.buffer().is_empty()
        || current.table_last_flush.is_some_and(|last_flush| {
            now.saturating_duration_since(last_flush) < ZARR_STAGE_FLUSH_INTERVAL
        })
    {
        return Ok(());
    }
    writer.flush().map_err(|error| {
        format!(
            "failed to flush Zarr table staging file '{}': {error}",
            current.table_pending_path.display()
        )
    })?;
    current.table_last_flush = Some(now);
    Ok(())
}

fn publish_table(
    root: &Path,
    current: &mut ZarrStage,
    manifest: &StageManifest,
) -> Result<(), String> {
    let width = manifest.table_quantities.len();
    let sample_count = current.table_samples;
    if current.table_samples as u64 != manifest.table_sample_count {
        return Err(format!(
            "Zarr table has {} staged rows, but the stage manifest declares {}",
            current.table_samples, manifest.table_sample_count
        ));
    }
    if width == 0 {
        if sample_count != 0 || current.table_writer.is_some() {
            return Err("Zarr table samples exist without declared quantities".into());
        }
        return Ok(());
    }

    let table = current.path.join("table");
    if sample_count == 0 {
        if let Some(mut writer) = current.table_writer.take() {
            writer.flush().map_err(|error| error.to_string())?;
            writer
                .get_ref()
                .sync_all()
                .map_err(|error| error.to_string())?;
        }
        if current.table_pending_path.exists() {
            let size = fs::metadata(&current.table_pending_path)
                .map_err(|error| error.to_string())?
                .len();
            if size != 0 {
                return Err("empty Zarr table stage has nonempty staged bytes".into());
            }
            fs::remove_file(&current.table_pending_path).map_err(|error| error.to_string())?;
            remove_empty_staging_dirs(root, &current.table_pending_path);
        }
        return initialize_array_with_chunk_rows(&table, 0, width, 1);
    }

    let expected_bytes = sample_count
        .checked_mul(width)
        .and_then(|values| values.checked_mul(std::mem::size_of::<f64>()))
        .and_then(|bytes| u64::try_from(bytes).ok())
        .ok_or_else(|| "Zarr table payload size overflow".to_string())?;
    if let Some(mut writer) = current.table_writer.take() {
        writer.flush().map_err(|error| {
            format!(
                "failed to flush Zarr table staging file '{}': {error}",
                current.table_pending_path.display()
            )
        })?;
        writer.get_ref().sync_all().map_err(|error| {
            format!(
                "failed to sync Zarr table staging file '{}': {error}",
                current.table_pending_path.display()
            )
        })?;
    }

    let chunk = table.join("0.0");
    if current.table_published {
        let size = fs::metadata(&chunk)
            .map_err(|error| format!("published Zarr table chunk is unavailable: {error}"))?
            .len();
        if size != expected_bytes {
            return Err("published Zarr table chunk has an unexpected byte length".into());
        }
    } else {
        if chunk.exists() {
            return Err("Zarr table chunk already exists before stage publication".into());
        }
        let size = fs::metadata(&current.table_pending_path)
            .map_err(|error| format!("Zarr table staging file is unavailable: {error}"))?
            .len();
        if size != expected_bytes {
            return Err(format!(
                "Zarr table staging file has {size} bytes, expected {expected_bytes}"
            ));
        }
        fs::rename(&current.table_pending_path, &chunk).map_err(|error| {
            format!(
                "failed to publish Zarr table chunk '{}': {error}",
                chunk.display()
            )
        })?;
        current.table_published = true;
        sync_directory(&table)?;
        remove_empty_staging_dirs(root, &current.table_pending_path);
    }
    initialize_array_with_chunk_rows(&table, sample_count, width, sample_count)?;
    sync_directory(&table)
}

fn remove_empty_staging_dirs(root: &Path, staging_file: &Path) {
    let mut directory = staging_file.parent();
    while let Some(path) = directory {
        if path == root || !path.starts_with(root) || fs::remove_dir(path).is_err() {
            break;
        }
        directory = path.parent();
    }
}

#[cfg(unix)]
pub(crate) fn sync_directory(path: &Path) -> Result<(), String> {
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| format!("failed to sync directory '{}': {error}", path.display()))
}

#[cfg(not(unix))]
pub(crate) fn sync_directory(_: &Path) -> Result<(), String> {
    Ok(())
}

fn append_continuous_index(
    current: &mut ZarrStage,
    entry: &ContinuousIndexEntry,
) -> Result<(), String> {
    if current.manifest.layout != AutosaveLayoutIR::Continuous {
        return Ok(());
    }
    if current.continuous_index_writer.is_none() {
        fs::create_dir_all(
            current
                .continuous_index_pending_path
                .parent()
                .ok_or_else(|| "continuous index staging path has no parent".to_string())?,
        )
        .map_err(|error| error.to_string())?;
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .append(true)
            .open(&current.continuous_index_pending_path)
            .map_err(|error| error.to_string())?;
        current.continuous_index_writer = Some(BufWriter::with_capacity(
            ZARR_STAGE_BUFFER_CAPACITY_BYTES,
            file,
        ));
        current.continuous_index_last_flush = Some(Instant::now());
    }
    let writer = current
        .continuous_index_writer
        .as_mut()
        .expect("continuous index writer initialized before append");
    serde_json::to_writer(&mut *writer, entry).map_err(|error| error.to_string())?;
    writer.write_all(b"\n").map_err(|error| error.to_string())?;
    current.continuous_index_entries = current
        .continuous_index_entries
        .checked_add(1)
        .ok_or_else(|| "continuous index entry count overflow".to_string())?;
    flush_continuous_index_if_due(current, Instant::now())
}

fn flush_continuous_index_if_due(current: &mut ZarrStage, now: Instant) -> Result<(), String> {
    let Some(writer) = current.continuous_index_writer.as_mut() else {
        return Ok(());
    };
    if writer.buffer().is_empty()
        || current
            .continuous_index_last_flush
            .is_some_and(|last_flush| {
                now.saturating_duration_since(last_flush) < ZARR_STAGE_FLUSH_INTERVAL
            })
    {
        return Ok(());
    }
    writer
        .flush()
        .map_err(|error| format!("failed to flush staged continuous index: {error}"))?;
    current.continuous_index_last_flush = Some(now);
    Ok(())
}

fn publish_continuous_index(
    root: &Path,
    current: &mut ZarrStage,
    manifest: &StageManifest,
) -> Result<(), String> {
    if current.manifest.layout != AutosaveLayoutIR::Continuous {
        return Ok(());
    }
    if current.continuous_index_published {
        if current.continuous_index_pending_path.exists() {
            fs::remove_file(&current.continuous_index_pending_path)
                .map_err(|error| format!("remove staged continuous index: {error}"))?;
            remove_empty_staging_dirs(root, &current.continuous_index_pending_path);
        }
        return Ok(());
    }
    let expected_entries = manifest
        .table_sample_count
        .checked_add(manifest.field_sample_count)
        .ok_or_else(|| "continuous index sample count overflow".to_string())?;
    if current.continuous_index_entries as u64 != expected_entries {
        return Err(format!(
            "continuous index has {} staged entries, but the stage manifest declares {expected_entries} samples",
            current.continuous_index_entries
        ));
    }
    let index_path = root
        .join(format!("{}.zarr", current.manifest.target))
        .join("continuous/index.jsonl");
    if expected_entries == 0 {
        let index_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&index_path)
            .map_err(|error| format!("open continuous/index.jsonl: {error}"))?;
        index_file
            .sync_all()
            .map_err(|error| format!("failed to sync empty continuous index: {error}"))?;
        sync_directory(
            index_path
                .parent()
                .ok_or_else(|| "continuous index path has no parent".to_string())?,
        )?;
        return Ok(());
    }

    if let Some(mut writer) = current.continuous_index_writer.take() {
        writer
            .flush()
            .map_err(|error| format!("failed to flush staged continuous index: {error}"))?;
        writer
            .get_ref()
            .sync_all()
            .map_err(|error| format!("failed to sync staged continuous index: {error}"))?;
    }
    let pending = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&current.continuous_index_pending_path)
        .map_err(|error| format!("staged continuous index is unavailable: {error}"))?;
    pending
        .sync_all()
        .map_err(|error| format!("failed to sync staged continuous index: {error}"))?;
    let pending_size = pending
        .metadata()
        .map_err(|error| format!("stat staged continuous index: {error}"))?
        .len();
    drop(pending);

    let previous_size = match fs::metadata(&index_path) {
        Ok(metadata) => metadata.len(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => return Err(format!("stat continuous/index.jsonl: {error}")),
    };
    let index_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&index_path)
        .map_err(|error| format!("open continuous/index.jsonl: {error}"))?;
    let mut output = BufWriter::with_capacity(ZARR_STAGE_BUFFER_CAPACITY_BYTES, index_file);
    let append_result = (|| {
        let mut input = fs::File::open(&current.continuous_index_pending_path)
            .map_err(|error| error.to_string())?;
        let copied = std::io::copy(&mut input, &mut output).map_err(|error| error.to_string())?;
        if copied != pending_size {
            return Err(format!(
                "copied {copied} bytes from staged continuous index, expected {pending_size}"
            ));
        }
        output
            .flush()
            .map_err(|error| format!("failed to flush published continuous index: {error}"))?;
        output
            .get_ref()
            .sync_all()
            .map_err(|error| format!("failed to sync published continuous index: {error}"))?;
        sync_directory(
            index_path
                .parent()
                .ok_or_else(|| "continuous index path has no parent".to_string())?,
        )?;
        Ok(())
    })();
    drop(output);
    if let Err(error) = append_result {
        if let Err(rollback_error) = rollback_continuous_index(&index_path, previous_size) {
            return Err(format!(
                "failed to publish continuous index: {error}; failed to restore its previous length: {rollback_error}"
            ));
        }
        return Err(format!("failed to publish continuous index: {error}"));
    }

    current.continuous_index_published = true;
    fs::remove_file(&current.continuous_index_pending_path)
        .map_err(|error| format!("remove staged continuous index: {error}"))?;
    remove_empty_staging_dirs(root, &current.continuous_index_pending_path);
    Ok(())
}

fn rollback_continuous_index(path: &Path, previous_size: u64) -> Result<(), String> {
    let file = OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|error| error.to_string())?;
    file.set_len(previous_size)
        .map_err(|error| error.to_string())?;
    file.sync_all().map_err(|error| error.to_string())
}

pub fn read_logical_index(store: &Path) -> Result<Vec<ContinuousIndexEntry>, String> {
    let text = fs::read_to_string(store.join("continuous/index.jsonl"))
        .map_err(|error| error.to_string())?;
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).map_err(|error| error.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autosave_storage::{AutosaveSampleKind, AutosaveTargetState, StageSampleCoordinate};
    use fullmag_ir::AutosaveFormatIR;

    fn temp_root() -> PathBuf {
        std::env::temp_dir().join(format!("fullmag-autosave-zarr-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn atomic_metadata_errors_distinguish_creation_and_replacement() {
        let root = temp_root();
        let path = root.join(".zattrs");
        let failure = write_bytes_atomic(&path, b"{}").unwrap_err();
        assert!(failure.contains("create temporary file"), "{failure}");
        assert!(failure.contains(".zattrs"), "{failure}");
        assert!(
            !failure.contains(root.to_string_lossy().as_ref()),
            "{failure}"
        );

        fs::create_dir_all(&path).unwrap();
        let failure = write_bytes_atomic(&path, b"{}").unwrap_err();
        assert!(failure.contains("replace destination"), "{failure}");
        assert!(failure.contains(".zattrs"), "{failure}");
        assert!(path.is_dir());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn metadata_atomic_replace_preserves_exact_bytes() {
        let root = temp_root();
        fs::create_dir_all(&root).unwrap();
        let path = root.join(".zattrs");
        let original = b"{ \"retained\": true }\n";
        // Exercise replacing an existing destination, including Windows' adapter.
        write_bytes_atomic(&path, original).unwrap();
        write_json_atomic(&path, &json!({"completion": null})).unwrap();
        write_bytes_atomic(&path, original).unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn interleaved_field_references_resolve_real_quantity_local_chunks() {
        let root = temp_root();
        let mut writer = ZarrAutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("main");
        state
            .begin_stage(
                &mut writer,
                "relax",
                AutosaveLayoutIR::Continuous,
                AutosaveFormatIR::Zarr,
                vec![],
                vec!["m".into(), "H_eff".into()],
            )
            .unwrap();
        let samples = [
            (0, "m", 10.0),
            (0, "H_eff", 20.0),
            (1, "m", 11.0),
            (2, "m", 12.0),
            (2, "H_eff", 22.0),
        ];
        for (step, quantity, value) in samples {
            state
                .append_field_sample(
                    &mut writer,
                    StageSampleCoordinate::AcceptedStep {
                        accepted_step: step,
                    },
                    quantity,
                    &[value],
                )
                .unwrap();
        }
        assert_eq!(
            state.finish_stage(&mut writer).unwrap().field_sample_count,
            5
        );
        let store = root.join("main.zarr");
        let index = read_logical_index(&store).unwrap();
        for (entry, (_, _, value)) in index.iter().zip(samples) {
            // The reference names the row of the quantity-local array.
            let (array, row) = entry.payload_ref.rsplit_once('/').unwrap();
            let row: usize = row.parse().unwrap();
            let bytes = fs::read(store.join(array).join("0.0")).unwrap();
            assert_eq!(bytes[row * 8..(row + 1) * 8], value.to_le_bytes());
        }
        assert_eq!(
            index
                .iter()
                .map(|e| e.stage_sample_index)
                .collect::<Vec<_>>(),
            [0, 1, 2, 3, 4]
        );
        assert_eq!(
            index
                .iter()
                .map(|e| e.target_sample_index)
                .collect::<Vec<_>>(),
            [0, 1, 2, 3, 4]
        );
        fs::remove_dir_all(root).unwrap();
    }

    fn begin_orbit_stage(
        writer: &mut ZarrAutosaveWriter,
        layout: AutosaveLayoutIR,
    ) -> StageManifest {
        let manifest = StageManifest {
            schema_version: "fullmag.stage_autosave.v1".into(),
            target: "test".into(),
            stage_id: "orbit".into(),
            stage_index: 0,
            layout,
            format: AutosaveFormatIR::Zarr,
            table_quantities: vec![],
            field_quantities: vec!["m".into()],
            complete: false,
            table_sample_count: 0,
            field_sample_count: 0,
            provenance: Some(json!({"phase_count": 17, "unit": "1"})),
            completion: None,
        };
        writer.begin_stage(&manifest).unwrap();
        manifest
    }

    #[test]
    fn separate_orbit_and_streaming_writes_have_the_same_bytes_and_phase_order() {
        let sequential = tempfile::tempdir().unwrap();
        let batch = tempfile::tempdir().unwrap();
        let frames: Vec<_> = (0..51).map(|i| (i as f64 - 17.0) / 31.0).collect();
        for (root, use_batch) in [(sequential.path(), false), (batch.path(), true)] {
            let mut writer = ZarrAutosaveWriter::new(root);
            writer.claim_new_store("test").unwrap();
            assert!(writer.claim_new_store("test").is_err());
            let mut manifest = begin_orbit_stage(&mut writer, AutosaveLayoutIR::Separate);
            if use_batch {
                assert!(writer.write_separate_field_frames("m", 0, &frames).is_err());
                assert!(writer
                    .write_separate_field_frames("m", 3, &frames[1..])
                    .is_err());
                assert!(writer.write_separate_field_frames("h", 3, &frames).is_err());
                writer.write_separate_field_frames("m", 3, &frames).unwrap();
                assert!(writer.write_separate_field_frames("m", 3, &frames).is_err());
            } else {
                for (i, frame) in frames.chunks_exact(3).enumerate() {
                    let entry = ContinuousIndexEntry {
                        target_sample_index: i as u64,
                        stage_id: manifest.stage_id.clone(),
                        stage_index: 0,
                        stage_sample_index: i as u64,
                        sample_kind: AutosaveSampleKind::Field,
                        coordinate: StageSampleCoordinate::OrbitalPhase {
                            phase_rad: std::f64::consts::TAU * i as f64 / 17.0,
                        },
                        payload_ref: format!("stages/stage_0000_orbit/fields/m/{i}"),
                    };
                    writer.append_field_sample(&entry, "m", frame).unwrap();
                }
            }
            manifest.field_sample_count = 17;
            manifest.complete = true;
            writer.finish_stage(&manifest).unwrap();
            assert!(!root.join("test.zarr/continuous").exists());
        }
        let compare = |relative: &str| {
            assert_eq!(
                fs::read(sequential.path().join(relative)).unwrap(),
                fs::read(batch.path().join(relative)).unwrap(),
                "{relative}"
            );
        };
        compare("test.autosave.json");
        compare("test.zarr/stages/stage_0000_orbit/manifest.json");
        let field = "test.zarr/stages/stage_0000_orbit/fields/m";
        compare(&format!("{field}/.zattrs"));
        compare(&format!("{field}/.zarray"));
        compare(&format!("{field}/0.0"));
        assert!(!batch.path().join(field).join("1.0").exists());
    }

    #[test]
    fn claimed_orbit_cannot_publish_a_different_target_or_sample_count() {
        let root = tempfile::tempdir().unwrap();
        let mut writer = ZarrAutosaveWriter::new(root.path());
        writer.claim_new_store("test").unwrap();
        let mut manifest = begin_orbit_stage(&mut writer, AutosaveLayoutIR::Separate);
        writer
            .write_separate_field_frames("m", 3, &[0.0, 0.0, 1.0, 1.0, 0.0, 0.0])
            .unwrap();
        manifest.complete = true;
        manifest.field_sample_count = 3;
        assert!(writer.finish_stage(&manifest).is_err());
        manifest.field_sample_count = 2;
        manifest.target = "other".into();
        assert!(writer.finish_stage(&manifest).is_err());
        assert!(!root.path().join("other.autosave.json").exists());
        manifest.target = "test".into();
        writer.finish_stage(&manifest).unwrap();
    }

    #[test]
    fn claimed_orbit_keeps_stage_incomplete_when_artifact_publication_fails() {
        for layout in [AutosaveLayoutIR::Continuous, AutosaveLayoutIR::Separate] {
            let root = tempfile::tempdir().unwrap();
            let mut writer = ZarrAutosaveWriter::new(root.path());
            let store = writer.claim_new_store("test").unwrap();
            let mut manifest = begin_orbit_stage(&mut writer, layout);
            let entry = ContinuousIndexEntry {
                target_sample_index: 0,
                stage_id: manifest.stage_id.clone(),
                stage_index: 0,
                stage_sample_index: 0,
                sample_kind: AutosaveSampleKind::Field,
                coordinate: StageSampleCoordinate::OrbitalPhase { phase_rad: 0.0 },
                payload_ref: "stages/stage_0000_orbit/fields/m/0".into(),
            };
            writer
                .append_field_sample(&entry, "m", &[0.0, 0.0, 1.0])
                .unwrap();
            manifest.field_sample_count = 1;
            manifest.complete = true;
            let artifact = root.path().join("test.autosave.json");
            let incomplete = fs::read(&artifact).unwrap();
            fs::write(&artifact, b"{").unwrap();
            assert!(writer.finish_stage(&manifest).is_err());
            let stage = store.join("stages/stage_0000_orbit/manifest.json");
            let read_stage =
                || serde_json::from_slice::<StageManifest>(&fs::read(&stage).unwrap()).unwrap();
            assert!(!read_stage().complete, "{layout:?}");
            assert_eq!(fs::read(&artifact).unwrap(), b"{");
            fs::write(artifact, incomplete).unwrap();
            writer.finish_stage(&manifest).unwrap();
            assert_eq!(read_stage(), manifest);
            if layout == AutosaveLayoutIR::Continuous {
                assert_eq!(read_logical_index(&store).unwrap().len(), 1);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn claimed_orbit_cannot_complete_if_the_field_directory_sync_fails() {
        let root = tempfile::tempdir().unwrap();
        let mut writer = ZarrAutosaveWriter::new(root.path());
        let store = writer.claim_new_store("test").unwrap();
        let mut manifest = begin_orbit_stage(&mut writer, AutosaveLayoutIR::Separate);
        writer
            .write_separate_field_frames("m", 3, &[0.0, 0.0, 1.0])
            .unwrap();
        let stage = store.join("stages/stage_0000_orbit");
        fs::rename(stage.join("fields/m"), stage.join("fields/held")).unwrap();
        manifest.complete = true;
        manifest.field_sample_count = 1;
        let error = writer.finish_stage(&manifest).unwrap_err();
        assert!(error.contains("fields/m"), "{error}");
        let metadata: serde_json::Value =
            serde_json::from_slice(&fs::read(stage.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(metadata["complete"], false);
        let artifact: serde_json::Value =
            serde_json::from_slice(&fs::read(root.path().join("test.autosave.json")).unwrap())
                .unwrap();
        assert_eq!(artifact["stages"][0]["complete"], false);
    }

    #[test]
    fn failed_separate_orbit_keeps_shape_zero_and_cannot_be_sealed() {
        let root = tempfile::tempdir().unwrap();
        let mut writer = ZarrAutosaveWriter::new(root.path());
        let mut manifest = begin_orbit_stage(&mut writer, AutosaveLayoutIR::Separate);
        let stage = root.path().join("test.zarr/stages/stage_0000_orbit");
        let field = stage.join("fields/m");
        fs::create_dir_all(&field).unwrap();
        fs::write(field.join("0.0"), b"foreign").unwrap();
        let frames = [0.0, 0.0, 1.0].repeat(17);
        let error = writer
            .write_separate_field_frames("m", 3, &frames)
            .unwrap_err();
        assert!(error.contains("0.0"), "{error}");
        assert_eq!(fs::read(field.join("0.0")).unwrap(), b"foreign");
        let array: serde_json::Value =
            serde_json::from_slice(&fs::read(field.join(".zarray")).unwrap()).unwrap();
        assert_eq!(array["shape"], json!([0, 3]));
        manifest.field_sample_count = 17;
        manifest.complete = true;
        assert!(writer
            .finish_stage(&manifest)
            .unwrap_err()
            .contains("poisoned"));
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(stage.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(saved["complete"], false);
    }

    #[test]
    fn bulk_orbit_write_never_skips_a_continuous_index() {
        let root = tempfile::tempdir().unwrap();
        let mut writer = ZarrAutosaveWriter::new(root.path());
        begin_orbit_stage(&mut writer, AutosaveLayoutIR::Continuous);
        assert!(writer
            .write_separate_field_frames("m", 3, &[0.0; 6])
            .is_err());
        assert!(!root
            .path()
            .join("test.zarr/stages/stage_0000_orbit/fields/m")
            .exists());
    }

    fn begin_field_stage(writer: &mut ZarrAutosaveWriter) -> AutosaveTargetState {
        let mut state = AutosaveTargetState::new("main");
        state
            .begin_stage(
                writer,
                "run",
                AutosaveLayoutIR::Continuous,
                AutosaveFormatIR::Zarr,
                vec![],
                vec!["m".into()],
            )
            .unwrap();
        state
    }

    fn append_step(
        state: &mut AutosaveTargetState,
        writer: &mut ZarrAutosaveWriter,
        accepted_step: u64,
        values: &[f64],
    ) -> Result<(), String> {
        state
            .append_field_sample(
                writer,
                StageSampleCoordinate::AcceptedStep { accepted_step },
                "m",
                values,
            )
            .map(|_| ())
    }

    fn chunk_files(field: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(field)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| !name.starts_with(".z"))
            .collect();
        names.sort();
        names
    }

    fn read_array(field: &Path) -> (serde_json::Value, Vec<f64>) {
        let meta: serde_json::Value =
            serde_json::from_slice(&fs::read(field.join(".zarray")).unwrap()).unwrap();
        let samples = meta["shape"][0].as_u64().unwrap() as usize;
        let width = meta["shape"][1].as_u64().unwrap() as usize;
        let rows = meta["chunks"][0].as_u64().unwrap() as usize;
        let mut values = Vec::new();
        for chunk in 0..samples.div_ceil(rows) {
            let bytes = fs::read(field.join(format!("{chunk}.0"))).unwrap();
            assert_eq!(bytes.len(), rows * width * 8, "every chunk has the declared size");
            let used = (samples - chunk * rows).min(rows) * width;
            values.extend(
                bytes
                    .chunks_exact(8)
                    .take(used)
                    .map(|bytes| f64::from_le_bytes(bytes.try_into().unwrap())),
            );
        }
        (meta, values)
    }

    #[test]
    fn many_field_samples_share_one_exact_chunk_file() {
        let root = temp_root();
        let mut writer = ZarrAutosaveWriter::new(&root);
        let mut state = begin_field_stage(&mut writer);
        let field = root.join("main.zarr/stages/stage_0000_run/fields/m");
        for step in 0..500 {
            append_step(&mut state, &mut writer, step, &[step as f64, 1.0, 2.0]).unwrap();
        }
        assert!(chunk_files(&field).is_empty(), "samples stay in RAM");

        // A rejected width change must not create a chunk or poison the stage.
        assert!(append_step(&mut state, &mut writer, 500, &[9.0, 1.0]).is_err());
        assert_eq!(
            state.finish_stage(&mut writer).unwrap().field_sample_count,
            500
        );
        assert_eq!(chunk_files(&field), ["0.0"]);
        let (meta, values) = read_array(&field);
        assert_eq!(meta["shape"], json!([500, 3]));
        assert_eq!(meta["chunks"], json!([500, 3]));
        for (step, row) in values.chunks_exact(3).enumerate() {
            assert_eq!(row, [step as f64, 1.0, 2.0]);
        }
        assert_eq!(read_logical_index(&root.join("main.zarr")).unwrap().len(), 500);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn field_chunks_roll_over_and_pad_the_last_chunk() {
        let root = temp_root();
        let mut writer = ZarrAutosaveWriter::new(&root);
        let mut state = begin_field_stage(&mut writer);
        let width = ZARR_FIELD_CHUNK_TARGET_BYTES / 8 / 2;
        for step in 0..3 {
            append_step(&mut state, &mut writer, step, &vec![step as f64; width]).unwrap();
        }
        state.finish_stage(&mut writer).unwrap();
        let field = root.join("main.zarr/stages/stage_0000_run/fields/m");
        assert_eq!(chunk_files(&field), ["0.0", "1.0"]);
        let (meta, values) = read_array(&field);
        assert_eq!(meta["shape"], json!([3, width]));
        assert_eq!(meta["chunks"], json!([2, width]));
        for (step, row) in values.chunks_exact(width).enumerate() {
            assert!(row.iter().all(|value| *value == step as f64));
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn periodic_flush_publishes_buffered_samples_and_later_samples_extend_the_chunk() {
        let root = temp_root();
        let mut writer = ZarrAutosaveWriter::new(&root);
        let mut state = begin_field_stage(&mut writer);
        let field = root.join("main.zarr/stages/stage_0000_run/fields/m");
        for step in 0..2 {
            append_step(&mut state, &mut writer, step, &[step as f64, 0.0, 0.0]).unwrap();
        }
        let last_flush = writer.current.as_ref().unwrap().field_metadata_last_flush.unwrap();
        writer.flush_field_metadata_due(last_flush).unwrap();
        assert!(chunk_files(&field).is_empty());
        writer
            .flush_field_metadata_due(last_flush + ZARR_STAGE_FLUSH_INTERVAL)
            .unwrap();
        let (meta, values) = read_array(&field);
        assert_eq!(meta["shape"], json!([2, 3]));
        assert_eq!(values, [0.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

        for step in 2..4 {
            append_step(&mut state, &mut writer, step, &[step as f64, 0.0, 0.0]).unwrap();
        }
        state.finish_stage(&mut writer).unwrap();
        assert_eq!(chunk_files(&field), ["0.0"]);
        let (meta, values) = read_array(&field);
        assert_eq!(meta["shape"], json!([4, 3]));
        assert_eq!(
            values.chunks_exact(3).map(|row| row[0]).collect::<Vec<_>>(),
            [0.0, 1.0, 2.0, 3.0]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zero_sample_continuous_stage_finishes_without_field_metadata() {
        let root = temp_root();
        let mut writer = ZarrAutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("main");
        state
            .begin_stage(
                &mut writer,
                "run",
                AutosaveLayoutIR::Continuous,
                AutosaveFormatIR::Zarr,
                vec![],
                vec!["m".into()],
            )
            .unwrap();
        state.finish_stage(&mut writer).unwrap();
        let store = root.join("main.zarr");
        assert!(store.join("continuous/index.jsonl").is_file());
        assert!(read_logical_index(&store).unwrap().is_empty());
        assert!(!store
            .join("stages/stage_0000_run/fields/m/.zarray")
            .exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zarr_layout_is_time_first_and_continuous_contains_metadata_only() {
        let root = temp_root();
        let mut writer = ZarrAutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("main");
        state
            .begin_stage(
                &mut writer,
                "relax",
                AutosaveLayoutIR::Continuous,
                AutosaveFormatIR::Zarr,
                vec!["mx".into()],
                vec!["m".into()],
            )
            .unwrap();
        state
            .append_table_row(
                &mut writer,
                StageSampleCoordinate::AcceptedStep { accepted_step: 10 },
                &[0.25],
            )
            .unwrap();
        state
            .append_field_sample(
                &mut writer,
                StageSampleCoordinate::AcceptedStep { accepted_step: 10 },
                "m",
                &[1.0, 0.0, 0.0],
            )
            .unwrap();
        assert!(!root.join("main.zarr/continuous/index.jsonl").exists());
        state.finish_stage(&mut writer).unwrap();

        let store = root.join("main.zarr");
        let stage = store.join("stages/stage_0000_relax");
        let table_meta: serde_json::Value =
            serde_json::from_slice(&fs::read(stage.join("table/.zarray")).unwrap()).unwrap();
        let field_meta: serde_json::Value =
            serde_json::from_slice(&fs::read(stage.join("fields/m/.zarray")).unwrap()).unwrap();
        assert_eq!(table_meta["shape"], json!([1, 1]));
        assert_eq!(field_meta["shape"], json!([1, 3]));
        assert!(stage.join("table/0.0").exists());
        assert!(stage.join("fields/m/0.0").exists());
        assert!(!store.join("continuous/0.0").exists());
        let index = read_logical_index(&store).unwrap();
        assert_eq!(index.len(), 2);
        assert_eq!(index[0].sample_kind, AutosaveSampleKind::Table);
        assert_eq!(index[0].payload_ref, "stages/stage_0000_relax/table/0");
        assert_eq!(index[1].payload_ref, "stages/stage_0000_relax/fields/m/0");
        assert_eq!(
            fs::read(stage.join("table/0.0")).unwrap(),
            0.25_f64.to_le_bytes()
        );
        let field_chunk = fs::read(stage.join("fields/m/0.0")).unwrap();
        assert_eq!(field_chunk.len(), 3 * std::mem::size_of::<f64>());
        assert_eq!(
            field_chunk
                .chunks_exact(8)
                .map(|bytes| f64::from_le_bytes(bytes.try_into().unwrap()))
                .collect::<Vec<_>>(),
            [1.0, 0.0, 0.0]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zarr_table_20k_by_5_is_buffered_then_published_as_one_chunk_with_provenance() {
        const ROWS: usize = 20_000;
        const WIDTH: usize = 5;
        let root = temp_root();
        let mut writer = ZarrAutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("main");
        state
            .begin_stage(
                &mut writer,
                "run",
                AutosaveLayoutIR::Continuous,
                AutosaveFormatIR::Zarr,
                vec![
                    "step".into(),
                    "mx".into(),
                    "my".into(),
                    "mz".into(),
                    "e_total".into(),
                ],
                vec![],
            )
            .unwrap();

        let provenance = json!({
            "execution_engine": "fdm_gpu",
            "requested_device": "gpu",
            "resolved_device": "gpu",
            "table_writer": "buffered_zarr_v2_single_chunk",
        });
        state.update_active_provenance(provenance.clone()).unwrap();
        writer.update_provenance(&provenance).unwrap();

        let stage = root.join("main.zarr/stages/stage_0000_run");
        let table = stage.join("table");
        let pending = root.join(".autosave-staging/main/stage_0000_run/table.bin");
        let error = state
            .append_table_row(
                &mut writer,
                StageSampleCoordinate::AcceptedStep { accepted_step: 0 },
                &[1.0],
            )
            .expect_err("a short table row must fail before creating staging data");
        assert!(error.contains("does not match declared quantity count"));
        assert!(!pending.exists());

        for sample in 0..ROWS {
            let step = sample as u64;
            let index = sample as f64;
            let values = [
                index,
                index + 0.125,
                -index,
                (sample % 97) as f64,
                index * 1e-3,
            ];
            state
                .append_table_row(
                    &mut writer,
                    StageSampleCoordinate::AcceptedStep {
                        accepted_step: step,
                    },
                    &values,
                )
                .unwrap();
        }

        let staged_size = fs::metadata(&pending).unwrap().len();
        assert!(
            staged_size >= (2 * ZARR_STAGE_BUFFER_CAPACITY_BYTES) as u64,
            "long-lived stage should flush bounded batches before completion"
        );
        assert!(!table.join("0.0").exists());
        assert!(!root.join("main.zarr/continuous/index.jsonl").exists());
        let active_array: serde_json::Value =
            serde_json::from_slice(&fs::read(table.join(".zarray")).unwrap()).unwrap();
        assert_eq!(active_array["shape"], json!([0, WIDTH]));
        assert_eq!(active_array["chunks"], json!([1, WIDTH]));

        let completed = state.finish_stage(&mut writer).unwrap();
        assert_eq!(completed.table_sample_count, ROWS as u64);
        assert!(completed.complete);

        let array: serde_json::Value =
            serde_json::from_slice(&fs::read(table.join(".zarray")).unwrap()).unwrap();
        assert_eq!(array["shape"], json!([ROWS, WIDTH]));
        assert_eq!(array["chunks"], json!([ROWS, WIDTH]));
        let chunk = fs::read(table.join("0.0")).unwrap();
        assert_eq!(chunk.len(), ROWS * WIDTH * std::mem::size_of::<f64>());
        for (sample, row) in chunk
            .chunks_exact(WIDTH * std::mem::size_of::<f64>())
            .enumerate()
        {
            let index = sample as f64;
            let expected = [
                index,
                index + 0.125,
                -index,
                (sample % 97) as f64,
                index * 1e-3,
            ];
            for (column, bytes) in row.chunks_exact(8).enumerate() {
                assert_eq!(
                    f64::from_le_bytes(bytes.try_into().unwrap()),
                    expected[column],
                    "sample {sample}, column {column}"
                );
            }
        }
        let table_files = fs::read_dir(&table)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<std::collections::BTreeSet<_>>();
        let expected_table_files = [".zarray", ".zattrs", "0.0"]
            .into_iter()
            .map(str::to_string)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(table_files, expected_table_files);
        assert!(!root.join(".autosave-staging").exists());

        let table_attrs: serde_json::Value =
            serde_json::from_slice(&fs::read(table.join(".zattrs")).unwrap()).unwrap();
        let root_attrs: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("main.zarr/.zattrs")).unwrap()).unwrap();
        let stage_manifest: StageManifest =
            serde_json::from_slice(&fs::read(stage.join("manifest.json")).unwrap()).unwrap();
        let artifact_manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("main.autosave.json")).unwrap()).unwrap();
        assert_eq!(table_attrs["provenance"], provenance);
        assert_eq!(root_attrs["provenance"], provenance);
        assert_eq!(stage_manifest.provenance, Some(provenance.clone()));
        assert_eq!(artifact_manifest["stages"][0]["provenance"], provenance);
        assert_eq!(artifact_manifest["stages"][0]["table_sample_count"], ROWS);

        let index = read_logical_index(&root.join("main.zarr")).unwrap();
        assert_eq!(index.len(), ROWS);
        assert_eq!(index[0].payload_ref, "stages/stage_0000_run/table/0");
        assert_eq!(index[0].stage_sample_index, 0);
        assert_eq!(
            index[ROWS - 1].payload_ref,
            format!("stages/stage_0000_run/table/{}", ROWS - 1)
        );
        assert_eq!(index[ROWS - 1].target_sample_index, (ROWS - 1) as u64);
        for (sample, entry) in index.iter().enumerate() {
            assert_eq!(entry.target_sample_index, sample as u64);
            assert_eq!(entry.stage_sample_index, sample as u64);
            assert_eq!(
                entry.payload_ref,
                format!("stages/stage_0000_run/table/{sample}")
            );
            let row_start = sample * WIDTH * std::mem::size_of::<f64>();
            let row_end = row_start + WIDTH * std::mem::size_of::<f64>();
            let row = &chunk[row_start..row_end];
            let value = sample as f64;
            let expected = [
                value,
                value + 0.125,
                -value,
                (sample % 97) as f64,
                value * 1e-3,
            ];
            for (column, bytes) in row.chunks_exact(8).enumerate() {
                assert_eq!(
                    f64::from_le_bytes(bytes.try_into().unwrap()),
                    expected[column],
                    "logical index sample {sample}, column {column}"
                );
            }
        }

        if std::env::var_os("FULLMAG_KEEP_ZARR_TEST_OUTPUT").is_some() {
            println!("ZARR_TEST_TABLE_PATH={}", table.display());
        } else {
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn zarr_table_and_index_flush_when_active_age_bound_is_reached() {
        let root = temp_root();
        let mut writer = ZarrAutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("main");
        state
            .begin_stage(
                &mut writer,
                "run",
                AutosaveLayoutIR::Continuous,
                AutosaveFormatIR::Zarr,
                vec!["mx".into()],
                vec![],
            )
            .unwrap();
        state
            .append_table_row(
                &mut writer,
                StageSampleCoordinate::AcceptedStep { accepted_step: 0 },
                &[0.25],
            )
            .unwrap();

        let pending = writer.current.as_ref().unwrap().table_pending_path.clone();
        let index_pending = writer
            .current
            .as_ref()
            .unwrap()
            .continuous_index_pending_path
            .clone();
        assert_eq!(fs::metadata(&pending).unwrap().len(), 0);
        assert_eq!(fs::metadata(&index_pending).unwrap().len(), 0);
        let now = Instant::now();
        {
            let current = writer.current.as_mut().unwrap();
            let expired = Some(now - ZARR_STAGE_FLUSH_INTERVAL - Duration::from_millis(1));
            current.table_last_flush = expired;
            current.continuous_index_last_flush = expired;
        }
        writer.flush_due(now).unwrap();
        assert_eq!(fs::metadata(&pending).unwrap().len(), 8);
        assert!(fs::metadata(&index_pending).unwrap().len() > 0);
        assert!(!root.join("main.zarr/continuous/index.jsonl").exists());
        state
            .append_table_row(
                &mut writer,
                StageSampleCoordinate::AcceptedStep { accepted_step: 1 },
                &[0.5],
            )
            .unwrap();
        // The first flush starts a new interval. The second row stays buffered
        // until finalization drains it, even when there are no more samples.
        assert_eq!(fs::read(&pending).unwrap(), 0.25_f64.to_le_bytes());

        state.finish_stage(&mut writer).unwrap();
        let table = root.join("main.zarr/stages/stage_0000_run/table");
        assert_eq!(
            fs::read(table.join("0.0")).unwrap(),
            [0.25_f64.to_le_bytes(), 0.5_f64.to_le_bytes()].concat()
        );
        let array: serde_json::Value =
            serde_json::from_slice(&fs::read(table.join(".zarray")).unwrap()).unwrap();
        assert_eq!(array["shape"], json!([2, 1]));
        assert_eq!(array["chunks"], json!([2, 1]));
        assert_eq!(
            read_logical_index(&root.join("main.zarr")).unwrap().len(),
            2
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zarr_empty_table_stage_publishes_an_empty_array_without_a_chunk() {
        let root = temp_root();
        let mut writer = ZarrAutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("main");
        state
            .begin_stage(
                &mut writer,
                "empty",
                AutosaveLayoutIR::Separate,
                AutosaveFormatIR::Zarr,
                vec!["mx".into()],
                vec![],
            )
            .unwrap();
        assert!(state.finish_stage(&mut writer).unwrap().complete);

        let table = root.join("main.zarr/stages/stage_0000_empty/table");
        let array: serde_json::Value =
            serde_json::from_slice(&fs::read(table.join(".zarray")).unwrap()).unwrap();
        assert_eq!(array["shape"], json!([0, 1]));
        assert_eq!(array["chunks"], json!([1, 1]));
        assert!(!table.join("0.0").exists());
        assert_eq!(fs::read_dir(&table).unwrap().count(), 2);
        assert!(!root.join(".autosave-staging").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zarr_empty_continuous_stage_publishes_an_empty_index_file() {
        let root = temp_root();
        let mut writer = ZarrAutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("main");
        state
            .begin_stage(
                &mut writer,
                "empty",
                AutosaveLayoutIR::Continuous,
                AutosaveFormatIR::Zarr,
                vec!["mx".into()],
                vec![],
            )
            .unwrap();

        assert!(state.finish_stage(&mut writer).unwrap().complete);
        let index = root.join("main.zarr/continuous/index.jsonl");
        assert!(index.is_file());
        assert_eq!(fs::metadata(index).unwrap().len(), 0);
        assert!(!root.join(".autosave-staging").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zarr_finish_distinguishes_table_and_index_failures_without_sealing_the_stage() {
        let root = temp_root();
        let mut writer = ZarrAutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("main");
        state
            .begin_stage(
                &mut writer,
                "relax",
                AutosaveLayoutIR::Continuous,
                AutosaveFormatIR::Zarr,
                vec!["mx".into()],
                vec![],
            )
            .unwrap();
        state
            .append_table_row(
                &mut writer,
                StageSampleCoordinate::AcceptedStep { accepted_step: 9 },
                &[0.75],
            )
            .unwrap();
        let store = root.join("main.zarr");
        let stage = store.join("stages/stage_0000_relax");
        let table = stage.join("table/.zarray");
        let index = store.join("continuous/index.jsonl");
        let manifest = || {
            let bytes = fs::read(stage.join("manifest.json")).unwrap();
            serde_json::from_slice::<StageManifest>(&bytes).unwrap()
        };

        // Block one publication at a time in this test's private store.
        fs::remove_file(&table).unwrap();
        fs::create_dir(&table).unwrap();
        let failure = state.finish_stage(&mut writer).unwrap_err();
        assert!(failure.contains("publish table"), "{failure}");
        assert!(failure.contains("replace destination"), "{failure}");
        assert!(failure.contains(".zarray"), "{failure}");
        assert!(!manifest().complete);
        assert!(!index.exists());
        fs::remove_dir(&table).unwrap();

        fs::create_dir(&index).unwrap();
        let failure = state.finish_stage(&mut writer).unwrap_err();
        assert!(failure.contains("stage index 0"), "{failure}");
        assert!(failure.contains("open continuous/index.jsonl"), "{failure}");
        assert!(state.recover_incomplete_stage().is_some());
        assert!(!manifest().complete);
        fs::remove_dir(&index).unwrap();

        assert!(state.finish_stage(&mut writer).unwrap().complete);
        assert!(manifest().complete);
        assert_eq!(read_logical_index(&store).unwrap().len(), 1);
        let chunk = fs::read(stage.join("table/0.0")).unwrap();
        assert_eq!(chunk, 0.75_f64.to_le_bytes());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zarr_finish_retry_after_artifact_manifest_failure_does_not_duplicate_index() {
        let root = temp_root();
        let mut writer = ZarrAutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("main");
        state
            .begin_stage(
                &mut writer,
                "retry",
                AutosaveLayoutIR::Continuous,
                AutosaveFormatIR::Zarr,
                vec!["mx".into()],
                vec![],
            )
            .unwrap();
        state
            .append_table_row(
                &mut writer,
                StageSampleCoordinate::AcceptedStep { accepted_step: 0 },
                &[0.75],
            )
            .unwrap();

        let artifact_path = root.join("main.autosave.json");
        let incomplete_artifact = fs::read(&artifact_path).unwrap();
        fs::write(&artifact_path, b"{").unwrap();
        let failure = state.finish_stage(&mut writer).unwrap_err();
        assert!(failure.contains("autosave manifest"), "{failure}");
        assert!(state.recover_incomplete_stage().is_some());

        let store = root.join("main.zarr");
        assert_eq!(read_logical_index(&store).unwrap().len(), 1);
        let chunk = fs::read(store.join("stages/stage_0000_retry/table/0.0")).unwrap();
        assert_eq!(chunk, 0.75_f64.to_le_bytes());
        fs::write(&artifact_path, incomplete_artifact).unwrap();

        assert!(state.finish_stage(&mut writer).unwrap().complete);
        let index = read_logical_index(&store).unwrap();
        assert_eq!(index.len(), 1);
        assert_eq!(index[0].payload_ref, "stages/stage_0000_retry/table/0");
        let artifact: serde_json::Value =
            serde_json::from_slice(&fs::read(&artifact_path).unwrap()).unwrap();
        assert_eq!(artifact["stages"][0]["complete"], true);
        assert!(!root.join(".autosave-staging").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zarr_append_failure_poison_blocks_retry_and_complete_publication() {
        let root = temp_root();
        let mut writer = ZarrAutosaveWriter::new(&root);
        let mut state = AutosaveTargetState::new("main");
        state
            .begin_stage(
                &mut writer,
                "failed_append",
                AutosaveLayoutIR::Continuous,
                AutosaveFormatIR::Zarr,
                vec!["mx".into()],
                vec![],
            )
            .unwrap();
        state
            .append_table_row(
                &mut writer,
                StageSampleCoordinate::AcceptedStep { accepted_step: 0 },
                &[0.25],
            )
            .unwrap();

        // Simulate an I/O error after bytes for a second row reached the private
        // staging buffer, but before the logical append could be committed.
        let current = writer.current.as_mut().unwrap();
        write_f64_row(current.table_writer.as_mut().unwrap(), &[0.5]).unwrap();
        record_append_failure(current, "injected staging write failure".into());

        let append_error = state
            .append_table_row(
                &mut writer,
                StageSampleCoordinate::AcceptedStep { accepted_step: 1 },
                &[0.5],
            )
            .unwrap_err();
        assert!(append_error.contains("poisoned"));
        assert!(state.finish_stage(&mut writer).is_err());
        assert!(state.recover_incomplete_stage().is_some());

        let stage = root.join("main.zarr/stages/stage_0000_failed_append");
        let table_meta: serde_json::Value =
            serde_json::from_slice(&fs::read(stage.join("table/.zarray")).unwrap()).unwrap();
        assert_eq!(table_meta["shape"], json!([0, 1]));
        assert!(!stage.join("table/0.0").exists());
        assert!(!root.join("main.zarr/continuous/index.jsonl").exists());
        let artifact: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("main.autosave.json")).unwrap()).unwrap();
        assert_eq!(artifact["stages"][0]["complete"], false);
        drop(writer);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zarr_stage_claim_allows_only_one_concurrent_writer_for_an_identity() {
        use std::sync::{Arc, Barrier};

        let root = temp_root();
        let start = Arc::new(Barrier::new(2));
        let workers = (0..2)
            .map(|_| {
                let root = root.clone();
                let start = Arc::clone(&start);
                std::thread::spawn(move || {
                    let mut writer = ZarrAutosaveWriter::new(&root);
                    let mut state = AutosaveTargetState::new("main");
                    start.wait();
                    state
                        .begin_stage(
                            &mut writer,
                            "shared",
                            AutosaveLayoutIR::Continuous,
                            AutosaveFormatIR::Zarr,
                            vec!["mx".into()],
                            vec![],
                        )
                        .map(|_| true)
                })
            })
            .collect::<Vec<_>>();
        let outcomes = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(outcomes.iter().filter(|result| result.is_err()).count(), 1);

        let artifact: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("main.autosave.json")).unwrap()).unwrap();
        assert_eq!(artifact["stages"].as_array().unwrap().len(), 1);
        let stage_dir = root.join(".autosave-staging/main/stage_0000_shared");
        assert!(stage_dir.is_dir());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stage_field_uses_current_fdm_layout_without_replacing_other_provenance() {
        let root = temp_root();
        let mut state = AutosaveTargetState::resume(&root, "main").unwrap();
        let first = json!({"backend": "fdm", "magnetic_object_id": "first",
                           "periodic_axes": [true, false, false]});
        let second = json!({"backend": "fdm", "magnetic_object_id": "second",
                            "periodic_axes": [false, true, false]});
        let mut writer = ZarrAutosaveWriter::new(&root).with_fdm_texture_layout(Some(first.clone()));
        let field_layout = FieldSampleLayout {
            component_count: 3,
            component_order: "xyz".into(),
            component_major: true,
            location: "cell".into(),
            scope: "full".into(),
        };
        state.begin_stage(&mut writer, "relax", AutosaveLayoutIR::Continuous,
            AutosaveFormatIR::Zarr, vec![], vec!["m".into()]).unwrap();
        let provenance = json!({"execution_engine": "fdm_cpu", "layout": first});
        state.update_active_provenance(provenance.clone()).unwrap();
        writer.update_provenance(&provenance).unwrap();
        writer.describe_field("m", &field_layout);
        state.append_field_sample(&mut writer,
            StageSampleCoordinate::PhysicalTime { time_s: 0.0 }, "m", &[1., 0., 0.]).unwrap();
        state.finish_stage(&mut writer).unwrap();

        // The next stage starts before any execution-provenance update.
        writer.fdm_texture_layout = Some(second.clone());
        state.begin_stage(&mut writer, "drive", AutosaveLayoutIR::Continuous,
            AutosaveFormatIR::Zarr, vec![], vec!["m".into()]).unwrap();
        writer.describe_field("m", &field_layout);
        state.append_field_sample(&mut writer,
            StageSampleCoordinate::PhysicalTime { time_s: 1e-12 }, "m", &[0., 1., 0.]).unwrap();
        let store = root.join("main.zarr");
        let read_attrs = |stage: &str| -> serde_json::Value {
            serde_json::from_slice(&fs::read(store.join(stage).join("fields/m/.zattrs")).unwrap()).unwrap()
        };
        let attrs = read_attrs("stages/stage_0001_drive");
        assert_eq!(attrs["provenance"]["layout"], second);
        assert_eq!(attrs["provenance"]["execution_engine"], "fdm_cpu");
        assert_eq!(read_attrs("stages/stage_0000_relax")["provenance"]["layout"], first);
        state.finish_stage(&mut writer).unwrap();

        // A non-FDM stage must not inherit the previous magnetic grid.
        writer.fdm_texture_layout = None;
        state.begin_stage(&mut writer, "fem", AutosaveLayoutIR::Continuous,
            AutosaveFormatIR::Zarr, vec![], vec!["m".into()]).unwrap();
        writer.describe_field("m", &field_layout);
        state.append_field_sample(&mut writer,
            StageSampleCoordinate::PhysicalTime { time_s: 2e-12 }, "m", &[0., 0., 1.]).unwrap();
        assert!(read_attrs("stages/stage_0002_fem")["provenance"].get("layout").is_none());
        state.finish_stage(&mut writer).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lazy_field_after_provenance_update_keeps_full_provenance_through_finish() {
        let root = std::env::temp_dir().join(format!(
            "fullmag-zarr-lazy-provenance-{}",
            uuid::Uuid::new_v4()
        ));
        let mut state = AutosaveTargetState::resume(&root, "main").unwrap();
        let mut writer = ZarrAutosaveWriter::new(&root);
        state
            .begin_stage(
                &mut writer,
                "relax",
                AutosaveLayoutIR::Separate,
                AutosaveFormatIR::Zarr,
                vec![],
                vec!["m".into()],
            )
            .unwrap();
        let provenance = json!({
            "execution_engine": "fem_native_gpu",
            "fem_gpu_execution_receipt": {"executed": "cuda_fem"},
            "requested_backend": "fem",
        });
        state.update_active_provenance(provenance.clone()).unwrap();
        writer.update_provenance(&provenance).unwrap();
        state
            .append_field_sample(
                &mut writer,
                StageSampleCoordinate::AcceptedStep { accepted_step: 1 },
                "m",
                &[1.0, 0.0, 0.0],
            )
            .unwrap();
        state.finish_stage(&mut writer).unwrap();

        let store = root.join("main.zarr");
        let stage = store.join("stages/stage_0000_relax");
        let root_attrs: serde_json::Value =
            serde_json::from_slice(&fs::read(store.join(".zattrs")).unwrap()).unwrap();
        let field_attrs: serde_json::Value =
            serde_json::from_slice(&fs::read(stage.join("fields/m/.zattrs")).unwrap()).unwrap();
        let final_manifest: StageManifest =
            serde_json::from_slice(&fs::read(stage.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(root_attrs["provenance"], provenance);
        assert_eq!(field_attrs["provenance"], provenance);
        assert_eq!(final_manifest.provenance, Some(provenance.clone()));

        state
            .begin_stage(
                &mut writer,
                "run",
                AutosaveLayoutIR::Separate,
                AutosaveFormatIR::Zarr,
                vec![],
                vec!["m".into()],
            )
            .unwrap();
        state
            .append_field_sample(
                &mut writer,
                StageSampleCoordinate::AcceptedStep { accepted_step: 1 },
                "m",
                &[0.0, 1.0, 0.0],
            )
            .unwrap();
        state.finish_stage(&mut writer).unwrap();

        let inherited_stage = store.join("stages/stage_0001_run");
        let inherited_field_attrs: serde_json::Value =
            serde_json::from_slice(&fs::read(inherited_stage.join("fields/m/.zattrs")).unwrap())
                .unwrap();
        let inherited_manifest: StageManifest =
            serde_json::from_slice(&fs::read(inherited_stage.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(inherited_field_attrs["provenance"], provenance);
        assert_eq!(inherited_manifest.provenance, Some(provenance));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zarr_stage_writes_fdm_target_domains_and_membership_arrays() {
        let root = std::env::temp_dir().join(format!(
            "fullmag-zarr-target-domains-fdm-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let domains = ZarrTargetDomainsPayload {
            document: ZarrTargetDomainsDocument {
                schema_version: "fullmag.zarr_target_domains.v1".to_string(),
                discretization: "fdm".to_string(),
                topology_fingerprint: Some("a".repeat(64)),
                region_legend_fingerprint: Some("b".repeat(64)),
                sample_order: "z_major_zyx".to_string(),
                coordinate_frame: "world_cartesian_m".to_string(),
                empty_cell_encoding: Some("u32_max_inactive".to_string()),
                grid_cells: Some([2, 2, 2]),
                cell_size_m: Some([5.0e-9, 5.0e-9, 5.0e-9]),
                origin_m: Some([0.0, 0.0, 0.0]),
                bounds_min_m: Some([0.0, 0.0, 0.0]),
                bounds_max_m: Some([10.0e-9, 10.0e-9, 10.0e-9]),
                total_sample_count: 8,
                magnetic_sample_count: 7,
                membership_array_path: Some("domains/region_membership".to_string()),
                active_mask_array_path: Some("domains/active_mask".to_string()),
                objects: vec![
                    ZarrTargetObjectEntry {
                        object_id: "obj_free".to_string(),
                        name: "Free Layer".to_string(),
                        presentation_type: Some("ferromagnet".to_string()),
                        layer_id: None,
                        numeric_ids: vec![1],
                        element_markers: Vec::new(),
                        mesh_part_ids: Vec::new(),
                        active_sample_count: 4,
                        bounds_min_m: Some([0.0, 0.0, 0.0]),
                        bounds_max_m: Some([10.0e-9, 10.0e-9, 5.0e-9]),
                    },
                    ZarrTargetObjectEntry {
                        object_id: "obj_pinned".to_string(),
                        name: "Pinned Layer".to_string(),
                        presentation_type: Some("ferromagnet".to_string()),
                        layer_id: None,
                        numeric_ids: vec![2],
                        element_markers: Vec::new(),
                        mesh_part_ids: Vec::new(),
                        active_sample_count: 3,
                        bounds_min_m: Some([0.0, 0.0, 5.0e-9]),
                        bounds_max_m: Some([10.0e-9, 10.0e-9, 10.0e-9]),
                    },
                ],
                regions: Vec::new(),
                layers: Vec::new(),
            },
            membership_arrays: vec![ZarrU32DomainArray {
                rel_path: "domains/region_membership".to_string(),
                shape_zyx: [2, 2, 2],
                data: vec![1, 1, 1, 1, 2, 2, 2, u32::MAX],
            }],
            active_mask_arrays: vec![ZarrU8DomainArray {
                rel_path: "domains/active_mask".to_string(),
                shape_zyx: [2, 2, 2],
                data: vec![1, 1, 1, 1, 1, 1, 1, 0],
            }],
        };

        let mut writer = ZarrAutosaveWriter::new(&root)
            .with_target_domains(Some(Box::new(domains.clone())));
        let mut state = AutosaveTargetState::resume(&root, "stack").unwrap();
        state
            .begin_stage(
                &mut writer,
                "ringdown",
                AutosaveLayoutIR::Separate,
                AutosaveFormatIR::Zarr,
                vec![],
                vec!["m".into()],
            )
            .unwrap();
        state
            .append_field_sample(
                &mut writer,
                StageSampleCoordinate::PhysicalTime { time_s: 0.0 },
                "m",
                &vec![0.0; 24],
            )
            .unwrap();
        state.finish_stage(&mut writer).unwrap();

        let stage = root.join("stack.zarr/stages/stage_0000_ringdown");
        let parsed: ZarrTargetDomainsDocument = serde_json::from_slice(
            &fs::read(stage.join("target_domains.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(parsed, domains.document);
        let stage_attrs: serde_json::Value =
            serde_json::from_slice(&fs::read(stage.join(".zattrs")).unwrap()).unwrap();
        assert_eq!(stage_attrs["grid_cells"], json!([2, 2, 2]));
        assert_eq!(stage_attrs["topology_fingerprint"], json!("a".repeat(64)));

        let mem_zarray: serde_json::Value = serde_json::from_slice(
            &fs::read(stage.join("domains/region_membership/.zarray")).unwrap(),
        )
        .unwrap();
        assert_eq!(mem_zarray["shape"], json!([2, 2, 2]));
        assert_eq!(mem_zarray["dtype"], json!("<u4"));
        let mem_bytes = fs::read(stage.join("domains/region_membership/0.0.0")).unwrap();
        let mem_vals: Vec<u32> = mem_bytes
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
            .collect();
        assert_eq!(mem_vals, vec![1, 1, 1, 1, 2, 2, 2, u32::MAX]);

        let act_bytes = fs::read(stage.join("domains/active_mask/0.0.0")).unwrap();
        assert_eq!(act_bytes, vec![1, 1, 1, 1, 1, 1, 1, 0]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zarr_stage_writes_fem_target_domains_with_topology_fingerprint() {
        let root = temp_root();
        let fp = "b".repeat(64);
        let domains = ZarrTargetDomainsPayload {
            document: ZarrTargetDomainsDocument {
                schema_version: ZARR_TARGET_DOMAINS_SCHEMA_VERSION.to_string(),
                discretization: "fem".to_string(),
                topology_fingerprint: Some(fp.clone()),
                region_legend_fingerprint: None,
                sample_order: "canonical_fem_node_ordinal".to_string(),
                coordinate_frame: "world_cartesian_m".to_string(),
                empty_cell_encoding: None,
                grid_cells: None,
                cell_size_m: None,
                origin_m: None,
                bounds_min_m: Some([0.0, 0.0, 0.0]),
                bounds_max_m: Some([20.0e-9, 10.0e-9, 10.0e-9]),
                total_sample_count: 13,
                magnetic_sample_count: 12,
                membership_array_path: None,
                active_mask_array_path: None,
                objects: vec![ZarrTargetObjectEntry {
                    object_id: "obj_a".to_string(),
                    name: "Region A".to_string(),
                    presentation_type: Some("ferromagnet".to_string()),
                    layer_id: None,
                    numeric_ids: Vec::new(),
                    element_markers: vec![1],
                    mesh_part_ids: vec!["obj_a".to_string()],
                    active_sample_count: 8,
                    bounds_min_m: Some([0.0, 0.0, 0.0]),
                    bounds_max_m: Some([10.0e-9, 10.0e-9, 10.0e-9]),
                }],
                regions: Vec::new(),
                layers: Vec::new(),
            },
            membership_arrays: Vec::new(),
            active_mask_arrays: Vec::new(),
        };

        let mut writer =
            ZarrAutosaveWriter::new(&root).with_target_domains(Some(Box::new(domains.clone())));
        let mut state = AutosaveTargetState::resume(&root, "fem_run").unwrap();
        state
            .begin_stage(
                &mut writer,
                "ringdown",
                AutosaveLayoutIR::Separate,
                AutosaveFormatIR::Zarr,
                vec![],
                vec!["m".into()],
            )
            .unwrap();
        state
            .append_field_sample(
                &mut writer,
                StageSampleCoordinate::PhysicalTime { time_s: 0.0 },
                "m",
                &vec![0.0; 39],
            )
            .unwrap();
        state.finish_stage(&mut writer).unwrap();

        let stage = root.join("fem_run.zarr/stages/stage_0000_ringdown");
        let parsed: ZarrTargetDomainsDocument =
            serde_json::from_slice(&fs::read(stage.join("target_domains.json")).unwrap()).unwrap();
        assert_eq!(parsed, domains.document);
        let stage_attrs: serde_json::Value =
            serde_json::from_slice(&fs::read(stage.join(".zattrs")).unwrap()).unwrap();
        assert_eq!(stage_attrs["topology_fingerprint"], json!(fp));
        fs::remove_dir_all(root).unwrap();
    }
}
