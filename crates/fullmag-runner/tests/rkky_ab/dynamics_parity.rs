//! Short fixed-step LLG parity with and without interlayer exchange.
use fullmag_ir::*;
use fullmag_runner::{run_problem, RunStatus};
use serde_json::{json, Value};

// Exactly representable endpoints keep the probe focused on the IEC torque.
const DT: f64 = 1.0 / (1_u64 << 47) as f64;
const STEPS: u64 = 12;
const J1: f64 = -0.5e-3;
const J2: f64 = -0.1e-3;
const PARITY_TOL: f64 = 1e-8;

struct Sample {
    m: Vec<[f64; 3]>,
    energy: f64,
}

fn run(
    make: fn(f64, f64, f64, bool) -> ProblemIR,
    fem: bool,
    device: &str,
    coupled: bool,
) -> Sample {
    let mut p = make(1e-9, 2e-9, 2e-9, true);
    for (magnet, value) in p.magnets.iter_mut().zip([[1., 0., 0.], [0.6, 0.8, 0.]]) {
        magnet.initial_magnetization = Some(InitialMagnetizationIR::Uniform { value });
    }
    let CouplingParametersIR::InterlayerExchange { j1, j2, .. } = &mut p.couplings[0].parameters
    else {
        panic!("expected constant interlayer exchange");
    };
    *j1 = if coupled { J1 } else { 0. };
    *j2 = Some(if coupled { J2 } else { 0. });
    p.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(),
        json!({
            "device": device, "device_index": if device == "cuda" { Some(0) } else { None },
        }),
    );
    let duration = DT * STEPS as f64;
    p.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "rk4".into(),
            fixed_timestep: Some(DT),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Field {
                name: "m".into(),
                every_seconds: duration,
            }],
        },
        mechanics: None,
    };
    let plan = fullmag_plan::plan(&p).expect("plan fixed-step IEC dynamics");
    assert_eq!(
        plan.common.resolved_backend,
        if fem {
            BackendTarget::Fem
        } else {
            BackendTarget::Fdm
        }
    );
    let (a, b) = match &plan.backend_plan {
        BackendPlanIR::Fem(f) if fem => {
            let couplings = &f.mtj_interfaces.as_ref().unwrap().interlayer_couplings;
            let [c] = couplings.as_slice() else {
                panic!("expected one FEM IEC");
            };
            (c.j1_j_per_m2, c.j2_j_per_m2)
        }
        BackendPlanIR::FdmMultilayer(f) if !fem => {
            let [c] = f.interlayer_couplings.as_slice() else {
                panic!("expected one FDM IEC");
            };
            (c.j1_j_per_m2, c.j2_j_per_m2)
        }
        other => panic!("unexpected plan: {other:?}"),
    };
    assert_eq!(a, if coupled { J1 } else { 0. });
    assert_eq!(b, if coupled { J2 } else { 0. });

    let dir = tempfile::tempdir().expect("create isolated dynamics directory");
    let result = run_problem(&p, duration, dir.path()).expect("fixed-step IEC dynamics");
    assert_eq!(result.status, RunStatus::Completed);
    let meta: Value = serde_json::from_slice(
        &std::fs::read(dir.path().join("metadata.json")).expect("read dynamics metadata"),
    )
    .expect("parse dynamics metadata");
    let prov = &meta["execution_provenance"];
    let engine = match (fem, device) {
        (true, "cpu") => "fem_cpu_native",
        (true, _) => "fem_native_gpu",
        (false, "cpu") => "cpu_reference_multilayer",
        (false, _) => "cuda_native_multilayer_convolution",
    };
    assert_eq!(prov["execution_engine"], engine, "{prov}");
    assert_eq!(prov["precision"], "double");
    assert!(
        prov.get("resolved_fallback").is_none_or(|v| v.is_null()),
        "{prov}"
    );
    assert_ne!(prov["lossy_fallback_used"], true);
    if device != "cpu" {
        let receipt = if fem {
            "fem_gpu_execution_receipt"
        } else {
            "fdm_multilayer_transfer_telemetry"
        };
        assert!(prov[receipt].is_object(), "missing {receipt}: {prov}");
    }
    let accepted: Vec<_> = result.steps.iter().filter(|s| s.step > 0).collect();
    assert_eq!(accepted.len() as u64, STEPS);
    for (i, step) in accepted.iter().enumerate() {
        assert!(step.kind.is_physical_observation());
        assert_eq!(step.step, i as u64 + 1);
        assert!((step.time - step.step as f64 * DT).abs() < DT * 1e-6);
        assert!(step.e_total.is_finite());
    }
    // Multilayer FDM's scalar observations do not expose an RHS counter.
    // The torque sign and the off/on response below verify actual evolution.
    if fem {
        assert!(
            accepted.iter().any(|s| s.rhs_evals > 0),
            "no FEM LLG RHS evaluations"
        );
    }
    assert_eq!(result.final_magnetization.len(), if fem { 36 } else { 2 });
    assert!(result
        .final_magnetization
        .iter()
        .flatten()
        .all(|v| v.is_finite()));
    Sample {
        m: result.final_magnetization,
        energy: accepted.last().unwrap().e_total,
    }
}

fn norm(v: [f64; 3]) -> f64 {
    v.iter().map(|x| x * x).sum::<f64>().sqrt()
}

pub(super) fn qualify(make: fn(f64, f64, f64, bool) -> ProblemIR, fem: bool) {
    // Complete CPU work before initializing the GPU native runtime.
    let cpu_off = run(make, fem, "cpu", false);
    let cpu_on = run(make, fem, "cpu", true);
    let gpu_device = if fem { "gpu" } else { "cuda" };
    let gpu_off = run(make, fem, gpu_device, false);
    let gpu_on = run(make, fem, gpu_device, true);
    let initial = [[1., 0., 0.], [0.6, 0.8, 0.]];
    let half = cpu_on.m.len() / 2;
    let mut max_parity: f64 = 0.;
    let mut max_response_parity: f64 = 0.;
    let mut peak_response: f64 = 0.;
    let mut signed_z = [0.; 2];
    let mut off_drift: f64 = 0.;
    for i in 0..cpu_on.m.len() {
        let layer = usize::from(i >= half);
        let response = std::array::from_fn::<_, 3, _>(|k| cpu_on.m[i][k] - cpu_off.m[i][k]);
        let gpu_response = std::array::from_fn::<_, 3, _>(|k| gpu_on.m[i][k] - gpu_off.m[i][k]);
        for k in 0..3 {
            max_parity = max_parity
                .max((cpu_on.m[i][k] - gpu_on.m[i][k]).abs())
                .max((cpu_off.m[i][k] - gpu_off.m[i][k]).abs());
            max_response_parity = max_response_parity.max((response[k] - gpu_response[k]).abs());
        }
        peak_response = peak_response.max(norm(response));
        signed_z[layer] += response[2] / half as f64;
        off_drift = off_drift
            .max(norm(std::array::from_fn(|k| {
                cpu_off.m[i][k] - initial[layer][k]
            })))
            .max(norm(std::array::from_fn(|k| {
                gpu_off.m[i][k] - initial[layer][k]
            })));
        for sample in [&cpu_on, &cpu_off, &gpu_on, &gpu_off] {
            assert!((norm(sample.m[i]) - 1.).abs() < 1e-8, "unit constraint");
        }
    }
    let energy_diff = (cpu_on.energy - gpu_on.energy).abs();
    let energy_scale = cpu_on.energy.abs().max(gpu_on.energy.abs()).max(1e-24);
    println!(
        "RKKY LLG {}",
        json!({
            "backend": if fem { "fem" } else { "fdm" }, "dt_s": DT, "steps": STEPS,
            "max_vector_diff": max_parity, "max_response_diff": max_response_parity,
            "peak_iec_response": peak_response, "layer_delta_z": signed_z,
            "uncoupled_drift": off_drift, "energy_diff_J": energy_diff,
            "cpu_energy_J": cpu_on.energy, "gpu_energy_J": gpu_on.energy,
        })
    );
    assert!(
        off_drift < 1e-7,
        "uncoupled uniform state drift {off_drift:e}"
    );
    assert!(
        peak_response > 1e-4 && signed_z[0] > 1e-4 && signed_z[1] < -1e-4,
        "missing or wrong-sign IEC precession: peak={peak_response:e} z={signed_z:?}"
    );
    assert!(max_parity <= PARITY_TOL, "vector parity {max_parity:e}");
    assert!(
        max_response_parity <= PARITY_TOL,
        "IEC response parity {max_response_parity:e}"
    );
    assert!(
        energy_diff <= PARITY_TOL * energy_scale,
        "energy parity {energy_diff:e} J"
    );
}
