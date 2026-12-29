//! Full-domain H1(P2) coefficient ordering used by both relaxation and driven RF.
use crate::types::RunError;
use fullmag_ir::MeshIR;
use sha2::{Digest, Sha256};

#[derive(Debug)]
pub struct P2MagnetizationSpace {
    pub vertex_count: usize,
    /// MFEM global indices in the order 01, 02, 03, 12, 13, 23 per Tet4.
    pub edge_dofs: Vec<[u32; 6]>,
    /// Sorted endpoint pairs indexed by global DOF minus vertex_count.
    pub edge_vertices: Vec<[u32; 2]>,
    /// Support locations only. A Bernstein edge coefficient is not a point sample.
    pub coordinates: Vec<[f64; 3]>,
    pub active: Vec<bool>,
    pub map_sha256: String,
}

fn invalid(message: impl Into<String>) -> RunError {
    RunError { message: message.into() }
}

pub fn p2_magnetization_space(mesh: &MeshIR) -> Result<P2MagnetizationSpace, RunError> {
    let (edge_dofs, count) = super::compute_p2_tet4_edge_dofs(mesh)?;
    P2MagnetizationSpace::from_dofs(mesh, edge_dofs, count)
}

impl P2MagnetizationSpace {
    fn from_dofs(mesh: &MeshIR, edge_dofs: Vec<[u32; 6]>, count: usize) -> Result<Self, RunError> {
        let vertex_count = mesh.nodes.len();
        mesh.validate_quadratic_geometry().map_err(invalid)?;
        if count != mesh.p2_tet4_dof_count().map_err(invalid)?
            || edge_dofs.len() != mesh.cell_count()
            || mesh.element_markers.len() != mesh.cell_count()
        {
            return Err(invalid("P2 MFEM map does not match the canonical Tet4 mesh"));
        }
        let mut edge_vertices = vec![[u32::MAX; 2]; count - vertex_count];
        let mut active = vec![false; count];
        for ((tet, &marker), dofs) in mesh.require_tet4_elements().map_err(invalid)?
            .iter().zip(&mesh.element_markers).zip(&edge_dofs)
        {
            for &v in tet {
                active[v as usize] |= marker != 0;
            }
            for ((i, j), &dof) in MeshIR::TET4_EDGE_VERTICES.into_iter().zip(dofs) {
                let slot = (dof as usize).checked_sub(vertex_count)
                    .and_then(|e| edge_vertices.get_mut(e))
                    .ok_or_else(|| invalid("P2 MFEM edge index outside V..V+E"))?;
                let pair = [tet[i].min(tet[j]), tet[i].max(tet[j])];
                if *slot != [u32::MAX; 2] && *slot != pair {
                    return Err(invalid("P2 MFEM map aliases distinct edges"));
                }
                *slot = pair;
                active[dof as usize] |= marker != 0;
            }
        }
        if !active.iter().any(|&a| a) {
            return Err(invalid("P2 magnetization requires a positive magnetic cell marker"));
        }
        let mut coordinates = Vec::with_capacity(count);
        coordinates.extend_from_slice(&mesh.nodes);
        let mut hash = Sha256::new();
        for &[a, b] in &edge_vertices {
            if a == u32::MAX {
                return Err(invalid("P2 MFEM map omits an edge DOF"));
            }
            hash.update(a.to_le_bytes());
            hash.update(b.to_le_bytes());
            let point = if let Some(geometry) = &mesh.quadratic_geometry {
                // Global MFEM edge numbering need not follow canonical pair order.
                let row = geometry.edges.binary_search(&[a, b])
                    .map_err(|_| invalid("P2 support position is missing from quadratic geometry"))?;
                geometry.points_m[row]
            } else {
                std::array::from_fn(|j| {
                    0.5 * (mesh.nodes[a as usize][j] + mesh.nodes[b as usize][j])
                })
            };
            coordinates.push(point);
        }
        Ok(Self {
            vertex_count,
            edge_dofs,
            edge_vertices,
            coordinates,
            active,
            map_sha256: format!("sha256:{:x}", hash.finalize()),
        })
    }

    pub fn layout_metadata(&self) -> serde_json::Value {
        serde_json::json!({
            "schema_version": "fullmag.fem.bernstein-magnetization.v1",
            "basis": "bernstein",
            "order": 2,
            "vertex_count": self.vertex_count,
            "edge_count": self.edge_vertices.len(),
            "ordering": "vertices_then_mfem_edges",
            "map_sha256": self.map_sha256,
            "active_node_mask": self.active,
        })
    }

    /// The MFEM map and support are shared. Edge values in this descriptor
    /// are samples at mapped nodal midpoints, not Bernstein control vectors.
    pub fn lagrange_layout_metadata(&self) -> serde_json::Value {
        let mut layout = self.layout_metadata();
        layout["schema_version"] = "fullmag.fem.lagrange-magnetization.v1".into();
        layout["basis"] = "lagrange".into();
        layout["p2_formulation"] = fullmag_ir::FemP2FormulationIR::LagrangeConsistent.as_str().into();
        layout
    }

    /// Full equilibrium or restart states must already carry every coefficient.
    pub fn validate_state(&self, values: &[[f64; 3]]) -> Result<(), RunError> {
        if values.len() != self.active.len() {
            return Err(invalid(format!(
                "P2 requires {} coefficients (V+E), got {}", self.active.len(), values.len()
            )));
        }
        for (i, (&value, &active)) in values.iter().zip(&self.active).enumerate() {
            let norm2 = value.iter().map(|x| x * x).sum::<f64>();
            if !norm2.is_finite() || (active && (norm2.sqrt() - 1.0).abs() > 1.0e-8)
                || (!active && value != [0.0; 3])
            {
                return Err(invalid(format!(
                    "invalid P2 coefficient {i}: expected a unit vector on magnetic DOFs and zero in air"
                )));
            }
        }
        Ok(())
    }

    /// Only a fresh static solve may initialize edge directions from vertices.
    /// A complete state is never re-interpolated or normalized on handoff.
    pub fn expand_initial(&self, values: &[[f64; 3]]) -> Result<Vec<[f64; 3]>, RunError> {
        if values.len() != self.vertex_count {
            self.validate_state(values)?;
            return Ok(values.to_vec());
        }
        let mut state = vec![[0.0; 3]; self.active.len()];
        for (i, &active) in self.active.iter().enumerate() {
            if !active {
                continue;
            }
            let direction = if i < self.vertex_count {
                values[i]
            } else {
                let [a, b] = self.edge_vertices[i - self.vertex_count];
                std::array::from_fn(|j| state[a as usize][j] + state[b as usize][j])
            };
            let norm = direction.iter().map(|x| x * x).sum::<f64>().sqrt();
            if !norm.is_finite() || norm <= 1.0e-12 {
                return Err(invalid(format!("undefined initial P2 direction for DOF {i}")));
            }
            state[i] = direction.map(|x| x / norm);
        }
        self.validate_state(&state)?;
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh() -> MeshIR {
        MeshIR::from_legacy_tet4(
            "shared-face".into(),
            vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0., 0., -1.]],
            vec![[0, 1, 2, 3], [0, 2, 1, 4]],
            vec![1, 0],
            vec![], vec![], vec![], vec![], Default::default(),
        )
    }

    #[test]
    fn p2_descriptors_distinguish_the_basis_even_on_an_identical_mfem_map() {
        let dofs = vec![[5, 6, 7, 8, 9, 10], [6, 5, 11, 8, 12, 13]];
        let space = P2MagnetizationSpace::from_dofs(&mesh(), dofs, 14).unwrap();
        let legacy = space.layout_metadata();
        let nodal = space.lagrange_layout_metadata();
        assert_eq!(legacy["basis"], "bernstein");
        assert!(legacy.get("p2_formulation").is_none());
        assert_eq!(nodal["schema_version"], "fullmag.fem.lagrange-magnetization.v1");
        assert_eq!(nodal["basis"], "lagrange");
        assert_eq!(nodal["p2_formulation"], "lagrange_consistent");
        for key in ["map_sha256", "vertex_count", "edge_count", "ordering", "active_node_mask"] {
            assert_eq!(legacy[key], nodal[key]);
        }
    }

    #[test]
    fn p2_support_positions_follow_global_geometry() {
        let mut mesh = mesh();
        let dofs = vec![[5, 6, 7, 8, 9, 10], [6, 5, 11, 8, 12, 13]];
        let edges = vec![
            [0, 1], [0, 2], [0, 3], [0, 4], [1, 2], [1, 3], [1, 4], [2, 3], [2, 4],
        ];
        let mut points_m: Vec<_> = edges.iter().map(|&[a, b]| {
            std::array::from_fn(|j| 0.5 * (mesh.nodes[a as usize][j] + mesh.nodes[b as usize][j]))
        }).collect();
        points_m[4] = [0.7, 0.5, 0.];
        points_m[3] = [0., 0., -0.45];
        mesh.quadratic_geometry = Some(fullmag_ir::QuadraticGeometryIR { edges, points_m });
        let space = P2MagnetizationSpace::from_dofs(&mesh, dofs.clone(), 14).unwrap();
        assert_eq!(space.coordinates[8], [0.7, 0.5, 0.]);
        assert_eq!(space.coordinates[11], [0., 0., -0.45]);
        assert!(space.active[8] && !space.active[11]);
        let mut state = space.expand_initial(&[[1., 0., 0.]; 5]).unwrap();
        state[8] = [0., 1., 0.];
        assert_eq!(space.expand_initial(&state).unwrap(), state);
        let fingerprint = mesh.topology_fingerprint_v6();
        mesh.quadratic_geometry.as_mut().unwrap().points_m[4][0] = 0.65;
        let moved = P2MagnetizationSpace::from_dofs(&mesh, dofs.clone(), 14).unwrap();
        assert_eq!(moved.map_sha256, space.map_sha256);
        assert_ne!(mesh.topology_fingerprint_v6(), fingerprint);
        assert_ne!(moved.coordinates[8], space.coordinates[8]);
        mesh.quadratic_geometry.as_mut().unwrap().points_m.pop();
        assert!(P2MagnetizationSpace::from_dofs(&mesh, dofs, 14).is_err());
    }

    #[test]
    fn p2_magnetization_preserves_shared_edges_and_inactive_air() {
        let dofs = vec![[5, 6, 7, 8, 9, 10], [6, 5, 11, 8, 12, 13]];
        let space = P2MagnetizationSpace::from_dofs(&mesh(), dofs.clone(), 14).unwrap();
        assert_eq!(space.active.iter().filter(|&&b| b).count(), 10);
        assert_eq!(space.edge_vertices[3], [1, 2]);
        assert_eq!(space.coordinates[8], [0.5, 0.5, 0.]);
        let vertices = vec![[1., 0., 0.]; 5];
        assert!(space.validate_state(&vertices).is_err());
        let mut state = space.expand_initial(&vertices).unwrap();
        assert_eq!(state[4], [0.; 3]);
        assert_eq!(state[13], [0.; 3]);
        assert_eq!(state[8], vertices[0]);
        state[8] = [0., 1., 0.];
        assert_eq!(space.expand_initial(&state).unwrap(), state);
        state[11] = [1., 0., 0.];
        assert!(space.validate_state(&state).is_err());
        state[11] = [0.; 3];
        state[9] = [0.; 3];
        assert!(space.validate_state(&state).is_err());
        state[9] = [f64::NAN; 3];
        assert!(space.validate_state(&state).is_err());
        assert!(P2MagnetizationSpace::from_dofs(&mesh(), dofs.clone(), 15).is_err());
        let mut aliased = dofs;
        aliased[1][2] = 9;
        assert!(P2MagnetizationSpace::from_dofs(&mesh(), aliased, 14).is_err());
    }
}
