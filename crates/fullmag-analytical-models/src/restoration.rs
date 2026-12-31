//! Fail-closed saved analytical model restoration and proven-compatibility migration.
//!
//! Guarantees:
//! - Restoring an existing saved model NEVER falls back to the first model in the
//!   library and NEVER substitutes a default formulation, default physical effects,
//!   or default parameter values for unknown or ambiguous records.
//! - Migration from legacy pre-v2 (`1.0.0`) records is performed ONLY when exact
//!   mathematical and SI parameter equivalence is proven.
//! - All ambiguous, unknown-model, unknown-contract, or unverified legacy records
//!   are classified as `BlockedReadOnly`, preserving their original fields and
//!   existing results read-only while blocking recomputation with an explicit reason.
//! - Record restoration compatibility is strictly separated from implementation
//!   validation status (`ImplementationValidationStatus`) and simulation physical
//!   applicability (`ApplicabilityStatus`).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::manifest::AnalyticalModelManifest;
use crate::models::dispersion::kalinikos_slavin::{
    EFFECT_DIPOLE_EXCHANGE, FORMULATION_DIAGONAL_PARTIAL_PINNING, FORMULATION_DIAGONAL_PINNED,
    FORMULATION_DIAGONAL_UNPINNED, KS_MODEL_ID, KS_MODEL_VERSION,
};
use crate::models::dispersion::kalinikos_slavin_matrix::{
    FORMULATION_MATRIX_UNPINNED, KS_MATRIX_MODEL_ID, KS_MATRIX_MODEL_VERSION,
};
use crate::models::fmr::kittel::{
    FORMULATION_UNIFORM_SATURATED, KITTEL_MODEL_ID, KITTEL_MODEL_VERSION,
};
use crate::quantities::AnalyticalQuantityKind;
use crate::registry::AnalyticalModelRegistry;
use crate::{ANALYTICAL_CONTRACT_VERSION, LEGACY_ANALYTICAL_CONTRACT_VERSION_V1};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SavedModelRecordInput {
    pub model_id: String,
    pub model_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implementation_version: Option<String>,
    pub formulation_id: String,
    #[serde(default)]
    pub enabled_effects: Vec<String>,
    #[serde(default)]
    pub parameters_si: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantity: Option<AnalyticalQuantityKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SavedModelCompatibilityStatus {
    /// Record matches the current contract, model version, formulation, effects, and SI schema.
    Compatible,
    /// Legacy record has mathematically proven 1:1 equivalence to a current contract config.
    ProvenMigration,
    /// Record cannot be safely migrated without guessing; keep original & results read-only and block recompute.
    BlockedReadOnly,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SavedModelCompatibilityReport {
    pub status: SavedModelCompatibilityStatus,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub original_model_id: String,
    pub original_model_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_contract_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated_model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated_model_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated_contract_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated_formulation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated_enabled_effects: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated_parameters_si: Option<BTreeMap<String, f64>>,
}

impl SavedModelCompatibilityReport {
    fn blocked(
        input: &SavedModelRecordInput,
        code: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            status: SavedModelCompatibilityStatus::BlockedReadOnly,
            code: code.into(),
            reason: Some(reason.into()),
            original_model_id: input.model_id.clone(),
            original_model_version: input.model_version.clone(),
            original_contract_version: input.contract_version.clone(),
            migrated_model_id: None,
            migrated_model_version: None,
            migrated_contract_version: None,
            migrated_formulation_id: None,
            migrated_enabled_effects: None,
            migrated_parameters_si: None,
        }
    }

    fn compatible(input: &SavedModelRecordInput, code: impl Into<String>) -> Self {
        Self {
            status: SavedModelCompatibilityStatus::Compatible,
            code: code.into(),
            reason: None,
            original_model_id: input.model_id.clone(),
            original_model_version: input.model_version.clone(),
            original_contract_version: input.contract_version.clone(),
            migrated_model_id: None,
            migrated_model_version: None,
            migrated_contract_version: None,
            migrated_formulation_id: None,
            migrated_enabled_effects: None,
            migrated_parameters_si: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn migrated(
        input: &SavedModelRecordInput,
        code: impl Into<String>,
        reason: impl Into<String>,
        target_model_id: impl Into<String>,
        target_model_version: impl Into<String>,
        target_formulation_id: impl Into<String>,
        target_effects: Vec<String>,
        target_parameters_si: BTreeMap<String, f64>,
    ) -> Self {
        Self {
            status: SavedModelCompatibilityStatus::ProvenMigration,
            code: code.into(),
            reason: Some(reason.into()),
            original_model_id: input.model_id.clone(),
            original_model_version: input.model_version.clone(),
            original_contract_version: input.contract_version.clone(),
            migrated_model_id: Some(target_model_id.into()),
            migrated_model_version: Some(target_model_version.into()),
            migrated_contract_version: Some(ANALYTICAL_CONTRACT_VERSION.to_string()),
            migrated_formulation_id: Some(target_formulation_id.into()),
            migrated_enabled_effects: Some(target_effects),
            migrated_parameters_si: Some(target_parameters_si),
        }
    }
}

fn validate_against_manifest(
    manifest: &AnalyticalModelManifest,
    formulation_id: &str,
    enabled_effects: &[String],
    parameters_si: &BTreeMap<String, f64>,
    quantity: Option<AnalyticalQuantityKind>,
) -> Result<Vec<String>, String> {
    let normalized_effects = manifest
        .validate_composition(formulation_id, enabled_effects)
        .map_err(|e| e.to_string())?;
    manifest
        .resolve_parameters(parameters_si)
        .map_err(|e| e.to_string())?;
    if let Some(qty) = quantity {
        if !manifest.supports_quantity(qty) {
            return Err(format!(
                "model '{}' does not support output quantity '{}'",
                manifest.model_id,
                qty.as_str()
            ));
        }
    }
    if manifest.model_id == KITTEL_MODEL_ID
        && formulation_id == FORMULATION_UNIFORM_SATURATED
        && parameters_si.get("B_ext").is_some_and(|&b| b < 0.0)
    {
        return Err(
            "uniform_saturated requires B_ext >= 0; switch explicitly to smit_beljers_equilibrium"
                .into(),
        );
    }
    Ok(normalized_effects)
}

fn assess_legacy_kittel_v1(
    manifest: &AnalyticalModelManifest,
    input: &SavedModelRecordInput,
) -> SavedModelCompatibilityReport {
    if input.quantity == Some(AnalyticalQuantityKind::EllipticityOfH) {
        return SavedModelCompatibilityReport::blocked(
            input,
            "ambiguous_v1_kittel_ellipticity",
            "Saved fmr.kittel@1.0.0 ellipticity_of_H record is ambiguous between pre-release branch conventions (semi-axis ratio sqrt(B2/B1) vs Verba–Körber LLG ellipticity factor (B1+B2)/(2*sqrt(B1*B2))). Existing results are preserved read-only; recomputation is blocked.",
        );
    }

    match validate_against_manifest(
        manifest,
        &input.formulation_id,
        &input.enabled_effects,
        &input.parameters_si,
        input.quantity,
    ) {
        Ok(normalized_effects) => SavedModelCompatibilityReport::migrated(
            input,
            "migrated_kittel_v1_to_v2",
            "fmr.kittel@1.0.0 shares identical SI parameters and governing f(H)/f0 equations with fmr.kittel@2.0.0 (note: ellipticity_of_H in v2.0.0 uses the canonical Verba–Körber convention).",
            KITTEL_MODEL_ID,
            KITTEL_MODEL_VERSION,
            input.formulation_id.clone(),
            normalized_effects,
            input.parameters_si.clone(),
        ),
        Err(err) => SavedModelCompatibilityReport::blocked(
            input,
            "incompatible_v1_kittel",
            format!(
                "Saved fmr.kittel@1.0.0 configuration cannot be verified against fmr.kittel@2.0.0 ({err}). Existing record and results are preserved read-only; recomputation is blocked."
            ),
        ),
    }
}

fn param_is_absent_or_zero(params: &BTreeMap<String, f64>, key: &str) -> bool {
    params
        .get(key)
        .is_none_or(|&v| v.is_finite() && v.abs() <= 1e-18)
}

fn assess_legacy_kalinikos_slavin_v1(
    registry: &AnalyticalModelRegistry,
    ks_manifest: &AnalyticalModelManifest,
    input: &SavedModelRecordInput,
) -> SavedModelCompatibilityReport {
    const LEGACY_3241_ONLY_KEYS: [&str; 4] = ["thickness", "D_int", "n_modes", "pinning_parameter"];
    const CANONICAL_3255_ONLY_KEYS: [&str; 3] = ["thickness_m", "D_ind", "Ks_surf"];

    let has_3241_keys = LEGACY_3241_ONLY_KEYS
        .iter()
        .any(|k| input.parameters_si.contains_key(*k));
    let has_3255_keys = CANONICAL_3255_ONLY_KEYS
        .iter()
        .any(|k| input.parameters_si.contains_key(*k));

    if has_3241_keys && has_3255_keys {
        return SavedModelCompatibilityReport::blocked(
            input,
            "incompatible_v1_kalinikos_slavin",
            "Saved dispersion.kalinikos_slavin@1.0.0 mixes incompatible 3241 and 3255 parameter keys; original record is preserved read-only and recomputation is blocked.",
        );
    }

    // Signature A: 3255 diagonal v1 formulations (`diagonal_unpinned`, `diagonal_pinned`, `diagonal_partial_pinning`)
    if matches!(
        input.formulation_id.as_str(),
        FORMULATION_DIAGONAL_UNPINNED
            | FORMULATION_DIAGONAL_PINNED
            | FORMULATION_DIAGONAL_PARTIAL_PINNING
    ) {
        if has_3241_keys {
            return SavedModelCompatibilityReport::blocked(
                input,
                "incompatible_v1_kalinikos_slavin",
                "Saved dispersion.kalinikos_slavin@1.0.0 combines a v2-style formulation with legacy 3241 parameter names; recomputation is blocked.",
            );
        }
        return match validate_against_manifest(
            ks_manifest,
            &input.formulation_id,
            &input.enabled_effects,
            &input.parameters_si,
            input.quantity,
        ) {
            Ok(normalized_effects) => SavedModelCompatibilityReport::migrated(
                input,
                "migrated_ks_3255_v1_to_v2",
                "dispersion.kalinikos_slavin@1.0.0 (3255 diagonal schema) has identical equations and SI parameter schema in v2.0.0.",
                KS_MODEL_ID,
                KS_MODEL_VERSION,
                input.formulation_id.clone(),
                normalized_effects,
                input.parameters_si.clone(),
            ),
            Err(err) => SavedModelCompatibilityReport::blocked(
                input,
                "incompatible_v1_kalinikos_slavin",
                format!(
                    "Saved dispersion.kalinikos_slavin@1.0.0 failed strict validation ({err}); original record is preserved read-only."
                ),
            ),
        };
    }

    // Signatures B & C: 3241 legacy KS (`diagonal` or `multimode_matrix`).
    // Migrate ONLY the mathematically proven unpinned dipole+exchange subset without
    // ambiguous phenomenological pinning_parameter, DMI sign conventions, or oblique/anisotropy keys.
    if input.formulation_id == "diagonal" || input.formulation_id == "multimode_matrix" {
        if has_3255_keys {
            return SavedModelCompatibilityReport::blocked(
                input,
                "incompatible_v1_kalinikos_slavin",
                "Saved dispersion.kalinikos_slavin@1.0.0 mixes legacy 3241 formulation with 3255 parameter keys; recomputation is blocked.",
            );
        }

        const ALLOWED_3241_KEYS: [&str; 13] = [
            "Ms",
            "Aex",
            "gamma_over_2pi",
            "B_ext",
            "thickness",
            "propagation_angle_deg",
            "field_polar_angle_deg",
            "Ku_perp",
            "D_int",
            "D_bulk",
            "pinning_parameter",
            "mode_index",
            "n_modes",
        ];
        if let Some(unknown_key) = input
            .parameters_si
            .keys()
            .find(|k| !ALLOWED_3241_KEYS.contains(&k.as_str()))
        {
            return SavedModelCompatibilityReport::blocked(
                input,
                "incompatible_v1_kalinikos_slavin",
                format!(
                    "Saved dispersion.kalinikos_slavin@1.0.0 contains unrecognized parameter '{unknown_key}'; recomputation is blocked."
                ),
            );
        }

        let effects_set: BTreeSet<&str> = input.enabled_effects.iter().map(String::as_str).collect();
        let has_unproven_effect = effects_set
            .iter()
            .any(|eff| *eff != "dipolar" && *eff != "exchange");
        if has_unproven_effect {
            return SavedModelCompatibilityReport::blocked(
                input,
                "incompatible_v1_kalinikos_slavin",
                "Saved 3241 dispersion.kalinikos_slavin@1.0.0 enables effects (such as phenomenological surface_pinning, interfacial/bulk DMI, uniaxial anisotropy, or oblique field) without a proven lossless 1:1 mapping to v2 parameters. Original configuration and results are preserved read-only; recomputation is blocked.",
            );
        }
        if !effects_set.contains("dipolar") {
            return SavedModelCompatibilityReport::blocked(
                input,
                "incompatible_v1_kalinikos_slavin",
                "Saved 3241 dispersion.kalinikos_slavin@1.0.0 disables dipolar interaction, which has no proven 1:1 formulation in dispersion.kalinikos_slavin@2.0.0; original record is preserved read-only.",
            );
        }
        if !param_is_absent_or_zero(&input.parameters_si, "pinning_parameter")
            || !param_is_absent_or_zero(&input.parameters_si, "D_int")
            || !param_is_absent_or_zero(&input.parameters_si, "D_bulk")
            || !param_is_absent_or_zero(&input.parameters_si, "Ku_perp")
        {
            return SavedModelCompatibilityReport::blocked(
                input,
                "incompatible_v1_kalinikos_slavin",
                "Saved 3241 dispersion.kalinikos_slavin@1.0.0 carries non-zero pinning_parameter, DMI, or anisotropy parameters that cannot be migrated without ambiguity; original record is preserved read-only.",
            );
        }
        if let Some(&theta_h) = input.parameters_si.get("field_polar_angle_deg") {
            if !theta_h.is_finite() || (theta_h - 90.0).abs() > 1e-9 {
                return SavedModelCompatibilityReport::blocked(
                    input,
                    "incompatible_v1_kalinikos_slavin",
                    "Saved 3241 dispersion.kalinikos_slavin@1.0.0 specifies an oblique field_polar_angle_deg without proven v2 equilibrium parity; original record is preserved read-only.",
                );
            }
        }
        if let Some(&mode_idx) = input.parameters_si.get("mode_index") {
            if !mode_idx.is_finite() || mode_idx.abs() > 1e-9 {
                return SavedModelCompatibilityReport::blocked(
                    input,
                    "incompatible_v1_kalinikos_slavin",
                    "Saved 3241 dispersion.kalinikos_slavin@1.0.0 stores non-zero mode_index inside parameters_si rather than sampling; original record is preserved read-only.",
                );
            }
        }
        let Some(&thickness) = input.parameters_si.get("thickness") else {
            return SavedModelCompatibilityReport::blocked(
                input,
                "incompatible_v1_kalinikos_slavin",
                "Saved 3241 dispersion.kalinikos_slavin@1.0.0 is missing explicit SI 'thickness'; refusing to substitute default film thickness.",
            );
        };
        if !thickness.is_finite() || thickness <= 0.0 {
            return SavedModelCompatibilityReport::blocked(
                input,
                "incompatible_v1_kalinikos_slavin",
                "Saved 3241 dispersion.kalinikos_slavin@1.0.0 has invalid 'thickness' value.",
            );
        }

        let mut mapped_params = BTreeMap::new();
        for key in ["Ms", "Aex", "gamma_over_2pi", "B_ext", "propagation_angle_deg"] {
            if let Some(&v) = input.parameters_si.get(key) {
                mapped_params.insert(key.to_string(), v);
            }
        }
        mapped_params.insert("thickness_m".to_string(), thickness);

        if input.formulation_id == "diagonal" {
            if let Some(&n_modes) = input.parameters_si.get("n_modes") {
                if !n_modes.is_finite() || (n_modes - 1.0).abs() > 1e-9 {
                    return SavedModelCompatibilityReport::blocked(
                        input,
                        "incompatible_v1_kalinikos_slavin",
                        "Saved 3241 diagonal KS record specifies n_modes != 1; original record is preserved read-only.",
                    );
                }
            }
            let target_effects = if effects_set.contains("exchange") {
                vec![EFFECT_DIPOLE_EXCHANGE.to_string()]
            } else {
                Vec::new()
            };
            return match validate_against_manifest(
                ks_manifest,
                FORMULATION_DIAGONAL_UNPINNED,
                &target_effects,
                &mapped_params,
                input.quantity,
            ) {
                Ok(normalized) => SavedModelCompatibilityReport::migrated(
                    input,
                    "migrated_ks_3241_diagonal_unpinned_to_v2",
                    "Proven 1:1 migration from 3241 unpinned diagonal KS (thickness -> thickness_m, dipolar/exchange -> dipole_exchange) to dispersion.kalinikos_slavin@2.0.0.",
                    KS_MODEL_ID,
                    KS_MODEL_VERSION,
                    FORMULATION_DIAGONAL_UNPINNED,
                    normalized,
                    mapped_params,
                ),
                Err(err) => SavedModelCompatibilityReport::blocked(
                    input,
                    "incompatible_v1_kalinikos_slavin",
                    format!(
                        "Mapped 3241 diagonal KS failed validation ({err}); original record is preserved read-only."
                    ),
                ),
            };
        }

        // Signature C: 3241 `multimode_matrix` unpinned dipole+exchange -> `dispersion.kalinikos_slavin_matrix@1.0.0`
        if !effects_set.contains("exchange") {
            return SavedModelCompatibilityReport::blocked(
                input,
                "incompatible_v1_kalinikos_slavin",
                "Saved 3241 multimode_matrix KS disables exchange, which cannot map losslessly to dispersion.kalinikos_slavin_matrix; original record is preserved read-only.",
            );
        }
        let Some(&n_modes_f) = input.parameters_si.get("n_modes") else {
            return SavedModelCompatibilityReport::blocked(
                input,
                "incompatible_v1_kalinikos_slavin",
                "Saved 3241 multimode_matrix KS is missing explicit 'n_modes'; refusing to substitute default basis size.",
            );
        };
        if !n_modes_f.is_finite()
            || (n_modes_f - n_modes_f.round()).abs() > 1e-9
            || !(2.0..=16.0).contains(&n_modes_f)
        {
            return SavedModelCompatibilityReport::blocked(
                input,
                "incompatible_v1_kalinikos_slavin",
                "Saved 3241 multimode_matrix KS has out-of-range 'n_modes' (requires integer 2..=16); original record is preserved read-only.",
            );
        }
        mapped_params.insert("basis_modes".to_string(), n_modes_f.round());

        let Ok(matrix_model) = registry.get(KS_MATRIX_MODEL_ID) else {
            return SavedModelCompatibilityReport::blocked(
                input,
                "missing_migration_target",
                "Target model 'dispersion.kalinikos_slavin_matrix' is not registered in this build.",
            );
        };
        let matrix_manifest = matrix_model.manifest();
        return match validate_against_manifest(
            &matrix_manifest,
            FORMULATION_MATRIX_UNPINNED,
            &[],
            &mapped_params,
            input.quantity,
        ) {
            Ok(normalized) => SavedModelCompatibilityReport::migrated(
                input,
                "migrated_ks_3241_matrix_unpinned_to_matrix_v1",
                "Proven 1:1 migration from 3241 unpinned multimode_matrix KS (thickness -> thickness_m, n_modes -> basis_modes) to dispersion.kalinikos_slavin_matrix@1.0.0 (matrix_unpinned).",
                KS_MATRIX_MODEL_ID,
                KS_MATRIX_MODEL_VERSION,
                FORMULATION_MATRIX_UNPINNED,
                normalized,
                mapped_params,
            ),
            Err(err) => SavedModelCompatibilityReport::blocked(
                input,
                "incompatible_v1_kalinikos_slavin",
                format!(
                    "Mapped 3241 multimode_matrix KS failed validation ({err}); original record is preserved read-only."
                ),
            ),
        };
    }

    SavedModelCompatibilityReport::blocked(
        input,
        "incompatible_v1_kalinikos_slavin",
        format!(
            "Unrecognized formulation '{}' on saved dispersion.kalinikos_slavin@1.0.0; refusing to substitute a default formulation. Original record and results are preserved read-only.",
            input.formulation_id
        ),
    )
}

/// Fail-closed compatibility assessment for any saved analytical model record across
/// `My Models` (SQLite), project/scene definitions, sidecar documents, and Python API.
pub fn assess_saved_model_record(
    registry: &AnalyticalModelRegistry,
    input: &SavedModelRecordInput,
) -> SavedModelCompatibilityReport {
    if let Some(ref cv) = input.contract_version {
        let trimmed = cv.trim();
        if !trimmed.is_empty()
            && trimmed != ANALYTICAL_CONTRACT_VERSION
            && trimmed != LEGACY_ANALYTICAL_CONTRACT_VERSION_V1
        {
            return SavedModelCompatibilityReport::blocked(
                input,
                "unknown_contract_version",
                format!(
                    "Saved contract_version '{trimmed}' is unrecognized or newer than '{ANALYTICAL_CONTRACT_VERSION}'. Original configuration and existing results are preserved read-only; recomputation is blocked."
                ),
            );
        }
    }

    let Ok(model) = registry.get(&input.model_id) else {
        return SavedModelCompatibilityReport::blocked(
            input,
            "unknown_model_id",
            format!(
                "Model '{}' is not registered in this Fullmag build. Refusing to substitute another model; original configuration and existing results are preserved read-only.",
                input.model_id
            ),
        );
    };
    let manifest = model.manifest();

    if input.model_version == manifest.model_version {
        return match validate_against_manifest(
            &manifest,
            &input.formulation_id,
            &input.enabled_effects,
            &input.parameters_si,
            input.quantity,
        ) {
            Ok(_) => SavedModelCompatibilityReport::compatible(input, "exact_match"),
            Err(err) => SavedModelCompatibilityReport::blocked(
                input,
                "invalid_saved_configuration",
                format!(
                    "Saved configuration for '{}@{}' is invalid ({err}). Refusing to substitute defaults; original record and results are preserved read-only.",
                    input.model_id, input.model_version
                ),
            ),
        };
    }

    if input.model_id == KITTEL_MODEL_ID && input.model_version == "1.0.0" {
        return assess_legacy_kittel_v1(&manifest, input);
    }

    if input.model_id == KS_MODEL_ID && input.model_version == "1.0.0" {
        return assess_legacy_kalinikos_slavin_v1(registry, &manifest, input);
    }

    SavedModelCompatibilityReport::blocked(
        input,
        "unsupported_model_version",
        format!(
            "Saved model '{}@{}' does not match current version '{}' and has no proven migration rule. Original record and existing results are preserved read-only; recomputation is blocked.",
            input.model_id, input.model_version, manifest.model_version
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quantities::{AxisSamplingSpec, EvaluateRequest, EvaluatedQuantityPayload, SamplingSpec};

    #[test]
    fn unknown_model_and_unknown_contract_are_blocked_without_substitution() {
        let registry = AnalyticalModelRegistry::new_builtin();
        let unknown_model = assess_saved_model_record(
            &registry,
            &SavedModelRecordInput {
                model_id: "custom.unregistered_model".into(),
                model_version: "1.0.0".into(),
                contract_version: Some(ANALYTICAL_CONTRACT_VERSION.into()),
                implementation_version: None,
                formulation_id: "default".into(),
                enabled_effects: vec![],
                parameters_si: BTreeMap::new(),
                quantity: Some(AnalyticalQuantityKind::FOfK),
            },
        );
        assert_eq!(
            unknown_model.status,
            SavedModelCompatibilityStatus::BlockedReadOnly
        );
        assert_eq!(unknown_model.code, "unknown_model_id");
        assert!(unknown_model.migrated_model_id.is_none());

        let unknown_contract = assess_saved_model_record(
            &registry,
            &SavedModelRecordInput {
                model_id: KITTEL_MODEL_ID.into(),
                model_version: KITTEL_MODEL_VERSION.into(),
                contract_version: Some("fullmag.analytical_model_contract.v99".into()),
                implementation_version: None,
                formulation_id: FORMULATION_UNIFORM_SATURATED.into(),
                enabled_effects: vec!["demagnetization_shape".into()],
                parameters_si: BTreeMap::from([("Ms".into(), 140e3), ("B_ext".into(), 0.1)]),
                quantity: Some(AnalyticalQuantityKind::FOfH),
            },
        );
        assert_eq!(
            unknown_contract.status,
            SavedModelCompatibilityStatus::BlockedReadOnly
        );
        assert_eq!(unknown_contract.code, "unknown_contract_version");
    }

    #[test]
    fn kittel_v1_migrates_f_of_h_and_blocks_ambiguous_ellipticity() {
        let registry = AnalyticalModelRegistry::new_builtin();
        let base_params = BTreeMap::from([("Ms".into(), 140e3), ("B_ext".into(), 0.1)]);

        let ok_fh = assess_saved_model_record(
            &registry,
            &SavedModelRecordInput {
                model_id: KITTEL_MODEL_ID.into(),
                model_version: "1.0.0".into(),
                contract_version: None,
                implementation_version: Some("fullmag-analytical-models/0.1.0".into()),
                formulation_id: FORMULATION_UNIFORM_SATURATED.into(),
                enabled_effects: vec!["demagnetization_shape".into()],
                parameters_si: base_params.clone(),
                quantity: Some(AnalyticalQuantityKind::FOfH),
            },
        );
        assert_eq!(
            ok_fh.status,
            SavedModelCompatibilityStatus::ProvenMigration
        );
        assert_eq!(ok_fh.migrated_model_version.as_deref(), Some("2.0.0"));

        let blocked_ellip = assess_saved_model_record(
            &registry,
            &SavedModelRecordInput {
                model_id: KITTEL_MODEL_ID.into(),
                model_version: "1.0.0".into(),
                contract_version: None,
                implementation_version: Some("fullmag-analytical-models/0.1.0".into()),
                formulation_id: FORMULATION_UNIFORM_SATURATED.into(),
                enabled_effects: vec!["demagnetization_shape".into()],
                parameters_si: base_params,
                quantity: Some(AnalyticalQuantityKind::EllipticityOfH),
            },
        );
        assert_eq!(
            blocked_ellip.status,
            SavedModelCompatibilityStatus::BlockedReadOnly
        );
        assert_eq!(blocked_ellip.code, "ambiguous_v1_kittel_ellipticity");
    }

    #[test]
    fn kalinikos_slavin_v1_distinguishes_3255_3241_proven_and_3241_ambiguous_records() {
        let registry = AnalyticalModelRegistry::new_builtin();

        // 1. 3255 diagonal v1 -> proven migration to 2.0.0
        let ks_3255 = assess_saved_model_record(
            &registry,
            &SavedModelRecordInput {
                model_id: KS_MODEL_ID.into(),
                model_version: "1.0.0".into(),
                contract_version: None,
                implementation_version: Some("fullmag-analytical-models/0.1.0".into()),
                formulation_id: FORMULATION_DIAGONAL_UNPINNED.into(),
                enabled_effects: vec![EFFECT_DIPOLE_EXCHANGE.into()],
                parameters_si: BTreeMap::from([
                    ("Ms".into(), 800e3),
                    ("Aex".into(), 13e-12),
                    ("B_ext".into(), 0.1),
                    ("thickness_m".into(), 50e-9),
                ]),
                quantity: Some(AnalyticalQuantityKind::FOfK),
            },
        );
        assert_eq!(ks_3255.status, SavedModelCompatibilityStatus::ProvenMigration);
        assert_eq!(ks_3255.migrated_model_id.as_deref(), Some(KS_MODEL_ID));
        assert_eq!(ks_3255.migrated_model_version.as_deref(), Some("2.0.0"));

        // 2. 3241 unpinned multimode_matrix -> proven migration to dispersion.kalinikos_slavin_matrix@1.0.0
        let ks_3241_matrix_ok = assess_saved_model_record(
            &registry,
            &SavedModelRecordInput {
                model_id: KS_MODEL_ID.into(),
                model_version: "1.0.0".into(),
                contract_version: None,
                implementation_version: Some("fullmag-analytical-models/0.1.0".into()),
                formulation_id: "multimode_matrix".into(),
                enabled_effects: vec!["exchange".into(), "dipolar".into()],
                parameters_si: BTreeMap::from([
                    ("Ms".into(), 800e3),
                    ("Aex".into(), 13e-12),
                    ("B_ext".into(), 0.1),
                    ("thickness".into(), 100e-9),
                    ("n_modes".into(), 4.0),
                    ("propagation_angle_deg".into(), 90.0),
                ]),
                quantity: Some(AnalyticalQuantityKind::FOfK),
            },
        );
        assert_eq!(
            ks_3241_matrix_ok.status,
            SavedModelCompatibilityStatus::ProvenMigration
        );
        assert_eq!(
            ks_3241_matrix_ok.migrated_model_id.as_deref(),
            Some(KS_MATRIX_MODEL_ID)
        );
        assert_eq!(
            ks_3241_matrix_ok.migrated_formulation_id.as_deref(),
            Some(FORMULATION_MATRIX_UNPINNED)
        );
        let eval_matrix = registry
            .evaluate(
                ks_3241_matrix_ok.migrated_model_id.as_deref().unwrap(),
                &EvaluateRequest {
                    formulation_id: ks_3241_matrix_ok
                        .migrated_formulation_id
                        .clone()
                        .unwrap(),
                    enabled_effects: ks_3241_matrix_ok
                        .migrated_enabled_effects
                        .clone()
                        .unwrap(),
                    parameters_si: ks_3241_matrix_ok.migrated_parameters_si.clone().unwrap(),
                    quantity: AnalyticalQuantityKind::FOfK,
                    sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 5e6,
                            samples: 2,
                            explicit_values: Some(vec![0.0, 5e6]),
                        }),
                        ..Default::default()
                    },
                    simulation_context: None,
                },
            )
            .expect("migrated 3241 unpinned matrix evaluates cleanly");
        assert!(matches!(
            eval_matrix.payload,
            EvaluatedQuantityPayload::Curve1D { .. }
        ));

        // 3. 3241 KS with phenomenological surface_pinning or D_int -> strictly BlockedReadOnly!
        let ks_3241_pinning_blocked = assess_saved_model_record(
            &registry,
            &SavedModelRecordInput {
                model_id: KS_MODEL_ID.into(),
                model_version: "1.0.0".into(),
                contract_version: None,
                implementation_version: Some("fullmag-analytical-models/0.1.0".into()),
                formulation_id: "multimode_matrix".into(),
                enabled_effects: vec![
                    "exchange".into(),
                    "dipolar".into(),
                    "surface_pinning".into(),
                ],
                parameters_si: BTreeMap::from([
                    ("Ms".into(), 800e3),
                    ("Aex".into(), 13e-12),
                    ("B_ext".into(), 0.1),
                    ("thickness".into(), 100e-9),
                    ("n_modes".into(), 4.0),
                    ("pinning_parameter".into(), 0.5),
                ]),
                quantity: Some(AnalyticalQuantityKind::FOfK),
            },
        );
        assert_eq!(
            ks_3241_pinning_blocked.status,
            SavedModelCompatibilityStatus::BlockedReadOnly
        );
        assert_eq!(
            ks_3241_pinning_blocked.code,
            "incompatible_v1_kalinikos_slavin"
        );

        let ks_3241_dmi_blocked = assess_saved_model_record(
            &registry,
            &SavedModelRecordInput {
                model_id: KS_MODEL_ID.into(),
                model_version: "1.0.0".into(),
                contract_version: None,
                implementation_version: Some("fullmag-analytical-models/0.1.0".into()),
                formulation_id: "diagonal".into(),
                enabled_effects: vec![
                    "exchange".into(),
                    "dipolar".into(),
                    "interfacial_dmi".into(),
                ],
                parameters_si: BTreeMap::from([
                    ("Ms".into(), 1200e3),
                    ("Aex".into(), 15e-12),
                    ("B_ext".into(), 0.2),
                    ("thickness".into(), 20e-9),
                    ("D_int".into(), 1.2e-3),
                ]),
                quantity: Some(AnalyticalQuantityKind::FOfK),
            },
        );
        assert_eq!(
            ks_3241_dmi_blocked.status,
            SavedModelCompatibilityStatus::BlockedReadOnly
        );
    }

    #[test]
    fn proven_3241_ks_migrations_match_closed_form_equations_to_1e_11() {
        let registry = AnalyticalModelRegistry::new_builtin();
        let ms = 800.0e3_f64;
        let aex = 13.0e-12_f64;
        let b_ext = 0.1_f64;
        let d = 50.0e-9_f64;
        let gamma = crate::models::fmr::kittel::DEFAULT_GAMMA_OVER_2PI_HZ_PER_T;
        let mu0 = crate::models::fmr::kittel::MU0;

        // 1. 3241 unpinned diagonal KS -> 3255 KS v2.0.0 numerical parity (< 1e-11)
        let diag_report = assess_saved_model_record(
            &registry,
            &SavedModelRecordInput {
                model_id: KS_MODEL_ID.into(),
                model_version: "1.0.0".into(),
                contract_version: None,
                implementation_version: Some("fullmag-analytical-models/0.1.0".into()),
                formulation_id: "diagonal".into(),
                enabled_effects: vec!["exchange".into(), "dipolar".into()],
                parameters_si: BTreeMap::from([
                    ("Ms".into(), ms),
                    ("Aex".into(), aex),
                    ("gamma_over_2pi".into(), gamma),
                    ("B_ext".into(), b_ext),
                    ("thickness".into(), d),
                    ("propagation_angle_deg".into(), 90.0),
                ]),
                quantity: Some(AnalyticalQuantityKind::FOfK),
            },
        );
        assert_eq!(diag_report.status, SavedModelCompatibilityStatus::ProvenMigration);
        let k_vals = vec![0.0_f64, 2.0e6, 10.0e6, 25.0e6];
        let diag_eval = registry
            .evaluate(
                diag_report.migrated_model_id.as_deref().unwrap(),
                &EvaluateRequest {
                    formulation_id: diag_report.migrated_formulation_id.clone().unwrap(),
                    enabled_effects: diag_report.migrated_enabled_effects.clone().unwrap(),
                    parameters_si: diag_report.migrated_parameters_si.clone().unwrap(),
                    quantity: AnalyticalQuantityKind::FOfK,
                    sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 25.0e6,
                            samples: k_vals.len(),
                            explicit_values: Some(k_vals.clone()),
                        }),
                        propagation_angle_rad: Some(std::f64::consts::FRAC_PI_2),
                        mode_index: Some(0),
                        max_modes: Some(1),
                        ..Default::default()
                    },
                    simulation_context: None,
                },
            )
            .unwrap();
        let EvaluatedQuantityPayload::Curve1D { branches, .. } = diag_eval.payload else {
            panic!("expected Curve1D");
        };
        let b0 = &branches[0];
        let alpha_ex = 2.0 * aex / (mu0 * ms * ms);
        let b_m = mu0 * ms;
        for (i, &k) in k_vals.iter().enumerate() {
            let kd = k * d;
            let p00 = if kd < 1e-9 {
                0.0
            } else {
                1.0 - (1.0 - (-kd).exp()) / kd
            };
            let b_ex = b_m * alpha_ex * k * k;
            // Exact 3241 unpinned DE Eq. (45) formula
            let expected_f = gamma * ((b_ext + b_ex + b_m * (1.0 - p00)) * (b_ext + b_ex + b_m * p00)).sqrt();
            let rel_err = (b0.y_si[i] - expected_f).abs() / expected_f.max(1.0);
            assert!(
                rel_err < 1e-11,
                "3241 diagonal migration mismatch at k={k}: got {}, expected {}, rel_err={rel_err}",
                b0.y_si[i],
                expected_f
            );
        }

        // 2. 3241 unpinned multimode_matrix (n_modes=4) -> dispersion.kalinikos_slavin_matrix@1.0.0 k=0 parity (< 1e-11)
        let mat_report = assess_saved_model_record(
            &registry,
            &SavedModelRecordInput {
                model_id: KS_MODEL_ID.into(),
                model_version: "1.0.0".into(),
                contract_version: None,
                implementation_version: Some("fullmag-analytical-models/0.1.0".into()),
                formulation_id: "multimode_matrix".into(),
                enabled_effects: vec!["exchange".into(), "dipolar".into()],
                parameters_si: BTreeMap::from([
                    ("Ms".into(), ms),
                    ("Aex".into(), aex),
                    ("gamma_over_2pi".into(), gamma),
                    ("B_ext".into(), b_ext),
                    ("thickness".into(), 100.0e-9),
                    ("n_modes".into(), 4.0),
                    ("propagation_angle_deg".into(), 90.0),
                ]),
                quantity: Some(AnalyticalQuantityKind::FOfK),
            },
        );
        assert_eq!(mat_report.status, SavedModelCompatibilityStatus::ProvenMigration);
        let mat_eval = registry
            .evaluate(
                mat_report.migrated_model_id.as_deref().unwrap(),
                &EvaluateRequest {
                    formulation_id: mat_report.migrated_formulation_id.clone().unwrap(),
                    enabled_effects: mat_report.migrated_enabled_effects.clone().unwrap(),
                    parameters_si: mat_report.migrated_parameters_si.clone().unwrap(),
                    quantity: AnalyticalQuantityKind::FOfK,
                    sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 0.0,
                            samples: 1,
                            explicit_values: Some(vec![0.0]),
                        }),
                        propagation_angle_rad: Some(std::f64::consts::FRAC_PI_2),
                        max_modes: Some(4),
                        ..Default::default()
                    },
                    simulation_context: None,
                },
            )
            .unwrap();
        let EvaluatedQuantityPayload::Curve1D { branches: mat_branches, .. } = mat_eval.payload else {
            panic!("expected Curve1D");
        };
        assert_eq!(mat_branches.len(), 4);
        for (n, br) in mat_branches.iter().enumerate() {
            let kn = (n as f64) * std::f64::consts::PI / 100.0e-9;
            let b_ex_n = b_m * alpha_ex * kn * kn;
            let expected_fn = gamma * ((b_ext + b_ex_n) * (b_ext + b_ex_n + b_m)).sqrt();
            let rel_err = (br.y_si[0] - expected_fn).abs() / expected_fn.max(1.0);
            assert!(
                rel_err < 1e-11,
                "3241 matrix k=0 PSSW n={n} mismatch: got {}, expected {}, rel_err={rel_err}",
                br.y_si[0],
                expected_fn
            );
        }
    }
}
