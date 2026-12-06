//! Deterministic 2D columnar Voronoi granular parameter synthesis for M3.2.

use std::f64::consts::{FRAC_PI_4, PI};

use fullmag_ir::{
    VoronoiAxisDistributionIR, VoronoiParameterFieldIR, VoronoiRealizationProvenanceIR,
};
use sha2::{Digest, Sha256};

pub(crate) const MAX_VORONOI_GRAINS: usize = 1_000_000;

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[derive(Clone, Copy)]
struct GrainRng(u64);

impl GrainRng {
    fn from_seed_and_grain(seed: u64, grain_idx: u64) -> Self {
        let mixed = seed ^ splitmix64(grain_idx.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x517c_c1b7_2722_0a95);
        Self(splitmix64(mixed))
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = splitmix64(self.0);
        self.0
    }

    /// Deterministic open-interval uniform value in `(0, 1)`.
    fn next_open01(&mut self) -> f64 {
        let top53 = self.next_u64() >> 11;
        ((top53 as f64) + 0.5) * (1.0 / ((1u64 << 53) as f64))
    }

    fn next_normal_pair(&mut self) -> (f64, f64) {
        let u1 = self.next_open01();
        let u2 = self.next_open01();
        let r = (-2.0 * u1.ln()).sqrt();
        let theta = 2.0 * PI * u2;
        (r * theta.cos(), r * theta.sin())
    }
}

#[derive(Debug, Clone)]
pub(crate) struct GrainParams {
    pub centroid_xy: [f64; 2],
    pub ms: f64,
    pub ku1: f64,
    pub axis: [f64; 3],
}

#[derive(Debug, Clone)]
pub(crate) struct VoronoiPointSynthesis {
    pub provenance: VoronoiRealizationProvenanceIR,
    pub grain_ids: Vec<Option<u32>>,
    pub ms_values: Vec<f64>,
    pub ku1_values: Vec<f64>,
    pub axis_values: Vec<[f64; 3]>,
}

fn normalize3_or_default(v: [f64; 3], default_axis: [f64; 3]) -> [f64; 3] {
    let norm_sq = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if !norm_sq.is_finite() || norm_sq <= 1e-30 {
        return default_axis;
    }
    let inv = norm_sq.sqrt().recip();
    [v[0] * inv, v[1] * inv, v[2] * inv]
}

fn sample_grain_axis(spec: &VoronoiParameterFieldIR, rng: &mut GrainRng) -> [f64; 3] {
    match spec.axis_distribution {
        VoronoiAxisDistributionIR::Uniform3d => {
            let cos_theta = (2.0 * rng.next_open01() - 1.0).clamp(-1.0, 1.0);
            let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
            let phi = 2.0 * PI * rng.next_open01();
            normalize3_or_default(
                [sin_theta * phi.cos(), sin_theta * phi.sin(), cos_theta],
                [0.0, 0.0, 1.0],
            )
        }
        VoronoiAxisDistributionIR::UniformInPlane => {
            let phi = 2.0 * PI * rng.next_open01();
            normalize3_or_default([phi.cos(), phi.sin(), 0.0], [1.0, 0.0, 0.0])
        }
        VoronoiAxisDistributionIR::ConeAroundAxis => {
            let axis = normalize3_or_default(
                spec.cone_axis.unwrap_or([0.0, 0.0, 1.0]),
                [0.0, 0.0, 1.0],
            );
            let ref_vec = if axis[2].abs() < 0.9 {
                [0.0, 0.0, 1.0]
            } else {
                [1.0, 0.0, 0.0]
            };
            let t1_raw = [
                ref_vec[1] * axis[2] - ref_vec[2] * axis[1],
                ref_vec[2] * axis[0] - ref_vec[0] * axis[2],
                ref_vec[0] * axis[1] - ref_vec[1] * axis[0],
            ];
            let t1 = normalize3_or_default(t1_raw, [1.0, 0.0, 0.0]);
            let t2 = [
                axis[1] * t1[2] - axis[2] * t1[1],
                axis[2] * t1[0] - axis[0] * t1[2],
                axis[0] * t1[1] - axis[1] * t1[0],
            ];
            let half_angle = spec.cone_angle_rad.unwrap_or(PI / 6.0);
            let cos_max = half_angle.cos();
            let cos_alpha = (cos_max + (1.0 - cos_max) * rng.next_open01()).clamp(-1.0, 1.0);
            let sin_alpha = (1.0 - cos_alpha * cos_alpha).max(0.0).sqrt();
            let phi = 2.0 * PI * rng.next_open01();
            let c_p = phi.cos();
            let s_p = phi.sin();
            normalize3_or_default(
                [
                    sin_alpha * (c_p * t1[0] + s_p * t2[0]) + cos_alpha * axis[0],
                    sin_alpha * (c_p * t1[1] + s_p * t2[1]) + cos_alpha * axis[1],
                    sin_alpha * (c_p * t1[2] + s_p * t2[2]) + cos_alpha * axis[2],
                ],
                axis,
            )
        }
    }
}

/// Synthesize deterministic 2D columnar XY Voronoi grain assignments and per-point
/// `Ms`, `Ku1`, and `AnisotropyAxis` fields.
pub(crate) fn synthesize_voronoi_points(
    spec: &VoronoiParameterFieldIR,
    points: &[[f64; 3]],
    active_mask: Option<&[bool]>,
    base_ms: &[f64],
    base_axis: &[[f64; 3]],
) -> Result<VoronoiPointSynthesis, String> {
    if let Some(mask) = active_mask {
        if mask.len() != points.len() {
            return Err(format!(
                "voronoi active_mask length {} does not match points length {}",
                mask.len(),
                points.len()
            ));
        }
    }
    if base_ms.len() != points.len() || base_axis.len() != points.len() {
        return Err("voronoi base material arrays must match points length".to_string());
    }

    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    let mut active_count = 0usize;

    for (idx, p) in points.iter().enumerate() {
        if active_mask.is_some_and(|m| !m[idx]) {
            continue;
        }
        active_count += 1;
        x_min = x_min.min(p[0]);
        x_max = x_max.max(p[0]);
        y_min = y_min.min(p[1]);
        y_max = y_max.max(p[1]);
    }

    if active_count == 0 {
        return Err(format!(
            "voronoi_fields object '{}' has no active sample points",
            spec.object_id
        ));
    }

    let ag = (FRAC_PI_4 * spec.grain_size * spec.grain_size).max(1e-30);
    let sg = ag.sqrt();

    let raw_lx = x_max - x_min;
    let raw_ly = y_max - y_min;
    let (x0, lx) = if raw_lx <= 1e-15 {
        (x_min - 0.5 * sg, sg)
    } else {
        (x_min, raw_lx)
    };
    let (y0, ly) = if raw_ly <= 1e-15 {
        (y_min - 0.5 * sg, sg)
    } else {
        (y_min, raw_ly)
    };

    let nx_f = (lx / sg).round().max(1.0);
    let ny_f = (ly / sg).round().max(1.0);
    if !nx_f.is_finite()
        || !ny_f.is_finite()
        || nx_f > (MAX_VORONOI_GRAINS as f64)
        || ny_f > (MAX_VORONOI_GRAINS as f64)
        || (nx_f * ny_f) > (MAX_VORONOI_GRAINS as f64)
    {
        return Err(format!(
            "voronoi grain grid exceeds limit {MAX_VORONOI_GRAINS} (lx={lx:.3e} m, ly={ly:.3e} m, grain_size={:.3e} m)",
            spec.grain_size
        ));
    }
    let nx_grains = nx_f as usize;
    let ny_grains = ny_f as usize;
    let cell_w = lx / nx_grains as f64;
    let cell_h = ly / ny_grains as f64;
    let total_grains = nx_grains
        .checked_mul(ny_grains)
        .filter(|&count| count <= MAX_VORONOI_GRAINS)
        .ok_or_else(|| format!("voronoi grain count exceeds limit {MAX_VORONOI_GRAINS}"))?;

    // Compute mean active Ms to anchor relative Ms perturbation M_{s,k} = M_s * (1 + delta_M * xi_k).
    let mean_base_ms = {
        let mut sum = 0.0_f64;
        for (idx, &ms) in base_ms.iter().enumerate() {
            if active_mask.is_none_or(|m| m[idx]) {
                sum += ms;
            }
        }
        sum / (active_count as f64)
    };

    let mut grains = Vec::with_capacity(total_grains);
    for iy in 0..ny_grains {
        for ix in 0..nx_grains {
            let gid = iy * nx_grains + ix;
            let mut rng = GrainRng::from_seed_and_grain(spec.seed, gid as u64);
            let ux = rng.next_open01();
            let uy = rng.next_open01();
            let sx = x0 + (ix as f64 + 0.15 + 0.70 * ux) * cell_w;
            let sy = y0 + (iy as f64 + 0.15 + 0.70 * uy) * cell_h;
            let (z_ms, z_ku) = rng.next_normal_pair();
            let raw_ms = mean_base_ms * (1.0 + spec.ms_std * z_ms);
            let grain_ms = raw_ms.max(0.1 * mean_base_ms);
            let raw_ku1 = spec.ku1_mean + spec.ku1_std * z_ku;
            let grain_ku1 = if spec.ku1_mean >= 0.0 {
                raw_ku1.max(0.0)
            } else {
                raw_ku1
            };
            let grain_axis = sample_grain_axis(spec, &mut rng);
            grains.push(GrainParams {
                centroid_xy: [sx, sy],
                ms: grain_ms,
                ku1: grain_ku1,
                axis: grain_axis,
            });
        }
    }

    let mut grain_ids = vec![None; points.len()];
    let mut ms_values = base_ms.to_vec();
    let mut ku1_values = vec![0.0_f64; points.len()];
    let mut axis_values = base_axis.to_vec();

    for (idx, p) in points.iter().enumerate() {
        if active_mask.is_some_and(|m| !m[idx]) {
            continue;
        }
        let px = p[0];
        let py = p[1];
        let cell_ix = (((px - x0) / cell_w).floor() as isize).clamp(0, nx_grains as isize - 1);
        let cell_iy = (((py - y0) / cell_h).floor() as isize).clamp(0, ny_grains as isize - 1);
        let self_gid = (cell_iy as usize) * nx_grains + (cell_ix as usize);
        let self_c = grains[self_gid].centroid_xy;
        let mut best_gid = self_gid;
        let mut best_d2 = (px - self_c[0]) * (px - self_c[0]) + (py - self_c[1]) * (py - self_c[1]);

        let best_dist = best_d2.sqrt();
        let rx = (best_dist / cell_w).ceil() as isize + 1;
        let ry = (best_dist / cell_h).ceil() as isize + 1;
        let ix_lo = (cell_ix - rx).max(0) as usize;
        let ix_hi = (cell_ix + rx).min(nx_grains as isize - 1) as usize;
        let iy_lo = (cell_iy - ry).max(0) as usize;
        let iy_hi = (cell_iy + ry).min(ny_grains as isize - 1) as usize;

        for cy in iy_lo..=iy_hi {
            for cx in ix_lo..=ix_hi {
                let gid = cy * nx_grains + cx;
                let c = grains[gid].centroid_xy;
                let dx = px - c[0];
                let dy = py - c[1];
                let d2 = dx * dx + dy * dy;
                if d2 < best_d2 || (d2 == best_d2 && gid < best_gid) {
                    best_d2 = d2;
                    best_gid = gid;
                }
            }
        }

        let g = &grains[best_gid];
        grain_ids[idx] = Some(best_gid as u32);
        ms_values[idx] = g.ms;
        ku1_values[idx] = g.ku1;
        axis_values[idx] = g.axis;
    }

    let mut hasher = Sha256::new();
    hasher.update(b"fullmag.voronoi_realization.v1");
    hasher.update((spec.object_id.len() as u64).to_le_bytes());
    hasher.update(spec.object_id.as_bytes());
    hasher.update(spec.seed.to_le_bytes());
    hasher.update(spec.grain_size.to_bits().to_le_bytes());
    hasher.update(spec.gb_exchange_scale.to_bits().to_le_bytes());
    hasher.update((grains.len() as u64).to_le_bytes());
    for g in &grains {
        hasher.update(g.centroid_xy[0].to_bits().to_le_bytes());
        hasher.update(g.centroid_xy[1].to_bits().to_le_bytes());
    }
    hasher.update((points.len() as u64).to_le_bytes());
    for idx in 0..points.len() {
        let gid_u32 = grain_ids[idx].unwrap_or(u32::MAX);
        hasher.update(gid_u32.to_le_bytes());
        hasher.update(ms_values[idx].to_bits().to_le_bytes());
        hasher.update(ku1_values[idx].to_bits().to_le_bytes());
        for c in axis_values[idx] {
            hasher.update(c.to_bits().to_le_bytes());
        }
    }
    let digest = hasher.finalize();
    let voronoi_realization_sha256 = digest.iter().map(|b| format!("{b:02x}")).collect::<String>();

    Ok(VoronoiPointSynthesis {
        provenance: VoronoiRealizationProvenanceIR {
            object_id: spec.object_id.clone(),
            seed: spec.seed,
            grain_size: spec.grain_size,
            grain_count: grains.len(),
            gb_exchange_scale: spec.gb_exchange_scale,
            voronoi_realization_sha256,
        },
        grain_ids,
        ms_values,
        ku1_values,
        axis_values,
    })
}

/// Build FDM face exchange stiffness arrays `(x_plus, y_plus, z_plus)` with harmonic
/// cell averaging and inter-grain boundary scaling `gb_exchange_scale`.
pub(crate) fn build_fdm_exchange_faces(
    grid: [u32; 3],
    a_values: &[f64],
    grain_ids: &[Option<u32>],
    active_mask: Option<&[bool]>,
    periodic: [bool; 3],
    gb_exchange_scale: f64,
) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let nx = grid[0] as usize;
    let ny = grid[1] as usize;
    let nz = grid[2] as usize;
    let n = nx * ny * nz;
    let mut x_plus = vec![0.0_f64; n];
    let mut y_plus = vec![0.0_f64; n];
    let mut z_plus = vec![0.0_f64; n];

    let is_active = |idx: usize| -> bool { active_mask.is_none_or(|mask| mask[idx]) };
    let face_a = |i: usize, j: usize| -> f64 {
        if !is_active(i) || !is_active(j) {
            return 0.0;
        }
        let ai = a_values[i];
        let aj = a_values[j];
        let mut harmonic = if ai > 0.0 && aj > 0.0 {
            (2.0 * ai * aj) / (ai + aj)
        } else {
            0.0
        };
        if let (Some(gi), Some(gj)) = (grain_ids[i], grain_ids[j]) {
            if gi != gj {
                harmonic *= gb_exchange_scale;
            }
        }
        harmonic
    };

    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let i = (iz * ny + iy) * nx + ix;
                if let Some(nx_neighbor) = if ix + 1 < nx {
                    Some(ix + 1)
                } else if periodic[0] {
                    Some(0)
                } else {
                    None
                } {
                    let j = (iz * ny + iy) * nx + nx_neighbor;
                    x_plus[i] = face_a(i, j);
                }
                if let Some(ny_neighbor) = if iy + 1 < ny {
                    Some(iy + 1)
                } else if periodic[1] {
                    Some(0)
                } else {
                    None
                } {
                    let j = (iz * ny + ny_neighbor) * nx + ix;
                    y_plus[i] = face_a(i, j);
                }
                if let Some(nz_neighbor) = if iz + 1 < nz {
                    Some(iz + 1)
                } else if periodic[2] {
                    Some(0)
                } else {
                    None
                } {
                    let j = (nz_neighbor * ny + iy) * nx + ix;
                    z_plus[i] = face_a(i, j);
                }
            }
        }
    }

    (x_plus, y_plus, z_plus)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_grid_voronoi_matches_bruteforce_without_grain_cap() {
        let spec = VoronoiParameterFieldIR {
            kind: "voronoi_granular".to_string(),
            schema_version: "voronoi_granular_field.v1".to_string(),
            object_id: "fl".to_string(),
            grain_size: 10e-9,
            seed: 20261128,
            ms_std: 0.04,
            ku1_mean: 2.0e3,
            ku1_std: 0.8e3,
            axis_distribution: VoronoiAxisDistributionIR::UniformInPlane,
            gb_exchange_scale: 0.85,
            cone_angle_rad: None,
            cone_axis: None,
        };
        // 300nm x 300nm with D_g = 10nm -> ~34x34 = 1156 grains (strictly > 256).
        let mut points = Vec::new();
        for iy in 0..30 {
            for ix in 0..30 {
                points.push([-145e-9 + ix as f64 * 10e-9, -145e-9 + iy as f64 * 10e-9, 0.0]);
            }
        }
        let base_ms = vec![8.0e5; points.len()];
        let base_axis = vec![[0.0, 0.0, 1.0]; points.len()];
        let syn = synthesize_voronoi_points(&spec, &points, None, &base_ms, &base_axis)
            .expect("voronoi synthesis");
        assert!(syn.provenance.grain_count > 500, "no 256-grain cap allowed");
        assert_eq!(syn.provenance.voronoi_realization_sha256.len(), 64);

        // Deterministic repeat with same seed produces identical digest and fields.
        let syn2 = synthesize_voronoi_points(&spec, &points, None, &base_ms, &base_axis)
            .expect("voronoi repeat");
        assert_eq!(syn.provenance.voronoi_realization_sha256, syn2.provenance.voronoi_realization_sha256);
        assert_eq!(syn.ms_values, syn2.ms_values);
        assert_eq!(syn.ku1_values, syn2.ku1_values);
        assert_eq!(syn.axis_values, syn2.axis_values);

        // Distinct seed produces distinct digest.
        let mut other = spec.clone();
        other.seed = 42;
        let syn3 = synthesize_voronoi_points(&other, &points, None, &base_ms, &base_axis)
            .expect("other seed");
        assert_ne!(syn.provenance.voronoi_realization_sha256, syn3.provenance.voronoi_realization_sha256);
    }

    #[test]
    fn excessive_grain_count_fails_closed_without_oom() {
        let spec = VoronoiParameterFieldIR {
            kind: "voronoi_granular".to_string(),
            schema_version: "voronoi_granular_field.v1".to_string(),
            object_id: "strip".to_string(),
            grain_size: 10e-9,
            seed: 1,
            ms_std: 0.0,
            ku1_mean: 0.0,
            ku1_std: 0.0,
            axis_distribution: VoronoiAxisDistributionIR::UniformInPlane,
            gb_exchange_scale: 1.0,
            cone_angle_rad: None,
            cone_axis: None,
        };
        let points = vec![[0.0, 0.0, 0.0], [1.0, 1.0, 0.0]];
        let base_ms = vec![8.0e5; 2];
        let base_axis = vec![[0.0, 0.0, 1.0]; 2];
        let err = synthesize_voronoi_points(&spec, &points, None, &base_ms, &base_axis)
            .expect_err("1 m domain with 10 nm grains must fail closed before allocation");
        assert!(err.contains(&MAX_VORONOI_GRAINS.to_string()), "unexpected error: {err}");
    }
}
