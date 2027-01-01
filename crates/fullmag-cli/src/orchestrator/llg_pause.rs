use super::*;

pub(super) type ThermalContinuation = (
    fullmag_ir::ThermalSeedConfig,
    fullmag_ir::ThermalStreamState,
);

/// Both command loops must pass the same accepted interval to a rebuilt context.
/// Resume keeps the plan captured at the start of the still-live stage.
pub(super) fn prepare_thermal_stream(
    execution_plan: &mut ExecutionPlanIR,
    previous: Option<&ThermalContinuation>,
    resuming: bool,
) -> Option<fullmag_ir::ThermalSeedConfig> {
    let thermal_config = match &mut execution_plan.backend_plan {
        BackendPlanIR::Fdm(plan) if plan.temperature.is_some_and(|t| t > 0.0) => {
            plan.thermal_seed_config.as_mut()
        }
        BackendPlanIR::FdmMultilayer(plan) if plan.temperature.is_some_and(|t| t > 0.0) => {
            plan.thermal_seed_config.as_mut()
        }
        BackendPlanIR::Fem(plan) if plan.temperature.is_some_and(|t| t > 0.0) => {
            plan.thermal_seed_config.as_mut()
        }
        _ => None,
    };
    thermal_config.map(|config| {
        let mut requested = config.clone();
        requested.runtime_stream = None;
        if resuming {
            return requested;
        }
        bind_thermal_stream(config, previous);
        // Resolve entropy before execution so state-only runs can carry the
        // actual seed without relying on a written metadata artifact.
        if config.policy == fullmag_ir::SeedPolicy::SystemEntropy && config.runtime_stream.is_none()
        {
            let raw = uuid::Uuid::new_v4().as_u128();
            let seed = ((raw as u64) ^ ((raw >> 64) as u64)).max(1);
            config.runtime_stream = Some(fullmag_ir::ThermalStreamState {
                resolved_seed: seed,
                next_interval: 0,
            });
        }
        requested
    })
}

pub(super) fn accepted_thermal_stream(
    requested_thermal_config: Option<fullmag_ir::ThermalSeedConfig>,
    execution_plan: &ExecutionPlanIR,
    stage_result: &fullmag_runner::RunResult,
    current_stage_artifact_dir: &Path,
    checkpoint_only: bool,
) -> Result<Option<ThermalContinuation>> {
    Ok(if let Some(requested) = requested_thermal_config {
        let (resolved_seed, next_interval) = if checkpoint_only {
            let config = match &execution_plan.backend_plan {
                BackendPlanIR::Fdm(plan) => plan.thermal_seed_config.as_ref(),
                _ => None,
            }
            .context("state-only thermal plan has no seed configuration")?;
            let seed = config
                .resolved_seed()
                .filter(|seed| *seed != 0)
                .context("state-only thermal stage has no resolved seed")?;
            let local_step = stage_result
                .steps
                .last()
                .map(|step| step.step)
                .context("state-only thermal stage has no terminal accepted step")?;
            let interval = config
                .interval_offset()
                .checked_add(local_step)
                .context("thermal interval counter overflow")?;
            (seed, interval)
        } else {
            let metadata_path = current_stage_artifact_dir.join("metadata.json");
            let metadata: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&metadata_path).with_context(|| {
                    format!(
                        "reading thermal continuation metadata {}",
                        metadata_path.display()
                    )
                })?)
                .context("invalid thermal continuation metadata")?;
            let thermal = &metadata["execution_provenance"]["thermal"];
            let seed = thermal["resolved_seed"]
                .as_u64()
                .filter(|seed| *seed != 0)
                .context("completed thermal stage has no resolved seed")?;
            let interval = thermal["accepted_interval_index"]
                .as_u64()
                .context("completed thermal stage has no accepted interval counter")?;
            (seed, interval)
        };
        Some((
            requested,
            fullmag_ir::ThermalStreamState {
                resolved_seed,
                next_interval,
            },
        ))
    } else {
        None
    })
}

/// A pause keeps the original solver clock and the materialized seed. The live
/// backend owns the advanced RNG cursor, pending dt and controller history.
/// Replanning from the last magnetization cannot reconstruct these quantities.
#[derive(Debug, Clone)]
pub(super) struct PausedLlg {
    stage: ResolvedScriptStage,
    plan: ExecutionPlanIR,
}

/// A fixed-step script can rebuild from the accepted field. The command
/// template belongs to the last script stage, which can have a different field.
#[derive(Debug, Clone)]
pub(super) struct PausedFixedFem {
    pub(super) stage: ResolvedScriptStage,
    pub(super) output_origin_time_s: f64,
    /// Each segment continues the autosave store of the first one.
    pub(super) autosave_root: PathBuf,
}

/// These inputs change with time, but do not appear as a stage drive.
/// A rebuilt solver would restart their local clock.
fn has_time_dependent_fem_input(fem: &fullmag_ir::FemPlanIR) -> bool {
    let dynamic = |envelope: &Option<fullmag_ir::TimeEnvelopeIR>| {
        envelope
            .as_ref()
            .is_some_and(|envelope| !matches!(envelope, fullmag_ir::TimeEnvelopeIR::Constant { .. }))
    };
    fem.oersted_time_dep_kind != 0
        || fem.mask_field_term_bases.iter().any(|basis| basis.time_dependent)
        || fem.spin_torque_contract.as_ref().is_some_and(|torque| {
            dynamic(&torque.sot_envelope)
                || matches!(
                    &torque.sot_drive,
                    Some(fullmag_ir::PrescribedSotV1DriveIR::SignedScalar { envelope, .. })
                        if dynamic(envelope)
                )
        })
}

impl PausedFixedFem {
    pub(super) fn supported_plan<'a>(
        stage: &ResolvedScriptStage,
        plan: &'a ExecutionPlanIR,
    ) -> Option<&'a fullmag_ir::FemPlanIR> {
        let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
            return None;
        };
        if !matches!(
            stage.ir.study,
            StudyIR::TimeEvolution {
                dynamics: DynamicsIR::Llg { .. },
                ..
            }
        ) || fem.fixed_timestep.is_none()
            || fem.time_stage.static_field_probe.is_some()
            || fem.mechanics.is_some()
            || fem.magnetoelastic.is_some()
            || requires_live_state(stage, plan)
        {
            return None;
        }
        Some(fem)
    }

    pub(super) fn capture(
        stage: &ResolvedScriptStage,
        plan: &ExecutionPlanIR,
        remaining_s: Option<f64>,
        autosave_root: &Path,
    ) -> Option<Box<Self>> {
        let fem = Self::supported_plan(stage, plan)?;
        let remaining_s = remaining_s?;
        let mut stage = stage.clone();
        stage.until_seconds = remaining_s;
        Some(Box::new(Self {
            stage,
            output_origin_time_s: fem.time_stage.output_origin_time_s(),
            autosave_root: autosave_root.to_path_buf(),
        }))
    }
}

pub(super) fn requires_live_state(stage: &ResolvedScriptStage, plan: &ExecutionPlanIR) -> bool {
    if !matches!(
        stage.ir.study,
        StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg { .. },
            ..
        }
    ) {
        return false;
    }
    let (temperature, adaptive) = match &plan.backend_plan {
        BackendPlanIR::Fdm(p) => (p.temperature, p.adaptive_timestep.is_some()),
        BackendPlanIR::Fem(p) if has_time_dependent_fem_input(p) => return true,
        BackendPlanIR::Fem(p) => (p.temperature, p.adaptive_timestep.is_some()),
        _ => return false,
    };
    adaptive || temperature.is_some_and(|t| t > 0.0) || has_time_dependent_stage_drive(&stage.ir)
}

/// The batch runner owns the coupled transport state and torque updates.
pub(super) fn needs_transport_workflow(plan: &ExecutionPlanIR) -> bool {
    matches!(&plan.backend_plan, BackendPlanIR::Fdm(p) if !p.spin_transport_plans.is_empty())
}

/// Some execution engines only implement the batch runner. Do not change
/// their execution choice just because the user opened an interactive session.
pub(super) fn supports_retained_solver(
    stage: &ResolvedScriptStage,
    plan: &ExecutionPlanIR,
) -> Result<bool> {
    if !requires_live_state(stage, plan) || needs_transport_workflow(plan) {
        return Ok(false);
    }
    let engine = fullmag_runner::resolve_planned_runtime_engine(&stage.ir, plan)?;
    Ok(match &plan.backend_plan {
        BackendPlanIR::Fdm(_) => engine.engine_id != "fdm_cpu_native_hpc",
        BackendPlanIR::Fem(_) => cfg!(feature = "fem-gpu"),
        _ => false,
    })
}

impl PausedLlg {
    /// Only advertise in-session continuation when this execution actually
    /// owned a live solver. A field-only checkpoint cannot replace its history.
    pub(super) fn pause_state(
        stage: &ResolvedScriptStage,
        plan: &ExecutionPlanIR,
        retained: bool,
    ) -> (Option<Box<Self>>, Option<String>) {
        if let Some(reason) = checkpoint_resume_error_for_backend_plan(&plan.backend_plan) {
            return (None, Some(reason));
        }
        if !retained && requires_live_state(stage, plan) {
            return (None, Some(
                "This engine cannot retain the LLG controller, thermal stream or waveform clock across a pause".into(),
            ));
        }
        (Self::capture(stage, plan), None)
    }

    fn capture(stage: &ResolvedScriptStage, plan: &ExecutionPlanIR) -> Option<Box<Self>> {
        requires_live_state(stage, plan).then(|| {
            Box::new(Self {
                stage: stage.clone(),
                plan: plan.clone(),
            })
        })
    }

    pub(super) fn require_runtime(
        &self,
        runtime: Option<&mut fullmag_runner::InteractiveRuntime>,
    ) -> Result<()> {
        let runtime = runtime.context("Paused LLG runtime is no longer available")?;
        if !runtime.matches_plan(&self.plan)? {
            bail!("The live solver no longer matches the paused LLG stage");
        }
        Ok(())
    }

    pub(super) fn into_segment(
        mut self: Box<Self>,
        remaining_s: f64,
    ) -> Result<(ResolvedScriptStage, ExecutionPlanIR)> {
        if !remaining_s.is_finite() || remaining_s <= 0.0 || remaining_s > self.stage.until_seconds
        {
            bail!("Invalid remaining time for the paused LLG stage");
        }
        self.stage.until_seconds = remaining_s;
        Ok((self.stage, self.plan))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_fem_pause_keeps_the_authored_stage() {
        let root = Path::new("run");
        let ir = ProblemIR::bootstrap_example();
        let mut plan = fullmag_plan::plan(&ir).unwrap();
        let mut stage = ResolvedScriptStage::solver(ir, 400e-12, "flat_run");
        stage.ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Zeeman {
            b: [0.0, 0.0, 0.075],
        }];
        assert!(PausedFixedFem::capture(&stage, &plan, Some(230e-12), root).is_none());
        let mut fem = fullmag_ir::FemPlanIR::default();
        fem.fixed_timestep = Some(0.5e-12);
        fem.time_stage.start_time_s = 10e-12;
        fem.time_stage.waveform_origin_time_s = Some(0.0);
        plan.backend_plan = BackendPlanIR::Fem(fem);
        let saved = PausedFixedFem::capture(&stage, &plan, Some(230e-12), root).unwrap();
        assert_eq!(saved.stage.until_seconds, 230e-12);
        assert_eq!(saved.stage.ir.energy_terms, stage.ir.energy_terms);
        assert_eq!(saved.stage.entrypoint_kind, "flat_run");
        assert_eq!(saved.output_origin_time_s, 10e-12);
        assert_eq!(saved.autosave_root, root);

        // A rebuilt solver would restart the local clock of these inputs.
        let refused = |change: fn(&mut fullmag_ir::FemPlanIR)| {
            let mut plan = plan.clone();
            let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
                unreachable!()
            };
            change(fem);
            assert!(PausedFixedFem::supported_plan(&stage, &plan).is_none());
            assert!(PausedLlg::pause_state(&stage, &plan, false).1.is_some());
            assert!(PausedLlg::pause_state(&stage, &plan, true).0.is_some());
        };
        refused(|fem| fem.oersted_time_dep_kind = 1);
        refused(|fem| {
            fem.mask_field_term_bases = vec![fullmag_ir::ResolvedMaskFieldTermBasisIR {
                drive_id: "mask".into(),
                term_index: 0,
                time_origin: fullmag_ir::FieldTimeOriginIR::StageLocal,
                time_expression: "t".into(),
                time_program: Vec::new(),
                time_dependent: true,
                field_xyz: Vec::new(),
                projection_signature: String::new(),
            }];
        });

        let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
            unreachable!()
        };
        fem.time_stage.start_time_s = 180e-12;
        fem.time_stage.output_origin_time_s = Some(saved.output_origin_time_s);
        let again = PausedFixedFem::capture(&saved.stage, &plan, Some(80e-12), root).unwrap();
        assert_eq!(again.output_origin_time_s, 10e-12);
        let BackendPlanIR::Fem(fem) = &mut plan.backend_plan else {
            unreachable!()
        };
        fem.temperature = Some(300.0);
        assert!(PausedFixedFem::capture(&stage, &plan, Some(230e-12), root).is_none());
    }

    #[test]
    fn llg_pause_retains_thermal_stream_and_rejects_lost_runtime() {
        let ir = ProblemIR::bootstrap_example();
        let mut plan = fullmag_plan::plan(&ir).unwrap();
        let stage = ResolvedScriptStage::solver(ir, 4e-13, "run");
        let BackendPlanIR::Fdm(fdm) = &mut plan.backend_plan else {
            panic!("FDM required")
        };
        fdm.temperature = Some(300.0);
        fdm.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
            policy: fullmag_ir::SeedPolicy::SystemEntropy,
            seed: None,
            runtime_stream: Some(fullmag_ir::ThermalStreamState {
                resolved_seed: 12345,
                next_interval: 39,
            }),
        });
        let saved = PausedLlg::capture(&stage, &plan).unwrap();
        assert!(saved.require_runtime(None).is_err());
        let (resumed, plan) = saved.into_segment(2e-13).unwrap();
        assert_eq!(resumed.until_seconds, 2e-13);
        let BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
            unreachable!()
        };
        let seed = fdm.thermal_seed_config.unwrap();
        assert_eq!(seed.interval_offset(), 39);
        assert_eq!(seed.resolved_seed(), Some(12345));
    }

    #[test]
    fn llg_pause_live_runtime_matches_the_uninterrupted_thermal_trajectory() {
        let root = tempfile::tempdir().unwrap();
        let mut ir = ProblemIR::bootstrap_example();
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(),
            serde_json::json!({"device":"cpu"}),
        );
        let dt = 2.0_f64.powi(-50);
        if let StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg { fixed_timestep, .. },
            sampling,
            ..
        } = &mut ir.study
        {
            *fixed_timestep = Some(dt);
            sampling.outputs.clear();
        }
        ir.temperature = Some(300.0);
        ir.energy_terms
            .push(fullmag_ir::EnergyTermIR::ThermalNoise {
                temperature: 300.0,
                seed: Some(381),
            });
        let plan = fullmag_plan::plan(&ir).unwrap();
        let stage = ResolvedScriptStage::solver(ir, 4.0 * dt, "run");
        assert!(supports_retained_solver(&stage, &plan).unwrap());
        let make =
            || fullmag_runner::create_planned_interactive_runtime(&stage.ir, &plan, None).unwrap();
        let execute = |runtime: &mut fullmag_runner::InteractiveRuntime,
                       segment: &ResolvedScriptStage,
                       plan: &ExecutionPlanIR,
                       name: &str,
                       pause: bool,
                       expected_interval: u64| {
            let directory = root.path().join(name);
            std::fs::create_dir_all(&directory).unwrap();
            let result = runtime
                .execute_planned_streaming_with_autosave_root(
                    &segment.ir,
                    plan,
                    segment.until_seconds,
                    &directory,
                    root.path(),
                    3,
                    &fullmag_runner::DisplaySelectionState::default,
                    None,
                    |update| {
                        if pause && update.stats.step == 1 {
                            fullmag_runner::StepAction::Pause
                        } else {
                            fullmag_runner::StepAction::Continue
                        }
                    },
                )
                .unwrap();
            let metadata: serde_json::Value =
                serde_json::from_slice(&std::fs::read(directory.join("metadata.json")).unwrap())
                    .unwrap();
            let thermal = &metadata["execution_provenance"]["thermal"];
            assert_eq!(thermal["resolved_seed"], 381);
            assert_eq!(thermal["accepted_interval_index"], expected_interval);
            result
        };
        let expected = execute(&mut make(), &stage, &plan, "whole", false, 4);
        let mut runtime = make();
        let first = execute(&mut runtime, &stage, &plan, "first", true, 1);
        assert_eq!(first.status, fullmag_runner::RunStatus::Paused);
        let saved = PausedLlg::capture(&stage, &plan).unwrap();
        saved.require_runtime(Some(&mut runtime)).unwrap();
        let (tail, plan) = saved.into_segment(3.0 * dt).unwrap();
        runtime.resume_paused_stage().unwrap();
        let actual = execute(&mut runtime, &tail, &plan, "tail", false, 4);
        assert_eq!(actual.status, fullmag_runner::RunStatus::Completed);
        assert_eq!(actual.final_magnetization, expected.final_magnetization);
        assert!(runtime.resume_paused_stage().is_err());

        // Recreate the runtime from the field, exactly as on a new command.
        // The persisted cursor is global even when the resumed segment is local.
        let mut next = plan.clone();
        let request = prepare_thermal_stream(&mut next, None, true);
        let cursor =
            accepted_thermal_stream(request, &plan, &actual, &root.path().join("tail"), false)
                .unwrap()
                .unwrap();
        assert_eq!(cursor.1.next_interval, 4);
        prepare_thermal_stream(&mut next, Some(&cursor), false);
        let BackendPlanIR::Fdm(fdm) = &mut next.backend_plan else {
            unreachable!()
        };
        assert_eq!(
            fdm.thermal_seed_config.as_ref().unwrap().interval_offset(),
            4
        );
        fdm.initial_magnetization = actual.final_magnetization;
        let mut fresh =
            fullmag_runner::create_planned_interactive_runtime(&stage.ir, &next, None).unwrap();
        let eighth = execute(&mut fresh, &stage, &next, "new-command", false, 8);
        let mut extended = stage.clone();
        extended.until_seconds *= 2.0;
        let reference = execute(&mut make(), &extended, &plan, "reference", false, 8);
        // Pause/resume above must be bit-exact. A separate command calls
        // ExchangeLlgState::new, reprojecting each input vector to unit norm.
        // Bound its rounding error independently of both exact cursor checks.
        assert_eq!(
            eighth.final_magnetization.len(),
            reference.final_magnetization.len()
        );
        for (a, b) in eighth
            .final_magnetization
            .iter()
            .flatten()
            .zip(reference.final_magnetization.iter().flatten())
        {
            assert!(
                (a - b).abs() <= 8.0 * f64::EPSILON,
                "new-command drift {a} versus {b}"
            );
        }
        prepare_thermal_stream(&mut next, None, false);
        let BackendPlanIR::Fdm(fdm) = &next.backend_plan else {
            unreachable!()
        };
        assert_eq!(
            fdm.thermal_seed_config.as_ref().unwrap().interval_offset(),
            0
        );
    }

    #[test]
    fn llg_pause_is_distinct_from_an_ordinary_fixed_stage() {
        let ir = ProblemIR::bootstrap_example();
        let mut plan = fullmag_plan::plan(&ir).unwrap();
        let stage = ResolvedScriptStage::solver(ir, 4e-13, "run");
        let (ordinary, error) = PausedLlg::pause_state(&stage, &plan, false);
        assert!(ordinary.is_none() && error.is_none());
        let BackendPlanIR::Fdm(fdm) = &mut plan.backend_plan else {
            panic!("FDM required")
        };
        fdm.temperature = Some(300.0);
        let (unavailable, reason) = PausedLlg::pause_state(&stage, &plan, false);
        assert!(unavailable.is_none());
        assert!(reason.unwrap().contains("cannot retain"));
        let (live, error) = PausedLlg::pause_state(&stage, &plan, true);
        assert!(live.is_some() && error.is_none());
        for duration in [0.0, -1.0, 5e-13, f64::NAN] {
            let saved = PausedLlg::capture(&stage, &plan).unwrap();
            assert!(saved.into_segment(duration).is_err());
        }
    }
}
