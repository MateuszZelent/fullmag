//! Quantity metadata — delegates to `fullmag_quantities` (the canonical crate)
//! and adds runner-specific helpers that depend on `StepStats`.

use crate::dispatch::{FdmEngine, FemEngine};
use crate::types::{RunError, StepStats};
use fullmag_ir::{FdmMaterialIR, FdmMultilayerPlanIR, FdmPlanIR, FemPlanIR, MaterialIR};

// ── Re-exports from the shared crate ─────────────────────────────────

pub use fullmag_quantities::{
    all_quantity_ids,
    cached_preview_quantity_ids,
    field_materialization_quantity_ids,
    interactive_preview_quantity_ids,
    quantity_catalog,
    quantity_spec,
    // catalog functions
    quantity_specs,
    quantity_unit,
    NormalizationHint,
    QuantityComponent,
    QuantityDomain,
    QuantityId,
    QuantityLocation,
    QuantityReduction,
    QuantityShape,
    QuantityTensorKind,
};

pub use fullmag_quantities::QuantitySpec;

/// Legacy alias — old code used `QuantityKind`; new canonical name is `QuantityShape`.
pub type QuantityKind = QuantityShape;

// ── Runner-specific helpers ──────────────────────────────────────────

pub fn quantity_spatial_domain(id: &str) -> &'static str {
    quantity_spec(id)
        .map(|spec| spec.domain.as_str())
        .unwrap_or(QuantityDomain::FullDomain.as_str())
}

pub fn normalize_quantity_id(requested: &str) -> Result<QuantityId, RunError> {
    fullmag_quantities::normalize_quantity_id(requested).map_err(|err| RunError {
        message: err.to_string(),
    })
}

pub fn parse_quantity_component(component: &str) -> Result<QuantityComponent, RunError> {
    QuantityComponent::parse(component).map_err(|msg| RunError { message: msg })
}

pub fn normalized_quantity_name(requested: &str) -> Result<&'static str, RunError> {
    Ok(normalize_quantity_id(requested)?.as_str())
}

pub fn global_scalar_value(id: &str, stats: &StepStats) -> Option<f64> {
    let row = stats.to_quantity_row();
    fullmag_quantities::eval_global_scalar(id, &row)
}

pub(crate) fn active_fdm_preview_quantities(
    engine: FdmEngine,
    plan: &FdmPlanIR,
    quantities: &[&str],
) -> Vec<&'static str> {
    filter_active_quantities(quantities, |id| fdm_quantity_is_active(engine, plan, id))
}

/// Return the canonical active spatial fields for the CPU multilayer FDM
/// snapshot path.  Multilayer plans intentionally expose a smaller IR than
/// single-grid FDM, so this filter is kept beside the shared catalog rather
/// than duplicated in the solver or API handlers.
pub(crate) fn active_fdm_multilayer_preview_quantities(
    plan: &FdmMultilayerPlanIR,
    quantities: &[&str],
) -> Vec<&'static str> {
    filter_active_quantities(quantities, |id| fdm_multilayer_quantity_is_active(plan, id))
}

pub(crate) fn active_fem_preview_quantities(
    engine: FemEngine,
    plan: &FemPlanIR,
    quantities: &[&str],
) -> Vec<&'static str> {
    filter_active_quantities(quantities, |id| fem_quantity_is_active(engine, plan, id))
}

fn filter_active_quantities(
    quantities: &[&str],
    mut is_active: impl FnMut(QuantityId) -> bool,
) -> Vec<&'static str> {
    let mut filtered = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for quantity in quantities
        .iter()
        .filter_map(|quantity| normalize_quantity_id(quantity).ok())
    {
        if !is_active(quantity) {
            continue;
        }
        let name = quantity.as_str();
        if seen.insert(name) {
            filtered.push(name);
        }
    }
    filtered
}

fn has_values(values: &Option<Vec<f64>>) -> bool {
    values.as_ref().is_some_and(|values| !values.is_empty())
}

fn has_nonzero_external_field(field: Option<[f64; 3]>) -> bool {
    field.is_some_and(|field| field.into_iter().any(|component| component != 0.0))
}

fn fdm_quantity_is_active(engine: FdmEngine, plan: &FdmPlanIR, id: QuantityId) -> bool {
    let engine_exposes = match engine {
        FdmEngine::CpuReference | FdmEngine::CpuNativeHpc => {
            crate::fdm::cpu::reference::can_materialize_preview_quantity(id)
        }
        FdmEngine::CudaFdm => crate::fdm::gpu::cuda::native::can_materialize_preview_quantity(id),
    };
    engine_exposes && fdm_plan_enables_quantity(plan, id)
}

fn fdm_plan_enables_quantity(plan: &FdmPlanIR, id: QuantityId) -> bool {
    match id {
        QuantityId::M | QuantityId::HEff | QuantityId::Torque => true,
        QuantityId::FrozenSpins => plan.frozen_spins.is_some(),
        QuantityId::HEx => plan.enable_exchange,
        QuantityId::HDemag => plan.enable_demag,
        QuantityId::HExt => has_nonzero_external_field(plan.external_field),
        QuantityId::HDrive => {
            plan.field_drives.iter().any(|drive| drive.enabled)
                || !plan.mask_field_term_bases.is_empty()
        }
        QuantityId::HOe => plan.has_oersted_cylinder || plan.oersted_field_xyz.is_some()
            || plan.spin_transport_plans.iter().any(|transport| {
                transport.fdm_cpu_double.as_ref().is_some_and(|descriptor| descriptor.oersted_source_bound)
                    || transport.fdm_gpu_double.as_ref().is_some_and(|descriptor| descriptor.oersted_source_bound)
                    || transport.fdm_cpu_double_reciprocal.as_ref().is_some_and(|descriptor| descriptor.oersted_source_bound)
                    || transport.fdm_cpu_double_transient.as_ref().is_some_and(|descriptor| descriptor.steady_operator.oersted_source_bound)
            }),
        QuantityId::HAni => fdm_has_uniaxial_anisotropy(&plan.material),
        QuantityId::HAniCubic => fdm_has_cubic_anisotropy(&plan.material),
        QuantityId::HDmi => plan.interfacial_dmi.is_some(),
        QuantityId::HDmiRotated => plan.rotated_interfacial_dmi.is_some(),
        QuantityId::HDmiBulk => plan.bulk_dmi.is_some(),
        QuantityId::HMel => {
            plan.mel_b1.is_some() || plan.mel_b2.is_some() || plan.elastodynamics.is_some()
        }
        QuantityId::U
        | QuantityId::UDot
        | QuantityId::Eps
        | QuantityId::Sigma
        | QuantityId::EdenEl
        | QuantityId::EdenMel
        | QuantityId::EdenKinEl
        | QuantityId::OmegaRot
        | QuantityId::SigmaRot
        | QuantityId::Pressure
        | QuantityId::OmegaLatDot
        | QuantityId::SigmaEdh => plan.elastodynamics.is_some(),
        QuantityId::PhiE | QuantityId::EField | QuantityId::DField => plan
            .elastodynamics
            .as_ref()
            .is_some_and(|elasto| elasto.has_piezoelectricity),
        QuantityId::HTherm => plan
            .temperature
            .is_some_and(|temperature| temperature > 0.0),
        QuantityId::EdenEx => plan.enable_exchange,
        QuantityId::EdenDemag => plan.enable_demag,
        QuantityId::EdenExt => has_nonzero_external_field(plan.external_field),
        QuantityId::EdenDrive => {
            plan.field_drives.iter().any(|drive| drive.enabled)
                || !plan.mask_field_term_bases.is_empty()
        }
        QuantityId::EdenAni => {
            fdm_has_uniaxial_anisotropy(&plan.material) || fdm_has_cubic_anisotropy(&plan.material)
        }
        QuantityId::EdenDmi => {
            plan.interfacial_dmi.is_some()
                || plan.rotated_interfacial_dmi.is_some()
                || plan.bulk_dmi.is_some()
        }
        QuantityId::EdenRotatedDmi => plan.rotated_interfacial_dmi.is_some(),
        QuantityId::EdenTotal => true,
        QuantityId::MatMs | QuantityId::MatAex | QuantityId::MatAlpha => true,
        QuantityId::HAnt => {
            !plan.antenna_zeeman_masks.is_empty() || !plan.solved_antenna_drive_bases.is_empty()
        }
        QuantityId::VElectric | QuantityId::JCharge => !plan.fdm_gpu_charge_transports.is_empty(),
        // These are exportable snapshots, not live-preview channels.
        QuantityId::GlStrain | QuantityId::Pk1Stress | QuantityId::Pk2Stress => false,
        QuantityId::DemagPhi
        | QuantityId::EEx
        | QuantityId::EDemag
        | QuantityId::EExt
        | QuantityId::EDrive
        | QuantityId::EAni
        | QuantityId::EDmi
        | QuantityId::ERotatedDmi
        | QuantityId::EEl
        | QuantityId::EKinEl
        | QuantityId::ETotal
        | QuantityId::ElasticResidualNorm
        | QuantityId::ModeAmplitude
        | QuantityId::ModeReal
        | QuantityId::ModeImag
        | QuantityId::ModePhase
        | QuantityId::MatDind
        | QuantityId::MatDbulk
        | QuantityId::DmDt
        | QuantityId::SpinPotential
        | QuantityId::SpinCurrentTensor
        | QuantityId::TorqueStt
        | QuantityId::TorqueSot
        | QuantityId::EMel
        | QuantityId::ModeHybridizationIndex
        | QuantityId::MtjResistance
        | QuantityId::MtjConductance
        | QuantityId::MtjVoltage
        | QuantityId::MtjCurrent
        | QuantityId::MtjTmr
        | QuantityId::MtjJoulePower
        | QuantityId::MtjBreakdownRatio
        | QuantityId::SpinDiodeRectifiedVoltage
        | QuantityId::SpinDiodeInPhase
        | QuantityId::SpinDiodeQuadrature
        | QuantityId::SpinDiodeSensitivity
        | QuantityId::VortexCoreState
        | QuantityId::VortexCoreLocalEnergy => false,
    }
}

fn fdm_multilayer_quantity_is_active(plan: &FdmMultilayerPlanIR, id: QuantityId) -> bool {
    match id {
        QuantityId::M
        | QuantityId::HEff
        | QuantityId::Torque
        | QuantityId::EdenTotal
        | QuantityId::MatMs
        | QuantityId::MatAex
        | QuantityId::MatAlpha => true,
        QuantityId::HEx | QuantityId::EdenEx => plan.enable_exchange,
        QuantityId::HDemag | QuantityId::EdenDemag => plan.enable_demag,
        QuantityId::HExt | QuantityId::EdenExt => has_nonzero_external_field(plan.external_field),
        QuantityId::HAni | QuantityId::EdenAni => plan.layers.iter().any(|layer| {
            layer.material.uniaxial_anisotropy_ku1.is_some()
                || layer.material.uniaxial_anisotropy_ku2.is_some()
        }),
        QuantityId::HAniCubic => plan.layers.iter().any(|layer| {
            layer.material.cubic_anisotropy_kc1.is_some()
                || layer.material.cubic_anisotropy_kc2.is_some()
                || layer.material.cubic_anisotropy_kc3.is_some()
        }),
        QuantityId::HDmi => plan.interfacial_dmi.is_some(),
        QuantityId::HDmiRotated => plan.rotated_interfacial_dmi.is_some(),
        QuantityId::HDmiBulk => plan.bulk_dmi.is_some(),
        QuantityId::EdenDmi => {
            plan.interfacial_dmi.is_some()
                || plan.rotated_interfacial_dmi.is_some()
                || plan.bulk_dmi.is_some()
        }
        QuantityId::EdenRotatedDmi => plan.rotated_interfacial_dmi.is_some(),
        // The multilayer IR does not yet retain drive, antenna, thermal,
        // magnetoelastic, transport, or electric-field terms.  They must stay
        // unavailable rather than being inferred from another plan family.
        QuantityId::FrozenSpins => plan.frozen_spins.is_some(),
        QuantityId::HMel
        | QuantityId::U
        | QuantityId::UDot
        | QuantityId::Eps
        | QuantityId::Sigma
        | QuantityId::EdenEl
        | QuantityId::EdenMel
        | QuantityId::EdenKinEl
        | QuantityId::OmegaRot
        | QuantityId::SigmaRot
        | QuantityId::Pressure
        | QuantityId::OmegaLatDot
        | QuantityId::SigmaEdh => plan.elastodynamics.is_some(),
        QuantityId::PhiE | QuantityId::EField | QuantityId::DField => plan
            .elastodynamics
            .as_ref()
            .is_some_and(|elasto| elasto.has_piezoelectricity),
        // Finite-strain and Piola stress are exported as scheduled fields only.
        QuantityId::GlStrain | QuantityId::Pk1Stress | QuantityId::Pk2Stress => false,
        QuantityId::HOe => plan
            .mtj_transport
            .as_ref()
            .is_some_and(|transport| transport.oersted.enabled || transport.oersted.field_line_basis.is_some()),
        QuantityId::HDrive
        | QuantityId::HAnt
        | QuantityId::HTherm
        | QuantityId::EdenDrive
        | QuantityId::VElectric
        | QuantityId::JCharge
        | QuantityId::DemagPhi
        | QuantityId::EEx
        | QuantityId::EDemag
        | QuantityId::EExt
        | QuantityId::EDrive
        | QuantityId::EAni
        | QuantityId::EDmi
        | QuantityId::ERotatedDmi
        | QuantityId::EEl
        | QuantityId::EKinEl
        | QuantityId::ETotal
        | QuantityId::ElasticResidualNorm
        | QuantityId::ModeAmplitude
        | QuantityId::ModeReal
        | QuantityId::ModeImag
        | QuantityId::ModePhase
        | QuantityId::MatDind
        | QuantityId::MatDbulk
        | QuantityId::DmDt
        | QuantityId::SpinPotential
        | QuantityId::SpinCurrentTensor
        | QuantityId::TorqueStt
        | QuantityId::TorqueSot
        | QuantityId::EMel
        | QuantityId::ModeHybridizationIndex
        | QuantityId::MtjResistance
        | QuantityId::MtjConductance
        | QuantityId::MtjVoltage
        | QuantityId::MtjCurrent
        | QuantityId::MtjTmr
        | QuantityId::MtjJoulePower
        | QuantityId::MtjBreakdownRatio
        | QuantityId::SpinDiodeRectifiedVoltage
        | QuantityId::SpinDiodeInPhase
        | QuantityId::SpinDiodeQuadrature
        | QuantityId::SpinDiodeSensitivity
        | QuantityId::VortexCoreState
        | QuantityId::VortexCoreLocalEnergy => false,
    }
}

fn fem_plan_has_antenna_field(plan: &FemPlanIR) -> bool {
    !plan.antenna_zeeman_masks.is_empty()
        || !plan.solved_antenna_drive_bases.is_empty()
        || plan.current_modules.iter().any(|module| {
            matches!(
                module,
                fullmag_ir::CurrentModuleIR::AntennaFieldSource {
                    model: fullmag_ir::AntennaFieldSourceModelIR::Mqs2p5dAz,
                    antenna: Some(_),
                    drive: Some(_),
                    ..
                }
            )
        })
}

fn fem_quantity_is_active(engine: FemEngine, plan: &FemPlanIR, id: QuantityId) -> bool {
    let engine_exposes = match engine {
        // The CPU reference FEM observables already carry the resolved
        // antenna field, while the native GPU ABI has no H_ant observable.
        // Keep the GPU lane fail-closed until its device snapshot contract is
        // qualified; the interactive GPU path must not inherit this preview
        // capability by accident.
        FemEngine::CpuNative if id == QuantityId::HAnt => fem_plan_has_antenna_field(plan),
        FemEngine::CpuNative | FemEngine::NativeGpu => {
            crate::native_fem::can_materialize_preview_quantity(plan, id)
        }
    };
    engine_exposes && fem_plan_enables_quantity(plan, id)
}

fn fem_plan_enables_quantity(plan: &FemPlanIR, id: QuantityId) -> bool {
    match id {
        QuantityId::M | QuantityId::HEff | QuantityId::Torque => true,
        QuantityId::FrozenSpins => plan.frozen_spins.is_some(),
        QuantityId::HEx => plan.enable_exchange,
        QuantityId::HDemag => plan.enable_demag,
        QuantityId::DemagPhi => plan.enable_demag,
        QuantityId::HExt => has_nonzero_external_field(plan.external_field),
        QuantityId::HAnt => fem_plan_has_antenna_field(plan),
        QuantityId::HDrive => {
            plan.field_drives.iter().any(|drive| drive.enabled)
                || !plan.mask_field_term_bases.is_empty()
        }
        QuantityId::HAni => material_has_uniaxial_anisotropy(&plan.material),
        QuantityId::HAniCubic => material_has_cubic_anisotropy(&plan.material),
        QuantityId::HDmi => plan.interfacial_dmi.is_some() || has_values(&plan.dind_field),
        QuantityId::HDmiRotated => plan.rotated_interfacial_dmi.is_some(),
        QuantityId::HDmiBulk => plan.bulk_dmi.is_some() || has_values(&plan.dbulk_field),
        QuantityId::HMel => plan.magnetoelastic.is_some() || plan.mechanics.is_some(),
        QuantityId::HOe => {
            plan.has_oersted_cylinder
                || plan.oersted_field_xyz.is_some()
                || !plan.current_modules.is_empty()
        }
        QuantityId::HTherm => plan
            .temperature
            .is_some_and(|temperature| temperature > 0.0),
        QuantityId::EdenEx => plan.enable_exchange,
        QuantityId::EdenDemag => plan.enable_demag,
        QuantityId::EdenExt => has_nonzero_external_field(plan.external_field),
        QuantityId::EdenDrive => {
            plan.field_drives.iter().any(|drive| drive.enabled)
                || !plan.mask_field_term_bases.is_empty()
        }
        QuantityId::EdenAni => {
            material_has_uniaxial_anisotropy(&plan.material)
                || material_has_cubic_anisotropy(&plan.material)
        }
        QuantityId::EdenDmi => {
            plan.interfacial_dmi.is_some()
                || has_values(&plan.dind_field)
                || plan.rotated_interfacial_dmi.is_some()
                || plan.bulk_dmi.is_some()
                || has_values(&plan.dbulk_field)
        }
        // Native FEM publishes rotated interfacial DMI through the aggregate
        // DMI observable; it has no separate rotated energy-density field.
        QuantityId::EdenRotatedDmi => false,
        QuantityId::EdenTotal => true,
        QuantityId::VElectric | QuantityId::JCharge => {
            !plan.charge_transport_plans.is_empty() || !plan.spin_transport_plans.is_empty()
        }
        QuantityId::SpinPotential | QuantityId::SpinCurrentTensor => {
            !plan.spin_transport_plans.is_empty()
        }
        QuantityId::TorqueStt => plan.current_density.is_some() && plan.stt_degree.is_some(),
        QuantityId::TorqueSot => plan.spin_torque_contract.as_ref().is_some_and(|contract| {
            contract.formula_version == "prescribed_sot.fullmag.v1"
        }),
        // These quantities are file exports, not FEM live-preview fields.
        QuantityId::GlStrain | QuantityId::Pk1Stress | QuantityId::Pk2Stress => false,
        QuantityId::EEx
        | QuantityId::U
        | QuantityId::Eps
        | QuantityId::Sigma
        | QuantityId::EDemag
        | QuantityId::EExt
        | QuantityId::EDrive
        | QuantityId::EAni
        | QuantityId::EDmi
        | QuantityId::ERotatedDmi
        | QuantityId::EEl
        | QuantityId::EKinEl
        | QuantityId::ETotal
        | QuantityId::ElasticResidualNorm
        | QuantityId::ModeAmplitude
        | QuantityId::ModeReal
        | QuantityId::ModeImag
        | QuantityId::ModePhase
        | QuantityId::MatMs
        | QuantityId::MatAex
        | QuantityId::MatAlpha
        | QuantityId::MatDind
        | QuantityId::MatDbulk
        | QuantityId::DmDt
        | QuantityId::UDot
        | QuantityId::EMel
        | QuantityId::EdenEl
        | QuantityId::EdenMel
        | QuantityId::EdenKinEl
        | QuantityId::OmegaRot
        | QuantityId::SigmaRot
        | QuantityId::Pressure
        | QuantityId::OmegaLatDot
        | QuantityId::SigmaEdh
        | QuantityId::PhiE
        | QuantityId::EField
        | QuantityId::DField
        | QuantityId::ModeHybridizationIndex
        | QuantityId::MtjResistance
        | QuantityId::MtjConductance
        | QuantityId::MtjVoltage
        | QuantityId::MtjCurrent
        | QuantityId::MtjTmr
        | QuantityId::MtjJoulePower
        | QuantityId::MtjBreakdownRatio
        | QuantityId::SpinDiodeRectifiedVoltage
        | QuantityId::SpinDiodeInPhase
        | QuantityId::SpinDiodeQuadrature
        | QuantityId::SpinDiodeSensitivity
        | QuantityId::VortexCoreState
        | QuantityId::VortexCoreLocalEnergy => false,
    }
}

fn fdm_has_uniaxial_anisotropy(material: &FdmMaterialIR) -> bool {
    material.uniaxial_anisotropy_ku1.is_some() || material.uniaxial_anisotropy_ku2.is_some()
}

fn fdm_has_cubic_anisotropy(material: &FdmMaterialIR) -> bool {
    material.cubic_anisotropy_kc1.is_some()
        || material.cubic_anisotropy_kc2.is_some()
        || material.cubic_anisotropy_kc3.is_some()
}

fn material_has_uniaxial_anisotropy(material: &MaterialIR) -> bool {
    material.uniaxial_anisotropy.is_some() || material.uniaxial_anisotropy_k2.is_some()
}

fn material_has_cubic_anisotropy(material: &MaterialIR) -> bool {
    material.cubic_anisotropy_kc1.is_some()
        || material.cubic_anisotropy_kc2.is_some()
        || material.cubic_anisotropy_kc3.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::{
        DriveActivationIR, ExchangeBoundaryCondition, ExecutionPrecision, FdmLayerPlanIR,
        FdmMaterialIR, FdmMultilayerPlanIR, FdmMultilayerSummaryIR, FemDomainMeshModeIR,
        FieldDriveKindIR, FieldSpatialProfileIR, FieldTargetIR, FieldTimeOriginIR,
        IntegratorChoice, MeshIR, RegionalFieldDriveIR, ResolvedFrozenSpinsPlanIR,
        SelectionAuthoredFingerprintIR, SelectionCertificateIR, TimeDependenceIR,
        RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION, SELECTION_CERTIFICATE_SCHEMA_VERSION,
    };
    use std::collections::HashMap;

    fn fdm_plan() -> FdmPlanIR {
        FdmPlanIR {
            enable_exchange: true,
            enable_demag: false,
            ..FdmPlanIR::default()
        }
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn cuda_preview_exposes_resolved_antenna_field() {
        let mut plan = fdm_plan();
        plan.antenna_zeeman_masks = vec![fullmag_ir::ResolvedAntennaZeemanMaskIR {
            source: "antenna_1".into(),
            object: "free".into(),
            amplitude_b_t: 1.0e-3,
            direction: [0.0, 1.0, 0.0],
            spatial_profile: None,
            waveform: None,
            field_xyz: vec![[0.0, 1.0, 0.0]; plan.initial_magnetization.len()],
        }];

        assert_eq!(
            active_fdm_preview_quantities(FdmEngine::CudaFdm, &plan, &["H_ant"]),
            vec!["H_ant"]
        );
    }

    fn fdm_multilayer_plan() -> FdmMultilayerPlanIR {
        let layer = FdmLayerPlanIR {
            rotated_interfacial_dmi: None,
            magnet_name: "layer".to_string(),
            layer_id: "layer:layer".to_string(),
            object_id: "layer".to_string(),
            native_grid: [1, 1, 1],
            native_cell_size: [1.0, 1.0, 1.0],
            native_origin: [0.0, 0.0, 0.0],
            native_active_mask: None,
            native_region_mask: None,
            native_region_legend: None,
            initial_magnetization: vec![[1.0, 0.0, 0.0]],
            material: FdmMaterialIR {
                name: "Py".to_string(),
                saturation_magnetisation: 8.0e5,
                exchange_stiffness: 1.3e-11,
                damping: 0.02,
                ..FdmMaterialIR::default()
            },
            convolution_grid: [1, 1, 1],
            convolution_cell_size: [1.0, 1.0, 1.0],
            convolution_origin: [0.0, 0.0, 0.0],
            transfer_kind: "identity".to_string(),
        };

        FdmMultilayerPlanIR {
            mode: "three_d".to_string(),
            common_cells: [1, 1, 1],
            requested_common_cell_size: None,
            grid_certificate: None,
            layers: vec![layer],
            frozen_spins: None,
            enable_exchange: true,
            enable_demag: false,
            fft: None,
            external_field: None,
            interfacial_dmi: None,
            dmi_interface_normal: None,
            rotated_interfacial_dmi: None,
            bulk_dmi: None,
            gyromagnetic_ratio: 2.211e5,
            precision: ExecutionPrecision::Double,
            precision_policy: fullmag_ir::FdmPrecisionPolicyIR::default(),
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            periodicity: None,
            resolved_periodic_images: None,
            integrator: IntegratorChoice::Heun,
            fixed_timestep: Some(1e-13),
            field_refresh: None,
            relaxation: None,
            interlayer_couplings: Vec::new(),
            exchange_bias_interfaces: Vec::new(),
            interfacial_anisotropies: Vec::new(),
            mtj_transport: None,
            mtj_circuit: None,
            tier2_spin_transport: None,
            planner_summary: FdmMultilayerSummaryIR {
                requested_strategy: "multilayer_convolution".to_string(),
                selected_strategy: "multilayer_convolution".to_string(),
                requested_mode: "three_d".to_string(),
                resolved_mode: "three_d".to_string(),
                eligibility: "eligible".to_string(),
                estimated_pair_kernels: 0,
                estimated_unique_kernels: 0,
                estimated_kernel_bytes: 0,
                warnings: Vec::new(),
            },
            elastodynamics: None,
            voronoi_realizations: Vec::new(),
            temperature: None,
            thermal_seed_config: None,
        }
    }

    fn frozen_spins_plan(mask: Vec<bool>) -> ResolvedFrozenSpinsPlanIR {
        let active_dof_count = mask.len() as u64;
        let frozen_dof_count = mask.iter().filter(|frozen| **frozen).count() as u64;
        let free_dof_count = active_dof_count - frozen_dof_count;
        ResolvedFrozenSpinsPlanIR {
            schema_version: RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION.to_string(),
            constraint_ids: vec!["viewport-mask".to_string()],
            frozen_mask: mask,
            active_dof_count,
            frozen_dof_count,
            free_dof_count,
            mask_sha256: "a".repeat(64),
            grid_or_mesh_fingerprint: "quantity-carrier".to_string(),
            source_state_revision: Some(1),
            all_active_dofs_frozen: active_dof_count > 0 && free_dof_count == 0,
            certificate: SelectionCertificateIR {
                schema_version: SELECTION_CERTIFICATE_SCHEMA_VERSION.to_string(),
                evaluator_id: "selection.dof_point.v1".to_string(),
                constraint_ids: vec!["viewport-mask".to_string()],
                authored_fingerprints: vec![SelectionAuthoredFingerprintIR {
                    constraint_id: "viewport-mask".to_string(),
                    selector_sha256: "b".repeat(64),
                }],
                raw_candidate_dof_count: frozen_dof_count,
                inactive_candidate_dof_count: 0,
                active_dof_count,
                frozen_dof_count,
                free_dof_count,
                bounds_m: None,
                grid_or_mesh_fingerprint: "quantity-carrier".to_string(),
                source_state_revision: Some(1),
                mask_sha256: "a".repeat(64),
                resolved_reference_sha256: "c".repeat(64),
                warnings: Vec::new(),
            },
        }
    }

    fn fem_plan() -> FemPlanIR {
        FemPlanIR {
            gpu_bb_preconditioner: None,
            mesh_name: "unit_tet".to_string(),
            mesh_source: None,
            mesh: MeshIR {
                quadratic_geometry: None,
                mesh_name: "unit_tet".to_string(),
                nodes: vec![
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                element_markers: vec![1],
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
                boundary_markers: vec![1],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: HashMap::new(),
            },
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            mesh_build_report: None,
            domain_mesh_mode: FemDomainMeshModeIR::MergedMagneticMesh,
            domain_frame: None,
            fe_order: 1,
            hmax: 0.4,
            initial_magnetization: vec![[1.0, 0.0, 0.0]; 4],
            frozen_spins: None,
            enable_exchange: true,
            enable_demag: false,
            material: MaterialIR {
                name: "mat".to_string(),
                saturation_magnetisation: 8.0e5,
                exchange_stiffness: 1.0e-11,
                damping: 0.01,
                uniaxial_anisotropy: None,
                uniaxial_anisotropy_k2: None,
                anisotropy_axis: None,
                cubic_anisotropy_kc1: None,
                cubic_anisotropy_kc2: None,
                cubic_anisotropy_kc3: None,
                cubic_anisotropy_axis1: None,
                cubic_anisotropy_axis2: None,
                ms_field: None,
                a_field: None,
                alpha_field: None,
                ku_field: None,
                ku2_field: None,
                kc1_field: None,
                kc2_field: None,
                kc3_field: None,
                interfacial_dmi: None,
                bulk_dmi: None,
                dind_field: None,
                dbulk_field: None,
                exchange_stiffness_perp: None,
                a_perp_field: None,
                curie_temperature: None,
                curie_temperature_field: None,
            },
            anisotropy_axis_field: None,
            ms_element_field: None,
            a_element_field: None,
            region_materials: Vec::new(),
            external_field: None,
            antenna_zeeman_masks: Vec::new(),
            solved_antenna_drive_bases: Vec::new(),
            field_drives: Vec::new(),
            field_drive_geometry_masks: Vec::new(),
            mask_field_term_bases: Vec::new(),
            time_stage: Default::default(),
            current_modules: Vec::new(),
            charge_transport_plans: Vec::new(),
            spin_transport_plans: Vec::new(),
            gyromagnetic_ratio: 2.211e5,
            precision: ExecutionPrecision::Double,
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            integrator: Some(IntegratorChoice::Heun),
            fixed_timestep: Some(1.0e-13),
            adaptive_timestep: None,
            field_refresh: None,
            relaxation: None,
            demag_realization: None,
            air_box_config: None,
            interfacial_dmi: None,
            rotated_interfacial_dmi: None,
            dmi_interface_normal: None,
            dmi_normal_field: None,
            bulk_dmi: None,
            dind_field: None,
            dbulk_field: None,
            temperature: None,
            current_density: None,
            stt_degree: None,
            stt_beta: None,
            stt_spin_polarization: None,
            stt_lambda: None,
            stt_epsilon_prime: None,
            stt_thickness: None,
            stt_fixed_layer_position: None,
            spin_torque_contract: None,
            has_oersted_cylinder: false,
            oersted_current: None,
            oersted_radius: None,
            oersted_center: None,
            oersted_axis: None,
            oersted_field_xyz: None,
            oersted_time_dep_kind: 0,
            oersted_time_dep_freq: 0.0,
            oersted_time_dep_phase: 0.0,
            oersted_time_dep_offset: 0.0,
            oersted_time_dep_t_on: 0.0,
            oersted_time_dep_t_off: 0.0,
            magnetoelastic: None,
            mechanics: None,
            demag_solver_policy: None,
            thermal_seed_config: None,
            oersted_realization: None,
            gpu_device_index: None,
            mfem_device_string: None,
            use_consistent_mass: None,
            mtj_interfaces: None,
            voronoi_realizations: Vec::new(),
            exchange_normal_field: None,
            allow_zero_ms: false,
            llb: None,
        }
    }

    #[test]
    fn fdm_cached_quantities_follow_active_terms_and_engine_observables() {
        let mut plan = fdm_plan();
        let quantities = [
            "m", "H_ex", "H_demag", "H_ext", "torque", "H_ani", "H_dmi", "H_eff", "H_oe",
        ];

        assert_eq!(
            active_fdm_preview_quantities(FdmEngine::CudaFdm, &plan, &quantities),
            vec!["m", "H_ex", "torque", "H_eff"]
        );

        plan.enable_demag = true;
        plan.external_field = Some([0.0, 0.0, 1.0]);
        plan.material.uniaxial_anisotropy_ku1 = Some(1.0e5);
        plan.interfacial_dmi = Some(1.0e-3);
        plan.has_oersted_cylinder = true;

        assert_eq!(
            active_fdm_preview_quantities(FdmEngine::CudaFdm, &plan, &quantities),
            vec!["m", "H_ex", "H_demag", "H_ext", "torque", "H_ani", "H_eff", "H_oe"]
        );
        assert_eq!(
            active_fdm_preview_quantities(FdmEngine::CpuReference, &plan, &quantities),
            vec!["m", "H_ex", "H_demag", "H_ext", "torque", "H_ani", "H_dmi", "H_eff", "H_oe"]
        );
    }

    #[test]
    fn frozen_spins_quantity_is_advertised_only_for_plans_with_a_resolved_mask() {
        let requested = ["frozen_spins"];
        let mut fdm = fdm_plan();
        assert!(
            active_fdm_preview_quantities(FdmEngine::CpuReference, &fdm, &requested).is_empty()
        );
        fdm.frozen_spins = Some(frozen_spins_plan(vec![true]));
        assert_eq!(
            active_fdm_preview_quantities(FdmEngine::CpuReference, &fdm, &requested),
            vec!["frozen_spins"]
        );
        assert_eq!(
            active_fdm_preview_quantities(FdmEngine::CudaFdm, &fdm, &requested),
            vec!["frozen_spins"]
        );

        let mut fem = fem_plan();
        assert!(active_fem_preview_quantities(FemEngine::CpuNative, &fem, &requested).is_empty());
        fem.frozen_spins = Some(frozen_spins_plan(vec![true, false, false, true]));
        assert_eq!(
            active_fem_preview_quantities(FemEngine::CpuNative, &fem, &requested),
            vec!["frozen_spins"]
        );
        assert_eq!(
            active_fem_preview_quantities(FemEngine::NativeGpu, &fem, &requested),
            vec!["frozen_spins"]
        );
    }

    #[test]
    fn zero_zeeman_field_does_not_advertise_external_field_quantities() {
        let quantities = ["H_ext", "eden_ext"];
        let mut fdm = fdm_plan();
        fdm.external_field = Some([0.0, -0.0, 0.0]);
        let mut fem = fem_plan();
        fem.external_field = Some([0.0, -0.0, 0.0]);

        assert!(active_fdm_preview_quantities(FdmEngine::CudaFdm, &fdm, &quantities).is_empty());
        assert!(active_fem_preview_quantities(FemEngine::CpuNative, &fem, &quantities).is_empty());
    }

    #[test]
    fn fdm_cpu_energy_density_quantities_follow_active_energy_terms() {
        let mut plan = fdm_plan();
        plan.external_field = Some([0.0, 0.0, 1.0]);
        let quantities = [
            "eden_ex",
            "eden_demag",
            "eden_ext",
            "eden_ani",
            "eden_dmi",
            "eden_total",
        ];

        assert_eq!(
            active_fdm_preview_quantities(FdmEngine::CpuReference, &plan, &quantities),
            vec!["eden_ex", "eden_ext", "eden_total"]
        );
        assert_eq!(
            active_fdm_preview_quantities(FdmEngine::CudaFdm, &plan, &quantities),
            vec!["eden_ex", "eden_ext", "eden_total"]
        );

        plan.enable_demag = true;
        plan.material.uniaxial_anisotropy_ku1 = Some(1.0e5);
        plan.interfacial_dmi = Some(1.0e-3);

        assert_eq!(
            active_fdm_preview_quantities(FdmEngine::CpuReference, &plan, &quantities),
            vec![
                "eden_ex",
                "eden_demag",
                "eden_ext",
                "eden_ani",
                "eden_dmi",
                "eden_total"
            ]
        );
        assert_eq!(
            active_fdm_preview_quantities(FdmEngine::CudaFdm, &plan, &quantities),
            vec![
                "eden_ex",
                "eden_demag",
                "eden_ext",
                "eden_ani",
                "eden_dmi",
                "eden_total"
            ]
        );
    }

    #[test]
    fn fem_cached_quantities_follow_active_terms() {
        let mut plan = fem_plan();
        let quantities = [
            "m", "H_ex", "H_demag", "H_ext", "torque", "H_ani", "H_eff", "H_mel",
        ];

        assert_eq!(
            active_fem_preview_quantities(FemEngine::NativeGpu, &plan, &quantities),
            vec!["m", "H_ex", "torque", "H_eff"]
        );

        plan.enable_demag = true;
        plan.external_field = Some([1.0, 0.0, 0.0]);
        plan.material.uniaxial_anisotropy = Some(1.0e5);

        assert_eq!(
            active_fem_preview_quantities(FemEngine::NativeGpu, &plan, &quantities),
            vec!["m", "H_ex", "H_demag", "H_ext", "torque", "H_ani", "H_eff"]
        );
        assert_eq!(
            active_fem_preview_quantities(FemEngine::CpuNative, &plan, &quantities),
            vec!["m", "H_ex", "H_demag", "H_ext", "torque", "H_ani", "H_eff"]
        );
    }

    #[test]
    fn fem_cpu_preview_exposes_resolved_antenna_field_only_when_configured() {
        let mut plan = fem_plan();
        assert!(active_fem_preview_quantities(FemEngine::CpuNative, &plan, &["H_ant"],).is_empty());

        plan.antenna_zeeman_masks = vec![fullmag_ir::ResolvedAntennaZeemanMaskIR {
            source: "antenna_1".into(),
            object: "magnet_1".into(),
            amplitude_b_t: 1.0e-3,
            direction: [0.0, 1.0, 0.0],
            spatial_profile: None,
            waveform: None,
            field_xyz: vec![[0.0, 1.0, 0.0]; plan.initial_magnetization.len()],
        }];

        assert_eq!(
            active_fem_preview_quantities(FemEngine::CpuNative, &plan, &["H_ant"]),
            vec!["H_ant"]
        );
        assert!(active_fem_preview_quantities(FemEngine::NativeGpu, &plan, &["H_ant"]).is_empty());
    }

    #[test]
    fn fem_energy_density_quantities_follow_active_energy_terms() {
        let mut plan = fem_plan();
        let quantities = [
            "eden_ex",
            "eden_demag",
            "eden_ext",
            "eden_ani",
            "eden_dmi",
            "eden_total",
        ];

        assert_eq!(
            active_fem_preview_quantities(FemEngine::NativeGpu, &plan, &quantities),
            vec!["eden_ex", "eden_total"]
        );
        assert_eq!(
            active_fem_preview_quantities(FemEngine::CpuNative, &plan, &quantities),
            vec!["eden_ex", "eden_total"]
        );

        plan.enable_demag = true;
        plan.external_field = Some([1.0, 0.0, 0.0]);
        plan.material.uniaxial_anisotropy = Some(1.0e5);
        plan.interfacial_dmi = Some(1.0e-3);

        assert_eq!(
            active_fem_preview_quantities(FemEngine::NativeGpu, &plan, &quantities),
            vec![
                "eden_ex",
                "eden_demag",
                "eden_ext",
                "eden_ani",
                "eden_dmi",
                "eden_total"
            ]
        );
        assert_eq!(
            active_fem_preview_quantities(FemEngine::CpuNative, &plan, &quantities),
            vec![
                "eden_ex",
                "eden_demag",
                "eden_ext",
                "eden_ani",
                "eden_dmi",
                "eden_total"
            ]
        );
    }

    #[test]
    fn rotated_dmi_energy_density_uses_fdm_aggregate_and_fem_aggregate_only() {
        let mut fdm = fdm_plan();
        assert!(!fdm_plan_enables_quantity(&fdm, QuantityId::EdenDmi));
        fdm.rotated_interfacial_dmi = Some(3.0e-3);
        assert!(fdm_plan_enables_quantity(&fdm, QuantityId::EdenDmi));
        for engine in [FdmEngine::CpuReference, FdmEngine::CudaFdm] {
            assert_eq!(
                active_fdm_preview_quantities(engine, &fdm, &["eden_dmi"]),
                vec!["eden_dmi"]
            );
        }

        let mut multilayer = fdm_multilayer_plan();
        assert!(!fdm_multilayer_quantity_is_active(
            &multilayer,
            QuantityId::EdenDmi
        ));
        multilayer.rotated_interfacial_dmi = Some(3.0e-3);
        assert_eq!(
            active_fdm_multilayer_preview_quantities(&multilayer, &["eden_dmi"]),
            vec!["eden_dmi"]
        );

        let mut fem = fem_plan();
        fem.rotated_interfacial_dmi = Some(3.0e-3);
        assert!(fem_plan_enables_quantity(&fem, QuantityId::EdenDmi));
        assert!(!fem_plan_enables_quantity(&fem, QuantityId::EdenRotatedDmi));
    }

    fn regional_field_drive() -> RegionalFieldDriveIR {
        RegionalFieldDriveIR {
            id: "drive".to_string(),
            name: "Drive".to_string(),
            kind: FieldDriveKindIR::Regional,
            enabled: true,
            target: FieldTargetIR::Global {},
            amplitude_b_t: 1.0e-3,
            direction: [1.0, 0.0, 0.0],
            spatial_profile: FieldSpatialProfileIR::Uniform {},
            waveform: TimeDependenceIR::Constant,
            time_origin: FieldTimeOriginIR::StageLocal,
            activation: DriveActivationIR::AllTimeEvolution {},
            migration: None,
        }
    }

    #[test]
    fn drive_provider_truth_matches_runtime_materializers() {
        let drive = regional_field_drive();
        let mut fdm = fdm_plan();
        fdm.field_drives.push(drive.clone());

        assert_eq!(
            active_fdm_preview_quantities(
                FdmEngine::CpuReference,
                &fdm,
                &["H_drive", "eden_drive"],
            ),
            vec!["H_drive"],
            "CPU FDM advertises exactly the drive quantities of its preview dispatcher"
        );
        assert_eq!(
            active_fdm_preview_quantities(FdmEngine::CudaFdm, &fdm, &["H_drive", "eden_drive"],),
            vec!["H_drive", "eden_drive"],
            "CUDA FDM resolves H_drive on the host and eden_drive natively"
        );

        let mut fem = fem_plan();
        fem.field_drives.push(drive);

        assert_eq!(
            active_fem_preview_quantities(FemEngine::CpuNative, &fem, &["H_drive", "eden_drive"],),
            vec!["H_drive"],
            "CPU FEM must follow the native field-observable dispatcher"
        );
        assert_eq!(
            active_fem_preview_quantities(FemEngine::NativeGpu, &fem, &["H_drive", "eden_drive"],),
            vec!["H_drive"],
            "GPU FEM must follow the native field-observable dispatcher"
        );

        fdm.field_drives[0].enabled = false;
        assert!(
            active_fdm_preview_quantities(FdmEngine::CudaFdm, &fdm, &["H_drive", "eden_drive"],)
                .is_empty(),
            "a disabled FDM drive is not an active provider term"
        );
        fem.field_drives[0].enabled = false;
        assert!(
            active_fem_preview_quantities(FemEngine::CpuNative, &fem, &["H_drive", "eden_drive"],)
                .is_empty(),
            "a disabled FEM drive is not an active provider term"
        );
    }

    #[test]
    fn fem_dmi_quantities_are_active_for_native_cpu_and_gpu_constants_and_fields() {
        let mut plan = fem_plan();
        let quantities = ["H_dmi", "H_dmi_bulk"];

        plan.interfacial_dmi = Some(1.0e-3);
        plan.bulk_dmi = Some(2.0e-3);
        assert_eq!(
            active_fem_preview_quantities(FemEngine::NativeGpu, &plan, &quantities),
            vec!["H_dmi", "H_dmi_bulk"]
        );
        assert_eq!(
            active_fem_preview_quantities(FemEngine::CpuNative, &plan, &quantities),
            vec!["H_dmi", "H_dmi_bulk"]
        );

        plan.interfacial_dmi = None;
        plan.bulk_dmi = None;
        plan.dind_field = Some(vec![1.0e-3, 1.1e-3]);
        plan.dbulk_field = Some(vec![2.0e-3, 2.1e-3]);
        assert_eq!(
            active_fem_preview_quantities(FemEngine::NativeGpu, &plan, &quantities),
            vec!["H_dmi", "H_dmi_bulk"]
        );
        assert_eq!(
            active_fem_preview_quantities(FemEngine::CpuNative, &plan, &quantities),
            vec!["H_dmi", "H_dmi_bulk"]
        );
    }

    #[test]
    fn rotated_dmi_quantities_are_plan_gated_and_exposed_only_by_materialized_lanes() {
        let quantities = ["H_rotated_dmi", "eden_rotated_dmi"];

        let mut fdm = fdm_plan();
        assert!(!fdm_plan_enables_quantity(&fdm, QuantityId::HDmiRotated));
        fdm.rotated_interfacial_dmi = Some(3.0e-3);
        assert!(fdm_plan_enables_quantity(&fdm, QuantityId::HDmiRotated));
        assert!(fdm_plan_enables_quantity(&fdm, QuantityId::EdenRotatedDmi));
        assert_eq!(
            active_fdm_preview_quantities(FdmEngine::CpuReference, &fdm, &quantities),
            vec!["H_rotated_dmi", "eden_rotated_dmi"]
        );
        assert_eq!(
            active_fdm_preview_quantities(FdmEngine::CudaFdm, &fdm, &quantities),
            vec!["H_rotated_dmi", "eden_rotated_dmi"]
        );

        let mut fem = fem_plan();
        assert!(!fem_plan_enables_quantity(&fem, QuantityId::HDmiRotated));
        fem.rotated_interfacial_dmi = Some(3.0e-3);
        assert!(fem_plan_enables_quantity(&fem, QuantityId::HDmiRotated));
        assert!(fem_plan_enables_quantity(&fem, QuantityId::EdenDmi));
        assert!(!fem_plan_enables_quantity(&fem, QuantityId::EdenRotatedDmi));
        assert!(active_fem_preview_quantities(FemEngine::CpuNative, &fem, &quantities).is_empty());
        assert!(active_fem_preview_quantities(FemEngine::NativeGpu, &fem, &quantities).is_empty());
    }
}
