// FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

//! Shared process and API implementation for the Fullmag API executables.

include!("main.rs");

#[cfg(not(test))]
#[path = "accepted_fem_preparer.rs"]
mod accepted_fem_preparer;
#[cfg(not(test))]
#[path = "accepted_fem_preparation_supervisor.rs"]
mod accepted_fem_preparation_supervisor;
#[path = "accepted_study_supervisor.rs"]
mod accepted_study_supervisor;
#[doc(hidden)]
pub use accepted_study_supervisor::released_native_failure_matches_catalog;

/// Public MicroLab pool & Study DAG orchestration API surface (used by integration tests and downstream tooling).
pub mod microlab {
    pub use crate::error::{ApiDiagnostic, ApiError};
    pub use crate::router_v2::handlers::platform::microlab::{
        pools,
        queue::{self, Partition},
        study_dag_orchestrator,
        BoxFuture,
    };
}

/// Public ParametricCube FMPC01 codec & thin v2 analysis route surface (used by integration tests).
pub mod parametric_cube {
    pub use crate::router_v2::handlers::analysis::parametric_cube::{
        decode_parametric_cube_fmpc01, encode_parametric_cube_fmpc01, router_for_cube_root,
        router_for_cube_store, validate_parametric_dataset_id, DecodedFmpc01Column,
        DecodedFmpc01Cube, Fmpc01AxisMetadata, Fmpc01ColumnData, Fmpc01ColumnDescriptor,
        Fmpc01ColumnMetadata, Fmpc01Dtype, Fmpc01Header, Fmpc01Metadata, Fmpc01RankScope,
        ModeFieldOmittedByRetentionError, ModeFieldView, ParametricCubeAxisSummary,
        ParametricCubeCaseExecutionSummary, ParametricCubeManifestResponse,
        ParametricCubeModeFieldConflictError, ParametricCubeNominalMeshSummary,
        ParametricCubeStore, ParametricModeFieldKind, ParametricModeFieldQuery,
        StaleEigenModeMeshError, FMPC01_COLUMN_DESCRIPTOR_BYTES, FMPC01_FLAG_HAS_K_AXIS,
        FMPC01_FLAG_HAS_PLAQUETTE_HOLONOMY, FMPC01_FLAG_HAS_SWITCHING_BOUNDARIES,
        FMPC01_FLAG_HAS_TRACKING, FMPC01_FLAG_IS_PARTIAL, FMPC01_HEADER_BYTES,
        FMPC01_KNOWN_FLAGS_MASK, FMPC01_MAGIC, FMPC01_SEMANTIC_AXIS_VALUES,
        FMPC01_SEMANTIC_BLS_INTENSITY, FMPC01_SEMANTIC_BRANCH_ID, FMPC01_SEMANTIC_ELLIPTICITY,
        FMPC01_SEMANTIC_ETA_FMR, FMPC01_SEMANTIC_E_TOTAL_J, FMPC01_SEMANTIC_FIELD_RETAINED_MASK,
        FMPC01_SEMANTIC_FREQ_HZ, FMPC01_SEMANTIC_IPR, FMPC01_SEMANTIC_K_PATH_S,
        FMPC01_SEMANTIC_K_VEC, FMPC01_SEMANTIC_LINEWIDTH_HZ, FMPC01_SEMANTIC_MAX_TORQUE_A_PER_M,
        FMPC01_SEMANTIC_M_AVG, FMPC01_SEMANTIC_OVERLAP_PREV_AXIS0,
        FMPC01_SEMANTIC_OVERLAP_PREV_K, FMPC01_SEMANTIC_V_GROUP_M_PER_S, FMPC01_VERSION,
        PARAMETRIC_CUBE_MANIFEST_SCHEMA_V1,
    };
}
#[path = "accepted_worker_execution_receipt.rs"]
mod accepted_worker_execution_receipt;
#[path = "accepted_profile_admission.rs"]
mod accepted_profile_admission;
#[path = "owned_worker_process.rs"]
mod owned_worker_process;
mod scheduler_idle_backoff;
mod scheduler_owner_control;
mod worker_startup_gate;

#[path = "accepted_worker_main.rs"]
mod accepted_worker_main;
#[cfg(not(test))]
#[path = "accepted_fem_preparer_main.rs"]
mod accepted_fem_preparer_main;
#[cfg(not(test))]
#[path = "accepted_fem_preparation_supervisor_main.rs"]
mod accepted_fem_preparation_supervisor_main;
#[cfg(not(test))]
#[path = "accepted_fem_preparation_scheduler_main.rs"]
mod accepted_fem_preparation_scheduler_main;
#[path = "accepted_supervisor_main.rs"]
mod accepted_supervisor_main;
#[path = "accepted_scheduler_main.rs"]
mod accepted_scheduler_main;
#[cfg(not(test))]
#[path = "runtime_service_main.rs"]
mod runtime_service_main;
#[path = "resource_pool_main.rs"]
mod resource_pool_main;
#[cfg(not(test))]
#[path = "preparation_resource_pool_main.rs"]
mod preparation_resource_pool_main;
#[cfg(not(test))]
#[path = "preparation_retry_main.rs"]
mod preparation_retry_main;

/// Run the API server executable.
pub fn run_api() {
    if std::env::args().nth(1).as_deref() == Some(live_prepared_fields::WORKER_ARGUMENT) {
        if let Err(error) = live_prepared_fields::run_worker() {
            eprintln!("Prepared field worker failed: {error:#}");
            std::process::exit(1);
        }
        return;
    }
    run_api_server()
}

/// Print the OpenAPI document using the dedicated code-generation executable.
pub fn print_openapi_v2() {
    fullmag_build_info::print_startup_stamp();
    println!(
        "{}",
        serde_json::to_string_pretty(&openapi_v2::openapi_json())
            .expect("OpenAPI v2 document should serialize to JSON")
    );
}

/// Run the accepted worker command-line process.
pub fn run_accepted_worker() {
    accepted_worker_main::main();
}

/// Run the accepted FEM preparer command-line process.
#[cfg(not(test))]
pub fn run_accepted_fem_preparer() {
    accepted_fem_preparer_main::main();
}

/// Run the accepted FEM preparation supervisor command-line process.
#[cfg(not(test))]
pub fn run_accepted_fem_preparation_supervisor() {
    accepted_fem_preparation_supervisor_main::main();
}

/// Run the accepted FEM preparation scheduler command-line process.
#[cfg(not(test))]
pub fn run_accepted_fem_preparation_scheduler() {
    accepted_fem_preparation_scheduler_main::main();
}

/// Run the accepted worker supervisor command-line process.
pub fn run_accepted_supervisor() {
    accepted_supervisor_main::main();
}

/// Run the accepted task scheduler command-line process.
pub fn run_accepted_scheduler() {
    accepted_scheduler_main::main();
}

/// Run the native runtime service command-line process.
#[cfg(not(test))]
pub fn run_runtime_service() {
    runtime_service_main::main();
}

/// Run the compute resource pool command-line process.
pub fn run_resource_pool() {
    resource_pool_main::main();
}

/// Run the preparation resource pool command-line process.
#[cfg(not(test))]
pub fn run_preparation_resource_pool() {
    preparation_resource_pool_main::main();
}

/// Run the preparation retry command-line process.
#[cfg(not(test))]
pub fn run_preparation_retry() {
    preparation_retry_main::main();
}
