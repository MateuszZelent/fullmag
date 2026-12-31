//! Canonical SI physical quantities and evaluation payloads for analytical models,
//! carrying stable branch, mode, and sample identifiers (ADR 0029 & ADR 0096).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::compatibility::SimulationContextMetadata;
use crate::manifest::ScientificModelProvenance;

/// Build deterministic, stable per-sample identifiers anchored to `branch_id`.
pub fn build_sample_ids(branch_id: &str, count: usize) -> Vec<String> {
    (0..count).map(|i| format!("{branch_id}:s{i}")).collect()
}

/// Build deterministic, stable per-axis sample identifiers for 2D grids.
pub fn build_axis_sample_ids(branch_id: &str, axis_tag: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|i| format!("{branch_id}:{axis_tag}{i}"))
        .collect()
}

/// Physical output quantities declared by analytical model manifests and consumed
/// by compatible Analyze modules (`Outputs <-> Accepted Reference Quantities`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum AnalyticalQuantityKind {
    #[serde(rename = "f_of_H")]
    FOfH,
    #[serde(rename = "f_of_k")]
    FOfK,
    #[serde(rename = "f_of_kx_ky")]
    FOfKxKy,
    #[serde(rename = "delta_f_of_f")]
    DeltaFOfF,
    #[serde(rename = "f0_scalar")]
    F0Scalar,
    #[serde(rename = "core_orbit_xy_t")]
    CoreOrbitXyT,
    #[serde(rename = "chi_of_f")]
    ChiOfF,
    #[serde(rename = "v_g_of_k")]
    VgOfK,
    #[serde(rename = "ellipticity_of_H")]
    EllipticityOfH,
}

impl AnalyticalQuantityKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::FOfH => "f_of_H",
            Self::FOfK => "f_of_k",
            Self::FOfKxKy => "f_of_kx_ky",
            Self::DeltaFOfF => "delta_f_of_f",
            Self::F0Scalar => "f0_scalar",
            Self::CoreOrbitXyT => "core_orbit_xy_t",
            Self::ChiOfF => "chi_of_f",
            Self::VgOfK => "v_g_of_k",
            Self::EllipticityOfH => "ellipticity_of_H",
        }
    }

    pub fn descriptor(&self) -> AnalyticalQuantityDescriptor {
        match self {
            Self::FOfH => AnalyticalQuantityDescriptor {
                kind: *self,
                label: "Resonance frequency f(H)".into(),
                x_label: Some("External magnetic field B_ext".into()),
                x_unit_si: Some("T".into()),
                y_label: "Frequency f".into(),
                y_unit_si: "Hz".into(),
                z_label: None,
                z_unit_si: None,
                dimensionality: 1,
            },
            Self::FOfK => AnalyticalQuantityDescriptor {
                kind: *self,
                label: "Spin-wave dispersion f(k)".into(),
                x_label: Some("Wavevector k".into()),
                x_unit_si: Some("rad/m".into()),
                y_label: "Frequency f".into(),
                y_unit_si: "Hz".into(),
                z_label: None,
                z_unit_si: None,
                dimensionality: 1,
            },
            Self::FOfKxKy => AnalyticalQuantityDescriptor {
                kind: *self,
                label: "2D dispersion surface f(kx, ky)".into(),
                x_label: Some("Wavevector kx".into()),
                x_unit_si: Some("rad/m".into()),
                y_label: "Wavevector ky".into(),
                y_unit_si: "rad/m".into(),
                z_label: Some("Frequency f".into()),
                z_unit_si: Some("Hz".into()),
                dimensionality: 2,
            },
            Self::DeltaFOfF => AnalyticalQuantityDescriptor {
                kind: *self,
                label: "Linewidth Δf(f)".into(),
                x_label: Some("Frequency f".into()),
                x_unit_si: Some("Hz".into()),
                y_label: "FWHM linewidth Δf".into(),
                y_unit_si: "Hz".into(),
                z_label: None,
                z_unit_si: None,
                dimensionality: 1,
            },
            Self::F0Scalar => AnalyticalQuantityDescriptor {
                kind: *self,
                label: "FMR frequency marker f0".into(),
                x_label: None,
                x_unit_si: None,
                y_label: "Frequency f0".into(),
                y_unit_si: "Hz".into(),
                z_label: None,
                z_unit_si: None,
                dimensionality: 0,
            },
            Self::CoreOrbitXyT => AnalyticalQuantityDescriptor {
                kind: *self,
                label: "Core orbit x(t), y(t)".into(),
                x_label: Some("Position x".into()),
                x_unit_si: Some("m".into()),
                y_label: "Position y".into(),
                y_unit_si: "m".into(),
                z_label: None,
                z_unit_si: None,
                dimensionality: 1,
            },
            Self::ChiOfF => AnalyticalQuantityDescriptor {
                kind: *self,
                label: "Dynamic susceptibility χ(f)".into(),
                x_label: Some("Frequency f".into()),
                x_unit_si: Some("Hz".into()),
                y_label: "Susceptibility |χ|".into(),
                y_unit_si: "1".into(),
                z_label: None,
                z_unit_si: None,
                dimensionality: 1,
            },
            Self::VgOfK => AnalyticalQuantityDescriptor {
                kind: *self,
                label: "Group velocity vg(k)".into(),
                x_label: Some("Wavevector k".into()),
                x_unit_si: Some("rad/m".into()),
                y_label: "Group velocity vg".into(),
                y_unit_si: "m/s".into(),
                z_label: None,
                z_unit_si: None,
                dimensionality: 1,
            },
            Self::EllipticityOfH => AnalyticalQuantityDescriptor {
                kind: *self,
                label: "Precession ellipticity ε(H)".into(),
                x_label: Some("External magnetic field B_ext".into()),
                x_unit_si: Some("T".into()),
                y_label: "Ellipticity ε".into(),
                y_unit_si: "1".into(),
                z_label: None,
                z_unit_si: None,
                dimensionality: 1,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AnalyticalQuantityDescriptor {
    pub kind: AnalyticalQuantityKind,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_unit_si: Option<String>,
    pub y_label: String,
    pub y_unit_si: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_unit_si: Option<String>,
    /// 0 = scalar, 1 = 1D curve(s), 2 = 2D surface.
    pub dimensionality: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AxisSamplingSpec {
    pub min: f64,
    pub max: f64,
    pub samples: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit_values: Option<Vec<f64>>,
}

impl AxisSamplingSpec {
    pub fn sample_points(&self) -> Result<Vec<f64>, String> {
        if let Some(ref values) = self.explicit_values {
            if values.is_empty() {
                return Err("explicit axis values must be non-empty".into());
            }
            if values.len() > 16384 {
                return Err("explicit axis values exceed maximum sample count (16384)".into());
            }
            if values.iter().any(|v| !v.is_finite()) {
                return Err("explicit axis values must be finite".into());
            }
            return Ok(values.clone());
        }
        if !self.min.is_finite() || !self.max.is_finite() {
            return Err("axis bounds must be finite".into());
        }
        if self.samples == 0 || self.samples > 16384 {
            return Err("axis sample count must be in 1..=16384".into());
        }
        if self.samples == 1 {
            return Ok(vec![self.min]);
        }
        let step = (self.max - self.min) / ((self.samples - 1) as f64);
        Ok((0..self.samples)
            .map(|i| self.min + (i as f64) * step)
            .collect())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SamplingSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_x: Option<AxisSamplingSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_y: Option<AxisSamplingSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub propagation_angle_rad: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_modes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sweep_param_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sweep_values_si: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EvaluateRequest {
    pub formulation_id: String,
    #[serde(default)]
    pub enabled_effects: Vec<String>,
    #[serde(default)]
    pub parameters_si: BTreeMap<String, f64>,
    pub quantity: AnalyticalQuantityKind,
    #[serde(default)]
    pub sampling: SamplingSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulation_context: Option<SimulationContextMetadata>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EvaluatedBranch {
    pub branch_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_id: Option<String>,
    pub label: String,
    pub mode_index: usize,
    #[serde(default)]
    pub sample_ids: Vec<String>,
    pub x_si: Vec<f64>,
    pub y_si: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EvaluatedGrid2D {
    pub branch_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_id: Option<String>,
    pub label: String,
    #[serde(default)]
    pub mode_index: usize,
    #[serde(default)]
    pub x_sample_ids: Vec<String>,
    #[serde(default)]
    pub y_sample_ids: Vec<String>,
    pub x_si: Vec<f64>,
    pub y_si: Vec<f64>,
    /// Row-major `z[iy * nx + ix]` in SI units.
    pub z_si: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EvaluatedQuantityPayload {
    Scalar {
        #[serde(default)]
        branch_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode_id: Option<String>,
        #[serde(default)]
        sample_id: String,
        value_si: f64,
        unit_si: String,
        label: String,
    },
    Curve1D {
        x_label: String,
        x_unit_si: String,
        y_label: String,
        y_unit_si: String,
        branches: Vec<EvaluatedBranch>,
    },
    Surface2D {
        x_label: String,
        x_unit_si: String,
        y_label: String,
        y_unit_si: String,
        z_label: String,
        z_unit_si: String,
        grids: Vec<EvaluatedGrid2D>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EvaluateResult {
    pub quantity: AnalyticalQuantityKind,
    pub payload: EvaluatedQuantityPayload,
    pub provenance: ScientificModelProvenance,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}
