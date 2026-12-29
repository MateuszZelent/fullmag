//! Managed, opt-in RK45 qualification of the production FDM CPU and CUDA paths.
use super::{build_snapshot_problem_and_state, tests::make_test_plan};
use fullmag_ir::{
    AdaptiveTimeStepIR, AdaptiveToleranceModeIR, ExecutionPrecision, GridDimensions,
    IntegratorChoice,
};
use serde_json::{json, Value};
use std::path::PathBuf;

const GAMMA: f64 = 2.211e5;
const FIELD: f64 = 8.0e5;
const ALPHA: f64 = 0.1;

fn end_time() -> f64 {
    1.6 / (GAMMA * FIELD / (1.0 + ALPHA * ALPHA))
}

fn plan(precision: ExecutionPrecision, adaptive: bool, dt: f64) -> fullmag_ir::FdmPlanIR {
    let mut plan = make_test_plan();
    plan.grid = GridDimensions { cells: [1, 1, 1] };
    plan.cell_size = [2e-9; 3];
    plan.region_mask = vec![0];
    plan.initial_magnetization = vec![[1.0, 0.0, 0.0]];
    plan.material.damping = ALPHA;
    plan.material.saturation_magnetisation = 8e5;
    plan.gyromagnetic_ratio = GAMMA;
    plan.precision = precision;
    plan.precision_policy = fullmag_ir::FdmPrecisionPolicyIR::resolve(precision);
    plan.integrator = Some(IntegratorChoice::Rk45);
    plan.enable_exchange = true;
    plan.enable_demag = false;
    plan.external_field = Some([0.0, 0.0, FIELD]);
    plan.fixed_timestep = if adaptive { None } else { Some(dt) };
    plan.adaptive_timestep = adaptive.then_some(AdaptiveTimeStepIR {
        tolerance_mode: AdaptiveToleranceModeIR::MaxError,
        atol: if precision == ExecutionPrecision::Single {
            2e-6
        } else {
            1e-10
        },
        rtol: 0.0,
        dt_initial: Some(dt),
        dt_min: 1e-26,
        dt_max: Some(dt),
        safety: 0.9,
        growth_limit: 2.0,
        shrink_limit: 0.2,
        max_spin_rotation: None,
        norm_tolerance: None,
    });
    plan
}

fn cpu_run(adaptive: bool, n: usize) -> Value {
    let dt = end_time() / n as f64;
    let (problem, mut state) =
        build_snapshot_problem_and_state(&plan(ExecutionPrecision::Double, adaptive, dt))
            .expect("build production FDM CPU problem");
    let mut workspace = problem.create_workspace();
    let mut buffers = problem.create_integrator_buffers();
    let mut steps = 0;
    let mut rejected = 0u64;
    let mut proposal = dt;
    while end_time() - state.time_seconds > end_time() * 1e-13 {
        let requested = proposal.min(end_time() - state.time_seconds);
        let report = problem
            .step_with_buffers(&mut state, requested, &mut workspace, &mut buffers)
            .expect("production FDM CPU RK45 step");
        assert!(report.dt_used > 0.0 && report.time_seconds > 0.0);
        rejected += u64::from(buffers.adaptive_rejected_attempts());
        proposal = if adaptive {
            report.suggested_next_dt.unwrap_or(dt)
        } else {
            dt
        };
        steps += 1;
        assert!(steps < 100_000, "RK45 CPU step budget exceeded");
    }
    let energy = problem
        .observe(&state)
        .expect("FDM CPU endpoint energy")
        .external_energy_joules;
    json!({"dt_s": dt, "time_s": state.time_seconds, "accepted_steps": steps,
           "rejected_attempts": rejected, "m": state.magnetization()[0], "external_energy_j": energy})
}

#[cfg(feature = "cuda")]
fn cuda_run(precision: ExecutionPrecision, adaptive: bool, n: usize) -> (Value, Value) {
    use crate::fdm::gpu::cuda::native::NativeFdmBackend;
    let dt = end_time() / n as f64;
    let mut backend = NativeFdmBackend::create(&plan(precision, adaptive, dt))
        .expect("create strict production FDM CUDA backend");
    let mut time = 0.0;
    let mut steps = 0u64;
    let mut rejected = 0u64;
    let mut proposal = dt;
    let mut energy = 0.0;
    while end_time() - time > end_time() * 1e-13 {
        let stats = backend
            .step(proposal.min(end_time() - time))
            .expect("FDM CUDA RK45 step");
        assert!(stats.dt > 0.0 && stats.time > time);
        time = stats.time;
        rejected += u64::from(stats.rejected_attempts);
        energy = stats.e_ext;
        proposal = if adaptive {
            stats.dt_suggested.unwrap_or(dt)
        } else {
            dt
        };
        steps += 1;
        assert!(steps < 100_000, "RK45 CUDA step budget exceeded");
    }
    let m = backend.copy_m(1).expect("FDM CUDA endpoint magnetization")[0];
    let receipt = backend
        .execution_receipt("gpu", fullmag_ir::ExecutionMode::Strict)
        .expect("native FDM CUDA execution receipt");
    assert!(
        receipt.accounting_valid
            && receipt.requested == "gpu"
            && receipt.resolved == "device_resident"
            && receipt.executed == "cuda_fdm"
            && receipt.fallback_count == 0
            && receipt.required_operator_mask != 0
            && receipt.resolved_device_operator_mask == receipt.required_operator_mask
            && receipt.executed_device_operator_mask == receipt.required_operator_mask
            && receipt.resolved_host_operator_mask == 0
            && receipt.resolved_unknown_operator_mask == 0
            && receipt.executed_host_operator_mask == 0
            && receipt.executed_unknown_operator_mask == 0,
        "FDM CUDA qualification requires complete device execution"
    );
    let ordinal = receipt
        .device
        .split(':')
        .nth(1)
        .expect("CUDA ordinal")
        .parse::<u32>()
        .expect("numeric CUDA ordinal");
    let transfers = &receipt.transfer_counts;
    let normalized = json!({
        "requested": "strict_device", "resolved": receipt.resolved, "executed": receipt.executed,
        "device_ordinal": ordinal, "precision": if precision == ExecutionPrecision::Single { "fp32" } else { "fp64" },
        "integrator": "rk45", "required_operator_mask": receipt.required_operator_mask,
        "resolved_device_operator_mask": receipt.resolved_device_operator_mask,
        "resolved_host_operator_mask": receipt.resolved_host_operator_mask,
        "resolved_unknown_operator_mask": receipt.resolved_unknown_operator_mask,
        "executed_device_operator_mask": receipt.executed_device_operator_mask,
        "executed_host_operator_mask": receipt.executed_host_operator_mask,
        "executed_unknown_operator_mask": receipt.executed_unknown_operator_mask,
        "fallback_count": receipt.fallback_count,
        "hot_loop_full_vector_h2d_bytes": transfers.hot_loop_full_vector_h2d_bytes,
        "hot_loop_full_vector_d2h_bytes": transfers.hot_loop_full_vector_d2h_bytes,
        "hot_loop_host_compute_count": transfers.hot_loop_host_compute_count,
        "accounting_valid": receipt.accounting_valid
    });
    (
        json!({"dt_s": dt, "time_s": time, "accepted_steps": steps,
            "rejected_attempts": rejected, "m": m, "external_energy_j": energy}),
        normalized,
    )
}

fn output(device: &str, precision: &str, adaptive: bool, runs: Vec<Value>, receipt: Value) {
    let policy = if adaptive { "adaptive" } else { "fixed" };
    let root = PathBuf::from(
        std::env::var_os("FULLMAG_LLG_RK45_EVIDENCE_DIR")
            .expect("set FULLMAG_LLG_RK45_EVIDENCE_DIR to the managed evidence directory"),
    );
    std::fs::create_dir_all(&root).expect("create RK45 evidence directory");
    let build = fullmag_build_info::identity();
    assert_eq!(
        build.source_snapshot_sha256,
        std::env::var("FULLMAG_SOURCE_SNAPSHOT_SHA256").unwrap()
    );
    assert_eq!(
        build.worktree_state,
        std::env::var("FULLMAG_SOURCE_WORKTREE_STATE").unwrap()
    );
    let configuration = env!("FULLMAG_RK45_MEASURED_CONFIGURATION");
    assert_eq!(configuration.len(), 64);
    assert_eq!(
        configuration,
        std::env::var("FULLMAG_LLG_RK45_CONFIGURATION_SHA256").unwrap()
    );
    let document = json!({"schema_version": "fullmag.llg_rk45_native_measurement.v1",
        "source_identity": {
            "source_snapshot_sha256": build.source_snapshot_sha256,
            "runtime_source_inputs_sha256": std::env::var("FULLMAG_LLG_RK45_INPUTS_SHA256").unwrap(),
            "worktree_state": build.worktree_state,
            "build_configuration_sha256": configuration,
        },
        "backend": "fdm", "device": device, "precision": precision, "integrator": "rk45",
        "timestep_policy": policy, "fixture": "macrospin_constant_field",
        "runs": runs, "gpu_receipt": receipt});
    let path = root.join(format!("fdm-{device}-{precision}-{policy}.json"));
    std::fs::write(&path, serde_json::to_vec_pretty(&document).unwrap())
        .expect("write RK45 measurement");
    println!("RK45 native measurement {}", path.display());
}

#[test]
#[ignore = "requires managed qualification evidence directory"]
fn llg_rk45_qualification_cpu() {
    output(
        "cpu",
        "fp64",
        false,
        [4, 8, 16].into_iter().map(|n| cpu_run(false, n)).collect(),
        Value::Null,
    );
    output("cpu", "fp64", true, vec![cpu_run(true, 2)], Value::Null);
}

#[cfg(feature = "cuda")]
#[test]
#[ignore = "requires managed CUDA execution and evidence directory"]
fn llg_rk45_qualification_cuda() {
    for (precision, name) in [
        (ExecutionPrecision::Double, "fp64"),
        (ExecutionPrecision::Single, "fp32"),
    ] {
        for adaptive in [false, true] {
            let resolutions: &[usize] = if adaptive {
                &[2]
            } else if precision == ExecutionPrecision::Single {
                &[1, 2, 4]
            } else {
                &[4, 8, 16]
            };
            let mut runs = Vec::new();
            let mut receipt = Value::Null;
            for &n in resolutions {
                let (run, proof) = cuda_run(precision, adaptive, n);
                runs.push(run);
                receipt = proof;
            }
            output("cuda", name, adaptive, runs, receipt);
        }
    }
}
