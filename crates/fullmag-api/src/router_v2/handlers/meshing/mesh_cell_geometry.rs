//! Geometric summaries for legacy publications without stored mesh statistics.
//! Linear/straight cells use the decomposition from physics note 0105.
//! Curved Tet4 volumes use the cubic determinant integral from note 0100.
//! Edge statistics measure corner chords. These are not quality certificates.

use fullmag_ir::FemCellTypeIR;
use fullmag_runner::FemMeshPayload;

pub(super) struct CellGeometry {
    pub volume: f64,
    pub edges: [f64; 12],
    pub edge_count: usize,
}

impl CellGeometry {
    pub(super) fn aspect_ratio(&self) -> Option<f64> {
        let slice = &self.edges[..self.edge_count];
        let min_edge = slice.iter().copied().fold(f64::INFINITY, f64::min);
        let max_edge = slice.iter().copied().fold(0.0_f64, f64::max);
        if !min_edge.is_finite() || !max_edge.is_finite() || min_edge <= 0.0 {
            return None;
        }
        let ratio = max_edge / min_edge;
        ratio.is_finite().then_some(ratio)
    }

    pub(super) fn skewness(&self) -> Option<f64> {
        let slice = &self.edges[..self.edge_count];
        // Match quality.py and _mesh_per_element_edge_metrics, including
        // population standard deviation and the higher-is-better convention.
        let mean = slice.iter().sum::<f64>() / self.edge_count as f64;
        if !mean.is_finite() || mean <= 0.0 {
            return None;
        }
        let variance = slice.iter().map(|edge| (edge - mean).powi(2)).sum::<f64>()
            / self.edge_count as f64;
        let cv = variance.sqrt() / mean;
        cv.is_finite().then_some(1.0 / (1.0 + cv))
    }
}

pub(super) fn canonical_cell_tets(kind: FemCellTypeIR) -> &'static [[usize; 4]] {
    match kind {
        FemCellTypeIR::Tet4 => &[[0, 1, 2, 3]],
        FemCellTypeIR::Prism6 => &[[0, 1, 2, 3], [1, 2, 3, 4], [2, 3, 4, 5]],
        FemCellTypeIR::Pyramid5 => &[[0, 1, 2, 4], [0, 2, 3, 4]],
        FemCellTypeIR::Hex8 => &[
            [0, 1, 3, 4],
            [1, 2, 3, 6],
            [1, 3, 4, 6],
            [1, 4, 5, 6],
            [3, 4, 6, 7],
        ],
    }
}

pub(super) fn cell_geometry(mesh: &FemMeshPayload, ordinal: usize) -> Option<CellGeometry> {
    let kind = *mesh.cells.types.get(ordinal)?;
    let indices = mesh.cells.item_nodes(ordinal)?;
    if indices.len() != kind.arity() {
        return None;
    }
    let mut points = [[0.0; 3]; 8];
    for (slot, index) in indices.iter().enumerate() {
        points[slot] = *mesh.nodes.get(*index as usize)?;
        if points[slot].iter().any(|value| !value.is_finite()) {
            return None;
        }
    }
    let mut result = geometry(kind, &points[..indices.len()])?;
    if mesh.quadratic_geometry.is_some() {
        if kind != FemCellTypeIR::Tet4 {
            return None;
        }
        result.volume = tet_measure(mesh, indices.try_into().ok()?, points[..4].try_into().ok()?)?;
    }
    Some(result)
}

pub(super) fn tet_measure(
    mesh: &FemMeshPayload, ids: &[u32; 4], points: [[f64; 3]; 4],
) -> Option<f64> {
    use super::mesh::{cross, dot, sub, tet_volume};
    let Some(map) = &mesh.quadratic_geometry else {
        return Some(tet_volume(points).abs());
    };

    // Translating first avoids cancellation for cells far from the origin.
    let x = points.map(|p| sub(p, points[0]));
    let affine = dot(cross(x[1], x[2]), x[3]);
    let row_norm = |a| dot(a, a).sqrt();
    let eps = 128. * f64::EPSILON;
    let scale = row_norm(x[1]) * row_norm(x[2]) * row_norm(x[3]);
    if !affine.is_finite() || affine < f64::MIN_POSITIVE || affine <= eps * scale {
        return None;
    }
    // The local Jacobian is affine. Recover its three columns at the four
    // corners using the six Lagrange displacements from the edge midpoints.
    let mut offsets = [[[0.; 3]; 4]; 4];
    for (i, j) in fullmag_ir::MeshIR::TET4_EDGE_VERTICES {
        let edge = [ids[i].min(ids[j]), ids[i].max(ids[j])];
        let index = map.edges.binary_search(&edge).ok()?;
        let p = sub(*map.points_m.get(index)?, points[0]);
        let delta = std::array::from_fn(|k| 4. * p[k] - 2. * (x[i][k] + x[j][k]));
        offsets[i][j] = delta;
        offsets[j][i] = delta;
    }
    let jac: [[[f64; 3]; 3]; 4] = offsets.map(|offset| {
        std::array::from_fn(|a| std::array::from_fn(|k| {
            x[a + 1][k] + offset[a + 1][k] - offset[0][k]
        }))
    });
    let margin = eps * (0..3).map(|a| {
        jac.iter().map(|j| row_norm(j[a])).fold(0., f64::max)
    }).product::<f64>();
    if !margin.is_finite() {
        return None;
    }
    // Each of the 20 degree-three Bernstein functions integrates to 1/120.
    // Symmetrizing the column arguments gives the corresponding coefficient.
    let triple = |i: usize, j: usize, k: usize| dot(cross(jac[i][0], jac[j][1]), jac[k][2]);
    let mut sum = 0.;
    for i in 0..4 {
        for j in i..4 {
            for k in j..4 {
                let b = (triple(i, j, k) + triple(i, k, j)
                    + triple(j, i, k) + triple(j, k, i)
                    + triple(k, i, j) + triple(k, j, i)) / 6.;
                if !b.is_finite() || b <= margin {
                    return None;
                }
                sum += b;
            }
        }
    }
    let volume = sum / 120.;
    (volume.is_finite() && volume > 0.).then_some(volume)
}

fn geometry(kind: FemCellTypeIR, points: &[[f64; 3]]) -> Option<CellGeometry> {
    let tets = canonical_cell_tets(kind);
    let edge_pairs: &[[usize; 2]] = match kind {
        FemCellTypeIR::Tet4 => {
            &[[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]]
        }
        FemCellTypeIR::Prism6 => &[
            [0, 1],
            [1, 2],
            [2, 0],
            [3, 4],
            [4, 5],
            [5, 3],
            [0, 3],
            [1, 4],
            [2, 5],
        ],
        FemCellTypeIR::Pyramid5 => &[
            [0, 1],
            [1, 2],
            [2, 3],
            [3, 0],
            [0, 4],
            [1, 4],
            [2, 4],
            [3, 4],
        ],
        FemCellTypeIR::Hex8 => &[
            [0, 1],
            [1, 2],
            [2, 3],
            [3, 0],
            [4, 5],
            [5, 6],
            [6, 7],
            [7, 4],
            [0, 4],
            [1, 5],
            [2, 6],
            [3, 7],
        ],
    };
    let volume = tets
        .iter()
        .map(|tet| super::mesh::tet_volume(tet.map(|index| points[index])).abs())
        .sum::<f64>();
    let mut edges = [0.0; 12];
    for (slot, [a, b]) in edge_pairs.iter().enumerate() {
        edges[slot] = super::mesh::distance(points[*a], points[*b]);
    }
    if !volume.is_finite()
        || edges[..edge_pairs.len()]
            .iter()
            .any(|value| !value.is_finite())
    {
        return None;
    }
    Some(CellGeometry {
        volume,
        edges,
        edge_count: edge_pairs.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skewness_matches_python_edge_quality_for_a_right_tetrahedron() {
        let vertices = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let cell = geometry(FemCellTypeIR::Tet4, &vertices).unwrap();
        // Three unit edges and three diagonals, with equal multiplicity.
        let expected = 0.5 * (1.0 + std::f64::consts::FRAC_1_SQRT_2);
        assert!((cell.skewness().unwrap() - expected).abs() < 1e-14);
        assert!((cell.aspect_ratio().unwrap() - std::f64::consts::SQRT_2).abs() < 1e-14);
    }

    #[test]
    fn canonical_cells_preserve_volume_and_real_edges() {
        let cube = [
            [0., 0., 0.],
            [1., 0., 0.],
            [1., 1., 0.],
            [0., 1., 0.],
            [0., 0., 1.],
            [1., 0., 1.],
            [1., 1., 1.],
            [0., 1., 1.],
        ];
        let hex = geometry(FemCellTypeIR::Hex8, &cube).unwrap();
        assert!((hex.volume - 1.0).abs() < 1e-14);
        assert_eq!(hex.edge_count, 12);
        assert!(hex.edges.iter().all(|edge| *edge == 1.0));
        let mut prism = [[0.; 3]; 8];
        for (slot, index) in [0, 1, 3, 4, 5, 7].into_iter().enumerate() {
            prism[slot] = cube[index];
        }
        let prism = geometry(FemCellTypeIR::Prism6, &prism).unwrap();
        assert!((prism.volume - 0.5).abs() < 1e-14);
        assert_eq!(prism.edge_count, 9);
        let mut pyramid = cube;
        pyramid[4] = [0.5, 0.5, 1.0];
        let pyramid = geometry(FemCellTypeIR::Pyramid5, &pyramid).unwrap();
        assert!((pyramid.volume - 1.0 / 3.0).abs() < 1e-14);
        assert_eq!(pyramid.edge_count, 8);
    }
}
