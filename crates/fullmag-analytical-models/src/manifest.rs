//! Declarative scientific manifest, composition legality rules, and provenance.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::compatibility::{ApplicabilityStatus, ImplementationValidationStatus};
use crate::quantities::{AnalyticalQuantityDescriptor, AnalyticalQuantityKind, SamplingSpec};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnalyticalModelError {
    NotFound(String),
    InvalidComposition(String),
    InvalidParameter(String),
    UnsupportedQuantity(String),
    NumericalFailure(String),
}

impl fmt::Display for AnalyticalModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(m)
            | Self::InvalidComposition(m)
            | Self::InvalidParameter(m)
            | Self::UnsupportedQuantity(m)
            | Self::NumericalFailure(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for AnalyticalModelError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AnalyticalModelCategory {
    FerromagneticResonance,
    SpinWaveDispersion,
    CoupledMagneticLayers,
    DampingLinewidth,
    MagneticTextures,
    NonlinearDynamics,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ModelFormulationDescriptor {
    pub id: String,
    pub label: String,
    pub description: String,
    pub equation_latex: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ModelExtensionDescriptor {
    pub id: String,
    pub label: String,
    pub description: String,
    pub default_enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameter_ids: Vec<String>,
    /// Empty means allowed with any formulation unless blocked by `forbidden_combinations`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_formulations: Vec<String>,
}

/// Fail-closed legality rule forbidding mathematically unverified combinations
/// of formulation and physical effects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ForbiddenCompositionRule {
    /// If `Some`, rule applies only when this formulation is selected; `None` applies to all formulations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formulation_id: Option<String>,
    /// Every effect ID listed here must be enabled simultaneously to trigger this rule.
    pub conflicting_effects: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ParameterDescriptor {
    pub id: String,
    pub symbol: String,
    pub latex: String,
    pub label: String,
    pub si_unit: String,
    pub display_unit: String,
    /// Multiply SI value by `display_scale` to obtain display unit value.
    pub display_scale: f64,
    pub default_value_si: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_si: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_si: Option<f64>,
    pub required: bool,
    pub fittable: bool,
    /// Logical Inspector group (`material`, `geometry`, `field`, `anisotropy`, `dmi`, `numerics`).
    pub group: String,
    /// Empty means always shown; otherwise shown when any listed effect is enabled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visible_when_effects: Vec<String>,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PublicationCitation {
    pub authors: String,
    pub title: String,
    pub journal: String,
    pub year: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doi: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub equations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PresetReferencePoint {
    pub x_si: f64,
    pub y_si: f64,
    pub rel_tolerance: f64,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PublicationPreset {
    pub preset_id: String,
    pub label: String,
    pub description: String,
    pub citation_index: usize,
    pub figure_ref: String,
    pub formulation_id: String,
    pub enabled_effects: Vec<String>,
    pub parameters_si: BTreeMap<String, f64>,
    pub default_quantity: AnalyticalQuantityKind,
    pub default_sampling: SamplingSpec,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expected_reference_points: Vec<PresetReferencePoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ModelCapabilities {
    pub evaluate: bool,
    pub fit: bool,
    pub validate: bool,
    pub parameter_sweep: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EquationDoc {
    pub label: String,
    pub latex: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ModelDocumentation {
    pub overview_md: String,
    pub equations: Vec<EquationDoc>,
    pub assumptions_md: String,
    pub validation_summary_md: String,
    pub python_example: String,
}

fn default_contract_version() -> String {
    crate::ANALYTICAL_CONTRACT_VERSION.to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AnalyticalModelManifest {
    pub model_id: String,
    pub model_version: String,
    #[serde(default = "default_contract_version")]
    pub contract_version: String,
    pub title: String,
    pub short_title: String,
    pub category: AnalyticalModelCategory,
    pub summary: String,
    pub formulations: Vec<ModelFormulationDescriptor>,
    pub extensions: Vec<ModelExtensionDescriptor>,
    pub forbidden_combinations: Vec<ForbiddenCompositionRule>,
    pub parameters: Vec<ParameterDescriptor>,
    pub outputs: Vec<AnalyticalQuantityDescriptor>,
    pub publications: Vec<PublicationCitation>,
    pub presets: Vec<PublicationPreset>,
    pub implementation_validation_status: ImplementationValidationStatus,
    pub capabilities: ModelCapabilities,
    pub documentation: ModelDocumentation,
}

impl AnalyticalModelManifest {
    pub fn default_formulation_id(&self) -> &str {
        self.formulations
            .iter()
            .find(|f| f.is_default)
            .or_else(|| self.formulations.first())
            .map(|f| f.id.as_str())
            .unwrap_or("default")
    }

    pub fn default_parameters_si(&self) -> BTreeMap<String, f64> {
        self.parameters
            .iter()
            .map(|p| (p.id.clone(), p.default_value_si))
            .collect()
    }

    pub fn validate_composition(
        &self,
        formulation_id: &str,
        enabled_effects: &[String],
    ) -> Result<Vec<String>, AnalyticalModelError> {
        if !self.formulations.iter().any(|f| f.id == formulation_id) {
            return Err(AnalyticalModelError::InvalidComposition(format!(
                "unknown formulation '{formulation_id}' for model '{}'",
                self.model_id
            )));
        }

        let mut normalized = BTreeSet::new();
        for effect_id in enabled_effects {
            let ext = self
                .extensions
                .iter()
                .find(|e| e.id == *effect_id)
                .ok_or_else(|| {
                    AnalyticalModelError::InvalidComposition(format!(
                        "unknown physical effect '{effect_id}' for model '{}'",
                        self.model_id
                    ))
                })?;
            if !ext.allowed_formulations.is_empty()
                && !ext.allowed_formulations.iter().any(|f| f == formulation_id)
            {
                return Err(AnalyticalModelError::InvalidComposition(format!(
                    "physical effect '{}' is not supported by formulation '{}' (requires one of: {})",
                    ext.label,
                    formulation_id,
                    ext.allowed_formulations.join(", ")
                )));
            }
            normalized.insert(effect_id.clone());
        }

        for rule in &self.forbidden_combinations {
            if let Some(ref req_formulation) = rule.formulation_id {
                if req_formulation != formulation_id {
                    continue;
                }
            }
            if !rule.conflicting_effects.is_empty()
                && rule
                    .conflicting_effects
                    .iter()
                    .all(|eff| normalized.contains(eff))
            {
                return Err(AnalyticalModelError::InvalidComposition(rule.reason.clone()));
            }
        }

        Ok(normalized.into_iter().collect())
    }

    pub fn resolve_parameters(
        &self,
        overrides: &BTreeMap<String, f64>,
    ) -> Result<BTreeMap<String, f64>, AnalyticalModelError> {
        for (key, value) in overrides {
            if !self.parameters.iter().any(|p| p.id == *key) {
                return Err(AnalyticalModelError::InvalidParameter(format!(
                    "unknown parameter '{key}' for model '{}'",
                    self.model_id
                )));
            }
            if !value.is_finite() {
                return Err(AnalyticalModelError::InvalidParameter(format!(
                    "parameter '{key}' must be finite"
                )));
            }
        }

        let mut resolved = BTreeMap::new();
        for param in &self.parameters {
            let value = overrides
                .get(&param.id)
                .copied()
                .unwrap_or(param.default_value_si);
            if !value.is_finite() {
                return Err(AnalyticalModelError::InvalidParameter(format!(
                    "parameter '{}' must be finite",
                    param.id
                )));
            }
            if let Some(min) = param.min_si {
                if value < min {
                    return Err(AnalyticalModelError::InvalidParameter(format!(
                        "parameter '{}' = {value} is below minimum {min} {}",
                        param.id, param.si_unit
                    )));
                }
            }
            if let Some(max) = param.max_si {
                if value > max {
                    return Err(AnalyticalModelError::InvalidParameter(format!(
                        "parameter '{}' = {value} exceeds maximum {max} {}",
                        param.id, param.si_unit
                    )));
                }
            }
            resolved.insert(param.id.clone(), value);
        }

        Ok(resolved)
    }

    pub fn supports_quantity(&self, kind: AnalyticalQuantityKind) -> bool {
        self.outputs.iter().any(|q| q.kind == kind)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScientificModelProvenance {
    pub model_id: String,
    pub model_version: String,
    #[serde(default = "default_contract_version")]
    pub contract_version: String,
    pub implementation_version: String,
    pub formulation_id: String,
    pub enabled_effects: Vec<String>,
    pub effective_parameters_si: BTreeMap<String, f64>,
    pub sampling: SamplingSpec,
    pub publications: Vec<PublicationCitation>,
    pub implementation_validation_status: ImplementationValidationStatus,
    pub applicability_status: ApplicabilityStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub applicability_reasons: Vec<String>,
    pub input_sha256: String,
}

impl ScientificModelProvenance {
    pub fn build(
        manifest: &AnalyticalModelManifest,
        formulation_id: &str,
        enabled_effects: &[String],
        effective_parameters_si: &BTreeMap<String, f64>,
        sampling: &SamplingSpec,
        applicability_status: ApplicabilityStatus,
        applicability_reasons: Vec<String>,
    ) -> Self {
        let fingerprint_payload = serde_json::json!({
            "model_id": &manifest.model_id,
            "model_version": &manifest.model_version,
            "contract_version": &manifest.contract_version,
            "implementation_version": crate::IMPLEMENTATION_VERSION,
            "formulation_id": formulation_id,
            "enabled_effects": enabled_effects,
            "effective_parameters_si": effective_parameters_si,
            "sampling": sampling,
        });
        let mut hasher = Sha256::new();
        hasher.update(fingerprint_payload.to_string().as_bytes());
        let input_sha256 = format!("{:x}", hasher.finalize());

        Self {
            model_id: manifest.model_id.clone(),
            model_version: manifest.model_version.clone(),
            contract_version: manifest.contract_version.clone(),
            implementation_version: crate::IMPLEMENTATION_VERSION.to_string(),
            formulation_id: formulation_id.to_string(),
            enabled_effects: enabled_effects.to_vec(),
            effective_parameters_si: effective_parameters_si.clone(),
            sampling: sampling.clone(),
            publications: manifest.publications.clone(),
            implementation_validation_status: manifest.implementation_validation_status,
            applicability_status,
            applicability_reasons,
            input_sha256,
        }
    }
}
