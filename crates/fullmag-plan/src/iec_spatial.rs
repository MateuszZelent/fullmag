//! Sample the local Ru thickness on the same pair quadrature used at runtime.
use fullmag_ir::{
    FdmLayerPlanIR, IecSampleIR, IecTableIR, IecThicknessMapIR, MeshIR, ResolvedIecMapIR,
};
use sha2::{Digest, Sha256};

pub(super) enum Interface<'a> {
    Fdm {
        layers: [&'a FdmLayerPlanIR; 2],
        ids: [&'a [u32]; 2],
    },
    Fem {
        mesh: &'a MeshIR,
        minus: &'a [[u32; 3]],
        plus: &'a [[u32; 3]],
    },
}

// Same order as the native CPU/CUDA Dunavant operator, including mixed-J2 terms.
const A1: f64 = 0.8168475729804585;
const A2: f64 = 0.10810301816807023;
const B1: f64 = (1. - A1) * 0.5;
const B2: f64 = (1. - A2) * 0.5;
const BARYCENTRIC: [[f64; 3]; 6] = [
    [A1, B1, B1],
    [B1, A1, B1],
    [B1, B1, A1],
    [A2, B2, B2],
    [B2, A2, B2],
    [B2, B2, A2],
];

fn cell_bounds(layer: &FdmLayerPlanIR, id: u32) -> [[f64; 2]; 2] {
    let [nx, ny, _] = layer.native_grid;
    let ij = [id % nx, (id / nx) % ny];
    std::array::from_fn(|k| {
        let start = layer.native_origin[k] + f64::from(ij[k]) * layer.native_cell_size[k];
        [start, start + layer.native_cell_size[k]]
    })
}

pub(super) fn resolve_spatial(
    law: &IecTableIR,
    map: &IecThicknessMapIR,
    interface: Interface<'_>,
) -> Result<(ResolvedIecMapIR, Vec<IecSampleIR>), String> {
    // All map entries, including unused bins, were checked in validate_binding.
    let mut samples = Vec::new();
    let mut ranges = [[f64::INFINITY, f64::NEG_INFINITY]; 3];
    let mut hash = Sha256::new();
    let thickness = |xy| {
        map.thickness_at(xy)
            .ok_or_else(|| format!("Ru map does not cover the active interface at {xy:?} m"))
    };
    let mut sample = |xy| -> Result<(), String> {
        let d = thickness(xy)?;
        let s = law
            .sample(d)
            .ok_or_else(|| format!("local Ru thickness {d:e} m outside calibration"))?;
        for (r, v) in ranges.iter_mut().zip([d, s.j1_j_per_m2, s.j2_j_per_m2]) {
            r[0] = r[0].min(v);
            r[1] = r[1].max(v);
            hash.update(v.to_le_bytes());
        }
        samples.push(s);
        Ok(())
    };
    let sampling = match interface {
        Interface::Fdm { layers, ids } => {
            for (&lower, &upper) in ids[0].iter().zip(ids[1]) {
                let a = cell_bounds(layers[0], lower);
                let b = cell_bounds(layers[1], upper);
                let lo = std::array::from_fn(|k| a[k][0].max(b[k][0]));
                let hi = std::array::from_fn(|k| a[k][1].min(b[k][1]));
                // Cover the full overlap, including partial cells on nonmatching grids.
                thickness(lo)?;
                thickness(hi)?;
                sample(std::array::from_fn(|k| 0.5 * (lo[k] + hi[k])))?;
            }
            "fdm_overlap_center"
        }
        Interface::Fem { mesh, minus, plus } => {
            let node = |i: u32| {
                mesh.nodes
                    .get(i as usize)
                    .ok_or_else(|| format!("IEC facet node {i} is outside the FEM mesh"))
            };
            for (m, p) in minus.iter().zip(plus) {
                let mut tri = [[0.; 2]; 3];
                for a in 0..3 {
                    let (u, v) = (node(m[a])?, node(p[a])?);
                    // A certified swept prism can taper. The v3 pairing already
                    // orders the vertices. Use the same barycentric weights on
                    // both traces and sample at their midpoint, with the original
                    // mean-area weight. Require coverage of both entire faces.
                    thickness([u[0], u[1]])?;
                    thickness([v[0], v[1]])?;
                    tri[a] = std::array::from_fn(|k| (u[k] + v[k]) * 0.5);
                }
                for w in BARYCENTRIC {
                    sample(std::array::from_fn(|k| {
                        w[0] * tri[0][k] + w[1] * tri[1][k] + w[2] * tri[2][k]
                    }))?;
                }
            }
            "fem_dunavant6"
        }
    };
    if samples.is_empty() {
        return Err("empty Ru map interface".into());
    }
    let law_bytes = serde_json::to_vec(law).map_err(|e| e.to_string())?;
    let map_bytes = serde_json::to_vec(map).map_err(|e| e.to_string())?;
    let provenance = ResolvedIecMapIR {
        version: map.version.clone(),
        interpolation: map.interpolation.clone(),
        shape_yx: [map.values_m.len(), map.values_m[0].len()],
        series_id: law.series_id.clone(),
        stack: law.stack.clone(),
        source: law.source.clone(),
        conditions: law.conditions.clone(),
        temperature_k: law.temperature_k,
        law_sha256: format!("{:x}", Sha256::digest(law_bytes)),
        map_sha256: format!("{:x}", Sha256::digest(map_bytes)),
        samples_sha256: format!("{:x}", hash.finalize()),
        sampling: sampling.into(),
        sample_count: samples.len(),
        thickness_range_m: ranges[0],
        j1_range_j_per_m2: ranges[1],
        j2_range_j_per_m2: ranges[2],
    };
    Ok((provenance, samples))
}
