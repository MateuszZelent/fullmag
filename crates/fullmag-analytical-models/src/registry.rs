//! Versioned Analytical Model Library registry.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::compatibility::{SimulationApplicabilityReport, SimulationContextMetadata};
use crate::fitting::{
    run_model_fit, run_model_validate, FitRequest, FitResult, ValidateRequest, ValidateResult,
};
use crate::manifest::{AnalyticalModelError, AnalyticalModelManifest};
use crate::models::coupled::saf_bilayer::SafBilayerModel;
use crate::models::damping::gilbert::GilbertDampingModel;
use crate::models::damping::two_magnon_arias_mills::TwoMagnonAriasMillsModel;
use crate::models::dispersion::damon_eshbach::DamonEshbachModel;
use crate::models::dispersion::exchange_only::ExchangeOnlyModel;
use crate::models::dispersion::herring_kittel::HerringKittelModel;
use crate::models::dispersion::kalinikos_slavin::KalinikosSlavinModel;
use crate::models::dispersion::kalinikos_slavin_matrix::KalinikosSlavinMatrixModel;
use crate::models::fmr::kittel::KittelModel;
use crate::models::textures::thiele_vortex_gyration::ThieleVortexGyrationModel;
use crate::quantities::{AnalyticalQuantityKind, EvaluateRequest, EvaluateResult};

pub trait AnalyticalModel: Send + Sync {
    fn manifest(&self) -> AnalyticalModelManifest;

    fn evaluate(&self, request: &EvaluateRequest) -> Result<EvaluateResult, AnalyticalModelError>;

    fn assess_applicability(
        &self,
        formulation_id: &str,
        enabled_effects: &[String],
        parameters_si: &BTreeMap<String, f64>,
        context: Option<&SimulationContextMetadata>,
    ) -> SimulationApplicabilityReport;
}

pub struct AnalyticalModelRegistry {
    models: BTreeMap<String, Arc<dyn AnalyticalModel>>,
}

impl Default for AnalyticalModelRegistry {
    fn default() -> Self {
        Self::new_builtin()
    }
}

impl AnalyticalModelRegistry {
    /// Builds the default registry containing all 10 built-in scientific models
    /// (Stage 1B Kittel, Stage 1F Kalinikos–Slavin diagonal, and all 8 Stage 2 models).
    pub fn new_builtin() -> Self {
        let mut registry = Self {
            models: BTreeMap::new(),
        };
        registry.register(Arc::new(KittelModel));
        registry.register(Arc::new(KalinikosSlavinModel));
        registry.register(Arc::new(KalinikosSlavinMatrixModel));
        registry.register(Arc::new(DamonEshbachModel));
        registry.register(Arc::new(HerringKittelModel));
        registry.register(Arc::new(ExchangeOnlyModel));
        registry.register(Arc::new(SafBilayerModel));
        registry.register(Arc::new(GilbertDampingModel));
        registry.register(Arc::new(TwoMagnonAriasMillsModel));
        registry.register(Arc::new(ThieleVortexGyrationModel));
        registry
    }

    pub fn register(&mut self, model: Arc<dyn AnalyticalModel>) {
        let id = model.manifest().model_id;
        self.models.insert(id, model);
    }

    pub fn get(&self, model_id: &str) -> Result<&Arc<dyn AnalyticalModel>, AnalyticalModelError> {
        self.models.get(model_id).ok_or_else(|| {
            AnalyticalModelError::NotFound(format!("analytical model '{model_id}' not found"))
        })
    }

    pub fn list_manifests(&self) -> Vec<AnalyticalModelManifest> {
        self.models.values().map(|m| m.manifest()).collect()
    }

    pub fn models_producing(&self, quantity: AnalyticalQuantityKind) -> Vec<AnalyticalModelManifest> {
        self.models
            .values()
            .map(|m| m.manifest())
            .filter(|manifest| manifest.supports_quantity(quantity))
            .collect()
    }

    pub fn evaluate(
        &self,
        model_id: &str,
        request: &EvaluateRequest,
    ) -> Result<EvaluateResult, AnalyticalModelError> {
        self.get(model_id)?.evaluate(request)
    }

    pub fn fit(
        &self,
        model_id: &str,
        request: &FitRequest,
    ) -> Result<FitResult, AnalyticalModelError> {
        let model = self.get(model_id)?;
        run_model_fit(model.as_ref(), request)
    }

    pub fn validate(
        &self,
        model_id: &str,
        request: &ValidateRequest,
    ) -> Result<ValidateResult, AnalyticalModelError> {
        let model = self.get(model_id)?;
        run_model_validate(model.as_ref(), request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quantities::EvaluatedQuantityPayload;

    #[test]
    fn builtin_registry_exposes_all_ten_models_with_exact_quantity_routing() {
        let reg = AnalyticalModelRegistry::new_builtin();
        let manifests = reg.list_manifests();
        let expected_ids = [
            "coupled.saf_bilayer",
            "damping.gilbert",
            "damping.two_magnon_arias_mills",
            "dispersion.damon_eshbach",
            "dispersion.exchange_only",
            "dispersion.herring_kittel",
            "dispersion.kalinikos_slavin",
            "dispersion.kalinikos_slavin_matrix",
            "fmr.kittel",
            "textures.thiele_vortex_gyration",
        ];
        let actual_ids: Vec<&str> = manifests.iter().map(|m| m.model_id.as_str()).collect();
        assert_eq!(actual_ids, expected_ids);

        let ids_of = |q: AnalyticalQuantityKind| -> Vec<String> {
            reg.models_producing(q)
                .into_iter()
                .map(|m| m.model_id)
                .collect()
        };

        // f(H): Kittel + SAF Bilayer
        let f_h = ids_of(AnalyticalQuantityKind::FOfH);
        assert!(f_h.contains(&"fmr.kittel".to_string()));
        assert!(f_h.contains(&"coupled.saf_bilayer".to_string()));
        assert!(!f_h.contains(&"dispersion.kalinikos_slavin".to_string()));
        assert!(!f_h.contains(&"damping.gilbert".to_string()));

        // f(k): all 5 dispersion models + SAF Bilayer (NOT Kittel, Gilbert, TMS, Thiele)
        let f_k = ids_of(AnalyticalQuantityKind::FOfK);
        for id in [
            "dispersion.kalinikos_slavin",
            "dispersion.kalinikos_slavin_matrix",
            "dispersion.damon_eshbach",
            "dispersion.herring_kittel",
            "dispersion.exchange_only",
            "coupled.saf_bilayer",
        ] {
            assert!(f_k.contains(&id.to_string()), "expected {id} in f_of_k");
        }
        assert!(!f_k.contains(&"fmr.kittel".to_string()));
        assert!(!f_k.contains(&"damping.gilbert".to_string()));
        assert!(!f_k.contains(&"textures.thiele_vortex_gyration".to_string()));

        // delta_f_of_f: Gilbert + Two-Magnon Arias-Mills only
        let df = ids_of(AnalyticalQuantityKind::DeltaFOfF);
        assert_eq!(
            df,
            vec![
                "damping.gilbert".to_string(),
                "damping.two_magnon_arias_mills".to_string(),
            ]
        );

        // core_orbit_xy_t: Thiele only
        let orbit = ids_of(AnalyticalQuantityKind::CoreOrbitXyT);
        assert_eq!(orbit, vec!["textures.thiele_vortex_gyration".to_string()]);
    }

    #[test]
    fn every_builtin_model_emits_carbon2_ids_for_default_preset() {
        let reg = AnalyticalModelRegistry::new_builtin();
        for manifest in reg.list_manifests() {
            assert!(
                !manifest.presets.is_empty(),
                "model '{}' must ship at least one publication preset",
                manifest.model_id
            );
            let preset = &manifest.presets[0];
            let res = reg
                .evaluate(
                    &manifest.model_id,
                    &EvaluateRequest {
                        formulation_id: preset.formulation_id.clone(),
                        enabled_effects: preset.enabled_effects.clone(),
                        parameters_si: preset.parameters_si.clone(),
                        quantity: preset.default_quantity,
                        sampling: preset.default_sampling.clone(),
                        simulation_context: None,
                    },
                )
                .unwrap_or_else(|e| panic!("preset evaluate failed for {}: {e}", manifest.model_id));
            match res.payload {
                EvaluatedQuantityPayload::Scalar {
                    branch_id,
                    sample_id,
                    value_si,
                    ..
                } => {
                    assert!(!branch_id.is_empty());
                    assert!(!sample_id.is_empty());
                    assert!(value_si.is_finite());
                }
                EvaluatedQuantityPayload::Curve1D { branches, .. } => {
                    assert!(!branches.is_empty());
                    for b in branches {
                        assert!(!b.branch_id.is_empty());
                        assert!(b.mode_id.is_some());
                        assert_eq!(b.sample_ids.len(), b.x_si.len());
                        assert_eq!(b.x_si.len(), b.y_si.len());
                        assert!(b.y_si.iter().all(|v| v.is_finite()));
                    }
                }
                EvaluatedQuantityPayload::Surface2D { grids, .. } => {
                    assert!(!grids.is_empty());
                    for g in grids {
                        assert!(!g.branch_id.is_empty());
                        assert!(g.mode_id.is_some());
                        assert_eq!(g.x_sample_ids.len(), g.x_si.len());
                        assert_eq!(g.y_sample_ids.len(), g.y_si.len());
                        assert!(g.z_si.iter().all(|v| v.is_finite()));
                    }
                }
            }
        }
    }
}
