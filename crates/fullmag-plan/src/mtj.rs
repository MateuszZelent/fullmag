//! Planning legality validation and multilayer FDM interface resolution for MTJ models.

use std::collections::{BTreeMap, BTreeSet};

use crate::{util, PlanError};
use fullmag_ir::{
    mtj::{
        MtjDcSourceKindIR, MtjOerstedLeadClosureIR, ResolvedFdmExternalCircuitIR,
        ResolvedFdmMtjChargeLayerIR, ResolvedFdmMtjFieldLineBasisIR, ResolvedFdmMtjOerstedIR,
        ResolvedFdmMtjTransportPlanIR, ResolvedFdmMtjVcmaBindingIR, ResolvedFdmTunnelBarrierIR,
        DEFAULT_MTJ_METAL_CONDUCTIVITY_SPM,
    },
    AxialCapSelectorIR, BackendTarget, BoxFaceSelectorIR, ChargeBoundaryIR, CouplingEndpointIR,
    CouplingKindIR, CouplingParametersIR, CurrentModuleIR, EnergyTermIR, ExchangeBiasAfModelIR,
    ExecutionPrecision, ExternalCircuitTopologyIR, FdmLayerPlanIR, MaterialParameterFieldIR,
    MultilayerAxisIR, OerstedFieldModelIR, ProblemIR, ResolvedFdmExchangeBiasIR,
    ResolvedFdmInterfacialAnisotropyIR, ResolvedFdmInterlayerCouplingIR, RfPowerSpecIR,
    SettlePipelineIR, SettleStepIR, StudyIR, SurfaceSelectorIR, TimeEnvelopeIR,
    TunnelBarrierFormulationIR, TunnelBarrierInterfaceIR, TunnelRefreshModeIR,
};

// §8 Canonical Fail-Closed Planner/Runtime Error Codes
pub const ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE: &str = "mtj_tunnel_barrier_unsupported_lane";
pub const ERR_MTJ_BROKEN_H1_UNIMPLEMENTED: &str = "mtj_broken_h1_unimplemented";
pub const ERR_MTJ_VOLUMETRIC_SIGMA_MISSING_THICKNESS: &str =
    "mtj_volumetric_sigma_missing_thickness";
pub const ERR_MTJ_TUNNEL_CONDUCTANCE_CONFLICT: &str = "mtj_tunnel_conductance_conflict";
pub const ERR_MTJ_BARRIER_NONMONOTONE_CONDUCTANCE: &str = "mtj_barrier_nonmonotone_conductance";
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
    pub mtj_transport: Option<ResolvedFdmMtjTransportPlanIR>,
    pub mtj_circuit: Option<ResolvedFdmExternalCircuitIR>,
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

/// True when the problem enables Slice M1.2A/B tunnel-barrier transport or external circuit DAE.
pub fn has_mtj_m1_2_fdm_transport(problem: &ProblemIR) -> bool {
    problem.tunnel_barriers.iter().any(|tb| tb.enabled)
        || problem.external_circuits.iter().any(|circ| circ.enabled)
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

fn normalize_tunnel_conductances(tb: &TunnelBarrierInterfaceIR) -> Option<(f64, f64)> {
    if let (Some(ra_p), Some(tmr_0)) = (tb.ra_p, tb.tmr_0) {
        if ra_p.is_finite() && ra_p > 0.0 && tmr_0.is_finite() && tmr_0 >= 0.0 {
            let g_p = 1.0 / ra_p;
            let g_ap = g_p / (1.0 + tmr_0);
            return Some((g_p, g_ap));
        }
        return None;
    }
    if let (Some(g_p), Some(g_ap)) = (tb.g_p, tb.g_ap) {
        if g_p.is_finite() && g_p > 0.0 && g_ap.is_finite() && g_ap > 0.0 && g_ap <= g_p {
            return Some((g_p, g_ap));
        }
    }
    None
}

fn eval_bdr_chord_and_diff(
    g_p0: f64,
    g_ap0: f64,
    tb: &TunnelBarrierInterfaceIR,
    cos_theta: f64,
    v: f64,
) -> (f64, f64) {
    let gp = g_p0 * (1.0 + tb.bdr_c1_p * v + tb.bdr_c2_p * v * v);
    let dgp = g_p0 * (tb.bdr_c1_p + 2.0 * tb.bdr_c2_p * v);
    let gap = g_ap0 * (1.0 + tb.bdr_c1_ap * v + tb.bdr_c2_ap * v * v);
    let dgap = g_ap0 * (tb.bdr_c1_ap + 2.0 * tb.bdr_c2_ap * v);
    let w_p = 0.5 * (1.0 + cos_theta);
    let (g, dg) = if let Some(vh) = tb.v_half {
        let inv_vh2 = 1.0 / (vh * vh);
        let denom = 1.0 + v * v * inv_vh2;
        let delta = gp - gap;
        let ddelta = dgp - dgap;
        let g_val = gap + (delta / denom) * w_p;
        let dg_val = dgap + (ddelta / denom - delta * (2.0 * v * inv_vh2) / (denom * denom)) * w_p;
        (g_val, dg_val)
    } else {
        let w_ap = 0.5 * (1.0 - cos_theta);
        (gp * w_p + gap * w_ap, dgp * w_p + dgap * w_ap)
    };
    (g, g + v * dg)
}

fn validate_bdr_monotonicity(
    tb: &TunnelBarrierInterfaceIR,
    g_p0: f64,
    g_ap0: f64,
) -> Result<(), String> {
    let v_bd = tb.v_breakdown;
    let sample_voltages = [0.0, 0.5 * v_bd, -0.5 * v_bd, 0.999 * v_bd, -0.999 * v_bd];
    for &cos_theta in &[1.0, -1.0] {
        for &v in &sample_voltages {
            let (g, g_diff) = eval_bdr_chord_and_diff(g_p0, g_ap0, tb, cos_theta, v);
            if !g.is_finite() || g <= 0.0 || !g_diff.is_finite() || g_diff <= 0.0 {
                return Err(format!(
                    "{ERR_MTJ_BARRIER_NONMONOTONE_CONDUCTANCE}: tunnel barrier '{}' has non-positive chord ({g:.3e}) or differential ({g_diff:.3e}) conductance at cos_theta={cos_theta:+.1}, V={v:+.4} V within |V| < V_bd={v_bd:.4} V",
                    tb.id
                ));
            }
        }
    }
    Ok(())
}

/// Fail-closed planner legality check for MTJ interfaces, tunnel barriers, circuits, and studies.
pub fn validate_mtj_problem_legality(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
    is_multilayer_fdm: bool,
) -> Result<(), PlanError> {
    let mut errors = Vec::new();
    let forced_gpu = util::runtime_requests_cuda(problem);
    let is_multilayer_fdm_fp64 = resolved_backend == BackendTarget::Fdm
        && is_multilayer_fdm
        && problem.backend_policy.execution_precision == ExecutionPrecision::Double;

    let enabled_barrier_ids: BTreeMap<&str, &TunnelBarrierInterfaceIR> = problem
        .tunnel_barriers
        .iter()
        .filter(|tb| tb.enabled)
        .map(|tb| (tb.id.as_str(), tb))
        .collect();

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
            } else if !is_multilayer_fdm_fp64
                || tb.barrier_formulation != TunnelBarrierFormulationIR::BrokenH1Robin
            {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: tunnel_barriers[{idx}] ('{}') requires multilayer FDM FP64 with broken_h1_robin formulation in Milestone 1.2",
                    tb.id
                ));
            } else {
                if problem.temperature.unwrap_or(0.0) > 0.0 {
                    errors.push(format!(
                        "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: tunnel_barriers[{idx}] ('{}') thermal noise coupling requires Milestone 3",
                        tb.id
                    ));
                }
                match &tb.surface_selector {
                    SurfaceSelectorIR::MultilayerFacePair {
                        lower_object_id,
                        upper_object_id,
                        axis,
                    } => {
                        if *axis != MultilayerAxisIR::Z {
                            errors.push(format!(
                                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: tunnel_barriers[{idx}] ('{}') requires Z-axis multilayer_face_pair on multilayer FDM",
                                tb.id
                            ));
                        }
                        if lower_object_id == upper_object_id {
                            errors.push(format!(
                                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: tunnel_barriers[{idx}] ('{}') requires two distinct layers",
                                tb.id
                            ));
                        }
                        for oid in [lower_object_id.as_str(), upper_object_id.as_str()] {
                            if !magnet_or_object_exists(problem, oid) {
                                errors.push(format!(
                                    "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: tunnel_barriers[{idx}] ('{}') references unknown object '{oid}'",
                                    tb.id
                                ));
                            }
                        }
                    }
                    SurfaceSelectorIR::InterfaceMarker {
                        minus_object_id,
                        plus_object_id,
                        ..
                    } => {
                        if minus_object_id == plus_object_id {
                            errors.push(format!(
                                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: tunnel_barriers[{idx}] ('{}') interface_marker requires distinct minus/plus objects",
                                tb.id
                            ));
                        }
                        for oid in [minus_object_id.as_str(), plus_object_id.as_str()] {
                            if !magnet_or_object_exists(problem, oid) {
                                errors.push(format!(
                                    "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: tunnel_barriers[{idx}] ('{}') references unknown object '{oid}'",
                                    tb.id
                                ));
                            }
                        }
                    }
                    _ => {
                        errors.push(format!(
                            "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: tunnel_barriers[{idx}] ('{}') requires multilayer_face_pair or interface_marker selector",
                            tb.id
                        ));
                    }
                }
                if let Some((g_p0, g_ap0)) = normalize_tunnel_conductances(tb) {
                    if let Err(reason) = validate_bdr_monotonicity(tb, g_p0, g_ap0) {
                        errors.push(reason);
                    }
                }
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

    let enabled_circuit_ids: BTreeSet<&str> = problem
        .external_circuits
        .iter()
        .filter(|circ| circ.enabled)
        .map(|circ| circ.id.as_str())
        .collect();

    let mut enabled_circuit_count = 0usize;
    for (idx, circ) in problem.external_circuits.iter().enumerate() {
        let parsed_fl = match circ.parse_field_line_drive() {
            Ok(parsed) => parsed,
            Err(reason) => {
                errors.push(format!(
                    "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuits[{idx}] ('{}') {reason}",
                    circ.id
                ));
                None
            }
        };

        if circ.topology == ExternalCircuitTopologyIR::FourTerminal {
            if circ.r_series != 0.0 {
                errors.push(format!(
                    "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuits[{idx}] ('{}') four_terminal forbids nonzero r_series",
                    circ.id
                ));
            }
            if parsed_fl.is_some() {
                errors.push(format!(
                    "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuits[{idx}] ('{}') four_terminal forbids field_line_drive",
                    circ.id
                ));
            }
        }

        if circ.topology == ExternalCircuitTopologyIR::TwoTerminalWithFieldLine {
            if let Some(ref fl) = parsed_fl {
                if let Some(ref drive_id) = fl.drive_id {
                    if !problem
                        .solved_antenna_drives
                        .iter()
                        .any(|d| d.id == *drive_id)
                    {
                        errors.push(format!(
                            "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuits[{idx}] ('{}') field_line_drive references missing solved_antenna_drive '{drive_id}'",
                            circ.id
                        ));
                    }
                }
            }
        }

        if circ.topology == ExternalCircuitTopologyIR::SeriesRectenna {
            let has_basis = match parsed_fl.as_ref() {
                Some(fl) if fl.analytic_strip.is_some() => true,
                Some(fl) if fl.drive_id.is_some() => {
                    let target = fl.drive_id.as_deref().unwrap_or("");
                    problem
                        .solved_antenna_drives
                        .iter()
                        .any(|d| d.id == target)
                }
                None => !problem.solved_antenna_drives.is_empty(),
                _ => false,
            };
            if !has_basis {
                errors.push(format!(
                    "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuits[{idx}] ('{}') series_rectenna requires a solved_antenna_drive or analytic_strip field_line_drive basis",
                    circ.id
                ));
            }
            if parsed_fl
                .as_ref()
                .is_some_and(|fl| fl.has_independent_waveform)
            {
                errors.push(format!(
                    "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuits[{idx}] ('{}') series_rectenna forbids an independent field_line_drive waveform (I_FL(t) == I_tot(t))",
                    circ.id
                ));
            }
        }

        if (circ.dc_bias_current != 0.0 && circ.dc_bias_voltage.is_some())
            || (circ.enabled && has_standalone_charge_drive)
        {
            errors.push(format!(
                "{ERR_MTJ_CIRCUIT_DUPLICATE_TERMINAL_DRIVE}: external_circuits[{idx}] ('{}') has duplicate DC bias or conflicting standalone charge electrodes",
                circ.id
            ));
        }
        if let Some(ref raw_env) = circ.dc_envelope {
            if !raw_env.is_null() {
                if let Err(err) = serde_json::from_value::<TimeEnvelopeIR>(raw_env.clone()) {
                    errors.push(format!(
                        "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuits[{idx}] ('{}') invalid dc_envelope: {err}",
                        circ.id
                    ));
                }
            }
        }
        if circ.enabled {
            enabled_circuit_count += 1;
            if !enabled_barrier_ids.contains_key(circ.tunnel_barrier_id.as_str()) {
                errors.push(format!(
                    "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuits[{idx}] ('{}') references missing or disabled tunnel_barrier_id '{}'",
                    circ.id, circ.tunnel_barrier_id
                ));
            }
            if !is_multilayer_fdm_fp64 {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: external_circuits[{idx}] ('{}') requires multilayer FDM FP64 in Milestone 1.2",
                    circ.id
                ));
            }
        }
    }
    if enabled_circuit_count > 1 {
        errors.push(format!(
            "{ERR_MTJ_CIRCUIT_DUPLICATE_TERMINAL_DRIVE}: at most one enabled external_circuit is supported per multilayer FDM MTJ stack (found {enabled_circuit_count})"
        ));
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
            if !dc_bias_current.is_finite() {
                errors.push(format!(
                    "{ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS}: dc_bias_current must be finite",
                ));
            }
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
                if !is_multilayer_fdm_fp64 {
                    errors.push(format!(
                        "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: electrical hysteresis recording/bias requires multilayer FDM FP64 in Milestone 1.2",
                    ));
                    if forced_gpu {
                        errors.push(format!(
                            "{ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}: forced GPU requested for electrical hysteresis on an unsupported lane/precision",
                        ));
                    }
                }
                if enabled_barrier_ids.is_empty() {
                    errors.push(format!(
                        "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: electrical hysteresis requires at least one enabled TunnelBarrierInterface",
                    ));
                }
                if let Some(cid) = circuit_id.as_deref() {
                    if !enabled_circuit_ids.contains(cid) {
                        errors.push(format!(
                            "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: hysteresis circuit_id '{cid}' does not match any enabled ExternalCircuit",
                        ));
                    }
                }
            }
        }
        StudyIR::Relaxation { .. } => {
            let has_circuit_bias = problem.external_circuits.iter().any(|c| {
                c.enabled
                    && (c.dc_bias_current != 0.0
                        || c.dc_bias_voltage.is_some()
                        || c.rf_power_dbm.is_some())
            });
            let has_barrier_stt = problem.tunnel_barriers.iter().any(|tb| {
                tb.enabled
                    && (tb.torkance_dl_a1 != 0.0
                        || tb.torkance_dl_a2 != 0.0
                        || tb.torkance_fl_b1 != 0.0
                        || tb.torkance_fl_b2 != 0.0)
            });
            if has_any_mtj_feature(problem)
                && (has_circuit_bias || has_barrier_stt || !problem.spin_torque_modules.is_empty())
            {
                errors.push(format!(
                    "{ERR_MTJ_RELAXATION_NONCONSERVATIVE_STT_FORBIDDEN}: Relaxation study forbids non-conservative STT or nonzero circuit DC/RF bias",
                ));
            }
        }
        StudyIR::IvSweep {
            schedule,
            circuit_id,
            stop_on_breakdown_ratio,
            ..
        } => {
            if !is_multilayer_fdm_fp64 {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: IvSweep requires multilayer FDM FP64 in Milestone 1.2",
                ));
                if forced_gpu {
                    errors.push(format!(
                        "{ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}: forced GPU requested for IvSweep on an unsupported lane/precision",
                    ));
                }
            }
            if enabled_barrier_ids.is_empty() || enabled_circuit_count == 0 {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: IvSweep requires an enabled TunnelBarrierInterface and ExternalCircuit",
                ));
            }
            if let Some(cid) = circuit_id.as_deref() {
                if !enabled_circuit_ids.contains(cid) {
                    errors.push(format!(
                        "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: IvSweep circuit_id '{cid}' does not match any enabled ExternalCircuit",
                    ));
                }
            }
            if schedule.is_empty() || !schedule.iter().all(|v| v.is_finite()) {
                errors.push(
                    "IvSweep schedule must be non-empty and contain only finite values".to_string(),
                );
            }
            if !stop_on_breakdown_ratio.is_finite() || *stop_on_breakdown_ratio <= 0.0 {
                errors.push(
                    "IvSweep stop_on_breakdown_ratio must be finite and > 0".to_string(),
                );
            }
        }
        StudyIR::BiasCurrentSweep {
            currents_a,
            transient_discard_s,
            window_duration_s,
            circuit_id,
            ..
        } => {
            if !is_multilayer_fdm_fp64 {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: BiasCurrentSweep requires multilayer FDM FP64 in Milestone 1.2",
                ));
                if forced_gpu {
                    errors.push(format!(
                        "{ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}: forced GPU requested for BiasCurrentSweep on an unsupported lane/precision",
                    ));
                }
            }
            if enabled_barrier_ids.is_empty() || enabled_circuit_count == 0 {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: BiasCurrentSweep requires an enabled TunnelBarrierInterface and ExternalCircuit",
                ));
            }
            if let Some(cid) = circuit_id.as_deref() {
                if !enabled_circuit_ids.contains(cid) {
                    errors.push(format!(
                        "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: BiasCurrentSweep circuit_id '{cid}' does not match any enabled ExternalCircuit",
                    ));
                }
            }
            if currents_a.is_empty() || !currents_a.iter().all(|v| v.is_finite()) {
                errors.push(
                    "BiasCurrentSweep currents_a must be non-empty and contain only finite values"
                        .to_string(),
                );
            }
            if !transient_discard_s.is_finite() || *transient_discard_s < 0.0 {
                errors.push(
                    "BiasCurrentSweep transient_discard_s must be finite and >= 0".to_string(),
                );
            }
            if !window_duration_s.is_finite() || *window_duration_s <= 0.0 {
                errors.push(
                    "BiasCurrentSweep window_duration_s must be finite and > 0".to_string(),
                );
            }
        }
        StudyIR::RfFrequencySweep {
            frequencies_hz,
            rf_power_dbm,
            circuit_id,
            field_vector_t,
            field_schedule_t,
            dc_bias_current,
            transient_cycles,
            average_cycles,
            ..
        } => {
            if !is_multilayer_fdm_fp64 {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: RfFrequencySweep requires multilayer FDM FP64 in Milestone 1.2",
                ));
                if forced_gpu {
                    errors.push(format!(
                        "{ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}: forced GPU requested for RfFrequencySweep on an unsupported lane/precision",
                    ));
                }
            }
            if enabled_barrier_ids.is_empty() || enabled_circuit_count == 0 {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: RfFrequencySweep requires an enabled TunnelBarrierInterface and ExternalCircuit",
                ));
            }
            if let Some(cid) = circuit_id.as_deref() {
                if !enabled_circuit_ids.contains(cid) {
                    errors.push(format!(
                        "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: RfFrequencySweep circuit_id '{cid}' does not match any enabled ExternalCircuit",
                    ));
                }
            }
            if frequencies_hz.is_empty()
                || !frequencies_hz.iter().all(|f| f.is_finite() && *f > 0.0)
            {
                errors.push(
                    "RfFrequencySweep frequencies_hz must be non-empty and contain only finite positive frequencies"
                        .to_string(),
                );
            }
            match rf_power_dbm {
                RfPowerSpecIR::Scalar(p) => {
                    if !p.is_finite() {
                        errors.push("RfFrequencySweep rf_power_dbm must be finite".to_string());
                    }
                }
                RfPowerSpecIR::List(ps) => {
                    if ps.is_empty() || !ps.iter().all(|p| p.is_finite()) {
                        errors.push(
                            "RfFrequencySweep rf_power_dbm list must be non-empty and finite"
                                .to_string(),
                        );
                    }
                }
            }
            if !dc_bias_current.is_finite() {
                errors.push("RfFrequencySweep dc_bias_current must be finite".to_string());
            }
            if *transient_cycles < 1 {
                errors.push("RfFrequencySweep transient_cycles must be >= 1".to_string());
            }
            if *average_cycles < 1 {
                errors.push("RfFrequencySweep average_cycles must be >= 1".to_string());
            }
            if let Some(fv) = field_vector_t {
                if !fv.iter().all(|c| c.is_finite()) {
                    errors.push("RfFrequencySweep field_vector_t must be finite".to_string());
                }
            }
            if let Some(fs) = field_schedule_t {
                if fs.is_empty() || !fs.iter().all(|v| v.iter().all(|c| c.is_finite())) {
                    errors.push(
                        "RfFrequencySweep field_schedule_t must be non-empty and finite"
                            .to_string(),
                    );
                }
            }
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
        let target_objects = selector_target_object(&ipma.surface_selector);
        for oid in &target_objects {
            if !magnet_or_object_exists(problem, oid) {
                errors.push(format!(
                    "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: interfacial_anisotropies[{idx}] ('{}') references unknown object '{oid}'",
                    ipma.id
                ));
            }
        }
        if ipma.vcma_xi != 0.0 {
            let bound_tb = ipma
                .tunnel_barrier_id
                .as_deref()
                .and_then(|id| enabled_barrier_ids.get(id).copied());
            let target_matches_barrier = bound_tb.is_some_and(|tb| {
                let tb_objects = selector_target_object(&tb.surface_selector);
                target_objects
                    .iter()
                    .all(|oid| tb_objects.iter().any(|tb_oid| tb_oid == oid))
            });
            if !is_multilayer_fdm_fp64
                || bound_tb.is_none()
                || !target_matches_barrier
                || !ipma
                    .barrier_thickness
                    .is_some_and(|t| t.is_finite() && t > 0.0)
            {
                errors.push(format!(
                    "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: interfacial_anisotropies[{idx}] ('{}') nonzero vcma_xi requires multilayer FDM FP64, barrier_thickness > 0, and a matching enabled tunnel_barrier_id on the same layer interface",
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

    let mut enabled_ipma_sources: Vec<(usize, &fullmag_ir::InterfacialAnisotropyIR)> = Vec::new();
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
        let resolved_idx = resolved.interfacial_anisotropies.len();
        enabled_ipma_sources.push((resolved_idx, ipma));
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

    let enabled_barriers: Vec<&TunnelBarrierInterfaceIR> = problem
        .tunnel_barriers
        .iter()
        .filter(|tb| tb.enabled)
        .collect();

    if !enabled_barriers.is_empty() {
        // Order conducting layers bottom-to-top in Z so adjacent layers in the
        // variable-dz FVM stack connect cleanly across metallic or tunnel faces.
        let mut sorted_mag_indices: Vec<usize> = (0..layers.len()).collect();
        sorted_mag_indices.sort_by(|&a, &b| {
            layer_z_center(&layers[a])
                .total_cmp(&layer_z_center(&layers[b]))
                .then_with(|| a.cmp(&b))
        });
        let mut mag_to_charge = vec![0u32; layers.len()];
        let mut charge_layers = Vec::with_capacity(layers.len());
        for (charge_idx, &mag_idx) in sorted_mag_indices.iter().enumerate() {
            mag_to_charge[mag_idx] = charge_idx as u32;
            let layer = &layers[mag_idx];
            let sigma_scalar_spm =
                resolve_layer_conductivity_spm(problem, &layer.object_id, &layer.magnet_name);
            charge_layers.push(ResolvedFdmMtjChargeLayerIR {
                layer_id: layer.layer_id.clone(),
                object_id: layer.object_id.clone(),
                magnetic_layer_index: Some(mag_idx as u32),
                native_grid: layer.native_grid,
                native_cell_size: layer.native_cell_size,
                native_origin: layer.native_origin,
                active_mask: layer.native_active_mask.clone(),
                sigma_scalar_spm,
                sigma_cell_spm: None,
            });
        }

        let has_interface_cpp_module = problem.spin_torque_modules.iter().any(|module| {
            matches!(module, fullmag_ir::SpinTorqueModuleIR::InterfaceCpp { .. })
        });
        let mut resolved_barriers = Vec::with_capacity(enabled_barriers.len());
        let mut barrier_index_by_id = BTreeMap::<String, usize>::new();

        for tb in &enabled_barriers {
            let Some((g_p_s_per_m2, g_ap_s_per_m2)) = normalize_tunnel_conductances(tb) else {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_CONDUCTANCE_CONFLICT}: tunnel barrier '{}' conductance parameters could not be normalized",
                    tb.id
                ));
                continue;
            };
            let (minus_obj, plus_obj, explicit_normal) = match &tb.surface_selector {
                SurfaceSelectorIR::MultilayerFacePair {
                    lower_object_id,
                    upper_object_id,
                    axis: MultilayerAxisIR::Z,
                } => (lower_object_id.as_str(), upper_object_id.as_str(), None),
                SurfaceSelectorIR::InterfaceMarker {
                    minus_object_id,
                    plus_object_id,
                    normal,
                    ..
                } => (minus_object_id.as_str(), plus_object_id.as_str(), Some(*normal)),
                _ => {
                    errors.push(format!(
                        "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: tunnel barrier '{}' requires a Z-axis multilayer_face_pair or interface_marker selector",
                        tb.id
                    ));
                    continue;
                }
            };
            let minus_mag = match find_layer_index(layers, minus_obj) {
                Ok(idx) => idx,
                Err(err) => {
                    errors.push(err);
                    continue;
                }
            };
            let plus_mag = match find_layer_index(layers, plus_obj) {
                Ok(idx) => idx,
                Err(err) => {
                    errors.push(err);
                    continue;
                }
            };
            if minus_mag == plus_mag {
                errors.push(format!(
                    "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: tunnel barrier '{}' cannot connect layer '{}' to itself",
                    tb.id, minus_obj
                ));
                continue;
            }
            let minus_below_plus = layer_z_center(&layers[minus_mag]) <= layer_z_center(&layers[plus_mag]);
            let (minus_face, plus_face, default_normal) = if minus_below_plus {
                (BoxFaceSelectorIR::Top, BoxFaceSelectorIR::Bottom, [0.0, 0.0, 1.0])
            } else {
                (BoxFaceSelectorIR::Bottom, BoxFaceSelectorIR::Top, [0.0, 0.0, -1.0])
            };
            let stack_normal_unit = match explicit_normal {
                Some(raw) => match normalize_unit_vec3(raw, &tb.id) {
                    Ok(unit) => unit,
                    Err(err) => {
                        errors.push(err);
                        continue;
                    }
                },
                None => default_normal,
            };
            let (lower_cell_ids, upper_cell_ids, face_areas_m2) =
                match resolve_z_facing_pair_cells(
                    &layers[minus_mag],
                    &layers[plus_mag],
                    minus_face,
                    plus_face,
                ) {
                    Ok(pair) => pair,
                    Err(err) => {
                        errors.push(err);
                        continue;
                    }
                };
            let enable_stt = has_interface_cpp_module
                || tb.torkance_dl_a1 != 0.0
                || tb.torkance_dl_a2 != 0.0
                || tb.torkance_fl_b0 != 0.0
                || tb.torkance_fl_b1 != 0.0
                || tb.torkance_fl_b2 != 0.0;
            let b_idx = resolved_barriers.len();
            barrier_index_by_id.insert(tb.id.clone(), b_idx);
            resolved_barriers.push(ResolvedFdmTunnelBarrierIR {
                id: tb.id.clone(),
                lower_charge_layer_index: mag_to_charge[minus_mag],
                upper_charge_layer_index: mag_to_charge[plus_mag],
                lower_mag_layer_index: minus_mag as u32,
                upper_mag_layer_index: plus_mag as u32,
                lower_cell_ids,
                upper_cell_ids,
                face_areas_m2,
                g_p_s_per_m2,
                g_ap_s_per_m2,
                v_half_v: tb.v_half,
                bdr_c1_p_per_v: tb.bdr_c1_p,
                bdr_c2_p_per_v2: tb.bdr_c2_p,
                bdr_c1_ap_per_v: tb.bdr_c1_ap,
                bdr_c2_ap_per_v2: tb.bdr_c2_ap,
                torkance_dl_a1: tb.torkance_dl_a1,
                torkance_dl_a2: tb.torkance_dl_a2,
                torkance_fl_b0: tb.torkance_fl_b0,
                torkance_fl_b1: tb.torkance_fl_b1,
                torkance_fl_b2: tb.torkance_fl_b2,
                v_breakdown_v: tb.v_breakdown,
                breakdown_policy: tb.breakdown_policy,
                refresh_mode: tb.refresh_mode,
                refresh_epsilon_m: tb.refresh_epsilon_m,
                barrier_formulation: tb.barrier_formulation,
                barrier_thickness_m: tb.barrier_thickness_m,
                reaction_on_reference: tb.reaction_on_reference,
                enable_stt,
                stack_normal_unit,
            });
        }

        // Bind live VCMA interfacial anisotropy faces to barrier face indices.
        let mut vcma_bindings = Vec::new();
        for (resolved_ipma_idx, ipma_ir) in &enabled_ipma_sources {
            if ipma_ir.vcma_xi == 0.0 {
                continue;
            }
            let Some(tb_id) = ipma_ir.tunnel_barrier_id.as_deref() else {
                continue;
            };
            let Some(&tb_idx) = barrier_index_by_id.get(tb_id) else {
                errors.push(format!(
                    "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: VCMA iPMA '{}' references unresolved tunnel barrier '{tb_id}'",
                    ipma_ir.id
                ));
                continue;
            };
            let Some(barrier_thickness_m) = ipma_ir.barrier_thickness else {
                errors.push(format!(
                    "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: VCMA iPMA '{}' requires positive barrier_thickness",
                    ipma_ir.id
                ));
                continue;
            };
            let resolved_ipma = &resolved.interfacial_anisotropies[*resolved_ipma_idx];
            let barrier = &resolved_barriers[tb_idx];
            let side_cells = if resolved_ipma.target_layer_index == barrier.upper_mag_layer_index {
                &barrier.upper_cell_ids
            } else if resolved_ipma.target_layer_index == barrier.lower_mag_layer_index {
                &barrier.lower_cell_ids
            } else {
                errors.push(format!(
                    "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: VCMA iPMA '{}' target layer {} is not adjacent to tunnel barrier '{}'",
                    ipma_ir.id, resolved_ipma.target_layer_index, barrier.id
                ));
                continue;
            };
            let mut cell_to_face = BTreeMap::<u32, u32>::new();
            for (face_idx, &cell_id) in side_cells.iter().enumerate() {
                cell_to_face.entry(cell_id).or_insert(face_idx as u32);
            }
            let mut ipma_to_barrier_face_map = Vec::with_capacity(resolved_ipma.target_cell_ids.len());
            let mut missing_cell = None;
            for &cell_id in &resolved_ipma.target_cell_ids {
                if let Some(&face_idx) = cell_to_face.get(&cell_id) {
                    ipma_to_barrier_face_map.push(face_idx);
                } else {
                    missing_cell = Some(cell_id);
                    break;
                }
            }
            if let Some(cell_id) = missing_cell {
                errors.push(format!(
                    "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: VCMA iPMA '{}' cell {cell_id} does not match any active face on tunnel barrier '{}'",
                    ipma_ir.id, barrier.id
                ));
                continue;
            }
            vcma_bindings.push(ResolvedFdmMtjVcmaBindingIR {
                ipma_index: *resolved_ipma_idx as u32,
                tunnel_barrier_index: tb_idx as u32,
                vcma_xi_j_per_v_m: ipma_ir.vcma_xi,
                barrier_thickness_m,
                ipma_to_barrier_face_map,
            });
        }

        // Orient RL (minus, +V_junc) outer terminal and FL (plus, 0 V) outer terminal
        // consistently with the primary barrier normal so V_junc > 0 drives J_n > 0 along +n_hat_stack.
        let primary_normal_z = resolved_barriers
            .first()
            .map_or(1.0, |b| b.stack_normal_unit[2]);
        let last_charge_idx = (charge_layers.len() - 1) as u32;
        let (bottom_terminal_layer_index, bottom_face, top_terminal_layer_index, top_face) =
            if primary_normal_z >= 0.0 {
                (0u32, BoxFaceSelectorIR::Bottom, last_charge_idx, BoxFaceSelectorIR::Top)
            } else {
                (last_charge_idx, BoxFaceSelectorIR::Top, 0u32, BoxFaceSelectorIR::Bottom)
            };
        let bottom_mag_idx = charge_layers[bottom_terminal_layer_index as usize]
            .magnetic_layer_index
            .unwrap_or(0) as usize;
        let top_mag_idx = charge_layers[top_terminal_layer_index as usize]
            .magnetic_layer_index
            .unwrap_or(0) as usize;
        let (bottom_terminal_cells, _) = collect_box_face_cells(&layers[bottom_mag_idx], bottom_face);
        let (top_terminal_cells, _) = collect_box_face_cells(&layers[top_mag_idx], top_face);
        if bottom_terminal_cells.is_empty() || top_terminal_cells.is_empty() {
            errors.push(format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: MTJ conducting stack has empty active terminal face cells"
            ));
        }

        // Resolve optional enabled ExternalCircuitIR and field-line basis.
        let mut resolved_circuit: Option<ResolvedFdmExternalCircuitIR> = None;
        let mut field_line_basis: Option<ResolvedFdmMtjFieldLineBasisIR> = None;
        if let Some(circ) = problem.external_circuits.iter().find(|c| c.enabled) {
            let Some(&tb_idx) = barrier_index_by_id.get(&circ.tunnel_barrier_id) else {
                errors.push(format!(
                    "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external circuit '{}' references unresolved tunnel barrier '{}'",
                    circ.id, circ.tunnel_barrier_id
                ));
                return Err(PlanError { reasons: errors });
            };
            let dc_envelope = match circ.dc_envelope.as_ref().filter(|v| !v.is_null()) {
                Some(raw) => match serde_json::from_value::<TimeEnvelopeIR>(raw.clone()) {
                    Ok(env) => Some(env),
                    Err(err) => {
                        errors.push(format!(
                            "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external circuit '{}' invalid dc_envelope: {err}",
                            circ.id
                        ));
                        None
                    }
                },
                None => None,
            };
            let parsed_fl = circ.parse_field_line_drive().ok().flatten();
            if let Some(ref fl) = parsed_fl {
                if let Some(ref strip) = fl.analytic_strip {
                    field_line_basis = Some(ResolvedFdmMtjFieldLineBasisIR::AnalyticStrip(
                        strip.clone(),
                    ));
                } else if let Some(ref drive_id) = fl.drive_id {
                    if let Some(drive) = problem
                        .solved_antenna_drives
                        .iter()
                        .find(|d| d.id == *drive_id)
                    {
                        field_line_basis =
                            Some(ResolvedFdmMtjFieldLineBasisIR::SolvedAntennaDrive {
                                drive_id: drive.id.clone(),
                                projection_ref: drive.projection_ref.clone(),
                                port_mode_id: drive.port_mode_id.clone(),
                            });
                    }
                }
            } else if circ.topology == ExternalCircuitTopologyIR::SeriesRectenna {
                if let Some(drive) = problem.solved_antenna_drives.first() {
                    field_line_basis = Some(ResolvedFdmMtjFieldLineBasisIR::SolvedAntennaDrive {
                        drive_id: drive.id.clone(),
                        projection_ref: drive.projection_ref.clone(),
                        port_mode_id: drive.port_mode_id.clone(),
                    });
                }
            }

            let (dc_source_kind, dc_bias_si) = if let Some(v) = circ.dc_bias_voltage {
                (MtjDcSourceKindIR::Voltage, v)
            } else if circ.dc_bias_current != 0.0 || dc_envelope.is_some() {
                (MtjDcSourceKindIR::Current, circ.dc_bias_current)
            } else {
                (MtjDcSourceKindIR::None, 0.0)
            };
            let rf_enabled = circ.rf_power_dbm.is_some();
            let rf_v_th_peak_v = circ.rf_power_dbm.map_or(0.0, |p_dbm| {
                let p_inc = 10.0_f64.powf((p_dbm - 30.0) / 10.0);
                (8.0 * circ.z0 * p_inc).sqrt()
            });
            let ideal_bias_tee = circ.bias_tee_c.is_none() && circ.bias_tee_l.is_none();
            let field_line_ext_current_a = if circ.topology
                == ExternalCircuitTopologyIR::TwoTerminalWithFieldLine
            {
                parsed_fl.as_ref().and_then(|fl| fl.peak_current_a)
            } else {
                None
            };
            let field_line_ext_envelope = if circ.topology
                == ExternalCircuitTopologyIR::TwoTerminalWithFieldLine
            {
                parsed_fl.as_ref().and_then(|fl| fl.envelope.clone())
            } else {
                None
            };

            resolved_circuit = Some(ResolvedFdmExternalCircuitIR {
                id: circ.id.clone(),
                topology: circ.topology,
                tunnel_barrier_index: tb_idx as u32,
                tunnel_barrier_id: circ.tunnel_barrier_id.clone(),
                top_terminal_id: circ.top_terminal_id.clone(),
                bottom_terminal_id: circ.bottom_terminal_id.clone(),
                dc_source_kind,
                dc_bias_si,
                dc_envelope,
                rf_enabled,
                z0_ohm: circ.z0,
                rf_power_dbm: circ.rf_power_dbm,
                rf_v_th_peak_v,
                rf_frequency_hz: circ.rf_frequency_hz.unwrap_or(0.0),
                rf_phase_rad: circ.rf_phase_rad,
                r_series_ohm: circ.r_series,
                r_shunt_ohm: circ.r_shunt,
                c_pad_f: circ.c_pad,
                l_field_line_h: circ.l_field_line,
                bias_tee_c_f: circ.bias_tee_c,
                bias_tee_l_h: circ.bias_tee_l,
                ideal_bias_tee,
                r_load_ohm: circ.r_load,
                field_line_ext_current_a,
                field_line_ext_envelope,
                newton_tol_v: 1.0e-12,
                newton_max_iters: 24,
            });
        } else if !resolved_barriers.is_empty() {
            let needs_implicit_probe = match &problem.study {
                StudyIR::Hysteresis {
                    record_electrical,
                    dc_bias_current,
                    ..
                } => *record_electrical || *dc_bias_current != 0.0,
                _ => problem.study.sampling().outputs.iter().any(|o| {
                    matches!(
                        o,
                        fullmag_ir::OutputIR::Scalar { name, .. }
                            | fullmag_ir::OutputIR::ScalarAuto { name, .. }
                            | fullmag_ir::OutputIR::ScalarResolvedAuto { name, .. }
                            if name.starts_with("mtj_") || name.starts_with("spin_diode_")
                    )
                }) || problem.study.sampling().table_autosave.as_ref().is_some_and(|t| {
                    t.quantities
                        .iter()
                        .any(|q| q.starts_with("mtj_") || q.starts_with("spin_diode_"))
                }),
            };
            if needs_implicit_probe {
                let (dc_source_kind, dc_bias_si) = match &problem.study {
                    StudyIR::Hysteresis {
                        dc_bias_current, ..
                    } if *dc_bias_current != 0.0 => {
                        (MtjDcSourceKindIR::Current, *dc_bias_current)
                    }
                    _ => (MtjDcSourceKindIR::None, 0.0),
                };
                resolved_circuit = Some(ResolvedFdmExternalCircuitIR {
                    id: "__implicit_4t_probe__".to_string(),
                    topology: ExternalCircuitTopologyIR::FourTerminal,
                    tunnel_barrier_index: 0,
                    tunnel_barrier_id: resolved_barriers[0].id.clone(),
                    top_terminal_id: "top".to_string(),
                    bottom_terminal_id: "bottom".to_string(),
                    dc_source_kind,
                    dc_bias_si,
                    dc_envelope: None,
                    rf_enabled: false,
                    z0_ohm: 50.0,
                    rf_power_dbm: None,
                    rf_v_th_peak_v: 0.0,
                    rf_frequency_hz: 0.0,
                    rf_phase_rad: 0.0,
                    r_series_ohm: 0.0,
                    r_shunt_ohm: None,
                    c_pad_f: 0.0,
                    l_field_line_h: 0.0,
                    bias_tee_c_f: None,
                    bias_tee_l_h: None,
                    ideal_bias_tee: true,
                    r_load_ohm: None,
                    field_line_ext_current_a: None,
                    field_line_ext_envelope: None,
                    newton_tol_v: 1.0e-12,
                    newton_max_iters: 24,
                });
            }
        }

        let explicit_oersted_term = problem.energy_terms.iter().any(|term| {
            matches!(
                term,
                EnergyTermIR::OerstedField {
                    model: OerstedFieldModelIR::FromCurrentSolution,
                    ..
                }
            )
        });
        let circuit_needs_oersted = resolved_circuit.as_ref().is_some_and(|c| {
            c.topology == ExternalCircuitTopologyIR::SeriesRectenna || field_line_basis.is_some()
        });
        let oersted_enabled = explicit_oersted_term || circuit_needs_oersted;

        let mut provenance_identifiers = vec![
            "formula:tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
            "operator:fdm_charge_multilayer_fv_tunnel.v1".to_string(),
            "realization:mtj_tier1_ohm_robin_tunnel.v1".to_string(),
            "residual:tunnel_interface_flux_balance_l2.v1".to_string(),
        ];
        if resolved_barriers.iter().any(|b| b.enable_stt) {
            provenance_identifiers.push("operator:fdm_mtj_interface_stt_flux.v1".to_string());
        }
        if !vcma_bindings.is_empty() {
            provenance_identifiers.push("formula:interfacial_pma_vcma.fullmag.v1".to_string());
        }
        if oersted_enabled {
            provenance_identifiers
                .push("operator:mtj_multi_source_oersted_superposition.v1".to_string());
        }
        if let Some(first_barrier) = resolved_barriers.first() {
            let refresh_id = match first_barrier.refresh_mode {
                TunnelRefreshModeIR::PerRkStage => "refresh_policy:mtj_refresh_per_rk_stage.v1",
                TunnelRefreshModeIR::UnitBiasLinearScaling => {
                    "refresh_policy:mtj_refresh_unit_bias_linear_scaling.v1"
                }
                TunnelRefreshModeIR::MagnetizationThreshold => {
                    "refresh_policy:mtj_refresh_magnetization_threshold.v1"
                }
            };
            provenance_identifiers.push(refresh_id.to_string());
        }
        if let Some(ref circ) = resolved_circuit {
            provenance_identifiers.push("formula:mtj_circuit_lumped_dae.fullmag.v1".to_string());
            provenance_identifiers.push("residual:circuit_kcl_kvl_residual.v1".to_string());
            let topo_id = match circ.topology {
                ExternalCircuitTopologyIR::FourTerminal => "realization:mtj_circuit_4t_kelvin.v1",
                ExternalCircuitTopologyIR::TwoTerminalWithFieldLine => {
                    "realization:mtj_circuit_2t_independent_fl.v1"
                }
                ExternalCircuitTopologyIR::SeriesRectenna => {
                    "realization:mtj_circuit_series_rectenna.v1"
                }
            };
            provenance_identifiers.push(topo_id.to_string());
            if circ.rf_enabled || matches!(problem.study, StudyIR::RfFrequencySweep { .. }) {
                provenance_identifiers.push("formula:mtj_spin_diode_lockin.fullmag.v1".to_string());
                provenance_identifiers
                    .push("operator:mtj_lockin_cycle_demodulator.v1".to_string());
            }
        }
        let is_cuda = util::runtime_requests_cuda(problem);
        provenance_identifiers.push(if is_cuda {
            "engine:fdm_multilayer_charge_tunnel_cg_cuda_v1".to_string()
        } else {
            "engine:fdm_multilayer_charge_tunnel_cg_cpu_v1".to_string()
        });
        if resolved_circuit.is_some() {
            provenance_identifiers.push(if is_cuda {
                "engine:mtj_circuit_stage_dae_cuda_v1".to_string()
            } else {
                "engine:mtj_circuit_stage_dae_cpu_v1".to_string()
            });
        }

        let contact_count = charge_layers.len().saturating_sub(1);
        resolved.mtj_transport = Some(ResolvedFdmMtjTransportPlanIR {
            charge_layers,
            tunnel_barriers: resolved_barriers,
            vcma_bindings,
            bottom_terminal_layer_index,
            top_terminal_layer_index,
            bottom_terminal_cells,
            top_terminal_cells,
            interlayer_contact_resistance_ohm_m2: vec![0.0; contact_count],
            cg_rel_tol: 1.0e-11,
            flux_balance_tol: 1.0e-10,
            cg_max_iters: 2_000,
            newton_max_iters: 12,
            oersted: ResolvedFdmMtjOerstedIR {
                enabled: oersted_enabled,
                lead_closure: MtjOerstedLeadClosureIR::SemiInfiniteZ,
                field_line_basis,
            },
            provenance_identifiers,
        });
        resolved.mtj_circuit = resolved_circuit;
    }

    if errors.is_empty() {
        Ok(resolved)
    } else {
        Err(PlanError { reasons: errors })
    }
}

fn resolve_layer_conductivity_spm(problem: &ProblemIR, object_id: &str, magnet_name: &str) -> f64 {
    let mut fallback_scalar: Option<f64> = None;
    for module in &problem.current_modules {
        let CurrentModuleIR::CurrentTransport {
            conductivity_s_per_m,
            definition,
            ..
        } = module
        else {
            continue;
        };
        if let Some(def) = definition.as_ref() {
            for assignment in &def.materials {
                if (assignment.region.object_id == object_id
                    || assignment.region.object_id == magnet_name)
                    && assignment.material.sigma_spm.is_finite()
                    && assignment.material.sigma_spm > 0.0
                {
                    return assignment.material.sigma_spm;
                }
            }
        }
        if let Some(sigma) = conductivity_s_per_m {
            if sigma.is_finite() && *sigma > 0.0 {
                fallback_scalar.get_or_insert(*sigma);
            }
        }
    }
    fallback_scalar.unwrap_or(DEFAULT_MTJ_METAL_CONDUCTIVITY_SPM)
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
        BackendTarget, CouplingCapabilityPolicyIR, CouplingIR, CurrentModuleIR,
        CurrentTransportModelIR, DiscretizationHintsIR, DynamicsIR, EnergyTermIR,
        ExchangeBiasInterfaceIR, ExecutionMode, ExecutionPrecision, ExternalCircuitIR,
        ExternalCircuitTopologyIR, FdmGridHintsIR, FdmHintsIR, GeometryEntryIR, GeometryIR,
        InitialMagnetizationIR, InterfacialAnisotropyIR, IvSweepModeIR, MagnetIR, MaterialIR,
        OerstedFieldModelIR, OutputIR, RegionIR, RelaxStopIR, RelaxationAlgorithmIR, SamplingIR,
        SpinTorqueModuleIR, TransportCouplingIR, TunnelBarrierInterfaceIR,
        TunnelBreakdownPolicyIR,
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
            mechanics: None,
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
        // 1. VCMA != 0 without matching enabled tunnel barrier rejected
        let mut vcma_ir = saf_two_layer_problem();
        vcma_ir.interfacial_anisotropies[0].vcma_xi = 30.0e-15;
        vcma_ir.interfacial_anisotropies[0].barrier_thickness = Some(1.0e-9);
        vcma_ir.interfacial_anisotropies[0].tunnel_barrier_id = Some("mgo".to_string());
        let err = plan(&vcma_ir).expect_err("nonzero vcma_xi without tunnel barrier must fail");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED)));

        // 2. TunnelBarrierInterface + invalid 4T r_series + forced GPU includes topology and forced-GPU errors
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
        let err = plan(&tb_ir).expect_err("4T r_series != 0 must fail");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)));
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)));
    }

    fn mtj_m12_three_layer_problem() -> ProblemIR {
        let mut ir = saf_two_layer_problem();
        ir.regions.push(RegionIR {
            name: "fl_reg".to_string(),
            geometry: "fl".to_string(),
        });
        ir.geometry.entries.push(GeometryEntryIR::Translate {
            name: "fl".to_string(),
            base: Box::new(GeometryEntryIR::Box {
                name: "fl_box".to_string(),
                size: [10.0e-9, 10.0e-9, 4.0e-9],
            }),
            by: [0.0, 0.0, 8.425e-9],
        });
        ir.materials.push(MaterialIR {
            name: "CoFeB_FL".to_string(),
            saturation_magnetisation: 1.15e6,
            exchange_stiffness: 15.0e-12,
            damping: 0.01,
            ..Default::default()
        });
        ir.magnets.push(MagnetIR {
            name: "fl".to_string(),
            object_id: Some("fl".to_string()),
            region: "fl_reg".to_string(),
            material: "CoFeB_FL".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            }),
            absorbing_boundary: None,
        });
        if let Some(DiscretizationHintsIR {
            fdm: Some(ref mut fdm),
            ..
        }) = ir.backend_policy.discretization_hints
        {
            if let Some(ref mut per_magnet) = fdm.per_magnet {
                per_magnet.insert(
                    "fl".to_string(),
                    FdmGridHintsIR {
                        cell: [5.0e-9, 5.0e-9, 4.0e-9],
                    },
                );
            }
        }
        // Add live VCMA on FL bottom cap referencing "mgo"
        ir.interfacial_anisotropies.push(InterfacialAnisotropyIR {
            id: "ipma_fl".to_string(),
            schema_version: "mtj_interfacial_anisotropy.v1".to_string(),
            formula_version: "interfacial_pma_vcma.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::AxialCap {
                object_id: "fl".to_string(),
                cap: AxialCapSelectorIR::Bottom,
            },
            k_s: 0.4e-3,
            vcma_xi: 35.0e-15,
            barrier_thickness: Some(1.0e-9),
            normal: [0.0, 0.0, 1.0],
            tunnel_barrier_id: Some("mgo".to_string()),
            enabled: true,
        });
        ir.tunnel_barriers.push(TunnelBarrierInterfaceIR {
            id: "mgo".to_string(),
            schema_version: "mtj_tunnel_barrier.v1".to_string(),
            formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::MultilayerFacePair {
                lower_object_id: "rl".to_string(),
                upper_object_id: "fl".to_string(),
                axis: MultilayerAxisIR::Z,
            },
            ra_p: Some(8.0e-12),
            tmr_0: Some(1.5),
            g_p: None,
            g_ap: None,
            v_half: Some(0.5),
            bdr_c1_p: 0.05,
            bdr_c2_p: 0.45,
            bdr_c1_ap: -0.02,
            bdr_c2_ap: 0.35,
            torkance_dl_a1: 1.2e-4,
            torkance_dl_a2: 1.0e-5,
            torkance_fl_b0: 0.0,
            torkance_fl_b1: 2.0e-5,
            torkance_fl_b2: 3.0e-5,
            v_breakdown: 1.2,
            breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
            refresh_mode: TunnelRefreshModeIR::PerRkStage,
            refresh_epsilon_m: None,
            barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
            barrier_thickness_m: Some(1.0e-9),
            reaction_on_reference: true,
            enabled: true,
        });
        ir.current_modules.push(CurrentModuleIR::CurrentTransport {
            name: "mtj_charge".to_string(),
            model: CurrentTransportModelIR::PrescribedDensity,
            current_density: Some([0.0, 0.0, 0.0]),
            solve_region: None,
            conductivity_s_per_m: Some(1.6e6),
            coupling: TransportCouplingIR::default(),
            time_envelope: None,
            definition: None,
        });
        ir.spin_torque_modules.push(SpinTorqueModuleIR::InterfaceCpp {
            current_density: None,
            current_source: Some("mtj_charge".to_string()),
            degree: 0.5,
            spin_polarization: [0.0, -1.0, 0.0],
            interface_normal: [0.0, 0.0, 1.0],
            lambda_asymmetry: 1.0,
            epsilon_prime: 0.0,
        });
        ir.energy_terms.push(EnergyTermIR::OerstedField {
            id: Some("mtj_oersted".to_string()),
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "mtj_charge".to_string(),
        });
        ir.external_circuits.push(ExternalCircuitIR {
            id: "circ".to_string(),
            schema_version: "mtj_external_circuit.v1".to_string(),
            topology: ExternalCircuitTopologyIR::FourTerminal,
            tunnel_barrier_id: "mgo".to_string(),
            top_terminal_id: "top".to_string(),
            bottom_terminal_id: "bottom".to_string(),
            z0: 50.0,
            r_series: 0.0,
            r_shunt: Some(1000.0),
            c_pad: 20.0e-15,
            l_field_line: 0.0,
            bias_tee_c: None,
            bias_tee_l: None,
            r_load: None,
            dc_bias_current: 0.5e-3,
            dc_bias_voltage: None,
            dc_envelope: None,
            rf_power_dbm: Some(-20.0),
            rf_frequency_hz: Some(5.0e9),
            rf_phase_rad: 0.25,
            field_line_drive: None,
            enabled: true,
        });
        ir
    }

    #[test]
    fn mtj_m12_plans_tunnel_barrier_vcma_stt_oersted_and_all_circuit_topologies() {
        // 1. FourTerminal with BDR + v_half + VCMA + InterfaceCpp + OerstedField
        let ir_4t = mtj_m12_three_layer_problem();
        let exec_4t = plan(&ir_4t).expect("M1.2 4T MTJ stack should plan");
        assert!(exec_4t
            .provenance
            .notes
            .iter()
            .any(|n| n == "mtj:formula:tunnel_barrier_bdr_torkance.fullmag.v1"));
        assert!(exec_4t
            .provenance
            .notes
            .iter()
            .any(|n| n == "mtj:operator:fdm_mtj_interface_stt_flux.v1"));
        assert!(exec_4t
            .provenance
            .notes
            .iter()
            .any(|n| n == "mtj:formula:interfacial_pma_vcma.fullmag.v1"));
        assert!(exec_4t
            .provenance
            .notes
            .iter()
            .any(|n| n == "mtj:operator:mtj_multi_source_oersted_superposition.v1"));
        assert!(exec_4t
            .provenance
            .notes
            .iter()
            .any(|n| n == "mtj:realization:mtj_circuit_4t_kelvin.v1"));
        let fullmag_ir::BackendPlanIR::FdmMultilayer(ml_4t) = exec_4t.backend_plan else {
            panic!("expected FdmMultilayer plan");
        };
        let tr = ml_4t.mtj_transport.expect("mtj_transport must resolve");
        assert_eq!(tr.charge_layers.len(), 3);
        assert_eq!(tr.tunnel_barriers.len(), 1);
        assert_eq!(tr.vcma_bindings.len(), 1);
        assert_eq!(tr.vcma_bindings[0].ipma_index, 1);
        assert_eq!(tr.vcma_bindings[0].tunnel_barrier_index, 0);
        assert!(tr.oersted.enabled);
        assert_eq!(
            tr.oersted.lead_closure,
            fullmag_ir::mtj::MtjOerstedLeadClosureIR::SemiInfiniteZ
        );
        let circ = ml_4t.mtj_circuit.expect("mtj_circuit must resolve");
        assert_eq!(circ.topology, ExternalCircuitTopologyIR::FourTerminal);
        assert!(circ.rf_enabled);
        let expected_v_th = (8.0 * 50.0 * 1.0e-3 * 10.0_f64.powf(-20.0 / 10.0)).sqrt();
        assert!((circ.rf_v_th_peak_v - expected_v_th).abs() < 1.0e-12);

        // 2. TwoTerminalWithFieldLine with analytic_strip
        let mut ir_2t = mtj_m12_three_layer_problem();
        ir_2t.external_circuits[0].topology = ExternalCircuitTopologyIR::TwoTerminalWithFieldLine;
        ir_2t.external_circuits[0].r_series = 5.0;
        ir_2t.external_circuits[0].field_line_drive = Some(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": 200.0e-9,
            "height_m": 80.0e-9,
            "direction": [1.0, 0.0, 0.0],
            "current_a": 2.0e-3
        }));
        let exec_2t = plan(&ir_2t).expect("M1.2 2T+FL MTJ stack should plan");
        let fullmag_ir::BackendPlanIR::FdmMultilayer(ml_2t) = exec_2t.backend_plan else {
            panic!("expected FdmMultilayer plan");
        };
        let tr_2t = ml_2t.mtj_transport.expect("2T+FL transport must resolve");
        let circ_2t = ml_2t.mtj_circuit.expect("2T+FL circuit must resolve");
        assert_eq!(
            circ_2t.topology,
            ExternalCircuitTopologyIR::TwoTerminalWithFieldLine
        );
        assert!(matches!(
            tr_2t.oersted.field_line_basis,
            Some(fullmag_ir::mtj::ResolvedFdmMtjFieldLineBasisIR::AnalyticStrip(_))
        ));

        // 3. SeriesRectenna with analytic_strip (no independent waveform)
        let mut ir_sr = mtj_m12_three_layer_problem();
        ir_sr.external_circuits[0].topology = ExternalCircuitTopologyIR::SeriesRectenna;
        ir_sr.external_circuits[0].r_series = 8.0;
        ir_sr.external_circuits[0].l_field_line = 0.5e-9;
        ir_sr.external_circuits[0].field_line_drive = Some(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": 200.0e-9,
            "height_m": 80.0e-9,
            "direction": [1.0, 0.0, 0.0]
        }));
        let exec_sr = plan(&ir_sr).expect("M1.2 SeriesRectenna with analytic_strip should plan");
        assert!(exec_sr
            .provenance
            .notes
            .iter()
            .any(|n| n == "mtj:realization:mtj_circuit_series_rectenna.v1"));

        // 4. SeriesRectenna missing basis MUST fail closed
        let mut ir_sr_missing = ir_sr.clone();
        ir_sr_missing.external_circuits[0].field_line_drive = None;
        let err = plan(&ir_sr_missing).expect_err("SeriesRectenna without basis must fail");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)));

        // 5. SeriesRectenna with independent waveform MUST fail closed
        let mut ir_sr_wave = ir_sr.clone();
        ir_sr_wave.external_circuits[0].field_line_drive = Some(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": 200.0e-9,
            "height_m": 80.0e-9,
            "current_a": 1.0e-3
        }));
        let err = plan(&ir_sr_wave).expect_err("SeriesRectenna with independent current must fail");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)));

        // 6. FourTerminal with field_line_drive MUST fail closed
        let mut ir_4t_fl = mtj_m12_three_layer_problem();
        ir_4t_fl.external_circuits[0].field_line_drive = Some(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": 200.0e-9,
            "height_m": 80.0e-9
        }));
        let err = plan(&ir_4t_fl).expect_err("FourTerminal with field_line_drive must fail");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)));
    }

    #[test]
    fn mtj_m12_preserves_fail_closed_gates_for_deferred_and_invalid_inputs() {
        // Non-monotone BDR
        let mut bad_bdr = mtj_m12_three_layer_problem();
        bad_bdr.tunnel_barriers[0].bdr_c1_p = -3.0;
        bad_bdr.tunnel_barriers[0].bdr_c2_p = 0.0;
        let err = plan(&bad_bdr).expect_err("non-monotone BDR must fail");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_BARRIER_NONMONOTONE_CONDUCTANCE)));

        // FP32 precision rejected
        let mut fp32 = mtj_m12_three_layer_problem();
        fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
        let err = plan(&fp32).expect_err("FP32 MTJ transport must fail");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE)));

        // Thermal MTJ rejected until Milestone 3
        let mut thermal = mtj_m12_three_layer_problem();
        thermal.temperature = Some(300.0);
        let err = plan(&thermal).expect_err("T > 0 MTJ transport must fail");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE)));

        // ABM3 integrator rejected for MTJ transport
        let mut abm3 = mtj_m12_three_layer_problem();
        if let StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg { integrator, .. },
            ..
        } = &mut abm3.study
        {
            *integrator = "abm3".to_string();
        }
        assert!(plan(&abm3).is_err(), "ABM3 with MTJ transport must fail");

        // UnitBiasLinearScaling + nonlinear BDR rejected
        let mut ubls = mtj_m12_three_layer_problem();
        ubls.tunnel_barriers[0].refresh_mode = TunnelRefreshModeIR::UnitBiasLinearScaling;
        let err = plan(&ubls).expect_err("unit_bias_linear_scaling with BDR must fail");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_UNIT_BIAS_SCALING_NONLINEAR_FORBIDDEN)));

        // MagnetizationThreshold missing epsilon rejected
        let mut mth = mtj_m12_three_layer_problem();
        mth.tunnel_barriers[0].refresh_mode = TunnelRefreshModeIR::MagnetizationThreshold;
        mth.tunnel_barriers[0].refresh_epsilon_m = None;
        let err = plan(&mth).expect_err("magnetization_threshold without epsilon must fail");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_REFRESH_EPSILON_MISSING)));

        // FEM broken-H1 rejected with ERR_MTJ_BROKEN_H1_UNIMPLEMENTED
        let fem_ir = mtj_m12_three_layer_problem();
        let err = validate_mtj_problem_legality(&fem_ir, BackendTarget::Fem, false)
            .expect_err("FEM broken-H1 must fail closed");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_BROKEN_H1_UNIMPLEMENTED)));

        // Relaxation with STT/bias rejected
        let mut relax = mtj_m12_three_layer_problem();
        relax.study = StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::LlgOverdamped,
            dynamics: Some(DynamicsIR::Llg {
                gyromagnetic_ratio: 2.211e5,
                integrator: "rk4".to_string(),
                fixed_timestep: Some(1.0e-13),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            }),
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(1.0),
                energy_tolerance_j: None,
                max_steps: Some(100),
                max_relaxation_time_s: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: Vec::new(),
            },
            mechanics: None,
        };
        let err = plan(&relax).expect_err("Relaxation with STT/bias must fail");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_RELAXATION_NONCONSERVATIVE_STT_FORBIDDEN)));

        // M1.2C sweeps plan cleanly on multilayer FDM FP64, and remain fail-closed on FP32/FEM/missing circuit
        let mut iv = mtj_m12_three_layer_problem();
        iv.study = StudyIR::IvSweep {
            schema_version: "mtj_iv_sweep_stage.v1".to_string(),
            mode: IvSweepModeIR::Current,
            schedule: vec![0.0, 1.0e-3],
            circuit_id: Some("circ".to_string()),
            settle_policy: "damped_llg_steady_state".to_string(),
            stop_on_breakdown_ratio: 0.95,
            record_per_layer_magnetization: true,
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: Vec::new(),
            },
        };
        plan(&iv).expect("IvSweep must plan on multilayer FDM FP64 in M1.2C");

        let mut iv_fp32 = iv.clone();
        iv_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
        let err = validate_mtj_problem_legality(&iv_fp32, BackendTarget::Fdm, true)
            .expect_err("IvSweep on FP32 must fail closed");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE)));

        let mut bias_sweep = mtj_m12_three_layer_problem();
        bias_sweep.study = StudyIR::BiasCurrentSweep {
            schema_version: "mtj_bias_current_sweep_stage.v1".to_string(),
            currents_a: vec![-1.0e-3, 1.0e-3],
            transient_discard_s: 1.0e-11,
            window_duration_s: 5.0e-11,
            circuit_id: Some("circ".to_string()),
            record_psd: true,
            record_vortex_core: true,
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: Vec::new(),
            },
        };
        plan(&bias_sweep).expect("BiasCurrentSweep must plan on multilayer FDM FP64 in M1.2C");

        let mut rf_sweep = mtj_m12_three_layer_problem();
        rf_sweep.study = StudyIR::RfFrequencySweep {
            schema_version: "mtj_rf_frequency_sweep_stage.v1".to_string(),
            frequencies_hz: vec![500.0e6, 1.0e9],
            rf_power_dbm: RfPowerSpecIR::Scalar(-20.0),
            circuit_id: Some("circ".to_string()),
            field_vector_t: Some([0.0, 0.0, 0.0]),
            field_schedule_t: None,
            dc_bias_current: 0.0,
            transient_cycles: 2,
            average_cycles: 4,
            lockin_demodulation: true,
            record_spatial_fft_snapshots: true,
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: Vec::new(),
            },
        };
        plan(&rf_sweep).expect("RfFrequencySweep must plan on multilayer FDM FP64 in M1.2C");

        // Electrical hysteresis with nonzero dc_bias_current + direct minimizer fails closed
        let mut hyst_bad = mtj_m12_three_layer_problem();
        hyst_bad.study = StudyIR::Hysteresis {
            field_min_mT: Some(-50.0),
            field_max_mT: Some(50.0),
            field_step_mT: Some(50.0),
            field_values_mT: None,
            field_unit_provenance: None,
            direction: Some([0.0, 1.0, 0.0]),
            orientation: None,
            measurement_axis: fullmag_ir::MeasurementAxisIR::field_axis(),
            angular_family: None,
            initial_protocol: "as_authored".to_string(),
            initial_state_ref: None,
            saturation: None,
            branch_mode: "virgin_curve".to_string(),
            settle_pipeline: Some(SettlePipelineIR::Sequence {
                steps: vec![SettleStepIR::Minimize {
                    method: "projected_gradient_bb".to_string(),
                    torque_tolerance: 1.0,
                    energy_tolerance: 1.0e-22,
                    max_steps: 100,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                }],
            }),
            storage: None,
            field_schedule: None,
            schedule_refinements: None,
            adaptive_refinement: None,
            minor_loops: None,
            record_electrical: true,
            per_layer_magnetization: true,
            dc_bias_current: 1.0e-3,
            circuit_id: Some("circ".to_string()),
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: Vec::new(),
            },
        };
        let err = plan(&hyst_bad)
            .expect_err("nonzero dc_bias_current hysteresis with projected_gradient_bb must fail");
        assert!(
            err.reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS)),
            "expected {ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS}, got {:?}",
            err.reasons
        );

        // Electrical hysteresis with damped LLG succeeds
        if let StudyIR::Hysteresis {
            ref mut settle_pipeline,
            ..
        } = hyst_bad.study
        {
            *settle_pipeline = Some(SettlePipelineIR::Sequence {
                steps: vec![SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 1.0,
                    torque_tolerance: 1.0,
                    max_steps: 100,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: Some(1.0e-13),
                    max_pseudotime_s: Some(1.0e-11),
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                }],
            });
        }
        plan(&hyst_bad).expect("electrical hysteresis with damped LLG must plan");

        // All 13 MTJ/spin-diode/vortex scalar outputs plan with active barrier + RF circuit
        let mut scalar_ir = mtj_m12_three_layer_problem();
        if let StudyIR::TimeEvolution { ref mut sampling, .. } = scalar_ir.study {
            for name in [
                "mtj_resistance",
                "mtj_conductance",
                "mtj_voltage",
                "mtj_current",
                "mtj_tmr",
                "mtj_joule_power",
                "mtj_breakdown_ratio",
                "spin_diode_rectified_voltage",
                "spin_diode_in_phase",
                "spin_diode_quadrature",
                "spin_diode_sensitivity",
                "vortex_core_state",
                "vortex_core_local_energy",
            ] {
                sampling.outputs.push(OutputIR::Scalar {
                    name: name.to_string(),
                    every_seconds: 1.0e-13,
                });
            }
        }
        plan(&scalar_ir).expect("all 13 MTJ/spin-diode/vortex scalars must plan");
    }
}
