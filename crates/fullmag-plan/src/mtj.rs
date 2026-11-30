//! Planning legality validation and multilayer FDM interface resolution for MTJ models.

use std::collections::{BTreeMap, BTreeSet};

use crate::{util, PlanError};
use fullmag_ir::{
    AxialCapSelectorIR, BackendTarget, BoxFaceSelectorIR, ChargeBoundaryIR, CouplingEndpointIR,
    CouplingKindIR, CouplingParametersIR, CurrentModuleIR, ExchangeBiasAfModelIR,
    ExternalCircuitTopologyIR, FdmLayerPlanIR, MaterialParameterFieldIR, MultilayerAxisIR,
    ProblemIR, ResolvedFdmExchangeBiasIR, ResolvedFdmInterfacialAnisotropyIR,
    ResolvedFdmInterlayerCouplingIR, SettlePipelineIR, SettleStepIR, StudyIR, SurfaceSelectorIR,
    TunnelBarrierFormulationIR, TunnelRefreshModeIR,
};

// §8 Canonical Fail-Closed Planner/Runtime Error Codes
pub const ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE: &str = "mtj_tunnel_barrier_unsupported_lane";
pub const ERR_MTJ_BROKEN_H1_UNIMPLEMENTED: &str = "mtj_broken_h1_unimplemented";
pub const ERR_MTJ_VOLUMETRIC_SIGMA_MISSING_THICKNESS: &str =
    "mtj_volumetric_sigma_missing_thickness";
pub const ERR_MTJ_TUNNEL_CONDUCTANCE_CONFLICT: &str = "mtj_tunnel_conductance_conflict";
pub const ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED: &str =
    "mtj_multilayer_fdm_feature_unqualified";
pub const ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED: &str = "mtj_mixed_certificate_v3_required";
pub const ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH: &str = "mtj_circuit_topology_mismatch";
pub const ERR_MTJ_CIRCUIT_DUPLICATE_TERMINAL_DRIVE: &str = "mtj_circuit_duplicate_terminal_drive";
pub const ERR_MTJ_UNIT_BIAS_SCALING_NONLINEAR_FORBIDDEN: &str =
    "mtj_unit_bias_scaling_nonlinear_forbidden";
pub const ERR_MTJ_REFRESH_EPSILON_MISSING: &str = "mtj_refresh_epsilon_missing";
pub const ERR_MTJ_VORONOI_SAMPLED_FIELD_UNSUPPORTED: &str = "mtj_voronoi_sampled_field_unsupported";
pub const ERR_MTJ_RELAXATION_NONCONSERVATIVE_STT_FORBIDDEN: &str =
    "mtj_relaxation_nonconservative_stt_forbidden";
pub const ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS: &str = "mtj_hysteresis_nonconservative_bias";
pub const ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN: &str = "mtj_forced_gpu_fallback_forbidden";
pub const ERR_MTJ_STRICT_GPU_RESIDENCY_VIOLATION: &str = "mtj_strict_gpu_residency_violation";
pub const ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED: &str = "mtj_barrier_breakdown_exceeded";
pub const ERR_MTJ_INCOMPATIBLE_ABI: &str = "mtj_incompatible_abi";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResolvedFdmMultilayerMtjInterfaces {
    pub interlayer_couplings: Vec<ResolvedFdmInterlayerCouplingIR>,
    pub exchange_bias_interfaces: Vec<ResolvedFdmExchangeBiasIR>,
    pub interfacial_anisotropies: Vec<ResolvedFdmInterfacialAnisotropyIR>,
}

/// True when the problem enables any Slice M1.1 MTJ interface (IEC, EB, or iPMA).
pub fn has_mtj_m1_fdm_interfaces(problem: &ProblemIR) -> bool {
    problem.couplings.iter().any(|c| {
        c.enabled
            && (c.kind == CouplingKindIR::InterlayerExchange
                || matches!(c.parameters, CouplingParametersIR::InterlayerExchange { .. }))
    }) || problem.exchange_bias_interfaces.iter().any(|eb| eb.enabled)
        || problem
            .interfacial_anisotropies
            .iter()
            .any(|ipma| ipma.enabled)
}

/// True when the problem declares any MTJ extension, tunnel barrier, circuit, or sweep.
pub fn has_any_mtj_feature(problem: &ProblemIR) -> bool {
    has_mtj_m1_fdm_interfaces(problem)
        || problem.tunnel_barriers.iter().any(|tb| tb.enabled)
        || problem.external_circuits.iter().any(|circ| circ.enabled)
        || matches!(
            problem.study,
            StudyIR::IvSweep { .. }
                | StudyIR::BiasCurrentSweep { .. }
                | StudyIR::RfFrequencySweep { .. }
        )
        || matches!(
            &problem.study,
            StudyIR::Hysteresis {
                record_electrical,
                per_layer_magnetization,
                dc_bias_current,
                circuit_id,
                ..
            } if *record_electrical
                || *per_layer_magnetization
                || *dc_bias_current != 0.0
                || circuit_id.is_some()
        )
}

fn is_direct_minimizer_method(method: &str) -> bool {
    matches!(
        method,
        "projected_gradient_bb" | "nonlinear_cg" | "tangent_plane_implicit"
    )
}

fn settle_step_uses_direct_minimizer(step: &SettleStepIR) -> bool {
    match step {
        SettleStepIR::Minimize { method, .. } | SettleStepIR::Relax { method, .. } => {
            is_direct_minimizer_method(method)
        }
        SettleStepIR::DynamicsSettle { .. } => false,
    }
}

fn settle_pipeline_uses_direct_minimizer(pipeline: &SettlePipelineIR) -> bool {
    match pipeline {
        SettlePipelineIR::Sequence { steps } => steps.iter().any(settle_step_uses_direct_minimizer),
        SettlePipelineIR::Tree { default, branches } => {
            settle_step_uses_direct_minimizer(default)
                || branches
                    .iter()
                    .any(|branch| settle_step_uses_direct_minimizer(&branch.run))
        }
    }
}

fn magnet_or_object_exists(problem: &ProblemIR, id: &str) -> bool {
    problem.magnets.iter().any(|magnet| {
        magnet.name == id || magnet.object_id.as_deref().is_some_and(|oid| oid == id)
    })
}

fn selector_target_object(selector: &SurfaceSelectorIR) -> Vec<&str> {
    match selector {
        SurfaceSelectorIR::BoxFace { object_id, .. }
        | SurfaceSelectorIR::AxialCap { object_id, .. } => vec![object_id.as_str()],
        SurfaceSelectorIR::InterfaceMarker {
            minus_object_id,
            plus_object_id,
            ..
        } => vec![minus_object_id.as_str(), plus_object_id.as_str()],
        SurfaceSelectorIR::MultilayerFacePair {
            lower_object_id,
            upper_object_id,
            ..
        } => vec![lower_object_id.as_str(), upper_object_id.as_str()],
    }
}

/// Fail-closed planner legality check for MTJ interfaces, tunnel barriers, circuits, and studies.
pub fn validate_mtj_problem_legality(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
    is_multilayer_fdm: bool,
) -> Result<(), PlanError> {
    let mut errors = Vec::new();
    let forced_gpu = util::runtime_requests_cuda(problem);

    for (idx, tb) in problem.tunnel_barriers.iter().enumerate() {
        let has_ra = tb.ra_p.is_some() || tb.tmr_0.is_some();
        let has_g = tb.g_p.is_some() || tb.g_ap.is_some();
        if has_ra == has_g {
            errors.push(format!(
                "{ERR_MTJ_TUNNEL_CONDUCTANCE_CONFLICT}: tunnel_barriers[{idx}] ('{}') must supply exactly one of (ra_p, tmr_0) or (g_p, g_ap)",
                tb.id
            ));
        }
        if tb.barrier_formulation == TunnelBarrierFormulationIR::VolumetricEffectiveSigma
            && !tb.barrier_thickness_m.is_some_and(|t| t.is_finite() && t > 0.0)
        {
            errors.push(format!(
                "{ERR_MTJ_VOLUMETRIC_SIGMA_MISSING_THICKNESS}: tunnel_barriers[{idx}] ('{}') requires barrier_thickness_m > 0 for volumetric_effective_sigma",
                tb.id
            ));
        }
        if tb.refresh_mode == TunnelRefreshModeIR::UnitBiasLinearScaling
            && (tb.bdr_c1_p != 0.0
                || tb.bdr_c2_p != 0.0
                || tb.bdr_c1_ap != 0.0
                || tb.bdr_c2_ap != 0.0
                || tb.v_half.is_some())
        {
            errors.push(format!(
                "{ERR_MTJ_UNIT_BIAS_SCALING_NONLINEAR_FORBIDDEN}: tunnel_barriers[{idx}] ('{}') cannot combine unit_bias_linear_scaling with nonzero BDR coefficients or finite v_half",
                tb.id
            ));
        }
        if tb.refresh_mode == TunnelRefreshModeIR::MagnetizationThreshold
            && !tb.refresh_epsilon_m.is_some_and(|v| v.is_finite() && v > 0.0)
        {
            errors.push(format!(
                "{ERR_MTJ_REFRESH_EPSILON_MISSING}: tunnel_barriers[{idx}] ('{}') requires refresh_epsilon_m > 0 for magnetization_threshold refresh",
                tb.id
            ));
        }
        if tb.enabled {
            if resolved_backend == BackendTarget::Fem
                && tb.barrier_formulation == TunnelBarrierFormulationIR::BrokenH1Robin
            {
                errors.push(format!(
                    "{ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}: tunnel_barriers[{idx}] ('{}') broken_h1_robin requires Milestone 2/3 broken-H1 FEM support",
                    tb.id
                ));
            } else {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: tunnel_barriers[{idx}] ('{}') requires Milestone 1.2 coupled barrier solver",
                    tb.id
                ));
            }
        }
    }

    let has_standalone_charge_drive = problem.current_modules.iter().any(|module| {
        matches!(
            module,
            CurrentModuleIR::CurrentTransport {
                definition: Some(def),
                ..
            } if def.boundaries.iter().any(|boundary| matches!(
                boundary,
                ChargeBoundaryIR::VoltageElectrode { .. }
                    | ChargeBoundaryIR::NormalCurrentElectrode { .. }
            ))
        )
    });

    for (idx, circ) in problem.external_circuits.iter().enumerate() {
        if circ.topology == ExternalCircuitTopologyIR::SeriesRectenna
            && (problem.solved_antenna_drives.is_empty() || circ.field_line_drive.is_some())
        {
            errors.push(format!(
                "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuits[{idx}] ('{}') series_rectenna requires a solved_antenna_drive and forbids an independent field_line_drive",
                circ.id
            ));
        }
        if circ.topology == ExternalCircuitTopologyIR::FourTerminal && circ.r_series != 0.0 {
            errors.push(format!(
                "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuits[{idx}] ('{}') four_terminal forbids nonzero r_series",
                circ.id
            ));
        }
        if (circ.dc_bias_current != 0.0 && circ.dc_bias_voltage.is_some())
            || (circ.enabled && has_standalone_charge_drive)
        {
            errors.push(format!(
                "{ERR_MTJ_CIRCUIT_DUPLICATE_TERMINAL_DRIVE}: external_circuits[{idx}] ('{}') has duplicate DC bias or conflicting standalone charge electrodes",
                circ.id
            ));
        }
        if circ.enabled {
            errors.push(format!(
                "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: external_circuits[{idx}] ('{}') requires Milestone 1.3 external circuit DAE",
                circ.id
            ));
        }
    }

    for (idx, field) in problem.material_parameter_fields.iter().enumerate() {
        if let MaterialParameterFieldIR::Sampled { asset_id, .. } = &field.value {
            if asset_id.starts_with("voronoi:") {
                errors.push(format!(
                    "{ERR_MTJ_VORONOI_SAMPLED_FIELD_UNSUPPORTED}: material_parameter_fields[{idx}] Voronoi sampled asset '{asset_id}' requires Milestone 3",
                ));
            }
        }
    }

    match &problem.study {
        StudyIR::Hysteresis {
            record_electrical,
            dc_bias_current,
            circuit_id,
            settle_pipeline,
            ..
        } => {
            if *dc_bias_current != 0.0
                && settle_pipeline
                    .as_ref()
                    .is_some_and(settle_pipeline_uses_direct_minimizer)
            {
                errors.push(format!(
                    "{ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS}: nonzero dc_bias_current requires damped_llg settle policy rather than conservative energy minimization",
                ));
            }
            if *record_electrical || *dc_bias_current != 0.0 || circuit_id.is_some() {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: electrical hysteresis recording/bias requires Milestone 1.3 circuit support",
                ));
            }
        }
        StudyIR::Relaxation { .. } => {
            let has_circuit_bias = problem
                .external_circuits
                .iter()
                .any(|c| c.enabled && (c.dc_bias_current != 0.0 || c.dc_bias_voltage.is_some()));
            if has_any_mtj_feature(problem)
                && (has_circuit_bias || !problem.spin_torque_modules.is_empty())
            {
                errors.push(format!(
                    "{ERR_MTJ_RELAXATION_NONCONSERVATIVE_STT_FORBIDDEN}: Relaxation study forbids non-conservative STT or nonzero circuit DC bias",
                ));
            }
        }
        StudyIR::IvSweep { .. }
        | StudyIR::BiasCurrentSweep { .. }
        | StudyIR::RfFrequencySweep { .. } => {
            errors.push(format!(
                "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: MTJ electrical sweep study requires Milestone 1.3 runtime execution",
            ));
        }
        _ => {}
    }

    let has_m1 = has_mtj_m1_fdm_interfaces(problem);
    if has_m1 && (!is_multilayer_fdm || resolved_backend != BackendTarget::Fdm) {
        errors.push(format!(
            "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: Slice M1.1 MTJ interfaces (IEC, EB, iPMA) require the multilayer FDM lane; single-grid FDM and FEM are not yet qualified",
        ));
    }

    for (idx, eb) in problem.exchange_bias_interfaces.iter().enumerate() {
        if !eb.enabled {
            continue;
        }
        if eb.af_model != ExchangeBiasAfModelIR::StaticUnidirectional {
            errors.push(format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: exchange_bias_interfaces[{idx}] ('{}') af_model requires Milestone 2/3 rotatable/granular AF",
                eb.id
            ));
        }
        for oid in selector_target_object(&eb.surface_selector) {
            if !magnet_or_object_exists(problem, oid) {
                errors.push(format!(
                    "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: exchange_bias_interfaces[{idx}] ('{}') references unknown object '{oid}'",
                    eb.id
                ));
            }
        }
    }

    for (idx, ipma) in problem.interfacial_anisotropies.iter().enumerate() {
        if !ipma.enabled {
            continue;
        }
        if ipma.vcma_xi != 0.0 {
            errors.push(format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: interfacial_anisotropies[{idx}] ('{}') nonzero vcma_xi requires Milestone 1.2/1.3 live barrier voltage",
                ipma.id
            ));
        }
        for oid in selector_target_object(&ipma.surface_selector) {
            if !magnet_or_object_exists(problem, oid) {
                errors.push(format!(
                    "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: interfacial_anisotropies[{idx}] ('{}') references unknown object '{oid}'",
                    ipma.id
                ));
            }
        }
    }

    for (idx, coupling) in problem.couplings.iter().enumerate() {
        if !coupling.enabled || coupling.kind != CouplingKindIR::InterlayerExchange {
            continue;
        }
        let CouplingParametersIR::InterlayerExchange { .. } = &coupling.parameters else {
            errors.push(format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: couplings[{idx}] ('{}') must carry interlayer_exchange parameters",
                coupling.coupling_id
            ));
            continue;
        };
        let (CouplingEndpointIR::Surface { object: src, .. }, CouplingEndpointIR::Surface { object: dst, .. }) =
            (&coupling.source, &coupling.target)
        else {
            errors.push(format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: couplings[{idx}] ('{}') requires surface endpoints",
                coupling.coupling_id
            ));
            continue;
        };
        if !magnet_or_object_exists(problem, src) || !magnet_or_object_exists(problem, dst) {
            errors.push(format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: couplings[{idx}] ('{}') references missing layer object ('{src}' / '{dst}')",
                coupling.coupling_id
            ));
        }
    }

    if !errors.is_empty() && forced_gpu && has_any_mtj_feature(problem) {
        errors.push(format!(
            "{ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}: forced GPU request cannot execute or silently fall back on an unqualified MTJ configuration",
        ));
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(PlanError { reasons: errors })
    }
}

fn find_layer_index(layers: &[FdmLayerPlanIR], target: &str) -> Result<usize, String> {
    let mut matches = layers
        .iter()
        .enumerate()
        .filter(|(_, layer)| layer.object_id == target || layer.magnet_name == target)
        .map(|(index, _)| index);
    let Some(first) = matches.next() else {
        return Err(format!(
            "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: MTJ interface target '{target}' does not match any planned FDM layer"
        ));
    };
    if matches.next().is_some() {
        return Err(format!(
            "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: MTJ interface target '{target}' matched multiple planned FDM layers"
        ));
    }
    Ok(first)
}

#[inline]
fn fdm_cell_index(grid: [u32; 3], ix: u32, iy: u32, iz: u32) -> u32 {
    ix + grid[0] * (iy + grid[1] * iz)
}

fn face_from_normal(normal: [f64; 3]) -> BoxFaceSelectorIR {
    let ax = normal[0].abs();
    let ay = normal[1].abs();
    let az = normal[2].abs();
    if az >= ax && az >= ay {
        if normal[2] >= 0.0 {
            BoxFaceSelectorIR::Top
        } else {
            BoxFaceSelectorIR::Bottom
        }
    } else if ax >= ay {
        if normal[0] >= 0.0 {
            BoxFaceSelectorIR::Right
        } else {
            BoxFaceSelectorIR::Left
        }
    } else if normal[1] >= 0.0 {
        BoxFaceSelectorIR::Back
    } else {
        BoxFaceSelectorIR::Front
    }
}

fn collect_box_face_cells(layer: &FdmLayerPlanIR, face: BoxFaceSelectorIR) -> (Vec<u32>, Vec<f64>) {
    let [nx, ny, nz] = layer.native_grid;
    let [dx, dy, dz] = layer.native_cell_size;
    let mut cell_ids = Vec::new();
    let mut face_areas = Vec::new();
    let active = |idx: u32| -> bool {
        layer
            .native_active_mask
            .as_ref()
            .is_none_or(|mask| mask.get(idx as usize).copied().unwrap_or(false))
    };

    match face {
        BoxFaceSelectorIR::Top | BoxFaceSelectorIR::Bottom => {
            let iz = if face == BoxFaceSelectorIR::Top {
                nz - 1
            } else {
                0
            };
            let area = dx * dy;
            for iy in 0..ny {
                for ix in 0..nx {
                    let idx = fdm_cell_index(layer.native_grid, ix, iy, iz);
                    if active(idx) {
                        cell_ids.push(idx);
                        face_areas.push(area);
                    }
                }
            }
        }
        BoxFaceSelectorIR::Left | BoxFaceSelectorIR::Right => {
            let ix = if face == BoxFaceSelectorIR::Right {
                nx - 1
            } else {
                0
            };
            let area = dy * dz;
            for iz in 0..nz {
                for iy in 0..ny {
                    let idx = fdm_cell_index(layer.native_grid, ix, iy, iz);
                    if active(idx) {
                        cell_ids.push(idx);
                        face_areas.push(area);
                    }
                }
            }
        }
        BoxFaceSelectorIR::Front | BoxFaceSelectorIR::Back => {
            let iy = if face == BoxFaceSelectorIR::Back {
                ny - 1
            } else {
                0
            };
            let area = dx * dz;
            for iz in 0..nz {
                for ix in 0..nx {
                    let idx = fdm_cell_index(layer.native_grid, ix, iy, iz);
                    if active(idx) {
                        cell_ids.push(idx);
                        face_areas.push(area);
                    }
                }
            }
        }
    }
    (cell_ids, face_areas)
}

fn select_single_surface(
    layers: &[FdmLayerPlanIR],
    selector: &SurfaceSelectorIR,
) -> Result<(u32, Vec<u32>, Vec<f64>), String> {
    let (layer_idx, face) = match selector {
        SurfaceSelectorIR::BoxFace { object_id, face } => {
            (find_layer_index(layers, object_id)?, *face)
        }
        SurfaceSelectorIR::AxialCap { object_id, cap } => {
            let face = match cap {
                AxialCapSelectorIR::Top => BoxFaceSelectorIR::Top,
                AxialCapSelectorIR::Bottom => BoxFaceSelectorIR::Bottom,
            };
            (find_layer_index(layers, object_id)?, face)
        }
        SurfaceSelectorIR::InterfaceMarker {
            minus_object_id,
            plus_object_id,
            normal,
            ..
        } => {
            if minus_object_id != plus_object_id {
                return Err(format!(
                    "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: single-layer interface_marker requires minus_object_id == plus_object_id on FDM ('{minus_object_id}' vs '{plus_object_id}')"
                ));
            }
            (
                find_layer_index(layers, minus_object_id)?,
                face_from_normal(*normal),
            )
        }
        SurfaceSelectorIR::MultilayerFacePair { .. } => {
            return Err(format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: multilayer_face_pair is only valid for two-layer couplings"
            ));
        }
    };
    let (cells, areas) = collect_box_face_cells(&layers[layer_idx], face);
    if cells.is_empty() {
        return Err(format!(
            "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: surface selector on layer '{}' produced zero active surface cells",
            layers[layer_idx].object_id
        ));
    }
    Ok((layer_idx as u32, cells, areas))
}

fn normalize_unit_vec3(v: [f64; 3], context: &str) -> Result<[f64; 3], String> {
    let norm = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if !norm.is_finite() || norm <= 1.0e-12 {
        return Err(format!("{context} direction/normal must be non-zero finite"));
    }
    Ok([v[0] / norm, v[1] / norm, v[2] / norm])
}

fn layer_z_center(layer: &FdmLayerPlanIR) -> f64 {
    layer.native_origin[2] + 0.5 * (layer.native_grid[2] as f64) * layer.native_cell_size[2]
}

fn resolve_z_facing_pair_cells(
    lower: &FdmLayerPlanIR,
    upper: &FdmLayerPlanIR,
    lower_face: BoxFaceSelectorIR,
    upper_face: BoxFaceSelectorIR,
) -> Result<(Vec<u32>, Vec<u32>, Vec<f64>), String> {
    let iz_l = match lower_face {
        BoxFaceSelectorIR::Top => lower.native_grid[2] - 1,
        BoxFaceSelectorIR::Bottom => 0,
        _ => {
            return Err(format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: non-Z interlayer coupling face is not supported on multilayer FDM"
            ));
        }
    };
    let iz_u = match upper_face {
        BoxFaceSelectorIR::Bottom => 0,
        BoxFaceSelectorIR::Top => upper.native_grid[2] - 1,
        _ => {
            return Err(format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: non-Z interlayer coupling face is not supported on multilayer FDM"
            ));
        }
    };

    let active_l = |idx: u32| -> bool {
        lower
            .native_active_mask
            .as_ref()
            .is_none_or(|mask| mask.get(idx as usize).copied().unwrap_or(false))
    };
    let active_u = |idx: u32| -> bool {
        upper
            .native_active_mask
            .as_ref()
            .is_none_or(|mask| mask.get(idx as usize).copied().unwrap_or(false))
    };

    let conformal_xy = lower.native_grid[0] == upper.native_grid[0]
        && lower.native_grid[1] == upper.native_grid[1]
        && (lower.native_cell_size[0] - upper.native_cell_size[0]).abs() <= 1e-18
        && (lower.native_cell_size[1] - upper.native_cell_size[1]).abs() <= 1e-18
        && (lower.native_origin[0] - upper.native_origin[0]).abs()
            <= 1e-12 * lower.native_cell_size[0].max(1e-12)
        && (lower.native_origin[1] - upper.native_origin[1]).abs()
            <= 1e-12 * lower.native_cell_size[1].max(1e-12);

    let mut lower_cells = Vec::new();
    let mut upper_cells = Vec::new();
    let mut face_areas = Vec::new();

    if conformal_xy {
        let nx = lower.native_grid[0];
        let ny = lower.native_grid[1];
        let area = lower.native_cell_size[0] * lower.native_cell_size[1];
        for iy in 0..ny {
            for ix in 0..nx {
                let id_l = fdm_cell_index(lower.native_grid, ix, iy, iz_l);
                let id_u = fdm_cell_index(upper.native_grid, ix, iy, iz_u);
                if active_l(id_l) && active_u(id_u) {
                    lower_cells.push(id_l);
                    upper_cells.push(id_u);
                    face_areas.push(area);
                }
            }
        }
    } else {
        let dx_l = lower.native_cell_size[0];
        let dy_l = lower.native_cell_size[1];
        let dx_u = upper.native_cell_size[0];
        let dy_u = upper.native_cell_size[1];
        let area_eps = 1.0e-12 * (dx_l * dy_l).min(dx_u * dy_u);
        for iy_l in 0..lower.native_grid[1] {
            let y0_l = lower.native_origin[1] + (iy_l as f64) * dy_l;
            let y1_l = y0_l + dy_l;
            for ix_l in 0..lower.native_grid[0] {
                let id_l = fdm_cell_index(lower.native_grid, ix_l, iy_l, iz_l);
                if !active_l(id_l) {
                    continue;
                }
                let x0_l = lower.native_origin[0] + (ix_l as f64) * dx_l;
                let x1_l = x0_l + dx_l;

                let ix_u_min = (((x0_l - upper.native_origin[0]) / dx_u).floor() as i64)
                    .clamp(0, upper.native_grid[0] as i64) as u32;
                let ix_u_max = (((x1_l - upper.native_origin[0]) / dx_u).ceil() as i64)
                    .clamp(0, upper.native_grid[0] as i64) as u32;
                let iy_u_min = (((y0_l - upper.native_origin[1]) / dy_u).floor() as i64)
                    .clamp(0, upper.native_grid[1] as i64) as u32;
                let iy_u_max = (((y1_l - upper.native_origin[1]) / dy_u).ceil() as i64)
                    .clamp(0, upper.native_grid[1] as i64) as u32;

                for iy_u in iy_u_min..iy_u_max {
                    let y0_u = upper.native_origin[1] + (iy_u as f64) * dy_u;
                    let y1_u = y0_u + dy_u;
                    let oy = (y1_l.min(y1_u) - y0_l.max(y0_u)).max(0.0);
                    if oy <= 0.0 {
                        continue;
                    }
                    for ix_u in ix_u_min..ix_u_max {
                        let id_u = fdm_cell_index(upper.native_grid, ix_u, iy_u, iz_u);
                        if !active_u(id_u) {
                            continue;
                        }
                        let x0_u = upper.native_origin[0] + (ix_u as f64) * dx_u;
                        let x1_u = x0_u + dx_u;
                        let ox = (x1_l.min(x1_u) - x0_l.max(x0_u)).max(0.0);
                        let area = ox * oy;
                        if area > area_eps {
                            lower_cells.push(id_l);
                            upper_cells.push(id_u);
                            face_areas.push(area);
                        }
                    }
                }
            }
        }
    }

    if lower_cells.is_empty() {
        return Err(format!(
            "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: interlayer coupling between '{}' and '{}' produced zero overlapping active interface cell pairs",
            lower.object_id, upper.object_id
        ));
    }
    Ok((lower_cells, upper_cells, face_areas))
}

fn explicit_z_face(selector: &str) -> Option<BoxFaceSelectorIR> {
    match selector.trim().to_ascii_lowercase().as_str() {
        "top" | "axial_cap:top" => Some(BoxFaceSelectorIR::Top),
        "bottom" | "axial_cap:bottom" => Some(BoxFaceSelectorIR::Bottom),
        _ => None,
    }
}

/// Resolve enabled Slice M1.1 MTJ interfaces onto concrete multilayer FDM cell indices and face areas.
pub fn resolve_fdm_multilayer_mtj_interfaces(
    problem: &ProblemIR,
    layers: &[FdmLayerPlanIR],
) -> Result<ResolvedFdmMultilayerMtjInterfaces, PlanError> {
    let mut errors = Vec::new();
    let mut resolved = ResolvedFdmMultilayerMtjInterfaces::default();
    let mut seen_iec_pairs = BTreeSet::<(u32, u32, String)>::new();
    let mut seen_eb_layers = BTreeMap::<u32, String>::new();

    for coupling in &problem.couplings {
        if !coupling.enabled || coupling.kind != CouplingKindIR::InterlayerExchange {
            continue;
        }
        let CouplingParametersIR::InterlayerExchange { j1, j2 } = coupling.parameters else {
            continue;
        };
        let (
            CouplingEndpointIR::Surface {
                object: src_obj,
                selector: src_sel,
            },
            CouplingEndpointIR::Surface {
                object: dst_obj,
                selector: dst_sel,
            },
        ) = (&coupling.source, &coupling.target)
        else {
            errors.push(format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: coupling '{}' requires surface endpoints",
                coupling.coupling_id
            ));
            continue;
        };
        let src_idx = match find_layer_index(layers, src_obj) {
            Ok(idx) => idx,
            Err(err) => {
                errors.push(err);
                continue;
            }
        };
        let dst_idx = match find_layer_index(layers, dst_obj) {
            Ok(idx) => idx,
            Err(err) => {
                errors.push(err);
                continue;
            }
        };
        if src_idx == dst_idx {
            errors.push(format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: interlayer coupling '{}' cannot connect layer '{}' to itself",
                coupling.coupling_id, src_obj
            ));
            continue;
        }

        let (lower_idx, upper_idx, lower_sel, upper_sel) =
            if layer_z_center(&layers[src_idx]) <= layer_z_center(&layers[dst_idx]) {
                (src_idx, dst_idx, src_sel, dst_sel)
            } else {
                (dst_idx, src_idx, dst_sel, src_sel)
            };
        let lower_face = explicit_z_face(lower_sel).unwrap_or(BoxFaceSelectorIR::Top);
        let upper_face = explicit_z_face(upper_sel).unwrap_or(BoxFaceSelectorIR::Bottom);

        match resolve_z_facing_pair_cells(
            &layers[lower_idx],
            &layers[upper_idx],
            lower_face,
            upper_face,
        ) {
            Ok((lower_cell_ids, upper_cell_ids, face_areas_m2)) => {
                let pair_key = (
                    lower_idx as u32,
                    upper_idx as u32,
                    MultilayerAxisIR::Z.as_str().to_string(),
                );
                let _ = seen_iec_pairs.insert(pair_key);
                resolved
                    .interlayer_couplings
                    .push(ResolvedFdmInterlayerCouplingIR {
                        coupling_id: coupling.coupling_id.clone(),
                        lower_layer_index: lower_idx as u32,
                        upper_layer_index: upper_idx as u32,
                        lower_cell_ids,
                        upper_cell_ids,
                        face_areas_m2,
                        j1_j_per_m2: j1,
                        j2_j_per_m2: j2.unwrap_or(0.0),
                    });
            }
            Err(err) => errors.push(err),
        }
    }

    for eb in &problem.exchange_bias_interfaces {
        if !eb.enabled {
            continue;
        }
        let (target_layer_index, target_cell_ids, face_areas_m2) =
            match select_single_surface(layers, &eb.surface_selector) {
                Ok(result) => result,
                Err(err) => {
                    errors.push(err);
                    continue;
                }
            };
        let direction_unit = match normalize_unit_vec3(eb.direction, &eb.id) {
            Ok(dir) => dir,
            Err(err) => {
                errors.push(err);
                continue;
            }
        };
        seen_eb_layers.entry(target_layer_index).or_insert_with(|| eb.id.clone());
        resolved.exchange_bias_interfaces.push(ResolvedFdmExchangeBiasIR {
            id: eb.id.clone(),
            target_layer_index,
            target_cell_ids,
            face_areas_m2,
            j_eb_j_per_m2: eb.j_eb,
            k_rot_j_per_m2: eb.k_rot,
            direction_unit,
        });
    }

    for ipma in &problem.interfacial_anisotropies {
        if !ipma.enabled {
            continue;
        }
        let (target_layer_index, target_cell_ids, face_areas_m2) =
            match select_single_surface(layers, &ipma.surface_selector) {
                Ok(result) => result,
                Err(err) => {
                    errors.push(err);
                    continue;
                }
            };
        let normal_unit = match normalize_unit_vec3(ipma.normal, &ipma.id) {
            Ok(norm) => norm,
            Err(err) => {
                errors.push(err);
                continue;
            }
        };
        resolved
            .interfacial_anisotropies
            .push(ResolvedFdmInterfacialAnisotropyIR {
                id: ipma.id.clone(),
                target_layer_index,
                target_cell_ids,
                face_areas_m2,
                k_s_j_per_m2: ipma.k_s,
                normal_unit,
            });
    }

    if errors.is_empty() {
        Ok(resolved)
    } else {
        Err(PlanError { reasons: errors })
    }
}

trait AxisAsStr {
    fn as_str(&self) -> &'static str;
}

impl AxisAsStr for MultilayerAxisIR {
    fn as_str(&self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::Z => "z",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan;
    use fullmag_ir::{
        BackendTarget, CouplingCapabilityPolicyIR, CouplingIR, DiscretizationHintsIR, DynamicsIR,
        EnergyTermIR, ExchangeBiasInterfaceIR, ExecutionMode, ExecutionPrecision, FdmGridHintsIR,
        FdmHintsIR, GeometryEntryIR, GeometryIR, InitialMagnetizationIR, InterfacialAnisotropyIR,
        MagnetIR, MaterialIR, OutputIR, RegionIR, SamplingIR, TunnelBarrierInterfaceIR,
        TunnelBreakdownPolicyIR, ExternalCircuitIR, ExternalCircuitTopologyIR,
    };
    use std::collections::BTreeMap;

    fn saf_two_layer_problem() -> ProblemIR {
        let mut ir = ProblemIR::bootstrap_example();
        ir.regions = vec![
            RegionIR {
                name: "pl_reg".to_string(),
                geometry: "pl".to_string(),
            },
            RegionIR {
                name: "rl_reg".to_string(),
                geometry: "rl".to_string(),
            },
        ];
        ir.geometry = GeometryIR {
            entries: vec![
                GeometryEntryIR::Translate {
                    name: "pl".to_string(),
                    base: Box::new(GeometryEntryIR::Box {
                        name: "pl_box".to_string(),
                        size: [10.0e-9, 10.0e-9, 2.0e-9],
                    }),
                    by: [0.0, 0.0, 1.0e-9],
                },
                GeometryEntryIR::Translate {
                    name: "rl".to_string(),
                    base: Box::new(GeometryEntryIR::Box {
                        name: "rl_box".to_string(),
                        size: [10.0e-9, 10.0e-9, 2.6e-9],
                    }),
                    by: [0.0, 0.0, 4.125e-9],
                },
            ],
        };
        ir.materials = vec![
            MaterialIR {
                name: "CoFe30".to_string(),
                saturation_magnetisation: 1.25e6,
                exchange_stiffness: 22.0e-12,
                damping: 0.01,
                ..Default::default()
            },
            MaterialIR {
                name: "CoFeB".to_string(),
                saturation_magnetisation: 1.10e6,
                exchange_stiffness: 16.0e-12,
                damping: 0.008,
                ..Default::default()
            },
        ];
        ir.magnets = vec![
            MagnetIR {
                name: "pl".to_string(),
                object_id: Some("pl".to_string()),
                region: "pl_reg".to_string(),
                material: "CoFe30".to_string(),
                initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                    value: [0.0, 1.0, 0.0],
                }),
                absorbing_boundary: None,
            },
            MagnetIR {
                name: "rl".to_string(),
                object_id: Some("rl".to_string()),
                region: "rl_reg".to_string(),
                material: "CoFeB".to_string(),
                initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                    value: [0.0, -1.0, 0.0],
                }),
                absorbing_boundary: None,
            },
        ];
        ir.energy_terms = vec![EnergyTermIR::Exchange];
        ir.backend_policy.requested_backend = BackendTarget::Fdm;
        ir.backend_policy.execution_precision = ExecutionPrecision::Double;
        ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
            fdm: Some(FdmHintsIR {
                cell: [5.0e-9, 5.0e-9, 2.0e-9],
                default_cell: Some([5.0e-9, 5.0e-9, 2.0e-9]),
                per_magnet: Some(BTreeMap::from([
                    (
                        "pl".to_string(),
                        FdmGridHintsIR {
                            cell: [5.0e-9, 5.0e-9, 2.0e-9],
                        },
                    ),
                    (
                        "rl".to_string(),
                        FdmGridHintsIR {
                            cell: [5.0e-9, 5.0e-9, 2.6e-9],
                        },
                    ),
                ])),
                demag: None,
                boundary_correction: None,
                boundary_phi_floor: None,
                boundary_delta_min: None,
                projection_policy: None,
            }),
            fem: None,
            hybrid: None,
        });
        ir.validation_profile.execution_mode = ExecutionMode::Strict;
        ir.study = StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: 2.211e5,
                integrator: "heun".to_string(),
                fixed_timestep: Some(1.0e-14),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![OutputIR::Scalar {
                    name: "E_ex".to_string(),
                    every_seconds: 1.0e-13,
                }],
            },
        };
        ir.mtj_schema_version = Some("1.0.0".to_string());
        ir.couplings = vec![CouplingIR {
            coupling_id: "saf_rkky".to_string(),
            kind: CouplingKindIR::InterlayerExchange,
            source: CouplingEndpointIR::Surface {
                object: "pl".to_string(),
                selector: "auto_facing".to_string(),
            },
            target: CouplingEndpointIR::Surface {
                object: "rl".to_string(),
                selector: "auto_facing".to_string(),
            },
            enabled: true,
            parameters: CouplingParametersIR::InterlayerExchange {
                j1: -0.65e-3,
                j2: Some(-0.05e-3),
            },
            capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
        }];
        ir.exchange_bias_interfaces = vec![ExchangeBiasInterfaceIR {
            id: "eb_pl".to_string(),
            schema_version: "mtj_exchange_bias.v1".to_string(),
            formula_version: "exchange_bias_unidirectional.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::BoxFace {
                object_id: "pl".to_string(),
                face: BoxFaceSelectorIR::Bottom,
            },
            j_eb: 0.81e-3,
            k_rot: 0.05e-3,
            direction: [0.0, 1.0, 0.0],
            af_model: ExchangeBiasAfModelIR::StaticUnidirectional,
            af_thickness_m: None,
            af_anisotropy_j_per_m3: None,
            af_grain_size_m: None,
            af_seed: None,
            enabled: true,
        }];
        ir.interfacial_anisotropies = vec![InterfacialAnisotropyIR {
            id: "ipma_rl".to_string(),
            schema_version: "mtj_interfacial_anisotropy.v1".to_string(),
            formula_version: "interfacial_pma_vcma.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::AxialCap {
                object_id: "rl".to_string(),
                cap: AxialCapSelectorIR::Top,
            },
            k_s: 0.3e-3,
            vcma_xi: 0.0,
            barrier_thickness: None,
            normal: [0.0, 0.0, 1.0],
            tunnel_barrier_id: None,
            enabled: true,
        }];
        ir
    }

    #[test]
    fn mtj_plan_legality_resolves_saf_heterogeneous_dz_interfaces() {
        let ir = saf_two_layer_problem();
        let execution = plan(&ir).expect("SAF MTJ M1.1 problem should plan");
        let fullmag_ir::BackendPlanIR::FdmMultilayer(ml) = execution.backend_plan else {
            panic!("expected FdmMultilayer plan");
        };
        assert_eq!(ml.layers.len(), 2);
        assert_eq!(ml.interlayer_couplings.len(), 1);
        let iec = &ml.interlayer_couplings[0];
        assert_eq!(iec.lower_layer_index, 0);
        assert_eq!(iec.upper_layer_index, 1);
        assert_eq!(iec.lower_cell_ids.len(), 4);
        assert_eq!(iec.upper_cell_ids.len(), 4);
        assert!((iec.face_areas_m2[0] - 25.0e-18).abs() < 1e-30);
        assert!((iec.j1_j_per_m2 + 0.65e-3).abs() < 1e-18);
        assert!((iec.j2_j_per_m2 + 0.05e-3).abs() < 1e-18);

        assert_eq!(ml.exchange_bias_interfaces.len(), 1);
        assert_eq!(ml.exchange_bias_interfaces[0].target_layer_index, 0);
        assert_eq!(ml.exchange_bias_interfaces[0].target_cell_ids.len(), 4);

        assert_eq!(ml.interfacial_anisotropies.len(), 1);
        assert_eq!(ml.interfacial_anisotropies[0].target_layer_index, 1);
        assert_eq!(ml.interfacial_anisotropies[0].target_cell_ids.len(), 4);
    }

    #[test]
    fn mtj_plan_legality_rejects_unqualified_extensions_with_spec_codes() {
        // 1. VCMA != 0 rejected
        let mut vcma_ir = saf_two_layer_problem();
        vcma_ir.interfacial_anisotropies[0].vcma_xi = 30.0e-15;
        vcma_ir.interfacial_anisotropies[0].barrier_thickness = Some(1.0e-9);
        vcma_ir.interfacial_anisotropies[0].tunnel_barrier_id = Some("mgo".to_string());
        let err = plan(&vcma_ir).expect_err("nonzero vcma_xi must fail in M1.1");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED)));

        // 2. TunnelBarrierInterface + forced GPU includes both barrier and forced-GPU errors
        let mut tb_ir = saf_two_layer_problem();
        tb_ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cuda", "device_index": 0}),
        );
        tb_ir.tunnel_barriers.push(TunnelBarrierInterfaceIR {
            id: "mgo".to_string(),
            schema_version: "mtj_tunnel_barrier.v1".to_string(),
            formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::MultilayerFacePair {
                lower_object_id: "pl".to_string(),
                upper_object_id: "rl".to_string(),
                axis: MultilayerAxisIR::Z,
            },
            ra_p: Some(8.0e-12),
            tmr_0: Some(1.8),
            g_p: None,
            g_ap: None,
            v_half: Some(0.5),
            bdr_c1_p: 0.0,
            bdr_c2_p: 0.45,
            bdr_c1_ap: 0.0,
            bdr_c2_ap: 0.45,
            torkance_dl_a1: 0.0,
            torkance_dl_a2: 0.0,
            torkance_fl_b0: 0.0,
            torkance_fl_b1: 0.0,
            torkance_fl_b2: 0.0,
            v_breakdown: 1.0,
            breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
            refresh_mode: TunnelRefreshModeIR::PerRkStage,
            refresh_epsilon_m: None,
            barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
            barrier_thickness_m: None,
            reaction_on_reference: true,
            enabled: true,
        });
        tb_ir.external_circuits.push(ExternalCircuitIR {
            id: "circ".to_string(),
            schema_version: "mtj_external_circuit.v1".to_string(),
            topology: ExternalCircuitTopologyIR::FourTerminal,
            tunnel_barrier_id: "mgo".to_string(),
            top_terminal_id: "top".to_string(),
            bottom_terminal_id: "bottom".to_string(),
            z0: 50.0,
            r_series: 10.0,
            r_shunt: None,
            c_pad: 0.0,
            l_field_line: 0.0,
            bias_tee_c: None,
            bias_tee_l: None,
            r_load: None,
            dc_bias_current: 1.0e-3,
            dc_bias_voltage: None,
            dc_envelope: None,
            rf_power_dbm: None,
            rf_frequency_hz: None,
            rf_phase_rad: 0.0,
            field_line_drive: None,
            enabled: true,
        });
        let err = plan(&tb_ir).expect_err("tunnel barrier + 4T r_series must fail in M1.1");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)));
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE)));
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)));
    }
}
