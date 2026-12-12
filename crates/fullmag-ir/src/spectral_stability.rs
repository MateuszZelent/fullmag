use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FloquetArcSelectionIR {
    #[default]
    Last,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FloquetArcStepSelectorIR {
    Selection(FloquetArcSelectionIR),
    Indices(Vec<u64>),
}

impl Default for FloquetArcStepSelectorIR {
    fn default() -> Self {
        Self::Selection(FloquetArcSelectionIR::Last)
    }
}

impl FloquetArcStepSelectorIR {
    fn validate_index_shape(&self) -> Result<(), String> {
        if let Self::Indices(indices) = self {
            if indices.is_empty() || indices.windows(2).any(|pair| pair[0] >= pair[1]) {
                return Err(
                    "floquet_stability arc_step_selector indices must be nonempty and strictly increasing"
                        .into(),
                );
            }
        }
        Ok(())
    }

    /// Validate explicit point indices against the number of source-orbit
    /// points requested by its continuation contract.
    pub fn validate_for_point_count(&self, point_count: u64) -> Result<(), String> {
        self.validate_index_shape()?;
        if point_count == 0 {
            return Err("floquet_stability source orbit must contain at least one point".into());
        }
        let Self::Indices(indices) = self else {
            return Ok(());
        };
        if let Some(index) = indices.iter().find(|&&index| index >= point_count) {
            return Err(format!(
                "floquet_stability arc_step_selector index {index} is outside the source point range 0..{point_count}"
            ));
        }
        Ok(())
    }
}

/// Stability of a previously solved nonlinear orbit within the same study.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloquetStabilityParametersIR {
    pub orbit_stage_id: String,
    /// Method pinned from the authored source stage. `None` keeps older
    /// finite-orbit IR payloads readable and means legacy HBM semantics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orbit_method: Option<crate::NonlinearOrbitMethodIR>,
    #[serde(default)]
    pub arc_step_selector: FloquetArcStepSelectorIR,
    #[serde(default = "gamma_grid")]
    pub modulation_q_grid: Vec<[f64; 3]>,
    #[serde(default = "default_hill_harmonics")]
    pub hill_harmonics: u32,
    #[serde(default = "default_exponents")]
    pub num_exponents: u32,
    #[serde(default = "default_goldstone_tolerance")]
    pub goldstone_multiplier_tol: f64,
}

fn gamma_grid() -> Vec<[f64; 3]> {
    vec![[0.0; 3]]
}

fn default_hill_harmonics() -> u32 {
    5
}

fn default_exponents() -> u32 {
    12
}

fn default_goldstone_tolerance() -> f64 {
    1.0e-6
}

impl FloquetStabilityParametersIR {
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if self.orbit_stage_id.trim().is_empty() {
            errors.push("floquet_stability requires a nonempty orbit_stage_id".into());
        }
        if let Err(error) = self.arc_step_selector.validate_index_shape() {
            errors.push(error);
        }
        if self.modulation_q_grid.is_empty()
            || self
                .modulation_q_grid
                .iter()
                .flatten()
                .any(|q| !q.is_finite())
        {
            errors.push("floquet_stability requires a nonempty finite modulation_q_grid".into());
        } else {
            // The spectra reader keys records by exact signed Cartesian Q.
            // Treat -0 and 0 as equal while preserving distinct, adjacent floats.
            let mut seen = std::collections::HashSet::new();
            if self.modulation_q_grid.iter().any(|q| {
                !seen.insert(q.map(|value| if value == 0.0 { 0 } else { value.to_bits() }))
            }) {
                errors.push(
                    "floquet_stability modulation_q_grid must contain distinct Bloch sectors"
                        .into(),
                );
            }
        }
        if self.modulation_q_grid.iter().flatten().any(|q| *q != 0.0)
            && !matches!(
                self.orbit_method,
                Some(crate::NonlinearOrbitMethodIR::HbmS2)
                    | Some(crate::NonlinearOrbitMethodIR::TwBlochS2)
            )
        {
            errors.push(
                "floquet_stability nonzero modulation_q_grid requires an explicitly pinned hbm_s2 or tw_bloch_s2 source orbit"
                    .into(),
            );
        }
        if !(1..=31).contains(&self.hill_harmonics) || !(1..=256).contains(&self.num_exponents) {
            errors.push(
                "floquet_stability requires hill_harmonics in 1..=31 and num_exponents in 1..=256"
                    .into(),
            );
        }
        if !(self.goldstone_multiplier_tol > 0.0 && self.goldstone_multiplier_tol <= 1.0e-2) {
            errors.push("floquet_stability requires goldstone_multiplier_tol in (0, 1e-2]".into());
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DispersiveNepParametersIR, FloquetArcSelectionIR, FloquetArcStepSelectorIR,
        FloquetStabilityParametersIR,
    };
    use crate::NonlinearOrbitMethodIR;

    #[test]
    fn dispersive_nep_rejects_frequency_windows_that_collapse_in_rad_per_second() {
        let minimum = 3_000_000_000.000_002_f64;
        let upper = f64::from_bits(minimum.to_bits() + 1);
        assert!(minimum < upper);
        assert_eq!(
            std::f64::consts::TAU * minimum,
            std::f64::consts::TAU * upper
        );
        let mut nep: DispersiveNepParametersIR = serde_json::from_value(serde_json::json!({
            "frequency_min_hz": 1.0e9,
            "frequency_max_hz": 2.0e9,
        }))
        .unwrap();
        assert!(nep.validate().is_ok());
        nep.frequency_min_hz = minimum;
        nep.frequency_max_hz = upper;
        assert!(nep.validate().is_err());
        nep.frequency_max_hz = f64::MAX;
        assert!(nep.validate().is_err());
    }

    #[test]
    fn floquet_q0_keeps_legacy_ir_and_nonzero_q_requires_a_pinned_orbit_method() {
        let legacy: FloquetStabilityParametersIR = serde_json::from_value(serde_json::json!({
            "orbit_stage_id": "orbit",
            "modulation_q_grid": [[0.0, 0.0, 0.0]]
        }))
        .expect("legacy Q=0 payload deserializes");
        assert!(legacy.orbit_method.is_none());
        assert!(legacy.validate().is_ok());

        let nonzero: FloquetStabilityParametersIR = serde_json::from_value(serde_json::json!({
            "orbit_stage_id": "orbit",
            "modulation_q_grid": [[0.0, 0.0, -2.0]]
        }))
        .expect("finite Q vector is syntactically valid");
        assert!(nonzero.validate().unwrap_err().iter().any(|error| {
            error.contains("nonzero modulation_q_grid requires an explicitly pinned")
        }));

        let tw: FloquetStabilityParametersIR = serde_json::from_value(serde_json::json!({
            "orbit_stage_id": "tw_orbit",
            "orbit_method": "tw_bloch_s2",
            "modulation_q_grid": [[0.0, 0.0, -2.0]]
        }))
        .expect("TW method is part of the typed IR");
        assert_eq!(tw.orbit_method, Some(NonlinearOrbitMethodIR::TwBlochS2));
        assert!(tw.validate().is_ok());

        let hbm: FloquetStabilityParametersIR = serde_json::from_value(serde_json::json!({
            "orbit_stage_id": "hbm_orbit",
            "orbit_method": "hbm_s2",
            "modulation_q_grid": [[1.0, 0.0, 0.0]]
        }))
        .expect("HBM method is part of the typed IR");
        assert_eq!(hbm.orbit_method, Some(NonlinearOrbitMethodIR::HbmS2));
        assert!(hbm.validate().is_ok());
    }

    #[test]
    fn floquet_grid_rejects_repeated_vectors_but_preserves_q_sign_and_adjacent_values() {
        let q = 1.0_f64;
        let nearby = f64::from_bits(q.to_bits() + 1);
        for method in ["tw_bloch_s2", "hbm_s2"] {
            let mut grid: FloquetStabilityParametersIR =
                serde_json::from_value(serde_json::json!({
                    "orbit_stage_id": "orbit",
                    "orbit_method": method,
                    "modulation_q_grid": [[q, 0, 0], [-q, 0, 0], [nearby, 0, 0]]
                }))
                .unwrap();
            assert!(grid.validate().is_ok());
            grid.modulation_q_grid.push([q, -0.0, 0.0]);
            assert!(grid
                .validate()
                .unwrap_err()
                .iter()
                .any(|error| error.contains("distinct Bloch sectors")));
            grid.modulation_q_grid = vec![[0.0; 3], [0.0, 0.0, -0.0]];
            assert!(grid.validate().is_err());
        }
    }

    #[test]
    fn floquet_arc_step_selection_is_bounded_by_source_point_count() {
        let last = FloquetArcStepSelectorIR::Selection(FloquetArcSelectionIR::Last);
        let all = FloquetArcStepSelectorIR::Selection(FloquetArcSelectionIR::All);
        assert!(last.validate_for_point_count(1).is_ok());
        assert!(all.validate_for_point_count(14).is_ok());
        assert!(last.validate_for_point_count(0).is_err());

        assert!(FloquetArcStepSelectorIR::Indices(vec![0])
            .validate_for_point_count(1)
            .is_ok());
        assert!(FloquetArcStepSelectorIR::Indices(vec![13])
            .validate_for_point_count(14)
            .is_ok());
        assert!(FloquetArcStepSelectorIR::Indices(vec![14])
            .validate_for_point_count(14)
            .unwrap_err()
            .contains("outside the source point range"));
        assert!(FloquetArcStepSelectorIR::Indices(vec![0, 0])
            .validate_for_point_count(2)
            .unwrap_err()
            .contains("strictly increasing"));
        assert!(FloquetArcStepSelectorIR::Indices(Vec::new())
            .validate_for_point_count(1)
            .unwrap_err()
            .contains("nonempty"));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DispersiveNepEquilibriumIR {
    Provided,
    #[default]
    Relax,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DispersiveNepProviderIR {
    #[default]
    FiniteElasticSlab,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DispersiveNepEngineIR {
    #[default]
    Auto,
    SlepcRealEpsRational,
}

/// Frequency-dependent eigenproblem of a passive, coupled equilibrium.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispersiveNepParametersIR {
    #[serde(default)]
    pub equilibrium_source: DispersiveNepEquilibriumIR,
    pub frequency_min_hz: f64,
    pub frequency_max_hz: f64,
    #[serde(default)]
    pub k_vector: [f64; 3],
    #[serde(default)]
    pub provider: DispersiveNepProviderIR,
    #[serde(default)]
    pub engine: DispersiveNepEngineIR,
    #[serde(default = "default_candidates")]
    pub max_candidates: u32,
    #[serde(default = "default_backward_error_tolerance")]
    pub backward_error_tol: f64,
    #[serde(default = "default_magnetic_participation")]
    pub min_magnetic_participation: f64,
}

fn default_candidates() -> u32 {
    24
}

fn default_backward_error_tolerance() -> f64 {
    1.0e-8
}

fn default_magnetic_participation() -> f64 {
    1.0e-8
}

impl DispersiveNepParametersIR {
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        let omega_min = std::f64::consts::TAU * self.frequency_min_hz;
        let omega_max = std::f64::consts::TAU * self.frequency_max_hz;
        if !(0.0 < omega_min && omega_min < omega_max && omega_max.is_finite()) {
            errors.push(
                "dispersive_nep requires a representable frequency window 0 < min < max".into(),
            );
        }
        if self.k_vector.iter().any(|q| !q.is_finite()) {
            errors.push("dispersive_nep requires a finite k_vector".into());
        }
        if !(1..=256).contains(&self.max_candidates) {
            errors.push("dispersive_nep requires max_candidates in 1..=256".into());
        }
        if !(self.backward_error_tol > 0.0 && self.backward_error_tol <= 1.0e-3) {
            errors.push("dispersive_nep requires backward_error_tol in (0, 1e-3]".into());
        }
        if !(self.min_magnetic_participation > 0.0 && self.min_magnetic_participation <= 1.0) {
            errors.push("dispersive_nep requires min_magnetic_participation in (0, 1]".into());
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}
