use super::*;
use crate::solver_diagnostics::SolverTraceWriter;
use std::fs;

fn row(step: u64) -> StepStats {
    StepStats {
        step,
        time: step as f64 * 1e-12,
        dt: 1e-12,
        ..Default::default()
    }
}

#[test]
fn read_only_the_committed_solver_prefix_before_and_after_publication() {
    let output = tempfile::tempdir().unwrap();
    let control = output.path().join("control");
    fs::create_dir(&control).unwrap();
    let mut trace = SolverTraceWriter::for_script(output.path(), &control).unwrap();
    let empty = trace.checkpoint().unwrap();
    trace.append(&row(1)).unwrap();
    trace.append(&row(2)).unwrap();
    let prefix = trace.checkpoint().unwrap();
    trace.append(&row(3)).unwrap();
    let pending = trace.finish().unwrap().unwrap();
    let check = |prefix: &TracePrefix| {
        prefix.verify(&control).unwrap();
        let mut steps = Vec::new();
        prefix
            .read(&control, |s| {
                steps.push(s.step);
                Ok(())
            })
            .unwrap();
        steps
    };
    assert!(check(&empty).is_empty());
    assert_eq!(check(&prefix), [1, 2]);
    pending.publish(output.path()).unwrap();
    assert_eq!(check(&prefix), [1, 2]);
    let path = output
        .path()
        .join(crate::artifacts::SOLVER_DIAGNOSTIC_TRACE_ARTIFACT);
    let mut bytes = fs::read(&path).unwrap();
    bytes.truncate(prefix.bytes as usize);
    bytes.extend_from_slice(b",{\"step\":");
    fs::write(&path, &bytes).unwrap();
    assert_eq!(check(&prefix), [1, 2]);
    let pos = bytes.windows(8).position(|w| w == b"\"step\":1").unwrap();
    bytes[pos + 7] = b'9';
    fs::write(&path, &bytes).unwrap();
    assert!(prefix.verify(&control).is_err());
    assert!(prefix.read(&control, |_| Ok(())).is_err());
    fs::write(&path, &bytes[..10]).unwrap();
    assert!(prefix.verify(&control).is_err());
    assert!(prefix.read(&control, |_| Ok(())).is_err());
}

#[test]
fn replay_zarr_frames_across_chunks_ignore_tail_and_reject_corruption() {
    let output = tempfile::tempdir().unwrap();
    let control = output.path().join("control");
    let field = output.path().join("artifacts/fields/m");
    fs::create_dir(&control).unwrap();
    fs::create_dir_all(&field).unwrap();
    fs::write(
        field.join(".zarray"),
        r#"{"dtype":"<f8","order":"C","compressor":null,"shape":[4,6],"chunks":[2,6]}"#,
    )
    .unwrap();
    let mut index = FrameWriter::new(&control, &field).unwrap();
    let values = [1., 2., 3., 4., 5., 6.];
    for step in [0, 2, 4] {
        let stats = row(step);
        index.append(step, stats.time, stats.dt, &values).unwrap();
    }
    let prefix = index.checkpoint().unwrap();
    index.append(5, 5e-12, 1e-12, &values).unwrap();
    drop(index);
    let bytes = values
        .iter()
        .flat_map(|x| x.to_le_bytes())
        .collect::<Vec<_>>();
    fs::write(field.join("0.0"), bytes.repeat(2)).unwrap();
    // Only the first row in this partially updated chunk belongs to the prefix.
    fs::write(field.join("1.0"), [&bytes[..], &[42u8; 48]].concat()).unwrap();
    let replay = || -> Result<Vec<Vec<f64>>, String> {
        let mut reader = FrameReader::new(&control, &prefix, 2)?;
        let mut frames = Vec::new();
        for step in 0..=4 {
            let frame = reader.at(step, row(step).time)?;
            assert_eq!(frame.is_some(), step % 2 == 0);
            if let Some(frame) = frame {
                frames.push(frame.values);
            }
        }
        reader.finish()?;
        Ok(frames)
    };
    for values in replay().unwrap() {
        assert_eq!(values, [1., 3., 5., 2., 4., 6.]);
    }
    FrameReader::new(&control, &prefix, 2)
        .unwrap()
        .verify()
        .unwrap();
    fs::write(field.join("0.0"), vec![0u8; 96]).unwrap();
    let error = message("missing or changed magnetization frames");
    let reader = FrameReader::new(&control, &prefix, 2).unwrap();
    assert_eq!(reader.verify().unwrap_err(), error);
    assert_eq!(replay().unwrap_err(), error);
    assert!(FrameReader::new(&control, &prefix, 3).is_err());
}

#[test]
fn a_vortex_tracker_is_refused_before_the_first_stage() {
    let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
    problem.study.sampling_mut().outputs.clear();
    check_outputs(&problem, &[]).unwrap();
    problem
        .problem_meta
        .runtime_metadata
        .insert("vortex_diagnostics".into(), serde_json::json!({}));
    let error = check_outputs(&problem, &[]).unwrap_err().message;
    assert!(error.contains("vortex"), "{error}");
}
