//! Object-scoped planar support extraction and `0940` Berg-Lüscher consistency verification
//! for Magnetic Textures in `fullmag-api`.

use crate::analysis::topological_charge::{compute_oriented_charge, OrientedChargeInput};
use crate::error::ApiError;
use crate::schemas::magnetic_textures::{
    TextureSliceModeV2, TextureSupportPlaneV2, TextureSupportRequestV2, TextureSupportSummaryV2,
};
use fullmag_runner::texture_support::{
    extract_fdm_plaquette_support, extract_fem_tet4_p1_plane_cut_support, ExtractedTextureSupport,
    FemCarrierDiscretization, FemTet4SupportInput, FdmGridSupportInput, OrientedSupportPlane,
    TextureSupportError,
};
use fullmag_runner::FemMeshPayload;

/// Convert local UV periodicity into world axes. The axes can be exchanged
/// when the normal is flipped. A crop never changes the lattice period.
pub(crate) fn texture_periodic_axes(
    u: [f64; 3],
    v: [f64; 3],
    periodic: [bool; 2],
) -> [bool; 3] {
    std::array::from_fn(|i| (periodic[0] && u[i].abs() > 0.5) || (periodic[1] && v[i].abs() > 0.5))
}

pub(crate) fn texture_periodic_bounds(
    support: &serde_json::Value,
) -> Option<[f64; 4]> {
    if support["discretization"] != "fdm" {
        return None;
    }
    let periodic: [bool; 2] = serde_json::from_value(support["periodic_axes"].clone()).ok()?;
    if !periodic.iter().any(|enabled| *enabled) {
        return None;
    }
    let origin: [f64; 3] = serde_json::from_value(support["origin_m"].clone()).ok()?;
    let shape: [u64; 2] = serde_json::from_value(support["grid_shape_uv"].clone()).ok()?;
    let spacing: [f64; 2] = serde_json::from_value(support["cell_size_uv_m"].clone()).ok()?;
    let mut bounds = [0.0; 4];
    for (i, key) in ["u_axis", "v_axis"].into_iter().enumerate() {
        let axis: [f64; 3] = serde_json::from_value(support[key].clone()).ok()?;
        let width = shape[i] as f64 * spacing[i];
        if !width.is_finite() || width <= 0.0 {
            return None;
        }
        if periodic[i] {
            let period: [f64; 2] =
                serde_json::from_value(support["period_vectors_uv_m"][i].clone()).ok()?;
            if period[1 - i] != 0.0 || (period[i].abs() - width).abs() > 1e-10 * width {
                // Skew lattices must use the recorded image shifts.
                return None;
            }
        }
        let start = axis.into_iter().zip(origin).map(|(a, x)| a * x).sum::<f64>();
        bounds[2 * i] = start;
        bounds[2 * i + 1] = start + width;
    }
    Some(bounds)
}

#[cfg(test)]
mod texture_monitor_projection_tests {
    use super::*;

    #[test]
    fn texture_monitor_periods_use_oriented_full_grid_and_reject_skew_bounds() {
        let mut support = serde_json::json!({
            "discretization": "fdm", "origin_m": [-4.0, -6.0, 0.0],
            "u_axis": [0.0, 1.0, 0.0], "v_axis": [1.0, 0.0, 0.0],
            "grid_shape_uv": [12, 4], "cell_size_uv_m": [1.0, 2.0],
            "periodic_axes": [true, false], "period_vectors_uv_m": [[12.0, 0.0], null],
            "roi_bounds_uv_m": [-1.0, 1.0, -1.0, 1.0],
        });
        assert_eq!(texture_periodic_bounds(&support), Some([-6.0, 6.0, -4.0, 4.0]));
        assert_eq!(
            texture_periodic_axes([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [true, false]),
            [false, true, false],
        );
        support["period_vectors_uv_m"][0][1] = serde_json::json!(0.1);
        assert!(texture_periodic_bounds(&support).is_none());
    }
}

pub fn resolve_oriented_plane(
    requested: TextureSupportPlaneV2,
    grid_or_bounds: Option<[f64; 3]>,
) -> OrientedSupportPlane {
    match requested {
        TextureSupportPlaneV2::Xy => OrientedSupportPlane::Xy,
        TextureSupportPlaneV2::Xz => OrientedSupportPlane::Xz,
        TextureSupportPlaneV2::Yz => OrientedSupportPlane::Yz,
        TextureSupportPlaneV2::Auto => {
            if let Some([sx, sy, sz]) = grid_or_bounds {
                if sx <= sy && sx < sz {
                    return OrientedSupportPlane::Yz;
                }
                if sy < sx && sy < sz {
                    return OrientedSupportPlane::Xz;
                }
            }
            OrientedSupportPlane::Xy
        }
    }
}

pub fn plane_to_schema(plane: OrientedSupportPlane) -> TextureSupportPlaneV2 {
    match plane {
        OrientedSupportPlane::Xy => TextureSupportPlaneV2::Xy,
        OrientedSupportPlane::Xz => TextureSupportPlaneV2::Xz,
        OrientedSupportPlane::Yz => TextureSupportPlaneV2::Yz,
    }
}

pub fn map_support_error(err: TextureSupportError) -> ApiError {
    match err {
        TextureSupportError::UnsupportedDiscretization { reason } => {
            ApiError::unprocessable_with_code("unsupported_geometry", reason)
        }
        TextureSupportError::MeshRevisionMismatch { expected, actual } => {
            ApiError::conflict_with_code(
                "mesh_revision_mismatch",
                format!("expected mesh revision {expected}, got {actual}"),
            )
        }
        TextureSupportError::ObjectNotFound { object_id } => {
            ApiError::not_found_with_code(
                "object_not_found",
                format!("target magnetic object '{object_id}' not found in carrier"),
            )
        }
        TextureSupportError::EmptySupport { object_id } => ApiError::unprocessable_with_code(
            "empty_support",
            format!("planar cut produced empty support for object '{object_id}'"),
        ),
        other => ApiError::unprocessable_with_code("invalid_texture_support", other.to_string()),
    }
}

/// Cross-check an extracted `ExtractedTextureSupport` against `0940`'s `compute_oriented_charge`
/// to guarantee bit-exact consistency between `fullmag-runner` and `fullmag-api`.
pub fn verify_support_charge_consistency(
    extracted: &ExtractedTextureSupport,
) -> Result<f64, ApiError> {
    let verified = compute_oriented_charge(OrientedChargeInput::new(
        &extracted.samples,
        &extracted.triangles,
    ))
    .map_err(|err| {
        ApiError::unprocessable_with_code(
            "topological_charge_verification_failed",
            format!("oriented charge check failed: {err:?}"),
        )
    })?;
    if (verified.charge - extracted.charge).abs() > 1.0e-11 {
        return Err(ApiError::internal(format!(
            "oriented charge divergence between support extractor ({}) and 0940 reference ({})",
            extracted.charge, verified.charge
        )));
    }
    Ok(verified.charge)
}

#[allow(clippy::too_many_arguments)]
pub fn extract_verified_fdm_object_support(
    grid: [u32; 3],
    origin_m: [f64; 3],
    cell_size_m: [f64; 3],
    magnetization: &[[f64; 3]],
    object_mask: Option<&[bool]>,
    object_id: &str,
    request: &TextureSupportRequestV2,
    mesh_revision: u64,
    periodic_axes: [bool; 3],
) -> Result<(ExtractedTextureSupport, TextureSupportSummaryV2), ApiError> {
    let spans = [
        (grid[0] as f64) * cell_size_m[0],
        (grid[1] as f64) * cell_size_m[1],
        (grid[2] as f64) * cell_size_m[2],
    ];
    let plane = resolve_oriented_plane(request.plane, Some(spans));
    let total = (grid[0] as usize) * (grid[1] as usize) * (grid[2] as usize);
    let owners: Vec<Option<&str>> = match object_mask {
        Some(mask) => {
            if mask.len() != total {
                return Err(ApiError::unprocessable_with_code(
                    "object_mask_size_mismatch",
                    format!("object mask length {} != grid cells {total}", mask.len()),
                ));
            }
            mask.iter()
                .map(|&owned| owned.then_some(object_id))
                .collect()
        }
        None => magnetization
            .iter()
            .map(|v| {
                let n2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
                (n2.is_finite() && n2 > 1.0e-24).then_some(object_id)
            })
            .collect(),
    };

    let layer_index = match request.slice_mode {
        TextureSliceModeV2::LayerIndex => request.layer_index.map(|i| i as usize),
        TextureSliceModeV2::Coordinate => {
            let axis = plane.normal_axis_index();
            request.slice_coordinate_m.map(|coord| {
                let rel = ((coord - origin_m[axis]) / cell_size_m[axis].max(1.0e-30)).floor();
                rel.max(0.0) as usize
            })
        }
        _ => None,
    };

    let roi = request
        .roi_bounds_m
        .map(|b| (b.u_min_m, b.u_max_m, b.v_min_m, b.v_max_m));
    let extracted = extract_fdm_plaquette_support(FdmGridSupportInput {
        grid: [grid[0] as usize, grid[1] as usize, grid[2] as usize],
        origin_m,
        cell_size_m,
        magnetization,
        cell_object_ids: &owners,
        target_object_id: object_id,
        plane,
        flip_normal: request.flip_normal,
        layer_index,
        roi_uv_bounds_m: roi,
        mesh_revision,
    })
    .map_err(map_support_error)?;

    verify_support_charge_consistency(&extracted)?;

    let summary = TextureSupportSummaryV2 {
        object_id: object_id.to_string(),
        plane: plane_to_schema(plane),
        slice_mode: request.slice_mode,
        slice_coordinate_m: Some(extracted.slice_coordinate_m),
        layer_index: layer_index.map(|i| i as u32),
        u_axis: extracted.u_axis,
        v_axis: extracted.v_axis,
        normal: extracted.normal,
        discretization: "fdm".to_string(),
        method_id: "fdm_four_corner_plaquette.v1".to_string(),
        origin_m: Some(origin_m),
        cell_size_m: Some([extracted.u_axis, extracted.v_axis].map(|axis| {
            axis.into_iter().zip(cell_size_m).map(|(a, d)| (a * d).abs()).sum()
        })),
        periodic_bounds_uv_m: None,
        periodic_axes,
        roi_bounds_m: request.roi_bounds_m,
    };
    Ok((extracted, summary))
}

pub fn extract_verified_fem_object_support(
    mesh: &FemMeshPayload,
    magnetization: &[[f64; 3]],
    object_id: &str,
    request: &TextureSupportRequestV2,
    mesh_revision: u64,
    expected_mesh_revision: Option<u64>,
    periodic_axes: [bool; 3],
) -> Result<(ExtractedTextureSupport, TextureSupportSummaryV2), ApiError> {
    let tet_elements = mesh.require_tet4_elements().map_err(|reason| {
        ApiError::unprocessable_with_code("unsupported_geometry", reason.to_string())
    })?;

    let mut element_owners: Vec<Option<&str>> = vec![None; tet_elements.len()];
    let mut matched = false;
    for part in &mesh.mesh_parts {
        if part.role == "magnetic_object" && part.object_id.as_deref() == Some(object_id) {
            let start = part.element_start as usize;
            let end = start
                .saturating_add(part.element_count as usize)
                .min(tet_elements.len());
            for slot in &mut element_owners[start..end] {
                *slot = Some(object_id);
                matched = true;
            }
        }
    }
    if !matched {
        for seg in &mesh.object_segments {
            if seg.object_id == object_id {
                let start = seg.element_start as usize;
                let end = start
                    .saturating_add(seg.element_count as usize)
                    .min(tet_elements.len());
                for slot in &mut element_owners[start..end] {
                    *slot = Some(object_id);
                    matched = true;
                }
            }
        }
    }
    if !matched && mesh.mesh_parts.is_empty() && mesh.object_segments.is_empty() {
        for (idx, slot) in element_owners.iter_mut().enumerate() {
            let marker = mesh.element_markers.get(idx).copied().unwrap_or(1);
            if marker != 0 {
                *slot = Some(object_id);
            }
        }
    }

    let bounds = if !mesh.nodes.is_empty() {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for n in &mesh.nodes {
            for a in 0..3 {
                lo[a] = lo[a].min(n[a]);
                hi[a] = hi[a].max(n[a]);
            }
        }
        Some([hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]])
    } else {
        None
    };
    let plane = resolve_oriented_plane(request.plane, bounds);
    let roi = request
        .roi_bounds_m
        .map(|b| (b.u_min_m, b.u_max_m, b.v_min_m, b.v_max_m));

    let extracted = extract_fem_tet4_p1_plane_cut_support(FemTet4SupportInput {
        discretization: FemCarrierDiscretization::Tet4P1,
        mesh_revision,
        expected_mesh_revision,
        nodes_world_m: &mesh.nodes,
        magnetization,
        elements: &tet_elements,
        element_object_ids: &element_owners,
        local_to_global_node_ids: None,
        target_object_id: object_id,
        plane,
        flip_normal: request.flip_normal,
        slice_coordinate_m: request.slice_coordinate_m,
        roi_uv_bounds_m: roi,
    })
    .map_err(map_support_error)?;

    verify_support_charge_consistency(&extracted)?;

    let summary = TextureSupportSummaryV2 {
        object_id: object_id.to_string(),
        plane: plane_to_schema(plane),
        slice_mode: request.slice_mode,
        slice_coordinate_m: Some(extracted.slice_coordinate_m),
        layer_index: None,
        u_axis: extracted.u_axis,
        v_axis: extracted.v_axis,
        normal: extracted.normal,
        discretization: "fem_tet4_p1".to_string(),
        method_id: "fem_tet4_p1_barycentric_plane_cut.v1".to_string(),
        origin_m: None,
        cell_size_m: None,
        periodic_bounds_uv_m: None,
        periodic_axes,
        roi_bounds_m: request.roi_bounds_m,
    };
    Ok((extracted, summary))
}
