//! Admission requirements must never disappear during ordinary planning.
use fullmag_ir::{
    GpuAllocationModeIR, GpuSelectionPolicyIR, GpuSelectorIR, ProblemIR,
};
use fullmag_plan::plan;
use serde_json::json;

#[test]
fn planner_preserves_single_gpu_uuid_selection_and_policy_in_provenance() {
    let mut problem = ProblemIR::bootstrap_example();
    problem.problem_meta.runtime_metadata.insert(
        "compute_resources".into(),
        json!({
            "schema_version": "compute_resources.v1",
            "gpu": {
                "selector": "required",
                "device_uuids": ["GPU-00000000-0000-4000-8000-000000000001"],
                "devices_per_task": 1,
                "vram_per_device_bytes": 4294967296_u64,
                "selection_policy": "most_free_vram",
                "allocation_mode": "session_reserved"
            }
        }),
    );
    let execution_plan = plan(&problem).expect("single-GPU typed selection must be planned");
    let gpu = execution_plan
        .provenance
        .gpu_selection
        .expect("GPU selection intent must survive into plan provenance");
    assert_eq!(gpu.requested_selector, GpuSelectorIR::Required);
    assert_eq!(
        gpu.requested_device_uuids,
        vec!["GPU-00000000-0000-4000-8000-000000000001"]
    );
    assert_eq!(gpu.selection_policy, GpuSelectionPolicyIR::MostFreeVram);
    assert_eq!(gpu.allocation_mode, GpuAllocationModeIR::SessionReserved);
    assert_eq!(gpu.min_vram_bytes, Some(4294967296));
}

#[test]
fn planner_rejects_unimplemented_memory_reservation_instead_of_ignoring_it() {
    let mut problem = ProblemIR::bootstrap_example();
    problem.problem_meta.runtime_metadata.insert(
        "compute_resources".into(),
        json!({
            "schema_version": "compute_resources.v1",
            "ram": {"reservation_bytes": 4294967296_u64}
        }),
    );
    let error = plan(&problem).unwrap_err();
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("compute_resources_requires_allocation")));
}

#[test]
fn conflicting_cpu_intent_fails_before_a_solver_plan_is_created() {
    let mut problem = ProblemIR::bootstrap_example();
    problem
        .problem_meta
        .runtime_metadata
        .insert("runtime_selection".into(), json!({"cpu_threads":8}));
    problem.problem_meta.runtime_metadata.insert(
        "compute_resources".into(),
        json!({
            "schema_version":"compute_resources.v1", "cpu":{"threads":4}
        }),
    );
    let error = plan(&problem).unwrap_err();
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("execution_intent_conflict")));
}

#[test]
fn gpu_resources_contradicting_cpu_runtime_selection_fail_closed() {
    let mut problem = ProblemIR::bootstrap_example();
    problem
        .problem_meta
        .runtime_metadata
        .insert("runtime_selection".into(), json!({"device": "cpu"}));
    problem.problem_meta.runtime_metadata.insert(
        "compute_resources".into(),
        json!({
            "schema_version": "compute_resources.v1",
            "gpu": {"selector": "any_compatible", "device_uuids": [], "devices_per_task": 1}
        }),
    );
    let error = plan(&problem).unwrap_err();
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("execution_intent_conflict")));
}

#[test]
fn distributed_contract_does_not_grant_a_distributed_capability() {
    let mut problem = ProblemIR::bootstrap_example();
    problem.problem_meta.runtime_metadata.insert("compute_resources".into(), json!({
        "schema_version":"compute_resources.v1",
        "parallelism":{"kind":"distributed","ranks":2,"threads_per_rank":4,"ranks_per_node":2,"gpus_per_rank":0}
    }));
    let error = plan(&problem).unwrap_err();
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("unsupported_parallelism")));
}
