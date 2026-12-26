//! Negotiated display samples. The immutable restart and RF coefficients
//! stay in MFEM order. The geometry table is a different index space.
use axum::http::{HeaderMap, HeaderValue};
use fullmag_runner::P2MagnetizationSpace;

use crate::error::ApiError;

pub(crate) const SCOPE: &str = "bernstein_p2_midpoints_v1";
const PREFERENCE: &str = "fullmag-p2-midpoints-v1";

pub(crate) fn requested(headers: &HeaderMap) -> bool {
    headers.get_all("prefer").iter().any(|header| {
        header.to_str().is_ok_and(|value| {
            value.split(',').any(|token| token.trim().eq_ignore_ascii_case(PREFERENCE))
        })
    })
}

pub(crate) fn vary(headers: &mut HeaderMap, applied: bool) {
    headers.append("vary", HeaderValue::from_static("Prefer"));
    if applied {
        headers.insert("preference-applied", HeaderValue::from_static(PREFERENCE));
    }
}

pub(crate) struct Trace {
    pub indices: Vec<u32>,
    pub values: Vec<f64>,
    pub map_sha256: String,
}

fn invalid(reason: &str) -> ApiError {
    ApiError::conflict(format!("bernstein_p2_playback_invalid: {reason}"))
}

pub(crate) fn verified_space(
    mesh: &fullmag_ir::MeshIR,
    expected_hash: &str,
    full_count: u64,
) -> Result<P2MagnetizationSpace, ApiError> {
    let space = fullmag_runner::p2_magnetization_space(mesh)
        .map_err(|error| invalid(&format!("cannot reconstruct MFEM order: {}", error.message)))?;
    check_space(&space, expected_hash, full_count)?;
    Ok(space)
}

fn check_space(
    space: &P2MagnetizationSpace,
    expected_hash: &str,
    full_count: u64,
) -> Result<(), ApiError> {
    if space.map_sha256 != expected_hash
        || space.active.len() as u64 != full_count
        || full_count > u32::MAX as u64
        || space.vertex_count.checked_add(space.edge_vertices.len()) != Some(space.active.len())
    {
        return Err(invalid("MFEM edge digest or coefficient count differs from the saved domain"));
    }
    Ok(())
}

/// 'rows' is in native order. For RF, the active subset is authenticated
/// by the immutable input descriptor and its binary index member. It may
/// omit conductor cells with a positive material marker.
pub(crate) fn sample_trace<const N: usize>(
    space: &P2MagnetizationSpace,
    edges: &[[u32; 2]],
    rows: impl ExactSizeIterator<Item = usize>,
    read: impl Fn(usize) -> [f64; N],
) -> Result<Trace, ApiError> {
    let v = space.vertex_count;
    let count = rows.len();
    if edges.len() != space.edge_vertices.len() || count == 0 || count > space.active.len() {
        return Err(invalid("canonical edge or sample count mismatch"));
    }
    let mut ids = Vec::with_capacity(count);
    let mut values = Vec::with_capacity(
        count.checked_mul(N).ok_or_else(|| invalid("value count overflow"))?,
    );
    // No dense XYZ(C) buffers for the airbox. One ordinal per edge maps
    // canonical order to a row in the compact input.
    let mut canonical = vec![usize::MAX; edges.len()];
    let mut previous = None;
    for (row, dof) in rows.enumerate() {
        if space.active.get(dof) != Some(&true)
            || previous.is_some_and(|prior| prior >= dof)
        {
            return Err(invalid("unsupported or unordered coefficient"));
        }
        previous = Some(dof);
        if dof < v {
            let value = read(row);
            if value.iter().any(|x| !x.is_finite()) {
                return Err(invalid("non-finite vertex"));
            }
            ids.push(dof as u32);
            values.extend_from_slice(&value);
        } else {
            let pair = space.edge_vertices[dof - v];
            let edge = edges.binary_search(&pair)
                .map_err(|_| invalid("MFEM pair missing from FMMT geometry"))?;
            if canonical[edge] != usize::MAX {
                return Err(invalid("duplicate edge"));
            }
            canonical[edge] = row;
        }
    }
    let vertices = ids.len();
    if vertices == 0 || vertices == count {
        return Err(invalid("incomplete vertex/edge support"));
    }
    for (edge, slot) in canonical.into_iter().enumerate() {
        if slot == usize::MAX {
            continue;
        }
        let [a, b] = edges[edge];
        let offset = |id| ids[..vertices].binary_search(&id)
            .map(|row| row * N).map_err(|_| invalid("missing active endpoint"));
        let i = offset(a)?;
        let j = offset(b)?;
        let coefficient = read(slot);
        for k in 0..N {
            let value = 0.25 * values[i + k] + 0.5 * coefficient[k]
                + 0.25 * values[j + k];
            if !value.is_finite() {
                return Err(invalid("non-finite midpoint"));
            }
            values.push(value);
        }
        ids.push((v + edge) as u32);
    }
    Ok(Trace { indices: ids, values, map_sha256: space.map_sha256.clone() })
}

pub(crate) fn state_trace(
    mesh: &fullmag_ir::MeshIR,
    layout: &serde_json::Value,
    coefficients: &[[f64; 3]],
) -> Result<Trace, ApiError> {
    let geometry = mesh.quadratic_geometry.as_ref()
        .ok_or_else(|| invalid("quadratic geometry required"))?;
    let hash = layout.pointer("/p2_magnetization/map_sha256").and_then(|v| v.as_str())
        .ok_or_else(|| invalid("missing saved MFEM digest"))?;
    let space = verified_space(mesh, hash, coefficients.len() as u64)?;
    if layout.get("p2_magnetization") != Some(&space.layout_metadata()) {
        return Err(invalid("saved coefficient layout or magnetic support differs from the mesh"));
    }
    space.validate_state(coefficients).map_err(|error| invalid(&error.message))?;
    let ids = space.active.iter().enumerate()
        .filter_map(|(i, active)| active.then_some(i)).collect::<Vec<_>>();
    sample_trace(&space, &geometry.edges, ids.iter().copied(), |row| coefficients[ids[row]])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> P2MagnetizationSpace {
        // MFEM compact edges 12, 01, 02. The inactive 02 lies between two
        // active vertices but must have no fabricated field sample.
        P2MagnetizationSpace {
            vertex_count: 3,
            edge_dofs: Vec::new(),
            edge_vertices: vec![[1, 2], [0, 1], [0, 2]],
            coordinates: Vec::new(),
            active: vec![true, true, true, true, true, false],
            map_sha256: format!("sha256:{}", "a".repeat(64)),
        }
    }

    const EDGES: [[u32; 2]; 3] = [[0, 1], [0, 2], [1, 2]];

    #[test]
    fn bernstein_trace_keeps_native_order_separate_from_geometry_and_support() {
        let map = fixture();
        let data = [[0.; 3], [0.; 3], [0.; 3], [2., 0., 0.], [0., 2., 0.]];
        let sampled = sample_trace(&map, &EDGES, 0..data.len(), |i| data[i]).unwrap();
        assert_eq!(sampled.indices, [0, 1, 2, 3, 5]);
        assert_eq!(&sampled.values[9..], &[0., 1., 0., 1., 0., 0.]);
        let unit = [[1., 0., 0.], [1., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let sampled = sample_trace(&map, &EDGES, 0..unit.len(), |i| unit[i]).unwrap();
        assert_eq!(&sampled.values[12..], &[0.5, 0.5, 0.]);
        assert_eq!(unit[3], [0., 1., 0.]);
    }

    #[test]
    fn bernstein_trace_rejects_wrong_digest_or_incomplete_support() {
        let map = fixture();
        assert!(check_space(&map, &map.map_sha256, 6).is_ok());
        assert!(check_space(&map, "different", 6).is_err());
        assert!(check_space(&map, &map.map_sha256, 5).is_err());
        for rows in [[0, 1, 3], [0, 1, 5], [0, 0, 4], [1, 0, 4]] {
            assert!(sample_trace(&map, &EDGES, rows.into_iter(), |_| [1.]).is_err());
        }
    }

    #[cfg(feature = "fem-native")]
    #[test]
    fn bernstein_trace_reads_real_mfem_layout_and_preserves_the_restart() {
        let mut mesh = fullmag_ir::MeshIR::from_legacy_tet4(
            "saved".into(),
            vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0., 0., -1.]],
            vec![[0, 1, 2, 3], [0, 2, 1, 4]],
            vec![1, 0],
            vec![], vec![], vec![], vec![], Default::default(),
        );
        let edges = vec![
            [0, 1], [0, 2], [0, 3], [0, 4], [1, 2], [1, 3], [1, 4], [2, 3], [2, 4],
        ];
        let mut points_m: Vec<[f64; 3]> = edges.iter().map(|&[a, b]| {
            std::array::from_fn(|j| 0.5 * (mesh.nodes[a as usize][j] + mesh.nodes[b as usize][j]))
        }).collect();
        points_m[0][1] = -0.05;
        mesh.quadratic_geometry = Some(fullmag_ir::QuadraticGeometryIR { edges, points_m });
        let mut layout = fullmag_runner::p2_magnetization_layout(&mesh, &None, 1.).unwrap();
        let space = fullmag_runner::p2_magnetization_space(&mesh).unwrap();
        let mut input = space.expand_initial(&[[1., 0., 0.]; 5]).unwrap();
        let edge = space.edge_vertices.iter().position(|&pair| pair == [0, 1]).unwrap();
        input[5 + edge] = [0., 1., 0.];
        let saved = input.clone();
        let sampled = state_trace(&mesh, &layout, &input).unwrap();
        assert_eq!(sampled.indices, [0, 1, 2, 3, 5, 6, 7, 9, 10, 12]);
        assert_eq!(&sampled.values[12..15], &[0.5, 0.5, 0.]);
        assert_eq!(saved, input);
        layout["p2_magnetization"]["map_sha256"] = serde_json::json!("wrong");
        assert!(state_trace(&mesh, &layout, &input).is_err());
    }

    #[test]
    fn bernstein_trace_requires_negotiation_and_preserves_existing_vary() {
        let mut headers = HeaderMap::new();
        assert!(!requested(&headers));
        headers.insert("prefer", HeaderValue::from_static("other, fullmag-p2-midpoints-v1"));
        assert!(requested(&headers));
        headers.insert("vary", HeaderValue::from_static("Origin"));
        vary(&mut headers, true);
        assert_eq!(headers.get_all("vary").iter().count(), 2);
        assert_eq!(headers["preference-applied"], PREFERENCE);
    }
}
