use crate::study::KSamplingIR;
use serde::{Deserialize, Serialize};

/// Vacuum permeability $\mu_0 = 4\pi \times 10^{-7}\,\mathrm{T\,m/A}$.
pub const MU_0_T_M_PER_A: f64 = 4.0e-7 * std::f64::consts::PI;

/// Convert magnetic flux density $\mathbf B_{\mathrm{rf}}$ (T) to applied field
/// $\mathbf h = \mathbf B_{\mathrm{rf}} / \mu_0$ (A/m) per Audit §6.1.
pub fn field_tesla_to_a_per_m(b_tesla: [f64; 3]) -> [f64; 3] {
    [
        b_tesla[0] / MU_0_T_M_PER_A,
        b_tesla[1] / MU_0_T_M_PER_A,
        b_tesla[2] / MU_0_T_M_PER_A,
    ]
}

/// Typed spatial envelope & wavevector carrier for localized RF excitation
/// (Note 0831, eq-fem-localized-rf-source; Audit §6.1 & §7.1):
///   h_omega(r) = h_0 * g(r - r_s) * exp(i [k_src . (r - r_s) + phase_rad]).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SpatialRfProfileIR {
    Uniform,
    GaussianSpot {
        center_m: [f64; 3],
        sigma_m: f64,
        #[serde(default)]
        k_src_rad_per_m: [f64; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region_id: Option<String>,
    },
}

impl SpatialRfProfileIR {
    pub fn validation_errors(&self, path: &str) -> Vec<String> {
        let mut errors = Vec::new();
        match self {
            Self::Uniform => {}
            Self::GaussianSpot {
                center_m,
                sigma_m,
                k_src_rad_per_m,
                region_id,
            } => {
                if !center_m.iter().all(|v| v.is_finite()) {
                    errors.push(format!("{path}.center_m must contain finite values"));
                }
                if !sigma_m.is_finite() || *sigma_m <= 0.0 {
                    errors.push(format!("{path}.sigma_m must be finite and > 0"));
                }
                if !k_src_rad_per_m.iter().all(|v| v.is_finite()) {
                    errors.push(format!("{path}.k_src_rad_per_m must contain finite values"));
                }
                if let Some(region) = region_id {
                    if region.trim().is_empty() {
                        errors.push(format!("{path}.region_id must not be empty"));
                    }
                }
            }
        }
        errors
    }

    /// Evaluate `(envelope_g, carrier_phase_rad)` at spatial position `pos_m` (meters).
    pub fn evaluate_envelope_and_phase(&self, pos_m: [f64; 3]) -> (f64, f64) {
        match self {
            Self::Uniform => (1.0, 0.0),
            Self::GaussianSpot {
                center_m,
                sigma_m,
                k_src_rad_per_m,
                ..
            } => {
                let dx = pos_m[0] - center_m[0];
                let dy = pos_m[1] - center_m[1];
                let dz = pos_m[2] - center_m[2];
                let r2 = dx * dx + dy * dy + dz * dz;
                let env = (-0.5 * r2 / (sigma_m * sigma_m)).exp();
                let phase =
                    k_src_rad_per_m[0] * dx + k_src_rad_per_m[1] * dy + k_src_rad_per_m[2] * dz;
                (env, phase)
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FrequencyExcitationIR {
    pub field_au_per_m: [f64; 3],
    #[serde(default)]
    pub phase_rad: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spatial_profile: Option<SpatialRfProfileIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FrequencySweepIR {
    pub values_hz: Vec<f64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResponseObservableIR {
    MComplex,
    UComplex,
    StrainComplex,
    StressComplex,
    SusceptibilityTensor,
    AbsorbedPowerDensity,
    ResponseAmplitude,
    ResponsePhase,
    ModeHybridizationIndex,
}

pub type FrequencyResponseOutputIR = ResponseObservableIR;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FrequencyResponseStudyFieldsIR {
    pub k_sampling: Option<KSamplingIR>,
    pub excitation: FrequencyExcitationIR,
    pub frequencies_hz: FrequencySweepIR,
}
