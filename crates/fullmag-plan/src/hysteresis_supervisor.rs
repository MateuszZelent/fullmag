//! Planner expansion, validation, preflight symmetry audit, and model-level
//! realism lowering for `StudyIR::Hysteresis.supervisor`.

#![allow(non_snake_case)]

use std::collections::HashSet;

use fullmag_ir::{
    AdaptiveFieldStepIR, BackendPlanIR, BackendTarget, DynamicsIR, EnergyTermIR, ExecutionPlanIR,
    ExecutionPrecision, FdmPeriodicityIR, FieldOrientationIR, GrainsPresetIR,
    HysteresisSupervisorModeIR, IsothermalPolicyIR, MagnetIR, MaterialParameterAssignmentIR,
    MaterialParameterFieldIR, MaterialParameterNameIR, ModelRealismPolicyIR, NucleationSpotIR,
    PlannedHysteresisSupervisorIR, ProblemIR, RegionConflictPolicyIR, RegionFrameIR,
    SaddleProbeIR, SeedPolicy, SettlePipelineIR, SettleStepIR, StudyIR, ThermalKickPolicyIR,
    ThermalSeedConfig, ToolPolicyIR, VoronoiAxisDistributionIR, VoronoiParameterFieldIR,
    HYSTERESIS_SUPERVISOR_REGIME_ISOTHERMAL, HYSTERESIS_SUPERVISOR_REGIME_NON_CONSERVATIVE,
    HYSTERESIS_SUPERVISOR_REGIME_ZERO_K,
};

use crate::error::PlanError;
use crate::mechanics::problem_has_elastic_thermal_bath;
use crate::mesh::bounds_from_points;
use crate::selection::geometry::geometry_entry_bounds;
use crate::util::runtime_requests_cuda;

/// Public alias matching the scientific specification (`docs/physics/0935-*`).
pub type PlannedHysteresisSupervisor = PlannedHysteresisSupervisorIR;

/// Result of resolving `StudyIR::Hysteresis.supervisor` before backend planning
/// freezes `ExecutionPlanIR`.
#[derive(Debug, Clone)]
pub struct ResolvedSupervisorLowering {
    pub plan: PlannedHysteresisSupervisorIR,
    pub lowered_problem: Option<ProblemIR>,
    pub provenance_notes: Vec<String>,
}

/// Resolve preset expansion, validate isothermal/non-conservative/thermal lane
/// contracts, run the preflight symmetry audit, and perform `preflight_auto`
/// model-level lowering (`GrainsPreset` -> `VoronoiParameterFieldIR`,
/// `NucleationSpot` -> radial `MaterialParameterAssignmentIR`) before backend
/// discretization freezes `ExecutionPlanIR`.
pub fn resolve_and_lower_hysteresis_supervisor(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
    is_multilayer: bool,
) -> Result<Option<ResolvedSupervisorLowering>, PlanError> {
    let StudyIR::Hysteresis {
        field_values_mT,
        direction,
        orientation,
        settle_pipeline,
        adaptive_refinement,
        auto_field_schedule,
        dc_bias_current,
        bias_field_mT,
        dynamics,
        supervisor,
        ..
    } = &problem.study
    else {
        return Ok(None);
    };

    let Some(sup) = supervisor.as_ref() else {
        return Ok(None);
    };

    let gpu_requested = runtime_requests_cuda(problem);
    let (thermal_kick_qualified, lane_thermal_unavailable_reason) =
        assess_thermal_lane_qualification(problem, resolved_backend, is_multilayer, gpu_requested);

    let stability_test_unavailable_reason =
        assess_stability_test_qualification(problem, resolved_backend, is_multilayer);
    let stability_test_qualified = stability_test_unavailable_reason.is_none();

    let non_conservative = is_non_conservative_hysteresis(problem, *dc_bias_current);
    let existing_problem_temp = existing_positive_temperature(problem);

    // Handle explicit `mode == Off` cleanly without altering the problem.
    if sup.mode == HysteresisSupervisorModeIR::Off {
        let mut errors = Vec::new();
        if sup.isothermal.is_some() {
            errors.push(
                "hysteresis_supervisor_mode_off_conflict: isothermal cannot be enabled when supervisor.mode is 'off'"
                    .to_string(),
            );
        }
        if sup.solver_escalation == Some(ToolPolicyIR::Auto)
            || sup
                .perturbation_probe
                .as_ref()
                .is_some_and(|p| p.policy == ToolPolicyIR::Auto)
            || sup
                .thermal_kick
                .as_ref()
                .is_some_and(|tk| tk.policy == ToolPolicyIR::Auto)
            || matches!(
                sup.grains_policy,
                Some(ModelRealismPolicyIR::PreflightAuto | ModelRealismPolicyIR::RestartAuto)
            )
            || matches!(
                sup.nucleation_spot_policy,
                Some(ModelRealismPolicyIR::PreflightAuto | ModelRealismPolicyIR::RestartAuto)
            )
        {
            errors.push(
                "hysteresis_supervisor_mode_off_conflict: active supervisor tools cannot be forced when supervisor.mode is 'off'; use mode='custom' or a preset"
                    .to_string(),
            );
        }
        if !errors.is_empty() {
            return Err(PlanError { reasons: errors });
        }

        let (energy_lyapunov_enabled, energy_lyapunov_disabled_reason, regime) =
            if existing_problem_temp.is_some() {
                (
                    false,
                    Some(
                        "finite-temperature problem.temperature > 0 K disables T=0 Lyapunov energy monotonicity"
                            .to_string(),
                    ),
                    HYSTERESIS_SUPERVISOR_REGIME_ISOTHERMAL.to_string(),
                )
            } else if non_conservative {
                (
                    false,
                    Some(
                        "non-conservative STT/SOT/bias-current sweep has no Lyapunov total-energy functional"
                            .to_string(),
                    ),
                    HYSTERESIS_SUPERVISOR_REGIME_NON_CONSERVATIVE.to_string(),
                )
            } else {
                (true, None, HYSTERESIS_SUPERVISOR_REGIME_ZERO_K.to_string())
            };

        let plan = PlannedHysteresisSupervisorIR {
            requested_mode: HysteresisSupervisorModeIR::Off,
            resolved_mode: HysteresisSupervisorModeIR::Off,
            active: false,
            adaptive_step: AdaptiveFieldStepIR::disabled(),
            solver_escalation: ToolPolicyIR::Off,
            perturbation_probe: SaddleProbeIR::with_policy(ToolPolicyIR::Off),
            thermal_kick: ThermalKickPolicyIR::with_policy(ToolPolicyIR::Off),
            isothermal: None,
            grains_policy: ModelRealismPolicyIR::Off,
            grains_preset: None,
            nucleation_spot_policy: ModelRealismPolicyIR::Off,
            nucleation_spot: None,
            budget: sup.budget.clone().unwrap_or_default(),
            thermal_kick_qualified,
            thermal_kick_unavailable_reason: lane_thermal_unavailable_reason,
            stability_test_qualified,
            stability_test_unavailable_reason,
            energy_lyapunov_enabled,
            energy_lyapunov_disabled_reason,
            suppress_auto_posthoc_refinement: false,
            regime,
            preflight_realism_applied: Vec::new(),
            preflight_symmetry_risk: false,
            preflight_advisories: Vec::new(),
            ring_buffer_slot_count: 0,
            needs_thermal_prealloc: false,
        };
        return Ok(Some(ResolvedSupervisorLowering {
            plan,
            lowered_problem: None,
            provenance_notes: vec![
                "hysteresis_supervisor: requested_mode=off, resolved_mode=off, active=false, ring_buffer_slot_count=0, needs_thermal_prealloc=false".to_string(),
            ],
        }));
    }

    let mut errors = Vec::new();
    let explicit_perturbation_auto = sup
        .perturbation_probe
        .as_ref()
        .is_some_and(|p| p.policy == ToolPolicyIR::Auto);
    let explicit_thermal_kick_auto = sup
        .thermal_kick
        .as_ref()
        .is_some_and(|tk| tk.policy == ToolPolicyIR::Auto);
    let has_explicit_field_values = field_values_mT.is_some();

    // 1. Validate isothermal contract (fail closed on temperature conflict, MinimizeStep, or unqualified lane).
    if let Some(iso) = &sup.isothermal {
        validate_isothermal_contract(
            problem,
            iso,
            settle_pipeline.as_ref(),
            dynamics.as_ref(),
            thermal_kick_qualified,
            lane_thermal_unavailable_reason.as_deref(),
            gpu_requested,
            explicit_perturbation_auto,
            explicit_thermal_kick_auto,
            &mut errors,
        );
    }

    // 2. Deterministic preset expansion.
    let (
        default_adaptive,
        mut solver_escalation,
        mut perturbation_probe,
        mut thermal_kick,
        grains_policy,
        nucleation_spot_policy,
    ) = match sup.mode {
        HysteresisSupervisorModeIR::Off => unreachable!("handled above"),
        HysteresisSupervisorModeIR::Conservative => (
            AdaptiveFieldStepIR {
                enable_shrink: !has_explicit_field_values,
                enable_grow: false,
                rollback_depth: 2,
                ..AdaptiveFieldStepIR::default()
            },
            sup.solver_escalation.unwrap_or(ToolPolicyIR::Auto),
            sup.perturbation_probe
                .clone()
                .unwrap_or_else(|| SaddleProbeIR::with_policy(ToolPolicyIR::Advise)),
            sup.thermal_kick
                .clone()
                .unwrap_or_else(|| ThermalKickPolicyIR::with_policy(ToolPolicyIR::Off)),
            sup.grains_policy.unwrap_or(ModelRealismPolicyIR::Advise),
            sup.nucleation_spot_policy
                .unwrap_or(ModelRealismPolicyIR::Advise),
        ),
        HysteresisSupervisorModeIR::Auto => (
            AdaptiveFieldStepIR {
                enable_shrink: !has_explicit_field_values,
                enable_grow: !has_explicit_field_values,
                rollback_depth: 2,
                ..AdaptiveFieldStepIR::default()
            },
            sup.solver_escalation.unwrap_or(ToolPolicyIR::Auto),
            sup.perturbation_probe
                .clone()
                .unwrap_or_else(|| SaddleProbeIR::with_policy(ToolPolicyIR::Auto)),
            sup.thermal_kick
                .clone()
                .unwrap_or_else(|| ThermalKickPolicyIR::with_policy(ToolPolicyIR::Auto)),
            sup.grains_policy.unwrap_or(ModelRealismPolicyIR::Advise),
            sup.nucleation_spot_policy
                .unwrap_or(ModelRealismPolicyIR::Advise),
        ),
        HysteresisSupervisorModeIR::PbcRealistic => (
            AdaptiveFieldStepIR {
                enable_shrink: !has_explicit_field_values,
                enable_grow: !has_explicit_field_values,
                rollback_depth: 2,
                ..AdaptiveFieldStepIR::default()
            },
            sup.solver_escalation.unwrap_or(ToolPolicyIR::Auto),
            sup.perturbation_probe
                .clone()
                .unwrap_or_else(|| SaddleProbeIR::with_policy(ToolPolicyIR::Auto)),
            sup.thermal_kick
                .clone()
                .unwrap_or_else(|| ThermalKickPolicyIR::with_policy(ToolPolicyIR::Auto)),
            sup.grains_policy
                .unwrap_or(ModelRealismPolicyIR::PreflightAuto),
            sup.nucleation_spot_policy
                .unwrap_or(ModelRealismPolicyIR::Advise),
        ),
        HysteresisSupervisorModeIR::Custom => (
            AdaptiveFieldStepIR::disabled(),
            sup.solver_escalation.unwrap_or(ToolPolicyIR::Off),
            sup.perturbation_probe
                .clone()
                .unwrap_or_else(|| SaddleProbeIR::with_policy(ToolPolicyIR::Off)),
            sup.thermal_kick
                .clone()
                .unwrap_or_else(|| ThermalKickPolicyIR::with_policy(ToolPolicyIR::Off)),
            sup.grains_policy.unwrap_or(ModelRealismPolicyIR::Off),
            sup.nucleation_spot_policy
                .unwrap_or(ModelRealismPolicyIR::Off),
        ),
    };

    let adaptive_step = sup.adaptive_step.clone().unwrap_or(default_adaptive);
    let budget = sup.budget.clone().unwrap_or_default();
    let isothermal = sup.isothermal.clone();

    // 3. Apply non-conservative, finite-temperature, and thermal-qualification gating.
    let (
        energy_lyapunov_enabled,
        energy_lyapunov_disabled_reason,
        regime,
        thermal_kick_unavailable_reason,
    ) = if isothermal.is_some() || existing_problem_temp.is_some() {
        if existing_problem_temp.is_some() && isothermal.is_none() {
            if explicit_perturbation_auto {
                errors.push(
                    "hysteresis_supervisor_thermal_probe_conflict: T=0 variational perturbation_probe='auto' cannot be forced when problem.temperature > 0 K"
                        .to_string(),
                );
            }
            if explicit_thermal_kick_auto {
                errors.push(
                    "hysteresis_supervisor_thermal_kick_conflict: T=0 thermal_kick='auto' cannot be forced when problem.temperature > 0 K"
                        .to_string(),
                );
            }
        }
        perturbation_probe.policy = ToolPolicyIR::Off;
        thermal_kick.policy = ToolPolicyIR::Off;
        let lyapunov_reason = if isothermal.is_some() {
            "isothermal finite-temperature sweep at T > 0 K disables T=0 Lyapunov energy monotonicity and variational probes".to_string()
        } else {
            "finite-temperature problem.temperature > 0 K disables T=0 Lyapunov energy monotonicity and variational probes".to_string()
        };
        let kick_reason = lane_thermal_unavailable_reason.clone().or_else(|| {
            Some("disabled during finite-temperature sweep (bath is already active at T > 0 K)".to_string())
        });
        (
            false,
            Some(lyapunov_reason),
            HYSTERESIS_SUPERVISOR_REGIME_ISOTHERMAL.to_string(),
            kick_reason,
        )
    } else if non_conservative {
        if explicit_perturbation_auto {
            errors.push(
                "hysteresis_supervisor_non_conservative_probe_conflict: variational perturbation_probe='auto' is invalid on non-conservative STT/SOT/bias-current sweeps"
                    .to_string(),
            );
        }
        if explicit_thermal_kick_auto {
            errors.push(
                "hysteresis_supervisor_non_conservative_thermal_kick_conflict: variational thermal_kick='auto' is invalid on non-conservative STT/SOT/bias-current sweeps"
                    .to_string(),
            );
        }
        perturbation_probe.policy = ToolPolicyIR::Off;
        thermal_kick.policy = ToolPolicyIR::Off;
        (
            false,
            Some(
                "non-conservative STT/SOT/bias-current sweep has no Lyapunov total-energy functional; Detector 1 and Mode 1 variational probes are disabled"
                    .to_string(),
            ),
            HYSTERESIS_SUPERVISOR_REGIME_NON_CONSERVATIVE.to_string(),
            Some("disabled on non-conservative STT/SOT/bias-current sweep".to_string()),
        )
    } else {
        if thermal_kick.policy == ToolPolicyIR::Auto && !thermal_kick.quench_to_zero_K {
            errors.push(
                "hysteresis_supervisor_thermal_kick_quench_required: thermal_kick.quench_to_zero_K must be true when thermal_kick.policy='auto' (Mode 1 variational criterion requires quenching back to T=0; use supervisor.isothermal for finite-temperature sweeps)"
                    .to_string(),
            );
        }
        if thermal_kick.policy == ToolPolicyIR::Auto && !thermal_kick_qualified {
            let reason = lane_thermal_unavailable_reason
                .as_deref()
                .unwrap_or("Brown thermal noise is not qualified on the resolved backend lane");
            if explicit_thermal_kick_auto {
                if gpu_requested {
                    errors.push(format!(
                        "hysteresis_supervisor_thermal_kick_gpu_unqualified: explicit thermal_kick='auto' on forced GPU failed closed ({reason}); fallback=none"
                    ));
                } else {
                    errors.push(format!(
                        "hysteresis_supervisor_thermal_kick_unqualified: explicit thermal_kick='auto' failed closed ({reason})"
                    ));
                }
            } else {
                // Preset `Auto` / `PbcRealistic` gracefully degrades Stage B to Off.
                thermal_kick.policy = ToolPolicyIR::Off;
            }
        }
        let mut kick_reason = lane_thermal_unavailable_reason.clone();
        if let Some(reason) = &stability_test_unavailable_reason {
            if thermal_kick.policy == ToolPolicyIR::Auto {
                // A kick crosses real barriers, so it needs a lambda_min <= 0 verdict.
                thermal_kick.policy = ToolPolicyIR::Off;
                kick_reason = Some(format!(
                    "Stage B requires the smallest-Hessian-eigenvalue stability test ({reason})"
                ));
            }
        }
        (
            true,
            None,
            HYSTERESIS_SUPERVISOR_REGIME_ZERO_K.to_string(),
            kick_reason,
        )
    };

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    // 4. Preflight symmetry audit on authored problem (before any preflight_auto injection).
    let pbc_active = has_active_pbc(problem);
    let user_has_spatial_disorder = has_spatial_disorder(problem);
    let field_axis = resolve_hysteresis_field_axis(orientation.as_ref(), *direction);
    let preflight_symmetry_risk = compute_preflight_symmetry_risk(
        problem,
        pbc_active,
        user_has_spatial_disorder,
        field_axis,
        *bias_field_mT,
        isothermal.is_none() && existing_problem_temp.is_none(),
    );

    // 5. Preflight model-level realism lowering + isothermal working-problem preparation.
    let mut lowered_problem: Option<ProblemIR> = None;
    let mut preflight_realism_applied = Vec::new();
    let mut preflight_advisories = Vec::new();

    let resolved_grains_preset = if grains_policy != ModelRealismPolicyIR::Off {
        Some(sup.grains_preset.clone().unwrap_or_default())
    } else {
        sup.grains_preset.clone()
    };
    let resolved_nucleation_spot = if nucleation_spot_policy != ModelRealismPolicyIR::Off {
        Some(sup.nucleation_spot.clone().unwrap_or_default())
    } else {
        sup.nucleation_spot.clone()
    };

    if grains_policy == ModelRealismPolicyIR::PreflightAuto {
        let is_preset_pbc_realistic = sup.mode == HysteresisSupervisorModeIR::PbcRealistic
            && sup.grains_policy.is_none();
        let should_apply_grains = if is_preset_pbc_realistic {
            if !pbc_active {
                preflight_advisories.push(
                    "pbc_realistic preset did not inject Voronoi grains because no periodic boundary axis is active"
                        .to_string(),
                );
                false
            } else if user_has_spatial_disorder {
                preflight_advisories.push(
                    "pbc_realistic preset preserved existing user Voronoi/spatial material disorder"
                        .to_string(),
                );
                false
            } else {
                true
            }
        } else {
            true
        };

        if should_apply_grains {
            let preset = resolved_grains_preset
                .as_ref()
                .expect("grains_preset resolved when grains_policy != Off");
            let working = lowered_problem.get_or_insert_with(|| problem.clone());
            lower_grains_preset_preflight(
                working,
                preset,
                &mut preflight_realism_applied,
                &mut errors,
            );
        }
    }

    if nucleation_spot_policy == ModelRealismPolicyIR::PreflightAuto {
        let spot = resolved_nucleation_spot
            .as_ref()
            .expect("nucleation_spot resolved when nucleation_spot_policy != Off");
        let working = lowered_problem.get_or_insert_with(|| problem.clone());
        lower_nucleation_spot_preflight(working, spot, &mut preflight_realism_applied, &mut errors);
    }

    if let Some(iso) = &isothermal {
        let working = lowered_problem.get_or_insert_with(|| problem.clone());
        apply_isothermal_problem_lowering(working, iso);
        // Deterministic PG-BB escalation does not apply during finite-T isothermal dwell.
        if sup.solver_escalation.is_none() {
            solver_escalation = ToolPolicyIR::Off;
        }
    }

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    if let Some(reason) = &stability_test_unavailable_reason {
        if energy_lyapunov_enabled && perturbation_probe.policy == ToolPolicyIR::Auto {
            preflight_advisories.push(format!(
                "This lane cannot certify energy minima ({reason}): saddle probes report no_escape_found instead of minimum_certified, and Stage B thermal kicks are off."
            ));
        }
    }

    if preflight_symmetry_risk && preflight_realism_applied.is_empty() {
        if grains_policy == ModelRealismPolicyIR::Advise {
            preflight_advisories.push(
                "Ideal symmetry / saddle lock-in risk detected (uniform T=0 sample with axis-aligned sweep field and no transverse bias): consider bias_field_mT, GrainsPreset (voronoi_grains), or NucleationSpot."
                    .to_string(),
            );
        } else if nucleation_spot_policy == ModelRealismPolicyIR::Advise {
            preflight_advisories.push(
                "Ideal symmetry / saddle lock-in risk detected (uniform T=0 sample with axis-aligned sweep field): consider a localized NucleationSpot or small transverse bias_field_mT."
                    .to_string(),
            );
        }
    }

    let active = adaptive_step.enable_shrink
        || adaptive_step.enable_grow
        || solver_escalation != ToolPolicyIR::Off
        || perturbation_probe.policy != ToolPolicyIR::Off
        || thermal_kick.policy != ToolPolicyIR::Off
        || isothermal.is_some()
        || grains_policy != ModelRealismPolicyIR::Off
        || nucleation_spot_policy != ModelRealismPolicyIR::Off;

    let ring_buffer_slot_count = if active {
        adaptive_step.rollback_depth + 1
    } else {
        0
    };
    let needs_thermal_prealloc =
        thermal_kick.policy == ToolPolicyIR::Auto || isothermal.is_some();
    let suppress_auto_posthoc_refinement =
        active && adaptive_step.enable_shrink && adaptive_refinement.is_none();

    let mut provenance_notes = vec![format!(
        "hysteresis_supervisor: requested_mode={}, resolved_mode={}, active={}, regime={}, ring_buffer_slot_count={}, needs_thermal_prealloc={}, thermal_kick_qualified={}, energy_lyapunov_enabled={}",
        sup.mode.as_str(),
        sup.mode.as_str(),
        active,
        regime,
        ring_buffer_slot_count,
        needs_thermal_prealloc,
        thermal_kick_qualified,
        energy_lyapunov_enabled,
    )];
    if suppress_auto_posthoc_refinement
        && auto_field_schedule
            .as_ref()
            .is_some_and(|cfg| cfg.enable_adaptive_refinement)
    {
        provenance_notes.push(
            "hysteresis_supervisor: suppressing auto-synthesized post-hoc AdaptiveRefinement because online adaptive_step.enable_shrink=true"
                .to_string(),
        );
    }
    if !preflight_realism_applied.is_empty() {
        provenance_notes.push(format!(
            "hysteresis_supervisor: preflight_realism_applied=[{}]",
            preflight_realism_applied.join(", ")
        ));
    }
    if let Some(reason) = &thermal_kick_unavailable_reason {
        provenance_notes.push(format!(
            "hysteresis_supervisor: thermal_kick_unavailable_reason={reason}"
        ));
    }
    if let Some(reason) = &energy_lyapunov_disabled_reason {
        provenance_notes.push(format!(
            "hysteresis_supervisor: energy_lyapunov_disabled_reason={reason}"
        ));
    }

    let plan = PlannedHysteresisSupervisorIR {
        requested_mode: sup.mode,
        resolved_mode: sup.mode,
        active,
        adaptive_step,
        solver_escalation,
        perturbation_probe,
        thermal_kick,
        isothermal,
        grains_policy,
        grains_preset: resolved_grains_preset,
        nucleation_spot_policy,
        nucleation_spot: resolved_nucleation_spot,
        budget,
        thermal_kick_qualified,
        thermal_kick_unavailable_reason,
        stability_test_qualified,
        stability_test_unavailable_reason,
        energy_lyapunov_enabled,
        energy_lyapunov_disabled_reason,
        suppress_auto_posthoc_refinement,
        regime,
        preflight_realism_applied,
        preflight_symmetry_risk,
        preflight_advisories,
        ring_buffer_slot_count,
        needs_thermal_prealloc,
    };

    Ok(Some(ResolvedSupervisorLowering {
        plan,
        lowered_problem,
        provenance_notes,
    }))
}

/// Attach resolved supervisor plan, provenance notes, and deterministic
/// isothermal seed config to a finalized `ExecutionPlanIR`.
pub(crate) fn attach_hysteresis_supervisor_plan(
    execution_plan: &mut ExecutionPlanIR,
    resolved: ResolvedSupervisorLowering,
) {
    if let Some(iso) = &resolved.plan.isothermal {
        let fixed_seed = ThermalSeedConfig {
            runtime_stream: None,
            policy: SeedPolicy::Fixed,
            seed: Some(iso.seed),
        };
        match &mut execution_plan.backend_plan {
            BackendPlanIR::Fdm(fdm) => {
                fdm.temperature = Some(iso.temperature_K);
                if fdm
                    .thermal_seed_config
                    .as_ref()
                    .is_none_or(|cfg| cfg.policy == SeedPolicy::SystemEntropy)
                {
                    fdm.thermal_seed_config = Some(fixed_seed);
                }
            }
            BackendPlanIR::FdmMultilayer(ml) => {
                ml.temperature = Some(iso.temperature_K);
                if ml
                    .thermal_seed_config
                    .as_ref()
                    .is_none_or(|cfg| cfg.policy == SeedPolicy::SystemEntropy)
                {
                    ml.thermal_seed_config = Some(fixed_seed);
                }
            }
            BackendPlanIR::Fem(fem) => {
                fem.temperature = Some(iso.temperature_K);
                if fem
                    .thermal_seed_config
                    .as_ref()
                    .is_none_or(|cfg| cfg.policy == SeedPolicy::SystemEntropy)
                {
                    fem.thermal_seed_config = Some(fixed_seed);
                }
            }
            _ => {}
        }
    }

    execution_plan.provenance.notes.extend(resolved.provenance_notes);
    execution_plan.provenance.hysteresis_supervisor = Some(resolved.plan);
}

fn assess_thermal_lane_qualification(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
    is_multilayer: bool,
    gpu_requested: bool,
) -> (bool, Option<String>) {
    if problem_has_elastic_thermal_bath(problem) {
        return (
            false,
            Some("elastic thermal bath conflicts with magnetic Brown thermal noise".to_string()),
        );
    }

    let precision = problem.backend_policy.execution_precision;
    match resolved_backend {
        BackendTarget::Fdm => {
            if is_multilayer && precision != ExecutionPrecision::Double {
                (
                    false,
                    Some(
                        "multilayer FDM Brown thermal noise requires double precision (FP64); FP32 stochastic sLLG is unsupported"
                            .to_string(),
                    ),
                )
            } else if gpu_requested && precision != ExecutionPrecision::Double {
                (
                    false,
                    Some(
                        "FDM GPU Brown thermal noise requires double precision (FP64); FP32 stochastic sLLG is unsupported"
                            .to_string(),
                    ),
                )
            } else {
                (true, None)
            }
        }
        BackendTarget::Fem => {
            if precision != ExecutionPrecision::Double {
                (
                    false,
                    Some(
                        "FEM Brown thermal noise requires double precision (FP64); FP32 stochastic sLLG is unsupported"
                            .to_string(),
                    ),
                )
            } else {
                (true, None)
            }
        }
        other => (
            false,
            Some(format!(
                "backend '{}' does not qualify Brown thermal noise",
                other.as_str()
            )),
        ),
    }
}

/// Reason why the lane has no smallest-Hessian-eigenvalue stability test, if any.
/// The runner refines this with plan-level terms (`stability_lane_unsupported_reason`).
fn assess_stability_test_qualification(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
    is_multilayer: bool,
) -> Option<String> {
    let reason = match resolved_backend {
        BackendTarget::Fdm if is_multilayer => {
            "multilayer FDM has no tangent-Hessian stability test"
        }
        BackendTarget::Fdm
            if problem.backend_policy.execution_precision != ExecutionPrecision::Double =>
        {
            "tangent-Hessian finite differences require double precision (FP64)"
        }
        BackendTarget::Fdm => return None,
        BackendTarget::Fem => {
            "FEM nodal effective field is not established as the lumped-mass energy gradient"
        }
        _ => "backend has no tangent-Hessian stability test",
    };
    Some(reason.to_string())
}

fn is_non_conservative_hysteresis(problem: &ProblemIR, dc_bias_current: f64) -> bool {
    dc_bias_current != 0.0
        || !problem.spin_torque_modules.is_empty()
        || !problem.spin_transport_modules.is_empty()
        || problem
            .current_density
            .is_some_and(|j| j.iter().any(|&v| v != 0.0))
        || problem.external_circuits.iter().any(|circuit| {
            circuit.enabled
                && (circuit.dc_bias_current != 0.0
                    || circuit.dc_bias_voltage.is_some_and(|v| v != 0.0))
        })
}

fn existing_positive_temperature(problem: &ProblemIR) -> Option<f64> {
    if let Some(temp) = problem.temperature.filter(|t| t.is_finite() && *t > 0.0) {
        return Some(temp);
    }
    problem.energy_terms.iter().find_map(|term| match term {
        EnergyTermIR::ThermalNoise { temperature, .. }
            if temperature.is_finite() && *temperature > 0.0 =>
        {
            Some(*temperature)
        }
        _ => None,
    })
}

fn settle_pipeline_has_minimize(pipeline: &SettlePipelineIR) -> bool {
    match pipeline {
        SettlePipelineIR::Sequence { steps } => steps
            .iter()
            .any(|step| matches!(step, SettleStepIR::Minimize { .. })),
        SettlePipelineIR::Tree { default, branches } => {
            matches!(default, SettleStepIR::Minimize { .. })
                || branches
                    .iter()
                    .any(|branch| matches!(branch.run, SettleStepIR::Minimize { .. }))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_isothermal_contract(
    problem: &ProblemIR,
    iso: &IsothermalPolicyIR,
    settle_pipeline: Option<&SettlePipelineIR>,
    dynamics: Option<&DynamicsIR>,
    thermal_kick_qualified: bool,
    lane_thermal_unavailable_reason: Option<&str>,
    gpu_requested: bool,
    explicit_perturbation_auto: bool,
    explicit_thermal_kick_auto: bool,
    errors: &mut Vec<String>,
) {
    if let Some(temp) = problem.temperature.filter(|t| *t > 0.0) {
        if (temp - iso.temperature_K).abs() > 1.0e-6 {
            errors.push(format!(
                "hysteresis_supervisor_isothermal_temperature_conflict: problem.temperature ({temp} K) conflicts with supervisor.isothermal.temperature_K ({} K)",
                iso.temperature_K
            ));
        }
    }
    for term in &problem.energy_terms {
        if let EnergyTermIR::ThermalNoise { temperature, .. } = term {
            if *temperature > 0.0 && (*temperature - iso.temperature_K).abs() > 1.0e-6 {
                errors.push(format!(
                    "hysteresis_supervisor_isothermal_temperature_conflict: ThermalNoise temperature ({temperature} K) conflicts with supervisor.isothermal.temperature_K ({} K)",
                    iso.temperature_K
                ));
            }
        }
    }
    if settle_pipeline.is_some_and(settle_pipeline_has_minimize) {
        errors.push(
            "hysteresis_supervisor_isothermal_minimize_conflict: isothermal finite-temperature sweep cannot be combined with explicit MinimizeStep in settle_pipeline"
                .to_string(),
        );
    }
    if let Some(dyn_ir) = dynamics {
        if dyn_ir.adaptive_timestep().is_some() {
            errors.push(
                "hysteresis_supervisor_isothermal_adaptive_timestep_unsupported: isothermal finite-temperature sweep requires fixed-step Heun; adaptive_timestep is unsupported"
                    .to_string(),
            );
        }
        if !matches!(dyn_ir.integrator(), "auto" | "heun") {
            errors.push(format!(
                "hysteresis_supervisor_isothermal_integrator_unsupported: isothermal finite-temperature sweep requires fixed-step Heun; got integrator '{}'",
                dyn_ir.integrator()
            ));
        }
    }
    if !thermal_kick_qualified {
        let reason = lane_thermal_unavailable_reason
            .unwrap_or("Brown thermal noise is not qualified on the resolved backend lane");
        if gpu_requested {
            errors.push(format!(
                "hysteresis_supervisor_isothermal_gpu_unqualified: forced GPU isothermal sweep failed closed ({reason}); fallback=none"
            ));
        } else {
            errors.push(format!(
                "hysteresis_supervisor_isothermal_unqualified: isothermal sweep failed closed ({reason})"
            ));
        }
    }
    if explicit_perturbation_auto {
        errors.push(
            "hysteresis_supervisor_isothermal_probe_conflict: T=0 variational perturbation_probe='auto' cannot be combined with isothermal finite-temperature sweep"
                .to_string(),
        );
    }
    if explicit_thermal_kick_auto {
        errors.push(
            "hysteresis_supervisor_isothermal_thermal_kick_conflict: T=0 thermal_kick='auto' cannot be combined with isothermal finite-temperature sweep"
                .to_string(),
        );
    }
}

fn apply_isothermal_problem_lowering(problem: &mut ProblemIR, iso: &IsothermalPolicyIR) {
    problem.temperature = Some(iso.temperature_K);
    if let StudyIR::Hysteresis { dynamics, .. } = &mut problem.study {
        let (gamma, field_refresh, mechanics) = match dynamics.as_ref() {
            Some(DynamicsIR::Llg {
                gyromagnetic_ratio,
                field_refresh,
                mechanics,
                ..
            }) => (*gyromagnetic_ratio, field_refresh.clone(), mechanics.clone()),
            _ => (2.211e5, None, None),
        };
        *dynamics = Some(DynamicsIR::Llg {
            gyromagnetic_ratio: gamma,
            integrator: "heun".to_string(),
            fixed_timestep: Some(iso.timestep_s),
            adaptive_timestep: None,
            field_refresh,
            mechanics,
        });
    }
}

fn has_active_pbc(problem: &ProblemIR) -> bool {
    if problem
        .pbc
        .as_ref()
        .is_some_and(FdmPeriodicityIR::has_any_periodic)
    {
        return true;
    }
    if let Some(assets) = &problem.geometry_assets {
        if assets.fem_mesh_assets.iter().any(|asset| {
            asset.mesh.as_ref().is_some_and(|mesh| {
                !mesh.periodic_node_pairs.is_empty() || !mesh.periodic_boundary_pairs.is_empty()
            })
        }) {
            return true;
        }
        if assets
            .fem_domain_mesh_asset
            .as_ref()
            .and_then(|asset| asset.mesh.as_ref())
            .is_some_and(|mesh| {
                !mesh.periodic_node_pairs.is_empty() || !mesh.periodic_boundary_pairs.is_empty()
            })
        {
            return true;
        }
    }
    false
}

fn is_disorder_parameter(param: MaterialParameterNameIR) -> bool {
    matches!(
        param,
        MaterialParameterNameIR::Ms
            | MaterialParameterNameIR::Ku1
            | MaterialParameterNameIR::Ku2
            | MaterialParameterNameIR::AnisotropyAxis
    )
}

fn has_spatial_disorder(problem: &ProblemIR) -> bool {
    if !problem.voronoi_fields.is_empty() {
        return true;
    }
    if problem
        .materials
        .iter()
        .any(|m| m.ms_field.is_some() || m.ku_field.is_some() || m.ku2_field.is_some())
    {
        return true;
    }
    let enabled_regions: HashSet<&str> = problem
        .object_regions
        .iter()
        .filter(|r| r.enabled)
        .map(|r| r.region_id.as_str())
        .collect();
    if problem.object_regions.iter().any(|region| {
        region.enabled
            && region
                .material_overrides
                .iter()
                .any(|over| is_disorder_parameter(over.parameter))
    }) {
        return true;
    }
    problem.material_parameter_fields.iter().any(|assignment| {
        let region_active = assignment
            .region_id
            .as_deref()
            .is_none_or(|rid| enabled_regions.contains(rid));
        region_active
            && is_disorder_parameter(assignment.parameter)
            && !matches!(assignment.value, MaterialParameterFieldIR::Constant { .. })
    })
}

fn normalize3(v: [f64; 3], fallback: [f64; 3]) -> [f64; 3] {
    let norm_sq = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if !norm_sq.is_finite() || norm_sq <= 1.0e-30 {
        return fallback;
    }
    let inv = norm_sq.sqrt().recip();
    [v[0] * inv, v[1] * inv, v[2] * inv]
}

fn resolve_hysteresis_field_axis(
    orientation: Option<&FieldOrientationIR>,
    direction: Option<[f64; 3]>,
) -> [f64; 3] {
    if let Some(orient) = orientation {
        match orient {
            FieldOrientationIR::Preset { preset_name } => match preset_name.as_str() {
                "in_plane_x" => return [1.0, 0.0, 0.0],
                "in_plane_y" => return [0.0, 1.0, 0.0],
                "oop_positive" => return [0.0, 0.0, 1.0],
                "oop_negative" => return [0.0, 0.0, -1.0],
                _ => {}
            },
            FieldOrientationIR::Sample { theta, phi } => {
                let theta_rad = theta.to_radians();
                let phi_rad = phi.to_radians();
                return normalize3(
                    [
                        theta_rad.sin() * phi_rad.cos(),
                        theta_rad.sin() * phi_rad.sin(),
                        theta_rad.cos(),
                    ],
                    [0.0, 0.0, 1.0],
                );
            }
            FieldOrientationIR::Global { vector } => {
                return normalize3(*vector, [0.0, 0.0, 1.0]);
            }
        }
    }
    if let Some(dir) = direction {
        return normalize3(dir, [0.0, 0.0, 1.0]);
    }
    [0.0, 0.0, 1.0]
}

fn axes_aligned_within_half_deg(a: [f64; 3], b: [f64; 3]) -> bool {
    // cos(0.5 deg) ~= 0.9999619230641713
    let cos_threshold = 0.5_f64.to_radians().cos();
    let dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).abs();
    dot >= cos_threshold
}

fn compute_preflight_symmetry_risk(
    problem: &ProblemIR,
    pbc_active: bool,
    has_user_disorder: bool,
    field_axis: [f64; 3],
    bias_field_mT: Option<[f64; 3]>,
    is_zero_temperature: bool,
) -> bool {
    if has_user_disorder || !is_zero_temperature {
        return false;
    }
    if let Some(bias) = bias_field_mT {
        let cross = [
            bias[1] * field_axis[2] - bias[2] * field_axis[1],
            bias[2] * field_axis[0] - bias[0] * field_axis[2],
            bias[0] * field_axis[1] - bias[1] * field_axis[0],
        ];
        let cross_norm = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
        let bias_norm = (bias[0] * bias[0] + bias[1] * bias[1] + bias[2] * bias[2]).sqrt();
        if cross_norm > 1.0e-6 * bias_norm.max(1.0) {
            return false;
        }
    }

    let cartesian_aligned = [
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
    ]
    .iter()
    .any(|axis| axes_aligned_within_half_deg(field_axis, *axis));

    let uniaxial_aligned = problem.magnets.iter().any(|magnet| {
        problem
            .materials
            .iter()
            .find(|mat| mat.name == magnet.material)
            .is_some_and(|mat| {
                mat.uniaxial_anisotropy.is_some_and(|k| k > 0.0)
                    && axes_aligned_within_half_deg(
                        field_axis,
                        normalize3(mat.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]), [0.0, 0.0, 1.0]),
                    )
            })
    });

    (pbc_active && (cartesian_aligned || uniaxial_aligned)) || uniaxial_aligned
}

fn magnet_canonical_id(magnet: &MagnetIR) -> String {
    magnet
        .object_id
        .clone()
        .unwrap_or_else(|| magnet.name.clone())
}

fn magnet_matches_id(magnet: &MagnetIR, id: &str) -> bool {
    magnet.name == id || magnet.object_id.as_deref() == Some(id)
}

fn parse_grains_axis_distribution(raw: &str) -> Result<VoronoiAxisDistributionIR, String> {
    match raw {
        "cone" | "cone_around_axis" => Ok(VoronoiAxisDistributionIR::ConeAroundAxis),
        "uniform_3d" => Ok(VoronoiAxisDistributionIR::Uniform3d),
        "in_plane" | "uniform_in_plane" => Ok(VoronoiAxisDistributionIR::UniformInPlane),
        other => Err(format!(
            "hysteresis_supervisor_grains_invalid_axis_distribution: unsupported grains_preset.axis_distribution '{other}'"
        )),
    }
}

fn lower_grains_preset_preflight(
    problem: &mut ProblemIR,
    preset: &GrainsPresetIR,
    applied: &mut Vec<String>,
    errors: &mut Vec<String>,
) {
    let axis_distribution = match parse_grains_axis_distribution(&preset.axis_distribution) {
        Ok(dist) => dist,
        Err(err) => {
            errors.push(err);
            return;
        }
    };

    let target_indices: Vec<usize> = if let Some(object_ids) = &preset.object_ids {
        let mut selected = Vec::new();
        let mut seen = HashSet::new();
        for target_id in object_ids {
            if let Some(idx) = problem
                .magnets
                .iter()
                .position(|magnet| magnet_matches_id(magnet, target_id))
            {
                if seen.insert(idx) {
                    selected.push(idx);
                }
            } else {
                errors.push(format!(
                    "hysteresis_supervisor_grains_unknown_object: grains_preset.object_ids references unknown magnet '{target_id}'"
                ));
            }
        }
        selected
    } else {
        (0..problem.magnets.len()).collect()
    };

    if !errors.is_empty() {
        return;
    }

    for mag_idx in target_indices {
        let magnet = &problem.magnets[mag_idx];
        let target_id = magnet_canonical_id(magnet);
        let already_has_voronoi = problem
            .voronoi_fields
            .iter()
            .any(|vf| magnet_matches_id(magnet, &vf.object_id));
        if already_has_voronoi {
            continue;
        }
        let mat = problem
            .materials
            .iter()
            .find(|m| m.name == magnet.material);
        let ku1_mean = mat.and_then(|m| m.uniaxial_anisotropy).unwrap_or(0.0);
        let ku1_std = ku1_mean.abs() * preset.ku1_std_rel;
        let (cone_angle_rad, cone_axis) =
            if axis_distribution == VoronoiAxisDistributionIR::ConeAroundAxis {
                let axis = normalize3(
                    mat.and_then(|m| m.anisotropy_axis)
                        .unwrap_or([0.0, 0.0, 1.0]),
                    [0.0, 0.0, 1.0],
                );
                // VoronoiParameterFieldIR requires strictly positive angle in (0, pi].
                (Some(preset.cone_angle_rad.max(1.0e-9)), Some(axis))
            } else {
                (None, None)
            };

        problem.voronoi_fields.push(VoronoiParameterFieldIR {
            kind: "voronoi_granular".to_string(),
            schema_version: "voronoi_granular_field.v1".to_string(),
            object_id: target_id.clone(),
            grain_size: preset.grain_size_m,
            seed: preset.seed.wrapping_add(mag_idx as u64),
            ms_std: preset.ms_std_rel,
            ku1_mean,
            ku1_std,
            axis_distribution,
            gb_exchange_scale: preset.gb_exchange_scale,
            cone_angle_rad,
            cone_axis,
        });
        applied.push(format!("voronoi_grains:{target_id}"));
    }
}

fn resolve_magnet_world_bounds(problem: &ProblemIR, magnet: &MagnetIR) -> Option<([f64; 3], [f64; 3])> {
    let geometry_name = problem
        .regions
        .iter()
        .find(|r| r.name == magnet.region)
        .map(|r| r.geometry.as_str())
        .unwrap_or(magnet.region.as_str());

    if let Some(entry) = problem
        .geometry
        .entries
        .iter()
        .find(|entry| entry.name() == geometry_name)
    {
        if let Ok(bounds) = geometry_entry_bounds(entry) {
            return Some(bounds);
        }
    }

    if let Some(assets) = &problem.geometry_assets {
        if let Some(mesh) = assets
            .fem_mesh_assets
            .iter()
            .find(|asset| asset.geometry_name == geometry_name)
            .and_then(|asset| asset.mesh.as_ref())
        {
            if let Some(bounds) = bounds_from_points(mesh.nodes.iter()) {
                return Some(bounds);
            }
        }
        if let Some(mesh) = assets
            .fem_domain_mesh_asset
            .as_ref()
            .and_then(|asset| asset.mesh.as_ref())
        {
            if let Some(bounds) = bounds_from_points(mesh.nodes.iter()) {
                return Some(bounds);
            }
        }
    }

    None
}

fn lower_nucleation_spot_preflight(
    problem: &mut ProblemIR,
    spot: &NucleationSpotIR,
    applied: &mut Vec<String>,
    errors: &mut Vec<String>,
) {
    let target_idx = if let Some(target_id) = &spot.object_id {
        match problem
            .magnets
            .iter()
            .position(|magnet| magnet_matches_id(magnet, target_id))
        {
            Some(idx) => idx,
            None => {
                errors.push(format!(
                    "hysteresis_supervisor_nucleation_spot_unknown_object: nucleation_spot.object_id references unknown magnet '{target_id}'"
                ));
                return;
            }
        }
    } else if !problem.magnets.is_empty() {
        0
    } else {
        errors.push(
            "hysteresis_supervisor_nucleation_spot_no_magnets: nucleation_spot requires at least one magnetic object"
                .to_string(),
        );
        return;
    };

    let magnet = &problem.magnets[target_idx];
    let target_id = magnet_canonical_id(magnet);
    let Some(mat) = problem
        .materials
        .iter()
        .find(|m| m.name == magnet.material)
    else {
        errors.push(format!(
            "hysteresis_supervisor_nucleation_spot_missing_material: magnet '{target_id}' references unknown material '{}'",
            magnet.material
        ));
        return;
    };

    let base_ku1 = mat.uniaxial_anisotropy.unwrap_or(0.0);
    let base_ms = mat.saturation_magnetisation;
    let (parameter, param_label, base_value) = match spot.parameter.as_str() {
        "auto" => {
            if base_ku1 > 0.0 {
                (MaterialParameterNameIR::Ku1, "ku1", base_ku1)
            } else {
                (MaterialParameterNameIR::Ms, "ms", base_ms)
            }
        }
        "ku1" => {
            if base_ku1 > 0.0 {
                (MaterialParameterNameIR::Ku1, "ku1", base_ku1)
            } else {
                errors.push(format!(
                    "hysteresis_supervisor_nucleation_spot_zero_ku1: nucleation_spot.parameter='ku1' requires positive uniaxial_anisotropy on magnet '{target_id}'"
                ));
                return;
            }
        }
        "ms" => (MaterialParameterNameIR::Ms, "ms", base_ms),
        other => {
            errors.push(format!(
                "hysteresis_supervisor_nucleation_spot_invalid_parameter: unsupported nucleation_spot.parameter '{other}'"
            ));
            return;
        }
    };

    let (min_xyz, max_xyz) = resolve_magnet_world_bounds(problem, magnet)
        .unwrap_or(([0.0, 0.0, 0.0], [0.0, 0.0, 0.0]));
    let center = [
        min_xyz[0] + spot.position_frac[0] * (max_xyz[0] - min_xyz[0]),
        min_xyz[1] + spot.position_frac[1] * (max_xyz[1] - min_xyz[1]),
        min_xyz[2] + spot.position_frac[2] * (max_xyz[2] - min_xyz[2]),
    ];

    problem
        .material_parameter_fields
        .push(MaterialParameterAssignmentIR {
            assignment_id: format!("supervisor_nucleation_spot_{target_id}_{param_label}"),
            owner_object: target_id.clone(),
            region_id: None,
            parameter,
            value: MaterialParameterFieldIR::Radial {
                center,
                radius: spot.radius_m,
                inside: base_value * spot.scale,
                outside: base_value,
                frame: RegionFrameIR::World,
                unit: Some(parameter.canonical_unit().to_string()),
            },
            priority: 0,
            conflict_policy: RegionConflictPolicyIR::HigherPriorityWins,
        });
    applied.push(format!("nucleation_spot:{target_id}:{param_label}"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan;
    use fullmag_ir::{
        AdaptiveRefinementIR, AutoFieldScheduleIR, AxisBoundary, FdmDemagPeriodicityIR,
        HysteresisSupervisorIR, MeasurementAxisIR, OutputIR, RegionRefIR, SamplingIR,
        SpinTorqueModuleIR,
    };

    fn base_hysteresis_problem() -> ProblemIR {
        let mut ir = ProblemIR::bootstrap_example();
        ir.geometry.entries = vec![fullmag_ir::GeometryEntryIR::Box {
            name: "film".to_string(),
            size: [100e-9, 100e-9, 10e-9],
        }];
        ir.regions = vec![fullmag_ir::RegionIR {
            name: "film_region".to_string(),
            geometry: "film".to_string(),
        }];
        ir.materials = vec![fullmag_ir::MaterialIR {
            name: "permalloy".to_string(),
            saturation_magnetisation: 8.0e5,
            exchange_stiffness: 1.3e-11,
            damping: 0.05,
            uniaxial_anisotropy: None,
            anisotropy_axis: None,
            ..Default::default()
        }];
        ir.magnets = vec![MagnetIR {
            object_id: Some("film_obj".to_string()),
            name: "film".to_string(),
            region: "film_region".to_string(),
            material: "permalloy".to_string(),
            initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            }),
            absorbing_boundary: None,
        }];
        ir.energy_terms = vec![EnergyTermIR::Exchange, EnergyTermIR::Demag {
            realization: Default::default(),
        }];
        ir.backend_policy.requested_backend = BackendTarget::Fdm;
        ir.backend_policy.execution_precision = ExecutionPrecision::Double;
        ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: Some(fullmag_ir::FdmHintsIR {
                cell: [5e-9, 5e-9, 10e-9],
                default_cell: Some([5e-9, 5e-9, 10e-9]),
                per_magnet: None,
                demag: None,
                boundary_correction: None,
                boundary_phi_floor: None,
                boundary_delta_min: None,
                projection_policy: None,
            }),
            fem: None,
            hybrid: None,
        });
        ir.study = StudyIR::Hysteresis {
            field_min_mT: Some(-100.0),
            field_max_mT: Some(100.0),
            field_step_mT: Some(10.0),
            field_values_mT: None,
            field_unit_provenance: None,
            direction: Some([1.0, 0.0, 0.0]),
            orientation: Some(FieldOrientationIR::Preset {
                preset_name: "in_plane_x".to_string(),
            }),
            measurement_axis: MeasurementAxisIR::field_axis(),
            angular_family: None,
            initial_protocol: "positive_saturation".to_string(),
            initial_state_ref: None,
            saturation: None,
            branch_mode: "major_loop".to_string(),
            settle_pipeline: None,
            storage: None,
            field_schedule: None,
            schedule_refinements: None,
            adaptive_refinement: None,
            auto_field_schedule: None,
            minor_loops: None,
            record_electrical: false,
            per_layer_magnetization: false,
            dc_bias_current: 0.0,
            circuit_id: None,
            bias_field_mT: None,
            dynamics: None,
            supervisor: None,
            sampling: SamplingIR {
                outputs: vec![OutputIR::Scalar {
                    name: "mx".to_string(),
                    every_seconds: 1.0e-12,
                }],
                table_autosave: None,
                stage_autosave: None,
            },
        };
        ir
    }

    fn set_supervisor(ir: &mut ProblemIR, sup: Option<HysteresisSupervisorIR>) {
        if let StudyIR::Hysteresis { supervisor, .. } = &mut ir.study {
            *supervisor = sup;
        }
    }

    fn force_gpu(ir: &mut ProblemIR, precision: ExecutionPrecision) {
        ir.backend_policy.execution_precision = precision;
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({
                "device": "gpu",
                "execution_precision": match precision {
                    ExecutionPrecision::Single => "single",
                    ExecutionPrecision::Double => "double",
                },
            }),
        );
    }

    #[test]
    fn omitted_supervisor_leaves_plan_supervisor_none_and_zero_slots() {
        let ir = base_hysteresis_problem();
        let encoded = serde_json::to_value(&ir.study).unwrap();
        assert!(
            encoded.get("supervisor").is_none(),
            "None supervisor must be omitted from ProblemIR JSON"
        );
        let exec = plan(&ir).expect("baseline hysteresis must plan");
        assert!(exec.hysteresis_supervisor().is_none());
        assert_eq!(exec.supervisor_ring_buffer_slot_count(), 0);
        assert!(!exec.supervisor_needs_thermal_prealloc());
    }

    #[test]
    fn preset_modes_expand_deterministically() {
        // Off
        let mut ir_off = base_hysteresis_problem();
        set_supervisor(&mut ir_off, Some(HysteresisSupervisorIR::off()));
        let exec_off = plan(&ir_off).expect("mode=off plans");
        let sup_off = exec_off.hysteresis_supervisor().expect("plan carries off record");
        assert!(!sup_off.active);
        assert_eq!(sup_off.resolved_mode, HysteresisSupervisorModeIR::Off);
        assert_eq!(sup_off.ring_buffer_slot_count, 0);
        assert!(!sup_off.needs_thermal_prealloc);
        assert!(!sup_off.adaptive_step.enable_shrink);
        assert!(!sup_off.adaptive_step.enable_grow);

        // Conservative
        let mut ir_cons = base_hysteresis_problem();
        set_supervisor(&mut ir_cons, Some(HysteresisSupervisorIR::conservative()));
        let exec_cons = plan(&ir_cons).expect("mode=conservative plans");
        let sup_cons = exec_cons.hysteresis_supervisor().unwrap();
        assert!(sup_cons.active);
        assert!(sup_cons.adaptive_step.enable_shrink);
        assert!(!sup_cons.adaptive_step.enable_grow);
        assert_eq!(sup_cons.adaptive_step.rollback_depth, 2);
        assert_eq!(sup_cons.solver_escalation, ToolPolicyIR::Auto);
        assert_eq!(sup_cons.perturbation_probe.policy, ToolPolicyIR::Advise);
        assert_eq!(sup_cons.thermal_kick.policy, ToolPolicyIR::Off);
        assert_eq!(sup_cons.grains_policy, ModelRealismPolicyIR::Advise);
        assert_eq!(sup_cons.nucleation_spot_policy, ModelRealismPolicyIR::Advise);
        assert_eq!(sup_cons.ring_buffer_slot_count, 3);
        assert!(!sup_cons.needs_thermal_prealloc);

        // Auto on FP64 lane
        let mut ir_auto = base_hysteresis_problem();
        set_supervisor(&mut ir_auto, Some(HysteresisSupervisorIR::auto()));
        let exec_auto = plan(&ir_auto).expect("mode=auto FP64 plans");
        let sup_auto = exec_auto.hysteresis_supervisor().unwrap();
        assert!(sup_auto.active);
        assert!(sup_auto.adaptive_step.enable_shrink);
        assert!(sup_auto.adaptive_step.enable_grow);
        assert_eq!(sup_auto.solver_escalation, ToolPolicyIR::Auto);
        assert_eq!(sup_auto.perturbation_probe.policy, ToolPolicyIR::Auto);
        assert_eq!(sup_auto.thermal_kick.policy, ToolPolicyIR::Auto);
        assert!(sup_auto.thermal_kick_qualified);
        assert!(sup_auto.energy_lyapunov_enabled);
        assert_eq!(sup_auto.ring_buffer_slot_count, 3);
        assert!(sup_auto.needs_thermal_prealloc);
    }

    #[test]
    fn lane_without_stability_test_cannot_certify_or_kick() {
        let mut ir = base_hysteresis_problem();
        assert_eq!(
            assess_stability_test_qualification(&ir, BackendTarget::Fdm, false),
            None
        );
        for (backend, is_multilayer) in [(BackendTarget::Fem, false), (BackendTarget::Fdm, true)] {
            assert!(assess_stability_test_qualification(&ir, backend, is_multilayer).is_some());
        }
        force_gpu(&mut ir, ExecutionPrecision::Single);
        set_supervisor(&mut ir, Some(HysteresisSupervisorIR::auto()));
        let exec = plan(&ir).expect("auto preset on FP32 plans");
        let supervisor = exec.hysteresis_supervisor().unwrap();
        assert!(!supervisor.stability_test_qualified);
        assert!(supervisor.stability_test_unavailable_reason.is_some());
        assert_eq!(supervisor.thermal_kick.policy, ToolPolicyIR::Off);
        assert!(supervisor
            .preflight_advisories
            .iter()
            .any(|advisory| advisory.contains("no_escape_found")));
    }

    #[test]
    fn auto_preset_degrades_thermal_kick_on_fp32_gpu_while_explicit_custom_fails_closed() {
        // Auto preset gracefully degrades thermal_kick to Off on FP32 GPU.
        let mut ir_auto = base_hysteresis_problem();
        force_gpu(&mut ir_auto, ExecutionPrecision::Single);
        set_supervisor(&mut ir_auto, Some(HysteresisSupervisorIR::auto()));
        let exec_auto = plan(&ir_auto).expect("auto preset on FP32 GPU must degrade thermal kick cleanly");
        let sup_auto = exec_auto.hysteresis_supervisor().unwrap();
        assert!(!sup_auto.thermal_kick_qualified);
        assert_eq!(sup_auto.thermal_kick.policy, ToolPolicyIR::Off);
        assert!(sup_auto.thermal_kick_unavailable_reason.is_some());
        assert_eq!(sup_auto.perturbation_probe.policy, ToolPolicyIR::Auto);
        assert!(!sup_auto.needs_thermal_prealloc);

        // Explicit Custom + ThermalKickPolicy(Auto) on FP32 GPU must FAIL CLOSED!
        let mut ir_custom = base_hysteresis_problem();
        force_gpu(&mut ir_custom, ExecutionPrecision::Single);
        let mut custom = HysteresisSupervisorIR::custom();
        custom.thermal_kick = Some(ThermalKickPolicyIR {
            policy: ToolPolicyIR::Auto,
            ..Default::default()
        });
        set_supervisor(&mut ir_custom, Some(custom));
        let err = plan(&ir_custom).expect_err("explicit thermal_kick=auto on FP32 GPU must fail closed");
        assert!(
            err.reasons
                .iter()
                .any(|r| r.contains("hysteresis_supervisor_thermal_kick_gpu_unqualified") && r.contains("fallback=none")),
            "unexpected error: {:?}",
            err.reasons
        );
    }

    #[test]
    fn pbc_realistic_lowers_voronoi_only_when_pbc_active_and_no_user_disorder() {
        // Without PBC: PbcRealistic must NOT inject Voronoi fields.
        let mut ir_open = base_hysteresis_problem();
        set_supervisor(&mut ir_open, Some(HysteresisSupervisorIR::pbc_realistic()));
        let exec_open = plan(&ir_open).expect("pbc_realistic without PBC plans");
        let sup_open = exec_open.hysteresis_supervisor().unwrap();
        assert!(sup_open.preflight_realism_applied.is_empty());
        let BackendPlanIR::Fdm(fdm_open) = &exec_open.backend_plan else {
            panic!("expected FDM plan");
        };
        assert!(fdm_open.voronoi_realizations.is_empty());

        // With 2D PBC and uniaxial film: PbcRealistic lowers VoronoiParameterFieldIR before freeze!
        let mut ir_pbc = base_hysteresis_problem();
        ir_pbc.materials[0].uniaxial_anisotropy = Some(5.0e4);
        ir_pbc.materials[0].anisotropy_axis = Some([1.0, 0.0, 0.0]);
        ir_pbc.pbc = Some(FdmPeriodicityIR {
            axes: [AxisBoundary::Periodic, AxisBoundary::Periodic, AxisBoundary::Open],
            demag: FdmDemagPeriodicityIR::TruncatedImages,
            image_counts: Some([2, 2, 0]),
        });
        set_supervisor(&mut ir_pbc, Some(HysteresisSupervisorIR::pbc_realistic()));
        let exec_pbc = plan(&ir_pbc).expect("pbc_realistic with PBC plans and lowers Voronoi");
        let sup_pbc = exec_pbc.hysteresis_supervisor().unwrap();
        assert!(sup_pbc.preflight_symmetry_risk);
        assert_eq!(sup_pbc.preflight_realism_applied, vec!["voronoi_grains:film_obj"]);
        let BackendPlanIR::Fdm(fdm_pbc) = &exec_pbc.backend_plan else {
            panic!("expected FDM plan");
        };
        assert_eq!(fdm_pbc.voronoi_realizations.len(), 1);
        assert_eq!(fdm_pbc.voronoi_realizations[0].object_id, "film_obj");
        assert!(fdm_pbc.material.ms_field.is_some());
        assert!(fdm_pbc.material.ku1_field.is_some());
    }

    #[test]
    fn nucleation_spot_preflight_auto_targets_ku1_when_positive_else_ms() {
        // Case 1: Soft Permalloy (Ku1 = None) -> lowers radial Ms field
        let mut ir_soft = base_hysteresis_problem();
        let mut sup_soft = HysteresisSupervisorIR::custom();
        sup_soft.nucleation_spot_policy = Some(ModelRealismPolicyIR::PreflightAuto);
        sup_soft.nucleation_spot = Some(NucleationSpotIR {
            position_frac: [0.25, 0.25, 0.5],
            radius_m: 20e-9,
            parameter: "auto".to_string(),
            scale: 0.85,
            object_id: None,
        });
        set_supervisor(&mut ir_soft, Some(sup_soft.clone()));
        let exec_soft = plan(&ir_soft).expect("nucleation spot on soft film plans");
        let sup_plan_soft = exec_soft.hysteresis_supervisor().unwrap();
        assert_eq!(
            sup_plan_soft.preflight_realism_applied,
            vec!["nucleation_spot:film_obj:ms"]
        );
        let BackendPlanIR::Fdm(fdm_soft) = &exec_soft.backend_plan else {
            panic!("expected FDM plan");
        };
        let ms_field = fdm_soft
            .material
            .ms_field
            .as_ref()
            .expect("radial Ms field must be synthesized");
        assert!(ms_field.iter().any(|&v| (v - 8.0e5 * 0.85).abs() < 1.0));
        assert!(ms_field.iter().any(|&v| (v - 8.0e5).abs() < 1.0));

        // Case 2: Uniaxial film (Ku1 > 0) -> lowers radial Ku1 field
        let mut ir_uni = base_hysteresis_problem();
        ir_uni.materials[0].uniaxial_anisotropy = Some(5.0e4);
        ir_uni.materials[0].anisotropy_axis = Some([0.0, 0.0, 1.0]);
        set_supervisor(&mut ir_uni, Some(sup_soft));
        let exec_uni = plan(&ir_uni).expect("nucleation spot on uniaxial film plans");
        let sup_plan_uni = exec_uni.hysteresis_supervisor().unwrap();
        assert_eq!(
            sup_plan_uni.preflight_realism_applied,
            vec!["nucleation_spot:film_obj:ku1"]
        );
        let BackendPlanIR::Fdm(fdm_uni) = &exec_uni.backend_plan else {
            panic!("expected FDM plan");
        };
        let ku_field = fdm_uni
            .material
            .ku1_field
            .as_ref()
            .expect("radial Ku1 field must be synthesized");
        assert!(ku_field.iter().any(|&v| (v - 5.0e4 * 0.85).abs() < 1.0));
        assert!(ku_field.iter().any(|&v| (v - 5.0e4).abs() < 1.0));
    }

    #[test]
    fn isothermal_validates_conflicts_and_plans_fixed_heun_with_lyapunov_disabled() {
        // Conflicting problem.temperature must fail closed.
        let mut ir_conflict = base_hysteresis_problem();
        ir_conflict.temperature = Some(100.0);
        let mut sup = HysteresisSupervisorIR::custom();
        sup.isothermal = Some(IsothermalPolicyIR {
            temperature_K: 300.0,
            ..Default::default()
        });
        set_supervisor(&mut ir_conflict, Some(sup.clone()));
        let err = plan(&ir_conflict).expect_err("temperature conflict must fail closed");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains("hysteresis_supervisor_isothermal_temperature_conflict")));

        // Explicit MinimizeStep must fail closed.
        let mut ir_min = base_hysteresis_problem();
        if let StudyIR::Hysteresis { settle_pipeline, .. } = &mut ir_min.study {
            *settle_pipeline = Some(SettlePipelineIR::Sequence {
                steps: vec![SettleStepIR::Minimize {
                    method: "projected_gradient_bb".to_string(),
                    torque_tolerance: 1e-4,
                    energy_tolerance: 1e-9,
                    max_steps: 500,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "stop_stage".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                }],
            });
        }
        set_supervisor(&mut ir_min, Some(sup.clone()));
        let err_min = plan(&ir_min).expect_err("MinimizeStep with isothermal must fail closed");
        assert!(err_min
            .reasons
            .iter()
            .any(|r| r.contains("hysteresis_supervisor_isothermal_minimize_conflict")));

        // Forced GPU FP32 isothermal must fail closed with no CPU fallback.
        let mut ir_gpu_fp32 = base_hysteresis_problem();
        force_gpu(&mut ir_gpu_fp32, ExecutionPrecision::Single);
        set_supervisor(&mut ir_gpu_fp32, Some(sup.clone()));
        let err_gpu = plan(&ir_gpu_fp32).expect_err("forced GPU FP32 isothermal must fail closed");
        assert!(err_gpu
            .reasons
            .iter()
            .any(|r| r.contains("hysteresis_supervisor_isothermal_gpu_unqualified") && r.contains("fallback=none")));

        // Valid FP64 isothermal plans fixed-step Heun and disables Lyapunov energy checks.
        let mut ir_ok = base_hysteresis_problem();
        set_supervisor(&mut ir_ok, Some(sup));
        let exec = plan(&ir_ok).expect("valid FP64 isothermal must plan");
        let planned_sup = exec.hysteresis_supervisor().unwrap();
        assert!(!planned_sup.energy_lyapunov_enabled);
        assert!(planned_sup.energy_lyapunov_disabled_reason.is_some());
        assert_eq!(planned_sup.regime, HYSTERESIS_SUPERVISOR_REGIME_ISOTHERMAL);
        assert!(planned_sup.needs_thermal_prealloc);
        let BackendPlanIR::Fdm(fdm) = &exec.backend_plan else {
            panic!("expected FDM plan");
        };
        assert_eq!(fdm.integrator, Some(fullmag_ir::IntegratorChoice::Heun));
        assert_eq!(fdm.fixed_timestep, Some(1.0e-13));
        assert_eq!(fdm.temperature, Some(300.0));
        assert_eq!(
            fdm.thermal_seed_config,
            Some(ThermalSeedConfig {
                runtime_stream: None,
                policy: SeedPolicy::Fixed,
                seed: Some(42),
            })
        );
    }

    #[test]
    fn non_conservative_stt_auto_disables_lyapunov_and_rejects_forced_probes() {
        let mut ir_stt = base_hysteresis_problem();
        ir_stt.spin_torque_modules.push(SpinTorqueModuleIR::ZhangLi {
            schema_version: Some("zhang_li_torque.v1".to_string()),
            id: Some("zl1".to_string()),
            target: Some(RegionRefIR {
                object_id: "film_obj".to_string(),
                region_id: None,
            }),
            formula_version: "zhang_li.mumax3.v1".to_string(),
            operator_version: Some("zl_mumax3_central_v1".to_string()),
            current_density: Some([1.0e11, 0.0, 0.0]),
            current_source: None,
            degree: 0.7,
            beta: 0.05,
            lande_g: Some(2.0),
        });
        // Auto preset auto-disables Lyapunov checks and probes.
        set_supervisor(&mut ir_stt, Some(HysteresisSupervisorIR::auto()));
        let exec = plan(&ir_stt).expect("auto preset on STT sweep must disable probes cleanly");
        let sup_plan = exec.hysteresis_supervisor().unwrap();
        assert!(!sup_plan.energy_lyapunov_enabled);
        assert!(sup_plan.energy_lyapunov_disabled_reason.is_some());
        assert_eq!(sup_plan.regime, HYSTERESIS_SUPERVISOR_REGIME_NON_CONSERVATIVE);
        assert_eq!(sup_plan.perturbation_probe.policy, ToolPolicyIR::Off);
        assert_eq!(sup_plan.thermal_kick.policy, ToolPolicyIR::Off);
        assert!(!sup_plan.needs_thermal_prealloc);

        // Explicit forced perturbation_probe=Auto must fail closed.
        let mut forced_probe = HysteresisSupervisorIR::custom();
        forced_probe.perturbation_probe = Some(SaddleProbeIR::with_policy(ToolPolicyIR::Auto));
        set_supervisor(&mut ir_stt, Some(forced_probe));
        let err_p = plan(&ir_stt).expect_err("forced perturbation_probe on STT must fail closed");
        assert!(err_p
            .reasons
            .iter()
            .any(|r| r.contains("hysteresis_supervisor_non_conservative_probe_conflict")));

        // Explicit forced thermal_kick=Auto must fail closed.
        let mut forced_kick = HysteresisSupervisorIR::custom();
        forced_kick.thermal_kick = Some(ThermalKickPolicyIR::with_policy(ToolPolicyIR::Auto));
        set_supervisor(&mut ir_stt, Some(forced_kick));
        let err_k = plan(&ir_stt).expect_err("forced thermal_kick on STT must fail closed");
        assert!(err_k
            .reasons
            .iter()
            .any(|r| r.contains("hysteresis_supervisor_non_conservative_thermal_kick_conflict")));
    }

    #[test]
    fn online_adaptive_shrink_suppresses_auto_posthoc_refinement_unless_explicitly_authored() {
        let mut ir = base_hysteresis_problem();
        if let StudyIR::Hysteresis {
            field_min_mT,
            field_max_mT,
            field_step_mT,
            auto_field_schedule,
            supervisor,
            ..
        } = &mut ir.study
        {
            *field_min_mT = None;
            *field_max_mT = None;
            *field_step_mT = None;
            *auto_field_schedule = Some(AutoFieldScheduleIR::default());
            *supervisor = Some(HysteresisSupervisorIR::auto());
        }
        let exec = plan(&ir).expect("auto_field_schedule + supervisor=auto plans");
        assert!(
            exec.hysteresis_supervisor()
                .unwrap()
                .suppress_auto_posthoc_refinement
        );

        // Explicit adaptive_refinement remains respected (not suppressed).
        if let StudyIR::Hysteresis {
            adaptive_refinement,
            ..
        } = &mut ir.study
        {
            *adaptive_refinement = Some(AdaptiveRefinementIR {
                kind: "adaptive_refinement".to_string(),
                enabled: true,
                max_passes: 1,
                max_insertions_per_pass: 8,
                dm_dh_threshold_per_mT: 0.02,
                max_step_mT: 5.0,
                min_step_mT: 0.1,
                include_zero_crossings: true,
                include_high_susceptibility: true,
                include_in_metrics: false,
            });
        }
        let exec_explicit = plan(&ir).expect("explicit adaptive_refinement + supervisor=auto plans");
        assert!(
            !exec_explicit
                .hysteresis_supervisor()
                .unwrap()
                .suppress_auto_posthoc_refinement
        );
    }

    #[test]
    fn explicit_field_values_defaults_adaptive_shrink_and_grow_to_false() {
        let mut ir = base_hysteresis_problem();
        if let StudyIR::Hysteresis {
            field_min_mT,
            field_max_mT,
            field_step_mT,
            field_values_mT,
            supervisor,
            ..
        } = &mut ir.study
        {
            *field_min_mT = None;
            *field_max_mT = None;
            *field_step_mT = None;
            *field_values_mT = Some(vec![100.0, 50.0, 0.0, -50.0, -100.0]);
            *supervisor = Some(HysteresisSupervisorIR::auto());
        }
        let exec = plan(&ir).expect("explicit field_values_mT + supervisor=auto plans");
        let sup = exec.hysteresis_supervisor().unwrap();
        assert!(!sup.adaptive_step.enable_shrink);
        assert!(!sup.adaptive_step.enable_grow);
        assert_eq!(sup.perturbation_probe.policy, ToolPolicyIR::Auto);
        assert_eq!(sup.solver_escalation, ToolPolicyIR::Auto);
        assert_eq!(sup.ring_buffer_slot_count, 3);
    }

    #[test]
    fn pbc_realistic_preserves_existing_user_voronoi_and_off_rejects_conflicting_tools() {
        // User already authored Voronoi disorder -> PbcRealistic must NOT inject duplicate Voronoi!
        let mut ir_user_v = base_hysteresis_problem();
        ir_user_v.pbc = Some(FdmPeriodicityIR {
            axes: [AxisBoundary::Periodic, AxisBoundary::Periodic, AxisBoundary::Open],
            demag: FdmDemagPeriodicityIR::TruncatedImages,
            image_counts: Some([2, 2, 0]),
        });
        ir_user_v.voronoi_fields.push(VoronoiParameterFieldIR {
            kind: "voronoi_granular".to_string(),
            schema_version: "voronoi_granular_field.v1".to_string(),
            object_id: "film_obj".to_string(),
            grain_size: 20e-9,
            seed: 99,
            ms_std: 0.02,
            ku1_mean: 0.0,
            ku1_std: 0.0,
            axis_distribution: VoronoiAxisDistributionIR::UniformInPlane,
            gb_exchange_scale: 1.0,
            cone_angle_rad: None,
            cone_axis: None,
        });
        set_supervisor(&mut ir_user_v, Some(HysteresisSupervisorIR::pbc_realistic()));
        let exec = plan(&ir_user_v).expect("pbc_realistic with existing user Voronoi must plan cleanly");
        let sup = exec.hysteresis_supervisor().unwrap();
        assert!(sup.preflight_realism_applied.is_empty());
        assert!(!sup.preflight_symmetry_risk);
        let BackendPlanIR::Fdm(fdm) = &exec.backend_plan else {
            panic!("expected FDM plan");
        };
        assert_eq!(fdm.voronoi_realizations.len(), 1);
        assert_eq!(fdm.voronoi_realizations[0].seed, 99);

        // Mode Off with forced isothermal must fail closed.
        let mut ir_off_bad = base_hysteresis_problem();
        let mut off_iso = HysteresisSupervisorIR::off();
        off_iso.isothermal = Some(IsothermalPolicyIR {
            temperature_K: 300.0,
            ..Default::default()
        });
        set_supervisor(&mut ir_off_bad, Some(off_iso));
        let err = plan(&ir_off_bad).expect_err("mode=off + isothermal must fail closed");
        assert!(err
            .reasons
            .iter()
            .any(|r| r.contains("hysteresis_supervisor_mode_off_conflict")));
    }

    #[test]
    fn custom_rollback_depth_updates_ring_buffer_slot_count_and_advisory_flags_symmetry_risk() {
        let mut ir = base_hysteresis_problem();
        ir.materials[0].uniaxial_anisotropy = Some(5.0e4);
        ir.materials[0].anisotropy_axis = Some([1.0, 0.0, 0.0]);
        ir.pbc = Some(FdmPeriodicityIR {
            axes: [AxisBoundary::Periodic, AxisBoundary::Periodic, AxisBoundary::Open],
            demag: FdmDemagPeriodicityIR::TruncatedImages,
            image_counts: Some([2, 2, 0]),
        });
        let mut sup = HysteresisSupervisorIR::auto();
        sup.adaptive_step = Some(AdaptiveFieldStepIR {
            rollback_depth: 4,
            ..Default::default()
        });
        set_supervisor(&mut ir, Some(sup));
        let exec = plan(&ir).expect("auto with rollback_depth=4 plans");
        let planned = exec.hysteresis_supervisor().unwrap();
        assert_eq!(planned.ring_buffer_slot_count, 5);
        assert_eq!(exec.supervisor_ring_buffer_slot_count(), 5);
        assert!(planned.preflight_symmetry_risk);
        assert!(
            !planned.preflight_advisories.is_empty(),
            "grains_policy=Advise on ideal PBC uniaxial film must emit preflight advisory"
        );
    }

    #[test]
    fn thermal_kick_auto_with_quench_to_zero_k_false_fails_closed() {
        let mut ir = base_hysteresis_problem();
        let mut custom = HysteresisSupervisorIR::custom();
        custom.thermal_kick = Some(ThermalKickPolicyIR {
            policy: ToolPolicyIR::Auto,
            quench_to_zero_K: false,
            ..Default::default()
        });
        set_supervisor(&mut ir, Some(custom));

        // Direct planner lowering fails closed with dedicated error code.
        let err_lower = resolve_and_lower_hysteresis_supervisor(&ir, BackendTarget::Fdm, false)
            .expect_err("thermal_kick(policy=Auto, quench_to_zero_K=false) must fail closed in planner");
        assert!(
            err_lower
                .reasons
                .iter()
                .any(|r| r.contains("hysteresis_supervisor_thermal_kick_quench_required")),
            "unexpected planner error: {:?}",
            err_lower.reasons
        );

        // Full plan() entry point also fails closed.
        let err_plan = plan(&ir)
            .expect_err("plan() must reject thermal_kick(policy=Auto, quench_to_zero_K=false)");
        assert!(
            err_plan
                .reasons
                .iter()
                .any(|r| r.contains("quench_to_zero_K")),
            "unexpected full plan error: {:?}",
            err_plan.reasons
        );

        // Policy Off with quench_to_zero_K=false remains accepted.
        let mut ir_off = base_hysteresis_problem();
        let mut custom_off = HysteresisSupervisorIR::custom();
        custom_off.thermal_kick = Some(ThermalKickPolicyIR {
            policy: ToolPolicyIR::Off,
            quench_to_zero_K: false,
            ..Default::default()
        });
        set_supervisor(&mut ir_off, Some(custom_off));
        assert!(plan(&ir_off).is_ok());
    }
}
