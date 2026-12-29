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

fn update_ranges(ranges: &mut [[f64; 2]; 3], sample: IecSampleIR) {
    for (r, v) in
        ranges
            .iter_mut()
            .zip([sample.thickness_m, sample.j1_j_per_m2, sample.j2_j_per_m2])
    {
        r[0] = r[0].min(v);
        r[1] = r[1].max(v);
    }
}

fn push_sample(samples: &mut Vec<IecSampleIR>, hash: &mut Sha256, sample: IecSampleIR) {
    for v in [sample.thickness_m, sample.j1_j_per_m2, sample.j2_j_per_m2] {
        hash.update(v.to_le_bytes());
    }
    samples.push(sample);
}

fn sample_law(law: &IecTableIR, d: f64) -> Result<IecSampleIR, String> {
    law.sample(d)
        .ok_or_else(|| format!("local Ru thickness {d:e} m outside calibration"))
}

// Integrate the coefficients of each constant pixel over a rectangular overlap.
// The carrier thickness is the area-weighted mean, while J1/J2 are averaged
// after evaluating the law at each pixel thickness.
fn constant_overlap(
    law: &IecTableIR,
    map: &IecThicknessMapIR,
    lo: [f64; 2],
    hi: [f64; 2],
    ranges: &mut [[f64; 2]; 3],
) -> Result<(IecSampleIR, bool), String> {
    let axes = [&map.x_m, &map.y_m];
    let mut start = [0; 2];
    let mut end = [0; 2];
    let mut low = lo;
    let mut high = hi;
    for k in 0..2 {
        let axis = axes[k];
        low[k] = low[k].max(axis[0]);
        high[k] = high[k].min(*axis.last().unwrap());
        if high[k] <= low[k] {
            return Err("empty Ru map overlap".into());
        }
        start[k] = axis.partition_point(|v| *v <= low[k]).saturating_sub(1);
        end[k] = axis.partition_point(|v| *v < high[k]).min(axis.len() - 1);
    }
    let mut result = IecSampleIR {
        thickness_m: 0.,
        j1_j_per_m2: 0.,
        j2_j_per_m2: 0.,
    };
    let mut count = 0;
    let mut only = None;
    for j in start[1]..end[1] {
        for i in start[0]..end[0] {
            let dx = high[0].min(map.x_m[i + 1]) - low[0].max(map.x_m[i]);
            let dy = high[1].min(map.y_m[j + 1]) - low[1].max(map.y_m[j]);
            if dx <= 0. || dy <= 0. {
                continue;
            }
            let weight = (dx / (high[0] - low[0])) * (dy / (high[1] - low[1]));
            let s = sample_law(law, map.values_m[j][i])?;
            update_ranges(ranges, s);
            result.thickness_m += weight * s.thickness_m;
            result.j1_j_per_m2 += weight * s.j1_j_per_m2;
            result.j2_j_per_m2 += weight * s.j2_j_per_m2;
            count += 1;
            only = Some(s);
        }
    }
    match count {
        0 => Err("empty Ru map overlap".into()),
        1 => Ok((only.unwrap(), false)),
        _ if result.thickness_m.is_finite()
            && result.j1_j_per_m2.is_finite()
            && result.j2_j_per_m2.is_finite() =>
        {
            Ok((result, true))
        }
        _ => Err("nonfinite Ru map overlap average".into()),
    }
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
    let mut mixed_pixels = false;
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
                let s = if map.interpolation == "piecewise_constant" {
                    let (s, mixed) = constant_overlap(law, map, lo, hi, &mut ranges)?;
                    mixed_pixels |= mixed;
                    s
                } else {
                    let s = sample_law(
                        law,
                        thickness(std::array::from_fn(|k| 0.5 * (lo[k] + hi[k])))?,
                    )?;
                    update_ranges(&mut ranges, s);
                    s
                };
                push_sample(&mut samples, &mut hash, s);
            }
            if mixed_pixels {
                "fdm_overlap_area_weighted"
            } else {
                "fdm_overlap_center"
            }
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
                    // Use the same barycentric weights on both traces.
                    thickness([u[0], u[1]])?;
                    thickness([v[0], v[1]])?;
                    tri[a] = std::array::from_fn(|k| (u[k] + v[k]) * 0.5);
                }
                for w in BARYCENTRIC {
                    let d = thickness(std::array::from_fn(|k| {
                        w[0] * tri[0][k] + w[1] * tri[1][k] + w[2] * tri[2][k]
                    }))?;
                    let s = sample_law(law, d)?;
                    update_ranges(&mut ranges, s);
                    push_sample(&mut samples, &mut hash, s);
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
    let (j1_bounds, j2_bounds, clipped) = law.uncertainty_bounds(ranges[0]);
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
        thickness_uncertainty_m: law.thickness_uncertainty_m,
        j1_bounds_j_per_m2: j1_bounds,
        j2_bounds_j_per_m2: j2_bounds,
        clipped_at_domain_boundary: clipped,
    };
    Ok((provenance, samples))
}
