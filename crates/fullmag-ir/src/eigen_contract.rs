//! Eigen / dispersion contract extracted from the monolithic `lib.rs`.
//!
//! This file is designed to be imported from `crates/fullmag-ir/src/lib.rs`
//! and to replace the current inline eigen-only contract pieces. It does not
//! try to move the whole IR out of `lib.rs`; it only isolates the modal /
//! dispersion surface so that the runner and the frontend can evolve without
//! repeatedly editing a giant catch-all file.

use serde::{Deserialize, Serialize};

fn default_overlap_floor() -> f64 {
    0.50
}

fn default_max_branch_gap() -> u32 {
    1
}

fn default_include_branch_table() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PhaseConventionIR {
    ExpMinusIKDotDeltaR,
}

impl Default for PhaseConventionIR {
    fn default() -> Self {
        Self::ExpMinusIKDotDeltaR
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KPointIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub k_vector: [f64; 3],
}

impl KPointIR {
    /// Coordinate emitted at fraction `t` along one linear path segment.
    pub fn interpolate(&self, end: &Self, t: f64) -> [f64; 3] {
        if t == 0.0 { return self.k_vector; }
        if t == 1.0 { return end.k_vector; }
        std::array::from_fn(|axis| self.k_vector[axis] + (end.k_vector[axis] - self.k_vector[axis]) * t)
    }

    pub fn gamma() -> Self {
        Self {
            label: Some("Γ".to_string()),
            k_vector: [0.0, 0.0, 0.0],
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EigenSpectrumScopeIR {
    Global,
    PerSample,
}

impl Default for EigenSpectrumScopeIR {
    fn default() -> Self {
        Self::PerSample
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ModeTrackingMethodIR {
    OverlapGreedy,
    OverlapHungarian,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModeTrackingIR {
    pub method: ModeTrackingMethodIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency_window_hz: Option<f64>,
    #[serde(default = "default_overlap_floor")]
    pub overlap_floor: f64,
    #[serde(default = "default_max_branch_gap")]
    pub max_branch_gap: u32,
}

impl Default for ModeTrackingIR {
    fn default() -> Self {
        Self {
            method: ModeTrackingMethodIR::OverlapHungarian,
            frequency_window_hz: None,
            overlap_floor: default_overlap_floor(),
            max_branch_gap: default_max_branch_gap(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SampleSelectorIR {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sample_indices: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sample_labels: Vec<String>,
}

impl SampleSelectorIR {
    pub fn is_empty(&self) -> bool {
        self.sample_indices.is_empty() && self.sample_labels.is_empty()
    }

    pub fn validation_errors(&self, path: &str) -> Vec<String> {
        let mut errors = Vec::new();
        if self.is_empty() {
            errors.push(format!(
                "{path} must contain sample_indices or sample_labels"
            ));
        }
        let mut seen_indices = std::collections::BTreeSet::new();
        if self
            .sample_indices
            .iter()
            .any(|value| !seen_indices.insert(*value))
        {
            errors.push(format!("{path}.sample_indices must be unique"));
        }
        if self
            .sample_labels
            .iter()
            .any(|label| label.trim().is_empty())
        {
            errors.push(format!(
                "{path}.sample_labels must not contain empty labels"
            ));
        }
        let mut seen_labels = std::collections::BTreeSet::new();
        if self
            .sample_labels
            .iter()
            .any(|value| !seen_labels.insert(value.trim()))
        {
            errors.push(format!("{path}.sample_labels must be unique"));
        }
        errors
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EigenSpectrumOutputIR {
    pub quantity: String,
    pub scope: EigenSpectrumScopeIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fourier_projection: Option<EigenFourierProjectionIR>,
}

fn default_fourier_components() -> Vec<String> {
    vec!["x".to_string(), "y".to_string(), "z".to_string()]
}

fn default_fourier_weighting() -> String {
    "fem_volume".to_string()
}

/// Wavevector grid for FEM-volume-weighted Fourier projection `I(k, f)` of
/// finite-sample eigenmodes (O-8 + Fourier v2).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EigenFourierKGridIR {
    Line {
        direction: [f64; 3],
        k_min_rad_per_m: f64,
        k_max_rad_per_m: f64,
        count: usize,
    },
    Explicit {
        k_vectors_rad_per_m: Vec<[f64; 3]>,
    },
    Plane {
        #[serde(default)]
        origin_rad_per_m: [f64; 3],
        e1: [f64; 3],
        e2: [f64; 3],
        k1_min_rad_per_m: f64,
        k1_max_rad_per_m: f64,
        n1: usize,
        k2_min_rad_per_m: f64,
        k2_max_rad_per_m: f64,
        n2: usize,
    },
}

/// Optional streaming Fourier projection request attached to `OutputIR::EigenSpectrum`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EigenFourierProjectionIR {
    pub k_grid: EigenFourierKGridIR,
    #[serde(default = "default_fourier_components")]
    pub components: Vec<String>,
    #[serde(default = "default_fourier_weighting")]
    pub weighting: String,
    #[serde(default)]
    pub include_complex_amplitudes: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observable: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase_origin_m: Option<[f64; 3]>,
}

impl EigenFourierProjectionIR {
    pub fn validation_errors(&self, path: &str) -> Vec<String> {
        let mut errors = Vec::new();
        match &self.k_grid {
            EigenFourierKGridIR::Line {
                direction,
                k_min_rad_per_m,
                k_max_rad_per_m,
                count,
            } => {
                if !direction.iter().all(|v| v.is_finite()) {
                    errors.push(format!("{path}.k_grid.direction must contain finite values"));
                } else {
                    let norm_sq = direction[0] * direction[0]
                        + direction[1] * direction[1]
                        + direction[2] * direction[2];
                    if norm_sq <= 1.0e-30 {
                        errors.push(format!("{path}.k_grid.direction must be non-zero"));
                    }
                }
                if !k_min_rad_per_m.is_finite() || !k_max_rad_per_m.is_finite() {
                    errors.push(format!(
                        "{path}.k_grid.k_min_rad_per_m and k_max_rad_per_m must be finite"
                    ));
                } else if k_min_rad_per_m > k_max_rad_per_m {
                    errors.push(format!(
                        "{path}.k_grid.k_min_rad_per_m must be <= k_max_rad_per_m"
                    ));
                }
                if *count == 0 {
                    errors.push(format!("{path}.k_grid.count must be >= 1"));
                }
            }
            EigenFourierKGridIR::Explicit {
                k_vectors_rad_per_m,
            } => {
                if k_vectors_rad_per_m.is_empty() {
                    errors.push(format!(
                        "{path}.k_grid.k_vectors_rad_per_m must not be empty"
                    ));
                }
                for (index, k) in k_vectors_rad_per_m.iter().enumerate() {
                    if !k.iter().all(|v| v.is_finite()) {
                        errors.push(format!(
                            "{path}.k_grid.k_vectors_rad_per_m[{index}] must contain finite values"
                        ));
                    }
                }
            }
            EigenFourierKGridIR::Plane {
                origin_rad_per_m,
                e1,
                e2,
                k1_min_rad_per_m,
                k1_max_rad_per_m,
                n1,
                k2_min_rad_per_m,
                k2_max_rad_per_m,
                n2,
            } => {
                if !origin_rad_per_m.iter().all(|v| v.is_finite()) {
                    errors.push(format!(
                        "{path}.k_grid.origin_rad_per_m must contain finite values"
                    ));
                }
                let e1_finite = e1.iter().all(|v| v.is_finite());
                let e2_finite = e2.iter().all(|v| v.is_finite());
                if !e1_finite {
                    errors.push(format!("{path}.k_grid.e1 must contain finite values"));
                }
                if !e2_finite {
                    errors.push(format!("{path}.k_grid.e2 must contain finite values"));
                }
                if e1_finite && e2_finite {
                    let n1_sq = e1[0] * e1[0] + e1[1] * e1[1] + e1[2] * e1[2];
                    let n2_sq = e2[0] * e2[0] + e2[1] * e2[1] + e2[2] * e2[2];
                    if n1_sq <= 1.0e-30 {
                        errors.push(format!("{path}.k_grid.e1 must be non-zero"));
                    }
                    if n2_sq <= 1.0e-30 {
                        errors.push(format!("{path}.k_grid.e2 must be non-zero"));
                    }
                    if n1_sq > 1.0e-30 && n2_sq > 1.0e-30 {
                        let cross = [
                            e1[1] * e2[2] - e1[2] * e2[1],
                            e1[2] * e2[0] - e1[0] * e2[2],
                            e1[0] * e2[1] - e1[1] * e2[0],
                        ];
                        let cross_norm =
                            (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
                        let scale = (n1_sq * n2_sq).sqrt();
                        if cross_norm <= 1.0e-9 * scale {
                            errors.push(format!(
                                "{path}.k_grid.e1 and e2 must be linearly independent (non-collinear)"
                            ));
                        }
                    }
                }
                if !k1_min_rad_per_m.is_finite() || !k1_max_rad_per_m.is_finite() {
                    errors.push(format!(
                        "{path}.k_grid.k1_min_rad_per_m and k1_max_rad_per_m must be finite"
                    ));
                } else if k1_min_rad_per_m > k1_max_rad_per_m {
                    errors.push(format!(
                        "{path}.k_grid.k1_min_rad_per_m must be <= k1_max_rad_per_m"
                    ));
                }
                if !k2_min_rad_per_m.is_finite() || !k2_max_rad_per_m.is_finite() {
                    errors.push(format!(
                        "{path}.k_grid.k2_min_rad_per_m and k2_max_rad_per_m must be finite"
                    ));
                } else if k2_min_rad_per_m > k2_max_rad_per_m {
                    errors.push(format!(
                        "{path}.k_grid.k2_min_rad_per_m must be <= k2_max_rad_per_m"
                    ));
                }
                if *n1 == 0 || *n2 == 0 {
                    errors.push(format!("{path}.k_grid.n1 and n2 must be >= 1"));
                } else if n1.saturating_mul(*n2) > 1_000_000 {
                    errors.push(format!(
                        "{path}.k_grid plane total sample count n1*n2 must be <= 1000000"
                    ));
                }
            }
        }
        if self.components.is_empty() {
            errors.push(format!("{path}.components must not be empty"));
        } else {
            let mut seen = std::collections::BTreeSet::new();
            for component in &self.components {
                if !matches!(component.as_str(), "x" | "y" | "z") {
                    errors.push(format!(
                        "{path}.components entry '{component}' is unsupported; expected 'x', 'y', or 'z'"
                    ));
                } else if !seen.insert(component.as_str()) {
                    errors.push(format!(
                        "{path}.components entry '{component}' is duplicated"
                    ));
                }
            }
        }
        if self.weighting != "fem_volume" {
            errors.push(format!(
                "{path}.weighting '{}' is unsupported; supported weighting is 'fem_volume'",
                self.weighting
            ));
        }
        if let Some(observable) = &self.observable {
            if !matches!(observable.as_str(), "delta_m" | "delta_M") {
                errors.push(format!(
                    "{path}.observable '{observable}' is unsupported; expected 'delta_m' or 'delta_M'"
                ));
            }
        }
        if let Some(normalization) = &self.normalization {
            if !matches!(
                normalization.as_str(),
                "v1_fem_volume" | "v2_volume_weighted_mean"
            ) {
                errors.push(format!(
                    "{path}.normalization '{normalization}' is unsupported; expected 'v1_fem_volume' or 'v2_volume_weighted_mean'"
                ));
            }
        }
        if let Some(window) = &self.window {
            if !matches!(window.as_str(), "uniform" | "hann" | "tukey") {
                errors.push(format!(
                    "{path}.window '{window}' is unsupported; expected 'uniform', 'hann', or 'tukey'"
                ));
            }
        }
        if let Some(region_id) = &self.region_id {
            if region_id.trim().is_empty() {
                errors.push(format!("{path}.region_id must not be empty"));
            }
        }
        if let Some(origin) = &self.phase_origin_m {
            if !origin.iter().all(|v| v.is_finite()) {
                errors.push(format!("{path}.phase_origin_m must contain finite values"));
            }
        }
        errors
    }

    /// Expand `k_grid` into concrete 3D wavevectors in rad/m.
    pub fn resolve_k_vectors(&self) -> Result<Vec<[f64; 3]>, String> {
        let errs = self.validation_errors("fourier_projection");
        if !errs.is_empty() {
            return Err(errs.join("; "));
        }
        match &self.k_grid {
            EigenFourierKGridIR::Line {
                direction,
                k_min_rad_per_m,
                k_max_rad_per_m,
                count,
            } => {
                let norm = (direction[0] * direction[0]
                    + direction[1] * direction[1]
                    + direction[2] * direction[2])
                    .sqrt();
                let unit = [direction[0] / norm, direction[1] / norm, direction[2] / norm];
                let mut out = Vec::with_capacity(*count);
                if *count == 1 {
                    let k_scalar = 0.5 * (*k_min_rad_per_m + *k_max_rad_per_m);
                    out.push([unit[0] * k_scalar, unit[1] * k_scalar, unit[2] * k_scalar]);
                } else {
                    let denom = (*count - 1) as f64;
                    for i in 0..*count {
                        let frac = i as f64 / denom;
                        let k_scalar = *k_min_rad_per_m + frac * (*k_max_rad_per_m - *k_min_rad_per_m);
                        out.push([unit[0] * k_scalar, unit[1] * k_scalar, unit[2] * k_scalar]);
                    }
                }
                Ok(out)
            }
            EigenFourierKGridIR::Explicit {
                k_vectors_rad_per_m,
            } => Ok(k_vectors_rad_per_m.clone()),
            EigenFourierKGridIR::Plane {
                origin_rad_per_m,
                e1,
                e2,
                k1_min_rad_per_m,
                k1_max_rad_per_m,
                n1,
                k2_min_rad_per_m,
                k2_max_rad_per_m,
                n2,
            } => {
                let norm1 = (e1[0] * e1[0] + e1[1] * e1[1] + e1[2] * e1[2]).sqrt();
                let norm2 = (e2[0] * e2[0] + e2[1] * e2[1] + e2[2] * e2[2]).sqrt();
                let u1 = [e1[0] / norm1, e1[1] / norm1, e1[2] / norm1];
                let u2 = [e2[0] / norm2, e2[1] / norm2, e2[2] / norm2];
                let mut out = Vec::with_capacity((*n1) * (*n2));
                for j in 0..*n2 {
                    let k2 = if *n2 == 1 {
                        0.5 * (*k2_min_rad_per_m + *k2_max_rad_per_m)
                    } else {
                        *k2_min_rad_per_m
                            + (j as f64 / (*n2 - 1) as f64) * (*k2_max_rad_per_m - *k2_min_rad_per_m)
                    };
                    for i in 0..*n1 {
                        let k1 = if *n1 == 1 {
                            0.5 * (*k1_min_rad_per_m + *k1_max_rad_per_m)
                        } else {
                            *k1_min_rad_per_m
                                + (i as f64 / (*n1 - 1) as f64)
                                    * (*k1_max_rad_per_m - *k1_min_rad_per_m)
                        };
                        out.push([
                            origin_rad_per_m[0] + k1 * u1[0] + k2 * u2[0],
                            origin_rad_per_m[1] + k1 * u1[1] + k2 * u2[1],
                            origin_rad_per_m[2] + k1 * u1[2] + k2 * u2[2],
                        ]);
                    }
                }
                Ok(out)
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EigenModeOutputIR {
    pub field: String,
    #[serde(default)]
    pub indices: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_selector: Option<SampleSelectorIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DispersionCurveOutputIR {
    pub name: String,
    #[serde(default = "default_include_branch_table")]
    pub include_branch_table: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EigenDiagnosticsOutputIR {
    #[serde(default)]
    pub include_tracking: bool,
    #[serde(default)]
    pub include_residuals: bool,
    #[serde(default)]
    pub include_overlaps: bool,
    #[serde(default)]
    pub include_tangent_leakage: bool,
    #[serde(default)]
    pub include_orthogonality: bool,
}

impl Default for EigenDiagnosticsOutputIR {
    fn default() -> Self {
        Self {
            include_tracking: true,
            include_residuals: true,
            include_overlaps: true,
            include_tangent_leakage: true,
            include_orthogonality: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DynamicFieldIR {
    pub field_au_per_m: [f64; 3],
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SweepIR {
    pub values_hz: Vec<f64>,
}
