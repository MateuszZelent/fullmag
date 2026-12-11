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

/// Stability of a previously solved nonlinear orbit within the same study.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloquetStabilityParametersIR {
    pub orbit_stage_id: String,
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
        if let FloquetArcStepSelectorIR::Indices(indices) = &self.arc_step_selector {
            if indices.is_empty() || indices.windows(2).any(|pair| pair[0] >= pair[1]) {
                errors.push(
                    "floquet_stability arc_step_selector indices must be nonempty and strictly increasing"
                        .into(),
                );
            }
        }
        if self.modulation_q_grid.is_empty()
            || self
                .modulation_q_grid
                .iter()
                .flatten()
                .any(|q| !q.is_finite())
        {
            errors.push("floquet_stability requires a nonempty finite modulation_q_grid".into());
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
        if !(self.frequency_min_hz > 0.0
            && self.frequency_min_hz < self.frequency_max_hz
            && (std::f64::consts::TAU * self.frequency_max_hz).is_finite())
        {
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
