//! Shared active-session MTJ authoring policy and clone-only validation.

use std::collections::BTreeSet;

use crate::schemas::mtj::{
    MtjAuthoringOperation, MtjValidationCandidate, MtjValidationIssue, MtjValidationResponse,
};
use crate::schemas::status::{MtjAuthoringCapability, MtjAuthoringCapabilityMap};
use fullmag_authoring::{
    SceneDocument, SceneExchangeBiasAfModel, SceneExchangeBiasInterface, SceneExternalCircuit,
    SceneExternalCircuitTopology, SceneInterfacialAnisotropy, SceneTunnelBarrier,
    SceneTunnelRefreshMode,
};

pub(crate) fn mtj_authoring_capabilities() -> MtjAuthoringCapabilityMap {
    let semantic = |reason: &str| MtjAuthoringCapability {
        status: "semantic_only".to_string(),
        authoring_allowed: true,
        reason: reason.to_string(),
    };
    MtjAuthoringCapabilityMap {
        contract_version: "mtj-authoring-capabilities.v1".to_string(),
        validation_state: "unvalidated".to_string(),
        interlayer_exchange: semantic(
            "Interlayer exchange (J1, J2) authoring is available; runtime qualification remains lane-scoped.",
        ),
        exchange_bias: semantic(
            "Exchange bias (J_eb, K_rot) authoring is available for static_unidirectional; rotatable AF remains gated by planner.",
        ),
        interfacial_anisotropy: semantic(
            "Interfacial PMA/VCMA authoring is available; coupled barrier voltage requires a valid tunnel_barrier_id.",
        ),
        voronoi_granular: semantic(
            "Voronoi granular disorder authoring is available; planner enforces discretization compatibility.",
        ),
        tunnel_barrier: semantic(
            "Tunnel barrier (BDR & interfacial torkance) authoring is available across compatible FDM/FEM lanes.",
        ),
        external_circuit: semantic(
            "External circuit (4T, 2T+FL, SeriesRectenna) authoring is available with topology validation.",
        ),
        mtj_sweeps: semantic(
            "MTJ electrical sweeps (hysteresis record_electrical, iv_sweep, bias_current_sweep, rf_frequency_sweep) are authorable.",
        ),
        fdm_multilayer_cpu: semantic("FDM multilayer CPU MTJ authoring is enabled (qualification unvalidated)."),
        fdm_multilayer_gpu: semantic(
            "FDM multilayer CUDA MTJ authoring is enabled; forced GPU rejects silent CPU fallback.",
        ),
        fem_swept_prism_cpu: semantic(
            "FEM swept-prism CPU MTJ authoring is enabled; mixed v3 certificate and broken-H1 rules remain planner-enforced.",
        ),
        fem_swept_prism_gpu: semantic(
            "FEM swept-prism CUDA MTJ authoring is enabled; forced GPU rejects silent CPU fallback.",
        ),
        thermal_sllg: semantic(
            "Fixed-step Heun thermal sLLG authoring is enabled for compatible FDM/FEM lanes.",
        ),
        valet_fert_3d: semantic(
            "Tier-2 3D Valet-Fert authoring is enabled on compatible transport/barrier models.",
        ),
    }
}

fn push_issue(
    issues: &mut Vec<MtjValidationIssue>,
    code: impl Into<String>,
    path: impl Into<String>,
    message: impl Into<String>,
) {
    issues.push(MtjValidationIssue {
        code: code.into(),
        severity: "error".to_string(),
        path: path.into(),
        message: message.into(),
    });
}

fn classify_scene_validation_code(message: &str) -> &'static str {
    if message.contains("mtj_refresh_epsilon_missing") {
        "mtj_refresh_epsilon_missing"
    } else if message.contains("mtj_circuit_topology_mismatch") {
        "mtj_circuit_topology_mismatch"
    } else if message.contains("unsupported read-only variant") {
        "mtj_unsupported_readonly"
    } else {
        "mtj_validation_error"
    }
}

fn requested_lane_label(scene: &SceneDocument) -> String {
    format!(
        "{}/{}/{}",
        scene.study.requested_backend,
        scene.study.requested_device,
        scene.study.requested_precision
    )
}

fn validate_mtj_planner_legality_preview(
    scene: &SceneDocument,
    issues: &mut Vec<MtjValidationIssue>,
) {
    for (idx, item) in scene.exchange_bias_interfaces.iter().enumerate() {
        let Some(eb) = item.known() else {
            push_issue(
                issues,
                "mtj_unsupported_readonly",
                format!("exchange_bias_interfaces[{idx}]"),
                "Unsupported exchange bias variant is read-only.",
            );
            continue;
        };
        if eb.af_model != SceneExchangeBiasAfModel::StaticUnidirectional {
            push_issue(
                issues,
                "mtj_multilayer_fdm_feature_unqualified",
                format!("exchange_bias_interfaces[{idx}].af_model"),
                "Only static_unidirectional exchange bias is currently qualified for multilayer/FEM execution.",
            );
        }
    }

    let mut barrier_ids = BTreeSet::new();
    for (idx, item) in scene.tunnel_barriers.iter().enumerate() {
        let Some(tb) = item.known() else {
            push_issue(
                issues,
                "mtj_unsupported_readonly",
                format!("tunnel_barriers[{idx}]"),
                "Unsupported tunnel barrier variant is read-only.",
            );
            continue;
        };
        barrier_ids.insert(tb.id.as_str());
        if tb.refresh_mode == SceneTunnelRefreshMode::MagnetizationThreshold
            && !tb
                .refresh_epsilon_m
                .is_some_and(|v| v.is_finite() && v > 0.0)
        {
            push_issue(
                issues,
                "mtj_refresh_epsilon_missing",
                format!("tunnel_barriers[{idx}].refresh_epsilon_m"),
                "magnetization_threshold requires a positive finite refresh_epsilon_m.",
            );
        }
        let has_nonlinear_bdr = tb.v_half.is_some()
            || tb.bdr_c1_p != 0.0
            || tb.bdr_c2_p != 0.0
            || tb.bdr_c1_ap != 0.0
            || tb.bdr_c2_ap != 0.0;
        if tb.refresh_mode == SceneTunnelRefreshMode::UnitBiasLinearScaling && has_nonlinear_bdr {
            push_issue(
                issues,
                "mtj_unit_bias_scaling_nonlinear_forbidden",
                format!("tunnel_barriers[{idx}].refresh_mode"),
                "unit_bias_linear_scaling is incompatible with nonlinear BDR bias dependence (v_half/bdr_c1/bdr_c2).",
            );
        }
    }

    for (idx, item) in scene.interfacial_anisotropies.iter().enumerate() {
        let Some(ipma) = item.known() else {
            push_issue(
                issues,
                "mtj_unsupported_readonly",
                format!("interfacial_anisotropies[{idx}]"),
                "Unsupported interfacial anisotropy variant is read-only.",
            );
            continue;
        };
        if ipma.vcma_xi != 0.0 && ipma.barrier_thickness.is_none() {
            push_issue(
                issues,
                "mtj_vcma_missing_barrier_thickness",
                format!("interfacial_anisotropies[{idx}].barrier_thickness"),
                "Non-zero vcma_xi requires barrier_thickness.",
            );
        }
    }

    for (idx, item) in scene.external_circuits.iter().enumerate() {
        let Some(circ) = item.known() else {
            push_issue(
                issues,
                "mtj_unsupported_readonly",
                format!("external_circuits[{idx}]"),
                "Unsupported external circuit variant is read-only.",
            );
            continue;
        };
        if !circ.tunnel_barrier_id.trim().is_empty()
            && !barrier_ids.contains(circ.tunnel_barrier_id.as_str())
        {
            push_issue(
                issues,
                "mtj_circuit_topology_mismatch",
                format!("external_circuits[{idx}].tunnel_barrier_id"),
                format!(
                    "Circuit references missing tunnel_barrier_id '{}'.",
                    circ.tunnel_barrier_id
                ),
            );
        }
        match circ.topology {
            SceneExternalCircuitTopology::FourTerminal => {
                if circ.field_line_drive.is_some() {
                    push_issue(
                        issues,
                        "mtj_circuit_topology_mismatch",
                        format!("external_circuits[{idx}].field_line_drive"),
                        "four_terminal topology forbids field_line_drive.",
                    );
                }
            }
            SceneExternalCircuitTopology::SeriesRectenna => {
                if circ.field_line_drive.is_none() && scene.solved_antenna_drives.is_empty() {
                    push_issue(
                        issues,
                        "mtj_circuit_topology_mismatch",
                        format!("external_circuits[{idx}].field_line_drive"),
                        "series_rectenna requires field_line_drive or solved_antenna_drives.",
                    );
                }
            }
            SceneExternalCircuitTopology::TwoTerminalWithFieldLine => {}
        }
    }
}

fn apply_candidate_tunnel_barrier(
    barriers: &mut Vec<SceneTunnelBarrier>,
    op: MtjAuthoringOperation,
    path_id: Option<&str>,
    resource: SceneTunnelBarrier,
    issues: &mut Vec<MtjValidationIssue>,
) {
    match op {
        MtjAuthoringOperation::Create => {
            if let Some(id) = resource.id() {
                if barriers.iter().any(|existing| existing.id() == Some(id)) {
                    push_issue(
                        issues,
                        "mtj_duplicate_id",
                        "tunnel_barriers",
                        format!("Duplicate tunnel barrier id '{id}'."),
                    );
                    return;
                }
            }
            barriers.push(resource);
        }
        MtjAuthoringOperation::Replace => {
            let target_id = path_id.or_else(|| resource.id());
            if let Some(slot) = target_id.and_then(|id| barriers.iter_mut().find(|item| item.id() == Some(id))) {
                *slot = resource;
            } else {
                push_issue(
                    issues,
                    "mtj_not_found",
                    "tunnel_barriers",
                    format!("Tunnel barrier '{}' not found.", target_id.unwrap_or("")),
                );
            }
        }
        MtjAuthoringOperation::Delete => {
            let target_id = path_id.or_else(|| resource.id());
            if let Some(pos) = target_id.and_then(|id| barriers.iter().position(|item| item.id() == Some(id))) {
                barriers.remove(pos);
            }
        }
    }
}

fn apply_candidate_exchange_bias(
    items: &mut Vec<SceneExchangeBiasInterface>,
    op: MtjAuthoringOperation,
    path_id: Option<&str>,
    resource: SceneExchangeBiasInterface,
    issues: &mut Vec<MtjValidationIssue>,
) {
    match op {
        MtjAuthoringOperation::Create => {
            if let Some(id) = resource.id() {
                if items.iter().any(|existing| existing.id() == Some(id)) {
                    push_issue(
                        issues,
                        "mtj_duplicate_id",
                        "exchange_bias_interfaces",
                        format!("Duplicate exchange bias id '{id}'."),
                    );
                    return;
                }
            }
            items.push(resource);
        }
        MtjAuthoringOperation::Replace => {
            let target_id = path_id.or_else(|| resource.id());
            if let Some(slot) = target_id.and_then(|id| items.iter_mut().find(|item| item.id() == Some(id))) {
                *slot = resource;
            } else {
                push_issue(
                    issues,
                    "mtj_not_found",
                    "exchange_bias_interfaces",
                    format!("Exchange bias '{}' not found.", target_id.unwrap_or("")),
                );
            }
        }
        MtjAuthoringOperation::Delete => {
            let target_id = path_id.or_else(|| resource.id());
            if let Some(pos) = target_id.and_then(|id| items.iter().position(|item| item.id() == Some(id))) {
                items.remove(pos);
            }
        }
    }
}

fn apply_candidate_ipma(
    items: &mut Vec<SceneInterfacialAnisotropy>,
    op: MtjAuthoringOperation,
    path_id: Option<&str>,
    resource: SceneInterfacialAnisotropy,
    issues: &mut Vec<MtjValidationIssue>,
) {
    match op {
        MtjAuthoringOperation::Create => {
            if let Some(id) = resource.id() {
                if items.iter().any(|existing| existing.id() == Some(id)) {
                    push_issue(
                        issues,
                        "mtj_duplicate_id",
                        "interfacial_anisotropies",
                        format!("Duplicate interfacial anisotropy id '{id}'."),
                    );
                    return;
                }
            }
            items.push(resource);
        }
        MtjAuthoringOperation::Replace => {
            let target_id = path_id.or_else(|| resource.id());
            if let Some(slot) = target_id.and_then(|id| items.iter_mut().find(|item| item.id() == Some(id))) {
                *slot = resource;
            } else {
                push_issue(
                    issues,
                    "mtj_not_found",
                    "interfacial_anisotropies",
                    format!("Interfacial anisotropy '{}' not found.", target_id.unwrap_or("")),
                );
            }
        }
        MtjAuthoringOperation::Delete => {
            let target_id = path_id.or_else(|| resource.id());
            if let Some(pos) = target_id.and_then(|id| items.iter().position(|item| item.id() == Some(id))) {
                items.remove(pos);
            }
        }
    }
}

fn apply_candidate_circuit(
    items: &mut Vec<SceneExternalCircuit>,
    op: MtjAuthoringOperation,
    path_id: Option<&str>,
    resource: SceneExternalCircuit,
    issues: &mut Vec<MtjValidationIssue>,
) {
    match op {
        MtjAuthoringOperation::Create => {
            if let Some(id) = resource.id() {
                if items.iter().any(|existing| existing.id() == Some(id)) {
                    push_issue(
                        issues,
                        "mtj_duplicate_id",
                        "external_circuits",
                        format!("Duplicate external circuit id '{id}'."),
                    );
                    return;
                }
            }
            items.push(resource);
        }
        MtjAuthoringOperation::Replace => {
            let target_id = path_id.or_else(|| resource.id());
            if let Some(slot) = target_id.and_then(|id| items.iter_mut().find(|item| item.id() == Some(id))) {
                *slot = resource;
            } else {
                push_issue(
                    issues,
                    "mtj_not_found",
                    "external_circuits",
                    format!("External circuit '{}' not found.", target_id.unwrap_or("")),
                );
            }
        }
        MtjAuthoringOperation::Delete => {
            let target_id = path_id.or_else(|| resource.id());
            if let Some(pos) = target_id.and_then(|id| items.iter().position(|item| item.id() == Some(id))) {
                items.remove(pos);
            }
        }
    }
}

/// Clone `scene`, apply `candidate`, and evaluate authoring + MTJ legality without mutating state.
pub(crate) fn evaluate_mtj_candidate(
    scene: &SceneDocument,
    candidate: MtjValidationCandidate,
) -> MtjValidationResponse {
    let mut cloned = scene.clone();
    let mut issues = Vec::new();
    match candidate {
        MtjValidationCandidate::TunnelBarrier {
            operation,
            path_id,
            resource,
        } => {
            apply_candidate_tunnel_barrier(
                &mut cloned.tunnel_barriers,
                operation,
                path_id.as_deref(),
                resource,
                &mut issues,
            );
        }
        MtjValidationCandidate::ExchangeBias {
            operation,
            path_id,
            resource,
        } => {
            apply_candidate_exchange_bias(
                &mut cloned.exchange_bias_interfaces,
                operation,
                path_id.as_deref(),
                resource,
                &mut issues,
            );
        }
        MtjValidationCandidate::InterfacialAnisotropy {
            operation,
            path_id,
            resource,
        } => {
            apply_candidate_ipma(
                &mut cloned.interfacial_anisotropies,
                operation,
                path_id.as_deref(),
                resource,
                &mut issues,
            );
        }
        MtjValidationCandidate::ExternalCircuit {
            operation,
            path_id,
            resource,
        } => {
            apply_candidate_circuit(
                &mut cloned.external_circuits,
                operation,
                path_id.as_deref(),
                resource,
                &mut issues,
            );
        }
        MtjValidationCandidate::Scene => {}
    }

    validate_mtj_planner_legality_preview(&cloned, &mut issues);
    if let Err(err) = fullmag_authoring::validate_scene_document(&cloned) {
        let code = classify_scene_validation_code(&err.message);
        if !issues.iter().any(|issue| issue.code == code) {
            push_issue(&mut issues, code, "scene", err.message);
        }
    }

    let valid = issues.is_empty();
    let capability_status = if valid {
        "semantic_only".to_string()
    } else if issues.iter().any(|i| i.code == "mtj_unsupported_readonly") {
        "unsupported".to_string()
    } else {
        "blocked".to_string()
    };

    MtjValidationResponse {
        validation_version: "mtj-authoring-validation.v1".to_string(),
        scene_revision: scene.revision,
        valid,
        issues,
        capability_status,
        requested_lane: Some(requested_lane_label(scene)),
        resolved_lane: None,
    }
}
