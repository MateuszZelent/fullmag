use crate::waveguide_mesh::WaveguideCrossSectionMeshIR;
use crate::{
    AdaptiveRefinementIR, AutoFieldScheduleIR, BiasFieldSweepIR, DynamicsIR, EigenDampingPolicyIR,
    EigenNormalizationIR,
    EigenOperatorConfigIR, EigenTargetIR, EquilibriumMechanicalStateIR, EquilibriumSourceIR,
    FieldOrientationIR, FieldScheduleIR, FieldUnitProvenanceIR, FieldWindowIR,
    FrequencyExcitationIR, FrequencyResponseNormalizationIR, FrequencyResponseSolverPolicyIR,
    FrequencySweepIR, HysteresisAngularFamilyIR, HysteresisStorageIR, KSamplingIR,
    MagnetostaticBoundaryConditionIR, MeasurementAxisIR, MechanicsIR, MinorLoopIR, ModeTrackingIR,
    RegionRefIR, RelaxStopIR, RelaxationAlgorithmIR, SamplingIR, SaturationProbeIR,
    SettlePipelineIR, SpinWaveBoundaryConditionIR, WaveguideFrameIR,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

/// Requested V04 spatial representation. Typed parsing preserves intent but
/// does not establish runtime availability, invariance, equilibrium, or admission.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SpatialRepresentationIR {
    #[serde(rename = "full_3d")]
    Full3d,
    #[serde(rename = "waveguide_2p5d")]
    Waveguide2p5d {
        frame: WaveguideFrameIR,
        cross_section_mesh: WaveguideCrossSectionMeshIR,
        region_targets: BTreeMap<String, RegionRefIR>,
        magnetostatic_bc: WaveguideMagnetostaticBoundaryConditionIR,
    },
}

impl<'de> Deserialize<'de> for SpatialRepresentationIR {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // An empty struct variant rejects fields that serde's tagged unit variant ignores.
        #[derive(Deserialize)]
        #[serde(tag = "kind", deny_unknown_fields)]
        enum Wire {
            #[serde(rename = "full_3d")]
            Full3d {},
            #[serde(rename = "waveguide_2p5d")]
            Waveguide2p5d {
                frame: WaveguideFrameIR,
                cross_section_mesh: WaveguideCrossSectionMeshIR,
                region_targets: BTreeMap<String, RegionRefIR>,
                magnetostatic_bc: WaveguideMagnetostaticBoundaryConditionIR,
            },
        }
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Full3d {} => Self::Full3d,
            Wire::Waveguide2p5d {
                frame,
                cross_section_mesh,
                region_targets,
                magnetostatic_bc,
            } => Self::Waveguide2p5d {
                frame,
                cross_section_mesh,
                region_targets,
                magnetostatic_bc,
            },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WaveguideMagnetostaticBoundaryConditionIR {
    FiniteAirCrossSectionDirichlet { boundary_component_ids: Vec<String> },
}

impl WaveguideMagnetostaticBoundaryConditionIR {
    pub fn boundary_component_ids(&self) -> &[String] {
        match self {
            Self::FiniteAirCrossSectionDirichlet {
                boundary_component_ids,
            } => boundary_component_ids,
        }
    }
}

fn deserialize_non_null_magnetostatic_bc<'de, D>(
    deserializer: D,
) -> Result<Option<MagnetostaticBoundaryConditionIR>, D::Error>
where
    D: Deserializer<'de>,
{
    MagnetostaticBoundaryConditionIR::deserialize(deserializer).map(Some)
}

/// Typed opt-in V04 staging study wire. The public ProblemIR remains V03.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum StudyIRV04 {
    TimeEvolution {
        dynamics: DynamicsIR,
        #[serde(deserialize_with = "crate::v04_spectral_wire::deserialize_sampling")]
        sampling: SamplingIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mechanics: Option<MechanicsIR>,
        spatial_representation: SpatialRepresentationIR,
    },
    Relaxation {
        algorithm: RelaxationAlgorithmIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dynamics: Option<DynamicsIR>,
        stop: RelaxStopIR,
        #[serde(deserialize_with = "crate::v04_spectral_wire::deserialize_sampling")]
        sampling: SamplingIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mechanics: Option<MechanicsIR>,
        spatial_representation: SpatialRepresentationIR,
    },
    Eigenmodes {
        dynamics: DynamicsIR,
        operator: EigenOperatorConfigIR,
        count: u32,
        target: EigenTargetIR,
        #[serde(deserialize_with = "crate::v04_spectral_wire::deserialize_equilibrium")]
        equilibrium: EquilibriumSourceIR,
        #[serde(
            default,
            deserialize_with = "crate::v04_spectral_wire::deserialize_optional_k_sampling",
            skip_serializing_if = "Option::is_none"
        )]
        k_sampling: Option<KSamplingIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bias_field_sweep: Option<BiasFieldSweepIR>,
        normalization: EigenNormalizationIR,
        damping_policy: EigenDampingPolicyIR,
        #[serde(default)]
        spin_wave_bc: SpinWaveBoundaryConditionIR,
        #[serde(
            default,
            deserialize_with = "deserialize_non_null_magnetostatic_bc",
            skip_serializing_if = "Option::is_none"
        )]
        magnetostatic_bc: Option<MagnetostaticBoundaryConditionIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode_tracking: Option<ModeTrackingIR>,
        #[serde(default, skip_serializing_if = "crate::study::study_flag_is_false")]
        include_mechanics: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        equilibrium_mechanics: Option<EquilibriumMechanicalStateIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mechanical_damping_policy: Option<EigenDampingPolicyIR>,
        #[serde(deserialize_with = "crate::v04_spectral_wire::deserialize_sampling")]
        sampling: SamplingIR,
        spatial_representation: SpatialRepresentationIR,
    },
    FrequencyResponse {
        dynamics: DynamicsIR,
        operator: EigenOperatorConfigIR,
        #[serde(deserialize_with = "crate::v04_spectral_wire::deserialize_equilibrium")]
        equilibrium: EquilibriumSourceIR,
        #[serde(
            default,
            deserialize_with = "crate::v04_spectral_wire::deserialize_optional_k_sampling",
            skip_serializing_if = "Option::is_none"
        )]
        k_sampling: Option<KSamplingIR>,
        normalization: FrequencyResponseNormalizationIR,
        damping_policy: EigenDampingPolicyIR,
        #[serde(default)]
        spin_wave_bc: SpinWaveBoundaryConditionIR,
        #[serde(
            default,
            deserialize_with = "deserialize_non_null_magnetostatic_bc",
            skip_serializing_if = "Option::is_none"
        )]
        magnetostatic_bc: Option<MagnetostaticBoundaryConditionIR>,
        excitation: FrequencyExcitationIR,
        frequencies_hz: FrequencySweepIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        solver_policy: Option<FrequencyResponseSolverPolicyIR>,
        #[serde(default, skip_serializing_if = "crate::study::study_flag_is_false")]
        include_mechanics: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        equilibrium_mechanics: Option<EquilibriumMechanicalStateIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mechanical_damping_policy: Option<EigenDampingPolicyIR>,
        #[serde(deserialize_with = "crate::v04_spectral_wire::deserialize_sampling")]
        sampling: SamplingIR,
        spatial_representation: SpatialRepresentationIR,
    },
    // The camel-case `mT` suffix is a public SI-unit field name and part of the
    // serialized ProblemIR contract.
    #[allow(non_snake_case)]
    Hysteresis {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_min_mT: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_max_mT: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_step_mT: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_values_mT: Option<Vec<f64>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_unit_provenance: Option<FieldUnitProvenanceIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        orientation: Option<FieldOrientationIR>,
        #[serde(default = "crate::study::default_measurement_axis")]
        measurement_axis: MeasurementAxisIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angular_family: Option<HysteresisAngularFamilyIR>,
        #[serde(default = "crate::study::default_initial_protocol")]
        initial_protocol: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initial_state_ref: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        saturation: Option<SaturationProbeIR>,
        #[serde(default = "crate::study::default_branch_mode")]
        branch_mode: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settle_pipeline: Option<SettlePipelineIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        storage: Option<HysteresisStorageIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_schedule: Option<FieldScheduleIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        schedule_refinements: Option<Vec<FieldWindowIR>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        adaptive_refinement: Option<AdaptiveRefinementIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auto_field_schedule: Option<AutoFieldScheduleIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minor_loops: Option<Vec<MinorLoopIR>>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        record_electrical: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        per_layer_magnetization: bool,
        #[serde(default)]
        dc_bias_current: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        circuit_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bias_field_mT: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dynamics: Option<DynamicsIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        supervisor: Option<crate::HysteresisSupervisorIR>,
        #[serde(deserialize_with = "crate::v04_spectral_wire::deserialize_sampling")]
        sampling: SamplingIR,
        spatial_representation: SpatialRepresentationIR,
    },
    IvSweep {
        schema_version: String,
        mode: crate::IvSweepModeIR,
        schedule: Vec<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        circuit_id: Option<String>,
        settle_policy: String,
        stop_on_breakdown_ratio: f64,
        record_per_layer_magnetization: bool,
        sampling: SamplingIR,
        spatial_representation: SpatialRepresentationIR,
    },
    BiasCurrentSweep {
        schema_version: String,
        currents_a: Vec<f64>,
        transient_discard_s: f64,
        window_duration_s: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        circuit_id: Option<String>,
        record_psd: bool,
        record_vortex_core: bool,
        sampling: SamplingIR,
        spatial_representation: SpatialRepresentationIR,
    },
    RfFrequencySweep {
        schema_version: String,
        frequencies_hz: Vec<f64>,
        rf_power_dbm: crate::RfPowerSpecIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        circuit_id: Option<String>,
        #[serde(rename = "field_vector_T", default, skip_serializing_if = "Option::is_none")]
        field_vector_t: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_schedule_t: Option<Vec<[f64; 3]>>,
        dc_bias_current: f64,
        transient_cycles: usize,
        average_cycles: usize,
        lockin_demodulation: bool,
        record_spatial_fft_snapshots: bool,
        sampling: SamplingIR,
        spatial_representation: SpatialRepresentationIR,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudyIRV04ExecutionRepresentation {
    /// Full 3D can be handed to the existing legacy staging route only.
    Full3dLegacyStaging,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudyIRV04ExecutionAvailabilityError {
    Waveguide2p5dUnavailable,
}

impl fmt::Display for StudyIRV04ExecutionAvailabilityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Waveguide2p5dUnavailable => formatter.write_str("waveguide_2p5d_unavailable"),
        }
    }
}

impl Error for StudyIRV04ExecutionAvailabilityError {}

impl StudyIRV04 {
    pub fn spatial_representation(&self) -> &SpatialRepresentationIR {
        match self {
            Self::TimeEvolution {
                spatial_representation,
                ..
            }
            | Self::Relaxation {
                spatial_representation,
                ..
            }
            | Self::Eigenmodes {
                spatial_representation,
                ..
            }
            | Self::FrequencyResponse {
                spatial_representation,
                ..
            }
            | Self::Hysteresis {
                spatial_representation,
                ..
            }
            | Self::IvSweep {
                spatial_representation,
                ..
            }
            | Self::BiasCurrentSweep {
                spatial_representation,
                ..
            }
            | Self::RfFrequencySweep {
                spatial_representation,
                ..
            } => spatial_representation,
        }
    }

    /// Reports the staging route for full 3D and refuses unavailable waveguide execution.
    /// This is an availability guard, not production admission or a provider certificate.
    pub fn checked_execution_representation_availability(
        &self,
    ) -> Result<StudyIRV04ExecutionRepresentation, StudyIRV04ExecutionAvailabilityError> {
        match self.spatial_representation() {
            SpatialRepresentationIR::Full3d => {
                Ok(StudyIRV04ExecutionRepresentation::Full3dLegacyStaging)
            }
            SpatialRepresentationIR::Waveguide2p5d { .. } => {
                Err(StudyIRV04ExecutionAvailabilityError::Waveguide2p5dUnavailable)
            }
        }
    }

    pub fn mechanics(&self) -> Option<&MechanicsIR> {
        match self {
            Self::TimeEvolution {
                dynamics,
                mechanics,
                ..
            } => mechanics.as_ref().or_else(|| dynamics.mechanics()),
            Self::Relaxation {
                dynamics,
                mechanics,
                ..
            } => mechanics
                .as_ref()
                .or_else(|| dynamics.as_ref().and_then(DynamicsIR::mechanics)),
            Self::Eigenmodes { dynamics, .. } | Self::FrequencyResponse { dynamics, .. } => {
                dynamics.mechanics()
            }
            Self::Hysteresis { .. }
            | Self::IvSweep { .. }
            | Self::BiasCurrentSweep { .. }
            | Self::RfFrequencySweep { .. } => None,
        }
    }

    pub fn has_conflicting_mechanics(&self) -> bool {
        match self {
            Self::TimeEvolution {
                dynamics,
                mechanics: Some(study_mechanics),
                ..
            } => dynamics
                .mechanics()
                .is_some_and(|llg_mechanics| llg_mechanics != study_mechanics),
            Self::Relaxation {
                dynamics: Some(dynamics),
                mechanics: Some(study_mechanics),
                ..
            } => dynamics
                .mechanics()
                .is_some_and(|llg_mechanics| llg_mechanics != study_mechanics),
            _ => false,
        }
    }

    /// Builds a validation-only V03 projection after V04 boundary guards; never serialized.
    pub(crate) fn legacy_validation_view(&self) -> crate::StudyIR {
        match self {
            Self::TimeEvolution {
                dynamics,
                sampling,
                mechanics,
                ..
            } => crate::StudyIR::TimeEvolution {
                dynamics: dynamics.clone(),
                sampling: sampling.clone(),
                mechanics: mechanics.clone(),
            },
            Self::Relaxation {
                algorithm,
                dynamics,
                stop,
                sampling,
                mechanics,
                ..
            } => crate::StudyIR::Relaxation {
                algorithm: algorithm.clone(),
                dynamics: dynamics.clone(),
                stop: stop.clone(),
                sampling: sampling.clone(),
                mechanics: mechanics.clone(),
            },
            Self::Eigenmodes {
                dynamics,
                operator,
                count,
                target,
                equilibrium,
                k_sampling,
                bias_field_sweep,
                normalization,
                damping_policy,
                spin_wave_bc,
                magnetostatic_bc,
                mode_tracking,
                include_mechanics,
                equilibrium_mechanics,
                mechanical_damping_policy,
                sampling,
                spatial_representation,
                ..
            } => crate::StudyIR::Eigenmodes {
                dynamics: dynamics.clone(),
                operator: operator.clone(),
                count: *count,
                target: target.clone(),
                equilibrium: equilibrium.clone(),
                k_sampling: k_sampling.clone(),
                bias_field_sweep: bias_field_sweep.clone(),
                normalization: normalization.clone(),
                damping_policy: damping_policy.clone(),
                // Waveguide 2.5D omits legacy 3D spin_wave_bc on the wire and
                // analytically propagates exp(-i k s) along the waveguide axis.
                spin_wave_bc: if matches!(
                    spatial_representation,
                    SpatialRepresentationIR::Waveguide2p5d { .. }
                ) {
                    crate::SpinWaveBoundaryConditionIR::Legacy(
                        crate::SpinWaveBoundaryKindIR::Floquet,
                    )
                } else {
                    spin_wave_bc.clone()
                },
                // Validation-only legacy view: the V04 boundary guard runs before
                // this projection; this default is never serialized as V04 intent.
                magnetostatic_bc: magnetostatic_bc.clone().unwrap_or_default(),
                mode_tracking: mode_tracking.clone(),
                include_mechanics: *include_mechanics,
                equilibrium_mechanics: equilibrium_mechanics.clone(),
                mechanical_damping_policy: *mechanical_damping_policy,
                sampling: sampling.clone(),
            },
            Self::FrequencyResponse {
                dynamics,
                operator,
                equilibrium,
                k_sampling,
                normalization,
                damping_policy,
                spin_wave_bc,
                magnetostatic_bc,
                excitation,
                frequencies_hz,
                solver_policy,
                include_mechanics,
                equilibrium_mechanics,
                mechanical_damping_policy,
                sampling,
                ..
            } => crate::StudyIR::FrequencyResponse {
                dynamics: dynamics.clone(),
                operator: operator.clone(),
                equilibrium: equilibrium.clone(),
                k_sampling: k_sampling.clone(),
                normalization: normalization.clone(),
                damping_policy: damping_policy.clone(),
                spin_wave_bc: spin_wave_bc.clone(),
                magnetostatic_bc: magnetostatic_bc.clone().unwrap_or_default(),
                excitation: excitation.clone(),
                frequencies_hz: frequencies_hz.clone(),
                solver_policy: solver_policy.clone(),
                include_mechanics: *include_mechanics,
                equilibrium_mechanics: equilibrium_mechanics.clone(),
                mechanical_damping_policy: *mechanical_damping_policy,
                sampling: sampling.clone(),
            },
            Self::Hysteresis {
                field_min_mT,
                field_max_mT,
                field_step_mT,
                field_values_mT,
                field_unit_provenance,
                direction,
                orientation,
                measurement_axis,
                angular_family,
                initial_protocol,
                initial_state_ref,
                saturation,
                branch_mode,
                settle_pipeline,
                storage,
                field_schedule,
                schedule_refinements,
                adaptive_refinement,
                auto_field_schedule,
                minor_loops,
                record_electrical,
                per_layer_magnetization,
                dc_bias_current,
                circuit_id,
                bias_field_mT,
                dynamics,
                supervisor,
                sampling,
                ..
            } => crate::StudyIR::Hysteresis {
                field_min_mT: *field_min_mT,
                field_max_mT: *field_max_mT,
                field_step_mT: *field_step_mT,
                field_values_mT: field_values_mT.clone(),
                field_unit_provenance: field_unit_provenance.clone(),
                direction: *direction,
                orientation: orientation.clone(),
                measurement_axis: measurement_axis.clone(),
                angular_family: angular_family.clone(),
                initial_protocol: initial_protocol.clone(),
                initial_state_ref: initial_state_ref.clone(),
                saturation: saturation.clone(),
                branch_mode: branch_mode.clone(),
                settle_pipeline: settle_pipeline.clone(),
                storage: storage.clone(),
                field_schedule: field_schedule.clone(),
                schedule_refinements: schedule_refinements.clone(),
                adaptive_refinement: adaptive_refinement.clone(),
                auto_field_schedule: auto_field_schedule.clone(),
                minor_loops: minor_loops.clone(),
                record_electrical: *record_electrical,
                per_layer_magnetization: *per_layer_magnetization,
                dc_bias_current: *dc_bias_current,
                circuit_id: circuit_id.clone(),
                bias_field_mT: *bias_field_mT,
                dynamics: dynamics.clone(),
                supervisor: supervisor.clone(),
                sampling: sampling.clone(),
            },
            Self::IvSweep {
                schema_version,
                mode,
                schedule,
                circuit_id,
                settle_policy,
                stop_on_breakdown_ratio,
                record_per_layer_magnetization,
                spatial_representation: _,
                sampling,
            } => crate::StudyIR::IvSweep {
                schema_version: schema_version.clone(),
                mode: *mode,
                schedule: schedule.clone(),
                circuit_id: circuit_id.clone(),
                settle_policy: settle_policy.clone(),
                stop_on_breakdown_ratio: *stop_on_breakdown_ratio,
                record_per_layer_magnetization: *record_per_layer_magnetization,
                sampling: sampling.clone(),
            },
            Self::BiasCurrentSweep {
                schema_version,
                currents_a,
                transient_discard_s,
                window_duration_s,
                circuit_id,
                record_psd,
                record_vortex_core,
                spatial_representation: _,
                sampling,
            } => crate::StudyIR::BiasCurrentSweep {
                schema_version: schema_version.clone(),
                currents_a: currents_a.clone(),
                transient_discard_s: *transient_discard_s,
                window_duration_s: *window_duration_s,
                circuit_id: circuit_id.clone(),
                record_psd: *record_psd,
                record_vortex_core: *record_vortex_core,
                sampling: sampling.clone(),
            },
            Self::RfFrequencySweep {
                schema_version,
                frequencies_hz,
                rf_power_dbm,
                circuit_id,
                field_vector_t,
                field_schedule_t,
                dc_bias_current,
                transient_cycles,
                average_cycles,
                lockin_demodulation,
                record_spatial_fft_snapshots,
                spatial_representation: _,
                sampling,
            } => crate::StudyIR::RfFrequencySweep {
                schema_version: schema_version.clone(),
                frequencies_hz: frequencies_hz.clone(),
                rf_power_dbm: rf_power_dbm.clone(),
                circuit_id: circuit_id.clone(),
                field_vector_t: *field_vector_t,
                field_schedule_t: field_schedule_t.clone(),
                dc_bias_current: *dc_bias_current,
                transient_cycles: *transient_cycles,
                average_cycles: *average_cycles,
                lockin_demodulation: *lockin_demodulation,
                record_spatial_fft_snapshots: *record_spatial_fft_snapshots,
                sampling: sampling.clone(),
            },
        }
    }

    pub fn validate(&self) -> Result<(), Vec<String>> {
        let errors = self.validation_errors();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    pub(crate) fn validation_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let is_waveguide = matches!(
            self.spatial_representation(),
            SpatialRepresentationIR::Waveguide2p5d { .. }
        );

        if is_waveguide && !matches!(self, Self::Eigenmodes { .. }) {
            errors.push(
                "study.spatial_representation.waveguide_2p5d is supported only for eigenmodes"
                    .to_string(),
            );
        }

        let spectral_boundary = match self {
            Self::Eigenmodes {
                magnetostatic_bc, ..
            }
            | Self::FrequencyResponse {
                magnetostatic_bc, ..
            } => Some(magnetostatic_bc),
            _ => None,
        };
        if let Some(boundary) = spectral_boundary {
            if is_waveguide {
                if boundary.is_some() {
                    errors.push(
                        "study.magnetostatic_bc must be absent for waveguide_2p5d".to_string(),
                    );
                }
            } else if boundary.is_none() {
                errors.push(
                    "study.magnetostatic_bc is required for full_3d spectral studies".to_string(),
                );
            }
        }

        if self.has_conflicting_mechanics() {
            errors.push(
                "study.mechanics conflicts with study.dynamics.mechanics; specify identical mechanics or omit one"
                    .to_string(),
            );
        }

        errors.extend(crate::validate_study_contracts(
            &self.legacy_validation_view(),
            None,
        ));
        errors
    }
}

pub(crate) fn validate_waveguide_k_sampling(
    study: &StudyIRV04,
    frame: &crate::ValidatedWaveguideFrameIR,
) -> Vec<String> {
    let (prefix, sampling) = match study {
        StudyIRV04::Eigenmodes {
            k_sampling: Some(sampling),
            ..
        } => ("eigenmodes.k_sampling", sampling),
        StudyIRV04::FrequencyResponse {
            k_sampling: Some(sampling),
            ..
        } => ("frequency_response.k_sampling", sampling),
        _ => return Vec::new(),
    };
    let mut errors = Vec::new();
    let mut validate_vector = |label: String, vector: [f64; 3]| {
        if let Err(error) = frame.project_global_k(vector) {
            errors.push(format!("{label}: {error}"));
        }
    };
    match sampling {
        KSamplingIR::Single { k_vector } => {
            validate_vector(format!("{prefix}.k_vector"), *k_vector);
        }
        KSamplingIR::Path { points, .. } => {
            for (index, point) in points.iter().enumerate() {
                validate_vector(
                    format!("{prefix}.path.points[{index}].k_vector"),
                    point.k_vector,
                );
            }
        }
    }
    errors
}

pub(crate) fn validate_v04_study_wire(value: &Value) -> Result<(), String> {
    let study_value = value
        .get("study")
        .ok_or_else(|| "/study: missing required study".to_string())?;
    let study = object_at(study_value, "/study")?;
    let kind = study
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| "/study/kind: expected a study kind string".to_string())?;
    let allowed_study_fields: &[&str] = match kind {
        "time_evolution" => &[
            "kind",
            "dynamics",
            "sampling",
            "mechanics",
            "spatial_representation",
        ],
        "relaxation" => &[
            "kind",
            "algorithm",
            "dynamics",
            "stop",
            "sampling",
            "mechanics",
            "spatial_representation",
        ],
        "eigenmodes" => &[
            "kind",
            "dynamics",
            "operator",
            "count",
            "target",
            "equilibrium",
            "k_sampling",
            "bias_field_sweep",
            "normalization",
            "damping_policy",
            "spin_wave_bc",
            "magnetostatic_bc",
            "mode_tracking",
            "include_mechanics",
            "equilibrium_mechanics",
            "mechanical_damping_policy",
            "sampling",
            "spatial_representation",
        ],
        "frequency_response" => &[
            "kind",
            "dynamics",
            "operator",
            "equilibrium",
            "k_sampling",
            "normalization",
            "damping_policy",
            "spin_wave_bc",
            "magnetostatic_bc",
            "excitation",
            "frequencies_hz",
            "solver_policy",
            "include_mechanics",
            "equilibrium_mechanics",
            "mechanical_damping_policy",
            "sampling",
            "spatial_representation",
        ],
        "hysteresis" => &[
            "kind",
            "field_min_mT",
            "field_max_mT",
            "field_step_mT",
            "field_values_mT",
            "field_unit_provenance",
            "direction",
            "orientation",
            "measurement_axis",
            "angular_family",
            "initial_protocol",
            "initial_state_ref",
            "saturation",
            "branch_mode",
            "settle_pipeline",
            "storage",
            "field_schedule",
            "schedule_refinements",
            "adaptive_refinement",
            "minor_loops",
            "record_electrical",
            "per_layer_magnetization",
            "dc_bias_current",
            "circuit_id",
            "bias_field_mT",
            "dynamics",
            "supervisor",
            "sampling",
            "spatial_representation",
        ],
        _ => return Err(format!("/study/kind: unsupported study kind '{kind}'")),
    };
    reject_unknown_fields(study, "/study", allowed_study_fields)?;

    let spatial = required_non_null(study, "spatial_representation", "/study")?;
    let spatial_kind = validate_spatial_representation_wire(spatial)?;
    if spatial_kind == "waveguide_2p5d" && kind != "eigenmodes" {
        return Err(
            "/study/spatial_representation/kind: waveguide_2p5d is supported only for eigenmodes"
                .to_string(),
        );
    }

    if matches!(kind, "eigenmodes" | "frequency_response") {
        if spatial_kind == "waveguide_2p5d" {
            if study.contains_key("magnetostatic_bc") {
                return Err(
                    "/study/magnetostatic_bc: legacy top-level magnetostatic_bc must be absent for waveguide_2p5d"
                        .to_string(),
                );
            }
        } else {
            let value = required_non_null(study, "magnetostatic_bc", "/study")?;
            let boundary = value.as_str().ok_or_else(|| {
                "/study/magnetostatic_bc: expected a non-null boundary condition string".to_string()
            })?;
            if !matches!(
                boundary,
                "open" | "periodic_airbox_k0" | "floquet_airbox" | "open_airbox_k0"
            ) {
                return Err(format!(
                    "/study/magnetostatic_bc: unsupported boundary condition '{boundary}'"
                ));
            }
        }
    }

    Ok(())
}

fn validate_spatial_representation_wire(value: &Value) -> Result<&'static str, String> {
    let pointer = "/study/spatial_representation";
    let representation = object_at(value, pointer)?;
    let kind = representation
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{pointer}/kind: expected a spatial representation kind string"))?;
    match kind {
        "full_3d" => {
            reject_unknown_fields(representation, pointer, &["kind"])?;
            Ok("full_3d")
        }
        "waveguide_2p5d" => {
            reject_unknown_fields(
                representation,
                pointer,
                &[
                    "kind",
                    "frame",
                    "cross_section_mesh",
                    "region_targets",
                    "magnetostatic_bc",
                ],
            )?;
            let frame = required_non_null(representation, "frame", pointer)?;
            let frame = object_at(frame, &format!("{pointer}/frame"))?;
            reject_unknown_fields(
                frame,
                &format!("{pointer}/frame"),
                &["origin_m", "e_u", "e_v", "axis_unit"],
            )?;
            for field in ["origin_m", "e_u", "e_v", "axis_unit"] {
                required_non_null(frame, field, &format!("{pointer}/frame"))?;
            }

            let mesh = required_non_null(representation, "cross_section_mesh", pointer)?;
            let mesh = object_at(mesh, &format!("{pointer}/cross_section_mesh"))?;
            let mesh_pointer = format!("{pointer}/cross_section_mesh");
            reject_unknown_fields(
                mesh,
                &mesh_pointer,
                &[
                    "schema",
                    "nodes_uv_m",
                    "triangles",
                    "edges",
                    "regions",
                    "boundary_components",
                ],
            )?;
            for field in [
                "schema",
                "nodes_uv_m",
                "triangles",
                "edges",
                "regions",
                "boundary_components",
            ] {
                required_non_null(mesh, field, &mesh_pointer)?;
            }
            validate_waveguide_mesh_unknown_fields(mesh, &mesh_pointer)?;

            let targets = required_non_null(representation, "region_targets", pointer)?;
            let targets = object_at(targets, &format!("{pointer}/region_targets"))?;
            let targets_pointer = format!("{pointer}/region_targets");
            for (mesh_region_id, target_value) in targets {
                let target_pointer =
                    format!("{targets_pointer}/{}", escape_pointer_token(mesh_region_id));
                let target = object_at(target_value, &target_pointer)?;
                reject_unknown_fields(target, &target_pointer, &["object_id", "region_id"])?;
                required_non_null(target, "object_id", &target_pointer)?;
            }

            let bc = required_non_null(representation, "magnetostatic_bc", pointer)?;
            let bc_pointer = format!("{pointer}/magnetostatic_bc");
            let bc = object_at(bc, &bc_pointer)?;
            reject_unknown_fields(bc, &bc_pointer, &["kind", "boundary_component_ids"])?;
            let bc_kind = bc
                .get("kind")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{bc_pointer}/kind: expected a boundary condition kind"))?;
            if bc_kind != "finite_air_cross_section_dirichlet" {
                return Err(format!(
                    "{bc_pointer}/kind: unsupported boundary condition kind '{bc_kind}'"
                ));
            }
            let ids = required_non_null(bc, "boundary_component_ids", &bc_pointer)?;
            let ids = ids
                .as_array()
                .ok_or_else(|| format!("{bc_pointer}/boundary_component_ids: expected an array"))?;
            for (index, id) in ids.iter().enumerate() {
                if !id.is_string() {
                    return Err(format!(
                        "{bc_pointer}/boundary_component_ids/{index}: expected a string"
                    ));
                }
            }
            Ok("waveguide_2p5d")
        }
        _ => Err(format!(
            "{pointer}/kind: unsupported spatial representation '{kind}'"
        )),
    }
}

fn validate_waveguide_mesh_unknown_fields(
    mesh: &Map<String, Value>,
    pointer: &str,
) -> Result<(), String> {
    if let Some(triangles) = mesh.get("triangles").and_then(Value::as_array) {
        for (index, triangle) in triangles.iter().enumerate() {
            let item_pointer = format!("{pointer}/triangles/{index}");
            if let Some(object) = triangle.as_object() {
                reject_unknown_fields(object, &item_pointer, &["nodes", "region_id"])?;
            }
        }
    }

    if let Some(edges) = mesh.get("edges").and_then(Value::as_array) {
        for (index, edge) in edges.iter().enumerate() {
            let item_pointer = format!("{pointer}/edges/{index}");
            let Some(edge) = edge.as_object() else {
                continue;
            };
            reject_unknown_fields(edge, &item_pointer, &["nodes", "incidences"])?;
            if let Some(incidences) = edge.get("incidences").and_then(Value::as_array) {
                for (incidence_index, incidence) in incidences.iter().enumerate() {
                    if let Some(incidence) = incidence.as_object() {
                        reject_unknown_fields(
                            incidence,
                            &format!("{item_pointer}/incidences/{incidence_index}"),
                            &["triangle_index", "local_edge_index"],
                        )?;
                    }
                }
            }
        }
    }

    if let Some(regions) = mesh.get("regions").and_then(Value::as_array) {
        for (index, region) in regions.iter().enumerate() {
            let item_pointer = format!("{pointer}/regions/{index}");
            let Some(region) = region.as_object() else {
                continue;
            };
            let allowed = match region.get("kind").and_then(Value::as_str) {
                Some("magnetic") => &["kind", "region_id", "object_id", "material_id"][..],
                Some("air") => &["kind", "region_id", "object_id"][..],
                _ => &["kind", "region_id", "object_id", "material_id"][..],
            };
            reject_unknown_fields(region, &item_pointer, allowed)?;
        }
    }

    if let Some(boundaries) = mesh.get("boundary_components").and_then(Value::as_array) {
        for (index, boundary) in boundaries.iter().enumerate() {
            let item_pointer = format!("{pointer}/boundary_components/{index}");
            let Some(boundary) = boundary.as_object() else {
                continue;
            };
            reject_unknown_fields(
                boundary,
                &item_pointer,
                &[
                    "boundary_component_id",
                    "region_id",
                    "loop_kind",
                    "half_edges",
                ],
            )?;
            if let Some(half_edges) = boundary.get("half_edges").and_then(Value::as_array) {
                for (half_edge_index, half_edge) in half_edges.iter().enumerate() {
                    if let Some(half_edge) = half_edge.as_object() {
                        reject_unknown_fields(
                            half_edge,
                            &format!("{item_pointer}/half_edges/{half_edge_index}"),
                            &["triangle_index", "local_edge_index"],
                        )?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn object_at<'a>(value: &'a Value, pointer: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("{pointer}: expected an object"))
}

fn required_non_null<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    parent_pointer: &str,
) -> Result<&'a Value, String> {
    object
        .get(key)
        .filter(|value| !value.is_null())
        .ok_or_else(|| format!("{parent_pointer}/{key}: missing or null required field"))
}

fn reject_unknown_fields(
    object: &Map<String, Value>,
    pointer: &str,
    allowed: &[&str],
) -> Result<(), String> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!(
                "{pointer}/{}: unknown field",
                escape_pointer_token(key)
            ));
        }
    }
    Ok(())
}

fn escape_pointer_token(value: &str) -> String {
    value.replace('~', "~0").replace('/', "~1")
}
