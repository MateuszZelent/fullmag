//! Resolve physical, object-scoped live samples from the published session authority.
//! Missing topology is an error. Grid dimensions and magnetization alone cannot
//! determine an object mask or a physical coordinate system.

use serde_json::{json, Value};

use crate::{
    error::ApiError, schemas::magnetic_textures::TextureSupportRequestV2,
    types::SessionStateResponse,
};

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::unprocessable_with_code("texture_live_geometry_unavailable", message.into())
}

/// Single-grid FDM has one magnetic object. Region zero means no authored
/// material region and can still be an active cell of that object.
fn fdm_object_mask(
    certificate: &fullmag_ir::FdmGridCertificateIR,
    region_mask: &[u32],
    active_mask: Option<&[bool]>,
    object_id: &str,
    region_id: Option<&str>,
) -> Result<Vec<bool>, ApiError> {
    certificate.validate_against_masks(active_mask, region_mask)
        .map_err(|e| invalid(format!("FDM topology certificate mismatch: {e}")))?;
    // The object list may contain nonmagnetic transport objects, even when
    // it has one entry. Only the explicit magnetic identity is authoritative.
    let magnetic_object = certificate.magnetic_object_id.as_deref();
    if magnetic_object != Some(object_id) {
        return Err(invalid("FDM grid does not certify the requested magnetic object"));
    }
    let count = certificate.counts.iter().try_fold(1usize, |n, &x| n.checked_mul(x as usize))
        .ok_or_else(|| invalid("FDM grid is too large"))?;
    if (!region_mask.is_empty() && region_mask.len() != count)
        || active_mask.is_some_and(|mask| mask.len() != count)
    {
        return Err(invalid("FDM membership mask does not match grid"));
    }
    let region_numeric = match region_id {
        None => None,
        Some(id) => {
            if region_mask.len() != count {
                return Err(invalid("FDM region selection requires a complete region mask"));
            }
            let ids = certificate.region_legend.iter()
                .filter(|entry| entry.object_id == object_id && entry.region_id == id)
                .map(|entry| entry.numeric_id).collect::<Vec<_>>();
            if ids.len() != 1 { return Err(invalid("FDM region identity is missing or ambiguous")); }
            Some(ids[0])
        }
    };
    let selected = (0..count).map(|i| {
        active_mask.is_none_or(|mask| mask[i])
            && region_numeric.is_none_or(|id| region_mask[i] == id)
    }).collect::<Vec<_>>();
    if !selected.iter().any(|&active| active) { return Err(invalid("Target object has no active FDM cells")); }
    Ok(selected)
}

/// Match the archived FDM reader: a midplane on a cell boundary selects
/// the layer on the positive-coordinate side. Explicit coordinates and layers
/// retain their existing precedence.
fn resolve_fdm_layer(
    layer_count: u32,
    origin_m: f64,
    cell_m: f64,
    coordinate_m: Option<f64>,
    layer_index: Option<u32>,
) -> Result<u32, ApiError> {
    if layer_count == 0 || !origin_m.is_finite() || !cell_m.is_finite() || cell_m <= 0.0 {
        return Err(invalid("Invalid FDM layer geometry"));
    }
    let layer = if let Some(coordinate) = coordinate_m {
        let value = (coordinate - origin_m) / cell_m;
        if !value.is_finite() || value < 0.0 || value >= layer_count as f64 {
            return Err(invalid("Texture slice coordinate lies outside the FDM grid"));
        }
        value.floor() as u32
    } else {
        layer_index.unwrap_or(layer_count / 2)
    };
    if layer >= layer_count {
        return Err(invalid("Texture layer lies outside the FDM grid"));
    }
    Ok(layer)
}

/// Produce the same physical input consumed by the offline texture worker.
/// The execution plan owns FDM membership and the mesh owns FEM membership.
pub(crate) fn resolve_live_texture_input(
    snapshot: &SessionStateResponse,
    object_id: &str,
    support: &TextureSupportRequestV2,
) -> Result<Value, ApiError> {
    resolve_live_texture_input_impl(snapshot, object_id, support, true)
}

/// Geometry and provenance only. Magnetization is supplied separately from
/// the same qualified snapshot as a borrowed binary view.
pub(crate) fn resolve_live_texture_metadata(
    snapshot: &SessionStateResponse,
    object_id: &str,
    support: &TextureSupportRequestV2,
) -> Result<Value, ApiError> {
    resolve_live_texture_input_impl(snapshot, object_id, support, false)
}

/// Completed managed runs can release the live step while retaining the
/// terminal field. Only a batch request may consume that publication.
fn terminal_magnetization(
    snapshot: &SessionStateResponse,
) -> Result<(Vec<f64>, [u32; 3], u64, f64), ApiError> {
    use crate::router_v2::handlers::data::field_resolution::{
        flatten_current_field_values, is_fdm_snapshot,
    };
    use crate::session::{
        resolved_current_field_observation_frame, resolved_current_field_source,
        ResolvedCurrentFieldSource,
    };

    let unavailable = || invalid("No qualified physical magnetization frame is available");
    let run = snapshot.run.as_ref().ok_or_else(unavailable)?;
    let generation = snapshot.accepted_terminal_field_generation.as_ref().ok_or_else(unavailable)?;
    if snapshot.runtime_status.is_busy
        || !matches!(run.status.as_str(), "completed" | "succeeded")
        || run.session_id != snapshot.session.session_id
        || run.run_id != snapshot.session.run_id
        || generation.run_id != run.run_id
        || snapshot.terminal_field_generations.get(&run.run_id) != Some(&generation.sequence)
        || crate::live_authored_initial_state::current_publication(snapshot).is_some()
    {
        return Err(unavailable());
    }
    let Some(ResolvedCurrentFieldSource::Latest(raw)) =
        resolved_current_field_source(snapshot, "m", 3)
    else {
        return Err(unavailable());
    };
    let frame = resolved_current_field_observation_frame(snapshot, "m", 3).ok_or_else(unavailable)?;
    let time = frame.source_time_seconds.ok_or_else(unavailable)?;
    let accepted = raw.pointer("/accepted_state_ref/id").ok_or_else(unavailable)?;
    if accepted.get("run_id").and_then(Value::as_str) != Some(run.run_id.as_str())
        || accepted.get("accepted_step").and_then(Value::as_u64) != Some(frame.source_step)
        || frame.authored_initial_state.is_some()
        || raw.get("source_step").and_then(Value::as_u64) != Some(frame.source_step)
        || raw.get("source_time_seconds").and_then(Value::as_f64) != Some(time)
        || run.final_time != Some(time)
    {
        return Err(invalid("Terminal magnetization does not match the final observation"));
    }
    let layout = raw.get("layout").ok_or_else(unavailable)?;
    let grid = if is_fdm_snapshot(snapshot) {
        let grid: [u32; 3] = serde_json::from_value(
            layout.get("grid_cells").cloned().ok_or_else(unavailable)?,
        ).map_err(|_| invalid("Missing or invalid terminal FDM grid"))?;
        if layout.get("grid_fingerprint").and_then(Value::as_str)
            .is_some_and(|fingerprint| fingerprint != frame.domain_generation_id)
        {
            return Err(invalid("Terminal FDM field belongs to a different grid"));
        }
        grid
    } else {
        // The display path can reduce higher-order fields to vertex samples.
        // Such samples are not a physical P1 field for texture analysis.
        if layout.get("p2_magnetization").is_some()
            || layout.get("sampling").and_then(Value::as_str) == Some("tet4_vertex_trace")
            || ["fe_order", "source_fe_order"].iter().any(|key| {
                layout.get(*key).is_some_and(|order| order.as_u64() != Some(1))
            })
        {
            return Err(invalid("Texture cuts require P1 magnetization"));
        }
        let mesh = snapshot.fem_mesh.as_ref().ok_or_else(unavailable)?;
        [u32::try_from(mesh.nodes.len()).map_err(|_| unavailable())?, 1, 1]
    };
    if let Some(values) = raw.get("values").and_then(Value::as_array) {
        let scalar = |v: &Value| v.as_f64().is_some();
        let vector = |v: &Value| v.as_array().is_some_and(|c| c.len() == 3 && c.iter().all(scalar));
        if !values.iter().all(scalar) && !values.iter().all(vector) {
            return Err(invalid("Malformed terminal magnetization vectors"));
        }
    }
    let values = flatten_current_field_values(snapshot, "m", raw)?;
    if grid.into_iter().try_fold(3usize, |n, axis| n.checked_mul(axis as usize)) != Some(values.len()) {
        return Err(invalid("Terminal magnetization does not match its certified domain"));
    }
    Ok((values, grid, frame.source_step, time))
}

fn resolve_live_texture_input_impl(
    snapshot: &SessionStateResponse,
    object_id: &str,
    support: &TextureSupportRequestV2,
    include_magnetization: bool,
) -> Result<Value, ApiError> {
    use std::borrow::Cow;
    // Metadata requests describe the worker's individual accepted sample.
    // Replaying the stream after Solve starts at step zero, not the last step.
    let completed_batch = snapshot.run.as_ref().filter(|run| {
        include_magnetization && matches!(run.status.as_str(), "completed" | "succeeded")
    });
    // A final publication outranks a retained (possibly older) live step.
    // Never use the latter as a fallback for a rejected publication.
    let published = snapshot.accepted_terminal_field_generation.is_some()
        || snapshot.latest_fields.get("m").is_some();
    let (values, grid, step, time) = if completed_batch.is_some() && published {
        let (values, grid, step, time) = terminal_magnetization(snapshot)?;
        (Cow::Owned(values), grid, step, time)
    } else {
        let (values, grid, step) = crate::session::qualified_live_magnetization(snapshot)
            .ok_or_else(|| invalid("No qualified physical magnetization frame is available"))?;
        let state = snapshot.live_state.as_ref().ok_or_else(|| invalid("No live frame"))?;
        if completed_batch.is_some_and(|run| {
            run.session_id != snapshot.session.session_id
                || run.run_id != snapshot.session.run_id
                || run.final_time != Some(state.latest_step.time)
        }) {
            return Err(invalid("Retained live step differs from the completed run"));
        }
        (Cow::Borrowed(values), grid, step, state.latest_step.time)
    };
    let fdm_plan = if crate::router_v2::handlers::data::field_resolution::is_fdm_snapshot(snapshot) {
        Some(snapshot.metadata.as_ref()
            .and_then(|m| m.get("execution_plan"))
            .and_then(|p| p.get("backend_plan"))
            .filter(|p| p.get("kind").and_then(Value::as_str) == Some("fdm"))
            .ok_or_else(|| invalid("A single-grid resolved FDM execution plan is required"))?)
    } else { None };
    resolve_texture_input_from_parts(&values, grid, fdm_plan, snapshot.fem_mesh.as_deref(),
        object_id, support, step, time,
        Some(crate::router_v2::handlers::sessions::status::field_quantity_revision(snapshot, "m").max(1)),
        include_magnetization)
}

/// Resolve an already authenticated field with its pinned geometry. The caller
/// must verify the ownership and spatial binding before passing these parts.
pub(crate) fn resolve_texture_input_from_parts(
    values: &[f64], grid: [u32; 3], fdm_plan: Option<&Value>,
    fem_mesh: Option<&fullmag_runner::FemMeshPayload>, object_id: &str,
    support: &TextureSupportRequestV2, step: u64, time_s: f64,
    field_revision: Option<u64>, include_magnetization: bool,
) -> Result<Value, ApiError> {
    if values.iter().any(|v| !v.is_finite()) || !time_s.is_finite() || time_s < 0.0 {
        return Err(invalid("Magnetization or physical time is invalid"));
    }
    let plane = serde_json::to_value(support.plane).map_err(|e| invalid(e.to_string()))?;
    let common = json!({
        "object_id": object_id, "region_id": support.region_id, "plane": plane, "layer": support.layer_index,
        "step": step, "flip_normal": support.flip_normal,
        "roi_bounds_uv_m": support.roi_bounds_m.map(|b| [b.u_min_m, b.u_max_m, b.v_min_m, b.v_max_m]),
        "slice_coordinate_m": support.slice_coordinate_m, "time_s": time_s,
        "time_kind": "physical_s", "field_revision": field_revision,
    });
    let mut result = common
        .as_object()
        .cloned()
        .ok_or_else(|| invalid("Invalid live frame"))?;
    if include_magnetization {
        result.insert("latest_magnetization".into(), json!(values));
    }
    if let Some(plan) = fdm_plan {
        let certificate: fullmag_ir::FdmGridCertificateIR = serde_json::from_value(
            plan.get("grid_certificate")
                .cloned()
                .ok_or_else(|| invalid("Missing FDM grid certificate"))?,
        )
        .map_err(|e| invalid(format!("Invalid FDM grid certificate: {e}")))?;
        let region_mask: Vec<u32> = serde_json::from_value(
            plan.get("region_mask")
                .cloned()
                .ok_or_else(|| invalid("Missing FDM region mask"))?,
        )
        .map_err(|e| invalid(format!("Invalid FDM region mask: {e}")))?;
        let active_mask: Option<Vec<bool>> =
            serde_json::from_value(plan.get("active_mask").cloned().unwrap_or(Value::Null))
                .map_err(|e| invalid(format!("Invalid FDM active mask: {e}")))?;
        let selected = fdm_object_mask(
            &certificate, &region_mask, active_mask.as_deref(), object_id, support.region_id.as_deref(),
        )?;
        let count = grid.iter().try_fold(1usize, |n, &x| n.checked_mul(x as usize))
            .ok_or_else(|| invalid("FDM grid is too large"))?;
        if selected.len() != count || certificate.counts != grid {
            return Err(invalid("FDM frame shape does not match certified grid"));
        }
        let periodic: [bool; 3] = match plan.get("periodicity").and_then(|p| p.get("axes")) {
            Some(axes) => {
                let a: [fullmag_ir::AxisBoundary; 3] = serde_json::from_value(axes.clone())
                    .map_err(|e| invalid(format!("Invalid FDM periodicity: {e}")))?;
                a.map(|axis| axis == fullmag_ir::AxisBoundary::Periodic)
            }
            None => [false; 3],
        };
        let plane_name = plane.as_str().unwrap_or("auto");
        let plane_name = if plane_name == "auto" {
            let spans = [0, 1, 2].map(|i| grid[i] as f64 * certificate.cell_m[i]);
            if spans[0] <= spans[1] && spans[0] < spans[2] {
                "yz"
            } else if spans[1] < spans[0] && spans[1] < spans[2] {
                "xz"
            } else {
                "xy"
            }
        } else {
            plane_name
        };
        let axes = match plane_name {
            "xy" => [periodic[0], periodic[1]],
            "xz" => [periodic[0], periodic[2]],
            "yz" => [periodic[1], periodic[2]],
            _ => return Err(invalid("Unsupported texture plane")),
        };
        let (u, v, normal) = match plane_name {
            "xy" => (0usize, 1usize, 2usize),
            "xz" => (0, 2, 1),
            _ => (1, 2, 0),
        };
        let layer = resolve_fdm_layer(
            grid[normal], certificate.origin_m[normal], certificate.cell_m[normal],
            support.slice_coordinate_m, support.layer_index,
        )?;
        result.insert("layer".into(), json!(layer));
        result.insert(
            "period_vectors_uv_m".into(),
            json!([
                axes[0].then_some([grid[u] as f64 * certificate.cell_m[u], 0.0]),
                axes[1].then_some([0.0, grid[v] as f64 * certificate.cell_m[v]])
            ]),
        );
        result.insert("kind".into(), json!("active_session_snapshot"));
        result.insert(
            "grid".into(),
            json!({"nx":grid[0], "ny":grid[1], "nz":grid[2]}),
        );
        result.insert("origin_m".into(), json!(certificate.origin_m));
        result.insert("cell_size_m".into(), json!(certificate.cell_m));
        if include_magnetization {
            result.insert("active_mask".into(), json!(selected));
        } else {
            // The private binary worker uses the same x-fast mask as archived
            // fields. Avoid a JSON token and a Value allocation for each cell.
            result.insert("active_mask_lsb0".into(), fullmag_runner::packed_fdm_mask(&selected));
        }
        result.insert("plane".into(), json!(plane_name));
        result.insert("periodic_axes".into(), json!(axes));
    } else {
        let mesh = fem_mesh.ok_or_else(|| invalid("FEM mesh is unavailable"))?;
        let elements = mesh
            .cells
            .require_tet4()
            .map_err(|e| invalid(format!("Texture cuts require P1 Tet4 elements: {e}")))?;
        let mut owners: Vec<Option<&str>> = vec![None; elements.len()];
        for segment in &mesh.object_segments {
            let start = segment.element_start as usize;
            let end = start
                .checked_add(segment.element_count as usize)
                .ok_or_else(|| invalid("Invalid FEM object segment"))?;
            if end > owners.len() || owners[start..end].iter().any(Option::is_some) {
                return Err(invalid("Overlapping or invalid FEM object segments"));
            }
            owners[start..end].fill(Some(segment.object_id.as_str()));
        }
        if !owners.contains(&Some(object_id)) {
            return Err(invalid("Target object has no certified FEM elements"));
        }
        if values.len() != mesh.nodes.len().saturating_mul(3) {
            return Err(invalid("FEM P1 values do not match mesh nodes"));
        }
        if support.region_id.is_some() {
            return Err(invalid(
                "FEM region selection requires a certified region-to-object mapping",
            ));
        }
        let bounds = [0usize, 1, 2].map(|axis| {
            let lo = mesh
                .nodes
                .iter()
                .map(|p| p[axis])
                .fold(f64::INFINITY, f64::min);
            let hi = mesh
                .nodes
                .iter()
                .map(|p| p[axis])
                .fold(f64::NEG_INFINITY, f64::max);
            hi - lo
        });
        let resolved =
            crate::analysis::texture_support::resolve_oriented_plane(support.plane, Some(bounds));
        let plane_name = match resolved {
            fullmag_runner::texture_support::OrientedSupportPlane::Xy => "xy",
            fullmag_runner::texture_support::OrientedSupportPlane::Xz => "xz",
            fullmag_runner::texture_support::OrientedSupportPlane::Yz => "yz",
        };
        result.insert("plane".into(), json!(plane_name));
        result.insert("kind".into(), json!("active_fem_snapshot"));
        result.insert("nodes_world_m".into(), json!(mesh.nodes));
        result.insert("elements".into(), json!(elements));
        result.insert("element_object_ids".into(), json!(owners));
        if include_magnetization {
            result.insert(
                "magnetization".into(),
                json!(values
                    .chunks_exact(3)
                    .map(|v| [v[0], v[1], v[2]])
                    .collect::<Vec<_>>()),
            );
        }
        let (u, v, normal) = match plane_name {
            "xy" => (0usize, 1usize, 2usize),
            "xz" => (0, 2, 1),
            _ => (1, 2, 0),
        };
        let mut periods: [Option<[f64; 2]>; 2] = [None, None];
        let mut pair_ids = std::collections::BTreeSet::new();
        for nodes in &mesh.periodic_node_pairs {
            if nodes.node_a as usize >= mesh.nodes.len()
                || nodes.node_b as usize >= mesh.nodes.len()
            {
                return Err(invalid("FEM periodic node pair is outside the mesh"));
            }
            pair_ids.insert(nodes.pair_id.as_str());
        }
        for pair in &mesh.periodic_boundary_pairs {
            if !pair_ids.contains(pair.pair_id.as_str()) {
                continue;
            }
            let t = pair
                .translation
                .ok_or_else(|| invalid("FEM periodic pair lacks a physical translation"))?;
            if !t.iter().all(|v| v.is_finite()) {
                return Err(invalid("Invalid FEM periodic translation"));
            }
            let scale = t.iter().map(|v| v.abs()).fold(0.0, f64::max);
            let eps = (scale * 1.0e-8).max(1.0e-18);
            if t[normal].abs() > eps {
                continue;
            }
            let axis = if t[u].abs() > eps && t[v].abs() <= eps {
                0
            } else if t[v].abs() > eps && t[u].abs() <= eps {
                1
            } else {
                return Err(invalid(
                    "Texture cuts require axis-aligned FEM periodic translations",
                ));
            };
            let vector = if axis == 0 {
                [t[u].abs(), 0.0]
            } else {
                [0.0, t[v].abs()]
            };
            if periods[axis].is_some_and(|p| (p[axis] - vector[axis]).abs() > eps) {
                return Err(invalid("FEM periodic pairs disagree on the plane period"));
            }
            periods[axis] = Some(vector);
        }
        if pair_ids.iter().any(|id| {
            !mesh
                .periodic_boundary_pairs
                .iter()
                .any(|p| p.pair_id == *id)
        }) {
            return Err(invalid(
                "FEM periodic node pair lacks a boundary translation",
            ));
        }
        result.insert(
            "periodic_axes".into(),
            json!([periods[0].is_some(), periods[1].is_some()]),
        );
        result.insert("period_vectors_uv_m".into(), json!(periods));
    }
    Ok(Value::Object(result))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fdm_midplane_matches_archived_reader_for_even_and_odd_grids() {
        for (count, expected) in [(1, 0), (2, 1), (3, 1), (4, 2)] {
            assert_eq!(resolve_fdm_layer(count, -4e-9, 2e-9, None, None).unwrap(), expected);
        }
        assert_eq!(resolve_fdm_layer(2, -4e-9, 2e-9, None, Some(0)).unwrap(), 0);
        assert_eq!(resolve_fdm_layer(2, -4e-9, 2e-9, Some(-2e-9), None).unwrap(), 1);
        assert!(resolve_fdm_layer(2, -4e-9, 2e-9, Some(0.0), None).is_err());
        assert!(resolve_fdm_layer(2, -4e-9, 2e-9, None, Some(2)).is_err());
        assert!(resolve_fdm_layer(0, 0.0, 2e-9, None, None).is_err());
    }

    #[test]
    fn active_cells_outside_authored_regions_belong_to_the_certified_object() {
        let mask = [true, true, false, true];
        let regions = [0, 1, 0, 1];
        let mut cert = fullmag_ir::FdmGridCertificateIR::new_with_masks(
            [0.0; 3], [4, 1, 1], [1e-9; 3], 3, 1024, Some(&mask), &regions,
        ).unwrap()
            .with_object_ids(vec!["film".into(), "metal".into()])
            .with_region_legend(vec![fullmag_ir::FdmRegionLegendEntryIR {
                numeric_id: 1, object_id: "film".into(), region_id: "rim".into(), priority: 1,
            }]);
        cert.magnetic_object_id = Some("film".into());
        assert_eq!(fdm_object_mask(&cert, &regions, Some(&mask), "film", None).unwrap(),
            vec![true, true, false, true]);
        assert_eq!(fdm_object_mask(&cert, &regions, Some(&mask), "film", Some("rim")).unwrap(),
            vec![false, true, false, true]);
        assert!(fdm_object_mask(&cert, &regions, Some(&mask), "metal", None).is_err());
        let mut legacy = cert.clone();
        legacy.magnetic_object_id = None;
        assert!(fdm_object_mask(&legacy, &regions, Some(&mask), "film", None).is_err());
        legacy.object_ids = vec!["film".into()];
        assert!(fdm_object_mask(&legacy, &regions, Some(&mask), "film", None).is_err());
        assert!(fdm_object_mask(&cert, &regions, Some(&mask), "film", Some("missing")).is_err());
    }
}
