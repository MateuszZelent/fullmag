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
/// finite-sample eigenmodes (O-8).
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
