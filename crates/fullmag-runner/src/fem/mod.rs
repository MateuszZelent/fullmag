//! FEM execution layer — relaxation, integrators, and engine dispatch.
//!
//! Module layout:
//! ```text
//! fem/
//! ├── mod.rs            — re-exports and module root
//! ├── engine.rs         — FemEngine enum, resolution helpers, availability
//! ├── relax/
//! │   ├── mod.rs        — execute_fem_relax() entry point
//! │   ├── algorithm.rs  — algorithm → execution-lane mapping
//! │   ├── llg_overdamped.rs — LLG overdamped config and provenance
//! │   └── stop.rs       — FEM stop criteria and convergence windows
//! └── integrators/
//!     ├── mod.rs        — integrator selection dispatch
//!     ├── fixed.rs      — Heun / RK4 fixed-step config
//!     └── adaptive.rs   — RK23 / RK45 adaptive-step config
//! ```
//!
//! Entry point for higher-level code: `fem::relax::execute_fem_relax(engine, plan, …)`.

pub(crate) mod eigen_anisotropy;
#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
pub(crate) mod iec_density;
mod eigen_bdmm;
pub(crate) mod eigen_capability;
pub(crate) mod eigen_certificate;
pub(crate) mod eigen_constants;
pub(crate) mod eigen_digest;
pub(crate) mod eigen_equilibrium;
pub(crate) mod antenna_equilibrium;
pub(crate) mod eigen_equilibrium_contract;
pub(crate) mod eigen_execution;
pub(crate) mod eigen_execution_resolution;
pub(crate) mod eigen_k_pool;
pub(crate) mod eigen_k_worker;
pub(crate) mod eigen_mass_metric;
pub(crate) mod eigen_normalization_metric;
pub(crate) mod eigen_math;
pub(crate) mod eigen_native_artifacts;
mod eigen_nonshared_domain;
pub(crate) mod eigen_native_result;
pub(crate) mod eigen_native_window;
pub(crate) mod eigen_operator;
pub(crate) mod eigen_output;
pub use eigen_output::{
    evaluate_exact_fourier_k_query, FourierKClusterSummary, FourierKQueryModeInput,
    evaluate_exact_fourier_k_query_with_projection, FourierKQueryProjection,
    fourier_projection_nodes_path, FourierKQueryResult, FourierKRankedCandidate,
    FOURIER_PROJECTION_NODE_RECORD_BYTES,
    FOURIER_PROJECTION_NODES_ENCODING, FOURIER_PROJECTION_NODES_PATH,
    FOURIER_PROJECTION_NODES_SCHEMA,
};
mod eigen_path;
pub(crate) mod eigen_physical_potential;
pub use eigen_physical_potential::reconstruct_element_demag_field_from_full_potential;
#[cfg(test)]
pub(crate) use eigen_path::{
    execute_fem_eigen_path, execute_fem_eigen_path_with_producer_identity,
};
pub(crate) use eigen_path::{
    execute_fem_eigen_path_with_producer_identity_and_parallel_policy,
    eigen_diagnostics_transport_metadata, validate_worker_spectrum_artifact,
};
#[cfg(test)]
pub(crate) use eigen_path::test_support;
pub(crate) mod eigen_policy;
pub(crate) mod eigen_progress;
pub(crate) mod single_k_checkpoint;
pub(crate) mod eigen_projection;
pub(crate) mod eigen_reduction;
mod eigen_reference_gate;
pub(crate) mod eigen_shared_domain;
pub(crate) mod eigen_shared_domain_geometry;
pub(crate) mod eigen_solve;
pub(crate) mod eigen_sweep;
#[cfg(test)]
mod eigen_tests;
#[cfg(test)]
pub(crate) fn real_bounded_k0_problem(
    requested_device: &str,
    runtime_override: Option<serde_json::Value>,
) -> fullmag_ir::ProblemIR {
    eigen_tests::real_bounded_k0_problem(requested_device, runtime_override)
}
pub(crate) mod eigen_types;
pub mod engine;
pub(crate) mod magnon_polaron;
pub(crate) mod marker_policy;
pub(crate) mod equilibrium_identity;
pub(crate) mod execution_receipt;
pub mod integrators;
pub mod relax;
