//! Quadratic tetrahedral geometry is independent of the order of the fields.

use crate::{
    FemCellTypeIR, FemConnectivityIR, FemFacetConnectivityIR, FemFacetRoleIR, FemFacetTypeIR,
    MeshIR, MeshPeriodicBoundaryPairIR, MeshPeriodicNodePairIR,
};
use serde::{Deserialize, Serialize};
use sha2::{digest::Output, Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

/// One reference-edge midpoint image per global Tet4 edge, including the air domain.
/// Endpoints are zero-based corner indices. Rows use strict lexicographic order.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct QuadraticGeometryIR {
    pub edges: Vec<[u32; 2]>,
    /// Physical Lagrange point positions in metres, indexed by the corresponding edge.
    pub points_m: Vec<[f64; 3]>,
}

fn edge(a: u32, b: u32) -> [u32; 2] {
    [a.min(b), a.max(b)]
}

fn face(a: u32, b: u32, c: u32) -> [u32; 3] {
    let mut vertices = [a, b, c];
    vertices.sort_unstable();
    vertices
}

impl QuadraticGeometryIR {
    /// Check the geometry carrier without assuming a material marker convention.
    /// The mesher and the native element transformation check local Jacobians.
    pub fn validate_for_topology(
        &self,
        nodes: &[[f64; 3]],
        cells: &FemConnectivityIR,
        facets: &FemFacetConnectivityIR,
        periodic_boundary_pairs: &[MeshPeriodicBoundaryPairIR],
        periodic_node_pairs: &[MeshPeriodicNodePairIR],
    ) -> Result<(), String> {
        if !periodic_boundary_pairs.is_empty()
            || !periodic_node_pairs.is_empty()
            || facets.roles.contains(&FemFacetRoleIR::PeriodicSeam)
        {
            return Err("quadratic_geometry does not support periodic topology".into());
        }
        if cells.is_empty()
            || cells.types.iter().any(|t| *t != FemCellTypeIR::Tet4)
            || facets.types.iter().any(|t| *t != FemFacetTypeIR::Tri3)
        {
            return Err("quadratic_geometry requires a nonempty Tet4 mesh with Tri3 facets".into());
        }
        if self.edges.len() != self.points_m.len() || self.edges.is_empty() {
            return Err("quadratic_geometry requires one point per edge".into());
        }
        if !nodes
            .iter()
            .chain(&self.points_m)
            .flatten()
            .all(|v| v.is_finite())
        {
            return Err("quadratic_geometry requires finite nodes and points_m".into());
        }
        let mut used = HashMap::with_capacity(self.edges.len());
        for (row, &[a, b]) in self.edges.iter().enumerate() {
            if a >= b || b as usize >= nodes.len() {
                return Err(format!(
                    "quadratic_geometry.edges[{row}] must have 0 <= a < b < node count"
                ));
            }
            if row > 0 && self.edges[row - 1] >= [a, b] {
                return Err(
                    "quadratic_geometry.edges must be unique and lexicographically sorted".into(),
                );
            }
            used.insert([a, b], false);
        }

        // Every marked surface triangle must be a face of a volume element.
        // Three independent edge lookups would also accept a spurious triangle.
        let mut missing_faces = HashSet::with_capacity(facets.len());
        for ordinal in 0..facets.len() {
            let Some(&[a, b, c]) = facets.item_nodes(ordinal) else {
                return Err(format!("quadratic_geometry: invalid Tri3 facet {ordinal}"));
            };
            if !missing_faces.insert(face(a, b, c)) {
                return Err(format!("quadratic_geometry: repeated Tri3 facet {ordinal}"));
            }
        }
        for ordinal in 0..cells.len() {
            let Some(&[a, b, c, d]) = cells.item_nodes(ordinal) else {
                return Err(format!("quadratic_geometry: invalid Tet4 cell {ordinal}"));
            };
            let vertices = [a, b, c, d];
            for (i, j) in MeshIR::TET4_EDGE_VERTICES {
                let key = edge(vertices[i], vertices[j]);
                let Some(seen) = used.get_mut(&key) else {
                    return Err(format!(
                        "quadratic_geometry: missing edge {key:?} of cell {ordinal}"
                    ));
                };
                *seen = true;
            }
            if !missing_faces.is_empty() {
                for key in [face(a, b, c), face(a, b, d), face(a, c, d), face(b, c, d)] {
                    missing_faces.remove(&key);
                }
            }
        }
        if !missing_faces.is_empty() {
            return Err("quadratic_geometry: a marked Tri3 facet is not a Tet4 face".into());
        }
        if used.values().any(|seen| !*seen) {
            return Err("quadratic_geometry contains an edge outside the Tet4 mesh".into());
        }
        Ok(())
    }

    /// Bind a linear SHA-256 digest to this complete geometry. Pass the raw
    /// 32 bytes before adding the caller's hex encoding or prefix. The v1
    /// format hashes the domain, parent digest, edge count and both row-major
    /// arrays in little-endian order, preserving each f64 bit pattern.
    pub fn topology_digest(&self, linear: Output<Sha256>) -> Output<Sha256> {
        let mut hasher = Sha256::new();
        hasher.update(b"fullmag.quadratic_geometry.v1\0");
        hasher.update(linear);
        hasher.update((self.edges.len() as u64).to_le_bytes());
        for endpoint in self.edges.iter().flatten() {
            hasher.update(endpoint.to_le_bytes());
        }
        for coordinate in self.points_m.iter().flatten() {
            hasher.update(coordinate.to_le_bytes());
        }
        hasher.finalize()
    }
}

impl MeshIR {
    pub fn validate_quadratic_geometry(&self) -> Result<(), String> {
        let Some(geometry) = &self.quadratic_geometry else {
            return Ok(());
        };
        geometry.validate_for_topology(
            &self.nodes,
            &self.cells,
            &self.facets,
            &self.periodic_boundary_pairs,
            &self.periodic_node_pairs,
        )
    }

    /// Shared-domain packing can split one vertex by owner, or weld two old
    /// vertices. Resolve by cell owner and require agreeing points after a weld.
    pub fn remap_quadratic_geometry(
        &self,
        remap_node: impl Fn(u32, u32) -> Result<u32, String>,
    ) -> Result<Option<QuadraticGeometryIR>, String> {
        let Some(geometry) = &self.quadratic_geometry else {
            return Ok(None);
        };
        self.validate_quadratic_geometry()?;
        let mut mapped = BTreeMap::new();
        for (ordinal, vertices) in self.require_tet4_elements()?.into_iter().enumerate() {
            let marker = self.element_markers[ordinal];
            let mut new = [0; 4];
            for (i, node) in vertices.iter().enumerate() {
                new[i] = remap_node(*node, marker)?;
            }
            for (i, j) in Self::TET4_EDGE_VERTICES {
                let old = edge(vertices[i], vertices[j]);
                let row = geometry
                    .edges
                    .binary_search(&old)
                    .map_err(|_| format!("quadratic_geometry: missing source edge {old:?}"))?;
                let key = edge(new[i], new[j]);
                let point = geometry.points_m[row];
                if key[0] == key[1] || mapped.insert(key, point).is_some_and(|p| p != point) {
                    return Err(format!("quadratic_geometry: inconsistent merged edge {key:?}"));
                }
            }
        }
        let (edges, points_m) = mapped.into_iter().unzip();
        Ok(Some(QuadraticGeometryIR { edges, points_m }))
    }

    /// Append disjoint meshes in vertex order. An affine tetrahedron embedded
    /// in a quadratic mesh keeps its exact affine map via straight midpoints.
    pub fn concatenated_quadratic_geometry<'a>(
        meshes: impl IntoIterator<Item = &'a MeshIR>,
    ) -> Result<Option<QuadraticGeometryIR>, String> {
        let meshes: Vec<_> = meshes.into_iter().collect();
        if meshes.iter().all(|mesh| mesh.quadratic_geometry.is_none()) {
            return Ok(None);
        }
        let mut edges = Vec::new();
        let mut points_m = Vec::new();
        let mut offset = 0u32;
        for mesh in meshes {
            let next = u32::try_from(mesh.nodes.len())
                .ok()
                .and_then(|n| offset.checked_add(n))
                .ok_or("quadratic_geometry: combined node count exceeds u32")?;
            if let Some(geometry) = &mesh.quadratic_geometry {
                mesh.validate_quadratic_geometry()?;
                edges.extend(geometry.edges.iter().map(|&[a, b]| [offset + a, offset + b]));
                points_m.extend_from_slice(&geometry.points_m);
            } else {
                if !mesh.periodic_node_pairs.is_empty()
                    || !mesh.periodic_boundary_pairs.is_empty()
                    || mesh.facets.roles.contains(&FemFacetRoleIR::PeriodicSeam)
                {
                    return Err("quadratic_geometry cannot append a periodic mesh".into());
                }
                let mut straight = std::collections::BTreeSet::new();
                for vertices in mesh.require_tet4_elements()? {
                    for (i, j) in Self::TET4_EDGE_VERTICES {
                        straight.insert(edge(vertices[i], vertices[j]));
                    }
                }
                for [a, b] in straight {
                    let pa = mesh.nodes.get(a as usize).ok_or("invalid linear Tet4 vertex")?;
                    let pb = mesh.nodes.get(b as usize).ok_or("invalid linear Tet4 vertex")?;
                    edges.push([offset + a, offset + b]);
                    points_m.push(std::array::from_fn(|i| 0.5 * pa[i] + 0.5 * pb[i]));
                }
            }
            offset = next;
        }
        Ok(Some(QuadraticGeometryIR { edges, points_m }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FemCellMeshPartIR;

    fn single_tet() -> MeshIR {
        let mut mesh = MeshIR::from_legacy_tet4(
            "curved".into(),
            vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            vec![[0, 1, 2, 3]],
            vec![1],
            vec![],
            vec![],
            vec![],
            vec![],
            Default::default(),
        );
        mesh.cells.mesh_parts = vec![FemCellMeshPartIR::Magnetic];
        mesh.quadratic_geometry = Some(QuadraticGeometryIR {
            edges: vec![[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
            points_m: vec![
                [0.625, 0., 0.],
                [0., 0.5, 0.],
                [0., 0., 0.5],
                [0.5, 0.5, 0.],
                [0.5, 0., 0.5],
                [0., 0.5, 0.5],
            ],
        });
        mesh
    }

    fn two_tets() -> MeshIR {
        let mut mesh = single_tet();
        mesh.nodes.push([0., 0., -1.]);
        mesh.set_tet4_cells(vec![[0, 1, 2, 3], [0, 2, 1, 4]]);
        mesh.element_markers.push(0);
        mesh.cells.mesh_parts = vec![FemCellMeshPartIR::Magnetic, FemCellMeshPartIR::TransitionAir];
        mesh.set_tri3_facets(vec![[2, 1, 0]]);
        mesh.facets.roles[0] = FemFacetRoleIR::MaterialInterface;
        mesh.boundary_markers = vec![7];
        let geometry = mesh.quadratic_geometry.as_mut().unwrap();
        for (index, node) in [(3, 0), (6, 1), (8, 2)] {
            geometry.edges.insert(index, [node, 4]);
            let p = mesh.nodes[node as usize];
            geometry.points_m.insert(index, [0.5 * p[0], 0.5 * p[1], -0.5]);
        }
        mesh
    }

    #[test]
    fn topology_hashes_match_python_and_preserve_linear_identity() {
        let mut mesh = single_tet();
        let geometry = mesh.quadratic_geometry.as_ref().unwrap();
        let digest = geometry.topology_digest(Default::default());
        assert_eq!(
            format!("{digest:x}"),
            "612607cd305ee8770c06c13c1c46657c76e4c323797b8179635a3773db74dfac"
        );
        let v2 = mesh.topology_fingerprint_v6();
        let v3 = mesh.mixed_topology_fingerprint_v3().unwrap();
        assert_eq!(
            v2,
            "sha256:8c6af2090430f3c1fdc88a5ee817b66c87419cc4e5336a5fb48390eae3723530"
        );
        assert_eq!(
            v3,
            "sha256:ab5cc56059c855452b09a59574d48088597a2130831ba4d3515663d9d3dda6d9"
        );

        mesh.quadratic_geometry.as_mut().unwrap().points_m[0][1] = -0.;
        assert_ne!(v2, mesh.topology_fingerprint_v6());
        assert_ne!(v3, mesh.mixed_topology_fingerprint_v3().unwrap());
        mesh.quadratic_geometry = None;
        let serialized = serde_json::to_value(&mesh).unwrap();
        assert!(serialized.get("quadratic_geometry").is_none());
        assert_eq!(
            mesh.topology_fingerprint_v6(),
            "sha256:2071f6b9a2bf468fc82296f34744b07475315a5f0d26c5b06e52b54064f474e2"
        );
        assert_eq!(
            mesh.mixed_topology_fingerprint_v3().unwrap(),
            "sha256:cc7cf9d56e279e324a62ea61b5c91ed5f17af213af5cc52fc3d5280a41073f80"
        );
    }

    #[test]
    fn material_and_air_share_edges_across_wire_and_reordering() {
        let mesh = two_tets();
        let bytes = serde_json::to_vec(&mesh).unwrap();
        let restored: MeshIR = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(mesh, restored);
        assert_eq!(mesh.p2_tet4_dof_count().unwrap(), 5 + 9);

        let remapped = mesh.remap_quadratic_geometry(|node, _| Ok(4 - node)).unwrap().unwrap();
        assert_eq!(remapped.edges.len(), 9);
        let row = remapped.edges.binary_search(&[3, 4]).unwrap();
        assert_eq!(remapped.points_m[row], [0.625, 0., 0.]);
        let split = mesh
            .remap_quadratic_geometry(|node, marker| Ok(node + 5 * marker))
            .unwrap()
            .unwrap();
        assert_eq!(split.edges.len(), 12);
        for key in [[0, 1], [5, 6]] {
            assert_eq!(split.points_m[split.edges.binary_search(&key).unwrap()], [0.625, 0., 0.]);
        }
        assert!(mesh.remap_quadratic_geometry(|node, _| Ok(node.min(3))).is_err());
    }

    #[test]
    fn concatenation_offsets_indices_and_keeps_affine_parts_straight() {
        let curved = single_tet();
        let mut linear = curved.clone();
        linear.quadratic_geometry = None;
        assert!(MeshIR::concatenated_quadratic_geometry([&linear, &linear]).unwrap().is_none());
        let joined = MeshIR::concatenated_quadratic_geometry([&linear, &curved]).unwrap().unwrap();
        assert_eq!(joined.edges.len(), 12);
        assert_eq!(joined.edges[6], [4, 5]);
        assert_eq!(joined.points_m[0], [0.5, 0., 0.]);
        assert_eq!(joined.points_m[6], [0.625, 0., 0.]);
    }

    #[test]
    fn bad_edge_carriers_reject_on_read_and_after_mesh_mutation() {
        let edits: [fn(&mut QuadraticGeometryIR); 8] = [
            |q| q.edges[0] = [1, 0],
            |q| q.edges[0] = [0, 0],
            |q| q.edges[1] = [0, 1],
            |q| q.edges.swap(1, 2),
            |q| q.edges[8] = [2, 5],
            |q| {
                q.points_m.pop();
            },
            |q| {
                q.edges.pop();
                q.points_m.pop();
            },
            |q| {
                q.edges.push([3, 4]);
                q.points_m.push([0.; 3]);
            },
        ];
        for edit in edits {
            let mut mesh = two_tets();
            edit(mesh.quadratic_geometry.as_mut().unwrap());
            assert!(mesh.validate().is_err());
            let serialized = serde_json::to_value(&mesh).unwrap();
            assert!(serde_json::from_value::<MeshIR>(serialized).is_err());
        }
        let mut mesh = two_tets();
        mesh.quadratic_geometry.as_mut().unwrap().points_m[2][1] = f64::INFINITY;
        assert!(mesh.validate().is_err());
        assert!(mesh.mixed_topology_fingerprint_v3().is_err());
    }

    #[test]
    fn periodic_mixed_and_spurious_facets_cannot_reuse_quadratic_geometry() {
        let mut mesh = two_tets();
        mesh.periodic_node_pairs.push(MeshPeriodicNodePairIR {
            pair_id: "x".into(),
            node_a: 0,
            node_b: 1,
        });
        assert!(mesh.validate_quadratic_geometry().is_err());
        mesh.periodic_node_pairs.clear();
        mesh.facets.roles[0] = FemFacetRoleIR::PeriodicSeam;
        assert!(mesh.validate_quadratic_geometry().is_err());
        mesh.set_tri3_facets(vec![[0, 1, 2], [2, 1, 0]]);
        assert!(mesh.validate_quadratic_geometry().is_err());
        mesh.set_tri3_facets(vec![[1, 3, 4]]);
        assert!(mesh.validate_quadratic_geometry().is_err());
        mesh.set_tri3_facets(vec![[0, 1, 2]]);
        mesh.cells.types[1] = FemCellTypeIR::Prism6;
        assert!(mesh.validate_quadratic_geometry().is_err());
    }
}
