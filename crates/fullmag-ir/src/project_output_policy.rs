//! Pure output policy materialization shared by authoring and runtime adapters.
//! This does not check writer availability, reserve paths, or perform I/O.
//! Runtime owners must enforce supported formats before execution.

use crate::{
    AutosaveFormatIR, AutosaveLayoutIR, FieldAutosaveIR, OutputDataFormatIR, OutputIR, ProblemIR,
    StageAutosaveIR, StudyIR,
};

/// Accepted-step cadence of a field requested for a relaxation stage.
const RELAXATION_FIELD_EVERY_STEPS: u64 = 100;

/// Route explicitly requested fields and tables to the primary writer before
/// planning. A study that requests no output keeps no writer: this function never
/// invents a field, table or cadence. Explicit stage policies retain their schema
/// and cadence; a conflicting primary format is an error.
pub fn configure_project_autosave_policy(
    problem: &mut ProblemIR,
    data_format: OutputDataFormatIR,
    until_seconds: f64,
) -> Result<(), String> {
    if problem.static_field_probe()?.is_some() {
        if until_seconds != 0.0 {
            return Err("static_field_probe requires a zero execution horizon".into());
        }
        return Ok(());
    }
    let format = match data_format {
        OutputDataFormatIR::Zarr => AutosaveFormatIR::Zarr,
        OutputDataFormatIR::Hdf5 => AutosaveFormatIR::Hdf5,
    };
    if problem.study.sampling().stage_autosave.is_some() {
        let sampling = problem.study.sampling_mut();
        let policy = sampling
            .stage_autosave
            .as_mut()
            .expect("existing stage policy");
        if policy.format != format {
            return Err(
                "project data_format conflicts with the explicit stage autosave format".into(),
            );
        }
        if policy.table.is_none() {
            policy.table = sampling.table_autosave.clone();
        }
        return Ok(());
    }
    // Modal and hysteresis studies keep their dedicated existing output
    // contracts. This owner does not invent an LLG sampling clock for them.
    if !matches!(
        problem.study,
        StudyIR::TimeEvolution { .. } | StudyIR::Relaxation { .. }
    ) {
        return Ok(());
    }
    let relaxation = matches!(problem.study, StudyIR::Relaxation { .. });
    let sampling = problem.study.sampling();
    let mut fields: Vec<FieldAutosaveIR> = Vec::new();
    for output in &sampling.outputs {
        let (name, period, policy) = match output {
            OutputIR::Field {
                name,
                every_seconds,
            }
            | OutputIR::FieldResolvedAuto {
                name,
                every_seconds,
                ..
            } => (name, Some(*every_seconds), None),
            OutputIR::FieldAuto {
                name,
                sample_period_policy,
            } => (name, None, Some(sample_period_policy.clone())),
            _ => continue,
        };
        if fields.iter().any(|field| &field.quantity == name) {
            continue;
        }
        // Relaxation has no physical clock, so a requested field is sampled on
        // accepted steps instead of its time cadence.
        fields.push(FieldAutosaveIR {
            kind: "field_autosave".into(),
            quantity: name.clone(),
            every_seconds: period.filter(|_| !relaxation),
            sample_period_policy: policy.filter(|_| !relaxation),
            every_steps: relaxation.then_some(RELAXATION_FIELD_EVERY_STEPS),
        });
    }
    let table = sampling.table_autosave.clone();
    if fields.is_empty() && table.is_none() {
        return Ok(());
    }
    let policy = StageAutosaveIR {
        kind: "stage_autosave".into(),
        target: "results".into(),
        layout: AutosaveLayoutIR::Separate,
        format,
        table,
        fields,
    };
    policy
        .validate_for_study(&problem.study)
        .map_err(|errors| errors.join("; "))?;
    problem.study.sampling_mut().stage_autosave = Some(policy);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_field_probe_requires_explicit_zero_horizon_and_no_periodic_writer() {
        let mut problem = ProblemIR::bootstrap_example();
        let sampling = problem.study.sampling_mut();
        sampling.outputs.clear();
        sampling.table_autosave = None;
        sampling.stage_autosave = None;
        let configure = |p: &mut ProblemIR, t| configure_project_autosave_policy(p, OutputDataFormatIR::Zarr, t);
        problem.problem_meta.runtime_metadata.insert(
            "static_field_probe".into(), serde_json::json!({"quantity": "H_eff"}),
        );
        assert!(configure(&mut problem, 1e-12).is_err());
        configure(&mut problem, 0.0).unwrap();
        assert!(problem.study.sampling().stage_autosave.is_none());
        for invalid in [serde_json::json!(null), serde_json::json!({"quantity": "B_demag"}),
            serde_json::json!({"quantity": "H_eff", "average": [1, 0, 0]})] {
            problem.problem_meta.runtime_metadata.insert("static_field_probe".into(), invalid);
            assert!(configure(&mut problem, 0.0).is_err());
            assert!(problem.validate().unwrap_err().iter().any(|e| e.contains("static_field_probe")));
        }
    }

    fn field_output(name: &str, every_seconds: f64) -> OutputIR {
        OutputIR::Field {
            name: name.into(),
            every_seconds,
        }
    }

    fn problem_with_outputs(outputs: Vec<OutputIR>, relaxation: bool) -> ProblemIR {
        let mut problem = ProblemIR::bootstrap_example();
        let sampling = problem.study.sampling_mut();
        sampling.outputs = outputs;
        sampling.table_autosave = None;
        sampling.stage_autosave = None;
        if relaxation {
            problem.study = StudyIR::Relaxation {
                algorithm: crate::RelaxationAlgorithmIR::LlgOverdamped,
                dynamics: None,
                stop: crate::RelaxStopIR {
                    torque_tolerance_apm: None,
                    energy_tolerance_j: None,
                    max_steps: Some(10),
                    max_relaxation_time_s: None,
                },
                sampling: problem.study.sampling().clone(),
                mechanics: None,
            };
        }
        problem
    }

    #[test]
    fn study_without_requested_output_gets_no_writer() {
        for relaxation in [false, true] {
            let mut problem = problem_with_outputs(vec![], relaxation);
            configure_project_autosave_policy(&mut problem, OutputDataFormatIR::Zarr, 2.5)
                .expect("a study may request no output");
            assert!(problem.study.sampling().stage_autosave.is_none());
            assert!(problem.study.sampling().outputs.is_empty());
        }
    }

    #[test]
    fn requested_relaxation_field_uses_step_cadence() {
        let mut problem = problem_with_outputs(vec![field_output("m", 1e-12)], true);
        configure_project_autosave_policy(&mut problem, OutputDataFormatIR::Hdf5, 4.0)
            .expect("a requested relaxation field is valid");
        let policy = problem.study.sampling().stage_autosave.as_ref().unwrap();
        assert_eq!(policy.format, AutosaveFormatIR::Hdf5);
        assert_eq!(policy.fields.len(), 1);
        assert_eq!(policy.fields[0].quantity, "m");
        assert_eq!(policy.fields[0].every_steps, Some(100));
        assert_eq!(policy.fields[0].every_seconds, None);
    }

    #[test]
    fn requested_time_evolution_field_keeps_its_cadence() {
        let outputs = vec![field_output("H_eff", 5e-12), field_output("H_eff", 5e-12)];
        let mut problem = problem_with_outputs(outputs, false);
        configure_project_autosave_policy(&mut problem, OutputDataFormatIR::Zarr, 2.5)
            .expect("a requested field is valid");
        let policy = problem.study.sampling().stage_autosave.as_ref().unwrap();
        assert_eq!(policy.target, "results");
        assert_eq!(policy.layout, AutosaveLayoutIR::Separate);
        assert_eq!(policy.format, AutosaveFormatIR::Zarr);
        assert_eq!(policy.fields.len(), 1);
        assert_eq!(policy.fields[0].quantity, "H_eff");
        assert_eq!(policy.fields[0].every_seconds, Some(5e-12));
        assert_eq!(policy.fields[0].every_steps, None);
    }
}
