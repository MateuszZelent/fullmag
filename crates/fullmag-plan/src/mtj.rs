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
    CouplingKindIR, CurrentModuleIR, DynamicsIR, EnergyTermIR,
    ExchangeBiasAfModelIR, ExecutionPrecision, ExternalCircuitTopologyIR, FdmLayerPlanIR,
    FemFacetTypeIR,
    FemObjectSegmentIR, FemSharedDomainBuildReportIR, InterfaceMarkerV3IR,
    InterfaceSingleFacetV3IR, MaterialIR, MaterialParameterFieldIR, MeshIR,
    MixedLayerTopologyCertificateV3IR, MultilayerAxisIR, OerstedFieldModelIR, ProblemIR,
    ResolvedFdmExchangeBiasIR, ResolvedFdmInterfacialAnisotropyIR, ResolvedFdmInterlayerCouplingIR,
    ResolvedFemExchangeBiasIR, ResolvedFemInterfacialAnisotropyIR, ResolvedFemInterlayerCouplingIR,
    ResolvedFemMtjInterfacesIR, ResolvedFemMtjTransportIR, ResolvedFemTunnelBarrierIR,
    RfPowerSpecIR, SettlePipelineIR, SettleStepIR, StudyIR,
    SurfaceSelectorIR, TimeEnvelopeIR, TunnelBarrierFormulationIR, TunnelBarrierInterfaceIR,
    TunnelRefreshModeIR,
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
                || c.parameters.is_iec())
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

/// True when `formulation` is supported on FEM (Formulation 2A or 2B).
pub(crate) fn is_fem_supported_barrier_formulation(
    formulation: TunnelBarrierFormulationIR,
) -> bool {
    matches!(
        formulation,
        TunnelBarrierFormulationIR::BrokenH1Robin
            | TunnelBarrierFormulationIR::VolumetricEffectiveSigma
    )
}

/// True when the problem enables a FEM broken-$H^1$ Robin tunnel barrier.
pub fn has_fem_mtj_broken_h1_transport(problem: &ProblemIR) -> bool {
    problem.tunnel_barriers.iter().any(|tb| {
        tb.enabled && tb.barrier_formulation == TunnelBarrierFormulationIR::BrokenH1Robin
    })
}

/// True when the problem enables a supported FEM tunnel barrier transport formulation (2A or 2B).
pub fn has_fem_mtj_tunnel_transport(problem: &ProblemIR) -> bool {
    problem
        .tunnel_barriers
        .iter()
        .any(|tb| tb.enabled && is_fem_supported_barrier_formulation(tb.barrier_formulation))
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

fn fem_mixed_certificate_v3(problem: &ProblemIR) -> Option<&MixedLayerTopologyCertificateV3IR> {
    problem
        .geometry_assets
        .as_ref()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_ref())
        .and_then(|asset| asset.build_report.as_ref())
        .and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref())
}

fn prescribed_fem_vcma_voltage_v(problem: &ProblemIR, ipma_id: &str) -> Option<f64> {
    let raw = problem
        .problem_meta
        .runtime_metadata
        .get("mtj_prescribed_barrier_voltage_v")?;
    if let Some(scalar) = raw.as_f64() {
        return scalar.is_finite().then_some(scalar);
    }
    raw.as_object()
        .and_then(|map| map.get(ipma_id))
        .and_then(|value| value.as_f64())
        .filter(|value| value.is_finite())
}

fn resolve_circuit_solved_antenna_drive<'a>(
    problem: &'a ProblemIR,
    circ: &fullmag_ir::ExternalCircuitIR,
    parsed_fl: Option<&fullmag_ir::mtj::ParsedFieldLineDriveIR>,
) -> Result<Option<&'a fullmag_ir::SolvedAntennaDriveIR>, String> {
    if parsed_fl.is_some_and(|fl| fl.analytic_strip.is_some()) {
        return Ok(None);
    }
    let drive = if let Some(drive_id) = parsed_fl.and_then(|fl| fl.drive_id.as_deref()) {
        let Some(drive) = problem
            .solved_antenna_drives
            .iter()
            .find(|d| d.id == drive_id)
        else {
            return Err(format!(
                "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuit '{}' field_line_drive references missing solved_antenna_drive '{drive_id}'",
                circ.id
            ));
        };
        Some(drive)
    } else if circ.topology == ExternalCircuitTopologyIR::SeriesRectenna {
        let Some(drive) = problem.solved_antenna_drives.first() else {
            return Err(format!(
                "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuit '{}' series_rectenna requires a solved_antenna_drive or analytic_strip field_line_drive basis",
                circ.id
            ));
        };
        Some(drive)
    } else {
        None
    };

    if let Some(drive) = drive {
        if !problem
            .antenna_target_projections
            .iter()
            .any(|p| p.id == drive.projection_ref)
        {
            return Err(format!(
                "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuit '{}' solved_antenna_drive '{}' references missing projection '{}'",
                circ.id, drive.id, drive.projection_ref
            ));
        }
    }
    Ok(drive)
}

/// Returns `true` when `current_transport_name` is used solely by an antenna field-solve stage
/// backing a `SolvedAntennaDrive` consumed by an enabled MTJ `ExternalCircuit`, and is not bound
/// to standalone `OerstedField` or `SpinTorqueModule` physics on the active magnetic mesh.
pub(crate) fn is_mtj_circuit_antenna_stage_current_transport(
    problem: &ProblemIR,
    current_transport_name: &str,
) -> bool {
    let used_standalone_oersted = problem.energy_terms.iter().any(|term| {
        matches!(
            term,
            EnergyTermIR::OerstedField { source, .. } if source == current_transport_name
        )
    });
    let used_standalone_stt = problem.spin_torque_modules.iter().any(|module| match module {
        fullmag_ir::SpinTorqueModuleIR::Slonczewski { current_source, .. }
        | fullmag_ir::SpinTorqueModuleIR::ZhangLi { current_source, .. }
        | fullmag_ir::SpinTorqueModuleIR::InterfaceCpp { current_source, .. } => {
            current_source.as_deref() == Some(current_transport_name)
        }
        _ => false,
    });
    if used_standalone_oersted || used_standalone_stt {
        return false;
    }

    problem.external_circuits.iter().any(|circ| {
        if !circ.enabled {
            return false;
        }
        let Ok(parsed_fl) = circ.parse_field_line_drive() else {
            return false;
        };
        let Ok(Some(drive)) =
            resolve_circuit_solved_antenna_drive(problem, circ, parsed_fl.as_ref())
        else {
            return false;
        };
        problem
            .antenna_target_projections
            .iter()
            .filter(|proj| proj.id == drive.projection_ref)
            .any(|proj| {
                problem.antenna_field_solve_stages.iter().any(|stage| {
                    stage.id == proj.solution.stage_id()
                        && stage.current_transport_id == current_transport_name
                })
            })
    })
}

fn resolve_circuit_field_line_external_drive(
    topology: ExternalCircuitTopologyIR,
    parsed_fl: Option<&fullmag_ir::mtj::ParsedFieldLineDriveIR>,
    solved_drive: Option<&fullmag_ir::SolvedAntennaDriveIR>,
) -> (Option<f64>, Option<TimeEnvelopeIR>) {
    if topology != ExternalCircuitTopologyIR::TwoTerminalWithFieldLine {
        return (None, None);
    }
    let explicit_current = parsed_fl.and_then(|fl| fl.peak_current_a);
    let explicit_env = parsed_fl.and_then(|fl| fl.envelope.clone());
    if explicit_current.is_some() || explicit_env.is_some() {
        return (explicit_current, explicit_env);
    }
    if let Some(drive) = solved_drive {
        return (
            Some(drive.peak_current_a),
            Some(fullmag_ir::mtj::time_dependence_to_envelope(
                drive.waveform.clone(),
            )),
        );
    }
    (None, None)
}

fn build_resolved_external_circuit_and_field_line(
    problem: &ProblemIR,
    circ: &fullmag_ir::ExternalCircuitIR,
    tunnel_barrier_index: u32,
) -> Result<(fullmag_ir::mtj::ResolvedFdmExternalCircuitIR, Option<fullmag_ir::mtj::ResolvedFdmMtjFieldLineBasisIR>), String> {
    let dc_envelope = circ
        .dc_envelope
        .as_ref()
        .filter(|v| !v.is_null())
        .map(|v| serde_json::from_value::<TimeEnvelopeIR>(v.clone()))
        .transpose()
        .map_err(|err| {
            format!(
                "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuit '{}' invalid dc_envelope: {err}",
                circ.id
            )
        })?;
    let parsed_fl = circ.parse_field_line_drive().map_err(|reason| {
        format!(
            "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuit '{}' {reason}",
            circ.id
        )
    })?;

    let solved_drive = resolve_circuit_solved_antenna_drive(problem, circ, parsed_fl.as_ref())?;
    let field_line_basis = if let Some(strip) = parsed_fl.as_ref().and_then(|fl| fl.analytic_strip.as_ref()) {
        Some(fullmag_ir::mtj::ResolvedFdmMtjFieldLineBasisIR::AnalyticStrip(
            strip.clone(),
        ))
    } else {
        solved_drive.map(|drive| fullmag_ir::mtj::ResolvedFdmMtjFieldLineBasisIR::SolvedAntennaDrive {
            drive_id: drive.id.clone(),
            projection_ref: drive.projection_ref.clone(),
            port_mode_id: drive.port_mode_id.clone(),
            projected_per_layer_m_inv: None,
        })
    };

    let (dc_source_kind, dc_bias_si) = if let Some(v) = circ.dc_bias_voltage {
        (fullmag_ir::mtj::MtjDcSourceKindIR::Voltage, v)
    } else if circ.dc_bias_current != 0.0 || dc_envelope.is_some() {
        (fullmag_ir::mtj::MtjDcSourceKindIR::Current, circ.dc_bias_current)
    } else {
        (fullmag_ir::mtj::MtjDcSourceKindIR::None, 0.0)
    };
    let rf_enabled = circ.rf_power_dbm.is_some();
    let rf_v_th_peak_v = circ.rf_power_dbm.map_or(0.0, |p_dbm| {
        let p_inc = 10.0_f64.powf((p_dbm - 30.0) / 10.0);
        (8.0 * circ.z0 * p_inc).sqrt()
    });
    let ideal_bias_tee = circ.bias_tee_c.is_none() && circ.bias_tee_l.is_none();
    let (field_line_ext_current_a, field_line_ext_envelope) =
        resolve_circuit_field_line_external_drive(
            circ.topology,
            parsed_fl.as_ref(),
            solved_drive,
        );

    Ok((
        fullmag_ir::mtj::ResolvedFdmExternalCircuitIR {
            id: circ.id.clone(),
            topology: circ.topology,
            tunnel_barrier_index,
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
        },
        field_line_basis,
    ))
}

fn prescribed_fem_tunnel_terminal_potentials_v(problem: &ProblemIR) -> Result<(f64, f64), String> {
    let Some(raw) = problem
        .problem_meta
        .runtime_metadata
        .get("mtj_terminal_potentials_v")
    else {
        return Ok((0.0, 0.0));
    };
    if let Some(scalar) = raw.as_f64() {
        if scalar.is_finite() {
            return Ok((scalar, 0.0));
        }
        return Err(format!(
            "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: runtime_metadata.mtj_terminal_potentials_v must be finite"
        ));
    }
    if let Some(map) = raw.as_object() {
        let Some(minus_v) = map.get("minus_v").and_then(|v| v.as_f64()).filter(|v| v.is_finite()) else {
            return Err(format!(
                "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: runtime_metadata.mtj_terminal_potentials_v object requires finite minus_v"
            ));
        };
        let Some(plus_v) = map.get("plus_v").and_then(|v| v.as_f64()).filter(|v| v.is_finite()) else {
            return Err(format!(
                "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: runtime_metadata.mtj_terminal_potentials_v object requires finite plus_v"
            ));
        };
        return Ok((minus_v, plus_v));
    }
    Err(format!(
        "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: runtime_metadata.mtj_terminal_potentials_v must be a finite number or {{\"minus_v\": f64, \"plus_v\": f64}}"
    ))
}

fn is_fem_m22_coupled_study(study: &StudyIR) -> bool {
    matches!(
        study,
        StudyIR::TimeEvolution { .. }
            | StudyIR::Hysteresis { .. }
            | StudyIR::IvSweep { .. }
            | StudyIR::BiasCurrentSweep { .. }
            | StudyIR::RfFrequencySweep { .. }
    )
}

fn is_fem_m22c_supported_integrator(problem: &ProblemIR) -> bool {
    let Some(DynamicsIR::Llg { integrator, .. }) = problem.study.optional_dynamics() else {
        return false;
    };
    let normalized = integrator.to_ascii_lowercase();
    let explicit_rk = matches!(
        normalized.as_str(),
        "rk4"
            | "rk45"
            | "rk45_dp54"
            | "dp54"
            | "dormand_prince"
            | "rk23"
            | "rk23_bs"
            | "heun"
            | "euler"
    );
    explicit_rk
        || (normalized == "auto"
            && is_fem_m22_coupled_study(&problem.study)
            && !matches!(problem.study, StudyIR::TimeEvolution { .. }))
}

fn implicit_hysteresis_4t_probe(
    barrier_id: String,
    dc_bias_current: f64,
) -> ResolvedFdmExternalCircuitIR {
    let (dc_source_kind, dc_bias_si) = if dc_bias_current != 0.0 {
        (MtjDcSourceKindIR::Current, dc_bias_current)
    } else {
        (MtjDcSourceKindIR::None, 0.0)
    };
    ResolvedFdmExternalCircuitIR {
        id: "__implicit_4t_probe__".to_string(),
        topology: ExternalCircuitTopologyIR::FourTerminal,
        tunnel_barrier_index: 0,
        tunnel_barrier_id: barrier_id,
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
    }
}

pub(crate) fn resolve_v3_object_id<'a>(
    problem: &ProblemIR,
    cert: &'a MixedLayerTopologyCertificateV3IR,
    target: &str,
) -> Option<&'a str> {
    if let Some(region) = cert
        .magnetic_regions
        .iter()
        .find(|region| region.object_id == target)
    {
        return Some(region.object_id.as_str());
    }
    let magnet = problem.magnets.iter().find(|magnet| {
        magnet.name == target
            || magnet.object_id.as_deref() == Some(target)
            || problem
                .regions
                .iter()
                .any(|region| region.name == magnet.region && region.geometry == target)
    })?;
    cert.magnetic_regions
        .iter()
        .find(|region| {
            region.object_id == magnet.name
                || magnet.object_id.as_deref() == Some(region.object_id.as_str())
        })
        .map(|region| region.object_id.as_str())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PairSurfaceSelector<'a> {
    Auto,
    Face(BoxFaceSelectorIR),
    Marker(&'a str),
}

fn parse_pair_surface_selector(selector: &str) -> Result<PairSurfaceSelector<'_>, String> {
    let selector = selector.trim();
    let lower = selector.to_ascii_lowercase();
    match lower.as_str() {
        "auto" | "auto_facing" => Ok(PairSurfaceSelector::Auto),
        "top" | "axial_cap:top" => Ok(PairSurfaceSelector::Face(BoxFaceSelectorIR::Top)),
        "bottom" | "axial_cap:bottom" => Ok(PairSurfaceSelector::Face(BoxFaceSelectorIR::Bottom)),
        "" | "left" | "right" | "front" | "back" | "x+" | "x-" | "y+" | "y-" | "z+" | "z-" =>
            Err(format!("unsupported interlayer surface selector '{selector}'")),
        _ => {
            if let Some((prefix, name)) = selector.split_once(':') {
                if prefix.eq_ignore_ascii_case("marker") && !name.trim().is_empty() {
                    return Ok(PairSurfaceSelector::Marker(name.trim()));
                }
                return Err(format!("unsupported interlayer surface selector '{selector}'"));
            }
            // Older callers pass a certificate marker name without the marker: prefix.
            Ok(PairSurfaceSelector::Marker(selector))
        }
    }
}

pub(crate) fn resolve_v3_pair_interface<'a>(
    cert: &'a MixedLayerTopologyCertificateV3IR,
    src_obj: &str,
    dst_obj: &str,
    src_sel: &str,
    dst_sel: &str,
    coupling_id: &str,
) -> Result<(&'a InterfaceMarkerV3IR, bool), String> {
    let invalid = |detail: String| format!(
        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM interlayer coupling '{coupling_id}' {detail}"
    );
    let Some(contact) = cert.body_pair_contact(src_obj, dst_obj) else {
        return Err(invalid(format!("has no certified body pair '{src_obj}'/'{dst_obj}'")));
    };
    if contact.contact_state == "touching_conformal" {
        return Err(invalid(format!(
            "forbids touching_conformal pair '{src_obj}'/'{dst_obj}'; use a spacer_coupled or touching_split_interface pair"
        )));
    }
    if !matches!(contact.contact_state.as_str(), "spacer_coupled" | "touching_split_interface") {
        return Err(invalid(format!("has unsupported contact state '{}'", contact.contact_state)));
    }
    let (marker, flipped) =
        resolve_v3_paired_marker(cert, src_obj, dst_obj, src_sel, dst_sel, coupling_id)?;
    if contact.interface_marker_name.as_deref() != Some(marker.marker_name.as_str()) {
        return Err(invalid(format!("marker '{}' is not assigned to body pair '{src_obj}'/'{dst_obj}'", marker.marker_name)));
    }
    Ok((marker, flipped))
}

// A normal metal need not be a magnetic region. Its transport interface
// has facet pairs but no magnetic body-pair record in that case.
pub(crate) fn resolve_v3_paired_marker<'a>(
    cert: &'a MixedLayerTopologyCertificateV3IR,
    src_obj: &str,
    dst_obj: &str,
    src_sel: &str,
    dst_sel: &str,
    coupling_id: &str,
) -> Result<(&'a InterfaceMarkerV3IR, bool), String> {
    let invalid = |detail: String| format!(
        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM interlayer coupling '{coupling_id}' {detail}"
    );
    if src_obj == dst_obj {
        return Err(invalid(format!("cannot connect body '{src_obj}' to itself")));
    }
    let src = parse_pair_surface_selector(src_sel).map_err(&invalid)?;
    let dst = parse_pair_surface_selector(dst_sel).map_err(&invalid)?;
    let explicit_name = match (src, dst) {
        (PairSurfaceSelector::Marker(a), PairSurfaceSelector::Marker(b)) if a != b =>
            return Err(invalid(format!("selects different interface markers '{a}' and '{b}'"))),
        (PairSurfaceSelector::Marker(a), _) | (_, PairSurfaceSelector::Marker(a)) => Some(a),
        _ => None,
    };
    let matches_pair = |marker: &InterfaceMarkerV3IR| -> Option<bool> {
        if !matches!(marker.pairing_kind.as_str(), "matched_facet_pair" | "split_coincident_pair") {
            return None;
        }
        let plus = marker.plus_object_id.as_deref()?;
        if marker.minus_object_id == src_obj && plus == dst_obj {
            Some(false)
        } else if marker.minus_object_id == dst_obj && plus == src_obj {
            Some(true)
        } else {
            None
        }
    };
    let (marker, flipped) = if let Some(name) = explicit_name {
        let marker = cert.interface_marker_by_name(name)
            .ok_or_else(|| invalid(format!("references missing v3 interface marker '{name}'")))?;
        let flipped = matches_pair(marker)
            .ok_or_else(|| invalid(format!("marker '{name}' is not a paired interface connecting '{src_obj}' and '{dst_obj}'")))?;
        (marker, flipped)
    } else {
        let candidates = cert.interface_markers.iter()
            .filter_map(|marker| matches_pair(marker).map(|flipped| (marker, flipped)))
            .collect::<Vec<_>>();
        match candidates.as_slice() {
            [single] => *single,
            [] => return Err(invalid(format!("found no paired v3 interface marker between '{src_obj}' and '{dst_obj}'"))),
            _ => return Err(invalid(format!("is ambiguous across multiple v3 interface markers between '{src_obj}' and '{dst_obj}'; specify the interface marker name explicitly"))),
        }
    };
    if !marker.area_m2.is_finite() || marker.area_m2 <= 0.0
        || marker.facet_pairs.is_empty()
        || marker.facet_pairs.iter().any(|pair| !pair.area_m2.is_finite() || pair.area_m2 <= 0.0)
    {
        return Err(invalid(format!("marker '{}' has zero or invalid paired area", marker.marker_name)));
    }
    let src_z = if flipped { -marker.unit_normal[2] } else { marker.unit_normal[2] };
    for (selector, normal_z) in [(src, src_z), (dst, -src_z)] {
        if let PairSurfaceSelector::Face(face) = selector {
            let matches = match face {
                BoxFaceSelectorIR::Top => normal_z > 1.0e-12,
                BoxFaceSelectorIR::Bottom => normal_z < -1.0e-12,
                _ => false,
            };
            if !matches {
                return Err(invalid(format!("marker '{}' does not match the requested top/bottom faces", marker.marker_name)));
            }
        }
    }
    Ok((marker, flipped))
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

pub(crate) fn normalize_tunnel_conductances(tb: &TunnelBarrierInterfaceIR) -> Option<(f64, f64)> {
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
    let cert_v3 = fem_mixed_certificate_v3(problem);
    let is_fem_m2_1_fp64 = resolved_backend == BackendTarget::Fem
        && problem.backend_policy.execution_precision == ExecutionPrecision::Double
        && cert_v3.is_some();
    let enabled_fem_tunnel_barrier_count = problem
        .tunnel_barriers
        .iter()
        .filter(|tb| tb.enabled && is_fem_supported_barrier_formulation(tb.barrier_formulation))
        .count();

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
                && is_fem_supported_barrier_formulation(tb.barrier_formulation)
            {
                let has_valid_pair = match tb.barrier_formulation {
                    TunnelBarrierFormulationIR::BrokenH1Robin => cert_v3.is_some_and(|c| {
                        c.interface_markers.iter().any(|m| {
                            matches!(
                                m.pairing_kind.as_str(),
                                "split_coincident_pair" | "matched_facet_pair"
                            )
                        })
                    }),
                    TunnelBarrierFormulationIR::VolumetricEffectiveSigma => {
                        cert_v3.is_some_and(|c| {
                            c.interface_markers
                                .iter()
                                .any(|m| m.pairing_kind == "matched_facet_pair")
                                && tb.barrier_thickness_m.is_some_and(|t_tb| {
                                    t_tb.is_finite()
                                        && t_tb > 0.0
                                        && c.spacer_regions.iter().any(|sp| {
                                            sp.spacer_kind == "tunnel_barrier"
                                                && (sp.thickness_m - t_tb).abs()
                                                    <= 1.0e-6 * t_tb.max(1.0e-12)
                                        })
                                })
                        })
                    }
                };
                if enabled_fem_tunnel_barrier_count > 1
                    || !is_fem_m2_1_fp64
                    || !is_fem_m22_coupled_study(&problem.study)
                    || !has_valid_pair
                {
                    let msg = match tb.barrier_formulation {
                        TunnelBarrierFormulationIR::BrokenH1Robin => format!(
                            "{ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}: tunnel_barriers[{idx}] ('{}') broken_h1_robin coupled FEM execution requires FP64 TimeEvolution/Hysteresis/Sweep with a single split_coincident_pair or matched_facet_pair barrier and v3 certificate",
                            tb.id
                        ),
                        TunnelBarrierFormulationIR::VolumetricEffectiveSigma => format!(
                            "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: tunnel_barriers[{idx}] ('{}') volumetric_effective_sigma coupled FEM execution requires FP64 TimeEvolution/Hysteresis/Sweep with a single matched_facet_pair tunnel_barrier spacer matching barrier_thickness_m in the v3 certificate",
                            tb.id
                        ),
                    };
                    errors.push(msg);
                    if forced_gpu {
                        errors.push(format!(
                            "{ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}: forced GPU requested for FEM tunnel barrier without an eligible FP64 coupled FEM plan",
                        ));
                    }
                } else {
                    let is_explicit_euler = problem
                        .study
                        .optional_dynamics()
                        .is_some_and(|dyn_ir| dyn_ir.integrator().eq_ignore_ascii_case("euler"));
                    if !is_fem_m22c_supported_integrator(problem)
                        || (forced_gpu && is_explicit_euler)
                    {
                        errors.push(format!(
                            "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: tunnel_barriers[{idx}] ('{}') FEM broken_h1_robin requires an explicit RK integrator (rk4, rk45, rk23, heun; euler on CPU only; auto for hysteresis/sweeps)",
                            tb.id
                        ));
                        if forced_gpu {
                            errors.push(format!(
                                "{ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}: forced GPU FEM broken_h1_robin requires an explicit GPU RK integrator (rk4, rk45, rk23, heun; auto for hysteresis/sweeps)",
                            ));
                        }
                    }
                    let has_implicit_hyst_probe = matches!(
                        &problem.study,
                        StudyIR::Hysteresis {
                            record_electrical,
                            dc_bias_current,
                            ..
                        } if *record_electrical || *dc_bias_current != 0.0
                    );
                    if !problem.external_circuits.iter().any(|c| c.enabled)
                        && !has_implicit_hyst_probe
                    {
                        if let Err(reason) = prescribed_fem_tunnel_terminal_potentials_v(problem) {
                            errors.push(reason);
                        }
                    }
                    match &tb.surface_selector {
                        SurfaceSelectorIR::MultilayerFacePair {
                            lower_object_id,
                            upper_object_id,
                            axis,
                        } => {
                            if *axis != MultilayerAxisIR::Z {
                                errors.push(format!(
                                    "{ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}: tunnel_barriers[{idx}] ('{}') requires Z-axis multilayer_face_pair",
                                    tb.id
                                ));
                            }
                            if lower_object_id == upper_object_id {
                                errors.push(format!(
                                    "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: tunnel_barriers[{idx}] ('{}') requires two distinct layers",
                                    tb.id
                                ));
                            }
                            for oid in [lower_object_id.as_str(), upper_object_id.as_str()] {
                                if !magnet_or_object_exists(problem, oid) {
                                    errors.push(format!(
                                        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: tunnel_barriers[{idx}] ('{}') references unknown object '{oid}'",
                                        tb.id
                                    ));
                                }
                            }
                        }
                        SurfaceSelectorIR::InterfaceMarker {
                            marker_name,
                            minus_object_id,
                            plus_object_id,
                            ..
                        } => {
                            if minus_object_id == plus_object_id {
                                errors.push(format!(
                                    "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: tunnel_barriers[{idx}] ('{}') interface_marker requires distinct minus/plus objects",
                                    tb.id
                                ));
                            }
                            for oid in [minus_object_id.as_str(), plus_object_id.as_str()] {
                                if !magnet_or_object_exists(problem, oid) {
                                    errors.push(format!(
                                        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: tunnel_barriers[{idx}] ('{}') references unknown object '{oid}'",
                                        tb.id
                                    ));
                                }
                            }
                            if let Some(cert) = cert_v3 {
                                if cert.interface_marker_by_name(marker_name).is_none() {
                                    errors.push(format!(
                                        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: tunnel_barriers[{idx}] ('{}') references missing v3 interface marker '{marker_name}'",
                                        tb.id
                                    ));
                                }
                            }
                        }
                        _ => {
                            errors.push(format!(
                                "{ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}: tunnel_barriers[{idx}] ('{}') requires interface_marker or Z-axis multilayer_face_pair selector",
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
            } else if !is_multilayer_fdm_fp64
                || tb.barrier_formulation != TunnelBarrierFormulationIR::BrokenH1Robin
            {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: tunnel_barriers[{idx}] ('{}') requires multilayer FDM FP64 with broken_h1_robin formulation in Milestone 1.2",
                    tb.id
                ));
            } else {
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
                name,
                definition: Some(def),
                ..
            } if !is_mtj_circuit_antenna_stage_current_transport(problem, name)
                && def.boundaries.iter().any(|boundary| matches!(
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
            if let Err(err) = resolve_circuit_solved_antenna_drive(problem, circ, parsed_fl.as_ref()) {
                errors.push(err);
            }
        }

        if circ.topology == ExternalCircuitTopologyIR::SeriesRectenna {
            if let Err(err) = resolve_circuit_solved_antenna_drive(problem, circ, parsed_fl.as_ref()) {
                errors.push(err);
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
            if resolved_backend == BackendTarget::Fem {
                let is_fem_fp64_coupled = is_fem_m2_1_fp64
                    && enabled_fem_tunnel_barrier_count == 1
                    && is_fem_m22_coupled_study(&problem.study);
                let has_supported_target = enabled_barrier_ids
                    .get(circ.tunnel_barrier_id.as_str())
                    .is_some_and(|tb| is_fem_supported_barrier_formulation(tb.barrier_formulation));
                if problem
                    .problem_meta
                    .runtime_metadata
                    .contains_key("mtj_terminal_potentials_v")
                {
                    errors.push(format!(
                        "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: external_circuits[{idx}] ('{}') duplicates runtime_metadata.mtj_terminal_potentials_v on FEM",
                        circ.id
                    ));
                }
                if !is_fem_fp64_coupled || !has_supported_target {
                    errors.push(format!(
                        "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: external_circuits[{idx}] ('{}') on FEM requires FP64 TimeEvolution/Hysteresis/Sweep with a single broken_h1_robin or volumetric_effective_sigma barrier",
                        circ.id
                    ));
                    if forced_gpu {
                        errors.push(format!(
                            "{ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}: forced GPU requested for FEM ExternalCircuit without an eligible FP64 coupled plan",
                        ));
                    }
                }
            } else if !is_multilayer_fdm_fp64 {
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
            if asset_id.starts_with("voronoi:")
                && !problem
                    .material_field_assets
                    .iter()
                    .any(|asset| asset.asset_id == *asset_id)
            {
                errors.push(format!(
                    "{ERR_MTJ_VORONOI_SAMPLED_FIELD_UNSUPPORTED}: material_parameter_fields[{idx}] Voronoi sampled asset '{asset_id}' requires resolved MaterialFieldAssetIR in problem.material_field_assets",
                ));
            }
        }
    }
    if !problem.voronoi_fields.is_empty()
        && problem.backend_policy.execution_precision == ExecutionPrecision::Single
        && resolved_backend == BackendTarget::Fdm
        && crate::routes_to_fdm_multilayer(problem)
    {
        errors.push(format!(
            "{ERR_MTJ_VORONOI_SAMPLED_FIELD_UNSUPPORTED}: multilayer FDM Voronoi granular fields require Double precision (FP64)",
        ));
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
                if !is_multilayer_fdm_fp64 && !is_fem_m2_1_fp64 {
                    errors.push(format!(
                        "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: electrical hysteresis recording/bias requires multilayer FDM FP64 or FEM FP64",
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
            if !is_multilayer_fdm_fp64 && !is_fem_m2_1_fp64 {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: IvSweep requires multilayer FDM FP64 or FEM FP64",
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
            if !is_multilayer_fdm_fp64 && !is_fem_m2_1_fp64 {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: BiasCurrentSweep requires multilayer FDM FP64 or FEM FP64",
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
            if !is_multilayer_fdm_fp64 && !is_fem_m2_1_fp64 {
                errors.push(format!(
                    "{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: RfFrequencySweep requires multilayer FDM FP64 or FEM FP64",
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

    if has_m1 {
        if resolved_backend == BackendTarget::Fem {
            if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
                errors.push(format!(
                    "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM MTJ interfaces (IEC, EB, iPMA) require FP64 (ExecutionPrecision::Double)",
                ));
            }
            if cert_v3.is_none() {
                errors.push(format!(
                    "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM MTJ interfaces (IEC, EB, iPMA) require a valid mixed_layer_topology_certificate.v3 on fem_domain_mesh_asset.build_report",
                ));
            }
        } else if !is_multilayer_fdm {
            errors.push(format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: Slice M1.1 MTJ interfaces (IEC, EB, iPMA) require the multilayer FDM lane or a mixed_layer_topology_certificate.v3 FEM lane",
            ));
        }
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
        if resolved_backend == BackendTarget::Fem {
            if let Some(cert) = cert_v3 {
                if let SurfaceSelectorIR::InterfaceMarker { marker_name, .. } = &eb.surface_selector
                {
                    if cert.interface_marker_by_name(marker_name).is_none() {
                        errors.push(format!(
                            "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: exchange_bias_interfaces[{idx}] ('{}') references missing v3 interface marker '{marker_name}'",
                            eb.id
                        ));
                    }
                }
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
        if resolved_backend == BackendTarget::Fem {
            if let Some(cert) = cert_v3 {
                if let SurfaceSelectorIR::InterfaceMarker { marker_name, .. } =
                    &ipma.surface_selector
                {
                    if cert.interface_marker_by_name(marker_name).is_none() {
                        errors.push(format!(
                            "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: interfacial_anisotropies[{idx}] ('{}') references missing v3 interface marker '{marker_name}'",
                            ipma.id
                        ));
                    }
                }
            }
        }
        if ipma.vcma_xi != 0.0 {
            let valid_thickness = ipma
                .barrier_thickness
                .is_some_and(|t| t.is_finite() && t > 0.0);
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
            if resolved_backend == BackendTarget::Fem {
                let has_prescribed_voltage =
                    prescribed_fem_vcma_voltage_v(problem, &ipma.id).is_some();
                let m21_static_vcma_ok = is_fem_m2_1_fp64
                    && valid_thickness
                    && ipma.tunnel_barrier_id.is_none()
                    && has_prescribed_voltage;
                let has_coupled_pair = cert_v3.is_some_and(|c| {
                    c.interface_markers.iter().any(|m| {
                        matches!(
                            m.pairing_kind.as_str(),
                            "split_coincident_pair" | "matched_facet_pair"
                        )
                    })
                });
                let m22c_dynamic_vcma_ok = is_fem_m2_1_fp64
                    && valid_thickness
                    && is_fem_m22_coupled_study(&problem.study)
                    && !has_prescribed_voltage
                    && has_coupled_pair
                    && bound_tb
                        .is_some_and(|tb| is_fem_supported_barrier_formulation(tb.barrier_formulation))
                    && target_matches_barrier;
                if !m21_static_vcma_ok && !m22c_dynamic_vcma_ok {
                    errors.push(format!(
                        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: interfacial_anisotropies[{idx}] ('{}') nonzero vcma_xi on FEM requires either M2.1 static prescribed voltage (no tunnel_barrier_id + runtime_metadata.mtj_prescribed_barrier_voltage_v) or FEM FP64 dynamic VCMA bound to a broken_h1_robin or volumetric_effective_sigma tunnel_barrier_id on the split/matched interface",
                        ipma.id
                    ));
                }
            } else {
                if !is_multilayer_fdm_fp64
                    || bound_tb.is_none()
                    || !target_matches_barrier
                    || !valid_thickness
                {
                    errors.push(format!(
                        "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: interfacial_anisotropies[{idx}] ('{}') nonzero vcma_xi requires multilayer FDM FP64, barrier_thickness > 0, and a matching enabled tunnel_barrier_id on the same layer interface",
                        ipma.id
                    ));
                }
            }
        }
    }

    for (idx, coupling) in problem.couplings.iter().enumerate() {
        if !coupling.enabled || coupling.kind != CouplingKindIR::InterlayerExchange {
            continue;
        }
        if !coupling.parameters.is_iec() {
            errors.push(format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: couplings[{idx}] ('{}') must carry interlayer_exchange parameters",
                coupling.coupling_id
            ));
            continue;
        };
        let (
            CouplingEndpointIR::Surface {
                object: src,
                selector: src_sel,
            },
            CouplingEndpointIR::Surface {
                object: dst,
                selector: dst_sel,
            },
        ) = (&coupling.source, &coupling.target)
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
            continue;
        }
        if resolved_backend == BackendTarget::Fem {
            if let Some(cert) = cert_v3 {
                match (
                    resolve_v3_object_id(problem, cert, src),
                    resolve_v3_object_id(problem, cert, dst),
                ) {
                    (Some(src_obj), Some(dst_obj)) => {
                        if let Err(err) = resolve_v3_pair_interface(
                            cert,
                            src_obj,
                            dst_obj,
                            src_sel,
                            dst_sel,
                            &coupling.coupling_id,
                        ) {
                            errors.push(err);
                        }
                    }
                    _ => errors.push(format!(
                        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: couplings[{idx}] ('{}') endpoints ('{src}' / '{dst}') do not resolve to certified v3 magnetic_regions",
                        coupling.coupling_id
                    )),
                }
            }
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

// A physical IEC spacer is a conductor. The tunnel-only charge solvers
// currently omit its volume, so admitting a connected pair changes resistance.
fn physical_iec_endpoints(c: &fullmag_ir::CouplingIR) -> Option<(&str, &str)> {
    if !c.enabled || c.kind != CouplingKindIR::InterlayerExchange {
        return None;
    }
    let binding = match &c.parameters {
        fullmag_ir::CouplingParametersIR::InterlayerExchange { binding, .. } => binding.as_ref()?,
        fullmag_ir::CouplingParametersIR::InterlayerExchangeTable { binding, .. } => binding,
        _ => return None,
    };
    binding.spacer.as_ref()?;
    match (&c.source, &c.target) {
        (CouplingEndpointIR::Surface { object: a, .. }, CouplingEndpointIR::Surface { object: b, .. }) =>
            Some((a, b)),
        _ => None,
    }
}

fn unsupported_transport_spacer(id: &str, coupling: &str) -> String {
    format!("{ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}: tunnel barrier '{id}' and physical IEC spacer on coupling '{coupling}' require a conductive spacer in the charge domain; the tunnel-only solver does not support metallic_ohmic spacers")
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

/// Resolve enabled Slice M1.1 MTJ interfaces onto concrete multilayer FDM cell indices and face areas.
pub fn resolve_fdm_multilayer_mtj_interfaces(
    problem: &ProblemIR,
    layers: &[FdmLayerPlanIR],
) -> Result<ResolvedFdmMultilayerMtjInterfaces, PlanError> {
    let mut errors = Vec::new();
    let mut resolved = ResolvedFdmMultilayerMtjInterfaces::default();
    let mut seen_iec_pairs = BTreeMap::<(usize, usize), String>::new();
    let mut seen_eb_layers = BTreeMap::<u32, String>::new();

    for coupling in &problem.couplings {
        if !coupling.enabled || coupling.kind != CouplingKindIR::InterlayerExchange {
            continue;
        }
        if !coupling.parameters.is_iec() {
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
        let face = |selector: &str, expected: BoxFaceSelectorIR| -> Result<BoxFaceSelectorIR, String> {
            match parse_pair_surface_selector(selector).map_err(|detail| format!(
                "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: interlayer coupling '{}' {detail}",
                coupling.coupling_id
            ))? {
                PairSurfaceSelector::Auto => Ok(expected),
                PairSurfaceSelector::Face(actual) if actual == expected => Ok(actual),
                _ => Err(format!(
                    "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: interlayer coupling '{}' selector '{selector}' does not select the facing Z cap",
                    coupling.coupling_id
                )),
            }
        };
        let (lower_face, upper_face) = match (
            face(lower_sel, BoxFaceSelectorIR::Top),
            face(upper_sel, BoxFaceSelectorIR::Bottom),
        ) {
            (Ok(lower), Ok(upper)) => (lower, upper),
            (Err(err), _) | (_, Err(err)) => {
                errors.push(err);
                continue;
            }
        };

        match resolve_z_facing_pair_cells(
            &layers[lower_idx],
            &layers[upper_idx],
            lower_face,
            upper_face,
        ) {
            Ok((lower_cell_ids, upper_cell_ids, face_areas_m2)) => {
                let pair_key = (lower_idx, upper_idx);
                if let Some(previous) = seen_iec_pairs.get(&pair_key) {
                    errors.push(format!(
                        "{ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED}: duplicate interlayer coupling '{}' for layers '{}'/'{}' already coupled by '{previous}'",
                        coupling.coupling_id, layers[lower_idx].object_id, layers[upper_idx].object_id
                    ));
                    continue;
                }
                seen_iec_pairs.insert(pair_key, coupling.coupling_id.clone());
                let (j1, j2, spacer, local_samples) = crate::iec_spacer::coefficients(
                    problem, coupling, &face_areas_m2, None,
                    crate::iec_spatial::Interface::Fdm {
                        layers: [&layers[lower_idx], &layers[upper_idx]],
                        ids: [&lower_cell_ids, &upper_cell_ids],
                    },
                )?;
                resolved
                    .interlayer_couplings
                    .push(ResolvedFdmInterlayerCouplingIR {
                        local_samples,
                        spacer,
                        coupling_id: coupling.coupling_id.clone(),
                        lower_layer_index: lower_idx as u32,
                        upper_layer_index: upper_idx as u32,
                        lower_cell_ids,
                        upper_cell_ids,
                        face_areas_m2,
                        j1_j_per_m2: j1,
                        j2_j_per_m2: j2,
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

    if !enabled_barriers.is_empty() && !crate::spin_transport::is_fdm_multilayer_tier2_request(problem) {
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

        // The FDM charge stack connects adjacent magnetic layers. A physical
        // spacer between such layers must not be silently collapsed.
        for coupling in &problem.couplings {
            let Some((a, b)) = physical_iec_endpoints(coupling) else { continue };
            let (Ok(ai), Ok(bi)) = (find_layer_index(layers, a), find_layer_index(layers, b)) else { continue };
            if mag_to_charge[ai].abs_diff(mag_to_charge[bi]) == 1 {
                return Err(PlanError { reasons: vec![unsupported_transport_spacer(
                    &enabled_barriers[0].id, &coupling.coupling_id,
                )] });
            }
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
            let solved_drive =
                match resolve_circuit_solved_antenna_drive(problem, circ, parsed_fl.as_ref()) {
                    Ok(drive) => drive,
                    Err(err) => {
                        errors.push(err);
                        None
                    }
                };
            if let Some(strip) = parsed_fl.as_ref().and_then(|fl| fl.analytic_strip.as_ref()) {
                field_line_basis = Some(ResolvedFdmMtjFieldLineBasisIR::AnalyticStrip(
                    strip.clone(),
                ));
            } else if let Some(drive) = solved_drive {
                field_line_basis = Some(ResolvedFdmMtjFieldLineBasisIR::SolvedAntennaDrive {
                    drive_id: drive.id.clone(),
                    projection_ref: drive.projection_ref.clone(),
                    port_mode_id: drive.port_mode_id.clone(),
                    projected_per_layer_m_inv: None,
                });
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
            let (field_line_ext_current_a, field_line_ext_envelope) =
                resolve_circuit_field_line_external_drive(
                    circ.topology,
                    parsed_fl.as_ref(),
                    solved_drive,
                );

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
                let dc_bias = match &problem.study {
                    StudyIR::Hysteresis {
                        dc_bias_current, ..
                    } => *dc_bias_current,
                    _ => 0.0,
                };
                resolved_circuit = Some(implicit_hysteresis_4t_probe(
                    resolved_barriers[0].id.clone(),
                    dc_bias,
                ));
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
            name,
            conductivity_s_per_m,
            definition,
            ..
        } = module
        else {
            continue;
        };
        if is_mtj_circuit_antenna_stage_current_transport(problem, name) {
            continue;
        }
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

struct ResolvedV3SingleSurface {
    marker_name: String,
    target_object_id: String,
    target_body_marker: u32,
    facet_nodes: Vec<[u32; 3]>,
    facet_areas_m2: Vec<f64>,
    interface_topology_digest: String,
}

fn fem_triangle_area_m2(mesh: &MeshIR, nodes: [u32; 3]) -> Result<f64, String> {
    let a = mesh
        .nodes
        .get(nodes[0] as usize)
        .copied()
        .ok_or_else(|| format!("FEM MTJ facet references missing node {}", nodes[0]))?;
    let b = mesh
        .nodes
        .get(nodes[1] as usize)
        .copied()
        .ok_or_else(|| format!("FEM MTJ facet references missing node {}", nodes[1]))?;
    let c = mesh
        .nodes
        .get(nodes[2] as usize)
        .copied()
        .ok_or_else(|| format!("FEM MTJ facet references missing node {}", nodes[2]))?;
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let cross = [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ];
    let area = 0.5 * (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
    if !area.is_finite() || area <= 0.0 {
        return Err(format!(
            "FEM MTJ facet {:?} has non-positive or non-finite area",
            nodes
        ));
    }
    Ok(area)
}

fn fem_body_nodes_and_bounds(
    mesh: &MeshIR,
    body_marker: u32,
) -> Result<(BTreeSet<u32>, [f64; 3], [f64; 3]), String> {
    let mut nodes = BTreeSet::new();
    for (ordinal, &marker) in mesh.element_markers.iter().enumerate() {
        if marker != body_marker {
            continue;
        }
        if let Some(cell_nodes) = mesh.cells.item_nodes(ordinal) {
            nodes.extend(cell_nodes.iter().copied());
        }
    }
    let Some(&first) = nodes.iter().next() else {
        return Err(format!(
            "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: body_marker {body_marker} has no nodes in packed FEM mesh"
        ));
    };
    let mut bmin = mesh.nodes[first as usize];
    let mut bmax = bmin;
    for &node in &nodes {
        let pt = mesh.nodes[node as usize];
        for axis in 0..3 {
            bmin[axis] = bmin[axis].min(pt[axis]);
            bmax[axis] = bmax[axis].max(pt[axis]);
        }
    }
    Ok((nodes, bmin, bmax))
}

fn facets_lie_on_axis_plane(
    mesh: &MeshIR,
    tris: &[[u32; 3]],
    axis: usize,
    target_coord: f64,
    tol: f64,
) -> bool {
    !tris.is_empty()
        && tris.iter().all(|tri| {
            tri.iter().all(|&n| {
                mesh.nodes
                    .get(n as usize)
                    .is_some_and(|p| (p[axis] - target_coord).abs() <= tol)
            })
        })
}

fn resolve_v3_single_surface(
    problem: &ProblemIR,
    cert: &MixedLayerTopologyCertificateV3IR,
    mesh: &MeshIR,
    selector: &SurfaceSelectorIR,
    context_id: &str,
) -> Result<ResolvedV3SingleSurface, String> {
    let region_by_object: BTreeMap<&str, u32> = cert
        .magnetic_regions
        .iter()
        .map(|r| (r.object_id.as_str(), r.body_marker))
        .collect();

    match selector {
        SurfaceSelectorIR::InterfaceMarker {
            marker_name,
            minus_object_id,
            ..
        } => {
            let Some(marker) = cert.interface_marker_by_name(marker_name) else {
                return Err(format!(
                    "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM MTJ interface '{context_id}' references missing v3 interface marker '{marker_name}'"
                ));
            };
            let req_obj = resolve_v3_object_id(problem, cert, minus_object_id).ok_or_else(|| {
                format!(
                    "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM MTJ interface '{context_id}' target object '{minus_object_id}' does not match any v3 region"
                )
            })?;
            if matches!(
                marker.pairing_kind.as_str(),
                "single_sided" | "conformal_shared"
            ) {
                let valid_target = marker.minus_object_id == req_obj
                    || marker.plus_object_id.as_deref() == Some(req_obj);
                if !valid_target {
                    return Err(format!(
                        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM MTJ interface '{context_id}' marker '{marker_name}' does not belong to '{req_obj}'"
                    ));
                }
                let body_marker = *region_by_object.get(req_obj).ok_or_else(|| {
                    format!(
                        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: missing body_marker for '{req_obj}'"
                    )
                })?;
                let facet_nodes = marker
                    .single_sided_facets
                    .iter()
                    .map(|f| f.nodes)
                    .collect::<Vec<_>>();
                let facet_areas_m2 = marker
                    .single_sided_facets
                    .iter()
                    .map(|f| f.area_m2)
                    .collect::<Vec<_>>();
                if facet_nodes.is_empty() {
                    return Err(format!(
                        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM MTJ interface '{context_id}' marker '{marker_name}' has no facets"
                    ));
                }
                Ok(ResolvedV3SingleSurface {
                    marker_name: marker.marker_name.clone(),
                    target_object_id: req_obj.to_string(),
                    target_body_marker: body_marker,
                    facet_nodes,
                    facet_areas_m2,
                    interface_topology_digest: marker.interface_topology_digest.clone(),
                })
            } else if marker.minus_object_id == req_obj {
                let body_marker = *region_by_object.get(req_obj).ok_or_else(|| {
                    format!(
                        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: missing body_marker for '{req_obj}'"
                    )
                })?;
                let facet_nodes = marker
                    .facet_pairs
                    .iter()
                    .map(|p| p.minus_nodes)
                    .collect::<Vec<_>>();
                let facet_areas_m2 = marker
                    .facet_pairs
                    .iter()
                    .map(|p| p.area_m2)
                    .collect::<Vec<_>>();
                Ok(ResolvedV3SingleSurface {
                    marker_name: marker.marker_name.clone(),
                    target_object_id: req_obj.to_string(),
                    target_body_marker: body_marker,
                    facet_nodes,
                    facet_areas_m2,
                    interface_topology_digest: marker.interface_topology_digest.clone(),
                })
            } else if marker.plus_object_id.as_deref() == Some(req_obj) {
                let body_marker = *region_by_object.get(req_obj).ok_or_else(|| {
                    format!(
                        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: missing body_marker for '{req_obj}'"
                    )
                })?;
                let facet_nodes = marker
                    .facet_pairs
                    .iter()
                    .map(|p| p.plus_nodes)
                    .collect::<Vec<_>>();
                let facet_areas_m2 = marker
                    .facet_pairs
                    .iter()
                    .map(|p| p.area_m2)
                    .collect::<Vec<_>>();
                Ok(ResolvedV3SingleSurface {
                    marker_name: marker.marker_name.clone(),
                    target_object_id: req_obj.to_string(),
                    target_body_marker: body_marker,
                    facet_nodes,
                    facet_areas_m2,
                    interface_topology_digest: marker.interface_topology_digest.clone(),
                })
            } else {
                Err(format!(
                    "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM MTJ interface '{context_id}' marker '{marker_name}' does not reference '{req_obj}'"
                ))
            }
        }
        SurfaceSelectorIR::AxialCap { object_id, cap } => {
            let face = match cap {
                AxialCapSelectorIR::Top => BoxFaceSelectorIR::Top,
                AxialCapSelectorIR::Bottom => BoxFaceSelectorIR::Bottom,
            };
            resolve_v3_cap_or_box_face(problem, cert, mesh, object_id, face, context_id)
        }
        SurfaceSelectorIR::BoxFace { object_id, face } => {
            resolve_v3_cap_or_box_face(problem, cert, mesh, object_id, *face, context_id)
        }
        SurfaceSelectorIR::MultilayerFacePair { .. } => Err(format!(
            "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM MTJ single-sided interface '{context_id}' does not accept multilayer_face_pair; use interface_marker, axial_cap, or box_face"
        )),
    }
}

fn resolve_v3_cap_or_box_face(
    problem: &ProblemIR,
    cert: &MixedLayerTopologyCertificateV3IR,
    mesh: &MeshIR,
    object_id: &str,
    face: BoxFaceSelectorIR,
    context_id: &str,
) -> Result<ResolvedV3SingleSurface, String> {
    let target_obj = resolve_v3_object_id(problem, cert, object_id).ok_or_else(|| {
        format!(
            "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM MTJ interface '{context_id}' target object '{object_id}' does not match any v3 region"
        )
    })?;
    let body_marker = cert
        .magnetic_regions
        .iter()
        .find(|r| r.object_id == target_obj)
        .map(|r| r.body_marker)
        .ok_or_else(|| {
            format!(
                "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: missing body_marker for '{target_obj}'"
            )
        })?;
    let (axis, is_max, normal, face_tag) = match face {
        BoxFaceSelectorIR::Left => (0usize, false, [-1.0, 0.0, 0.0], "left"),
        BoxFaceSelectorIR::Right => (0usize, true, [1.0, 0.0, 0.0], "right"),
        BoxFaceSelectorIR::Front => (1usize, false, [0.0, -1.0, 0.0], "front"),
        BoxFaceSelectorIR::Back => (1usize, true, [0.0, 1.0, 0.0], "back"),
        BoxFaceSelectorIR::Bottom => (2usize, false, [0.0, 0.0, -1.0], "bottom"),
        BoxFaceSelectorIR::Top => (2usize, true, [0.0, 0.0, 1.0], "top"),
    };
    let (body_nodes, bmin, bmax) = fem_body_nodes_and_bounds(mesh, body_marker)?;
    let target_coord = if is_max { bmax[axis] } else { bmin[axis] };
    let extent = (bmax[axis] - bmin[axis]).abs().max(1.0e-12);
    let tol = (1.0e-6 * extent).max(1.0e-14);

    // Prefer an explicit certified v3 interface marker matching this cap/face.
    for marker in &cert.interface_markers {
        if matches!(
            marker.pairing_kind.as_str(),
            "single_sided" | "conformal_shared"
        ) && (marker.minus_object_id == target_obj
            || marker.plus_object_id.as_deref() == Some(target_obj))
        {
            let tris = marker
                .single_sided_facets
                .iter()
                .map(|f| f.nodes)
                .collect::<Vec<_>>();
            if facets_lie_on_axis_plane(mesh, &tris, axis, target_coord, tol) {
                let areas = marker
                    .single_sided_facets
                    .iter()
                    .map(|f| f.area_m2)
                    .collect::<Vec<_>>();
                return Ok(ResolvedV3SingleSurface {
                    marker_name: marker.marker_name.clone(),
                    target_object_id: target_obj.to_string(),
                    target_body_marker: body_marker,
                    facet_nodes: tris,
                    facet_areas_m2: areas,
                    interface_topology_digest: marker.interface_topology_digest.clone(),
                });
            }
        } else if marker.minus_object_id == target_obj {
            let tris = marker
                .facet_pairs
                .iter()
                .map(|p| p.minus_nodes)
                .collect::<Vec<_>>();
            if facets_lie_on_axis_plane(mesh, &tris, axis, target_coord, tol) {
                let areas = marker
                    .facet_pairs
                    .iter()
                    .map(|p| p.area_m2)
                    .collect::<Vec<_>>();
                return Ok(ResolvedV3SingleSurface {
                    marker_name: marker.marker_name.clone(),
                    target_object_id: target_obj.to_string(),
                    target_body_marker: body_marker,
                    facet_nodes: tris,
                    facet_areas_m2: areas,
                    interface_topology_digest: marker.interface_topology_digest.clone(),
                });
            }
        } else if marker.plus_object_id.as_deref() == Some(target_obj) {
            let tris = marker
                .facet_pairs
                .iter()
                .map(|p| p.plus_nodes)
                .collect::<Vec<_>>();
            if facets_lie_on_axis_plane(mesh, &tris, axis, target_coord, tol) {
                let areas = marker
                    .facet_pairs
                    .iter()
                    .map(|p| p.area_m2)
                    .collect::<Vec<_>>();
                return Ok(ResolvedV3SingleSurface {
                    marker_name: marker.marker_name.clone(),
                    target_object_id: target_obj.to_string(),
                    target_body_marker: body_marker,
                    facet_nodes: tris,
                    facet_areas_m2: areas,
                    interface_topology_digest: marker.interface_topology_digest.clone(),
                });
            }
        }
    }

    // Fallback to certified packed Tri3 facets on the requested cap/face of the body.
    let mut matched = Vec::<(u64, [u32; 3], f64, u32)>::new();
    for facet in mesh.facets.iter() {
        if facet.facet_type != FemFacetTypeIR::Tri3 || facet.nodes.len() != 3 {
            continue;
        }
        let tri = [facet.nodes[0], facet.nodes[1], facet.nodes[2]];
        if !tri.iter().all(|n| body_nodes.contains(n)) {
            continue;
        }
        if !tri.iter().all(|&n| {
            mesh.nodes
                .get(n as usize)
                .is_some_and(|p| (p[axis] - target_coord).abs() <= tol)
        }) {
            continue;
        }
        let area = fem_triangle_area_m2(mesh, tri)?;
        let marker_val = mesh
            .boundary_markers
            .get(facet.ordinal)
            .copied()
            .unwrap_or(cert.interface_marker);
        matched.push((facet.global_ordinal, tri, area, marker_val));
    }
    if matched.is_empty() {
        return Err(format!(
            "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM MTJ interface '{context_id}' cap/face '{face_tag}' on '{target_obj}' matched zero Tri3 facets"
        ));
    }
    matched.sort_by_key(|entry| entry.0);
    let marker_name = format!("{target_obj}:cap_{face_tag}");
    let facet_marker = matched[0].3;
    let total_area: f64 = matched.iter().map(|entry| entry.2).sum();
    let single_sided_facets = matched
        .iter()
        .map(|&(go, nodes, area_m2, _)| InterfaceSingleFacetV3IR {
            facet_global_ordinal: go,
            nodes,
            area_m2,
        })
        .collect::<Vec<_>>();
    let synthetic_marker = InterfaceMarkerV3IR {
        marker_name: marker_name.clone(),
        minus_facet_marker: facet_marker,
        plus_facet_marker: None,
        minus_object_id: target_obj.to_string(),
        plus_object_id: None,
        unit_normal: normal,
        pairing_kind: "single_sided".to_string(),
        facet_count: single_sided_facets.len() as u64,
        area_m2: total_area,
        max_in_plane_offset_m: 0.0,
        facet_pairs: Vec::new(),
        single_sided_facets,
        interface_topology_digest: String::new(),
    };
    let digest = fullmag_ir::mixed_v3_interface_marker_digest(&synthetic_marker)?;
    Ok(ResolvedV3SingleSurface {
        marker_name,
        target_object_id: target_obj.to_string(),
        target_body_marker: body_marker,
        facet_nodes: matched.iter().map(|entry| entry.1).collect(),
        facet_areas_m2: matched.iter().map(|entry| entry.2).collect(),
        interface_topology_digest: digest,
    })
}

fn build_fem_mtj_dg0_material_fields(
    problem: &ProblemIR,
    mesh: &MeshIR,
    cert: Option<&MixedLayerTopologyCertificateV3IR>,
    object_segments: &[FemObjectSegmentIR],
    magnet_materials: &BTreeMap<String, MaterialIR>,
) -> Result<(Option<Vec<f64>>, Option<Vec<f64>>), String> {
    let element_count = mesh.cell_count();
    if element_count == 0 || mesh.element_markers.len() != element_count {
        return Ok((None, None));
    }
    let has_dg0_region = cert.is_some_and(|c| {
        c.magnetic_regions
            .iter()
            .any(|region| region.material_basis == "element_dg0")
    });
    let mut distinct_ms = BTreeSet::<u64>::new();
    let mut distinct_a = BTreeSet::<u64>::new();
    for mat in magnet_materials.values() {
        distinct_ms.insert(mat.saturation_magnetisation.to_bits());
        distinct_a.insert(mat.exchange_stiffness.to_bits());
    }
    let heterogeneous = distinct_ms.len() > 1 || distinct_a.len() > 1;
    if !has_dg0_region && !heterogeneous {
        return Ok((None, None));
    }

    let lookup_material = |target: &str| -> Option<&MaterialIR> {
        if let Some(mat) = magnet_materials.get(target) {
            return Some(mat);
        }
        let magnet = problem.magnets.iter().find(|m| {
            m.name == target
                || m.object_id.as_deref() == Some(target)
                || problem
                    .regions
                    .iter()
                    .any(|r| r.name == m.region && r.geometry == target)
        })?;
        magnet_materials.get(&magnet.name).or_else(|| {
            problem
                .materials
                .iter()
                .find(|mat| mat.name == magnet.material)
        })
    };

    let mut ms_field = vec![0.0_f64; element_count];
    let mut a_field = vec![0.0_f64; element_count];
    if let Some(c) = cert {
        let has_tier2_spin_transport = problem.spin_transport_modules.iter().any(|module| {
            module.solver.operator_version
                == crate::spin_transport::FEM_TIER2_BROKEN_H1_OPERATOR_VERSION
        });
        let mut mat_by_marker = BTreeMap::<u32, &MaterialIR>::new();
        for region in &c.magnetic_regions {
            if let Some(mat) = lookup_material(&region.object_id) {
                mat_by_marker.insert(region.body_marker, mat);
                continue;
            }
            let is_tier2_nm = has_tier2_spin_transport
                && c.body_material_fields
                    .iter()
                    .find(|field| field.object_id == region.object_id)
                    .and_then(|field| field.values.get("Ms"))
                    .and_then(|value| value.as_f64())
                    == Some(0.0);
            if is_tier2_nm {
                continue;
            }
            return Err(format!(
                "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: cannot resolve material for v3 region '{}'",
                region.object_id
            ));
        }
        for (ordinal, &marker) in mesh.element_markers.iter().enumerate() {
            if let Some(mat) = mat_by_marker.get(&marker) {
                ms_field[ordinal] = mat.saturation_magnetisation;
                a_field[ordinal] = mat.exchange_stiffness;
            }
        }
    } else {
        for segment in object_segments {
            if segment.object_id == crate::mesh::AIR_OBJECT_SEGMENT_ID {
                continue;
            }
            let Some(mat) = lookup_material(&segment.object_id) else {
                continue;
            };
            let start = segment.element_start as usize;
            let end = start
                .saturating_add(segment.element_count as usize)
                .min(element_count);
            for ordinal in start..end {
                ms_field[ordinal] = mat.saturation_magnetisation;
                a_field[ordinal] = mat.exchange_stiffness;
            }
        }
    }
    Ok((Some(ms_field), Some(a_field)))
}

/// Resolve enabled Milestone 2.1 MTJ interfaces (IEC, EB, iPMA/VCMA) and sharp DG0
/// multi-material arrays onto packed FEM mesh facets/elements using the certified
/// `mixed_layer_topology_certificate.v3`.
pub fn resolve_fem_mtj_interfaces(
    problem: &ProblemIR,
    mesh: &MeshIR,
    build_report: Option<&FemSharedDomainBuildReportIR>,
    object_segments: &[FemObjectSegmentIR],
    magnet_materials: &BTreeMap<String, MaterialIR>,
) -> Result<Option<ResolvedFemMtjInterfacesIR>, PlanError> {
    let cert_v3 = build_report.and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref());
    let has_interfaces = has_mtj_m1_fdm_interfaces(problem);

    let mut errors = Vec::new();
    let mut resolved = ResolvedFemMtjInterfacesIR::default();

    if has_interfaces {
        let Some(cert) = cert_v3 else {
            return Err(PlanError {
                reasons: vec![format!(
                    "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM MTJ interface resolution requires a packed mixed_layer_topology_certificate.v3"
                )],
            });
        };
        let body_marker_by_object: BTreeMap<&str, u32> = cert
            .magnetic_regions
            .iter()
            .map(|r| (r.object_id.as_str(), r.body_marker))
            .collect();

        let mut seen_iec_markers = BTreeMap::<String, String>::new();
        for coupling in &problem.couplings {
            if !coupling.enabled || coupling.kind != CouplingKindIR::InterlayerExchange {
                continue;
            }
            if !coupling.parameters.is_iec() {
                continue;
            };
            let (
                CouplingEndpointIR::Surface {
                    object: src,
                    selector: src_sel,
                },
                CouplingEndpointIR::Surface {
                    object: dst,
                    selector: dst_sel,
                },
            ) = (&coupling.source, &coupling.target)
            else {
                errors.push(format!(
                    "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM coupling '{}' requires surface endpoints",
                    coupling.coupling_id
                ));
                continue;
            };
            let (Some(src_obj), Some(dst_obj)) = (
                resolve_v3_object_id(problem, cert, src),
                resolve_v3_object_id(problem, cert, dst),
            ) else {
                errors.push(format!(
                    "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM coupling '{}' endpoints ('{src}' / '{dst}') do not resolve to v3 regions",
                    coupling.coupling_id
                ));
                continue;
            };
            match resolve_v3_pair_interface(
                cert,
                src_obj,
                dst_obj,
                src_sel,
                dst_sel,
                &coupling.coupling_id,
            ) {
                Ok((marker, _flipped)) => {
                    if let Some(previous) = seen_iec_markers.get(&marker.marker_name) {
                        errors.push(format!(
                            "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: duplicate interlayer coupling '{}' on marker '{}' already coupled by '{previous}'",
                            coupling.coupling_id, marker.marker_name
                        ));
                        continue;
                    }
                    seen_iec_markers.insert(marker.marker_name.clone(), coupling.coupling_id.clone());
                    let plus_obj = match marker.plus_object_id.as_deref() {
                        Some(id) => id,
                        None => {
                            errors.push(format!(
                                "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM interface '{}' is missing plus_object_id",
                                marker.marker_name
                            ));
                            continue;
                        }
                    };
                    let (Some(&minus_body_marker), Some(&plus_body_marker)) = (
                        body_marker_by_object.get(marker.minus_object_id.as_str()),
                        body_marker_by_object.get(plus_obj),
                    ) else {
                        errors.push(format!(
                            "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM interface '{}' body markers could not be resolved",
                            marker.marker_name
                        ));
                        continue;
                    };
                    let minus_facet_nodes = marker
                        .facet_pairs
                        .iter()
                        .map(|p| p.minus_nodes)
                        .collect::<Vec<_>>();
                    let plus_facet_nodes = marker
                        .facet_pairs
                        .iter()
                        .map(|p| p.plus_nodes)
                        .collect::<Vec<_>>();
                    let facet_areas_m2 = marker
                        .facet_pairs
                        .iter()
                        .map(|p| p.area_m2)
                        .collect::<Vec<_>>();
                    let (j1, j2, spacer, local_samples) = crate::iec_spacer::coefficients(
                        problem, coupling, &facet_areas_m2, Some((cert, &marker.marker_name)),
                        crate::iec_spatial::Interface::Fem {
                            mesh, minus: &minus_facet_nodes, plus: &plus_facet_nodes,
                        },
                    )?;
                    resolved
                        .interlayer_couplings
                        .push(ResolvedFemInterlayerCouplingIR {
                            local_samples,
                            spacer,
                            coupling_id: coupling.coupling_id.clone(),
                            marker_name: marker.marker_name.clone(),
                            minus_object_id: marker.minus_object_id.clone(),
                            plus_object_id: plus_obj.to_string(),
                            minus_body_marker,
                            plus_body_marker,
                            unit_normal: marker.unit_normal,
                            minus_facet_nodes,
                            plus_facet_nodes,
                            facet_areas_m2,
                            j1_j_per_m2: j1,
                            j2_j_per_m2: j2,
                            interface_topology_digest: marker.interface_topology_digest.clone(),
                        });
                }
                Err(err) => errors.push(err),
            }
        }

        for eb in &problem.exchange_bias_interfaces {
            if !eb.enabled {
                continue;
            }
            let surface = match resolve_v3_single_surface(
                problem,
                cert,
                mesh,
                &eb.surface_selector,
                &eb.id,
            ) {
                Ok(s) => s,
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
            resolved
                .exchange_bias_interfaces
                .push(ResolvedFemExchangeBiasIR {
                    id: eb.id.clone(),
                    marker_name: surface.marker_name,
                    target_object_id: surface.target_object_id,
                    target_body_marker: surface.target_body_marker,
                    facet_nodes: surface.facet_nodes,
                    facet_areas_m2: surface.facet_areas_m2,
                    j_eb_j_per_m2: eb.j_eb,
                    k_rot_j_per_m2: eb.k_rot,
                    direction_unit,
                    interface_topology_digest: surface.interface_topology_digest,
                });
        }

        for ipma in &problem.interfacial_anisotropies {
            if !ipma.enabled {
                continue;
            }
            let surface = match resolve_v3_single_surface(
                problem,
                cert,
                mesh,
                &ipma.surface_selector,
                &ipma.id,
            ) {
                Ok(s) => s,
                Err(err) => {
                    errors.push(err);
                    continue;
                }
            };
            let normal_unit = match normalize_unit_vec3(ipma.normal, &ipma.id) {
                Ok(dir) => dir,
                Err(err) => {
                    errors.push(err);
                    continue;
                }
            };
            let prescribed_delta_phi_v = if ipma.vcma_xi != 0.0 && ipma.tunnel_barrier_id.is_none() {
                prescribed_fem_vcma_voltage_v(problem, &ipma.id)
            } else {
                None
            };
            resolved
                .interfacial_anisotropies
                .push(ResolvedFemInterfacialAnisotropyIR {
                    id: ipma.id.clone(),
                    marker_name: surface.marker_name,
                    target_object_id: surface.target_object_id,
                    target_body_marker: surface.target_body_marker,
                    facet_nodes: surface.facet_nodes,
                    facet_areas_m2: surface.facet_areas_m2,
                    k_s_j_per_m2: ipma.k_s,
                    vcma_xi_j_per_v_m: ipma.vcma_xi,
                    barrier_thickness_m: ipma.barrier_thickness,
                    prescribed_delta_phi_v,
                    tunnel_barrier_id: ipma.tunnel_barrier_id.clone(),
                    normal_unit,
                    interface_topology_digest: surface.interface_topology_digest,
                });
        }
    }

    if cert_v3.is_some() {
        match build_fem_mtj_dg0_material_fields(
            problem,
            mesh,
            cert_v3,
            object_segments,
            magnet_materials,
        ) {
            Ok((ms_field, a_field)) => {
                resolved.ms_element_field = ms_field;
                resolved.a_element_field = a_field;
            }
            Err(err) => errors.push(err),
        }
    }

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }
    if resolved.is_empty() {
        Ok(None)
    } else {
        Ok(Some(resolved))
    }
}

fn resolve_magnet_name_for_v3_object<'a>(problem: &'a ProblemIR, object_id: &'a str) -> &'a str {
    problem
        .magnets
        .iter()
        .find(|m| m.object_id.as_deref() == Some(object_id) || m.name == object_id)
        .map(|m| m.name.as_str())
        .unwrap_or(object_id)
}

/// Resolve enabled Milestone 2.2a FEM broken-$H^1$ Robin tunnel-barrier steady charge transport
/// onto a packed `split_coincident_pair` mesh and `mixed_layer_topology_certificate.v3`.
///
/// Public coupled FEM execution remains gated by `ERR_MTJ_BROKEN_H1_UNIMPLEMENTED` until M2.2c;
/// this helper produces the standalone steady charge oracle descriptor without altering `plan()`.
pub fn resolve_fem_mtj_tunnel_transport(
    problem: &ProblemIR,
    mesh: &MeshIR,
    cert: &MixedLayerTopologyCertificateV3IR,
) -> Result<Option<ResolvedFemMtjTransportIR>, PlanError> {
    let active: Vec<&TunnelBarrierInterfaceIR> = problem
        .tunnel_barriers
        .iter()
        .filter(|tb| tb.enabled && is_fem_supported_barrier_formulation(tb.barrier_formulation))
        .collect();
    if active.is_empty() {
        return Ok(None);
    }
    if active.len() > 1 {
        return Err(PlanError {
            reasons: vec![format!(
                "{ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}: FEM tunnel transport supports a single active tunnel barrier, found {}",
                active.len()
            )],
        });
    }

    let tb = active[0];
    let (raw_minus, raw_plus, src_sel) = match &tb.surface_selector {
        SurfaceSelectorIR::InterfaceMarker {
            marker_name,
            minus_object_id,
            plus_object_id,
            ..
        } => (minus_object_id.as_str(), plus_object_id.as_str(), marker_name.as_str()),
        SurfaceSelectorIR::MultilayerFacePair {
            lower_object_id,
            upper_object_id,
            axis,
        } => {
            if *axis != MultilayerAxisIR::Z {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}: tunnel barrier '{}' requires Z-axis multilayer_face_pair in Milestone 2.2a",
                        tb.id
                    )],
                });
            }
            (lower_object_id.as_str(), upper_object_id.as_str(), "auto")
        }
        _ => {
            return Err(PlanError {
                reasons: vec![format!(
                    "{ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}: tunnel barrier '{}' requires interface_marker or Z-axis multilayer_face_pair selector in Milestone 2.2a",
                    tb.id
                )],
            });
        }
    };

    let (Some(src_obj), Some(dst_obj)) = (
        resolve_v3_object_id(problem, cert, raw_minus),
        resolve_v3_object_id(problem, cert, raw_plus),
    ) else {
        return Err(PlanError {
            reasons: vec![format!(
                "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM tunnel barrier '{}' endpoints ('{raw_minus}' / '{raw_plus}') do not resolve to v3 regions",
                tb.id
            )],
        });
    };

    // FEM tunnel transport currently assigns conductivity only to the two
    // electrode markers. Ignore independent IEC objects outside that domain.
    for coupling in &problem.couplings {
        let Some((a, b)) = physical_iec_endpoints(coupling) else { continue };
        let (Some(a), Some(b)) = (
            resolve_v3_object_id(problem, cert, a),
            resolve_v3_object_id(problem, cert, b),
        ) else { continue };
        if a == src_obj || a == dst_obj || b == src_obj || b == dst_obj {
            return Err(PlanError { reasons: vec![unsupported_transport_spacer(
                &tb.id, &coupling.coupling_id,
            )] });
        }
    }

    let (marker, flipped) =
        resolve_v3_pair_interface(cert, src_obj, dst_obj, src_sel, "auto", &tb.id)
            .map_err(|err| PlanError { reasons: vec![err] })?;

    let valid_pairing_kind = match tb.barrier_formulation {
        TunnelBarrierFormulationIR::BrokenH1Robin => matches!(
            marker.pairing_kind.as_str(),
            "split_coincident_pair" | "matched_facet_pair"
        ),
        TunnelBarrierFormulationIR::VolumetricEffectiveSigma => {
            marker.pairing_kind == "matched_facet_pair"
        }
    };
    if !valid_pairing_kind {
        return Err(PlanError {
            reasons: vec![format!(
                "{}: tunnel barrier '{}' marker '{}' has pairing_kind '{}' which is invalid for {:?}",
                if tb.barrier_formulation == TunnelBarrierFormulationIR::VolumetricEffectiveSigma {
                    ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED
                } else {
                    ERR_MTJ_BROKEN_H1_UNIMPLEMENTED
                },
                tb.id,
                marker.marker_name,
                marker.pairing_kind,
                tb.barrier_formulation
            )],
        });
    }

    let raw_plus_obj = marker.plus_object_id.as_deref().ok_or_else(|| PlanError {
        reasons: vec![format!(
            "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM tunnel interface '{}' is missing plus_object_id",
            marker.marker_name
        )],
    })?;

    let (minus_obj, plus_obj, minus_facet_nodes, plus_facet_nodes, raw_normal) = if flipped {
        (
            raw_plus_obj.to_string(),
            marker.minus_object_id.clone(),
            marker
                .facet_pairs
                .iter()
                .map(|p| p.plus_nodes)
                .collect::<Vec<_>>(),
            marker
                .facet_pairs
                .iter()
                .map(|p| p.minus_nodes)
                .collect::<Vec<_>>(),
            [
                -marker.unit_normal[0],
                -marker.unit_normal[1],
                -marker.unit_normal[2],
            ],
        )
    } else {
        (
            marker.minus_object_id.clone(),
            raw_plus_obj.to_string(),
            marker
                .facet_pairs
                .iter()
                .map(|p| p.minus_nodes)
                .collect::<Vec<_>>(),
            marker
                .facet_pairs
                .iter()
                .map(|p| p.plus_nodes)
                .collect::<Vec<_>>(),
            marker.unit_normal,
        )
    };
    let facet_areas_m2: Vec<f64> = marker.facet_pairs.iter().map(|p| p.area_m2).collect();

    if minus_facet_nodes.is_empty() {
        return Err(PlanError {
            reasons: vec![format!(
                "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM tunnel interface '{}' has zero paired facets",
                marker.marker_name
            )],
        });
    }

    let minus_nodes_set: BTreeSet<u32> = minus_facet_nodes
        .iter()
        .flat_map(|tri| tri.iter().copied())
        .collect();
    let plus_nodes_set: BTreeSet<u32> = plus_facet_nodes
        .iter()
        .flat_map(|tri| tri.iter().copied())
        .collect();
    if !minus_nodes_set.is_disjoint(&plus_nodes_set) {
        return Err(PlanError {
            reasons: vec![format!(
                "{ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}: tunnel barrier '{}' interface '{}' violates split DOF requirement (minus and plus facets share nodes)",
                tb.id, marker.marker_name
            )],
        });
    }

    let n_norm = (raw_normal[0] * raw_normal[0]
        + raw_normal[1] * raw_normal[1]
        + raw_normal[2] * raw_normal[2])
        .sqrt();
    if !n_norm.is_finite() || n_norm <= 1.0e-12 {
        return Err(PlanError {
            reasons: vec![format!(
                "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM tunnel interface '{}' has degenerate unit_normal",
                marker.marker_name
            )],
        });
    }
    let unit_normal = [
        raw_normal[0] / n_norm,
        raw_normal[1] / n_norm,
        raw_normal[2] / n_norm,
    ];
    if unit_normal[2].abs() < 1.0 - 1.0e-9 {
        return Err(PlanError {
            reasons: vec![format!(
                "{ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}: FEM tunnel barrier '{}' requires z-axial stack normal (|n_z| >= 1 - 1e-9), got {:?}",
                tb.id, unit_normal
            )],
        });
    }

    let body_marker_by_object: BTreeMap<&str, u32> = cert
        .magnetic_regions
        .iter()
        .map(|r| (r.object_id.as_str(), r.body_marker))
        .collect();
    let (Some(&minus_body_marker), Some(&plus_body_marker)) = (
        body_marker_by_object.get(minus_obj.as_str()),
        body_marker_by_object.get(plus_obj.as_str()),
    ) else {
        return Err(PlanError {
            reasons: vec![format!(
                "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM tunnel interface '{}' body markers could not be resolved",
                marker.marker_name
            )],
        });
    };

    let (minus_face, plus_face) = if unit_normal[2] > 0.0 {
        (BoxFaceSelectorIR::Bottom, BoxFaceSelectorIR::Top)
    } else {
        (BoxFaceSelectorIR::Top, BoxFaceSelectorIR::Bottom)
    };
    let minus_term =
        resolve_v3_cap_or_box_face(problem, cert, mesh, &minus_obj, minus_face, &tb.id)
            .map_err(|err| PlanError { reasons: vec![err] })?;
    let plus_term =
        resolve_v3_cap_or_box_face(problem, cert, mesh, &plus_obj, plus_face, &tb.id)
            .map_err(|err| PlanError { reasons: vec![err] })?;

    let minus_terminal_nodes: Vec<u32> = minus_term
        .facet_nodes
        .into_iter()
        .flat_map(|tri| tri.into_iter())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let plus_terminal_nodes: Vec<u32> = plus_term
        .facet_nodes
        .into_iter()
        .flat_map(|tri| tri.into_iter())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let Some((g_p_s_per_m2, g_ap_s_per_m2)) = normalize_tunnel_conductances(tb) else {
        return Err(PlanError {
            reasons: vec![format!(
                "{ERR_MTJ_TUNNEL_CONDUCTANCE_CONFLICT}: tunnel barrier '{}' must specify positive finite (ra_p, tmr_0 >= 0) or (g_p >= g_ap > 0)",
                tb.id
            )],
        });
    };
    if let Err(reason) = validate_bdr_monotonicity(tb, g_p_s_per_m2, g_ap_s_per_m2) {
        return Err(PlanError {
            reasons: vec![reason],
        });
    }

    let element_count = mesh.cell_count();
    if element_count == 0 || mesh.element_markers.len() != element_count {
        return Err(PlanError {
            reasons: vec![format!(
                "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: packed mesh for FEM tunnel transport requires element_markers matching cell_count()"
            )],
        });
    }
    let minus_mag = resolve_magnet_name_for_v3_object(problem, &minus_obj);
    let plus_mag = resolve_magnet_name_for_v3_object(problem, &plus_obj);
    let sigma_minus = resolve_layer_conductivity_spm(problem, &minus_obj, minus_mag);
    let sigma_plus = resolve_layer_conductivity_spm(problem, &plus_obj, plus_mag);
    if !sigma_minus.is_finite() || sigma_minus <= 0.0 || !sigma_plus.is_finite() || sigma_plus <= 0.0
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: FEM tunnel transport requires positive electrode layer conductivities"
            )],
        });
    }
    let mut element_conductivity_spm = vec![0.0_f64; element_count];
    for (ord, &marker_val) in mesh.element_markers.iter().enumerate() {
        if marker_val == minus_body_marker {
            element_conductivity_spm[ord] = sigma_minus;
        } else if marker_val == plus_body_marker {
            element_conductivity_spm[ord] = sigma_plus;
        }
    }

    let (
        barrier_spacer_id,
        barrier_thickness_m,
        barrier_element_indices,
        barrier_element_facet_indices,
    ) = if tb.barrier_formulation == TunnelBarrierFormulationIR::VolumetricEffectiveSigma {
        let Some(tb_thickness) = tb.barrier_thickness_m.filter(|t| t.is_finite() && *t > 0.0) else {
            return Err(PlanError {
                reasons: vec![format!(
                    "{ERR_MTJ_VOLUMETRIC_SIGMA_MISSING_THICKNESS}: tunnel barrier '{}' requires positive finite barrier_thickness_m for volumetric_effective_sigma",
                    tb.id
                )],
            });
        };
        let matching_spacers: Vec<&fullmag_ir::SpacerRegionV3IR> = cert
            .spacer_regions
            .iter()
            .filter(|sp| {
                sp.spacer_kind == "tunnel_barrier"
                    && sp.interface_marker_name == marker.marker_name
                    && ((sp.lower_object_id == minus_obj && sp.upper_object_id == plus_obj)
                        || (sp.lower_object_id == plus_obj && sp.upper_object_id == minus_obj))
            })
            .collect();
        if matching_spacers.len() != 1 {
            return Err(PlanError {
                reasons: vec![format!(
                    "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: volumetric_effective_sigma barrier '{}' requires exactly one tunnel_barrier SpacerRegionV3IR on '{}' (found {})",
                    tb.id,
                    marker.marker_name,
                    matching_spacers.len()
                )],
            });
        }
        let spacer = matching_spacers[0];
        if (spacer.thickness_m - tb_thickness).abs() > 1.0e-6 * tb_thickness.max(1.0e-12) {
            return Err(PlanError {
                reasons: vec![format!(
                    "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: volumetric_effective_sigma barrier '{}' barrier_thickness_m={tb_thickness:.6e} disagrees with spacer '{}' thickness_m={:.6e}",
                    tb.id, spacer.spacer_id, spacer.thickness_m
                )],
            });
        }

        let mut facet_by_tri: BTreeMap<[u32; 3], u32> = BTreeMap::new();
        let mut facet_centroids_xy: Vec<([f64; 2], f64)> = Vec::with_capacity(minus_facet_nodes.len());
        for (f_idx, (&tri_m, &tri_p)) in minus_facet_nodes
            .iter()
            .zip(plus_facet_nodes.iter())
            .enumerate()
        {
            let f_u32 = f_idx as u32;
            let mut sm = tri_m;
            sm.sort_unstable();
            facet_by_tri.insert(sm, f_u32);
            let mut sp = tri_p;
            sp.sort_unstable();
            facet_by_tri.insert(sp, f_u32);

            let mut cx = 0.0_f64;
            let mut cy = 0.0_f64;
            for &nid in &tri_m {
                let pt = mesh.nodes[nid as usize];
                cx += pt[0];
                cy += pt[1];
            }
            let scale = facet_areas_m2[f_idx].max(1.0e-30).sqrt();
            facet_centroids_xy.push(([cx / 3.0, cy / 3.0], scale));
        }

        let z_tol = 1.0e-6 * tb_thickness.max(1.0e-12);
        let z_lo = spacer.z_bounds_m[0].min(spacer.z_bounds_m[1]) - z_tol;
        let z_hi = spacer.z_bounds_m[0].max(spacer.z_bounds_m[1]) + z_tol;
        let mut elem_indices = Vec::new();
        let mut elem_facets = Vec::new();
        let mut covered_facets = BTreeSet::new();

        for (ord, &marker_val) in mesh.element_markers.iter().enumerate() {
            if marker_val != 0 {
                continue;
            }
            if mesh.cells.types.get(ord).copied() != Some(fullmag_ir::FemCellTypeIR::Prism6) {
                continue;
            }
            let Some(cell_nodes) = mesh.cells.item_nodes(ord) else {
                continue;
            };
            if cell_nodes.len() != 6 {
                continue;
            }
            let in_z_band = cell_nodes.iter().all(|&nid| {
                let z = mesh.nodes[nid as usize][2];
                z >= z_lo && z <= z_hi
            });
            if !in_z_band {
                continue;
            }
            if element_conductivity_spm[ord] != 0.0 {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: barrier prism element {ord} unexpectedly carries nonzero bulk electrode conductivity"
                    )],
                });
            }

            let mut sorted_by_z: Vec<(f64, u32)> = cell_nodes
                .iter()
                .map(|&nid| (mesh.nodes[nid as usize][2], nid))
                .collect();
            sorted_by_z.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut bot_tri = [sorted_by_z[0].1, sorted_by_z[1].1, sorted_by_z[2].1];
            let mut top_tri = [sorted_by_z[3].1, sorted_by_z[4].1, sorted_by_z[5].1];
            bot_tri.sort_unstable();
            top_tri.sort_unstable();

            let matched_facet = facet_by_tri
                .get(&bot_tri)
                .copied()
                .or_else(|| facet_by_tri.get(&top_tri).copied())
                .or_else(|| {
                    let mut cx = 0.0_f64;
                    let mut cy = 0.0_f64;
                    for &nid in cell_nodes {
                        let pt = mesh.nodes[nid as usize];
                        cx += pt[0];
                        cy += pt[1];
                    }
                    let cxy = [cx / 6.0, cy / 6.0];
                    facet_centroids_xy
                        .iter()
                        .enumerate()
                        .filter_map(|(f_idx, &(f_xy, scale))| {
                            let dx = cxy[0] - f_xy[0];
                            let dy = cxy[1] - f_xy[1];
                            let dist = (dx * dx + dy * dy).sqrt();
                            (dist <= 1.0e-5 * scale).then_some((f_idx as u32, dist))
                        })
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(f_u32, _)| f_u32)
                });
            let Some(facet_idx) = matched_facet else {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: barrier prism element {ord} in spacer '{}' could not be mapped to a matched facet pair",
                        spacer.spacer_id
                    )],
                });
            };
            covered_facets.insert(facet_idx);
            elem_indices.push(ord as u32);
            elem_facets.push(facet_idx);
        }

        if elem_indices.is_empty()
            || elem_indices.len() != spacer.prism_element_count as usize
            || covered_facets.len() != minus_facet_nodes.len()
        {
            return Err(PlanError {
                reasons: vec![format!(
                    "{ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}: volumetric_effective_sigma barrier '{}' mapped {} Prism6 elements across {}/{} facets (spacer expects {})",
                    tb.id,
                    elem_indices.len(),
                    covered_facets.len(),
                    minus_facet_nodes.len(),
                    spacer.prism_element_count
                )],
            });
        }
        (
            Some(spacer.spacer_id.clone()),
            Some(tb_thickness),
            elem_indices,
            elem_facets,
        )
    } else {
        (None, None, Vec::new(), Vec::new())
    };

    let resolved_barrier = ResolvedFemTunnelBarrierIR {
        id: tb.id.clone(),
        marker_name: marker.marker_name.clone(),
        minus_object_id: minus_obj.clone(),
        plus_object_id: plus_obj.clone(),
        minus_body_marker,
        plus_body_marker,
        unit_normal,
        minus_facet_nodes,
        plus_facet_nodes,
        facet_areas_m2,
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
        barrier_spacer_id,
        barrier_thickness_m,
        barrier_element_indices,
        barrier_element_facet_indices,
        reaction_on_reference: tb.reaction_on_reference,
        interface_topology_digest: marker.interface_topology_digest.clone(),
    };

    let active_circuits: Vec<&fullmag_ir::ExternalCircuitIR> = problem
        .external_circuits
        .iter()
        .filter(|c| c.enabled && c.tunnel_barrier_id == tb.id)
        .collect();
    if active_circuits.len() > 1 {
        return Err(PlanError {
            reasons: vec![format!(
                "{ERR_MTJ_CIRCUIT_DUPLICATE_TERMINAL_DRIVE}: at most one enabled ExternalCircuit may bind to '{}'",
                tb.id
            )],
        });
    }
    let implicit_hyst_probe = match &problem.study {
        StudyIR::Hysteresis {
            record_electrical,
            dc_bias_current,
            ..
        } if *record_electrical || *dc_bias_current != 0.0 => Some(*dc_bias_current),
        _ => None,
    };
    let (external_circuit, field_line_basis) = if let Some(circ) = active_circuits.first() {
        let (rc, fl) = build_resolved_external_circuit_and_field_line(problem, circ, 0)
            .map_err(|reason| PlanError {
                reasons: vec![reason],
            })?;
        (Some(rc), fl)
    } else if let Some(dc_bias) = implicit_hyst_probe {
        (Some(implicit_hysteresis_4t_probe(tb.id.clone(), dc_bias)), None)
    } else {
        (None, None)
    };

    let (minus_terminal_potential_v, plus_terminal_potential_v) = if external_circuit.is_some() {
        if problem
            .problem_meta
            .runtime_metadata
            .contains_key("mtj_terminal_potentials_v")
        {
            return Err(PlanError {
                reasons: vec![format!(
                    "{ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}: ExternalCircuit duplicates runtime_metadata.mtj_terminal_potentials_v"
                )],
            });
        }
        (0.0, 0.0)
    } else {
        prescribed_fem_tunnel_terminal_potentials_v(problem).map_err(|reason| PlanError {
            reasons: vec![reason],
        })?
    };
    let has_nonzero_torkance = tb.torkance_dl_a1 != 0.0
        || tb.torkance_dl_a2 != 0.0
        || tb.torkance_fl_b0 != 0.0
        || tb.torkance_fl_b1 != 0.0
        || tb.torkance_fl_b2 != 0.0;
    let has_interface_cpp =
        crate::spin_torque::has_only_mtj_interface_cpp_spin_torque_modules(problem).unwrap_or(false);
    let enable_interface_stt = has_interface_cpp || has_nonzero_torkance;
    let bind_vcma_voltage_view = problem.interfacial_anisotropies.iter().any(|ipma| {
        ipma.enabled
            && ipma.vcma_xi != 0.0
            && ipma.tunnel_barrier_id.as_deref() == Some(tb.id.as_str())
    });

    let explicit_oersted_term = problem.energy_terms.iter().any(|term| {
        matches!(
            term,
            EnergyTermIR::OerstedField {
                model: OerstedFieldModelIR::FromCurrentSolution,
                ..
            }
        )
    });
    let circuit_needs_oersted = external_circuit.as_ref().is_some_and(|c| {
        c.topology == ExternalCircuitTopologyIR::SeriesRectenna || field_line_basis.is_some()
    });
    let oersted_enabled = explicit_oersted_term || circuit_needs_oersted;
    let oersted = fullmag_ir::mtj::ResolvedFdmMtjOerstedIR {
        enabled: oersted_enabled,
        lead_closure: fullmag_ir::mtj::MtjOerstedLeadClosureIR::SemiInfiniteZ,
        field_line_basis,
    };

    let requests_gpu = util::runtime_requests_cuda(problem);
    let (operator_version, engine) = match tb.barrier_formulation {
        TunnelBarrierFormulationIR::BrokenH1Robin => (
            "fem_charge_tunnel_broken_h1_robin.v1".to_string(),
            if requests_gpu {
                "fem_charge_tunnel_robin_cudss_cuda_v1".to_string()
            } else {
                "fem_charge_tunnel_robin_hypre_cpu_v1".to_string()
            },
        ),
        TunnelBarrierFormulationIR::VolumetricEffectiveSigma => (
            "fem_charge_tunnel_volumetric_sigma.v1".to_string(),
            if requests_gpu {
                "fem_charge_tunnel_volumetric_cudss_cuda_v1".to_string()
            } else {
                "fem_charge_tunnel_volumetric_cpu_v1".to_string()
            },
        ),
    };
    let mut provenance_identifiers = vec![
        format!("operator:{operator_version}"),
        format!("engine:{engine}"),
        "formula:tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
    ];
    if tb.barrier_formulation == TunnelBarrierFormulationIR::VolumetricEffectiveSigma {
        provenance_identifiers.push("formula:mtj_tier2_fiorentini_volumetric_sigma.v1".to_string());
    }
    if enable_interface_stt {
        provenance_identifiers.push("realization:slonczewski_interface_flux.v1".to_string());
    }
    if bind_vcma_voltage_view {
        provenance_identifiers.push("vcma:dynamic_barrier_voltage_view.v1".to_string());
    }
    if oersted_enabled {
        provenance_identifiers.push("operator:mtj_multi_source_oersted_superposition.v1".to_string());
    }
    if let Some(ref circ) = external_circuit {
        provenance_identifiers.push("formula:mtj_circuit_lumped_dae.fullmag.v1".to_string());
        provenance_identifiers.push("residual:circuit_kcl_kvl_residual.v1".to_string());
        let topo_id = match circ.topology {
            ExternalCircuitTopologyIR::FourTerminal => "realization:mtj_circuit_4t_kelvin.v1",
            ExternalCircuitTopologyIR::TwoTerminalWithFieldLine => {
                "realization:mtj_circuit_2t_independent_fl.v1"
            }
            ExternalCircuitTopologyIR::SeriesRectenna => "realization:mtj_circuit_series_rectenna.v1",
        };
        provenance_identifiers.push(topo_id.to_string());
        if circ.rf_enabled {
            provenance_identifiers.push("formula:mtj_spin_diode_lockin.fullmag.v1".to_string());
            provenance_identifiers.push("operator:mtj_lockin_cycle_demodulator.v1".to_string());
        }
        provenance_identifiers.push(if requests_gpu {
            "engine:mtj_circuit_stage_dae_cuda_v1".to_string()
        } else {
            "engine:mtj_circuit_stage_dae_cpu_v1".to_string()
        });
    }

    Ok(Some(ResolvedFemMtjTransportIR {
        operator_version,
        engine,
        tunnel_barriers: vec![resolved_barrier],
        conduction_object_ids: vec![minus_obj, plus_obj],
        element_conductivity_spm,
        minus_terminal_nodes,
        plus_terminal_nodes,
        linear_rel_tol: 1.0e-12,
        linear_max_iters: 2000,
        newton_rel_tol: 1.0e-10,
        newton_max_iters: 30,
        minus_terminal_potential_v,
        plus_terminal_potential_v,
        enable_interface_stt,
        bind_vcma_voltage_view,
        external_circuit,
        oersted,
        provenance_identifiers,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan;
    use fullmag_ir::{
        BackendTarget, CouplingCapabilityPolicyIR, CouplingIR, CouplingParametersIR, CurrentModuleIR,
        CurrentTransportModelIR, DiscretizationHintsIR, DynamicsIR, EnergyTermIR,
        ExchangeBiasInterfaceIR, ExecutionMode, ExecutionPrecision, ExternalCircuitIR,
        ExternalCircuitTopologyIR, FdmGridHintsIR, FdmHintsIR, GeometryEntryIR, GeometryIR,
        InitialMagnetizationIR, InterfacialAnisotropyIR, IvSweepModeIR, MagnetIR, MaterialIR,
        OerstedFieldModelIR, OutputIR, RegionIR, RelaxStopIR, RelaxationAlgorithmIR, SamplingIR,
        SpinTorqueModuleIR, TransportCouplingIR, TunnelBarrierInterfaceIR,
        TunnelBreakdownPolicyIR,
    };
    use std::collections::BTreeMap;

    pub(super) fn saf_two_layer_problem() -> ProblemIR {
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
                binding: None,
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

    pub(super) fn mtj_m12_three_layer_problem() -> ProblemIR {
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
            realization: None,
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

        // Thermal MTJ plans cleanly on FP64 fixed-step Heun in M3.3b and rejects non-Heun/FP32.
        let mut thermal = mtj_m12_three_layer_problem();
        thermal.temperature = Some(300.0);
        let thermal_exec = plan(&thermal).expect("T > 0 FP64 fixed-Heun MTJ transport must plan");
        let fullmag_ir::BackendPlanIR::FdmMultilayer(thermal_ml) = thermal_exec.backend_plan else {
            panic!("expected FdmMultilayer plan");
        };
        assert_eq!(thermal_ml.temperature, Some(300.0));
        assert_eq!(
            thermal_ml.thermal_seed_config,
            Some(fullmag_ir::ThermalSeedConfig {
                runtime_stream: None,
                policy: fullmag_ir::SeedPolicy::SystemEntropy,
                seed: None,
            })
        );
        for bad_integrator in ["abm3", "rk4"] {
            let mut bad = thermal.clone();
            if let StudyIR::TimeEvolution {
                dynamics: DynamicsIR::Llg { integrator, .. },
                ..
            } = &mut bad.study
            {
                *integrator = bad_integrator.to_string();
            }
            assert!(
                plan(&bad).is_err(),
                "thermal MTJ with integrator '{bad_integrator}' must fail closed"
            );
        }
        let mut thermal_fp32 = thermal.clone();
        thermal_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
        assert!(
            plan(&thermal_fp32).is_err(),
            "thermal MTJ with FP32 must fail closed"
        );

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
            auto_field_schedule: None,
            minor_loops: None,
            record_electrical: true,
            per_layer_magnetization: true,
            dc_bias_current: 1.0e-3,
            circuit_id: Some("circ".to_string()),
            bias_field_mT: None,
            dynamics: None,
            supervisor: None,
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

    fn test_prism6_jacobian_and_volume(pts: &[[f64; 3]]) -> (Vec<f64>, Vec<f64>, f64) {
        let q = 1.0 / 3.0_f64.sqrt();
        let gauss = [
            (1.0 / 6.0, 1.0 / 6.0, -q),
            (2.0 / 3.0, 1.0 / 6.0, -q),
            (1.0 / 6.0, 2.0 / 3.0, -q),
            (1.0 / 6.0, 1.0 / 6.0, q),
            (2.0 / 3.0, 1.0 / 6.0, q),
            (1.0 / 6.0, 2.0 / 3.0, q),
        ];
        let mut dets = Vec::with_capacity(6);
        let mut scaled = Vec::with_capacity(6);
        for (r, s, t) in gauss {
            let derivs = [
                [-(1.0 - t) / 2.0, -(1.0 - t) / 2.0, -(1.0 - r - s) / 2.0],
                [(1.0 - t) / 2.0, 0.0, -r / 2.0],
                [0.0, (1.0 - t) / 2.0, -s / 2.0],
                [-(1.0 + t) / 2.0, -(1.0 + t) / 2.0, (1.0 - r - s) / 2.0],
                [(1.0 + t) / 2.0, 0.0, r / 2.0],
                [0.0, (1.0 + t) / 2.0, s / 2.0],
            ];
            let mut jac = [[0.0; 3]; 3];
            for (coord, d) in pts.iter().zip(&derivs) {
                for pa in 0..3 {
                    for ra in 0..3 {
                        jac[pa][ra] += coord[pa] * d[ra];
                    }
                }
            }
            let det = jac[0][0] * (jac[1][1] * jac[2][2] - jac[1][2] * jac[2][1])
                - jac[0][1] * (jac[1][0] * jac[2][2] - jac[1][2] * jac[2][0])
                + jac[0][2] * (jac[1][0] * jac[2][1] - jac[1][1] * jac[2][0]);
            let denom: f64 = (0..3)
                .map(|ra| (0..3).map(|pa| jac[pa][ra].powi(2)).sum::<f64>().sqrt())
                .product();
            dets.push(det);
            scaled.push(if denom == 0.0 { 0.0 } else { det.abs() / denom });
        }
        let vol = dets.iter().sum::<f64>().abs() / 6.0;
        (dets, scaled, vol)
    }

    fn test_p05(mut values: Vec<f64>) -> f64 {
        values.sort_by(f64::total_cmp);
        let pos = (values.len() - 1) as f64 * 0.05;
        let lo = pos.floor() as usize;
        let hi = pos.ceil() as usize;
        let w = pos - lo as f64;
        values[lo] * (1.0 - w) + values[hi] * w
    }

    pub(super) fn fem_m21_v3_spacer_problem() -> ProblemIR {
        let mut ir = saf_two_layer_problem();
        ir.backend_policy.requested_backend = BackendTarget::Fem;
        ir.backend_policy.execution_precision = ExecutionPrecision::Double;
        ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
            fdm: None,
            fem: Some(
                serde_json::from_value(serde_json::json!({"order": 1, "hmax": 5.0e-9}))
                    .expect("valid FemHintsIR"),
            ),
            hybrid: None,
        });
        ir.energy_terms = vec![
            EnergyTermIR::Exchange,
            EnergyTermIR::Zeeman {
                b: [0.0, 0.01, 0.0],
            },
        ];
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cpu"}),
        );
        ir.problem_meta.runtime_metadata.insert(
            "mtj_prescribed_barrier_voltage_v".to_string(),
            serde_json::json!(0.4),
        );
        // Enable static prescribed VCMA on ipma_rl
        ir.interfacial_anisotropies[0].vcma_xi = 30.0e-15;
        ir.interfacial_anisotropies[0].barrier_thickness = Some(1.0e-9);
        ir.interfacial_anisotropies[0].tunnel_barrier_id = None;

        // Build tapered 2-layer frustum stack + 1-layer nonmagnetic prism6 spacer
        let s = 1.0e-8;
        let nodes = vec![
            [0.0, 0.0, 0.0],
            [s, 0.0, 0.0],
            [0.0, s, 0.0],
            [0.0, 0.0, 0.2 * s],
            [0.95 * s, 0.0, 0.2 * s],
            [0.0, 0.95 * s, 0.2 * s],
            [0.0, 0.0, 0.3 * s],
            [0.925 * s, 0.0, 0.3 * s],
            [0.0, 0.925 * s, 0.3 * s],
            [0.0, 0.0, 0.56 * s],
            [0.86 * s, 0.0, 0.56 * s],
            [0.0, 0.86 * s, 0.56 * s],
        ];
        let cells = fullmag_ir::FemConnectivityIR {
            types: vec![
                fullmag_ir::FemCellTypeIR::Prism6,
                fullmag_ir::FemCellTypeIR::Prism6,
                fullmag_ir::FemCellTypeIR::Prism6,
            ],
            offsets: vec![0, 6, 12, 18],
            nodes: vec![0, 1, 2, 3, 4, 5, 3, 4, 5, 6, 7, 8, 6, 7, 8, 9, 10, 11],
            global_ordinals: vec![0, 1, 2],
            mesh_parts: vec![
                fullmag_ir::FemCellMeshPartIR::Magnetic,
                fullmag_ir::FemCellMeshPartIR::TransitionAir,
                fullmag_ir::FemCellMeshPartIR::Magnetic,
            ],
        };
        let facets = fullmag_ir::FemFacetConnectivityIR {
            types: vec![
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
            ],
            roles: vec![
                fullmag_ir::FemFacetRoleIR::MaterialInterface,
                fullmag_ir::FemFacetRoleIR::MaterialInterface,
                fullmag_ir::FemFacetRoleIR::MaterialInterface,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
            ],
            offsets: vec![0, 3, 6, 9, 12, 16, 20, 24, 28, 32, 36, 40, 44, 48],
            nodes: vec![
                0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 0, 1, 4, 3, 1, 2, 5, 4, 2, 0, 3, 5, 3, 4,
                7, 6, 4, 5, 8, 7, 5, 3, 6, 8, 6, 7, 10, 9, 7, 8, 11, 10, 8, 6, 9, 11,
            ],
            global_ordinals: (0..13).collect(),
        };
        let mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "fem-m21-v3-tapered".to_string(),
            nodes,
            cells,
            element_markers: vec![1, 0, 2],
            facets,
            boundary_markers: vec![101, 102, 103, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
        let nodes_pl: BTreeSet<u32> = [0, 1, 2, 3, 4, 5].into_iter().collect();
        let nodes_rl: BTreeSet<u32> = [6, 7, 8, 9, 10, 11].into_iter().collect();
        let nod_pl = fullmag_ir::mixed_v3_node_order_digest(&nodes_pl);
        let nod_rl = fullmag_ir::mixed_v3_node_order_digest(&nodes_rl);
        let eod_pl = fullmag_ir::mixed_v3_element_order_digest(&[0]);
        let eod_rl = fullmag_ir::mixed_v3_element_order_digest(&[2]);

        let (d0, s0, v0) = test_prism6_jacobian_and_volume(
            &mesh.cells.item_nodes(0).unwrap().iter().map(|&n| mesh.nodes[n as usize]).collect::<Vec<_>>(),
        );
        let (ds, ss, vs) = test_prism6_jacobian_and_volume(
            &mesh.cells.item_nodes(1).unwrap().iter().map(|&n| mesh.nodes[n as usize]).collect::<Vec<_>>(),
        );
        let (d1, s1, v1) = test_prism6_jacobian_and_volume(
            &mesh.cells.item_nodes(2).unwrap().iter().map(|&n| mesh.nodes[n as usize]).collect::<Vec<_>>(),
        );
        let all_d: Vec<f64> = d0.into_iter().chain(ds).chain(d1).collect();
        let all_s: Vec<f64> = s0.into_iter().chain(ss).chain(s1).collect();
        let jmin = all_d.iter().copied().min_by(f64::total_cmp).unwrap();
        let sjmin = all_s.iter().copied().min_by(f64::total_cmp).unwrap();
        let sjp05 = test_p05(all_s);

        let area0 = fem_triangle_area_m2(&mesh, [0, 1, 2]).unwrap();
        let area_ru = 0.5
            * (fem_triangle_area_m2(&mesh, [3, 4, 5]).unwrap()
                + fem_triangle_area_m2(&mesh, [6, 7, 8]).unwrap());
        let mut gamma_irmn = InterfaceMarkerV3IR {
            marker_name: "Gamma_IrMn".to_string(),
            minus_facet_marker: 101,
            plus_facet_marker: None,
            minus_object_id: "pl".to_string(),
            plus_object_id: None,
            unit_normal: [0.0, 0.0, -1.0],
            pairing_kind: "single_sided".to_string(),
            facet_count: 1,
            area_m2: area0,
            max_in_plane_offset_m: 0.0,
            facet_pairs: Vec::new(),
            single_sided_facets: vec![InterfaceSingleFacetV3IR {
                facet_global_ordinal: 0,
                nodes: [0, 1, 2],
                area_m2: area0,
            }],
            interface_topology_digest: String::new(),
        };
        gamma_irmn.interface_topology_digest =
            fullmag_ir::mixed_v3_interface_marker_digest(&gamma_irmn).unwrap();

        let mut gamma_ru = InterfaceMarkerV3IR {
            marker_name: "Gamma_Ru".to_string(),
            minus_facet_marker: 102,
            plus_facet_marker: Some(103),
            minus_object_id: "pl".to_string(),
            plus_object_id: Some("rl".to_string()),
            unit_normal: [0.0, 0.0, 1.0],
            pairing_kind: "matched_facet_pair".to_string(),
            facet_count: 1,
            area_m2: area_ru,
            max_in_plane_offset_m: 0.025 * s,
            facet_pairs: vec![fullmag_ir::InterfaceFacetPairV3IR {
                minus_facet_global_ordinal: 1,
                plus_facet_global_ordinal: 2,
                minus_nodes: [3, 4, 5],
                plus_nodes: [6, 7, 8],
                area_m2: area_ru,
            }],
            single_sided_facets: Vec::new(),
            interface_topology_digest: String::new(),
        };
        gamma_ru.interface_topology_digest =
            fullmag_ir::mixed_v3_interface_marker_digest(&gamma_ru).unwrap();

        let make_mat = |object_id: &str, nod: &str, eod: &str, marker: u32, mat: &MaterialIR| {
            let mut field = fullmag_ir::BodyMaterialFieldV3IR {
                object_id: object_id.to_string(),
                field_basis: "body_owned_p1".to_string(),
                coefficient_domains: vec![
                    "Ms".to_string(),
                    "Aex".to_string(),
                    "alpha".to_string(),
                    "Ku1".to_string(),
                    "anisotropy_axis".to_string(),
                ],
                air_interpolation_policy: "forbidden".to_string(),
                cross_body_interpolation_policy: "forbidden".to_string(),
                node_order_digest: nod.to_string(),
                element_order_digest: eod.to_string(),
                field_digest: String::new(),
                values: BTreeMap::from([
                    ("Ms".to_string(), serde_json::json!(mat.saturation_magnetisation)),
                    ("Aex".to_string(), serde_json::json!(mat.exchange_stiffness)),
                    ("alpha".to_string(), serde_json::json!(mat.damping)),
                    ("Ku1".to_string(), serde_json::json!(mat.uniaxial_anisotropy.unwrap_or(0.0))),
                    (
                        "anisotropy_axis".to_string(),
                        serde_json::json!(mat.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0])),
                    ),
                ]),
            };
            field.field_digest = fullmag_ir::mixed_v3_body_material_field_digest(
                &field, "v3", &topo, marker, marker,
            )
            .unwrap();
            field
        };

        let mut cert = MixedLayerTopologyCertificateV3IR {
            schema_version: fullmag_ir::MIXED_CERTIFICATE_V3_SCHEMA_VERSION.to_string(),
            certificate_status: "accepted".to_string(),
            magnetic_regions: vec![
                fullmag_ir::MagneticRegionV3IR {
                    object_id: "pl".to_string(),
                    body_marker: 1,
                    material_marker: 1,
                    geometry_kind: "cone_frustum".to_string(),
                    frustum_radii_m: Some([s, 0.95 * s]),
                    material_basis: "body_owned_p1".to_string(),
                    cell_family_counts: BTreeMap::from([("prism6".to_string(), 1)]),
                    node_count: 6,
                    element_count: 1,
                    volume_m3: v0,
                    node_order_digest: nod_pl.clone(),
                    element_order_digest: eod_pl.clone(),
                    exact_sweep: Some(fullmag_ir::ExactSweepEvidenceV3IR {
                        sweep_direction_requested: "z".to_string(),
                        sweep_direction_resolved: "z".to_string(),
                        requested_layer_count: 1,
                        realized_layer_count: 1,
                        magnetic_plane_coordinates_m: vec![0.0, 0.2 * s],
                        plane_tolerance_m: 1.0e-12,
                        topology_fingerprint_version: "v3".to_string(),
                        topology_fingerprint: topo.clone(),
                        node_order_digest: nod_pl.clone(),
                    }),
                },
                fullmag_ir::MagneticRegionV3IR {
                    object_id: "rl".to_string(),
                    body_marker: 2,
                    material_marker: 2,
                    geometry_kind: "cone_frustum".to_string(),
                    frustum_radii_m: Some([0.925 * s, 0.86 * s]),
                    material_basis: "body_owned_p1".to_string(),
                    cell_family_counts: BTreeMap::from([("prism6".to_string(), 1)]),
                    node_count: 6,
                    element_count: 1,
                    volume_m3: v1,
                    node_order_digest: nod_rl.clone(),
                    element_order_digest: eod_rl.clone(),
                    exact_sweep: Some(fullmag_ir::ExactSweepEvidenceV3IR {
                        sweep_direction_requested: "z".to_string(),
                        sweep_direction_resolved: "z".to_string(),
                        requested_layer_count: 1,
                        realized_layer_count: 1,
                        magnetic_plane_coordinates_m: vec![0.3 * s, 0.56 * s],
                        plane_tolerance_m: 1.0e-12,
                        topology_fingerprint_version: "v3".to_string(),
                        topology_fingerprint: topo.clone(),
                        node_order_digest: nod_rl.clone(),
                    }),
                },
            ],
            spacer_regions: vec![fullmag_ir::SpacerRegionV3IR {
                spacer_id: "ru_spacer".to_string(),
                spacer_kind: "metallic_ohmic".to_string(),
                lower_object_id: "pl".to_string(),
                upper_object_id: "rl".to_string(),
                thickness_m: 0.1 * s,
                z_bounds_m: [0.2 * s, 0.3 * s],
                prism_element_count: 1,
                volume_m3: vs,
                interface_marker_name: "Gamma_Ru".to_string(),
            }],
            body_separation_pairs: vec![fullmag_ir::BodyPairContactV3IR {
                body_a: "pl".to_string(),
                body_b: "rl".to_string(),
                contact_state: "spacer_coupled".to_string(),
                min_gap_m: 0.1 * s,
                shared_node_count: 0,
                spacer_id: Some("ru_spacer".to_string()),
                interface_marker_name: Some("Gamma_Ru".to_string()),
            }],
            interface_markers: vec![gamma_irmn, gamma_ru],
            body_material_fields: vec![
                make_mat("pl", &nod_pl, &eod_pl, 1, &ir.materials[0]),
                make_mat("rl", &nod_rl, &eod_rl, 2, &ir.materials[1]),
            ],
            scalar_potential_tie_pairs: Vec::new(),
            scalar_potential_tie_pairs_digest: None,
            requested_algorithm_3d: 1,
            transition_algorithm_3d: 1,
            tetrahedral_algorithm_3d: 1,
            optimizer: None,
            optimizer_iterations: 0,
            requested_sweep_direction: "z".to_string(),
            resolved_sweep_direction: "z".to_string(),
            transition_shell_thickness_m: 0.0,
            transition_shell_interface_tri3_count: 0,
            interface_marker: 10,
            outer_boundary_marker: 2,
            magnetic_bounds_min_m: [0.0, 0.0, 0.0],
            magnetic_bounds_max_m: [s, s, 0.56 * s],
            airbox_bounds_min_m: [0.0, 0.0, 0.0],
            airbox_bounds_max_m: [s, s, 0.56 * s],
            magnetic_bounds_relative_error: 0.0,
            airbox_bounds_relative_error: 0.0,
            jacobian_minima_m3_by_family: BTreeMap::from([("prism6".to_string(), jmin)]),
            quality_metric: fullmag_ir::MIXED_V3_QUALITY_METRIC.to_string(),
            scaled_jacobian_minima_by_family: BTreeMap::from([("prism6".to_string(), sjmin)]),
            scaled_jacobian_p05_by_family: BTreeMap::from([("prism6".to_string(), sjp05)]),
            magnetic_volume_m3: v0 + v1,
            expected_magnetic_volume_m3: v0 + v1,
            magnetic_relative_volume_error: 0.0,
            air_volume_m3: vs,
            shared_domain_volume_m3: v0 + vs + v1,
            expected_shared_domain_volume_m3: v0 + vs + v1,
            shared_domain_relative_volume_error: 0.0,
            marker_coverage_complete: true,
            nonconforming_face_count: 0,
            orphan_face_count: 0,
            nonmanifold_face_count: 0,
            coincident_interface_face_count: 0,
            deterministic_inputs: fullmag_ir::mixed_v3_deterministic_inputs(
                fullmag_ir::MIXED_V3_STRATEGY_BODY_ONLY,
                1,
                1,
                1,
                None,
                0,
            ),
            fallbacks_triggered: Vec::new(),
            topology_fingerprint_version: "v3".to_string(),
            topology_fingerprint: topo,
            certificate_digest: String::new(),
            gmsh_version: fullmag_ir::MIXED_V3_GMSH_VERSION.to_string(),
            strategy: fullmag_ir::MIXED_V3_STRATEGY_BODY_ONLY.to_string(),
            effective_gmsh_thread_count: 1,
            cell_family_counts_by_marker: BTreeMap::from([
                ("0".to_string(), BTreeMap::from([("prism6".to_string(), 1)])),
                ("1".to_string(), BTreeMap::from([("prism6".to_string(), 1)])),
                ("2".to_string(), BTreeMap::from([("prism6".to_string(), 1)])),
            ]),
            cell_family_counts_by_part: BTreeMap::from([
                (
                    "magnetic".to_string(),
                    BTreeMap::from([("prism6".to_string(), 2)]),
                ),
                (
                    "transition_air".to_string(),
                    BTreeMap::from([("prism6".to_string(), 1)]),
                ),
            ]),
            facet_family_counts_by_role_marker: BTreeMap::from([
                (
                    "exterior:2".to_string(),
                    BTreeMap::from([("quad4".to_string(), 9), ("tri3".to_string(), 1)]),
                ),
                (
                    "material_interface:101".to_string(),
                    BTreeMap::from([("tri3".to_string(), 1)]),
                ),
                (
                    "material_interface:102".to_string(),
                    BTreeMap::from([("tri3".to_string(), 1)]),
                ),
                (
                    "material_interface:103".to_string(),
                    BTreeMap::from([("tri3".to_string(), 1)]),
                ),
            ]),
        };
        cert.certificate_digest = fullmag_ir::mixed_v3_certificate_digest(&cert).unwrap();

        let region_markers = vec![
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "pl".to_string(),
                marker: 1,
            },
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "rl".to_string(),
                marker: 2,
            },
        ];
        ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fem_mesh_assets: Vec::new(),
            fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
                mesh_source: None,
                mesh: Some(mesh),
                region_markers: region_markers.clone(),
                object_region_markers: Vec::new(),
                build_report: Some(FemSharedDomainBuildReportIR {
                    build_mode: "shared_domain".to_string(),
                    fallbacks_triggered: Some(Vec::new()),
                    effective_airbox_target: None,
                    effective_airbox_hmax: None,
                    effective_per_object_targets: std::collections::HashMap::new(),
                    region_markers,
                    object_region_markers: Vec::new(),
                    used_size_field_kinds: Vec::new(),
                    size_fields_realized: Vec::new(),
                    operation_statuses: Vec::new(),
                    thin_film_diagnostics: Vec::new(),
                    magnetic_submesh_signatures: Vec::new(),
                    selector_resolution: Vec::new(),
                    orphan_entities: Vec::new(),
                    rejected_element_types: Vec::new(),
                    degraded: false,
                    authored_regions_count: Some(2),
                    realized_regions_count: Some(2),
                    mixed_layer_topology_certificate: None,
                    mixed_layer_topology_certificate_v2: None,
                    mixed_layer_topology_certificate_v3: Some(cert),
                    pure_prism_topology_certificate: None,
                    mixed_topology_provenance: None,
                    mesh_statistics: None,
                }),
            }),
            fdm_grid_assets: Vec::new(),
        });
        ir
    }

    #[test]
    fn mtj_m21_fem_admits_v3_tapered_spacer_stack_and_resolves_interfaces() {
        let ir = fem_m21_v3_spacer_problem();
        let execution = plan(&ir).expect("FEM M2.1 tapered v3 MTJ stack should plan");
        let fullmag_ir::BackendPlanIR::Fem(fem_plan) = execution.backend_plan else {
            panic!("expected BackendPlanIR::Fem");
        };
        let mtj = fem_plan
            .mtj_interfaces
            .expect("FEM M2.1 plan must carry resolved mtj_interfaces");
        assert_eq!(mtj.interlayer_couplings.len(), 1);
        assert_eq!(mtj.interlayer_couplings[0].marker_name, "Gamma_Ru");
        assert_eq!(mtj.interlayer_couplings[0].minus_facet_nodes.len(), 1);
        assert_eq!(mtj.interlayer_couplings[0].plus_facet_nodes.len(), 1);
        assert!((mtj.interlayer_couplings[0].j1_j_per_m2 + 0.65e-3).abs() < 1e-18);
        assert_eq!(mtj.exchange_bias_interfaces.len(), 1);
        assert_eq!(mtj.exchange_bias_interfaces[0].marker_name, "Gamma_IrMn");
        assert_eq!(mtj.interfacial_anisotropies.len(), 1);
        assert_eq!(
            mtj.interfacial_anisotropies[0].prescribed_delta_phi_v,
            Some(0.4)
        );
        let ms_elem = mtj
            .ms_element_field
            .as_ref()
            .expect("heterogeneous v3 stack should carry DG0 ms_element_field");
        assert_eq!(ms_elem.len(), 3);
        assert!(ms_elem.iter().any(|&v| v == 0.0));
        assert!(ms_elem.iter().any(|&v| (v - 1.25e6).abs() < 1.0));
        assert!(ms_elem.iter().any(|&v| (v - 1.10e6).abs() < 1.0));
    }

    #[test]
    fn mtj_m21_fem_rejects_missing_v3_and_preserves_m22_broken_h1_fail_closed() {
        let mut no_v3 = fem_m21_v3_spacer_problem();
        no_v3
            .geometry_assets
            .as_mut()
            .unwrap()
            .fem_domain_mesh_asset
            .as_mut()
            .unwrap()
            .build_report
            .as_mut()
            .unwrap()
            .mixed_layer_topology_certificate_v3 = None;
        let err = validate_mtj_problem_legality(&no_v3, BackendTarget::Fem, false)
            .expect_err("FEM MTJ without v3 certificate must fail closed");
        assert!(
            err.reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED)),
            "expected {ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}, got {:?}",
            err.reasons
        );

        let mut with_barrier = fem_m21_v3_spacer_problem();
        with_barrier.tunnel_barriers.push(TunnelBarrierInterfaceIR {
            id: "mgo".to_string(),
            schema_version: "mtj_tunnel_barrier.v1".to_string(),
            formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::MultilayerFacePair {
                lower_object_id: "pl".to_string(),
                upper_object_id: "rl".to_string(),
                axis: MultilayerAxisIR::Z,
            },
            ra_p: Some(8.0e-12),
            tmr_0: Some(1.5),
            g_p: None,
            g_ap: None,
            v_half: Some(0.5),
            bdr_c1_p: 0.0,
            bdr_c2_p: 0.0,
            bdr_c1_ap: 0.0,
            bdr_c2_ap: 0.0,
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
            barrier_thickness_m: Some(1.0e-9),
            reaction_on_reference: true,
            enabled: true,
        });
        with_barrier.problem_meta.runtime_metadata.insert(
            "mtj_terminal_potentials_v".to_string(),
            serde_json::json!({"minus_v": -0.05, "plus_v": 0.05}),
        );
        plan(&with_barrier).expect("FEM broken-H1 matched_facet_pair must plan in M2.2d-2");

        let mut relax_barrier = with_barrier.clone();
        relax_barrier.study = StudyIR::Relaxation {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
            dynamics: Some(with_barrier.study.dynamics().clone()),
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(1.0),
                energy_tolerance_j: None,
                max_steps: Some(10),
                max_relaxation_time_s: None,
            },
            sampling: with_barrier.study.sampling().clone(),
            mechanics: None,
        };
        let err = plan(&relax_barrier)
            .expect_err("FEM broken-H1 Relaxation must remain fail-closed");
        assert!(
            err.reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_BROKEN_H1_UNIMPLEMENTED)),
            "expected {ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}, got {:?}",
            err.reasons
        );
    }

    pub(super) fn fem_m22a_split_pair_fixture() -> (ProblemIR, MeshIR, MixedLayerTopologyCertificateV3IR) {
        let mut ir = fem_m21_v3_spacer_problem();
        {
            let domain_asset = ir
                .geometry_assets
                .as_mut()
                .unwrap()
                .fem_domain_mesh_asset
                .as_mut()
                .unwrap();
            let mesh = domain_asset.mesh.as_mut().unwrap();
            for i in 0..3 {
                mesh.nodes[6 + i] = mesh.nodes[3 + i];
            }
            let cert = domain_asset
                .build_report
                .as_mut()
                .unwrap()
                .mixed_layer_topology_certificate_v3
                .as_mut()
                .unwrap();
            for marker in &mut cert.interface_markers {
                if marker.marker_name == "Gamma_Ru" {
                    marker.pairing_kind = "split_coincident_pair".to_string();
                    marker.max_in_plane_offset_m = 0.0;
                }
            }
            for pair in &mut cert.body_separation_pairs {
                if pair.interface_marker_name.as_deref() == Some("Gamma_Ru") {
                    pair.contact_state = "touching_split_interface".to_string();
                    pair.min_gap_m = 0.0;
                }
            }
        }
        ir.tunnel_barriers.push(TunnelBarrierInterfaceIR {
            id: "mgo".to_string(),
            schema_version: "mtj_tunnel_barrier.v1".to_string(),
            formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::InterfaceMarker {
                marker_name: "Gamma_Ru".to_string(),
                minus_object_id: "pl".to_string(),
                plus_object_id: "rl".to_string(),
                normal: [0.0, 0.0, 1.0],
            },
            ra_p: Some(8.0e-12),
            tmr_0: Some(1.5),
            g_p: None,
            g_ap: None,
            v_half: None,
            bdr_c1_p: 0.0,
            bdr_c2_p: 0.0,
            bdr_c1_ap: 0.0,
            bdr_c2_ap: 0.0,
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
            barrier_thickness_m: Some(1.0e-9),
            reaction_on_reference: true,
            enabled: true,
        });
        let domain_asset = ir
            .geometry_assets
            .as_ref()
            .unwrap()
            .fem_domain_mesh_asset
            .as_ref()
            .unwrap();
        let mesh = domain_asset.mesh.as_ref().unwrap().clone();
        let cert = domain_asset
            .build_report
            .as_ref()
            .unwrap()
            .mixed_layer_topology_certificate_v3
            .as_ref()
            .unwrap()
            .clone();
        (ir, mesh, cert)
    }

    #[test]
    fn mtj_m22a_resolves_split_coincident_pair_tunnel_transport() {
        let (ir, mesh, cert) = fem_m22a_split_pair_fixture();
        let resolved = resolve_fem_mtj_tunnel_transport(&ir, &mesh, &cert)
            .expect("valid split_coincident_pair should resolve")
            .expect("expected Some(ResolvedFemMtjTransportIR)");
        assert_eq!(resolved.operator_version, "fem_charge_tunnel_broken_h1_robin.v1");
        assert_eq!(resolved.engine, "fem_charge_tunnel_robin_hypre_cpu_v1");
        assert_eq!(resolved.tunnel_barriers.len(), 1);
        let b = &resolved.tunnel_barriers[0];
        assert_eq!(b.minus_facet_nodes, vec![[3, 4, 5]]);
        assert_eq!(b.plus_facet_nodes, vec![[6, 7, 8]]);
        assert!((b.g_p_s_per_m2 - 1.25e11).abs() / 1.25e11 < 1e-12);
        assert!((b.g_ap_s_per_m2 - 5.0e10).abs() / 5.0e10 < 1e-12);
        assert!(resolved.element_conductivity_spm[0] > 0.0);
        assert_eq!(resolved.element_conductivity_spm[1], 0.0);
        assert!(resolved.element_conductivity_spm[2] > 0.0);
        assert_eq!(resolved.minus_terminal_nodes, vec![0, 1, 2]);
        assert_eq!(resolved.plus_terminal_nodes, vec![9, 10, 11]);
    }

    #[test]
    fn mtj_m22a_swaps_facets_and_terminals_on_flipped_selector() {
        let (mut ir, mesh, cert) = fem_m22a_split_pair_fixture();
        ir.tunnel_barriers[0].surface_selector = SurfaceSelectorIR::InterfaceMarker {
            marker_name: "Gamma_Ru".to_string(),
            minus_object_id: "rl".to_string(),
            plus_object_id: "pl".to_string(),
            normal: [0.0, 0.0, -1.0],
        };
        let resolved = resolve_fem_mtj_tunnel_transport(&ir, &mesh, &cert)
            .expect("flipped split_coincident_pair should resolve")
            .expect("expected Some(ResolvedFemMtjTransportIR)");
        let b = &resolved.tunnel_barriers[0];
        assert_eq!(b.minus_facet_nodes, vec![[6, 7, 8]]);
        assert_eq!(b.plus_facet_nodes, vec![[3, 4, 5]]);
        assert_eq!(b.unit_normal, [0.0, 0.0, -1.0]);
        assert_eq!(resolved.minus_terminal_nodes, vec![9, 10, 11]);
        assert_eq!(resolved.plus_terminal_nodes, vec![0, 1, 2]);
    }

    #[test]
    fn mtj_m22a_rejects_non_split_pairing_kind() {
        let (ir, mesh, mut cert) = fem_m22a_split_pair_fixture();
        for marker in &mut cert.interface_markers {
            if marker.marker_name == "Gamma_Ru" {
                marker.pairing_kind = "matched_facet_pair".to_string();
            }
        }
        resolve_fem_mtj_tunnel_transport(&ir, &mesh, &cert)
            .expect("matched_facet_pair must resolve cleanly in M2.2d-2")
            .expect("expected Some(ResolvedFemMtjTransportIR)");

        for marker in &mut cert.interface_markers {
            if marker.marker_name == "Gamma_Ru" {
                marker.pairing_kind = "conformal_shared".to_string();
            }
        }
        let err = resolve_fem_mtj_tunnel_transport(&ir, &mesh, &cert)
            .expect_err("conformal_shared must be rejected");
        assert!(
            err.reasons.iter().any(|r| {
                r.contains(ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED)
                    && r.contains("not a paired interface")
            }),
            "unexpected error: {:?}",
            err.reasons
        );
    }

    #[test]
    fn mtj_m22a_rejects_shared_split_dof_nodes() {
        let (ir, mesh, mut cert) = fem_m22a_split_pair_fixture();
        for marker in &mut cert.interface_markers {
            if marker.marker_name == "Gamma_Ru" {
                marker.facet_pairs[0].plus_nodes = marker.facet_pairs[0].minus_nodes;
            }
        }
        let err = resolve_fem_mtj_tunnel_transport(&ir, &mesh, &cert)
            .expect_err("shared minus/plus nodes must be rejected");
        assert!(
            err.reasons.iter().any(|r| r.contains("split DOF")),
            "unexpected error: {:?}",
            err.reasons
        );
    }

    #[test]
    fn mtj_m22a_returns_none_without_active_broken_h1_barrier() {
        let (mut ir, mesh, cert) = fem_m22a_split_pair_fixture();
        ir.tunnel_barriers.clear();
        let resolved = resolve_fem_mtj_tunnel_transport(&ir, &mesh, &cert)
            .expect("empty barriers should return Ok(None)");
        assert!(resolved.is_none());
    }

    fn fem_m22c_split_pair_problem() -> ProblemIR {
        let mut ir = saf_two_layer_problem();
        ir.couplings.clear();
        ir.backend_policy.requested_backend = BackendTarget::Fem;
        ir.backend_policy.execution_precision = ExecutionPrecision::Double;
        ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
            fdm: None,
            fem: Some(
                serde_json::from_value(serde_json::json!({"order": 1, "hmax": 5.0e-9}))
                    .expect("valid FemHintsIR"),
            ),
            hybrid: None,
        });
        ir.energy_terms = vec![
            EnergyTermIR::Exchange,
            EnergyTermIR::Zeeman {
                b: [0.0, 0.01, 0.0],
            },
        ];
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cpu"}),
        );
        ir.problem_meta.runtime_metadata.insert(
            "mtj_terminal_potentials_v".to_string(),
            serde_json::json!(0.35),
        );
        ir.interfacial_anisotropies[0].surface_selector = SurfaceSelectorIR::BoxFace {
            object_id: "rl".to_string(),
            face: BoxFaceSelectorIR::Bottom,
        };
        ir.interfacial_anisotropies[0].vcma_xi = 30.0e-15;
        ir.interfacial_anisotropies[0].barrier_thickness = Some(1.0e-9);
        ir.interfacial_anisotropies[0].tunnel_barrier_id = Some("mgo".to_string());
        ir.tunnel_barriers.push(TunnelBarrierInterfaceIR {
            id: "mgo".to_string(),
            schema_version: "mtj_tunnel_barrier.v1".to_string(),
            formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::InterfaceMarker {
                marker_name: "Gamma_MgO".to_string(),
                minus_object_id: "pl".to_string(),
                plus_object_id: "rl".to_string(),
                normal: [0.0, 0.0, 1.0],
            },
            ra_p: Some(8.0e-12),
            tmr_0: Some(1.5),
            g_p: None,
            g_ap: None,
            v_half: Some(0.55),
            bdr_c1_p: 0.1,
            bdr_c2_p: 0.4,
            bdr_c1_ap: -0.05,
            bdr_c2_ap: 0.25,
            torkance_dl_a1: 1.5e-4,
            torkance_dl_a2: 0.0,
            torkance_fl_b0: -1.0e-5,
            torkance_fl_b1: 2.0e-5,
            torkance_fl_b2: 0.0,
            v_breakdown: 1.5,
            breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
            refresh_mode: TunnelRefreshModeIR::PerRkStage,
            refresh_epsilon_m: None,
            barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
            barrier_thickness_m: Some(1.0e-9),
            reaction_on_reference: true,
            enabled: true,
        });
        ir.current_modules = vec![CurrentModuleIR::CurrentTransport {
            name: "mtj_charge".to_string(),
            model: CurrentTransportModelIR::PrescribedDensity,
            current_density: Some([0.0, 0.0, 0.0]),
            solve_region: None,
            conductivity_s_per_m: Some(2.0e6),
            coupling: TransportCouplingIR::default(),
            time_envelope: None,
            definition: None,
        }];
        ir.spin_torque_modules = vec![SpinTorqueModuleIR::InterfaceCpp {
            current_density: None,
            current_source: Some("mtj_charge".to_string()),
            degree: 0.5,
            spin_polarization: [1.0, 0.0, 0.0],
            interface_normal: [0.0, 0.0, 1.0],
            lambda_asymmetry: 1.0,
            epsilon_prime: 0.0,
        }];

        let s = 1.0e-8;
        let nodes = vec![
            [0.0, 0.0, 0.0],
            [s, 0.0, 0.0],
            [0.0, s, 0.0],
            [0.0, 0.0, 0.2 * s],
            [s, 0.0, 0.2 * s],
            [0.0, s, 0.2 * s],
            [0.0, 0.0, 0.2 * s],
            [s, 0.0, 0.2 * s],
            [0.0, s, 0.2 * s],
            [0.0, 0.0, 0.56 * s],
            [s, 0.0, 0.56 * s],
            [0.0, s, 0.56 * s],
        ];
        let cells = fullmag_ir::FemConnectivityIR {
            types: vec![
                fullmag_ir::FemCellTypeIR::Prism6,
                fullmag_ir::FemCellTypeIR::Prism6,
            ],
            offsets: vec![0, 6, 12],
            nodes: vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
            global_ordinals: vec![0, 1],
            mesh_parts: vec![
                fullmag_ir::FemCellMeshPartIR::Magnetic,
                fullmag_ir::FemCellMeshPartIR::Magnetic,
            ],
        };
        let facets = fullmag_ir::FemFacetConnectivityIR {
            types: vec![
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
            ],
            roles: vec![
                fullmag_ir::FemFacetRoleIR::MaterialInterface,
                fullmag_ir::FemFacetRoleIR::MaterialInterface,
                fullmag_ir::FemFacetRoleIR::MaterialInterface,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::Exterior,
            ],
            offsets: vec![0, 3, 6, 9, 12, 16, 20, 24, 28, 32, 36],
            nodes: vec![
                0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 0, 1, 4, 3, 1, 2, 5, 4, 2, 0, 3, 5, 6, 7, 10,
                9, 7, 8, 11, 10, 8, 6, 9, 11,
            ],
            global_ordinals: (0..10).collect(),
        };
        let mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "fem-m22c-split".to_string(),
            nodes,
            cells,
            element_markers: vec![1, 2],
            facets,
            boundary_markers: vec![101, 102, 103, 2, 2, 2, 2, 2, 2, 2],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
        let nodes_pl: BTreeSet<u32> = [0, 1, 2, 3, 4, 5].into_iter().collect();
        let nodes_rl: BTreeSet<u32> = [6, 7, 8, 9, 10, 11].into_iter().collect();
        let nod_pl = fullmag_ir::mixed_v3_node_order_digest(&nodes_pl);
        let nod_rl = fullmag_ir::mixed_v3_node_order_digest(&nodes_rl);
        let eod_pl = fullmag_ir::mixed_v3_element_order_digest(&[0]);
        let eod_rl = fullmag_ir::mixed_v3_element_order_digest(&[1]);
        let (d0, s0, v0) = test_prism6_jacobian_and_volume(
            &mesh.cells.item_nodes(0).unwrap().iter().map(|&n| mesh.nodes[n as usize]).collect::<Vec<_>>(),
        );
        let (d1, s1, v1) = test_prism6_jacobian_and_volume(
            &mesh.cells.item_nodes(1).unwrap().iter().map(|&n| mesh.nodes[n as usize]).collect::<Vec<_>>(),
        );
        let all_d: Vec<f64> = d0.into_iter().chain(d1).collect();
        let all_s: Vec<f64> = s0.into_iter().chain(s1).collect();
        let jmin = all_d.iter().copied().min_by(f64::total_cmp).unwrap();
        let sjmin = all_s.iter().copied().min_by(f64::total_cmp).unwrap();
        let sjp05 = test_p05(all_s);
        let area = fem_triangle_area_m2(&mesh, [3, 4, 5]).unwrap();
        let mut gamma_irmn = InterfaceMarkerV3IR {
            marker_name: "Gamma_IrMn".to_string(),
            minus_facet_marker: 101,
            plus_facet_marker: None,
            minus_object_id: "pl".to_string(),
            plus_object_id: None,
            unit_normal: [0.0, 0.0, -1.0],
            pairing_kind: "single_sided".to_string(),
            facet_count: 1,
            area_m2: area,
            max_in_plane_offset_m: 0.0,
            facet_pairs: Vec::new(),
            single_sided_facets: vec![InterfaceSingleFacetV3IR {
                facet_global_ordinal: 0,
                nodes: [0, 1, 2],
                area_m2: area,
            }],
            interface_topology_digest: String::new(),
        };
        gamma_irmn.interface_topology_digest =
            fullmag_ir::mixed_v3_interface_marker_digest(&gamma_irmn).unwrap();
        let mut gamma_mgo = InterfaceMarkerV3IR {
            marker_name: "Gamma_MgO".to_string(),
            minus_facet_marker: 102,
            plus_facet_marker: Some(103),
            minus_object_id: "pl".to_string(),
            plus_object_id: Some("rl".to_string()),
            unit_normal: [0.0, 0.0, 1.0],
            pairing_kind: "split_coincident_pair".to_string(),
            facet_count: 1,
            area_m2: area,
            max_in_plane_offset_m: 0.0,
            facet_pairs: vec![fullmag_ir::InterfaceFacetPairV3IR {
                minus_facet_global_ordinal: 1,
                plus_facet_global_ordinal: 2,
                minus_nodes: [3, 4, 5],
                plus_nodes: [6, 7, 8],
                area_m2: area,
            }],
            single_sided_facets: Vec::new(),
            interface_topology_digest: String::new(),
        };
        gamma_mgo.interface_topology_digest =
            fullmag_ir::mixed_v3_interface_marker_digest(&gamma_mgo).unwrap();

        let make_mat = |object_id: &str, nod: &str, eod: &str, marker: u32, mat: &MaterialIR| {
            let mut field = fullmag_ir::BodyMaterialFieldV3IR {
                object_id: object_id.to_string(),
                field_basis: "element_dg0".to_string(),
                coefficient_domains: vec![
                    "Ms".to_string(),
                    "Aex".to_string(),
                    "alpha".to_string(),
                    "Ku1".to_string(),
                    "anisotropy_axis".to_string(),
                ],
                air_interpolation_policy: "forbidden".to_string(),
                cross_body_interpolation_policy: "forbidden".to_string(),
                node_order_digest: nod.to_string(),
                element_order_digest: eod.to_string(),
                field_digest: String::new(),
                values: BTreeMap::from([
                    ("Ms".to_string(), serde_json::json!(mat.saturation_magnetisation)),
                    ("Aex".to_string(), serde_json::json!(mat.exchange_stiffness)),
                    ("alpha".to_string(), serde_json::json!(mat.damping)),
                    ("Ku1".to_string(), serde_json::json!(0.0)),
                    ("anisotropy_axis".to_string(), serde_json::json!([0.0, 0.0, 1.0])),
                ]),
            };
            field.field_digest = fullmag_ir::mixed_v3_body_material_field_digest(
                &field, "v3", &topo, marker, marker,
            )
            .unwrap();
            field
        };
        let ties = vec![[3, 6], [4, 7], [5, 8]];
        let ties_digest = fullmag_ir::mixed_v3_scalar_tie_pairs_digest(&ties);
        let mut cert = MixedLayerTopologyCertificateV3IR {
            schema_version: fullmag_ir::MIXED_CERTIFICATE_V3_SCHEMA_VERSION.to_string(),
            certificate_status: "accepted".to_string(),
            magnetic_regions: vec![
                fullmag_ir::MagneticRegionV3IR {
                    object_id: "pl".to_string(),
                    body_marker: 1,
                    material_marker: 1,
                    geometry_kind: "box".to_string(),
                    frustum_radii_m: None,
                    material_basis: "element_dg0".to_string(),
                    cell_family_counts: BTreeMap::from([("prism6".to_string(), 1)]),
                    node_count: 6,
                    element_count: 1,
                    volume_m3: v0,
                    node_order_digest: nod_pl.clone(),
                    element_order_digest: eod_pl.clone(),
                    exact_sweep: Some(fullmag_ir::ExactSweepEvidenceV3IR {
                        sweep_direction_requested: "z".to_string(),
                        sweep_direction_resolved: "z".to_string(),
                        requested_layer_count: 1,
                        realized_layer_count: 1,
                        magnetic_plane_coordinates_m: vec![0.0, 0.2 * s],
                        plane_tolerance_m: 1.0e-12,
                        topology_fingerprint_version: "v3".to_string(),
                        topology_fingerprint: topo.clone(),
                        node_order_digest: nod_pl.clone(),
                    }),
                },
                fullmag_ir::MagneticRegionV3IR {
                    object_id: "rl".to_string(),
                    body_marker: 2,
                    material_marker: 2,
                    geometry_kind: "box".to_string(),
                    frustum_radii_m: None,
                    material_basis: "element_dg0".to_string(),
                    cell_family_counts: BTreeMap::from([("prism6".to_string(), 1)]),
                    node_count: 6,
                    element_count: 1,
                    volume_m3: v1,
                    node_order_digest: nod_rl.clone(),
                    element_order_digest: eod_rl.clone(),
                    exact_sweep: Some(fullmag_ir::ExactSweepEvidenceV3IR {
                        sweep_direction_requested: "z".to_string(),
                        sweep_direction_resolved: "z".to_string(),
                        requested_layer_count: 1,
                        realized_layer_count: 1,
                        magnetic_plane_coordinates_m: vec![0.2 * s, 0.56 * s],
                        plane_tolerance_m: 1.0e-12,
                        topology_fingerprint_version: "v3".to_string(),
                        topology_fingerprint: topo.clone(),
                        node_order_digest: nod_rl.clone(),
                    }),
                },
            ],
            spacer_regions: Vec::new(),
            body_separation_pairs: vec![fullmag_ir::BodyPairContactV3IR {
                body_a: "pl".to_string(),
                body_b: "rl".to_string(),
                contact_state: "touching_split_interface".to_string(),
                min_gap_m: 0.0,
                shared_node_count: 0,
                spacer_id: None,
                interface_marker_name: Some("Gamma_MgO".to_string()),
            }],
            interface_markers: vec![gamma_irmn, gamma_mgo],
            body_material_fields: vec![
                make_mat("pl", &nod_pl, &eod_pl, 1, &ir.materials[0]),
                make_mat("rl", &nod_rl, &eod_rl, 2, &ir.materials[1]),
            ],
            scalar_potential_tie_pairs: ties,
            scalar_potential_tie_pairs_digest: Some(ties_digest),
            requested_algorithm_3d: 1,
            transition_algorithm_3d: 1,
            tetrahedral_algorithm_3d: 1,
            optimizer: None,
            optimizer_iterations: 0,
            requested_sweep_direction: "z".to_string(),
            resolved_sweep_direction: "z".to_string(),
            transition_shell_thickness_m: 0.0,
            transition_shell_interface_tri3_count: 0,
            interface_marker: 10,
            outer_boundary_marker: 2,
            magnetic_bounds_min_m: [0.0, 0.0, 0.0],
            magnetic_bounds_max_m: [s, s, 0.56 * s],
            airbox_bounds_min_m: [0.0, 0.0, 0.0],
            airbox_bounds_max_m: [s, s, 0.56 * s],
            magnetic_bounds_relative_error: 0.0,
            airbox_bounds_relative_error: 0.0,
            jacobian_minima_m3_by_family: BTreeMap::from([("prism6".to_string(), jmin)]),
            quality_metric: fullmag_ir::MIXED_V3_QUALITY_METRIC.to_string(),
            scaled_jacobian_minima_by_family: BTreeMap::from([("prism6".to_string(), sjmin)]),
            scaled_jacobian_p05_by_family: BTreeMap::from([("prism6".to_string(), sjp05)]),
            magnetic_volume_m3: v0 + v1,
            expected_magnetic_volume_m3: v0 + v1,
            magnetic_relative_volume_error: 0.0,
            air_volume_m3: 0.0,
            shared_domain_volume_m3: v0 + v1,
            expected_shared_domain_volume_m3: v0 + v1,
            shared_domain_relative_volume_error: 0.0,
            marker_coverage_complete: true,
            nonconforming_face_count: 0,
            orphan_face_count: 0,
            nonmanifold_face_count: 0,
            coincident_interface_face_count: 0,
            deterministic_inputs: fullmag_ir::mixed_v3_deterministic_inputs(
                fullmag_ir::MIXED_V3_STRATEGY_BODY_ONLY,
                1,
                1,
                1,
                None,
                0,
            ),
            fallbacks_triggered: Vec::new(),
            topology_fingerprint_version: "v3".to_string(),
            topology_fingerprint: topo,
            certificate_digest: String::new(),
            gmsh_version: fullmag_ir::MIXED_V3_GMSH_VERSION.to_string(),
            strategy: fullmag_ir::MIXED_V3_STRATEGY_BODY_ONLY.to_string(),
            effective_gmsh_thread_count: 1,
            cell_family_counts_by_marker: BTreeMap::from([
                ("1".to_string(), BTreeMap::from([("prism6".to_string(), 1)])),
                ("2".to_string(), BTreeMap::from([("prism6".to_string(), 1)])),
            ]),
            cell_family_counts_by_part: BTreeMap::from([(
                "magnetic".to_string(),
                BTreeMap::from([("prism6".to_string(), 2)]),
            )]),
            facet_family_counts_by_role_marker: BTreeMap::from([
                (
                    "exterior:2".to_string(),
                    BTreeMap::from([("quad4".to_string(), 6), ("tri3".to_string(), 1)]),
                ),
                (
                    "material_interface:101".to_string(),
                    BTreeMap::from([("tri3".to_string(), 1)]),
                ),
                (
                    "material_interface:102".to_string(),
                    BTreeMap::from([("tri3".to_string(), 1)]),
                ),
                (
                    "material_interface:103".to_string(),
                    BTreeMap::from([("tri3".to_string(), 1)]),
                ),
            ]),
        };
        cert.certificate_digest = fullmag_ir::mixed_v3_certificate_digest(&cert).unwrap();

        let region_markers = vec![
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "pl".to_string(),
                marker: 1,
            },
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "rl".to_string(),
                marker: 2,
            },
        ];
        ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fem_mesh_assets: Vec::new(),
            fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
                mesh_source: None,
                mesh: Some(mesh),
                region_markers: region_markers.clone(),
                object_region_markers: Vec::new(),
                build_report: Some(FemSharedDomainBuildReportIR {
                    build_mode: "shared_domain".to_string(),
                    fallbacks_triggered: Some(Vec::new()),
                    effective_airbox_target: None,
                    effective_airbox_hmax: None,
                    effective_per_object_targets: std::collections::HashMap::new(),
                    region_markers,
                    object_region_markers: Vec::new(),
                    used_size_field_kinds: Vec::new(),
                    size_fields_realized: Vec::new(),
                    operation_statuses: Vec::new(),
                    thin_film_diagnostics: Vec::new(),
                    magnetic_submesh_signatures: Vec::new(),
                    selector_resolution: Vec::new(),
                    orphan_entities: Vec::new(),
                    rejected_element_types: Vec::new(),
                    degraded: false,
                    authored_regions_count: Some(2),
                    realized_regions_count: Some(2),
                    mixed_layer_topology_certificate: None,
                    mixed_layer_topology_certificate_v2: None,
                    mixed_layer_topology_certificate_v3: Some(cert),
                    pure_prism_topology_certificate: None,
                    mixed_topology_provenance: None,
                    mesh_statistics: None,
                }),
            }),
            fdm_grid_assets: Vec::new(),
        });
        ir
    }

    #[test]
    fn mtj_m22c_admits_fem_cpu_split_tunnel_transport_interface_stt_and_dynamic_vcma() {
        let ir = fem_m22c_split_pair_problem();
        let execution = plan(&ir).expect("FEM CPU M2.2c split MTJ stack should plan");
        let fullmag_ir::BackendPlanIR::Fem(fem_plan) = execution.backend_plan else {
            panic!("expected BackendPlanIR::Fem");
        };
        let mtj = fem_plan
            .mtj_interfaces
            .expect("FEM M2.2c plan must carry mtj_interfaces");
        assert_eq!(mtj.use_consistent_mass, Some(false));
        assert_eq!(mtj.interfacial_anisotropies.len(), 1);
        assert_eq!(mtj.interfacial_anisotropies[0].prescribed_delta_phi_v, None);
        let tr = mtj
            .tunnel_transport
            .expect("FEM M2.2c plan must carry resolved tunnel_transport");
        assert!((tr.minus_terminal_potential_v - 0.35).abs() < 1e-15);
        assert_eq!(tr.plus_terminal_potential_v, 0.0);
        assert!(tr.enable_interface_stt);
        assert!(tr.bind_vcma_voltage_view);
    }

    #[test]
    fn mtj_m22c_admits_fem_gpu_fp64_and_rejects_invalid_forced_gpu_without_fallback() {
        let mut ir = fem_m22c_split_pair_problem();
        ir.validation_profile.execution_mode = ExecutionMode::Strict;
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cuda"}),
        );
        let execution = plan(&ir).expect("FEM GPU FP64 broken_h1_robin must plan in M2.2e");
        let fullmag_ir::BackendPlanIR::Fem(fem_plan) = execution.backend_plan else {
            panic!("expected BackendPlanIR::Fem");
        };
        let tr = fem_plan
            .mtj_interfaces
            .expect("FEM GPU M2.2e plan must carry mtj_interfaces")
            .tunnel_transport
            .expect("FEM GPU M2.2e plan must carry resolved tunnel_transport");
        assert_eq!(tr.engine, "fem_charge_tunnel_robin_cudss_cuda_v1");
        assert!(tr.enable_interface_stt);
        assert!(tr.bind_vcma_voltage_view);
        assert_eq!(
            fem_plan
                .mesh_build_report
                .as_ref()
                .and_then(|r| r.mixed_topology_provenance.as_ref())
                .map(|p| p.requested_device),
            Some(fullmag_ir::ExecutionDevice::Gpu),
            "runtime_selection.device=cuda must normalize mixed_topology_provenance.requested_device to Gpu"
        );

        // Forced GPU FP32 must fail closed without silent CPU fallback.
        let mut fp32 = ir.clone();
        fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
        let err_fp32 = plan(&fp32).expect_err("FEM GPU FP32 broken_h1_robin must fail closed");
        assert!(
            err_fp32
                .reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)),
            "expected {ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}, got {:?}",
            err_fp32.reasons
        );

        // Forced GPU + fixed-step Heun thermal noise (>0 K) plans legally on FEM GPU (M3.3a).
        let mut thermal_fixed = ir.clone();
        thermal_fixed.temperature = Some(300.0);
        if let StudyIR::TimeEvolution {
            dynamics:
                DynamicsIR::Llg {
                    integrator,
                    fixed_timestep,
                    adaptive_timestep,
                    ..
                },
            ..
        } = &mut thermal_fixed.study
        {
            *integrator = "heun".to_string();
            *fixed_timestep = Some(5.0e-15);
            *adaptive_timestep = None;
        } else {
            panic!("expected StudyIR::TimeEvolution");
        }
        let therm_exec = plan(&thermal_fixed).expect("FEM GPU fixed-step Heun thermal broken_h1_robin must plan");
        let fullmag_ir::BackendPlanIR::Fem(therm_fem_plan) = therm_exec.backend_plan else {
            panic!("expected BackendPlanIR::Fem");
        };
        assert_eq!(therm_fem_plan.temperature, Some(300.0));
        assert_eq!(
            therm_fem_plan.thermal_seed_config,
            Some(fullmag_ir::ThermalSeedConfig {
                runtime_stream: None,
                policy: fullmag_ir::SeedPolicy::SystemEntropy,
                seed: None,
            })
        );

        // Forced GPU + adaptive rk45 thermal noise must fail closed without silent CPU fallback.
        let mut thermal_adaptive = ir.clone();
        thermal_adaptive.temperature = Some(300.0);
        if let StudyIR::TimeEvolution {
            dynamics:
                DynamicsIR::Llg {
                    integrator,
                    fixed_timestep,
                    adaptive_timestep,
                    ..
                },
            ..
        } = &mut thermal_adaptive.study
        {
            *integrator = "rk45".to_string();
            *fixed_timestep = None;
            *adaptive_timestep = Some(fullmag_ir::AdaptiveTimeStepIR {
                tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::Advanced,
                atol: 1.0e-6,
                rtol: 1.0e-4,
                dt_initial: Some(1.0e-15),
                dt_min: 1.0e-16,
                dt_max: Some(1.0e-14),
                safety: 0.9,
                growth_limit: 2.0,
                shrink_limit: 0.2,
                max_spin_rotation: None,
                norm_tolerance: None,
            });
        } else {
            panic!("expected StudyIR::TimeEvolution");
        }
        let err_therm = plan(&thermal_adaptive).expect_err("FEM GPU adaptive thermal broken_h1_robin must fail closed");
        assert!(
            err_therm
                .reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)),
            "expected {ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}, got {:?}",
            err_therm.reasons
        );

        // Forced GPU + abm3 must fail closed without silent CPU fallback.
        let mut abm3 = ir;
        if let StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg { integrator, .. },
            ..
        } = &mut abm3.study
        {
            *integrator = "abm3".to_string();
        } else {
            panic!("expected StudyIR::TimeEvolution");
        }
        let err_abm3 = plan(&abm3).expect_err("FEM GPU abm3 broken_h1_robin must fail closed");
        assert!(
            err_abm3
                .reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)),
            "expected {ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}, got {:?}",
            err_abm3.reasons
        );
    }

    #[test]
    fn mtj_m22d1_admits_fem_external_circuit_and_oersted_and_fails_closed() {
        let mut bad_v = fem_m22c_split_pair_problem();
        bad_v.problem_meta.runtime_metadata.insert(
            "mtj_terminal_potentials_v".to_string(),
            serde_json::json!("bad"),
        );
        let err = plan(&bad_v).expect_err("invalid mtj_terminal_potentials_v must fail closed");
        assert!(
            err.reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)),
            "expected {ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}, got {:?}",
            err.reasons
        );

        let base_circuit = |topo: ExternalCircuitTopologyIR| ExternalCircuitIR {
            id: "circ_fem".to_string(),
            schema_version: "mtj_external_circuit.v1".to_string(),
            topology: topo,
            tunnel_barrier_id: "mgo".to_string(),
            top_terminal_id: "rl".to_string(),
            bottom_terminal_id: "pl".to_string(),
            dc_bias_current: 0.0,
            dc_bias_voltage: Some(0.2),
            dc_envelope: None,
            rf_power_dbm: Some(-20.0),
            rf_frequency_hz: Some(2.0e9),
            rf_phase_rad: 0.0,
            z0: 50.0,
            r_series: if topo == ExternalCircuitTopologyIR::FourTerminal {
                0.0
            } else {
                5.0
            },
            r_shunt: None,
            c_pad: 5.0e-15,
            l_field_line: if topo == ExternalCircuitTopologyIR::SeriesRectenna {
                0.5e-9
            } else {
                0.0
            },
            bias_tee_c: Some(1.0e-12),
            bias_tee_l: Some(1.0e-9),
            r_load: None,
            field_line_drive: match topo {
                ExternalCircuitTopologyIR::FourTerminal => None,
                ExternalCircuitTopologyIR::TwoTerminalWithFieldLine => Some(serde_json::json!({
                    "kind": "analytic_strip",
                    "width_m": 200.0e-9,
                    "height_m": 80.0e-9,
                    "direction": [1.0, 0.0, 0.0],
                    "current_a": 1.0e-3
                })),
                ExternalCircuitTopologyIR::SeriesRectenna => Some(serde_json::json!({
                    "kind": "analytic_strip",
                    "width_m": 200.0e-9,
                    "height_m": 80.0e-9,
                    "direction": [1.0, 0.0, 0.0]
                })),
            },
            enabled: true,
        };

        let circuit_base_problem = || {
            let mut p = fem_m22c_split_pair_problem();
            p.problem_meta.runtime_metadata.remove("mtj_terminal_potentials_v");
            p
        };

        // 1. Admits FourTerminal + OerstedField + electrical & spin_diode scalar outputs.
        let mut ir_4t = circuit_base_problem();
        ir_4t.external_circuits.push(base_circuit(ExternalCircuitTopologyIR::FourTerminal));
        ir_4t.energy_terms.push(EnergyTermIR::OerstedField {
            id: Some("mtj_oersted".to_string()),
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "mtj_charge".to_string(),
            realization: None,
        });
        if let StudyIR::TimeEvolution { sampling, .. } = &mut ir_4t.study {
            sampling.outputs.push(OutputIR::Scalar {
                name: "mtj_resistance".to_string(),
                every_seconds: 1.0e-12,
            });
            sampling.outputs.push(OutputIR::Scalar {
                name: "spin_diode_rectified_voltage".to_string(),
                every_seconds: 1.0e-12,
            });
        }
        let exec_4t = plan(&ir_4t).expect("FEM M2.2d-1 4T + Oersted should plan");
        assert!(exec_4t
            .provenance
            .notes
            .iter()
            .any(|n| n == "mtj:engine:mtj_circuit_stage_dae_cpu_v1"));
        assert!(exec_4t
            .provenance
            .notes
            .iter()
            .any(|n| n == "mtj:operator:mtj_multi_source_oersted_superposition.v1"));
        let fullmag_ir::BackendPlanIR::Fem(fem_4t) = exec_4t.backend_plan else {
            panic!("expected FEM plan");
        };
        let tr_4t = fem_4t
            .mtj_interfaces
            .expect("mtj_interfaces")
            .tunnel_transport
            .expect("tunnel_transport");
        assert!(tr_4t.external_circuit.is_some());
        assert!(tr_4t.oersted.enabled);

        // 2. Admits TwoTerminalWithFieldLine (AnalyticStrip) & SeriesRectenna.
        for topo in [
            ExternalCircuitTopologyIR::TwoTerminalWithFieldLine,
            ExternalCircuitTopologyIR::SeriesRectenna,
        ] {
            let mut ir_t = circuit_base_problem();
            let mut c = base_circuit(topo);
            if topo == ExternalCircuitTopologyIR::SeriesRectenna {
                // SeriesRectenna forbids independent current_a on field_line_drive.
                c.field_line_drive = Some(serde_json::json!({
                    "kind": "analytic_strip",
                    "width_m": 200.0e-9,
                    "height_m": 80.0e-9,
                    "direction": [1.0, 0.0, 0.0]
                }));
            }
            ir_t.external_circuits.push(c);
            let exec_t = plan(&ir_t).expect("FEM 2T+FL / SeriesRectenna should plan");
            let fullmag_ir::BackendPlanIR::Fem(fem_t) = exec_t.backend_plan else {
                panic!("expected FEM plan");
            };
            let tr_t = fem_t.mtj_interfaces.unwrap().tunnel_transport.unwrap();
            assert!(tr_t.oersted.enabled);
            assert!(tr_t.oersted.field_line_basis.is_some());
        }

        // 3. Rejects duplicate drive (ExternalCircuit + runtime_metadata.mtj_terminal_potentials_v).
        let mut dup = circuit_base_problem();
        dup.external_circuits.push(base_circuit(ExternalCircuitTopologyIR::FourTerminal));
        dup.problem_meta.runtime_metadata.insert(
            "mtj_terminal_potentials_v".to_string(),
            serde_json::json!(0.15),
        );
        let err_dup = plan(&dup).expect_err("duplicate terminal drive on FEM must fail closed");
        assert!(
            err_dup
                .reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)),
            "expected {ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}, got {:?}",
            err_dup.reasons
        );

        // 4. Admits FEM GPU FP64 with ExternalCircuit (4T, 2T+FL, SeriesRectenna), while FP32 fails closed.
        for topo in [
            ExternalCircuitTopologyIR::FourTerminal,
            ExternalCircuitTopologyIR::TwoTerminalWithFieldLine,
            ExternalCircuitTopologyIR::SeriesRectenna,
        ] {
            let mut gpu = circuit_base_problem();
            gpu.external_circuits.push(base_circuit(topo));
            gpu.validation_profile.execution_mode = ExecutionMode::Strict;
            gpu.problem_meta.runtime_metadata.insert(
                "runtime_selection".to_string(),
                serde_json::json!({"device": "cuda"}),
            );
            let planned_gpu = plan(&gpu).expect("FEM GPU FP64 ExternalCircuit must plan in M2.2e");
            let fullmag_ir::BackendPlanIR::Fem(fem_gpu) = planned_gpu.backend_plan else {
                panic!("expected FEM plan");
            };
            let tr_gpu = fem_gpu.mtj_interfaces.unwrap().tunnel_transport.unwrap();
            assert_eq!(tr_gpu.engine, "fem_charge_tunnel_robin_cudss_cuda_v1");
            assert!(
                tr_gpu
                    .provenance_identifiers
                    .iter()
                    .any(|id| id == "engine:mtj_circuit_stage_dae_cuda_v1"),
                "expected CUDA circuit engine provenance identifier, got {:?}",
                tr_gpu.provenance_identifiers
            );
        }

        let mut gpu_fp32 = circuit_base_problem();
        gpu_fp32
            .external_circuits
            .push(base_circuit(ExternalCircuitTopologyIR::FourTerminal));
        gpu_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
        gpu_fp32.validation_profile.execution_mode = ExecutionMode::Strict;
        gpu_fp32.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cuda"}),
        );
        let err_gpu_fp32 = plan(&gpu_fp32).expect_err("FEM GPU FP32 ExternalCircuit must fail closed");
        assert!(
            err_gpu_fp32
                .reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)),
            "expected {ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}, got {:?}",
            err_gpu_fp32.reasons
        );

        // 5. Admits SolvedAntennaDrive field_line_drive on FEM (CPU & GPU) and fails closed on missing drive or projection.
        let mut ant_missing = circuit_base_problem();
        let mut c_ant_missing = base_circuit(ExternalCircuitTopologyIR::TwoTerminalWithFieldLine);
        c_ant_missing.r_series = 5.0;
        c_ant_missing.field_line_drive = Some(serde_json::json!({ "drive_id": "ant1" }));
        ant_missing.external_circuits.push(c_ant_missing);
        let err_ant_missing = plan(&ant_missing)
            .expect_err("SolvedAntennaDrive referencing missing drive_id on FEM must fail closed");
        assert!(
            err_ant_missing
                .reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)
                    && r.contains("missing solved_antenna_drive 'ant1'")),
            "expected {ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH} missing drive, got {:?}",
            err_ant_missing.reasons
        );

        let solved_drive_fixture = fullmag_ir::SolvedAntennaDriveIR {
            id: "ant1".to_string(),
            name: "Field line antenna".to_string(),
            projection_ref: "proj_fl".to_string(),
            port_mode_id: "port_1".to_string(),
            peak_current_a: 2.0e-3,
            waveform: fullmag_ir::TimeDependenceIR::Constant,
            bandwidth_declaration: None,
            time_origin: fullmag_ir::FieldTimeOriginIR::StageLocal,
            activation: fullmag_ir::DriveActivationIR::AllTimeEvolution {},
        };
        let proj_fixture = fullmag_ir::AntennaTargetProjectionRefIR {
            id: "proj_fl".to_string(),
            solution: fullmag_ir::AntennaSolutionRefIR::StageOutput(
                fullmag_ir::AntennaStageOutputRefIR::StageOutput {
                    stage_id: "stage_fl".to_string(),
                    output_id: "H_ant_basis".to_string(),
                },
            ),
            target: fullmag_ir::FieldTargetIR::Global {},
            output_id: "h_fl".to_string(),
        };

        let attach_antenna_stage_context = |ir: &mut ProblemIR| {
            for (name, z) in [("fl_strip", 210.0e-9), ("fl_ret", 240.0e-9)] {
                ir.geometry.entries.push(GeometryEntryIR::Translate {
                    name: name.to_string(),
                    base: Box::new(GeometryEntryIR::Box {
                        name: format!("{name}_box"),
                        size: [200.0e-9, 200.0e-9, 20.0e-9],
                    }),
                    by: [0.0, 0.0, z],
                });
            }
            let mut strip_def: fullmag_ir::ChargeTransportDefinitionIR = serde_json::from_value(
                serde_json::json!({
                    "domain": [{"object_id": "fl_strip"}, {"object_id": "fl_ret"}],
                    "materials": [],
                    "boundaries": [
                        {
                            "id": "fl_in",
                            "kind": "voltage_electrode",
                            "potential_V": 1.0,
                            "surfaces": [{"object_id": "fl_strip", "surface_id": "x_min", "orientation": [-1.0, 0.0, 0.0]}]
                        },
                        {
                            "id": "fl_out",
                            "kind": "voltage_electrode",
                            "potential_V": 0.0,
                            "surfaces": [{"object_id": "fl_strip", "surface_id": "x_max", "orientation": [1.0, 0.0, 0.0]}]
                        },
                        {
                            "id": "ret_in",
                            "kind": "voltage_electrode",
                            "potential_V": 0.0,
                            "surfaces": [{"object_id": "fl_ret", "surface_id": "x_min", "orientation": [-1.0, 0.0, 0.0]}]
                        },
                        {
                            "id": "ret_out",
                            "kind": "voltage_electrode",
                            "potential_V": 1.0,
                            "surfaces": [{"object_id": "fl_ret", "surface_id": "x_max", "orientation": [1.0, 0.0, 0.0]}]
                        }
                    ],
                    "gauge": "dirichlet_reference",
                    "solver": {
                        "engine": "cg",
                        "linear": {
                            "relative_tolerance": 1.0e-10,
                            "absolute_tolerance": 0.0,
                            "max_iterations": 100
                        },
                        "operator_version": "fem_charge_conforming_h1_p1.transparent.v1",
                        "physical_residual_version": "charge_balance_integrated_l2.v1"
                    }
                }),
            )
            .expect("valid strip ChargeTransportDefinitionIR");
            strip_def.materials = strip_def
                .domain
                .iter()
                .map(|r| fullmag_ir::ChargeTransportMaterialAssignmentIR {
                    region: r.clone(),
                    material: fullmag_ir::ChargeTransportMaterialIR {
                        sigma_spm: 1.0e7,
                        sigma_parallel_spm: None,
                        sigma_perpendicular_spm: None,
                        sigma_ahe_spm: None,
                    },
                })
                .collect();
            ir.current_modules.push(CurrentModuleIR::CurrentTransport {
                name: "fl_strip_charge".to_string(),
                model: CurrentTransportModelIR::OhmicPoisson,
                current_density: None,
                solve_region: None,
                conductivity_s_per_m: None,
                coupling: TransportCouplingIR::OneWay,
                time_envelope: None,
                definition: Some(strip_def),
            });
            ir.antenna_port_modes.push(fullmag_ir::AntennaPortModeIR {
                schema_version: fullmag_ir::ANTENNA_PORT_MODE_SCHEMA_VERSION_V2.to_string(),
                id: "port_1".to_string(),
                source_object_id: "fl_strip".to_string(),
                current_transport_id: "fl_strip_charge".to_string(),
                branches: vec![
                    fullmag_ir::AntennaPortBranchV2IR {
                        id: "main".to_string(),
                        inlet_terminal_ref: "fl_in".to_string(),
                        outlet_terminal_ref: "fl_out".to_string(),
                        signed_weight: 1.0,
                    },
                    fullmag_ir::AntennaPortBranchV2IR {
                        id: "ret".to_string(),
                        inlet_terminal_ref: "ret_in".to_string(),
                        outlet_terminal_ref: "ret_out".to_string(),
                        signed_weight: -1.0,
                    },
                ],
                normalization: None,
                normalization_current_a: fullmag_ir::ANTENNA_NORMALIZATION_CURRENT_A,
            });
            ir.antenna_field_solve_stages
                .push(fullmag_ir::AntennaFieldSolveStageIR {
                    id: "stage_fl".to_string(),
                    source_object_id: "fl_strip".to_string(),
                    current_transport_id: "fl_strip_charge".to_string(),
                    port_mode_ids: vec!["port_1".to_string()],
                    conservative_current_view_ref: Some("fl_strip_charge:rt0".to_string()),
                    retained_current_source: None,
                    retained_source_preparation: None,
                    model: fullmag_ir::AntennaFieldModelIR::QuasistaticConductionBiotSavart3d,
                    oersted_realization:
                        fullmag_ir::AntennaOerstedRealizationIR::DirectTetraQuadrature,
                    surface_field_policy: None,
                    conductor_mesh_policy: "full_3d".to_string(),
                    field_sampling_domain: fullmag_ir::FieldTargetIR::Global {},
                    target_refs: vec![fullmag_ir::FieldTargetIR::Global {}],
                    solver_policy: "direct".to_string(),
                    outputs: vec![fullmag_ir::AntennaNamedOutputIR {
                        id: "H_ant_basis".to_string(),
                        quantity: "H_ant_basis".to_string(),
                    }],
                });
        };

        let mut ant_no_proj = circuit_base_problem();
        attach_antenna_stage_context(&mut ant_no_proj);
        ant_no_proj.solved_antenna_drives.push(solved_drive_fixture.clone());
        let mut c_no_proj = base_circuit(ExternalCircuitTopologyIR::SeriesRectenna);
        c_no_proj.field_line_drive = Some(serde_json::json!({ "drive_id": "ant1" }));
        ant_no_proj.external_circuits.push(c_no_proj);
        let err_no_proj = plan(&ant_no_proj)
            .expect_err("SolvedAntennaDrive missing projection_ref must fail closed");
        assert!(
            err_no_proj.reasons.iter().any(|r| {
                r.contains("invalid projection")
                    || (r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)
                        && r.contains("missing projection 'proj_fl'"))
            }),
            "expected invalid/missing projection rejection, got {:?}",
            err_no_proj.reasons
        );

        for use_gpu in [false, true] {
            for topo in [
                ExternalCircuitTopologyIR::TwoTerminalWithFieldLine,
                ExternalCircuitTopologyIR::SeriesRectenna,
            ] {
                let mut ant_ok = circuit_base_problem();
                attach_antenna_stage_context(&mut ant_ok);
                ant_ok.solved_antenna_drives.push(solved_drive_fixture.clone());
                ant_ok.antenna_target_projections.push(proj_fixture.clone());
                let mut c_ok = base_circuit(topo);
                c_ok.field_line_drive = Some(serde_json::json!({ "drive_id": "ant1" }));
                ant_ok.external_circuits.push(c_ok);
                if use_gpu {
                    ant_ok.validation_profile.execution_mode = ExecutionMode::Strict;
                    ant_ok.problem_meta.runtime_metadata.insert(
                        "runtime_selection".to_string(),
                        serde_json::json!({"device": "cuda"}),
                    );
                }
                let planned_ok = plan(&ant_ok)
                    .expect("FEM SolvedAntennaDrive ExternalCircuit must plan on CPU & GPU");
                let fullmag_ir::BackendPlanIR::Fem(fem_ok) = planned_ok.backend_plan else {
                    panic!("expected FEM plan");
                };
                let tr_ok = fem_ok.mtj_interfaces.unwrap().tunnel_transport.unwrap();
                assert!(tr_ok.oersted.enabled);
                assert!(matches!(
                    tr_ok.oersted.field_line_basis,
                    Some(fullmag_ir::mtj::ResolvedFdmMtjFieldLineBasisIR::SolvedAntennaDrive {
                        ref drive_id,
                        ref projection_ref,
                        ref port_mode_id,
                        ..
                    }) if drive_id == "ant1" && projection_ref == "proj_fl" && port_mode_id == "port_1"
                ));
                let circ_ok = tr_ok.external_circuit.unwrap();
                if topo == ExternalCircuitTopologyIR::TwoTerminalWithFieldLine {
                    assert_eq!(circ_ok.field_line_ext_current_a, Some(2.0e-3));
                    assert!(circ_ok.field_line_ext_envelope.is_some());
                } else {
                    assert_eq!(circ_ok.field_line_ext_current_a, None);
                    assert_eq!(circ_ok.field_line_ext_envelope, None);
                }
            }
        }

        // 6. Admits FEM CPU & GPU FP64 IvSweep, BiasCurrentSweep, RfFrequencySweep, electrical Hysteresis,
        // and rejects FEM GPU FP32 without silent CPU fallback.
        let mut iv = circuit_base_problem();
        iv.external_circuits.push(base_circuit(ExternalCircuitTopologyIR::FourTerminal));
        iv.study = StudyIR::IvSweep {
            schema_version: "mtj_iv_sweep_stage.v1".to_string(),
            mode: IvSweepModeIR::Voltage,
            schedule: vec![0.1, 0.2],
            circuit_id: Some("circ_fem".to_string()),
            settle_policy: "damped_llg_steady_state".to_string(),
            stop_on_breakdown_ratio: 0.9,
            record_per_layer_magnetization: false,
            sampling: fem_m22c_split_pair_problem().study.sampling().clone(),
        };
        plan(&iv).expect("FEM CPU IvSweep must plan in M2.2d-2");

        let mut iv_gpu = iv.clone();
        iv_gpu.validation_profile.execution_mode = ExecutionMode::Strict;
        iv_gpu.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cuda"}),
        );
        let planned_iv_gpu = plan(&iv_gpu).expect("FEM GPU FP64 IvSweep must plan in M2.2e");
        let fullmag_ir::BackendPlanIR::Fem(fem_iv_gpu) = planned_iv_gpu.backend_plan else {
            panic!("expected FEM plan");
        };
        assert_eq!(
            fem_iv_gpu.mtj_interfaces.unwrap().tunnel_transport.unwrap().engine,
            "fem_charge_tunnel_robin_cudss_cuda_v1"
        );

        let mut iv_gpu_fp32 = iv_gpu;
        iv_gpu_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
        let err_iv_gpu = plan(&iv_gpu_fp32).expect_err("FEM GPU FP32 IvSweep must fail closed");
        assert!(
            err_iv_gpu
                .reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)),
            "expected {ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}, got {:?}",
            err_iv_gpu.reasons
        );

        let mut bias = circuit_base_problem();
        bias.external_circuits.push(base_circuit(ExternalCircuitTopologyIR::TwoTerminalWithFieldLine));
        bias.study = StudyIR::BiasCurrentSweep {
            schema_version: "mtj_bias_current_sweep_stage.v1".to_string(),
            circuit_id: Some("circ_fem".to_string()),
            currents_a: vec![1.0e-3, 2.0e-3],
            transient_discard_s: 1.0e-12,
            window_duration_s: 2.0e-12,
            record_psd: false,
            record_vortex_core: false,
            sampling: fem_m22c_split_pair_problem().study.sampling().clone(),
        };
        plan(&bias).expect("FEM CPU BiasCurrentSweep must plan in M2.2d-2");
        let mut bias_gpu = bias.clone();
        bias_gpu.validation_profile.execution_mode = ExecutionMode::Strict;
        bias_gpu.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cuda"}),
        );
        plan(&bias_gpu).expect("FEM GPU FP64 BiasCurrentSweep must plan in M2.2e");

        let mut rf = circuit_base_problem();
        rf.external_circuits.push(base_circuit(ExternalCircuitTopologyIR::SeriesRectenna));
        rf.study = StudyIR::RfFrequencySweep {
            schema_version: "mtj_rf_frequency_sweep_stage.v1".to_string(),
            circuit_id: Some("circ_fem".to_string()),
            frequencies_hz: vec![1.0e9, 2.0e9],
            rf_power_dbm: fullmag_ir::RfPowerSpecIR::Scalar(-10.0),
            field_vector_t: None,
            field_schedule_t: None,
            dc_bias_current: 0.0,
            transient_cycles: 1,
            average_cycles: 1,
            lockin_demodulation: true,
            record_spatial_fft_snapshots: false,
            sampling: fem_m22c_split_pair_problem().study.sampling().clone(),
        };
        plan(&rf).expect("FEM CPU RfFrequencySweep must plan in M2.2d-2");
        let mut rf_gpu = rf.clone();
        rf_gpu.validation_profile.execution_mode = ExecutionMode::Strict;
        rf_gpu.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cuda"}),
        );
        plan(&rf_gpu).expect("FEM GPU FP64 RfFrequencySweep must plan in M2.2e");

        // Electrical Hysteresis without an explicit ExternalCircuit synthesizes __implicit_4t_probe__.
        let mut hyst = circuit_base_problem();
        hyst.study = StudyIR::Hysteresis {
            field_min_mT: Some(-5.0),
            field_max_mT: Some(5.0),
            field_step_mT: Some(10.0),
            field_values_mT: None,
            field_unit_provenance: None,
            direction: Some([1.0, 0.0, 0.0]),
            orientation: None,
            measurement_axis: fullmag_ir::MeasurementAxisIR::field_axis(),
            angular_family: None,
            initial_protocol: "as_authored".to_string(),
            initial_state_ref: None,
            saturation: None,
            branch_mode: "virgin_curve".to_string(),
            settle_pipeline: None,
            storage: None,
            field_schedule: None,
            schedule_refinements: None,
            adaptive_refinement: None,
            auto_field_schedule: None,
            minor_loops: None,
            record_electrical: true,
            per_layer_magnetization: false,
            dc_bias_current: 0.0,
            circuit_id: None,
            bias_field_mT: None,
            dynamics: None,
            supervisor: None,
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: Vec::new(),
            },
        };
        let planned_hyst = plan(&hyst).expect("FEM CPU electrical Hysteresis must synthesize implicit 4T probe");
        let fullmag_ir::BackendPlanIR::Fem(fem_hyst) = planned_hyst.backend_plan else {
            panic!("expected FEM plan");
        };
        let tr_hyst = fem_hyst.mtj_interfaces.unwrap().tunnel_transport.unwrap();
        assert_eq!(
            tr_hyst.external_circuit.as_ref().map(|c| c.id.as_str()),
            Some("__implicit_4t_probe__")
        );

        let mut hyst_gpu = hyst.clone();
        hyst_gpu.validation_profile.execution_mode = ExecutionMode::Strict;
        hyst_gpu.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cuda"}),
        );
        let planned_hyst_gpu = plan(&hyst_gpu).expect("FEM GPU FP64 electrical Hysteresis must plan in M2.2e");
        let fullmag_ir::BackendPlanIR::Fem(fem_hyst_gpu) = planned_hyst_gpu.backend_plan else {
            panic!("expected FEM plan");
        };
        let tr_hyst_gpu = fem_hyst_gpu.mtj_interfaces.unwrap().tunnel_transport.unwrap();
        assert_eq!(tr_hyst_gpu.engine, "fem_charge_tunnel_robin_cudss_cuda_v1");
        assert_eq!(
            tr_hyst_gpu.external_circuit.as_ref().map(|c| c.id.as_str()),
            Some("__implicit_4t_probe__")
        );
    }

    #[test]
    fn fem_m3_1b_volumetric_effective_sigma_plans_on_matched_spacer_and_rejects_invalid() {
        let t_b = 1.0e-9;
        let mut base = fem_m21_v3_spacer_problem();
        base.problem_meta
            .runtime_metadata
            .remove("mtj_prescribed_barrier_voltage_v");
        base.interfacial_anisotropies.clear();
        base.couplings.clear();
        base.exchange_bias_interfaces.clear();
        if let Some(ref mut assets) = base.geometry_assets {
            if let Some(ref mut dom) = assets.fem_domain_mesh_asset {
                if let Some(ref mut report) = dom.build_report {
                    if let Some(ref mut cert) = report.mixed_layer_topology_certificate_v3 {
                        cert.spacer_regions[0].spacer_kind = "tunnel_barrier".to_string();
                        cert.certificate_digest =
                            fullmag_ir::mixed_v3_certificate_digest(cert).unwrap();
                    }
                }
            }
        }
        base.study = StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: 2.211e5,
                integrator: "rk4".to_string(),
                fixed_timestep: Some(5.0e-15),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![OutputIR::Scalar {
                    name: "E_total".to_string(),
                    every_seconds: 5.0e-15,
                }],
            },
            mechanics: None,
        };
        base.current_modules = vec![CurrentModuleIR::CurrentTransport {
            name: "mtj_charge".to_string(),
            model: CurrentTransportModelIR::PrescribedDensity,
            current_density: Some([0.0, 0.0, 0.0]),
            solve_region: None,
            conductivity_s_per_m: Some(1.0e7),
            coupling: TransportCouplingIR::default(),
            time_envelope: None,
            definition: None,
        }];
        base.tunnel_barriers = vec![TunnelBarrierInterfaceIR {
            id: "mgo".to_string(),
            schema_version: "mtj_tunnel_barrier.v1".to_string(),
            formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::InterfaceMarker {
                marker_name: "Gamma_Ru".to_string(),
                minus_object_id: "pl".to_string(),
                plus_object_id: "rl".to_string(),
                normal: [0.0, 0.0, 1.0],
            },
            ra_p: Some(8.0e-12),
            tmr_0: Some(1.5),
            g_p: None,
            g_ap: None,
            v_half: Some(0.55),
            bdr_c1_p: 0.0,
            bdr_c2_p: 0.0,
            bdr_c1_ap: 0.0,
            bdr_c2_ap: 0.0,
            torkance_dl_a1: 1.2e-4,
            torkance_dl_a2: 0.0,
            torkance_fl_b0: 0.0,
            torkance_fl_b1: 2.5e-5,
            torkance_fl_b2: 0.0,
            v_breakdown: 1.2,
            breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
            refresh_mode: TunnelRefreshModeIR::PerRkStage,
            refresh_epsilon_m: None,
            barrier_formulation: TunnelBarrierFormulationIR::VolumetricEffectiveSigma,
            barrier_thickness_m: Some(t_b),
            reaction_on_reference: true,
            enabled: true,
        }];
        base.problem_meta.runtime_metadata.insert(
            "mtj_terminal_potentials_v".to_string(),
            serde_json::json!({"minus_v": 0.0, "plus_v": 0.25}),
        );

        let planned_cpu = plan(&base).expect("FEM CPU VolumetricEffectiveSigma 2B should plan");
        assert!(planned_cpu
            .provenance
            .notes
            .iter()
            .any(|n| n == "mtj:operator:fem_charge_tunnel_volumetric_sigma.v1"));
        assert!(planned_cpu
            .provenance
            .notes
            .iter()
            .any(|n| n == "mtj:formula:mtj_tier2_fiorentini_volumetric_sigma.v1"));
        let fullmag_ir::BackendPlanIR::Fem(fem_cpu) = planned_cpu.backend_plan else {
            panic!("expected FEM plan");
        };
        let tr_cpu = fem_cpu.mtj_interfaces.unwrap().tunnel_transport.unwrap();
        assert_eq!(tr_cpu.operator_version, "fem_charge_tunnel_volumetric_sigma.v1");
        assert_eq!(tr_cpu.engine, "fem_charge_tunnel_volumetric_cpu_v1");
        let b_cpu = &tr_cpu.tunnel_barriers[0];
        assert_eq!(b_cpu.barrier_spacer_id.as_deref(), Some("ru_spacer"));
        assert_eq!(b_cpu.barrier_thickness_m, Some(t_b));
        assert_eq!(b_cpu.barrier_element_indices, vec![2]);
        assert_eq!(b_cpu.barrier_element_facet_indices, vec![0]);
        assert_eq!(tr_cpu.element_conductivity_spm[2], 0.0);
        assert_eq!(fem_cpu.mesh.element_markers[2], 0);

        let mut gpu = base.clone();
        gpu.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cuda"}),
        );
        let planned_gpu = plan(&gpu).expect("FEM GPU VolumetricEffectiveSigma 2B should plan");
        let fullmag_ir::BackendPlanIR::Fem(fem_gpu) = planned_gpu.backend_plan else {
            panic!("expected FEM plan");
        };
        let tr_gpu = fem_gpu.mtj_interfaces.unwrap().tunnel_transport.unwrap();
        assert_eq!(tr_gpu.engine, "fem_charge_tunnel_volumetric_cudss_cuda_v1");

        // Multilayer FDM must still reject VolumetricEffectiveSigma.
        let mut fdm = mtj_m12_three_layer_problem();
        fdm.tunnel_barriers[0].barrier_formulation =
            TunnelBarrierFormulationIR::VolumetricEffectiveSigma;
        fdm.tunnel_barriers[0].barrier_thickness_m = Some(t_b);
        let err_fdm = plan(&fdm).expect_err("FDM must still reject VolumetricEffectiveSigma");
        assert!(
            err_fdm
                .reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE)),
            "expected {ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}, got {:?}",
            err_fdm.reasons
        );

        // Wrong spacer thickness or missing matched spacer must fail closed on FEM 2B.
        let mut bad_thickness = base.clone();
        bad_thickness.tunnel_barriers[0].barrier_thickness_m = Some(2.0 * t_b);
        let err_thick = plan(&bad_thickness)
            .expect_err("FEM VolumetricEffectiveSigma must reject spacer thickness mismatch");
        assert!(
            err_thick
                .reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED)),
            "expected {ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}, got {:?}",
            err_thick.reasons
        );
    }
}

#[cfg(test)]
mod rkky_tests;

#[cfg(test)]
mod tunnel_spacer_tests {
    use super::*;

    #[test]
    fn fem_rejects_connected_physical_spacer_but_accepts_disabled_coupling() {
        let (mut p, mesh, cert) = tests::fem_m22a_split_pair_fixture();
        let mut coupling = tests::saf_two_layer_problem().couplings.remove(0);
        coupling.parameters = serde_json::from_value(serde_json::json!({
            "kind": "interlayer_exchange", "j1": -0.0005, "j2": 0.0,
            "binding": {"version": "constant_iec.v1", "requested_kind": "rkky",
                "spacer": {"object_id": "ru", "material": "Ru", "thickness_m": 8.25e-10}}
        })).unwrap();
        p.couplings.push(coupling);
        let err = resolve_fem_mtj_tunnel_transport(&p, &mesh, &cert).unwrap_err();
        assert!(err.reasons.iter().any(|r| r.contains("metallic_ohmic")));
        p.couplings.last_mut().unwrap().enabled = false;
        assert!(resolve_fem_mtj_tunnel_transport(&p, &mesh, &cert).is_ok());
    }

    #[test]
    fn only_enabled_physical_iec_spacers_require_transport_qualification() {
        let mut p = tests::saf_two_layer_problem();
        assert!(physical_iec_endpoints(&p.couplings[0]).is_none());
        p.couplings[0].parameters = serde_json::from_value(serde_json::json!({
            "kind": "interlayer_exchange", "j1": -0.0005, "j2": 0.0,
            "binding": {"version": "constant_iec.v1", "requested_kind": "rkky",
                "spacer": {"object_id": "ru", "material": "Ru", "thickness_m": 8.25e-10}}
        })).unwrap();
        assert!(physical_iec_endpoints(&p.couplings[0]).is_some());
        p.couplings[0].enabled = false;
        assert!(physical_iec_endpoints(&p.couplings[0]).is_none());
    }
}
