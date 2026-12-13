//! A single field observation of the prescribed magnetic state. The existing
//! time-domain problem supplies the operators, with no integrator advance.
use crate::{EnergyTermIR, ProblemIR, StudyIR};
use serde::{Deserialize, Serialize};

pub const STATIC_FIELD_PROBE_KEY: &str = "static_field_probe";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StaticFieldProbeIR {
    pub quantity: StaticFieldQuantityIR,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum StaticFieldQuantityIR {
    #[serde(rename = "H_demag")]
    Demag,
    #[serde(rename = "H_ex")]
    Exchange,
    #[serde(rename = "H_ext")]
    External,
    #[serde(rename = "H_eff")]
    Effective,
}

impl ProblemIR {
    pub fn static_field_probe(&self) -> Result<Option<StaticFieldProbeIR>, String> {
        let Some(value) = self.problem_meta.runtime_metadata.get(STATIC_FIELD_PROBE_KEY) else {
            return Ok(None);
        };
        let probe: StaticFieldProbeIR = serde_json::from_value(value.clone())
            .map_err(|error| format!("invalid static_field_probe: {error}"))?;
        if !matches!(self.study, StudyIR::TimeEvolution { mechanics: None, .. })
            || self.magnets.is_empty()
            || self.temperature.is_some_and(|t| t > 0.0)
            || self.energy_terms.iter().any(|term| matches!(term, EnergyTermIR::ThermalNoise { .. }))
        {
            return Err("static_field_probe requires a deterministic magnetic time-domain problem without mechanics".into());
        }
        let sampling = self.study.sampling();
        if sampling.stage_autosave.is_some() || sampling.table_autosave.is_some() || !sampling.outputs.is_empty() {
            return Err("static_field_probe cannot schedule time-dependent output".into());
        }
        match probe.quantity {
            StaticFieldQuantityIR::Demag if !self.energy_terms.iter().any(|term| matches!(term, EnergyTermIR::Demag { .. })) =>
                Err("static_field_probe H_demag requires demagnetization".into()),
            StaticFieldQuantityIR::Exchange if !self.energy_terms.contains(&EnergyTermIR::Exchange) =>
                Err("static_field_probe H_ex requires exchange".into()),
            _ => Ok(Some(probe)),
        }
    }
}
