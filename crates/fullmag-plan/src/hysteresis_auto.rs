#![allow(non_snake_case)]

//! Physics-based automatic hysteresis field bounds and step estimator (Layer A).
//!
//! Computes deterministic field-window and step estimates directly from canonical
//! `ProblemIR` (or live `SceneDocument`) geometry, materials, demagnetization,
//! magnetocrystalline/interfacial anisotropy, DMI, RKKY/interlayer exchange,
//! exchange bias, and constant stage `bias_field_mT`.
//!
//! Scientific contract: `docs/physics/0930-hysteresis-sweep-semantics.md` §3.8.

use std::collections::HashMap;

use fullmag_ir::{
    AutoFieldScheduleIR, AxisBoundary, CouplingParametersIR, EnergyTermIR, FdmDemagPeriodicityIR,
    FieldOrientationIR, GeometryEntryIR, MaterialIR, ProblemIR, SurfaceSelectorIR,
};
use serde::{Deserialize, Serialize};

use crate::geometry::{ir_to_shape, shape_local_bounds};

pub const MU0_H_PER_M: f64 = 4.0 * std::f64::consts::PI * 1e-7;
pub const DEFAULT_FALLBACK_FLOOR_MT: f64 = 10.0;

/// Deterministic Layer-A physical field estimate for a hysteresis stage.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[allow(non_snake_case)]
pub struct HysteresisAutoFieldEstimate {
    pub field_axis: [f64; 3],
    pub demag_enabled: bool,
    pub demag_factors: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounding_extents_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_length_m: Option<f64>,
    pub vortex_regime_weight: f64,
    pub macrospin_field_mT: f64,
    pub closure_field_mT: f64,
    pub anisotropy_field_mT: f64,
    pub dmi_field_mT: f64,
    pub rkky_field_mT: f64,
    pub exchange_bias_field_mT: f64,
    pub bias_parallel_offset_mT: f64,
    pub characteristic_field_mT: f64,
    pub softest_layer_field_mT: f64,
    pub estimated_field_min_mT: f64,
    pub estimated_field_max_mT: f64,
    pub estimated_field_step_mT: f64,
    pub estimated_adaptive_min_step_mT: f64,
    pub recommended_max_probe_field_mT: f64,
    pub dominant_mechanism: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Lightweight per-body physical input used by both `ProblemIR` and `SceneDocument` callers.
#[derive(Debug, Clone)]
pub struct AutoFieldBodyInput {
    pub name: String,
    pub extents_m: Option<[f64; 3]>,
    pub is_sphere: bool,
    pub ms_a_per_m: f64,
    pub a_ex_j_per_m: f64,
    pub ku1_j_per_m3: f64,
    pub ku2_j_per_m3: f64,
    pub uniaxial_axis: [f64; 3],
    pub kc1_j_per_m3: f64,
    pub kc2_j_per_m3: f64,
    pub dmi_j_per_m2: f64,
    pub interfacial_ks_j_per_m2: f64,
    pub interfacial_normal: Option<[f64; 3]>,
}

/// Model-wide physical inputs for Layer-A estimation.
#[derive(Debug, Clone)]
pub struct AutoFieldModelInput {
    pub bodies: Vec<AutoFieldBodyInput>,
    pub demag_enabled: bool,
    pub periodic_axes: [bool; 3],
    pub global_dmi_j_per_m2: f64,
    pub max_rkky_j_per_m2: f64,
    pub max_exchange_bias_j_per_m2: f64,
    pub exchange_bias_parallel_j_per_m2: f64,
}

/// Convert a magnetic field magnitude `H` in A/m to `mu0 * H` in mT.
#[inline]
pub fn h_apm_to_mT(h_apm: f64) -> f64 {
    h_apm * MU0_H_PER_M * 1e3
}

/// Normalize a 3D vector to unit length, falling back to `+z` on degenerate input.
pub fn normalize_axis_or_z(v: [f64; 3]) -> [f64; 3] {
    let norm = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if norm.is_finite() && norm > 1e-15 {
        [v[0] / norm, v[1] / norm, v[2] / norm]
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// Resolve the unit field axis `u_H` from optional `FieldOrientationIR` and `direction`.
pub fn resolve_hysteresis_field_axis(
    orientation: Option<&FieldOrientationIR>,
    direction: Option<[f64; 3]>,
) -> [f64; 3] {
    if let Some(ori) = orientation {
        match ori {
            FieldOrientationIR::Preset { preset_name } => match preset_name.as_str() {
                "in_plane_x" => return [1.0, 0.0, 0.0],
                "in_plane_y" => return [0.0, 1.0, 0.0],
                "oop_positive" => return [0.0, 0.0, 1.0],
                "oop_negative" => return [0.0, 0.0, -1.0],
                _ => {}
            },
            FieldOrientationIR::Sample { theta, phi } => {
                let theta_rad = theta.to_radians();
                let phi_rad = phi.to_radians();
                return normalize_axis_or_z([
                    theta_rad.sin() * phi_rad.cos(),
                    theta_rad.sin() * phi_rad.sin(),
                    theta_rad.cos(),
                ]);
            }
            FieldOrientationIR::Global { vector } => {
                return normalize_axis_or_z(*vector);
            }
        }
    }
    if let Some(dir) = direction {
        return normalize_axis_or_z(dir);
    }
    [0.0, 0.0, 1.0]
}

/// Closed-form Aharoni (1998) `N_z(a, b, c)` demagnetizing factor for a rectangular
/// prism of side lengths `(a, b, c)` (scale-invariant; J. Appl. Phys. 83, 3432).
fn aharoni_nz(a: f64, b: f64, c: f64) -> f64 {
    let r = (a * a + b * b + c * c).sqrt();
    let dab = (a * a + b * b).sqrt();
    let dac = (a * a + c * c).sqrt();
    let dbc = (b * b + c * c).sqrt();

    // Cancellation-free logarithmic ratios:
    // (r - a)/(r + a) = (b^2 + c^2) / (r + a)^2, etc.
    let ln_ra = ((b * b + c * c) / ((r + a) * (r + a))).ln();
    let ln_rb = ((a * a + c * c) / ((r + b) * (r + b))).ln();
    let ln_dab_a = (((dab + a) * (dab + a)) / (b * b)).ln();
    let ln_dab_b = (((dab + b) * (dab + b)) / (a * a)).ln();
    let ln_dbc_b = ((c * c) / ((dbc + b) * (dbc + b))).ln();
    let ln_dac_a = ((c * c) / ((dac + a) * (dac + a))).ln();

    let pi_nz = ((b * b - c * c) / (2.0 * b * c)) * ln_ra
        + ((a * a - c * c) / (2.0 * a * c)) * ln_rb
        + (b / (2.0 * c)) * ln_dab_a
        + (a / (2.0 * c)) * ln_dab_b
        + (c / (2.0 * a)) * ln_dbc_b
        + (c / (2.0 * b)) * ln_dac_a
        + 2.0 * ((a * b) / (c * r)).atan()
        + (a * a * a + b * b * b - 2.0 * c * c * c) / (3.0 * a * b * c)
        + ((a * a + b * b - 2.0 * c * c) / (3.0 * a * b * c)) * r
        + (c / (a * b)) * (dac + dbc)
        - (dab * dab * dab + dbc * dbc * dbc + dac * dac * dac) / (3.0 * a * b * c);

    (pi_nz / std::f64::consts::PI).clamp(0.0, 1.0)
}

/// Compute rectangular-prism demagnetizing factors `[N_x, N_y, N_z]` using Aharoni (1998),
/// respecting any periodic axes (`N_k = 0` along periodic directions).
pub fn aharoni_prism_demag_factors(
    lx: f64,
    ly: f64,
    lz: f64,
    periodic_axes: [bool; 3],
) -> [f64; 3] {
    let periodic_count = periodic_axes.iter().filter(|&&p| p).count();
    if periodic_count == 3 {
        return [0.0, 0.0, 0.0];
    }
    if periodic_count == 2 {
        return [
            if periodic_axes[0] { 0.0 } else { 1.0 },
            if periodic_axes[1] { 0.0 } else { 1.0 },
            if periodic_axes[2] { 0.0 } else { 1.0 },
        ];
    }
    let raw = [lx.abs(), ly.abs(), lz.abs()];
    if !raw.iter().all(|v| v.is_finite() && *v > 0.0) {
        return [1.0 / 3.0; 3];
    }
    let scale = raw[0].max(raw[1]).max(raw[2]);
    let mut dims = [
        (raw[0] / scale).max(1e-5),
        (raw[1] / scale).max(1e-5),
        (raw[2] / scale).max(1e-5),
    ];
    if periodic_count == 1 {
        let non_periodic_max = dims
            .iter()
            .enumerate()
            .filter(|(idx, _)| !periodic_axes[*idx])
            .map(|(_, v)| *v)
            .fold(1e-5_f64, f64::max);
        for idx in 0..3 {
            if periodic_axes[idx] {
                dims[idx] = 1e4 * non_periodic_max;
            }
        }
    }
    let mut factors = [
        aharoni_nz(dims[1], dims[2], dims[0]),
        aharoni_nz(dims[2], dims[0], dims[1]),
        aharoni_nz(dims[0], dims[1], dims[2]),
    ];
    if periodic_count == 1 {
        for idx in 0..3 {
            if periodic_axes[idx] {
                factors[idx] = 0.0;
            }
        }
    }
    let sum = factors[0] + factors[1] + factors[2];
    if sum.is_finite() && sum > 1e-12 {
        [factors[0] / sum, factors[1] / sum, factors[2] / sum]
    } else {
        [1.0 / 3.0; 3]
    }
}

/// Exact Jacobi eigensolver for a real symmetric 3x3 matrix.
/// Returns sorted eigenvalues `lambda[0] <= lambda[1] <= lambda[2]` and matching
/// unit eigenvectors `vecs[i]`.
pub fn symmetric_3x3_eigen(mut a: [[f64; 3]; 3]) -> ([f64; 3], [[f64; 3]; 3]) {
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..32 {
        // Find largest off-diagonal entry.
        let mut p = 0;
        let mut q = 1;
        let mut max_off = a[0][1].abs();
        if a[0][2].abs() > max_off {
            p = 0;
            q = 2;
            max_off = a[0][2].abs();
        }
        if a[1][2].abs() > max_off {
            p = 1;
            q = 2;
            max_off = a[1][2].abs();
        }
        if max_off <= 1e-14 * (a[0][0].abs() + a[1][1].abs() + a[2][2].abs() + 1.0) {
            break;
        }
        let app = a[p][p];
        let aqq = a[q][q];
        let apq = a[p][q];
        let tau = (aqq - app) / (2.0 * apq);
        let t = if tau >= 0.0 {
            1.0 / (tau + (1.0 + tau * tau).sqrt())
        } else {
            -1.0 / (-tau + (1.0 + tau * tau).sqrt())
        };
        let c = 1.0 / (1.0 + t * t).sqrt();
        let s = t * c;

        a[p][p] = app - t * apq;
        a[q][q] = aqq + t * apq;
        a[p][q] = 0.0;
        a[q][p] = 0.0;
        for r in 0..3 {
            if r != p && r != q {
                let arp = a[r][p];
                let arq = a[r][q];
                a[r][p] = c * arp - s * arq;
                a[p][r] = a[r][p];
                a[r][q] = s * arp + c * arq;
                a[q][r] = a[r][q];
            }
        }
        for row in &mut v {
            let vrp = row[p];
            let vrq = row[q];
            row[p] = c * vrp - s * vrq;
            row[q] = s * vrp + c * vrq;
        }
    }

    let mut pairs = [
        (a[0][0], [v[0][0], v[1][0], v[2][0]]),
        (a[1][1], [v[0][1], v[1][1], v[2][1]]),
        (a[2][2], [v[0][2], v[1][2], v[2][2]]),
    ];
    pairs.sort_by(|lhs, rhs| {
        lhs.0
            .partial_cmp(&rhs.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    (
        [pairs[0].0, pairs[1].0, pairs[2].0],
        [
            normalize_axis_or_z(pairs[0].1),
            normalize_axis_or_z(pairs[1].1),
            normalize_axis_or_z(pairs[2].1),
        ],
    )
}

/// Round to 6 significant digits to eliminate floating-point representation noise.
pub fn round_clean_mT(value: f64) -> f64 {
    if !value.is_finite() || value.abs() <= 1e-12 {
        return 0.0;
    }
    let exp = value.abs().log10().floor();
    let scale = 10.0_f64.powf(5.0 - exp);
    (value * scale).round() / scale
}

/// Snap a positive field amplitude upward onto a clean decimal grid
/// `{1, 1.25, 1.5, 2, 2.5, 3, 4, 5, 6, 7.5, 8, 10} * 10^k`.
pub fn nice_ceil_mT(value: f64) -> f64 {
    if !value.is_finite() || value <= 0.0 {
        return DEFAULT_FALLBACK_FLOOR_MT;
    }
    const MANTISSAS: [f64; 12] = [1.0, 1.25, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 7.5, 8.0, 10.0];
    let exp = value.log10().floor();
    let base = 10.0_f64.powf(exp);
    let mantissa = value / base;
    for &m in &MANTISSAS {
        if mantissa <= m + 1e-9 {
            return round_clean_mT(m * base);
        }
    }
    round_clean_mT(10.0 * base)
}

/// Snap a positive field step to the nearest clean increment `{1, 2, 2.5, 5, 10} * 10^k`.
pub fn nice_step_mT(value: f64) -> f64 {
    if !value.is_finite() || value <= 0.0 {
        return 1.0;
    }
    const MANTISSAS: [f64; 5] = [1.0, 2.0, 2.5, 5.0, 10.0];
    let exp = value.log10().floor();
    let base = 10.0_f64.powf(exp);
    let mantissa = value / base;
    let mut best = MANTISSAS[0];
    let mut best_ratio = f64::INFINITY;
    for &m in &MANTISSAS {
        let ratio = (mantissa / m).ln().abs();
        if ratio < best_ratio {
            best_ratio = ratio;
            best = m;
        }
    }
    round_clean_mT(best * base)
}

fn material_effective_scalar(scalar: f64, field: Option<&Vec<f64>>) -> f64 {
    if scalar.is_finite() && scalar.abs() > 0.0 {
        return scalar;
    }
    if let Some(values) = field {
        let mut sum = 0.0;
        let mut count = 0usize;
        for &v in values {
            if v.is_finite() && v.abs() > 0.0 {
                sum += v;
                count += 1;
            }
        }
        if count > 0 {
            return sum / count as f64;
        }
    }
    0.0
}

fn material_max_abs_opt(scalar: Option<f64>, field: Option<&Vec<f64>>) -> f64 {
    let mut best = scalar.filter(|v| v.is_finite()).unwrap_or(0.0);
    if let Some(values) = field {
        for &v in values {
            if v.is_finite() && v.abs() > best.abs() {
                best = v;
            }
        }
    }
    best
}

fn geometry_entry_extents_and_sphere(entry: &GeometryEntryIR) -> (Option<[f64; 3]>, bool) {
    let is_sphere = matches!(entry, GeometryEntryIR::Sphere { .. });
    let extents = ir_to_shape(entry)
        .ok()
        .and_then(|shape| shape_local_bounds(&shape))
        .map(|(lo, hi)| [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]])
        .filter(|e| e.iter().all(|v| v.is_finite() && *v > 0.0));
    (extents, is_sphere)
}

/// Extract model-wide physical inputs from canonical `ProblemIR`.
pub fn extract_auto_field_model_input(problem: &ProblemIR, field_axis: [f64; 3]) -> AutoFieldModelInput {
    let u_h = normalize_axis_or_z(field_axis);
    let demag_enabled = problem
        .energy_terms
        .iter()
        .any(|term| matches!(term, EnergyTermIR::Demag { .. }));

    let periodic_axes = match problem.pbc.as_ref() {
        Some(pbc) if pbc.demag != FdmDemagPeriodicityIR::Open => [
            pbc.axes[0] == AxisBoundary::Periodic,
            pbc.axes[1] == AxisBoundary::Periodic,
            pbc.axes[2] == AxisBoundary::Periodic,
        ],
        _ => [false, false, false],
    };

    let mut global_dmi_j_per_m2 = 0.0_f64;
    for term in &problem.energy_terms {
        match term {
            EnergyTermIR::InterfacialDmi { d, .. }
            | EnergyTermIR::RotatedInterfacialDmi { d, .. }
            | EnergyTermIR::BulkDmi { d } => {
                if d.is_finite() {
                    global_dmi_j_per_m2 = global_dmi_j_per_m2.max(d.abs());
                }
            }
            _ => {}
        }
    }

    let mut max_rkky_j_per_m2 = 0.0_f64;
    for coupling in &problem.couplings {
        if !coupling.enabled {
            continue;
        }
        match coupling.parameters {
            CouplingParametersIR::Rkky { j1 } if j1.is_finite() => {
                max_rkky_j_per_m2 = max_rkky_j_per_m2.max(j1.abs());
            }
            // Before geometry resolution, bound the whole piecewise-linear series.
            // This estimate sizes the field sweep only, never the IEC operator.
            CouplingParametersIR::InterlayerExchangeTable { ref law, .. } => {
                max_rkky_j_per_m2 = max_rkky_j_per_m2.max(law.field_scale_bound());
            }
            CouplingParametersIR::InterlayerExchange { j1, j2, .. } => {
                let total = j1.abs() + 2.0 * j2.unwrap_or(0.0).abs();
                if total.is_finite() {
                    max_rkky_j_per_m2 = max_rkky_j_per_m2.max(total);
                }
            }
            _ => {}
        }
    }

    let mut max_exchange_bias_j_per_m2 = 0.0_f64;
    let mut exchange_bias_parallel_j_per_m2 = 0.0_f64;
    for eb in &problem.exchange_bias_interfaces {
        if !eb.enabled || !eb.j_eb.is_finite() {
            continue;
        }
        max_exchange_bias_j_per_m2 = max_exchange_bias_j_per_m2.max(eb.j_eb.abs());
        let dir = normalize_axis_or_z(eb.direction);
        let proj = eb.j_eb * (dir[0] * u_h[0] + dir[1] * u_h[1] + dir[2] * u_h[2]);
        if proj.abs() > exchange_bias_parallel_j_per_m2.abs() {
            exchange_bias_parallel_j_per_m2 = proj;
        }
    }

    let geom_map: HashMap<&str, &GeometryEntryIR> = problem
        .geometry
        .entries
        .iter()
        .map(|entry| (entry.name(), entry))
        .collect();
    let region_map: HashMap<&str, &str> = problem
        .regions
        .iter()
        .map(|reg| (reg.name.as_str(), reg.geometry.as_str()))
        .collect();
    let mat_map: HashMap<&str, &MaterialIR> = problem
        .materials
        .iter()
        .map(|mat| (mat.name.as_str(), mat))
        .collect();

    let mut bodies = Vec::new();
    for magnet in &problem.magnets {
        let Some(mat) = mat_map.get(magnet.material.as_str()).copied() else {
            continue;
        };
        let ms = material_effective_scalar(mat.saturation_magnetisation, mat.ms_field.as_ref());
        if !(ms.is_finite() && ms > 0.0) {
            continue;
        }
        let geom_entry = region_map
            .get(magnet.region.as_str())
            .and_then(|geom_name| geom_map.get(geom_name).copied())
            .or_else(|| geom_map.get(magnet.name.as_str()).copied());
        let (extents_m, is_sphere) = geom_entry
            .map(geometry_entry_extents_and_sphere)
            .unwrap_or((None, false));

        // Aggregate interfacial PMA targeting this magnet (or global single-magnet fallback).
        let mut ks_sum = 0.0;
        let mut ks_normal: Option<[f64; 3]> = None;
        for ia in &problem.interfacial_anisotropies {
            if !ia.enabled || !ia.k_s.is_finite() {
                continue;
            }
            let selector_matches = |id: &str| match &ia.surface_selector {
                SurfaceSelectorIR::BoxFace { object_id, .. }
                | SurfaceSelectorIR::AxialCap { object_id, .. } => object_id == id,
                SurfaceSelectorIR::InterfaceMarker {
                    minus_object_id,
                    plus_object_id,
                    ..
                } => minus_object_id == id || plus_object_id == id,
                SurfaceSelectorIR::MultilayerFacePair {
                    lower_object_id,
                    upper_object_id,
                    ..
                } => lower_object_id == id || upper_object_id == id,
            };
            let target_matches = selector_matches(&magnet.name)
                || magnet.object_id.as_deref().is_some_and(selector_matches)
                || problem.magnets.len() == 1;
            if target_matches {
                ks_sum += ia.k_s;
                ks_normal = Some(normalize_axis_or_z(ia.normal));
            }
        }

        let d_int = material_max_abs_opt(mat.interfacial_dmi, mat.dind_field.as_ref()).abs();
        let d_bulk = material_max_abs_opt(mat.bulk_dmi, mat.dbulk_field.as_ref()).abs();
        bodies.push(AutoFieldBodyInput {
            name: magnet.name.clone(),
            extents_m,
            is_sphere,
            ms_a_per_m: ms,
            a_ex_j_per_m: material_effective_scalar(mat.exchange_stiffness, mat.a_field.as_ref()),
            ku1_j_per_m3: material_max_abs_opt(mat.uniaxial_anisotropy, mat.ku_field.as_ref()),
            ku2_j_per_m3: material_max_abs_opt(mat.uniaxial_anisotropy_k2, mat.ku2_field.as_ref()),
            uniaxial_axis: mat
                .anisotropy_axis
                .map(normalize_axis_or_z)
                .unwrap_or([0.0, 0.0, 1.0]),
            kc1_j_per_m3: material_max_abs_opt(mat.cubic_anisotropy_kc1, mat.kc1_field.as_ref()),
            kc2_j_per_m3: material_max_abs_opt(mat.cubic_anisotropy_kc2, mat.kc2_field.as_ref()),
            dmi_j_per_m2: d_int.max(d_bulk),
            interfacial_ks_j_per_m2: ks_sum,
            interfacial_normal: ks_normal,
        });
    }

    // Fallback when materials exist before magnets are formally bound.
    if bodies.is_empty() && !problem.materials.is_empty() {
        let first_geom = problem
            .geometry
            .entries
            .first()
            .map(geometry_entry_extents_and_sphere)
            .unwrap_or((None, false));
        for mat in &problem.materials {
            let ms = material_effective_scalar(mat.saturation_magnetisation, mat.ms_field.as_ref());
            if !(ms.is_finite() && ms > 0.0) {
                continue;
            }
            let d_int = material_max_abs_opt(mat.interfacial_dmi, mat.dind_field.as_ref()).abs();
            let d_bulk = material_max_abs_opt(mat.bulk_dmi, mat.dbulk_field.as_ref()).abs();
            bodies.push(AutoFieldBodyInput {
                name: mat.name.clone(),
                extents_m: first_geom.0,
                is_sphere: first_geom.1,
                ms_a_per_m: ms,
                a_ex_j_per_m: material_effective_scalar(
                    mat.exchange_stiffness,
                    mat.a_field.as_ref(),
                ),
                ku1_j_per_m3: material_max_abs_opt(mat.uniaxial_anisotropy, mat.ku_field.as_ref()),
                ku2_j_per_m3: material_max_abs_opt(
                    mat.uniaxial_anisotropy_k2,
                    mat.ku2_field.as_ref(),
                ),
                uniaxial_axis: mat
                    .anisotropy_axis
                    .map(normalize_axis_or_z)
                    .unwrap_or([0.0, 0.0, 1.0]),
                kc1_j_per_m3: material_max_abs_opt(
                    mat.cubic_anisotropy_kc1,
                    mat.kc1_field.as_ref(),
                ),
                kc2_j_per_m3: material_max_abs_opt(
                    mat.cubic_anisotropy_kc2,
                    mat.kc2_field.as_ref(),
                ),
                dmi_j_per_m2: d_int.max(d_bulk),
                interfacial_ks_j_per_m2: 0.0,
                interfacial_normal: None,
            });
        }
    }

    AutoFieldModelInput {
        bodies,
        demag_enabled,
        periodic_axes,
        global_dmi_j_per_m2,
        max_rkky_j_per_m2,
        max_exchange_bias_j_per_m2,
        exchange_bias_parallel_j_per_m2,
    }
}

/// Compute Layer-A analytical auto field bounds and step from extracted physical inputs.
pub fn estimate_hysteresis_auto_field_from_inputs(
    model: &AutoFieldModelInput,
    field_axis: [f64; 3],
    bias_field_mT: Option<[f64; 3]>,
    explicit_min_mT: Option<f64>,
    explicit_max_mT: Option<f64>,
    schedule: &AutoFieldScheduleIR,
) -> HysteresisAutoFieldEstimate {
    let u_h = normalize_axis_or_z(field_axis);
    let b_parallel = bias_field_mT
        .map(|b| b[0] * u_h[0] + b[1] * u_h[1] + b[2] * u_h[2])
        .unwrap_or(0.0);

    let mut warnings = Vec::new();
    let mut best_char_mT = 0.0_f64;
    let mut softest_char_mT = f64::INFINITY;
    let mut best_demag_factors = [1.0 / 3.0; 3];
    let mut best_extents: Option<[f64; 3]> = None;
    let mut best_lex: Option<f64> = None;
    let mut best_sigma_vortex = 0.0_f64;
    let mut best_macro_mT = 0.0_f64;
    let mut best_closure_mT = 0.0_f64;
    let mut best_aniso_mT = 0.0_f64;
    let mut best_dmi_mT = 0.0_f64;
    let mut best_rkky_mT = 0.0_f64;
    let mut best_eb_mT = 0.0_f64;
    let mut dominant_mechanism = "default_floor".to_string();

    if model.bodies.is_empty() {
        warnings.push("no_active_magnetic_bodies_using_fallback_floor".to_string());
    }

    let mut min_ms_t = f64::INFINITY;
    for body in &model.bodies {
        if let Some(ext) = body.extents_m {
            let t = ext[0].min(ext[1]).min(ext[2]);
            if t > 0.0 && body.ms_a_per_m > 0.0 {
                min_ms_t = min_ms_t.min(body.ms_a_per_m * t);
            }
        }
    }

    for body in &model.bodies {
        let ms = body.ms_a_per_m;
        if !(ms.is_finite() && ms > 0.0) {
            continue;
        }
        let demag_n = if !model.demag_enabled {
            [0.0, 0.0, 0.0]
        } else if body.is_sphere {
            [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0]
        } else if let Some(ext) = body.extents_m {
            aharoni_prism_demag_factors(ext[0], ext[1], ext[2], model.periodic_axes)
        } else {
            warnings.push(format!(
                "missing_geometry_bounds_for_{}_using_isotropic_demag",
                body.name
            ));
            [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0]
        };

        let lex = if body.a_ex_j_per_m > 0.0 {
            Some(((2.0 * body.a_ex_j_per_m) / (MU0_H_PER_M * ms * ms)).sqrt())
        } else {
            None
        };

        let sigma_vortex = match (body.extents_m, lex) {
            (Some(ext), Some(l_ex)) if l_ex > 1e-15 => {
                let l_max = ext[0].max(ext[1]).max(ext[2]);
                ((l_max / l_ex - 5.0) / 15.0).clamp(0.0, 1.0)
            }
            _ => 0.0,
        };

        // Effective uniaxial anisotropy (bulk Ku1 + interfacial Ks / t).
        let thickness = body
            .extents_m
            .map(|ext| ext[0].min(ext[1]).min(ext[2]).max(1e-12))
            .unwrap_or(10e-9);
        let ku_interfacial = body.interfacial_ks_j_per_m2 / thickness;
        let hk_u1 = (2.0 * body.ku1_j_per_m3) / (MU0_H_PER_M * ms);
        let hk_interfacial = (2.0 * ku_interfacial) / (MU0_H_PER_M * ms);
        let u_k = normalize_axis_or_z(body.uniaxial_axis);
        let u_ks = body
            .interfacial_normal
            .map(normalize_axis_or_z)
            .unwrap_or([0.0, 0.0, 1.0]);

        // Coupled macrospin quadratic stiffness tensor Q [A/m]:
        // Q = Ms * diag(N) - Hk_u1 * u_k u_k^T - Hk_interfacial * u_ks u_ks^T
        let mut q = [[0.0; 3]; 3];
        for i in 0..3 {
            q[i][i] += ms * demag_n[i];
            for j in 0..3 {
                q[i][j] -= hk_u1 * u_k[i] * u_k[j];
                q[i][j] -= hk_interfacial * u_ks[i] * u_ks[j];
            }
        }
        let (evals, evecs) = symmetric_3x3_eigen(q);
        let lambda_min = evals[0];
        let lambda_mid = evals[1];
        let easy_vec = evecs[0];

        let mut qu = [0.0; 3];
        for i in 0..3 {
            qu[i] = q[i][0] * u_h[0] + q[i][1] * u_h[1] + q[i][2] * u_h[2];
        }
        let u_q_u = u_h[0] * qu[0] + u_h[1] * qu[1] + u_h[2] * qu[2];
        let c_easy = u_h[0] * easy_vec[0] + u_h[1] * easy_vec[1] + u_h[2] * easy_vec[2];

        let h_hard = (u_q_u - lambda_min).max(0.0);
        let h_easy = (c_easy * c_easy) * (lambda_mid - lambda_min).max(0.0);
        let h_ku2 = (4.0 * body.ku2_j_per_m3.abs()) / (MU0_H_PER_M * ms);
        let h_cubic =
            (2.0 * body.kc1_j_per_m3.abs() + body.kc2_j_per_m3.abs()) / (MU0_H_PER_M * ms);
        let h_macro = h_hard.max(h_easy) + h_ku2 + h_cubic;

        // Pure anisotropy scale for diagnostic breakdown.
        let h_aniso_diag = hk_u1.abs() + hk_interfacial.abs() + h_ku2 + h_cubic;

        // Multi-domain / vortex flux-closure demagnetizing scale.
        let n_par = demag_n[0] * u_h[0] * u_h[0]
            + demag_n[1] * u_h[1] * u_h[1]
            + demag_n[2] * u_h[2] * u_h[2];
        let h_closure = if model.demag_enabled {
            sigma_vortex
                * ms
                * (1.8 * n_par * (1.0 - n_par) * (1.0 - n_par) + n_par * n_par).min(1.0)
        } else {
            0.0
        };

        // DMI characteristic field: D^2 / (2 mu0 Ms Aex).
        let d_eff = body.dmi_j_per_m2.max(model.global_dmi_j_per_m2);
        let h_dmi = if d_eff > 0.0 && body.a_ex_j_per_m > 0.0 {
            (d_eff * d_eff) / (2.0 * MU0_H_PER_M * ms * body.a_ex_j_per_m)
        } else {
            0.0
        };

        // Interlayer RKKY & exchange bias fields.
        let eff_ms_t = if min_ms_t.is_finite() && min_ms_t > 0.0 {
            min_ms_t
        } else {
            ms * thickness
        };
        let h_rkky = if model.max_rkky_j_per_m2 > 0.0 {
            (2.0 * model.max_rkky_j_per_m2) / (MU0_H_PER_M * eff_ms_t)
        } else {
            0.0
        };
        let h_eb = if model.max_exchange_bias_j_per_m2 > 0.0 {
            model.max_exchange_bias_j_per_m2 / (MU0_H_PER_M * eff_ms_t)
        } else {
            0.0
        };

        let macro_mT = h_apm_to_mT(h_macro);
        let closure_mT = h_apm_to_mT(h_closure);
        let aniso_mT = h_apm_to_mT(h_aniso_diag);
        let dmi_mT = h_apm_to_mT(h_dmi);
        let rkky_mT = h_apm_to_mT(h_rkky);
        let eb_mT = h_apm_to_mT(h_eb);
        let char_mT = macro_mT.max(closure_mT) + dmi_mT + rkky_mT + eb_mT;

        if char_mT > 0.0 {
            softest_char_mT = softest_char_mT.min(char_mT);
        }
        if char_mT >= best_char_mT {
            best_char_mT = char_mT;
            best_demag_factors = demag_n;
            best_extents = body.extents_m;
            best_lex = lex;
            best_sigma_vortex = sigma_vortex;
            best_macro_mT = macro_mT;
            best_closure_mT = closure_mT;
            best_aniso_mT = aniso_mT;
            best_dmi_mT = dmi_mT;
            best_rkky_mT = rkky_mT;
            best_eb_mT = eb_mT;

            // Identify dominant physical mechanism for user clarity in UI/provenance.
            let candidates = [
                ("rkky_coupling", rkky_mT),
                ("exchange_bias", eb_mT),
                ("dmi", dmi_mT),
                (
                    if h_cubic > hk_u1.abs() + hk_interfacial.abs() {
                        "cubic_anisotropy"
                    } else {
                        "uniaxial_anisotropy"
                    },
                    if aniso_mT >= macro_mT * 0.5 && macro_mT >= closure_mT {
                        aniso_mT
                    } else {
                        0.0
                    },
                ),
                ("demag_flux_closure", closure_mT),
                ("demag_shape", if model.demag_enabled { macro_mT } else { 0.0 }),
            ];
            let mut top_name = "default_floor";
            let mut top_val = 0.0;
            for (name, val) in candidates {
                if val > top_val {
                    top_val = val;
                    top_name = name;
                }
            }
            dominant_mechanism = top_name.to_string();
        }
    }

    if best_char_mT <= 1e-6 {
        best_char_mT = DEFAULT_FALLBACK_FLOOR_MT;
        dominant_mechanism = "default_floor".to_string();
        warnings.push("no_anisotropy_or_demag_scale_using_floor".to_string());
    }
    if !softest_char_mT.is_finite() || softest_char_mT <= 1e-6 {
        softest_char_mT = best_char_mT;
    }

    let margin = schedule.margin_factor.clamp(1.0, 20.0);
    let half_span_mT = nice_ceil_mT(margin * best_char_mT);
    let estimated_field_min_mT = round_clean_mT(-b_parallel - half_span_mT);
    let estimated_field_max_mT = round_clean_mT(-b_parallel + half_span_mT);

    let effective_min = if schedule.auto_min {
        estimated_field_min_mT
    } else {
        explicit_min_mT.unwrap_or(estimated_field_min_mT)
    };
    let effective_max = if schedule.auto_max {
        estimated_field_max_mT
    } else {
        explicit_max_mT.unwrap_or(estimated_field_max_mT)
    };
    let effective_span = (effective_max - effective_min).abs().max(1e-3);
    let denom = schedule.target_points_per_branch.saturating_sub(1).max(2) as f64;
    let estimated_field_step_mT = nice_step_mT(effective_span / denom);

    let ratio = schedule.adaptive_min_step_ratio.clamp(1e-4, 0.99);
    let soft_span = (2.0 * margin * softest_char_mT).max(1e-3);
    let soft_min_step = nice_step_mT((soft_span / denom) * ratio);
    let estimated_adaptive_min_step_mT = nice_step_mT(estimated_field_step_mT * ratio)
        .min(soft_min_step)
        .max(1e-3);

    let recommended_max_probe_field_mT = schedule
        .max_probe_field_mT
        .unwrap_or_else(|| nice_ceil_mT((10.0 * best_char_mT).max(500.0)));

    HysteresisAutoFieldEstimate {
        field_axis: u_h,
        demag_enabled: model.demag_enabled,
        demag_factors: [
            round_clean_mT(best_demag_factors[0]),
            round_clean_mT(best_demag_factors[1]),
            round_clean_mT(best_demag_factors[2]),
        ],
        bounding_extents_m: best_extents,
        exchange_length_m: best_lex,
        vortex_regime_weight: round_clean_mT(best_sigma_vortex),
        macrospin_field_mT: round_clean_mT(best_macro_mT),
        closure_field_mT: round_clean_mT(best_closure_mT),
        anisotropy_field_mT: round_clean_mT(best_aniso_mT),
        dmi_field_mT: round_clean_mT(best_dmi_mT),
        rkky_field_mT: round_clean_mT(best_rkky_mT),
        exchange_bias_field_mT: round_clean_mT(best_eb_mT),
        bias_parallel_offset_mT: round_clean_mT(b_parallel),
        characteristic_field_mT: round_clean_mT(best_char_mT),
        softest_layer_field_mT: round_clean_mT(softest_char_mT),
        estimated_field_min_mT,
        estimated_field_max_mT,
        estimated_field_step_mT,
        estimated_adaptive_min_step_mT,
        recommended_max_probe_field_mT,
        dominant_mechanism,
        warnings,
    }
}

/// Compute Layer-A analytical auto field bounds and step directly from `ProblemIR`.
pub fn estimate_hysteresis_auto_field(
    problem: &ProblemIR,
    field_axis: [f64; 3],
    bias_field_mT: Option<[f64; 3]>,
    explicit_min_mT: Option<f64>,
    explicit_max_mT: Option<f64>,
    schedule: &AutoFieldScheduleIR,
) -> HysteresisAutoFieldEstimate {
    let model = extract_auto_field_model_input(problem, field_axis);
    estimate_hysteresis_auto_field_from_inputs(
        &model,
        field_axis,
        bias_field_mT,
        explicit_min_mT,
        explicit_max_mT,
        schedule,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::{
        CouplingCapabilityPolicyIR, CouplingEndpointIR, CouplingIR, CouplingKindIR,
        FdmPeriodicityIR, MagnetIR, RegionIR, RequestedFemDemagIR,
    };

    fn py_film_problem(size: [f64; 3], with_demag: bool) -> ProblemIR {
        let mut ir = ProblemIR::bootstrap_example();
        ir.geometry.entries = vec![GeometryEntryIR::Box {
            name: "film".to_string(),
            size,
        }];
        ir.regions = vec![RegionIR {
            name: "film_region".to_string(),
            geometry: "film".to_string(),
        }];
        ir.materials = vec![MaterialIR {
            name: "Py".to_string(),
            saturation_magnetisation: 800e3,
            exchange_stiffness: 13e-12,
            damping: 0.02,
            ..MaterialIR::default()
        }];
        ir.magnets = vec![MagnetIR {
            object_id: Some("film".to_string()),
            name: "film".to_string(),
            region: "film_region".to_string(),
            material: "Py".to_string(),
            initial_magnetization: None,
            absorbing_boundary: None,
        }];
        ir.energy_terms = if with_demag {
            vec![
                EnergyTermIR::Exchange,
                EnergyTermIR::Demag {
                    realization: RequestedFemDemagIR::Auto,
                },
            ]
        } else {
            vec![EnergyTermIR::Exchange]
        };
        ir
    }

    #[test]
    fn aharoni_demag_factors_match_exact_limits_and_sum_to_one() {
        let cube = aharoni_prism_demag_factors(100e-9, 100e-9, 100e-9, [false; 3]);
        for n in cube {
            assert!((n - 1.0 / 3.0).abs() < 1e-10, "cube N={cube:?}");
        }

        let py500 = aharoni_prism_demag_factors(500e-9, 500e-9, 10e-9, [false; 3]);
        assert!((py500[0] + py500[1] + py500[2] - 1.0).abs() < 1e-12);
        assert!((py500[0] - py500[1]).abs() < 1e-12);
        assert!((py500[0] - 0.029569).abs() < 1e-4, "py500={py500:?}");
        assert!((py500[2] - 0.940862).abs() < 1e-4, "py500={py500:?}");

        let periodic_slab = aharoni_prism_demag_factors(500e-9, 500e-9, 10e-9, [true, true, false]);
        assert_eq!(periodic_slab, [0.0, 0.0, 1.0]);

        let wire = aharoni_prism_demag_factors(100e-9, 10e-9, 10e-9, [true, false, false]);
        assert_eq!(wire[0], 0.0);
        assert!((wire[1] - 0.5).abs() < 1e-3 && (wire[2] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn py_500x500x10_ip_vs_oop_estimates_span_correct_orders_of_magnitude() {
        let ir = py_film_problem([500e-9, 500e-9, 10e-9], true);
        let sched = AutoFieldScheduleIR::default();

        let ip = estimate_hysteresis_auto_field(&ir, [1.0, 0.0, 0.0], None, None, None, &sched);
        assert_eq!(ip.dominant_mechanism, "demag_flux_closure");
        assert!(
            ip.estimated_field_max_mT >= 50.0 && ip.estimated_field_max_mT <= 100.0,
            "Py 500x500x10 IP max should be ~60-80 mT, got {}",
            ip.estimated_field_max_mT
        );
        assert_eq!(ip.estimated_field_min_mT, -ip.estimated_field_max_mT);
        assert!(
            ip.estimated_field_step_mT >= 2.0 && ip.estimated_field_step_mT <= 10.0,
            "Py IP coarse step should be ~5 mT, got {}",
            ip.estimated_field_step_mT
        );
        assert!(ip.estimated_adaptive_min_step_mT < ip.estimated_field_step_mT);

        let oop = estimate_hysteresis_auto_field(&ir, [0.0, 0.0, 1.0], None, None, None, &sched);
        assert_eq!(oop.dominant_mechanism, "demag_shape");
        assert!(
            oop.estimated_field_max_mT >= 1000.0 && oop.estimated_field_max_mT <= 1500.0,
            "Py 500x500x10 OOP max should be ~1150-1250 mT, got {}",
            oop.estimated_field_max_mT
        );
        assert!(oop.estimated_field_max_mT > 10.0 * ip.estimated_field_max_mT);
    }

    #[test]
    fn pma_thin_film_computes_exact_effective_anisotropy_cancellation() {
        let mut ir = py_film_problem([50e-9, 50e-9, 2e-9], true);
        // Periodic infinite film: N = (0, 0, 1) -> mu0*Ms = 1.0053 T.
        // Set Ku1 = 0.8e6 J/m^3 -> 2*Ku1 / Ms = 2.0 T -> effective H_K^eff = 2.0 - 1.0053 ~= 0.995 T = 995 mT.
        ir.pbc = Some(FdmPeriodicityIR {
            axes: [
                AxisBoundary::Periodic,
                AxisBoundary::Periodic,
                AxisBoundary::Open,
            ],
            demag: FdmDemagPeriodicityIR::PeriodicAirboxK0,
            image_counts: None,
        });
        ir.materials[0].uniaxial_anisotropy = Some(0.8e6);
        ir.materials[0].anisotropy_axis = Some([0.0, 0.0, 1.0]);
        let sched = AutoFieldScheduleIR::default();

        let oop = estimate_hysteresis_auto_field(&ir, [0.0, 0.0, 1.0], None, None, None, &sched);
        assert!(
            (oop.macrospin_field_mT - 994.7).abs() < 5.0,
            "Expected PMA H_K^eff ~= 995 mT, got {}",
            oop.macrospin_field_mT
        );

        let ip = estimate_hysteresis_auto_field(&ir, [1.0, 0.0, 0.0], None, None, None, &sched);
        assert!(
            (ip.macrospin_field_mT - 994.7).abs() < 5.0,
            "Expected PMA hard-axis saturation H_K^eff ~= 995 mT, got {}",
            ip.macrospin_field_mT
        );
    }

    #[test]
    fn parallel_bias_field_recenters_auto_bounds_and_rkky_scales_saf() {
        let mut ir = py_film_problem([100e-9, 100e-9, 4e-9], true);
        ir.couplings.push(CouplingIR {
            coupling_id: "saf".to_string(),
            kind: CouplingKindIR::Rkky,
            source: CouplingEndpointIR::Object {
                object: "film".to_string(),
            },
            target: CouplingEndpointIR::Object {
                object: "film".to_string(),
            },
            enabled: true,
            parameters: CouplingParametersIR::Rkky { j1: -0.5e-3 },
            capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
        });
        let sched = AutoFieldScheduleIR::default();
        let est = estimate_hysteresis_auto_field(
            &ir,
            [1.0, 0.0, 0.0],
            Some([25.0, 0.0, 0.0]),
            None,
            None,
            &sched,
        );
        // 2 * 0.5e-3 / (800e3 * 4e-9) = 312.5 mT
        assert!(
            (est.rkky_field_mT - 312.5).abs() < 1.0,
            "Expected RKKY ~312.5 mT, got {}",
            est.rkky_field_mT
        );
        let center = 0.5 * (est.estimated_field_min_mT + est.estimated_field_max_mT);
        assert!(
            (center + 25.0).abs() < 1e-6,
            "Expected center at -25 mT, got {center} (min={}, max={})",
            est.estimated_field_min_mT,
            est.estimated_field_max_mT
        );
    }

    #[test]
    fn constant_interlayer_field_scale_matches_table_with_biquadratic_exchange() {
        let mut ir = py_film_problem([100e-9, 100e-9, 4e-9], false);
        ir.couplings.push(CouplingIR {
            coupling_id: "iec".into(),
            kind: CouplingKindIR::InterlayerExchange,
            source: CouplingEndpointIR::Surface { object: "lower".into(), selector: "top".into() },
            target: CouplingEndpointIR::Surface { object: "upper".into(), selector: "bottom".into() },
            enabled: true,
            parameters: CouplingParametersIR::InterlayerExchange {
                j1: -3e-4, j2: Some(-2e-4), binding: None,
            },
            capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
        });
        let constant = extract_auto_field_model_input(&ir, [1., 0., 0.]).max_rkky_j_per_m2;
        assert!((constant - 7e-4).abs() < 1e-18);
        let point = |d| fullmag_ir::IecTablePointIR {
            d_m: d, j1: -3e-4, j2: -2e-4, j1_error: None, j2_error: None,
        };
        let law = fullmag_ir::IecTableIR {
            version: "iec_table.v1".into(), series_id: "test".into(),
            material: "Ru".into(), stack: "test".into(), source: "test".into(),
            conditions: "test".into(), temperature_k: None, interpolation: "linear".into(),
            thickness_unit: "m".into(), energy_unit: "J/m2".into(),
            thickness_uncertainty_m: None, points: vec![point(0.5e-9), point(1e-9)],
        };
        ir.couplings[0].parameters = CouplingParametersIR::InterlayerExchangeTable {
            binding: fullmag_ir::IecBindingIR {
                version: "table_iec.v1".into(), requested_kind: "interlayer_exchange".into(),
                spacer: None,
            },
            law: Box::new(law),
        };
        assert_eq!(extract_auto_field_model_input(&ir, [1., 0., 0.]).max_rkky_j_per_m2, constant);
    }

    #[test]
    fn explicit_bounds_with_auto_step_derives_step_from_explicit_span() {
        let ir = py_film_problem([500e-9, 500e-9, 10e-9], true);
        let sched = AutoFieldScheduleIR {
            auto_min: false,
            auto_max: false,
            auto_step: true,
            target_points_per_branch: 21,
            ..AutoFieldScheduleIR::default()
        };
        let est = estimate_hysteresis_auto_field(
            &ir,
            [1.0, 0.0, 0.0],
            None,
            Some(-100.0),
            Some(100.0),
            &sched,
        );
        // Span 200 mT / 20 = 10 mT
        assert!((est.estimated_field_step_mT - 10.0).abs() < 1e-9);
    }
}
