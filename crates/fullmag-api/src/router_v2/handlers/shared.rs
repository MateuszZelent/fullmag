use std::collections::{BTreeSet, HashMap};

use axum::body::{Body, Bytes};
use axum::http::header::{
    ACCEPT_RANGES, CACHE_CONTROL, CONTENT_RANGE, CONTENT_TYPE, ETAG, IF_NONE_MATCH, RANGE,
};
use axum::http::HeaderName;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::response::Response;
use serde::Serialize;

use fullmag_runner::{FemMeshPartPayload, FemMeshPayload};

pub(crate) struct FacetGlobalOrdinalIndex {
    indices: HashMap<u64, usize>,
}

impl FacetGlobalOrdinalIndex {
    pub(crate) fn new(facets: &fullmag_ir::FemFacetConnectivityIR) -> Self {
        Self {
            indices: facets
                .global_ordinals
                .iter()
                .copied()
                .enumerate()
                .map(|(index, global_ordinal)| (global_ordinal, index))
                .collect(),
        }
    }

    pub(crate) fn get(&self, global_ordinal: u64) -> Option<usize> {
        self.indices.get(&global_ordinal).copied()
    }
}

pub(crate) fn mesh_part_surface_faces(
    mesh: &FemMeshPayload,
    part: &FemMeshPartPayload,
    facet_index: &FacetGlobalOrdinalIndex,
) -> Option<Vec<Vec<u32>>> {
    mesh_part_surface_faces_with_indices(mesh, part, facet_index).map(|(_, faces)| faces)
}

pub(crate) fn mesh_part_surface_faces_with_indices(
    mesh: &FemMeshPayload,
    part: &FemMeshPartPayload,
    facet_index: &FacetGlobalOrdinalIndex,
) -> Option<(Vec<u32>, Vec<Vec<u32>>)> {
    let face_indices = if !part.facet_global_ordinals.is_empty() {
        let mut indices = Vec::with_capacity(part.facet_global_ordinals.len());
        for global_ordinal in &part.facet_global_ordinals {
            indices.push(facet_index.get(*global_ordinal)?);
        }
        indices
    } else if !part.boundary_face_indices.is_empty() {
        part.boundary_face_indices
            .iter()
            .map(|index| *index as usize)
            .collect()
    } else if part.boundary_face_count > 0 {
        let start = part.boundary_face_start as usize;
        let end = start.saturating_add(part.boundary_face_count as usize);
        (start..end).collect()
    } else {
        return None;
    };

    let resolved_indices = face_indices
        .iter()
        .copied()
        .map(u32::try_from)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let faces = face_indices
        .into_iter()
        .map(|index| mesh.facets.item_nodes(index).map(<[u32]>::to_vec))
        .collect::<Option<Vec<_>>>()?;
    Some((resolved_indices, faces))
}

pub(crate) fn mesh_part_surface_node_indices(
    mesh: &FemMeshPayload,
    part: &FemMeshPartPayload,
) -> Option<Vec<u32>> {
    let facet_index = FacetGlobalOrdinalIndex::new(&mesh.facets);
    let faces = mesh_part_surface_faces(mesh, part, &facet_index)?;
    Some(surface_node_indices_from_faces(&faces))
}

pub(crate) fn surface_node_indices_from_faces(faces: &[Vec<u32>]) -> Vec<u32> {
    let mut node_indices = BTreeSet::new();
    for face in faces {
        node_indices.extend(face.iter().copied());
    }
    node_indices.into_iter().collect()
}

pub(crate) fn stable_strong_etag(token: &str) -> String {
    format!("\"{}\"", token.replace('\\', "\\\\").replace('"', "\\\""))
}

pub(crate) fn insert_mesh_topology_hash_header(response: &mut Response, topology_hash: &str) {
    if let Ok(value) = HeaderValue::from_str(topology_hash) {
        response.headers_mut().insert(
            HeaderName::from_static("x-fullmag-mesh-topology-hash"),
            value,
        );
    }
}

pub(crate) fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
    let target = etag.strip_prefix("W/").unwrap_or(etag);
    headers
        .get(IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .map(|raw| {
            raw.split(',').map(str::trim).any(|candidate| {
                if candidate == "*" {
                    return true;
                }
                let normalized = candidate.strip_prefix("W/").unwrap_or(candidate);
                normalized == target
            })
        })
        .unwrap_or(false)
}

pub(crate) fn conditional_binary_response(
    headers: &HeaderMap,
    etag: &str,
    body: Vec<u8>,
) -> Response {
    conditional_binary_response_with_content_type(
        headers,
        etag,
        body,
        HeaderValue::from_static("application/octet-stream"),
    )
}

pub(crate) fn conditional_binary_response_with_content_type(
    headers: &HeaderMap,
    etag: &str,
    body: Vec<u8>,
    content_type: HeaderValue,
) -> Response {
    conditional_binary_bytes_response(headers, etag, Bytes::from(body), content_type)
}

fn conditional_binary_bytes_response(
    headers: &HeaderMap,
    etag: &str,
    body: Bytes,
    content_type: HeaderValue,
) -> Response {
    let mut response = if if_none_match_matches(headers, etag) {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        response
    } else if let Some(range_header) = headers.get(RANGE).and_then(|value| value.to_str().ok()) {
        match parse_single_byte_range(range_header, body.len()) {
            Some((start, end)) => {
                let mut response = Response::new(Body::from(body.slice(start..end + 1)));
                *response.status_mut() = StatusCode::PARTIAL_CONTENT;
                response.headers_mut().insert(CONTENT_TYPE, content_type);
                if let Ok(value) =
                    HeaderValue::from_str(&format!("bytes {start}-{end}/{}", body.len()))
                {
                    response.headers_mut().insert(CONTENT_RANGE, value);
                }
                response
            }
            None => {
                let mut response = Response::new(Body::empty());
                *response.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
                if let Ok(value) = HeaderValue::from_str(&format!("bytes */{}", body.len())) {
                    response.headers_mut().insert(CONTENT_RANGE, value);
                }
                response
            }
        }
    } else {
        let mut response = Response::new(Body::from(body));
        *response.status_mut() = StatusCode::OK;
        response.headers_mut().insert(CONTENT_TYPE, content_type);
        response
    };

    if let Ok(etag_value) = HeaderValue::from_str(etag) {
        response.headers_mut().insert(ETAG, etag_value);
    }
    response
        .headers_mut()
        .insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

// A pre-v3 client may have cached corner-only bytes for the same mesh revision.
// Key both validators and the byte cache by representation before the 304 path.
fn topology_representation_etag(etag: &str, quadratic: bool) -> std::borrow::Cow<'_, str> {
    if quadratic {
        std::borrow::Cow::Owned(format!("\"fmmt3:{}", etag.strip_prefix('"').unwrap_or(etag)))
    } else {
        std::borrow::Cow::Borrowed(etag)
    }
}

pub(crate) fn conditional_fem_topology_response(
    state: &crate::types::AppState,
    headers: &HeaderMap,
    etag: &str,
    mesh: &FemMeshPayload,
) -> Result<Response, String> {
    let representation = topology_representation_etag(etag, mesh.quadratic_geometry.is_some());
    let etag = representation.as_ref();
    let body = if if_none_match_matches(headers, etag) {
        Bytes::new()
    } else {
        let mut cache = state
            .quantity_data_plane
            .topology_cache
            .lock()
            .map_err(|_| "FMMT topology cache lock poisoned".to_string())?;
        Bytes::from_owner(cache.get_or_try_insert_with(etag, || {
            crate::field_store::serialize_fem_mesh_topology_binary_v2(mesh)
        })?)
    };
    let mut response = conditional_binary_bytes_response(
        headers,
        etag,
        body,
        HeaderValue::from_static("application/octet-stream"),
    );
    if mesh.quadratic_geometry.is_some() {
        if let Some(id) = mesh.generation_id.as_deref() {
            response.headers_mut().insert(
                "x-fullmag-domain-generation-id",
                HeaderValue::from_str(id).map_err(|_| "invalid topology generation".to_string())?,
            );
        }
    }
    Ok(response)
}

fn parse_single_byte_range(raw: &str, len: usize) -> Option<(usize, usize)> {
    if len == 0 {
        return None;
    }
    let value = raw.strip_prefix("bytes=")?.trim();
    if value.contains(',') {
        return None;
    }
    let (start_raw, end_raw) = value.split_once('-')?;
    if start_raw.is_empty() {
        let suffix_len = end_raw.parse::<usize>().ok()?;
        if suffix_len == 0 {
            return None;
        }
        let start = len.saturating_sub(suffix_len);
        return Some((start, len - 1));
    }
    let start = start_raw.parse::<usize>().ok()?;
    if start >= len {
        return None;
    }
    let end = if end_raw.is_empty() {
        len - 1
    } else {
        end_raw.parse::<usize>().ok()?.min(len - 1)
    };
    (start <= end).then_some((start, end))
}

/// Like [`conditional_json_response`], but builds the body only when the
/// client's `If-None-Match` does not already match `etag`.
pub(crate) fn conditional_json_response_with<T: Serialize>(
    headers: &HeaderMap,
    etag: &str,
    build: impl FnOnce() -> T,
) -> Response {
    if if_none_match_matches(headers, etag) {
        return conditional_json_response(headers, etag, &());
    }
    conditional_json_response(headers, etag, &build())
}

pub(crate) fn conditional_json_response<T: Serialize>(
    headers: &HeaderMap,
    etag: &str,
    body: &T,
) -> Response {
    let mut response = if if_none_match_matches(headers, etag) {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        response
    } else {
        axum::Json(body).into_response()
    };

    if let Ok(etag_value) = HeaderValue::from_str(etag) {
        response.headers_mut().insert(ETAG, etag_value);
    }
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

/// Conditional HTTP JSON response backed by already-serialized UTF-8 JSON bytes
/// (avoids re-serializing static/cached catalogs like `/v2/platform/dsl-schema`).
pub(crate) fn conditional_preencoded_json_response(
    headers: &HeaderMap,
    etag: &str,
    body: &'static [u8],
) -> Response {
    let mut response = if if_none_match_matches(headers, etag) {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        response
    } else {
        let mut response = Response::new(Body::from(Bytes::from_static(body)));
        *response.status_mut() = StatusCode::OK;
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        response
    };

    if let Ok(etag_value) = HeaderValue::from_str(etag) {
        response.headers_mut().insert(ETAG, etag_value);
    }
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topology_etag_preserves_v2_and_prevents_v3_from_accepting_a_stale_304() {
        let v2 = stable_strong_etag("mesh:body:7");
        let v3 = topology_representation_etag(&v2, true);
        assert_eq!(topology_representation_etag(&v2, false), v2.as_str());
        assert_eq!(v3, "\"fmmt3:mesh:body:7\"");
        let mut headers = HeaderMap::new();
        headers.insert(IF_NONE_MATCH, HeaderValue::from_str(&v2).unwrap());
        assert!(!if_none_match_matches(&headers, &v3));
        headers.insert(IF_NONE_MATCH, HeaderValue::from_str(&v3).unwrap());
        assert!(if_none_match_matches(&headers, &v3));
    }

    #[test]
    fn facet_global_ordinal_index_resolves_reordered_ids() {
        let facets = fullmag_ir::FemFacetConnectivityIR {
            types: vec![fullmag_ir::FemFacetTypeIR::Tri3; 3],
            roles: vec![fullmag_ir::FemFacetRoleIR::Exterior; 3],
            offsets: vec![0, 3, 6, 9],
            nodes: vec![0, 1, 2, 0, 2, 3, 1, 2, 3],
            global_ordinals: vec![900, 100, 700],
        };

        let index = FacetGlobalOrdinalIndex::new(&facets);

        assert_eq!(index.get(100), Some(1));
        assert_eq!(index.get(700), Some(2));
        assert_eq!(index.get(900), Some(0));
        assert_eq!(index.get(404), None);
    }
}
