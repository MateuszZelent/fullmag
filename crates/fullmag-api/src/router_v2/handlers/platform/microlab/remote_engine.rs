//! Compute locally from a committed scene or on a temporary MicroLab allocation.
//! A completed stage requires a real solver receipt and locally verified files.

mod execution;
mod mpi_policy;
mod mpi_study;
mod mpi_study_artifacts;

pub(super) fn study_enabled() -> bool {
    mpi_study::available()
}
use mpi_policy::{CpuMpiAllocation, CpuMpiDefaults};
mod reservation;
mod shared;
mod study;

pub(crate) trait EngineHost: Clone + Send + Sync + 'static {
    fn engine_app(&self) -> Option<&crate::AppState>;
}
impl EngineHost for std::sync::Arc<crate::AppState> {
    fn engine_app(&self) -> Option<&crate::AppState> {
        Some(self)
    }
}

async fn live_session_name(host: Option<&crate::AppState>, session: Option<&str>) -> Option<String> {
    let live = host?.get_live_session(session?)?;
    let state = live.current_live_state.read().await;
    state.as_ref().map(|snapshot| snapshot.session.problem_name.clone())
}
#[cfg(test)]
impl EngineHost for () {
    fn engine_app(&self) -> Option<&crate::AppState> {
        None
    }
}

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    extract::{DefaultBodyLimit, Extension, Path as AxumPath},
    http::{header, HeaderMap, StatusCode},
    routing::{get, post, put, MethodRouter},
    Json,
};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use uuid::Uuid;

use super::{
    no_store,
    pools::{
        meets_pcss_resource_minimum, resolve_staged_files, sanitize_worker_label, sha256_hex,
        write_confined_output_atomic, write_result_atomic, FailurePolicy, PoolControlDriver,
        PoolFsPolicy, PoolInputFile, PoolOutputFile, PoolTimingConfig, RequestedDevice,
        ReqwestPoolControlDriver, ResolvedStagedFile, ShardExecError, WorkerGrant,
        MAX_SCRIPT_BYTES, MIN_PCSS_CPUS, MIN_PCSS_MEMORY_GB,
    },
    queue::Partition,
    session_handle, unix_time_ms, workspace, MicroLabSessions,
};
use crate::{error::ApiError, server_mode::ServerDeploymentMode};

pub(super) const REMOTE_ENGINE_SCHEMA_VERSION: &str = "fullmag.microlab_remote_engine.v1";
pub(super) const CATALOG_SCHEMA_VERSION: &str = "fullmag.compute_stage_routing_catalog.v1";
pub(super) const MIN_RESERVED_MINUTES: u32 = 30;
pub(super) const MAX_RESERVED_MINUTES: u32 = 7 * 24 * 60; // 10_080 min = 7 days (168:00:00)
const MULTI_DAY_JWT_WARNING_MINUTES: u32 = 8 * 60; // 8 hours
const MAX_RESERVATIONS_IN_MEMORY: usize = 32;
const MAX_RUNS_IN_MEMORY: usize = 64;
const STATE_FILE_NAME: &str = "remote-engine-v1.json";

const RESERVED_DURATION_PRESETS: &[u32] = &[
    30,    // 30m
    60,    // 1h
    120,   // 2h
    240,   // 4h
    480,   // 8h
    720,   // 12h
    1440,  // 24h (1d)
    4320,  // 72h (3d)
    10080, // 168h (7d)
];

// ---------------------------------------------------------------------------
// Canonical 19-stage routing catalog + 14 pipeline input config nodes
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum EngineTarget {
    Local,
    PcssReserved,
    PcssPerCompute,
    PcssRunner,
}

impl EngineTarget {
    fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::PcssReserved => "pcss_reserved",
            Self::PcssPerCompute => "pcss_per_compute",
            Self::PcssRunner => "pcss_runner",
        }
    }

    fn is_remote(self) -> bool {
        !matches!(self, Self::Local)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LocalExecutionLane {
    #[default]
    Auto,
    FdmCpu,
    FdmGpu,
    FemCpu,
    FemGpu,
}

impl LocalExecutionLane {
    fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::FdmCpu => "fdm_cpu",
            Self::FdmGpu => "fdm_gpu",
            Self::FemCpu => "fem_cpu",
            Self::FemGpu => "fem_gpu",
        }
    }

    fn display_label(self) -> &'static str {
        match self {
            Self::Auto => "Local Auto",
            Self::FdmCpu => "Local FDM CPU",
            Self::FdmGpu => "Local FDM GPU",
            Self::FemCpu => "Local FEM CPU",
            Self::FemGpu => "Local FEM GPU",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum TransferMode {
    #[default]
    SmartSync,
    FullMirror,
    MetadataOnly,
}

impl TransferMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::SmartSync => "smart_sync",
            Self::FullMirror => "full_mirror",
            Self::MetadataOnly => "metadata_only",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum StageFamilyId {
    DomainMeshAux,
    EquilibriumTime,
    SpectralModalNonlinear,
    SweepsMacro,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct StageFamilyDescriptor {
    pub(super) group_id: StageFamilyId,
    pub(super) label: &'static str,
    pub(super) description: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct ComputeStageCatalogEntry {
    pub(super) stage_kind: &'static str,
    pub(super) display_name: &'static str,
    pub(super) group_id: StageFamilyId,
    pub(super) supports_pool: bool,
    pub(super) sequential_only: bool,
    pub(super) recommended_hybrid_target: EngineTarget,
    pub(super) description: &'static str,
    pub(super) handoff_artifacts: &'static [&'static str],
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct PipelineInputNodeEntry {
    pub(super) stage_kind: &'static str,
    pub(super) display_name: &'static str,
    pub(super) role: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct ComputeStageRoutingCatalog {
    pub(super) schema_version: &'static str,
    pub(super) groups: Vec<StageFamilyDescriptor>,
    pub(super) compute_stages: Vec<ComputeStageCatalogEntry>,
    pub(super) pipeline_input_nodes: Vec<PipelineInputNodeEntry>,
    pub(super) reserved_duration_presets_minutes: &'static [u32],
    pub(super) min_reserved_minutes: u32,
    pub(super) max_reserved_minutes: u32,
}

pub(super) fn canonical_stage_catalog() -> ComputeStageRoutingCatalog {
    ComputeStageRoutingCatalog {
        schema_version: CATALOG_SCHEMA_VERSION,
        groups: vec![
            StageFamilyDescriptor {
                group_id: StageFamilyId::DomainMeshAux,
                label: "Domain, Mesh & Auxiliary Solvers",
                description: "Geometry discretization, shared-domain FEM/FDM meshes, antenna conductor fields, and field/energy materialization.",
            },
            StageFamilyDescriptor {
                group_id: StageFamilyId::EquilibriumTime,
                label: "Equilibrium & Time-Domain",
                description: "Magnetization relaxation, LLG/STT/SOT time evolution, and time-series FFT response postprocessing.",
            },
            StageFamilyDescriptor {
                group_id: StageFamilyId::SpectralModalNonlinear,
                label: "Spectral, Modal & Nonlinear",
                description: "Linear/nonlinear eigensolvers, FMR frequency response, dispersion, Floquet stability, NEP, and auto-oscillators.",
            },
            StageFamilyDescriptor {
                group_id: StageFamilyId::SweepsMacro,
                label: "Sweeps & Macro Loops",
                description: "Hysteresis loops, I-V and bias current sweeps, RF sweeps, and multi-parameter batch expansions.",
            },
        ],
        compute_stages: vec![
            // Group 1: Domain, Mesh & Auxiliary (4)
            ComputeStageCatalogEntry {
                stage_kind: "mesh",
                display_name: "Mesh Build (FEM / FDM)",
                group_id: StageFamilyId::DomainMeshAux,
                supports_pool: false,
                sequential_only: true,
                recommended_hybrid_target: EngineTarget::Local,
                description: "Gmsh tetrahedral FEM shared-domain mesh or FDM grid materialization.",
                handoff_artifacts: &["mesh.msh", "mesh_content_sha256", "node_indexing_sha256"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "antenna_field_solve",
                display_name: "Antenna Field Solve",
                group_id: StageFamilyId::DomainMeshAux,
                supports_pool: false,
                sequential_only: true,
                recommended_hybrid_target: EngineTarget::Local,
                description: "Conductor electrostatics/magnetostatics V/J/H excitation field solve.",
                handoff_artifacts: &["antenna_fields.zarr", "conductor_manifest.json"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "compute_fields",
                display_name: "Compute Fields",
                group_id: StageFamilyId::DomainMeshAux,
                supports_pool: false,
                sequential_only: true,
                recommended_hybrid_target: EngineTarget::Local,
                description: "Materialize effective fields (H_demag, H_exch, H_eff) and observables.",
                handoff_artifacts: &["fields.zarr", "scalar_summary.json"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "compute_energies",
                display_name: "Compute Energies",
                group_id: StageFamilyId::DomainMeshAux,
                supports_pool: false,
                sequential_only: true,
                recommended_hybrid_target: EngineTarget::Local,
                description: "Evaluate micromagnetic energy density and integrated energy terms.",
                handoff_artifacts: &["energies.json"],
            },
            // Group 2: Equilibrium & Time-Domain (3)
            ComputeStageCatalogEntry {
                stage_kind: "relax",
                display_name: "Relax / Equilibrium",
                group_id: StageFamilyId::EquilibriumTime,
                supports_pool: false,
                sequential_only: true,
                recommended_hybrid_target: EngineTarget::Local,
                description: "Overdamped LLG, energy minimization, and certified FEM equilibrium.",
                handoff_artifacts: &[
                    "m_relaxed.zarr",
                    "FMMRHL01.cert",
                    "operator_input_signature_sha256",
                ],
            },
            ComputeStageCatalogEntry {
                stage_kind: "run",
                display_name: "Time Evolution (Run)",
                group_id: StageFamilyId::EquilibriumTime,
                supports_pool: false,
                sequential_only: true,
                recommended_hybrid_target: EngineTarget::PcssReserved,
                description: "Time-domain LLG/STT/SOT/thermal integration and RF pulse dynamics.",
                handoff_artifacts: &["table.csv", "trajectory.zarr", "final_m.zarr"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "fft_response",
                display_name: "FFT Response",
                group_id: StageFamilyId::EquilibriumTime,
                supports_pool: false,
                sequential_only: true,
                recommended_hybrid_target: EngineTarget::Local,
                description: "Time-to-frequency FFT spectral response from trajectory snapshots.",
                handoff_artifacts: &["fft_spectrum.zarr", "fft_peaks.json"],
            },
            // Group 3: Spectral, Modal & Nonlinear (7)
            ComputeStageCatalogEntry {
                stage_kind: "eigenmodes",
                display_name: "Eigenmodes (Modal)",
                group_id: StageFamilyId::SpectralModalNonlinear,
                supports_pool: true,
                sequential_only: false,
                recommended_hybrid_target: EngineTarget::PcssPerCompute,
                description: "Matrix-free Krylov / dense modal eigensolve across k-points, k-paths, or bias sweeps.",
                handoff_artifacts: &["eigenmodes.zarr", "frequencies.csv", "mode_profiles.zarr"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "frequency_response",
                display_name: "Frequency Response (FMR)",
                group_id: StageFamilyId::SpectralModalNonlinear,
                supports_pool: true,
                sequential_only: false,
                recommended_hybrid_target: EngineTarget::PcssPerCompute,
                description: "Linear dynamic susceptibility and FMR absorption spectra.",
                handoff_artifacts: &["fmr_spectrum.csv", "susceptibility.zarr"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "nonlinear_frequency_response",
                display_name: "Nonlinear Frequency Response (PALC)",
                group_id: StageFamilyId::SpectralModalNonlinear,
                supports_pool: true,
                sequential_only: false,
                recommended_hybrid_target: EngineTarget::PcssPerCompute,
                description: "Pseudo-arclength continuation of nonlinear forced periodic orbits.",
                handoff_artifacts: &["palc_branches.zarr", "bifurcations.json"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "nonlinear_dispersion",
                display_name: "Nonlinear Dispersion",
                group_id: StageFamilyId::SpectralModalNonlinear,
                supports_pool: true,
                sequential_only: false,
                recommended_hybrid_target: EngineTarget::PcssPerCompute,
                description: "Amplitude-dependent spin-wave dispersion shifts and nonlinear frequency maps.",
                handoff_artifacts: &["nonlinear_dispersion.zarr"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "floquet_stability",
                display_name: "Floquet Stability",
                group_id: StageFamilyId::SpectralModalNonlinear,
                supports_pool: true,
                sequential_only: false,
                recommended_hybrid_target: EngineTarget::PcssPerCompute,
                description: "Floquet multiplier and parametric instability analysis of periodic orbits.",
                handoff_artifacts: &["floquet_multipliers.zarr", "stability_map.json"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "dispersive_nep",
                display_name: "Dispersive NEP",
                group_id: StageFamilyId::SpectralModalNonlinear,
                supports_pool: true,
                sequential_only: false,
                recommended_hybrid_target: EngineTarget::PcssPerCompute,
                description: "Nonlinear eigenvalue problem for frequency-dispersive dynamic demag/couplings.",
                handoff_artifacts: &["nep_roots.zarr"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "nonlinear_auto_oscillator",
                display_name: "Nonlinear Auto-Oscillator",
                group_id: StageFamilyId::SpectralModalNonlinear,
                supports_pool: true,
                sequential_only: false,
                recommended_hybrid_target: EngineTarget::PcssPerCompute,
                description: "Limit-cycle continuation and phase-noise / linewidth analysis for STNO/SHNO.",
                handoff_artifacts: &["limit_cycles.zarr", "oscillator_metrics.json"],
            },
            // Group 4: Sweeps & Macro Loops (5)
            ComputeStageCatalogEntry {
                stage_kind: "hysteresis",
                display_name: "Hysteresis Loop",
                group_id: StageFamilyId::SweepsMacro,
                supports_pool: false,
                sequential_only: true,
                recommended_hybrid_target: EngineTarget::PcssReserved,
                description: "History-dependent sequential field sweep with branch continuation.",
                handoff_artifacts: &["hysteresis_loop.csv", "branch_states.zarr"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "iv_sweep",
                display_name: "I-V Sweep",
                group_id: StageFamilyId::SweepsMacro,
                supports_pool: true,
                sequential_only: false,
                recommended_hybrid_target: EngineTarget::PcssPerCompute,
                description: "Current-voltage sweep across transport/MTJ operating points.",
                handoff_artifacts: &["iv_curve.csv", "iv_states.zarr"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "bias_current_sweep",
                display_name: "Bias Current Sweep",
                group_id: StageFamilyId::SweepsMacro,
                supports_pool: true,
                sequential_only: false,
                recommended_hybrid_target: EngineTarget::PcssPerCompute,
                description: "Sweep of DC bias current density across spin-torque regimes.",
                handoff_artifacts: &["bias_current_sweep.csv", "states.zarr"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "rf_frequency_sweep",
                display_name: "RF Frequency Sweep",
                group_id: StageFamilyId::SweepsMacro,
                supports_pool: true,
                sequential_only: false,
                recommended_hybrid_target: EngineTarget::PcssPerCompute,
                description: "Driven RF excitation frequency sweep across independent frequency points.",
                handoff_artifacts: &["rf_sweep.csv", "rf_response.zarr"],
            },
            ComputeStageCatalogEntry {
                stage_kind: "parameter_sweep",
                display_name: "Parameter Sweep (Batch)",
                group_id: StageFamilyId::SweepsMacro,
                supports_pool: true,
                sequential_only: false,
                recommended_hybrid_target: EngineTarget::PcssPerCompute,
                description: "General multi-parameter sweep / batch expansion manifest.",
                handoff_artifacts: &["sweep_manifest.json", "sweep_results.zarr"],
            },
        ],
        pipeline_input_nodes: vec![
            PipelineInputNodeEntry {
                stage_kind: "set_field",
                display_name: "Set Field",
                role: "Pipeline input configuration — travels with the next compute stage.",
            },
            PipelineInputNodeEntry {
                stage_kind: "set_current",
                display_name: "Set Current",
                role: "Pipeline input configuration — travels with the next compute stage.",
            },
            PipelineInputNodeEntry {
                stage_kind: "set_transport_current",
                display_name: "Set Transport Current",
                role: "Pipeline input configuration — travels with the next compute stage.",
            },
            PipelineInputNodeEntry {
                stage_kind: "set_spin_torque_enabled",
                display_name: "Toggle Spin Torque",
                role: "Pipeline input configuration — travels with the next compute stage.",
            },
            PipelineInputNodeEntry {
                stage_kind: "add_field_drive",
                display_name: "Add Field Drive",
                role: "Pipeline input configuration — travels with the next compute stage.",
            },
            PipelineInputNodeEntry {
                stage_kind: "add_mask_field_drive",
                display_name: "Add Mask Field Drive",
                role: "Pipeline input configuration — travels with the next compute stage.",
            },
            PipelineInputNodeEntry {
                stage_kind: "update_mask_field_drive",
                display_name: "Update Mask Field Drive",
                role: "Pipeline input configuration — travels with the next compute stage.",
            },
            PipelineInputNodeEntry {
                stage_kind: "remove_field_drive",
                display_name: "Remove Field Drive",
                role: "Pipeline input configuration — travels with the next compute stage.",
            },
            PipelineInputNodeEntry {
                stage_kind: "table_autosave",
                display_name: "Table Autosave",
                role: "Output schedule configuration — bound to the compute stage it configures.",
            },
            PipelineInputNodeEntry {
                stage_kind: "autosave",
                display_name: "Field Autosave",
                role: "Output schedule configuration — bound to the compute stage it configures.",
            },
            PipelineInputNodeEntry {
                stage_kind: "change_device",
                display_name: "Change Device",
                role: "Runtime device transition directive — evaluated inside its target stage.",
            },
            PipelineInputNodeEntry {
                stage_kind: "save_state",
                display_name: "Save State",
                role: "State checkpoint I/O — executes on the host that produced the preceding state.",
            },
            PipelineInputNodeEntry {
                stage_kind: "load_state",
                display_name: "Load State",
                role: "State hydration I/O — staged via SHA-256 delta-sync into the next stage.",
            },
            PipelineInputNodeEntry {
                stage_kind: "export",
                display_name: "Export Artifact",
                role: "Artifact export step — runs after result collection into local project storage.",
            },
        ],
        reserved_duration_presets_minutes: RESERVED_DURATION_PRESETS,
        min_reserved_minutes: MIN_RESERVED_MINUTES,
        max_reserved_minutes: MAX_RESERVED_MINUTES,
    }
}

fn find_catalog_stage(kind: &str) -> Option<ComputeStageCatalogEntry> {
    let normalized = normalize_stage_kind(kind);
    canonical_stage_catalog()
        .compute_stages
        .into_iter()
        .find(|entry| entry.stage_kind == normalized)
}

fn normalize_stage_kind(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "relaxation" | "relax_run" => "relax".to_string(),
        "time_evolution" => "run".to_string(),
        "flat_eigenmodes" | "fem_eigenmodes" | "kpoint" | "kpath" | "bias_field_sweep" => {
            "eigenmodes".to_string()
        }
        "hysteresis_loop" | "field_sweep_relax" | "field_sweep_relax_snapshot" => {
            "hysteresis".to_string()
        }
        "field_only" => "compute_fields".to_string(),
        "mesh_build" | "build_mesh" => "mesh".to_string(),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Policy, Lease, Plan & Run Types
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PcssEngineDefaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) project_id: Option<u64>,
    pub(super) partition: Partition,
    pub(super) requested_device: RequestedDevice,
    pub(super) num_cpus: u32,
    pub(super) memory_gb: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) cpu_mpi: Option<CpuMpiDefaults>,
    pub(super) reserved_duration_minutes: u32,
    pub(super) idle_auto_release_minutes: u32,
    pub(super) pool_max_workers: usize,
    pub(super) per_compute_time_limit: String,
    pub(super) failure_policy: FailurePolicy,
    pub(super) share_reservation_across_projects: bool,
    pub(super) non_blocking_per_compute: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) output_directory: Option<String>,
}

impl Default for PcssEngineDefaults {
    fn default() -> Self {
        Self {
            project_id: None,
            partition: Partition::Proxima,
            requested_device: RequestedDevice::Gpu,
            num_cpus: MIN_PCSS_CPUS,
            memory_gb: MIN_PCSS_MEMORY_GB,
            cpu_mpi: None,
            reserved_duration_minutes: 240, // 4 hours default
            idle_auto_release_minutes: 60,  // 1 hour idle guard
            pool_max_workers: 4,
            per_compute_time_limit: "02:00:00".to_string(),
            failure_policy: FailurePolicy::ContinueIndependent,
            share_reservation_across_projects: true,
            non_blocking_per_compute: true,
            output_directory: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RemoteEnginePolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) runner_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) continue_run_id: Option<Uuid>,
    pub(super) default_target: EngineTarget,
    pub(super) local_lane: LocalExecutionLane,
    pub(super) transfer_mode: TransferMode,
    pub(super) stage_kind_routes: BTreeMap<String, EngineTarget>,
    pub(super) stage_overrides: BTreeMap<String, EngineTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) stage_override_session_id: Option<String>,
    pub(super) pcss_defaults: PcssEngineDefaults,
}

impl Default for RemoteEnginePolicy {
    fn default() -> Self {
        let mut stage_kind_routes = BTreeMap::new();
        for entry in canonical_stage_catalog().compute_stages {
            // Opt-in safe default: everything starts local until user explicitly routes stages.
            stage_kind_routes.insert(entry.stage_kind.to_string(), EngineTarget::Local);
        }
        Self {
            runner_id: None,
            continue_run_id: None,
            default_target: EngineTarget::Local,
            local_lane: LocalExecutionLane::Auto,
            transfer_mode: TransferMode::SmartSync,
            stage_kind_routes,
            stage_overrides: BTreeMap::new(),
            stage_override_session_id: None,
            pcss_defaults: PcssEngineDefaults::default(),
        }
    }
}

impl RemoteEnginePolicy {
    fn normalize_shared_requested_device(&mut self) {
        if self.runner_id.is_none() || self.pcss_defaults.cpu_mpi.is_some() {
            return;
        }
        let primary = match self.pcss_defaults.partition {
            Partition::Proxima => RequestedDevice::Gpu,
            Partition::ProximaCpu | Partition::Standard => RequestedDevice::Cpu,
        };
        if self.pcss_defaults.requested_device == primary {
            self.pcss_defaults.requested_device = RequestedDevice::Auto;
        }
    }

    fn validate(&self) -> Result<(), ApiError> {
        if self.pcss_defaults.cpu_mpi.is_some()
            && (self.runner_id.is_some()
                || self.default_target == EngineTarget::PcssRunner
                || self.stage_kind_routes.values().any(|t| *t == EngineTarget::PcssRunner)
                || self.stage_overrides.values().any(|t| *t == EngineTarget::PcssRunner))
        {
            self.require_legacy_worker(EngineTarget::PcssRunner)?;
        }
        shared::validate_policy(self)?;
        let catalog_kinds: HashSet<&'static str> = canonical_stage_catalog()
            .compute_stages
            .into_iter()
            .map(|c| c.stage_kind)
            .collect();
        for kind in self.stage_kind_routes.keys() {
            if !catalog_kinds.contains(kind.as_str()) {
                return Err(bad_request(
                    "remote_engine_unknown_stage_kind",
                    format!("Unknown compute stage kind '{kind}' in stage_kind_routes."),
                ));
            }
        }
        if self
            .stage_override_session_id
            .as_ref()
            .is_some_and(|id| id.trim().is_empty() || id.len() > 128)
        {
            return Err(bad_request(
                "remote_engine_invalid_session",
                "Invalid routing session.".into(),
            ));
        }
        for stage_id in self.stage_overrides.keys() {
            let trimmed = stage_id.trim();
            if trimmed.is_empty() || trimmed.len() > 128 {
                return Err(bad_request(
                    "remote_engine_invalid_stage_override",
                    "Stage override ID must be 1..=128 characters.".to_string(),
                ));
            }
        }

        let p = &self.pcss_defaults;
        if p.project_id == Some(0) {
            return Err(bad_request("remote_engine_invalid_project", "A MicroLab project ID must be positive.".into()));
        }
        if !(4..=128).contains(&p.num_cpus) {
            return Err(bad_request(
                "remote_engine_invalid_cpus",
                "num_cpus must be between 4 and 128.".to_string(),
            ));
        }
        if p.memory_gb == 0 || p.memory_gb > 1024 {
            return Err(bad_request(
                "remote_engine_invalid_memory",
                "memory_gb must be between 1 and 1024.".to_string(),
            ));
        }
        if !(MIN_RESERVED_MINUTES..=MAX_RESERVED_MINUTES).contains(&p.reserved_duration_minutes) {
            return Err(bad_request(
                "remote_engine_invalid_duration",
                format!(
                    "Reserved Engine duration must be between {MIN_RESERVED_MINUTES} minutes (30 min) and {MAX_RESERVED_MINUTES} minutes (7 days)."
                ),
            ));
        }
        if p.idle_auto_release_minutes > MAX_RESERVED_MINUTES {
            return Err(bad_request(
                "remote_engine_invalid_idle_guard",
                "idle_auto_release_minutes cannot exceed 7 days.".to_string(),
            ));
        }
        if p.pool_max_workers == 0 || p.pool_max_workers > 32 {
            return Err(bad_request(
                "remote_engine_invalid_pool_workers",
                "pool_max_workers must be between 1 and 32.".to_string(),
            ));
        }
        if !valid_engine_time_limit(&p.per_compute_time_limit) {
            return Err(bad_request(
                "remote_engine_invalid_time_limit",
                "per_compute_time_limit must be HH:MM:SS between 00:00:01 and 168:00:00."
                    .to_string(),
            ));
        }
        if self.transfer_mode == TransferMode::MetadataOnly {
            return Err(bad_request(
                "remote_engine_incomplete_transfer",
                "Temporary engines need a complete local result copy.".into(),
            ));
        }
        validate_gpu_partition(p.requested_device, p.partition)?;
        p.cpu_mpi_allocation()?;
        Ok(())
    }

    fn for_workspace(&self, workspace: Option<&str>) -> Self {
        let mut policy = self.clone();
        if policy.stage_override_session_id.is_some()
            && policy.stage_override_session_id.as_deref() != workspace
        {
            policy.stage_overrides.clear();
        }
        policy
    }

    fn resolve_stage_target(
        &self,
        stage_id: &str,
        stage_kind: &str,
        explicit_override: Option<EngineTarget>,
    ) -> (EngineTarget, &'static str) {
        if let Some(target) = explicit_override {
            return (target, "stage_override");
        }
        if let Some(&target) = self.stage_overrides.get(stage_id) {
            return (target, "stage_override");
        }
        let norm = normalize_stage_kind(stage_kind);
        if let Some(&target) = self.stage_kind_routes.get(&norm) {
            return (target, "stage_kind_policy");
        }
        (self.default_target, "default_policy")
    }

    fn render_canonical_python_snippet(&self) -> String {
        let mut routed_lines = Vec::new();
        for (kind, target) in &self.stage_kind_routes {
            if *target != self.default_target {
                routed_lines.push(format!("        \"{kind}\": \"{}\",", target.as_str()));
            }
        }
        let mut override_lines = Vec::new();
        for (stage_id, target) in &self.stage_overrides {
            override_lines.push(format!("        {:?}: \"{}\",", stage_id, target.as_str()));
        }

        let partition_str = match self.pcss_defaults.partition {
            Partition::Proxima => "proxima",
            Partition::ProximaCpu => "proxima-cpu",
            Partition::Standard => "standard",
        };
        let duration_hms = minutes_to_slurm_hms(self.pcss_defaults.reserved_duration_minutes);
        let stage_routes_block = if routed_lines.is_empty() {
            "{}".to_string()
        } else {
            format!("{{\n{}\n    }}", routed_lines.join("\n"))
        };
        let overrides_block = if override_lines.is_empty() {
            "{}".to_string()
        } else {
            format!("{{\n{}\n    }}", override_lines.join("\n"))
        };
        let mpi = self.pcss_defaults.cpu_mpi.as_ref();
        let project_required = mpi.and_then(|m| m.mode).is_some_and(|mode| mode.requires_project());
        let project_setup = if project_required {
            "# Set the authorized MicroLab project ID before running this example.\nproject_id = None\nif project_id is None:\n    raise ValueError(\"Set project_id to your MicroLab project ID.\")\n\n"
        } else { "" };
        let project_line = if project_required { "    project_id=project_id,\n" } else { "" };
        let cpu_mpi_line = mpi.map(|mpi| {
            let mode = mpi.mode.map(|m| format!(", \"mode\": {:?}", m.as_str())).unwrap_or_default();
            format!("    cpu_mpi={{\"nodes\": {}, \"ranks_per_node\": {}, \"fabric\": \"infiniband_required\"{mode}}},\n",
                mpi.nodes, mpi.ranks_per_node)
        }).unwrap_or_default();

        format!(
            r#"import fullmag as fm

# Portable stage routing policy (no tokens, Slurm IDs, or grant IDs stored in .fms)
routing = fm.StageRoutingPolicy(
    default="{default_target}",
    local_lane="{local_lane}",
    transfer_mode="{transfer_mode}",
    stage_kind_routes={stage_routes_block},
    stage_overrides={overrides_block},
)

{project_setup}# Opt-in MicroLab PCSS Remote Engine (fails closed if MicroLab is disabled or signed out)
with fm.remote_engine(
    routing=routing,
    partition="{partition_str}",
    device="{device}",
    num_cpus={num_cpus},
    memory_gb={memory_gb},
{project_line}{cpu_mpi_line}    reserved_duration="{duration_hms}",
    idle_auto_release_minutes={idle_guard},
    pool_max_workers={pool_workers},
    per_compute_time_limit="{per_compute_tl}",
) as engine:
    plan = engine.plan_stages(study)
"#,
            default_target = self.default_target.as_str(),
            local_lane = self.local_lane.as_str(),
            transfer_mode = self.transfer_mode.as_str(),
            device = self.pcss_defaults.requested_device.as_str(),
            num_cpus = self.pcss_defaults.num_cpus,
            memory_gb = self.pcss_defaults.memory_gb,
            cpu_mpi_line = cpu_mpi_line,
            project_setup = project_setup,
            project_line = project_line,
            idle_guard = self.pcss_defaults.idle_auto_release_minutes,
            pool_workers = self.pcss_defaults.pool_max_workers,
            per_compute_tl = self.pcss_defaults.per_compute_time_limit,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ReservationStatus {
    Provisioning,
    Ready,
    Busy,
    Detached,
    Releasing,
    Released,
    Failed,
}

impl ReservationStatus {
    fn is_live(self) -> bool {
        matches!(
            self,
            Self::Provisioning | Self::Ready | Self::Busy | Self::Detached
        )
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct ReservedEngineLease {
    pub(super) reservation_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) task_id: Option<u64>,
    #[serde(skip_serializing)]
    #[serde(default)]
    pub(super) owner_id: i64,
    pub(super) name: String,
    pub(super) project_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) attached_workspace_project_id: Option<String>,
    pub(super) partition: Partition,
    pub(super) requested_device: RequestedDevice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) resolved_execution: Option<serde_json::Value>,
    pub(super) num_cpus: u32,
    pub(super) memory_gb: u32,
    pub(super) duration_minutes: u32,
    pub(super) time_limit: String,
    pub(super) idle_auto_release_minutes: u32,
    pub(super) status: ReservationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) worker_host_summary: Option<String>,
    pub(super) cached_assets_count: usize,
    pub(super) cached_bytes: u64,
    pub(super) jwt_auto_refresh_ready: bool,
    pub(super) warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) last_error: Option<String>,
    pub(super) created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) ready_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) expires_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) last_activity_ms: Option<u64>,
    pub(super) updated_at_ms: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(super) struct CacheStats {
    pub(super) entries: usize,
    pub(super) total_bytes: u64,
    pub(super) hit_count: u64,
    pub(super) saved_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct AuthPreflight {
    pub(super) signed_in: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) username: Option<String>,
    pub(super) host_token_saved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) jwt_expires_at_ms: Option<u64>,
    pub(super) multi_day_safe: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum HybridRunStatus {
    Planned,
    Running,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum RunRecovery {
    ResumeOrStop,
    ConfirmStop,
}

impl HybridRunStatus {
    fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum HybridStageStatus {
    Pending,
    Provisioning,
    Syncing,
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct HybridRunSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) current_stage_status: Option<HybridStageStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) runner_id: Option<Uuid>,
    pub(super) run_id: String,
    pub(super) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) workspace_project_id: Option<String>,
    pub(super) status: HybridRunStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) recovery: Option<RunRecovery>,
    pub(super) transfer_mode: TransferMode,
    pub(super) total_stages: usize,
    pub(super) completed_stages: usize,
    pub(super) failed_stages: usize,
    pub(super) output_directory: String,
    pub(super) created_at_ms: u64,
    pub(super) updated_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) ended_at_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct HybridStageExecution {
    pub(super) stage_index: usize,
    pub(super) stage_id: String,
    pub(super) label: String,
    pub(super) stage_kind: String,
    pub(super) resolved_target: EngineTarget,
    pub(super) status: HybridStageStatus,
    pub(super) planned_workers: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) worker_task_ids: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) checkpoint_path: Option<String>,
    pub(super) cache_hits: u64,
    pub(super) uploaded_bytes: u64,
    pub(super) downloaded_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) resolved_execution: Option<serde_json::Value>,
    pub(super) output_files: Vec<PoolOutputFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) error_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) started_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) ended_at_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum HandoffDirection {
    LocalToLocal,
    LocalToRemote,
    RemoteToRemoteSameWorker,
    RemoteToRemoteViaLocal,
    RemoteToLocal,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct StageHandoffPlan {
    pub(super) from_stage_id: String,
    pub(super) to_stage_id: String,
    pub(super) direction: HandoffDirection,
    pub(super) transport_channel: String,
    pub(super) artifacts: Vec<String>,
    pub(super) estimated_transfer_bytes: u64,
    pub(super) zero_home_bounce: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct HybridRunDetail {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) runner_id: Option<Uuid>,
    pub(super) run_id: String,
    pub(super) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) workspace_project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) project_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reservation_id: Option<String>,
    pub(super) status: HybridRunStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) recovery: Option<RunRecovery>,
    pub(super) transfer_mode: TransferMode,
    pub(super) output_directory: String,
    pub(super) stages: Vec<HybridStageExecution>,
    pub(super) handoffs: Vec<StageHandoffPlan>,
    pub(super) created_at_ms: u64,
    pub(super) updated_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ended_at_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct RemoteEngineStateResponse {
    pub(super) session_policies: BTreeMap<String, RemoteEnginePolicy>,
    pub(super) locked_sessions: Vec<String>,
    pub(super) schema_version: &'static str,
    pub(super) policy: RemoteEnginePolicy,
    pub(super) reservations: Vec<ReservedEngineLease>,
    pub(super) runs: Vec<HybridRunSummary>,
    pub(super) cache_stats: CacheStats,
    pub(super) auth_preflight: AuthPreflight,
    pub(super) canonical_python_snippet: String,
}

// ---------------------------------------------------------------------------
// Request / Response Payloads
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateReservationRequest {
    #[serde(default)]
    request_id: Option<Uuid>,
    name: String,
    #[serde(default)]
    project_id: Option<u64>,
    #[serde(default)]
    workspace_project_id: Option<String>,
    partition: Partition,
    requested_device: RequestedDevice,
    num_cpus: u32,
    memory_gb: u32,
    duration_minutes: u32,
    #[serde(default)]
    idle_auto_release_minutes: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ReservationControlAction {
    Attach,
    Detach,
    Release,
    SyncAssets,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReservationControlRequest {
    action: ReservationControlAction,
    #[serde(default)]
    workspace_project_id: Option<String>,
    #[serde(default)]
    assets: Vec<PoolInputFile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PlanStageInput {
    stage_id: String,
    label: String,
    stage_kind: String,
    #[serde(default)]
    target_override: Option<EngineTarget>,
    #[serde(default)]
    sweep_points: Option<usize>,
    #[serde(default)]
    estimated_output_bytes: Option<u64>,
    #[serde(default)]
    input_asset_sha256s: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PlanDagRequest {
    #[serde(default)]
    workspace_project_id: Option<String>,
    #[serde(default)]
    reservation_id: Option<String>,
    stages: Vec<PlanStageInput>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct PlannedStageNode {
    pub(super) stage_id: String,
    pub(super) label: String,
    pub(super) stage_kind: String,
    pub(super) resolved_target: EngineTarget,
    pub(super) source: &'static str,
    pub(super) supports_pool: bool,
    pub(super) planned_workers: usize,
    pub(super) requested_device: String,
    pub(super) resolved_lane_label: String,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct HybridExecutionPlan {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) cpu_mpi_allocation: Option<CpuMpiAllocation>,
    pub(super) ready: bool,
    pub(super) blockers: Vec<String>,
    pub(super) warnings: Vec<String>,
    pub(super) stages: Vec<PlannedStageNode>,
    pub(super) handoffs: Vec<StageHandoffPlan>,
    pub(super) total_estimated_upload_bytes: u64,
    pub(super) total_estimated_download_bytes: u64,
    pub(super) cache_saved_bytes: u64,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HybridStageShardSpec {
    shard_id: String,
    label: String,
    script_source: String,
    #[serde(default)]
    input_assets: Vec<PoolInputFile>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HybridStageRunInput {
    // Only the backend may freeze a study into a runner segment.
    #[serde(skip)]
    scene: Option<shared::Segment>,
    #[serde(skip)]
    mpi_scene: Option<mpi_study::Scene>,
    // Captured by the server, never deserialized from a browser request.
    #[serde(skip)]
    mesh_bytes: Vec<Arc<Vec<u8>>>,
    stage_id: String,
    label: String,
    stage_kind: String,
    #[serde(default)]
    target_override: Option<EngineTarget>,
    script_source: String,
    #[serde(default)]
    max_workers: Option<usize>,
    #[serde(default)]
    input_assets: Vec<PoolInputFile>,
    #[serde(default)]
    shards: Vec<HybridStageShardSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateHybridRunRequest {
    name: String,
    #[serde(default)]
    workspace_project_id: Option<String>,
    #[serde(default)]
    project_id: Option<u64>,
    #[serde(default)]
    reservation_id: Option<String>,
    #[serde(default)]
    output_directory: Option<String>,
    #[serde(default)]
    transfer_mode: Option<TransferMode>,
    #[serde(default)]
    shared_assets: Vec<PoolInputFile>,
    #[serde(default)]
    stages: Vec<HybridStageRunInput>,
    #[serde(default)]
    current_study: Option<study::CurrentStudy>,
    #[serde(default)]
    expected_policy: Option<RemoteEnginePolicy>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum HybridRunControlAction {
    Cancel,
    ResumeFromFailedStage,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HybridRunControlRequest {
    action: HybridRunControlAction,
}

// ---------------------------------------------------------------------------
// Durable machine-local state (no tokens/secrets persisted)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct PersistedCoordinatorState {
    #[serde(default)]
    shared: shared::State,
    #[serde(default)]
    runner_runs: Vec<shared::SavedRunRef>,
    schema_version: String,
    policy: RemoteEnginePolicy,
    reservations: Vec<ReservedEngineLease>,
    #[serde(default)]
    reservation_owners: BTreeMap<String, i64>,
    cache_stats: CacheStats,
}

#[derive(Clone)]
struct ResolvedHybridStage {
    scene: Option<shared::Segment>,
    mpi_scene: Option<mpi_study::Scene>,
    stage_index: usize,
    stage_id: String,
    label: String,
    stage_kind: String,
    resolved_target: EngineTarget,
    planned_workers: usize,
    script_source: String,
    script_sha256: String,
    input_files: Vec<ResolvedStagedFile>,
    shards: Vec<ResolvedStageShard>,
}

#[derive(Clone)]
struct ResolvedStageShard {
    shard_id: String,
    label: String,
    script_source: String,
    script_sha256: String,
    input_files: Vec<ResolvedStagedFile>,
}

#[derive(Clone)]
struct EngineSubmission {
    id: Uuid,
    unresolved: Option<serde_json::Value>,
}

struct HybridRunEntry {
    client_instance_id: Uuid,
    shared: Option<shared::Run>,
    policy: RemoteEnginePolicy,
    canonical_study: bool,
    study_identity: Option<(String, u64)>,
    attempts: Mutex<HashMap<(usize, usize), execution::Attempt>>,
    submissions: Mutex<HashMap<(usize, usize), EngineSubmission>>,
    completed_shards: Mutex<HashMap<(usize, usize), StageExecOutcome>>,
    owner_id: i64,
    username: String,
    credentials: Mutex<(String, String)>,
    project_id: Option<u64>,
    reservation_id: Option<String>,
    output_directory: PathBuf,
    shared_files: Vec<ResolvedStagedFile>,
    resolved_stages: Vec<ResolvedHybridStage>,
    inner: Mutex<HybridRunInner>,
    notify: Notify,
}

impl HybridRunEntry {
    fn client_context(&self, stage: &ResolvedHybridStage) -> serde_json::Value {
        let mut context = serde_json::json!({
            "client_instance_id": self.client_instance_id,
            "client_version": env!("CARGO_PKG_VERSION"), "stage_id": stage.stage_id,
        });
        let scene = stage.mpi_scene.as_ref().map(|s| &s.value)
            .or_else(|| stage.scene.as_ref().map(|s| &s.scene));
        if let Some(name) = scene.and_then(|s| s["scene"]["name"].as_str()) {
            context["model_name"] = serde_json::json!(name);
        }
        if let Some((session, _)) = &self.study_identity {
            context["session_id"] = serde_json::json!(session);
        }
        if let Ok(inner) = self.inner.lock() {
            context["run_id"] = serde_json::json!(inner.run_id);
        }
        context
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct HybridRunInner {
    runner_id: Option<Uuid>,
    run_id: String,
    name: String,
    workspace_project_id: Option<String>,
    status: HybridRunStatus,
    transfer_mode: TransferMode,
    stages: Vec<HybridStageExecution>,
    handoffs: Vec<StageHandoffPlan>,
    created_at_ms: u64,
    updated_at_ms: u64,
    ended_at_ms: Option<u64>,
    cancel_requested: bool,
    recovery: Option<RunRecovery>,
}

impl HybridRunInner {
    fn finish_stop(&mut self, result: Result<shared::StopOutcome, String>) -> Option<String> {
        match result {
            Ok(shared::StopOutcome::Stopped) => {
                self.recovery = None;
                self.status = if self.runner_id.is_some() && self.stages.iter().all(|s| s.status == HybridStageStatus::Completed) {
                    self.cancel_requested = false;
                    HybridRunStatus::Completed
                } else {
                    HybridRunStatus::Cancelled
                };
                None
            }
            Ok(shared::StopOutcome::DeliveryPending) => {
                self.cancel_requested = false;
                self.status = HybridRunStatus::Failed;
                self.recovery = Some(RunRecovery::ResumeOrStop);
                Some("The step finished before it could be stopped. Resume to download its results.".into())
            }
            Err(error) => {
                self.status = HybridRunStatus::Failed;
                self.recovery = Some(RunRecovery::ConfirmStop);
                Some(error)
            }
        }
    }

    fn blocks_new_compute(&self) -> bool {
        !self.status.is_terminal() || self.recovery.is_some()
    }

    fn summary(&self) -> HybridRunSummary {
        let completed = self
            .stages
            .iter()
            .filter(|s| s.status == HybridStageStatus::Completed)
            .count();
        let failed = self
            .stages
            .iter()
            .filter(|s| s.status == HybridStageStatus::Failed)
            .count();
        HybridRunSummary {
            current_stage_status: self.stages.iter()
                .find(|stage| stage.status != HybridStageStatus::Completed)
                .map(|stage| stage.status),
            runner_id: self.runner_id,
            run_id: self.run_id.clone(),
            name: self.name.clone(),
            workspace_project_id: self.workspace_project_id.clone(),
            status: self.status,
            recovery: self.recovery,
            transfer_mode: self.transfer_mode,
            total_stages: self.stages.len(),
            completed_stages: completed,
            failed_stages: failed,
            output_directory: String::new(),
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            ended_at_ms: self.ended_at_ms,
        }
    }
}

struct CoordinatorInner {
    shared: shared::State,
    policy: RemoteEnginePolicy,
    reservations: HashMap<String, ReservedEngineLease>,
    cache_stats: CacheStats,
    runs: HashMap<String, Arc<HybridRunEntry>>,
}

pub(super) struct HybridEngineCoordinator {
    route_update: tokio::sync::Mutex<()>,
    sessions: Arc<MicroLabSessions>,
    driver: Arc<dyn PoolControlDriver>,
    fs_policy: PoolFsPolicy,
    timings: PoolTimingConfig,
    state_file_path: Option<PathBuf>,
    local_mode_override: Option<bool>,
    inner: Mutex<CoordinatorInner>,
}

impl HybridEngineCoordinator {
    pub(super) fn new(sessions: Arc<MicroLabSessions>) -> Self {
        let state_file_path = resolve_durable_state_file();
        Self::build(
            sessions,
            Arc::new(ReqwestPoolControlDriver::temporary_engine()),
            PoolFsPolicy::from_env(),
            PoolTimingConfig {
                max_command_polls: 7 * 24 * 3600 / 2 + 60,
                ..PoolTimingConfig::default()
            },
            state_file_path,
            None,
        )
    }

    #[cfg(test)]
    pub(super) fn for_tests(
        sessions: Arc<MicroLabSessions>,
        driver: Arc<dyn PoolControlDriver>,
        fs_policy: PoolFsPolicy,
        timings: PoolTimingConfig,
        state_file_path: Option<PathBuf>,
        local_mode: bool,
    ) -> Self {
        Self::build(
            sessions,
            driver,
            fs_policy,
            timings,
            state_file_path,
            Some(local_mode),
        )
    }

    fn build(
        sessions: Arc<MicroLabSessions>,
        driver: Arc<dyn PoolControlDriver>,
        fs_policy: PoolFsPolicy,
        timings: PoolTimingConfig,
        state_file_path: Option<PathBuf>,
        local_mode_override: Option<bool>,
    ) -> Self {
        let persisted = state_file_path
            .as_deref()
            .and_then(load_persisted_state)
            .unwrap_or_else(|| PersistedCoordinatorState {
                shared: shared::State::default(),
                runner_runs: Vec::new(),
                schema_version: REMOTE_ENGINE_SCHEMA_VERSION.to_string(),
                policy: RemoteEnginePolicy::default(),
                reservations: Vec::new(),
                reservation_owners: BTreeMap::new(),
                cache_stats: CacheStats::default(),
            });

        let mut policy = persisted.policy;
        // Backfill any newly added canonical stages into older persisted policies.
        for entry in canonical_stage_catalog().compute_stages {
            policy
                .stage_kind_routes
                .entry(entry.stage_kind.to_string())
                .or_insert(policy.default_target);
        }
        policy.normalize_shared_requested_device();
        let mut shared = persisted.shared;
        shared.normalize_shared_requested_devices();

        let mut reservations = HashMap::new();
        for mut lease in persisted.reservations {
            // Legacy files omitted ownership. Never turn a missing owner into an
            // account wildcard or reuse a stale tunnel after a host restart.
            let Some(&owner) = persisted.reservation_owners.get(&lease.reservation_id) else {
                continue;
            };
            if owner <= 0 {
                continue;
            }
            lease.owner_id = owner;
            if lease.status.is_live() {
                lease.status = ReservationStatus::Detached;
                // Reattach must refresh the grant and verify this worker's protocol.
                lease.ready_at_ms = None;
                lease.resolved_execution = None;
            }
            lease.cached_assets_count = 0;
            lease.cached_bytes = 0;
            reservations.insert(lease.reservation_id.clone(), lease);
        }

        let runs = shared::restore_runs(&persisted.runner_runs, &fs_policy);
        Self {
            route_update: tokio::sync::Mutex::new(()),
            sessions,
            driver,
            fs_policy,
            timings,
            state_file_path,
            local_mode_override,
            inner: Mutex::new(CoordinatorInner {
                shared,
                policy,
                reservations,
                cache_stats: CacheStats::default(),
                runs,
            }),
        }
    }

    fn require_local_deployment(&self) -> Result<(), ApiError> {
        let is_local = match self.local_mode_override {
            Some(v) => v,
            None => ServerDeploymentMode::from_env() == Ok(ServerDeploymentMode::Local),
        };
        if !is_local {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "remote_engine_local_only",
                "Remote Engine orchestration is available only on local Fullmag host deployments.",
            ));
        }
        Ok(())
    }

    fn persist_locked(&self, guard: &CoordinatorInner) {
        if let Err(error) = self.try_persist_locked(guard) {
            tracing::warn!(%error, "Cannot persist Remote Engine state");
        }
    }

    fn try_persist_locked(&self, guard: &CoordinatorInner) -> std::io::Result<()> {
        let Some(ref path) = self.state_file_path else {
            if self.local_mode_override.is_some() {
                return Ok(());
            }
            return Err(std::io::Error::other(
                "Missing Remote Engine settings directory",
            ));
        };
        let parent = path
            .parent()
            .ok_or_else(|| std::io::Error::other("Missing settings directory"))?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| std::io::Error::other("Invalid settings filename"))?;
        let snapshot = PersistedCoordinatorState {
            shared: guard.shared.clone(),
            runner_runs: guard.runs.values().filter_map(|run| shared::SavedRunRef::new(run)).collect(),
            schema_version: REMOTE_ENGINE_SCHEMA_VERSION.to_string(),
            policy: guard.policy.clone(),
            reservations: guard.reservations.values().cloned().collect(),
            reservation_owners: guard
                .reservations
                .iter()
                .map(|(id, r)| (id.clone(), r.owner_id))
                .collect(),
            cache_stats: guard.cache_stats.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&snapshot)?;
        write_confined_output_atomic(parent, file_name, &bytes)
    }

    async fn resolve_optional_auth(
        &self,
        headers: &HeaderMap,
    ) -> (Option<(i64, String, String, u64)>, AuthPreflight) {
        let host_token_saved = self.sessions.vault.has_saved_token();
        let handle = headers
            .get(super::SESSION_HEADER)
            .and_then(super::parse_session_handle);
        if let Some(handle) = handle {
            if let Ok((session, user)) = self.sessions.revalidate_session(&handle).await {
                let host_token_saved = self.sessions.can_refresh_session(&session);
                let preflight = AuthPreflight {
                    signed_in: true,
                    username: Some(user.username.clone()),
                    host_token_saved,
                    jwt_expires_at_ms: Some(session.expires_at_ms),
                    multi_day_safe: host_token_saved,
                };
                return (
                    Some((
                        user.id,
                        user.username,
                        session.access_token.clone(),
                        session.expires_at_ms,
                    )),
                    preflight,
                );
            }
        }
        (
            None,
            AuthPreflight {
                signed_in: false,
                username: None,
                host_token_saved,
                jwt_expires_at_ms: None,
                multi_day_safe: false,
            },
        )
    }

    async fn get_state(&self, headers: &HeaderMap) -> Result<RemoteEngineStateResponse, ApiError> {
        self.require_local_deployment()?;
        let (auth, auth_preflight) = self.resolve_optional_auth(headers).await;
        let owner_id = auth.as_ref().map(|(id, _, _, _)| *id);
        if let (Some(owner), Ok(handle)) = (owner_id, session_handle(headers)) {
            self.reconcile_closed(owner, &handle).await;
        }

        let guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
        let mut reservations: Vec<ReservedEngineLease> = guard
            .reservations
            .values()
            .filter(|r| match owner_id {
                Some(uid) => r.owner_id == uid,
                None => false,
            })
            .cloned()
            .collect();
        reservations.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));

        let mut runs = Vec::new();
        for entry in guard.runs.values() {
            if owner_id.is_some_and(|uid| entry.owner_id == uid) {
                if let Ok(run_inner) = entry.inner.lock() {
                    let mut summary = run_inner.summary();
                    summary.output_directory =
                        entry.output_directory.to_string_lossy().into_owned();
                    runs.push(summary);
                }
            }
        }
        runs.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));

        let (session_policies, locked_sessions) = guard.shared.visible(owner_id);
        Ok(RemoteEngineStateResponse {
            session_policies,
            locked_sessions,
            schema_version: REMOTE_ENGINE_SCHEMA_VERSION,
            canonical_python_snippet: guard.policy.render_canonical_python_snippet(),
            policy: guard.policy.clone(),
            reservations,
            runs,
            cache_stats: guard.cache_stats.clone(),
            auth_preflight,
        })
    }

    async fn update_policy(
        &self,
        headers: &HeaderMap,
        mut policy: RemoteEnginePolicy,
        session_name: Option<String>,
    ) -> Result<RemoteEngineStateResponse, ApiError> {
        self.require_local_deployment()?;
        // Fill any omitted stage kinds from default_target so policy always stays total.
        for entry in canonical_stage_catalog().compute_stages {
            policy
                .stage_kind_routes
                .entry(entry.stage_kind.to_string())
                .or_insert(policy.default_target);
        }
        policy.validate()?;
        if let Some(session_id) = policy.stage_override_session_id.clone() {
            self.apply_session_route(headers, session_id, policy, session_name).await?;
            return self.get_state(headers).await;
        }
        policy.normalize_shared_requested_device();

        {
            let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            let previous = std::mem::replace(&mut guard.policy, policy);
            if let Err(error) = self.try_persist_locked(&guard) {
                guard.policy = previous;
                return Err(ApiError::internal(format!(
                    "Cannot save Compute Engine settings: {error}"
                )));
            }
        }
        self.get_state(headers).await
    }

    async fn create_reservation(
        self: &Arc<Self>,
        headers: &HeaderMap,
        req: CreateReservationRequest,
    ) -> Result<ReservedEngineLease, ApiError> {
        self.require_local_deployment()?;
        let handle = session_handle(headers)?;
        let (session, user) = self.sessions.revalidate_session(&handle).await?;

        let name = req.name.trim();
        if name.is_empty() || name.len() > 128 {
            return Err(bad_request(
                "remote_engine_invalid_name",
                "Reservation name must be 1..=128 characters.".to_string(),
            ));
        }
        if req.project_id == Some(0) {
            return Err(bad_request(
                "remote_engine_invalid_project",
                "A MicroLab project_id must be positive or omitted.".to_string(),
            ));
        }
        if !(MIN_RESERVED_MINUTES..=MAX_RESERVED_MINUTES).contains(&req.duration_minutes) {
            return Err(bad_request(
                "remote_engine_invalid_duration",
                format!(
                    "Reserved Engine duration must be between {MIN_RESERVED_MINUTES} min (30m) and {MAX_RESERVED_MINUTES} min (7 days)."
                ),
            ));
        }
        validate_gpu_partition(req.requested_device, req.partition)?;

        let idle_auto_release_minutes = req.idle_auto_release_minutes.unwrap_or(60);
        if idle_auto_release_minutes > MAX_RESERVED_MINUTES {
            return Err(bad_request(
                "remote_engine_invalid_idle_guard",
                "idle_auto_release_minutes cannot exceed 7 days.".to_string(),
            ));
        }

        let time_limit = minutes_to_slurm_hms(req.duration_minutes);
        let request_id = req.request_id.unwrap_or_else(Uuid::new_v4);
        {
            let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            guard
                .session_policy(Some(user.id), req.workspace_project_id.as_deref())?
                .require_legacy_worker(EngineTarget::PcssReserved)?;
            if let Some(existing) = guard.reservations.get(&request_id.to_string()) {
                if existing.owner_id == user.id
                    && existing.project_id == req.project_id
                    && existing.partition == req.partition
                    && existing.requested_device == req.requested_device
                    && existing.num_cpus == req.num_cpus
                    && existing.memory_gb == req.memory_gb
                    && existing.duration_minutes == req.duration_minutes
                    && existing.name == name
                    && existing.idle_auto_release_minutes == idle_auto_release_minutes
                    && existing.attached_workspace_project_id == req.workspace_project_id
                {
                    return Ok(existing.clone());
                }
                return Err(ApiError::conflict_with_code(
                    "remote_engine_reservation_conflict",
                    "This request already has a reservation.",
                ));
            }
            // Look up an existing request first so a legacy idempotent replay remains readable.
            if !meets_pcss_resource_minimum(req.num_cpus, req.memory_gb)
                || req.num_cpus > 128
                || req.memory_gb > 1024
            {
                return Err(bad_request(
                    "remote_engine_invalid_resources",
                    "New PCSS remote-controlled reservations require 10..=128 CPUs and 24..=1024 GB of memory."
                        .to_string(),
                ));
            }
            if guard.reservations.len() >= MAX_RESERVATIONS_IN_MEMORY {
                prune_released_reservations(&mut guard.reservations);
            }
            if guard.reservations.len() >= MAX_RESERVATIONS_IN_MEMORY {
                return Err(ApiError::conflict_with_code(
                    "remote_engine_reservation_limit",
                    "Release an existing reservation before requesting another one.",
                ));
            }
        }
        let reservation_id = request_id.to_string();
        let worker_name = format!("{}-engine", sanitize_worker_label(name));
        let host_token_saved = self.sessions.can_refresh_session(&session);

        let mut warnings = Vec::new();
        if req.duration_minutes > MULTI_DAY_JWT_WARNING_MINUTES && !host_token_saved {
            warnings.push(
                "Reservation exceeds 8 hours without a saved host CLI token: save your CLI token on this host so Fullmag can silently refresh MicroLab JWT during multi-day runs."
                    .to_string(),
            );
        }

        let task_id = self
            .driver
            .enqueue_worker(
                &session.access_token,
                req.project_id,
                &worker_name,
                req.partition,
                req.num_cpus,
                req.memory_gb,
                &time_limit,
                request_id,
            )
            .await
            .map_err(|err| {
                ApiError::with_status_and_code(
                    StatusCode::BAD_GATEWAY,
                    "remote_engine_enqueue_failed",
                    workspace::redact_and_truncate(Some(err.message), 384)
                        .unwrap_or_else(|| "Failed to reserve PCSS worker.".to_string()),
                )
            })?;

        let now = unix_time_ms();
        let lease = ReservedEngineLease {
            reservation_id: reservation_id.clone(),
            task_id: Some(task_id),
            owner_id: user.id,
            name: name.to_string(),
            project_id: req.project_id,
            attached_workspace_project_id: req
                .workspace_project_id
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            partition: req.partition,
            requested_device: req.requested_device,
            resolved_execution: None,
            num_cpus: req.num_cpus,
            memory_gb: req.memory_gb,
            duration_minutes: req.duration_minutes,
            time_limit,
            idle_auto_release_minutes,
            status: ReservationStatus::Provisioning,
            worker_host_summary: Some(format!("PCSS task #{task_id} (provisioning)")),
            cached_assets_count: 0,
            cached_bytes: 0,
            jwt_auto_refresh_ready: host_token_saved,
            warnings,
            last_error: None,
            created_at_ms: now,
            ready_at_ms: None,
            expires_at_ms: None,
            last_activity_ms: Some(now),
            updated_at_ms: now,
        };

        {
            let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            if guard.reservations.len() >= MAX_RESERVATIONS_IN_MEMORY {
                prune_released_reservations(&mut guard.reservations);
            }
            if let Some(existing) = guard.reservations.get(&reservation_id) {
                if existing.owner_id == user.id && existing.task_id == Some(task_id) {
                    return Ok(existing.clone());
                }
                return Err(ApiError::conflict_with_code(
                    "remote_engine_reservation_conflict",
                    "Unexpected reservation identity.",
                ));
            }
            guard
                .reservations
                .insert(reservation_id.clone(), lease.clone());
            self.persist_locked(&guard);
        }
        self.sessions.invalidate_history_cache(user.id);

        // Spawn background provisioning & capability probe task.
        let coord = Arc::clone(self);
        let access_token = session.access_token.clone();
        let username = user.username;
        let owner_id = user.id;
        let res_id = reservation_id.clone();
        let session_handle_owned = handle;
        tokio::spawn(async move {
            coord
                .monitor_reservation_startup(
                    res_id,
                    task_id,
                    owner_id,
                    username,
                    session_handle_owned,
                    access_token,
                )
                .await;
        });

        Ok(lease)
    }

    async fn plan_dag(
        &self,
        headers: &HeaderMap,
        req: PlanDagRequest,
    ) -> Result<HybridExecutionPlan, ApiError> {
        self.require_local_deployment()?;
        if req.stages.is_empty() || req.stages.len() > 128 {
            return Err(bad_request(
                "remote_engine_invalid_stage_list",
                "stages must contain between 1 and 128 entries.".to_string(),
            ));
        }
        let (auth, auth_preflight) = self.resolve_optional_auth(headers).await;
        let owner_id = auth.as_ref().map(|(id, _, _, _)| *id);

        let guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
        let policy = &guard
            .session_policy(owner_id, req.workspace_project_id.as_deref())?
            .for_workspace(req.workspace_project_id.as_deref());

        let active_reservation = owner_id.and_then(|owner| {
            matching_reservation(
                &guard,
                owner,
                policy.pcss_defaults.project_id,
                req.workspace_project_id.as_deref(),
                req.reservation_id.as_deref(),
                policy,
            )
        });

        let cpu_mpi_allocation = policy.pcss_defaults.cpu_mpi_allocation()?;
        let mut blockers = Vec::new();
        let mut warnings = Vec::new();
        let mut planned_stages = Vec::with_capacity(req.stages.len());
        let mut ids = HashSet::new();
        let mut unpriced_assets = false;
        let mut any_remote = false;
        let mut any_reserved = false;

        if let Err(err) = validate_gpu_partition(
            policy.pcss_defaults.requested_device,
            policy.pcss_defaults.partition,
        ) {
            blockers.push(err.message);
        }

        for stage in &req.stages {
            let (norm_kind, supports_pool) =
                validate_stage(&mut ids, &stage.stage_id, &stage.stage_kind)?;
            if stage
                .sweep_points
                .is_some_and(|points| !(1..=10_000).contains(&points))
                || stage.input_asset_sha256s.iter().any(|digest| {
                    digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit())
                })
            {
                return Err(bad_request(
                    "remote_engine_invalid_estimate",
                    "Provide 1–10,000 sweep points and valid SHA-256 input digests.".into(),
                ));
            }
            let (resolved_target, source) =
                policy.resolve_stage_target(&stage.stage_id, &norm_kind, stage.target_override);
            let admission = if policy.pcss_defaults.cpu_mpi.is_some() && resolved_target.is_remote() {
                policy.require_study_mpi(resolved_target)
            } else {
                policy.require_legacy_worker(resolved_target)
            };
            if let Err(error) = admission {
                if !blockers.contains(&error.message) {
                    blockers.push(error.message);
                }
            }
            if resolved_target.is_remote() {
                any_remote = true;
                unpriced_assets |= !stage.input_asset_sha256s.is_empty();
            }
            if resolved_target == EngineTarget::PcssReserved {
                any_reserved = true;
            }

            let planned_workers = match resolved_target {
                EngineTarget::PcssPerCompute if supports_pool => {
                    let points = stage.sweep_points.unwrap_or(1).max(1);
                    policy.pcss_defaults.pool_max_workers.min(points).max(1)
                }
                _ => 1,
            };

            let (requested_device, resolved_lane_label) = match resolved_target {
                EngineTarget::Local => (
                    policy.local_lane.as_str().to_string(),
                    policy.local_lane.display_label().to_string(),
                ),
                EngineTarget::PcssReserved => (
                    policy.pcss_defaults.requested_device.as_str().to_string(),
                    format!(
                        "PCSS Reserved ({:?} · {})",
                        policy.pcss_defaults.partition,
                        policy
                            .pcss_defaults
                            .requested_device
                            .as_str()
                            .to_uppercase()
                    ),
                ),
                EngineTarget::PcssRunner => {
                    if policy.runner_id.is_none() || req.reservation_id.is_some() {
                        blockers.push("Apply one shared runner to this session before computing.".into());
                    }
                    let device = policy.pcss_defaults.requested_device.as_str();
                    (device.to_owned(), format!("Shared PCSS runner ({})", device.to_uppercase()))
                }
                EngineTarget::PcssPerCompute => (
                    policy.pcss_defaults.requested_device.as_str().to_string(),
                    if planned_workers > 1 {
                        format!(
                            "PCSS Pool ({planned_workers}× {:?} · {})",
                            policy.pcss_defaults.partition,
                            policy
                                .pcss_defaults
                                .requested_device
                                .as_str()
                                .to_uppercase()
                        )
                    } else {
                        format!(
                            "PCSS Per-Compute ({:?} · {})",
                            policy.pcss_defaults.partition,
                            policy
                                .pcss_defaults
                                .requested_device
                                .as_str()
                                .to_uppercase()
                        )
                    },
                ),
            };

            planned_stages.push(PlannedStageNode {
                stage_id: stage.stage_id.clone(),
                label: stage.label.clone(),
                stage_kind: norm_kind,
                resolved_target,
                source,
                supports_pool,
                planned_workers,
                requested_device,
                resolved_lane_label,
            });
        }

        if unpriced_assets {
            warnings.push(
                "Upload estimates exclude input assets without sizes. Each worker receives a fresh copy.".into(),
            );
        }
        if any_remote && !auth_preflight.signed_in {
            blockers.push(
                "One or more stages are routed to PCSS, but no MicroLab account is signed in."
                    .to_string(),
            );
        }
        if policy.pcss_defaults.project_id == Some(0) {
            blockers.push("A MicroLab project ID must be positive.".into());
        }
        if any_reserved && active_reservation.is_none() {
            blockers.push("Choose a ready reservation for this project and device.".into());
        }
        if any_reserved
            && policy.pcss_defaults.reserved_duration_minutes > MULTI_DAY_JWT_WARNING_MINUTES
            && !auth_preflight.host_token_saved
        {
            warnings.push(
                "Reserved duration > 8h without a saved host CLI token: save the token on this host to enable silent multi-day JWT refresh."
                    .to_string(),
            );
        }

        let mut total_upload: u64 = 0;
        let mut total_download: u64 = 0;
        for (i, stage) in planned_stages.iter().enumerate() {
            if stage.resolved_target.is_remote() {
                total_download = total_download
                    .saturating_add(req.stages[i].estimated_output_bytes.unwrap_or_default());
                if i > 0 {
                    total_upload = total_upload.saturating_add(
                        req.stages[i - 1].estimated_output_bytes.unwrap_or_default(),
                    );
                }
            }
        }
        let handoffs = planned_stages
            .windows(2)
            .enumerate()
            .map(|(i, pair)| {
                handoff_plan(
                    &pair[0].stage_id,
                    pair[0].resolved_target,
                    &pair[1].stage_id,
                    pair[1].resolved_target,
                    req.stages[i].estimated_output_bytes.unwrap_or_default(),
                )
            })
            .collect();

        Ok(HybridExecutionPlan {
            cpu_mpi_allocation,
            ready: blockers.is_empty(),
            blockers,
            warnings,
            stages: planned_stages,
            handoffs,
            total_estimated_upload_bytes: total_upload,
            total_estimated_download_bytes: total_download,
            cache_saved_bytes: 0,
        })
    }

    async fn create_run(
        self: &Arc<Self>,
        headers: &HeaderMap,
        mut req: CreateHybridRunRequest,
        host: Option<&crate::AppState>,
    ) -> Result<HybridRunDetail, ApiError> {
        self.require_local_deployment()?;
        let handle = session_handle(headers)?;
        let (session, user) = self.sessions.revalidate_session(&handle).await?;

        let run_name = req.name.trim();
        if run_name.is_empty() || run_name.len() > 128 {
            return Err(bad_request(
                "remote_engine_invalid_run_name",
                "Provide a run name (1–128 characters).".into(),
            ));
        }
        let policy = {
            let guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            if let Some(detail) = shared::replay(&guard, &req, user.id)? {
                return Ok(detail);
            }
            guard.session_policy(Some(user.id), req.workspace_project_id.as_deref())?.clone()
        };
        policy.validate()?;
        if req
            .expected_policy
            .as_ref()
            .is_some_and(|expected| expected != &policy)
        {
            return Err(ApiError::conflict_with_code(
                "remote_engine_policy_changed",
                "Compute Engine settings changed. Refresh and retry.",
            ));
        }
        if let Some(study) = req.current_study.as_ref() {
            if policy.pcss_defaults.cpu_mpi.is_some() {
                policy.check_mpi_request(&req, &study.session_id)?;
            }
            if !req.stages.is_empty()
                || !req.shared_assets.is_empty()
                || req.expected_policy.is_none()
                || req.workspace_project_id.as_deref() != Some(&study.session_id)
            {
                return Err(bad_request(
                    "remote_engine_ambiguous_study",
                    "Use one committed study, its session and its routing policy.".into(),
                ));
            }
            let app = host.ok_or_else(coordinator_unavailable)?;
            req.stages =
                study::capture(app, study, policy.for_workspace(Some(&study.session_id))).await?;
        }
        let session_name = live_session_name(
            host, req.current_study.as_ref().map(|study| study.session_id.as_str())
        ).await;
        let _update = self.route_update.lock().await;
        self.start_frozen_run(req, policy, handle, user, session.access_token.clone(), session_name)
    }

    fn start_frozen_run(
        self: &Arc<Self>,
        req: CreateHybridRunRequest,
        policy: RemoteEnginePolicy,
        handle: String,
        user: super::MicroLabUser,
        token: String,
        session_name: Option<String>,
    ) -> Result<HybridRunDetail, ApiError> {
        let run_name = req.name.trim();
        let canonical_study = req.current_study.is_some();
        let run_id = req
            .current_study
            .as_ref()
            .map(|s| s.request_id)
            .unwrap_or_else(Uuid::new_v4)
            .to_string();
        if req.stages.is_empty() || req.stages.len() > 128 {
            return Err(bad_request(
                "remote_engine_invalid_stage_list",
                "Choose between 1 and 128 stages.".into(),
            ));
        }
        let project_id = req.project_id.or(policy.pcss_defaults.project_id);
        let transfer_mode = req.transfer_mode.unwrap_or(policy.transfer_mode);
        if transfer_mode == TransferMode::MetadataOnly {
            return Err(bad_request(
                "remote_engine_incomplete_transfer",
                "Temporary workers require a complete local result copy.".into(),
            ));
        }
        let shared_files = resolve_staged_files(&req.shared_assets, &self.fs_policy)?;
        let mut ids = HashSet::new();
        let mut resolved_stages = Vec::with_capacity(req.stages.len());
        let mut stage_execs = Vec::with_capacity(req.stages.len());
        let mut any_reserved = false;

        let scoped = policy.for_workspace(req.workspace_project_id.as_deref());
        for (idx, st) in req.stages.iter().enumerate() {
            if st.scene.is_none() && st.mpi_scene.is_none() && (st.script_source.trim().is_empty() || st.script_source.len() > MAX_SCRIPT_BYTES) {
                return Err(bad_request(
                    "remote_engine_invalid_script",
                    format!("Stage '{}' script_source must be 1 B..=1 MiB.", st.stage_id),
                ));
            }
            let (norm_kind, supports_pool) =
                validate_stage(&mut ids, &st.stage_id, &st.stage_kind)?;
            let (resolved_target, _) =
                scoped.resolve_stage_target(&st.stage_id, &norm_kind, st.target_override);
            if st.mpi_scene.is_some() && canonical_study {
                policy.require_study_mpi(resolved_target)?;
            } else {
                policy.require_legacy_worker(resolved_target)?;
            }

            if (resolved_target == EngineTarget::PcssRunner) != st.scene.is_some()
                || (resolved_target == EngineTarget::PcssRunner && (!canonical_study || policy.runner_id.is_none()))
                || (policy.runner_id.is_some() && !matches!(resolved_target, EngineTarget::Local | EngineTarget::PcssRunner)) {
                return Err(bad_request("remote_engine_runner_study_required",
                    "Shared runners require a committed study and cannot accept scripts or additional workers.".into()));
            }
            if resolved_target == EngineTarget::Local && !canonical_study {
                return Err(bad_request(
                    "remote_engine_local_study_required",
                    "Local execution requires a committed Fullmag study.".into(),
                ));
            }
            if !st.shards.is_empty()
                && (!supports_pool
                    || resolved_target != EngineTarget::PcssPerCompute
                    || st.shards.len() > 1000)
            {
                return Err(bad_request(
                    "remote_engine_invalid_shards",
                    "Only a supported on-demand sweep may have shards.".into(),
                ));
            }
            if resolved_target == EngineTarget::PcssReserved {
                any_reserved = true;
            }

            let input_files = resolve_staged_files(&st.input_assets, &self.fs_policy)?;
            let mut shards = Vec::with_capacity(st.shards.len());
            let mut shard_ids = HashSet::new();
            for sh in &st.shards {
                if sh.shard_id.trim().is_empty() || !shard_ids.insert(&sh.shard_id) {
                    return Err(bad_request(
                        "remote_engine_invalid_shard",
                        "Use distinct non-empty shard IDs.".into(),
                    ));
                }
                if sh.script_source.trim().is_empty() || sh.script_source.len() > MAX_SCRIPT_BYTES {
                    return Err(bad_request(
                        "remote_engine_invalid_shard_script",
                        format!("Shard '{}' script_source is invalid.", sh.shard_id),
                    ));
                }
                let shard_inputs = resolve_staged_files(&sh.input_assets, &self.fs_policy)?;
                shards.push(ResolvedStageShard {
                    shard_id: sh.shard_id.clone(),
                    label: sh.label.clone(),
                    script_sha256: sha256_hex(sh.script_source.as_bytes()),
                    script_source: sh.script_source.clone(),
                    input_files: shard_inputs,
                });
            }

            validate_asset_names(&shared_files, &input_files, &shards)?;
            let planned_workers = match resolved_target {
                EngineTarget::PcssPerCompute if supports_pool && !shards.is_empty() => st
                    .max_workers
                    .unwrap_or(policy.pcss_defaults.pool_max_workers)
                    .clamp(1, 32)
                    .min(shards.len()),
                _ => 1,
            };

            resolved_stages.push(ResolvedHybridStage {
                scene: st.scene.clone(),
                mpi_scene: st.mpi_scene.clone(),
                stage_index: idx,
                stage_id: st.stage_id.clone(),
                label: st.label.clone(),
                stage_kind: norm_kind.clone(),
                resolved_target,
                planned_workers,
                script_sha256: st.mpi_scene.as_ref().map(|s| s.sha256())
                    .or_else(|| st.scene.as_ref().map(shared::Segment::digest))
                    .unwrap_or_else(|| sha256_hex(st.script_source.as_bytes())),
                script_source: st.script_source.clone(),
                input_files,
                shards,
            });
            stage_execs.push(HybridStageExecution {
                stage_index: idx,
                stage_id: st.stage_id.clone(),
                label: st.label.clone(),
                stage_kind: norm_kind,
                resolved_target,
                status: HybridStageStatus::Pending,
                planned_workers,
                worker_task_ids: Vec::new(),
                checkpoint_path: None,
                cache_hits: 0,
                uploaded_bytes: 0,
                downloaded_bytes: 0,
                resolved_execution: None,
                output_files: Vec::new(),
                error_summary: None,
                started_at_ms: None,
                ended_at_ms: None,
            });
        }

        if project_id == Some(0) {
            return Err(bad_request(
                "remote_engine_invalid_project",
                "A MicroLab project ID must be positive.".into(),
            ));
        }
        let selected_reservation_id = if any_reserved {
            let guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            let lease = matching_reservation(
                &guard,
                user.id,
                project_id,
                req.workspace_project_id.as_deref(),
                req.reservation_id.as_deref(),
                &policy,
            )
            .ok_or_else(|| {
                bad_request(
                    "remote_engine_reservation_required",
                    "Choose a ready reservation matching this account, project, device, partition, CPU count and memory."
                        .into(),
                )
            })?;
            Some(lease.reservation_id.clone())
        } else {
            None
        };
        let requested_output = req
            .output_directory
            .as_deref()
            .or(policy.pcss_defaults.output_directory.as_deref())
            .filter(|s| !s.trim().is_empty());
        let dirname = format!("hybrid-{run_id}");
        let mut output_dir = self
            .fs_policy
            .resolve_confined_output_dir(requested_output, &dirname)?;
        if requested_output.is_some() {
            output_dir.push(&dirname);
        }
        // Only a captured study transfers magnetization. Explicit scripts are
        // independent and must not advertise a state transfer that never ran.
        let handoffs = resolved_stages
            .windows(2)
            .filter(|_| canonical_study)
            .map(|pair| {
                handoff_plan(
                    &pair[0].stage_id,
                    pair[0].resolved_target,
                    &pair[1].stage_id,
                    pair[1].resolved_target,
                    0,
                )
            })
            .collect();
        let now = unix_time_ms();
        let (shared, client_instance_id) = {
            let guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            let shared = if policy.runner_id.is_some() {
                Some(shared::Run::prepare(&guard, &policy, &req, user.id, &resolved_stages, session_name)?)
            } else { None };
            (shared, guard.shared.client_instance_id())
        };
        let runner_id = policy.runner_id;
        let entry = Arc::new(HybridRunEntry {
            client_instance_id,
            shared,
            canonical_study,
            study_identity: req
                .current_study
                .as_ref()
                .map(|study| (study.session_id.clone(), study.scene_revision)),
            policy,
            attempts: Mutex::new(HashMap::new()),
            submissions: Mutex::new(HashMap::new()),
            completed_shards: Mutex::new(HashMap::new()),
            owner_id: user.id,
            username: user.username,
            credentials: Mutex::new((handle, token)),
            project_id,
            reservation_id: selected_reservation_id,
            output_directory: output_dir,
            shared_files,
            resolved_stages,
            inner: Mutex::new(HybridRunInner {
                runner_id,
                run_id: run_id.clone(),
                name: run_name.to_string(),
                workspace_project_id: req.workspace_project_id,
                status: HybridRunStatus::Running,
                transfer_mode,
                stages: stage_execs,
                handoffs,
                created_at_ms: now,
                updated_at_ms: now,
                ended_at_ms: None,
                cancel_requested: false,
                recovery: None,
            }),
            notify: Notify::new(),
        });

        let detail = build_run_detail(&entry)?;
        {
            let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            if guard.runs.len() >= MAX_RUNS_IN_MEMORY {
                prune_terminal_runs(&mut guard.runs);
            }
            if let Some(existing) = guard.runs.get(&run_id) {
                if existing.owner_id == entry.owner_id
                    && existing.study_identity == entry.study_identity
                    && existing.reservation_id == entry.reservation_id
                    && existing.project_id == entry.project_id
                    && existing.policy == entry.policy
                    && existing.output_directory == entry.output_directory
                    && existing
                        .resolved_stages
                        .iter()
                        .map(|s| &s.script_sha256)
                        .eq(entry.resolved_stages.iter().map(|s| &s.script_sha256))
                {
                    return build_run_detail(existing);
                }
                return Err(ApiError::conflict_with_code(
                    "remote_engine_request_conflict",
                    "This run identifier is already in use.",
                ));
            }
            if canonical_study {
                let workspace = entry
                    .inner
                    .lock()
                    .map_err(|_| coordinator_unavailable())?
                    .workspace_project_id
                    .clone();
                if guard.runs.values().any(|other| {
                    other.owner_id == entry.owner_id
                        && other.canonical_study
                        && other
                            .inner
                            .lock()
                            .map(|s| s.workspace_project_id == workspace && s.blocks_new_compute())
                            .unwrap_or(true)
                }) {
                    return Err(ApiError::conflict_with_code("remote_engine_study_running","Open Compute Engine to finish, resume or stop the previous run for this session."));
                }
                if guard.session_policy(Some(entry.owner_id), workspace.as_deref())? != &entry.policy {
                    return Err(ApiError::conflict_with_code(
                        "remote_engine_policy_changed",
                        "Compute Engine settings changed during export.",
                    ));
                }
            }
            if guard.runs.len() >= MAX_RUNS_IN_MEMORY {
                return Err(ApiError::conflict_with_code(
                    "remote_engine_busy",
                    "Too many active engine runs.",
                ));
            }
            if let Some(id) = entry.reservation_id.as_ref() {
                if reservation::active_run(&guard, id) {
                    return Err(ApiError::conflict_with_code(
                        "remote_engine_reservation_busy",
                        "This reservation is busy.",
                    ));
                }
            }
            guard.runs.insert(run_id.clone(), Arc::clone(&entry));
            if let Some(run) = &entry.shared {
                let prior = guard.shared.clone();
                guard.shared.consume_continuation(run);
                if let Err(error) = shared::initialize(&entry, &req.stages)
                    .and_then(|_| self.try_persist_locked(&guard).map_err(|e| e.to_string())) {
                    guard.shared = prior;
                    guard.runs.remove(&run_id);
                    return Err(ApiError::internal(format!("Cannot save shared runner state: {error}")));
                }
            }
        }

        let coord = Arc::clone(self);
        tokio::spawn(async move {
            coord.execute_hybrid_run(entry, 0).await;
        });

        Ok(detail)
    }

    async fn get_run(
        &self,
        headers: &HeaderMap,
        run_id: &str,
    ) -> Result<HybridRunDetail, ApiError> {
        self.require_local_deployment()?;
        let handle = session_handle(headers)?;
        let (_session, user) = self.sessions.revalidate_session(&handle).await?;
        let entry = self.find_owned_run(run_id, user.id)?;
        build_run_detail(&entry)
    }

    async fn control_run(
        self: &Arc<Self>,
        headers: &HeaderMap,
        run_id: &str,
        req: HybridRunControlRequest,
    ) -> Result<HybridRunDetail, ApiError> {
        self.require_local_deployment()?;
        let handle = session_handle(headers)?;
        let (session, user) = self.sessions.revalidate_session(&handle).await?;
        let entry = self.find_owned_run(run_id, user.id)?;
        *entry
            .credentials
            .lock()
            .map_err(|_| coordinator_unavailable())? = (handle, session.access_token.clone());

        match req.action {
            HybridRunControlAction::Cancel => {
                let reconcile = {
                    let mut guard = entry.inner.lock().map_err(|_| coordinator_unavailable())?;
                    if matches!(
                        guard.status,
                        HybridRunStatus::Completed | HybridRunStatus::Cancelled
                    ) {
                        drop(guard);
                        return build_run_detail(&entry);
                    }
                    let failed = guard.status == HybridRunStatus::Failed;
                    guard.cancel_requested = true;
                    guard.status = HybridRunStatus::Cancelling;
                    guard.recovery = None;
                    guard.ended_at_ms = None;
                    guard.updated_at_ms = unix_time_ms();
                    failed
                };
                entry.notify.notify_waiters();
                if reconcile {
                    let coordinator = Arc::clone(self);
                    let run = Arc::clone(&entry);
                    tokio::spawn(async move {
                        coordinator.finish_cancellation(&run).await;
                    });
                }
                build_run_detail(&entry)
            }
            HybridRunControlAction::ResumeFromFailedStage => {
                for stage in &entry.resolved_stages {
                    if stage.mpi_scene.is_some() {
                        entry.policy.require_study_mpi(stage.resolved_target)?;
                    } else {
                        entry.policy.require_legacy_worker(stage.resolved_target)?;
                    }
                }
                let resume_idx = {
                    let mut guard = entry.inner.lock().map_err(|_| coordinator_unavailable())?;
                    if guard.cancel_requested {
                        return Err(bad_request("remote_engine_cancel_pending",
                            "Retry cancellation to confirm the previous release before starting another run.".into()));
                    }
                    if entry.shared.is_some() && guard.recovery.is_none() {
                        return Err(bad_request("remote_engine_run_not_resumable",
                            "This step has ended. Start a new Compute to create a new execution.".into()));
                    }
                    if guard.status != HybridRunStatus::Failed {
                        return Err(bad_request(
                            "remote_engine_run_not_resumable",
                            "Only a failed hybrid run can be resumed from its last checkpoint."
                                .to_string(),
                        ));
                    }
                    let first_incomplete = guard
                        .stages
                        .iter()
                        .position(|s| s.status != HybridStageStatus::Completed)
                        .ok_or_else(|| {
                            bad_request(
                                "remote_engine_run_already_complete",
                                "All stages are already completed.".to_string(),
                            )
                        })?;
                    guard.cancel_requested = false;
                    guard.recovery = None;
                    guard.status = HybridRunStatus::Running;
                    guard.ended_at_ms = None;
                    guard.updated_at_ms = unix_time_ms();
                    for st in &mut guard.stages[first_incomplete..] {
                        st.status = HybridStageStatus::Pending;
                        st.error_summary = None;
                        st.ended_at_ms = None;
                    }
                    first_incomplete
                };

                let coord = Arc::clone(self);
                let run_entry = Arc::clone(&entry);
                tokio::spawn(async move {
                    coord.execute_hybrid_run(run_entry, resume_idx).await;
                });
                build_run_detail(&entry)
            }
        }
    }

    fn find_owned_run(&self, run_id: &str, owner_id: i64) -> Result<Arc<HybridRunEntry>, ApiError> {
        let guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
        guard
            .runs
            .get(run_id)
            .filter(|e| e.owner_id == owner_id)
            .cloned()
            .ok_or_else(|| {
                ApiError::with_status_and_code(
                    StatusCode::NOT_FOUND,
                    "remote_engine_run_not_found",
                    "Hybrid run not found.",
                )
            })
    }

    async fn execute_hybrid_run(self: Arc<Self>, entry: Arc<HybridRunEntry>, start_index: usize) {
        let (handle, mut access_token) = match entry.credentials.lock() {
            Ok(auth) => auth.clone(),
            Err(_) => return,
        };

        for stage in entry.resolved_stages.iter().skip(start_index) {
            if is_run_cancelled(&entry) {
                self.finish_cancellation(&entry).await;
                return;
            }
            let stage_dir = execution::stage_directory(&entry, stage);
            let started = unix_time_ms();
            set_stage_status(
                &entry,
                stage.stage_index,
                HybridStageStatus::Running,
                Some(started),
                None,
            );
            let stage_result = if stage.mpi_scene.is_some() {
                mpi_study::execute(&entry, stage, &stage_dir, &handle).await
            } else { match stage.resolved_target {
                EngineTarget::Local => execution::local(&entry, stage, &stage_dir).await,
                EngineTarget::PcssRunner => self.execute_runner_stage(&entry, stage, &stage_dir).await,
                _ => match self
                    .sessions
                    .ensure_fresh_access_token(&handle, &access_token)
                    .await
                {
                    Ok(fresh) => {
                        access_token = fresh;
                        self.execute_pc_stage(&entry, stage, &stage_dir, &access_token)
                            .await
                    }
                    Err(_) => Err("Sign in to MicroLab and resume this run.".into()),
                },
            }};

            let ended = unix_time_ms();
            match stage_result {
                Ok(outcome) => {
                    if let Ok(mut guard) = entry.inner.lock() {
                        if let Some(st) = guard.stages.get_mut(stage.stage_index) {
                            st.status = HybridStageStatus::Completed;
                            st.worker_task_ids = outcome.worker_task_ids;
                            st.cache_hits = outcome.cache_hits;
                            st.uploaded_bytes = outcome.uploaded_bytes;
                            st.downloaded_bytes = outcome.downloaded_bytes;
                            st.resolved_execution = Some(outcome.resolved_execution);
                            st.output_files = outcome.output_files;
                            st.checkpoint_path = outcome.checkpoint_path;
                            st.ended_at_ms = Some(ended);
                        }
                        guard.updated_at_ms = ended;
                    }
                }
                Err(err_msg) => {
                    let needs_recovery =
                        mpi_study::pending(&entry) || shared::unconfirmed(&entry) || entry.attempts.lock().map(|a| !a.is_empty()).unwrap_or(true)
                            || entry
                                .submissions
                                .lock()
                                .map(|submissions| {
                                    submissions.values().any(|s| s.unresolved.is_some())
                                })
                                .unwrap_or(true);
                    let cancelled = if let Ok(mut guard) = entry.inner.lock() {
                        if !guard.cancel_requested {
                            guard.status = HybridRunStatus::Failed;
                            guard.recovery = needs_recovery.then_some(RunRecovery::ResumeOrStop);
                            guard.ended_at_ms = Some(ended);
                            if let Some(st) = guard.stages.get_mut(stage.stage_index) {
                                st.status = HybridStageStatus::Failed;
                                st.error_summary =
                                    workspace::redact_and_truncate(Some(err_msg), 512);
                                st.ended_at_ms = Some(ended);
                            }
                        }
                        guard.updated_at_ms = ended;
                        guard.cancel_requested
                    } else {
                        false
                    };
                    if cancelled {
                        self.finish_cancellation(&entry).await;
                    }
                    shared::record(&entry);
                    return;
                }
            }
            shared::record(&entry);
        }

        let finished = unix_time_ms();
        let cancelled = if let Ok(mut guard) = entry.inner.lock() {
            if !guard.cancel_requested {
                guard.status = HybridRunStatus::Completed;
                guard.updated_at_ms = finished;
                guard.ended_at_ms = Some(finished);
            }
            guard.cancel_requested
        } else {
            false
        };
        if cancelled {
            self.finish_cancellation(&entry).await;
        }
        shared::record(&entry);
    }

    async fn finish_cancellation(&self, entry: &HybridRunEntry) {
        // Only the executor (or the sole failed -> cancelling transition) calls this
        // after waiting for all local children and shard drivers to return.
        let result = if entry.resolved_stages.iter().any(|s| s.mpi_scene.is_some()) {
            mpi_study::stop(entry).await.map(|_| shared::StopOutcome::Stopped)
        } else if entry.shared.is_some() {
            self.stop_runner_step(entry).await
        } else {
            self.reconcile_stops(entry).await.map(|_| shared::StopOutcome::Stopped)
        };
        if let Ok(mut guard) = entry.inner.lock() {
            let ended = unix_time_ms();
            let error = guard.finish_stop(result);
            guard.updated_at_ms = ended;
            guard.ended_at_ms = Some(ended);
            let mut issue = error;
            for stage in &mut guard.stages {
                if stage.status == HybridStageStatus::Completed {
                    continue;
                }
                stage.ended_at_ms = Some(ended);
                stage.status = if let Some(reason) = issue.take() {
                    stage.error_summary = workspace::redact_and_truncate(Some(reason), 512);
                    HybridStageStatus::Failed
                } else {
                    HybridStageStatus::Cancelled
                };
            }
        }
        shared::record(entry);
    }
}

#[derive(Clone, Debug)]
struct StageExecOutcome {
    worker_task_ids: Vec<u64>,
    cache_hits: u64,
    uploaded_bytes: u64,
    downloaded_bytes: u64,
    resolved_execution: serde_json::Value,
    output_files: Vec<PoolOutputFile>,
    checkpoint_path: Option<String>,
}

// ---------------------------------------------------------------------------
// Axum Router Wiring
// ---------------------------------------------------------------------------

pub(super) struct RemoteEngineRoutes<S> {
    pub(super) catalog: MethodRouter<S>,
    pub(super) state: MethodRouter<S>,
    pub(super) policy: MethodRouter<S>,
    pub(super) reservations: MethodRouter<S>,
    pub(super) reservation_control: MethodRouter<S>,
    pub(super) plan: MethodRouter<S>,
    pub(super) runs: MethodRouter<S>,
    pub(super) run_detail: MethodRouter<S>,
    pub(super) run_control: MethodRouter<S>,
}

pub(super) fn routes<S: EngineHost>(
    coordinator: Arc<HybridEngineCoordinator>,
) -> RemoteEngineRoutes<S> {
    let layer = |router: MethodRouter<S>, body_limit: usize| {
        router
            .route_layer(DefaultBodyLimit::max(body_limit))
            .route_layer(Extension(coordinator.clone()))
            .route_layer(axum::middleware::from_fn(no_store))
    };

    RemoteEngineRoutes {
        catalog: get(get_catalog).route_layer(axum::middleware::from_fn(no_store)),
        state: layer(get(get_state), 64 * 1024),
        policy: layer(put(put_policy::<S>), 256 * 1024),
        reservations: layer(post(post_reservation), 64 * 1024),
        reservation_control: layer(post(post_reservation_control), 32 * 1024 * 1024),
        plan: layer(post(post_plan), 512 * 1024),
        runs: layer(post(post_run::<S>), 32 * 1024 * 1024),
        run_detail: layer(get(get_run), 64 * 1024),
        run_control: layer(post(post_run_control), 64 * 1024),
    }
}

async fn get_catalog() -> Json<ComputeStageRoutingCatalog> {
    Json(canonical_stage_catalog())
}

async fn get_state(
    Extension(coord): Extension<Arc<HybridEngineCoordinator>>,
    headers: HeaderMap,
) -> Result<Json<RemoteEngineStateResponse>, ApiError> {
    coord.get_state(&headers).await.map(Json)
}

async fn put_policy<S: EngineHost>(
    axum::extract::State(host): axum::extract::State<S>,
    Extension(coord): Extension<Arc<HybridEngineCoordinator>>,
    headers: HeaderMap,
    payload: Result<Json<RemoteEnginePolicy>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<RemoteEngineStateResponse>, ApiError> {
    let policy = payload
        .map_err(|_| {
            bad_request(
                "remote_engine_invalid_json",
                "Invalid RemoteEnginePolicy JSON.".to_string(),
            )
        })?
        .0;
    if policy.runner_id.is_some() && policy.stage_override_session_id.as_ref().is_none_or(|id|
        host.engine_app().and_then(|app|app.get_live_session(id)).is_none()) {
        return Err(bad_request("remote_engine_session_required","Select an open local session before attaching the runner.".into()));
    }
    let session_name = live_session_name(host.engine_app(), policy.stage_override_session_id.as_deref()).await;
    coord.update_policy(&headers, policy, session_name).await.map(Json)
}

async fn post_reservation(
    Extension(coord): Extension<Arc<HybridEngineCoordinator>>,
    headers: HeaderMap,
    payload: Result<Json<CreateReservationRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<(StatusCode, Json<ReservedEngineLease>), ApiError> {
    let req = payload
        .map_err(|_| {
            bad_request(
                "remote_engine_invalid_json",
                "Invalid CreateReservationRequest JSON.".to_string(),
            )
        })?
        .0;
    coord
        .create_reservation(&headers, req)
        .await
        .map(|lease| (StatusCode::CREATED, Json(lease)))
}

async fn post_reservation_control(
    Extension(coord): Extension<Arc<HybridEngineCoordinator>>,
    headers: HeaderMap,
    AxumPath(reservation_id): AxumPath<String>,
    payload: Result<Json<ReservationControlRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<ReservedEngineLease>, ApiError> {
    let req = payload
        .map_err(|_| {
            bad_request(
                "remote_engine_invalid_json",
                "Invalid ReservationControlRequest JSON.".to_string(),
            )
        })?
        .0;
    coord
        .control_reservation(&headers, &reservation_id, req)
        .await
        .map(Json)
}

async fn post_plan(
    Extension(coord): Extension<Arc<HybridEngineCoordinator>>,
    headers: HeaderMap,
    payload: Result<Json<PlanDagRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<HybridExecutionPlan>, ApiError> {
    let req = payload
        .map_err(|_| {
            bad_request(
                "remote_engine_invalid_json",
                "Invalid PlanDagRequest JSON.".to_string(),
            )
        })?
        .0;
    coord.plan_dag(&headers, req).await.map(Json)
}

async fn post_run<S: EngineHost>(
    axum::extract::State(app): axum::extract::State<S>,
    Extension(coord): Extension<Arc<HybridEngineCoordinator>>,
    headers: HeaderMap,
    payload: Result<Json<CreateHybridRunRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<(StatusCode, Json<HybridRunDetail>), ApiError> {
    let req = payload
        .map_err(|_| {
            bad_request(
                "remote_engine_invalid_json",
                "Invalid CreateHybridRunRequest JSON.".to_string(),
            )
        })?
        .0;
    coord
        .create_run(&headers, req, app.engine_app())
        .await
        .map(|detail| (StatusCode::CREATED, Json(detail)))
}

async fn get_run(
    Extension(coord): Extension<Arc<HybridEngineCoordinator>>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Result<Json<HybridRunDetail>, ApiError> {
    coord.get_run(&headers, &run_id).await.map(Json)
}

async fn post_run_control(
    Extension(coord): Extension<Arc<HybridEngineCoordinator>>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
    payload: Result<Json<HybridRunControlRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<HybridRunDetail>, ApiError> {
    let req = payload
        .map_err(|_| {
            bad_request(
                "remote_engine_invalid_json",
                "Invalid HybridRunControlRequest JSON.".to_string(),
            )
        })?
        .0;
    coord.control_run(&headers, &run_id, req).await.map(Json)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn valid_engine_time_limit(value: &str) -> bool {
    let parts: Vec<_> = value.split(':').collect();
    if parts.len() != 3
        || !(2..=3).contains(&parts[0].len())
        || parts[1].len() != 2
        || parts[2].len() != 2
        || parts
            .iter()
            .any(|part| !part.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let [h, m, s] = [0, 1, 2].map(|i| parts[i].parse::<u32>().unwrap_or(u32::MAX));
    m < 60 && s < 60 && (1..=604800).contains(&(3600 * h + 60 * m + s))
}

fn matching_reservation<'a>(
    guard: &'a CoordinatorInner,
    owner: i64,
    project: Option<u64>,
    workspace: Option<&str>,
    requested_id: Option<&str>,
    policy: &RemoteEnginePolicy,
) -> Option<&'a ReservedEngineLease> {
    let p = &policy.pcss_defaults;
    if p.cpu_mpi.is_some() {
        return None;
    }
    let mut matching = guard.reservations.values().filter(|lease| {
        requested_id.is_none_or(|id| id == lease.reservation_id)
            && lease.owner_id == owner
            && lease.project_id == project
            && lease.partition == p.partition
            && lease.requested_device == p.requested_device
            && lease.num_cpus == p.num_cpus
            && lease.memory_gb == p.memory_gb
            && lease.task_id.is_some()
            && lease.ready_at_ms.is_some()
            && matches!(
                lease.status,
                ReservationStatus::Ready | ReservationStatus::Detached
            )
            && lease
                .expires_at_ms
                .is_none_or(|expiry| expiry > unix_time_ms())
            && (p.share_reservation_across_projects
                || lease.attached_workspace_project_id.as_deref() == workspace)
    });
    let candidate = matching.next()?;
    matching.next().is_none().then_some(candidate)
}

fn validate_stage<'a>(
    ids: &mut HashSet<&'a str>,
    stage_id: &'a str,
    kind: &str,
) -> Result<(String, bool), ApiError> {
    if !stage_id.trim().is_empty() && stage_id.len() <= 128 && ids.insert(stage_id) {
        if let Some(stage) = find_catalog_stage(kind) {
            return Ok((stage.stage_kind.to_string(), stage.supports_pool));
        }
    }
    Err(bad_request(
        "remote_engine_invalid_stage",
        "Choose distinct stage IDs and supported stage kinds.".into(),
    ))
}

fn validate_asset_names(
    shared: &[ResolvedStagedFile],
    inputs: &[ResolvedStagedFile],
    shards: &[ResolvedStageShard],
) -> Result<(), ApiError> {
    for index in 0..shards.len().max(1) {
        let mut paths = vec![
            "stage.py",
            "previous.json",
            "results.zarr",
            ".fullmag-tmp",
            "checkpoint.json",
        ];
        let shard = shards
            .get(index)
            .map(|s| s.input_files.as_slice())
            .unwrap_or_default();
        for file in shared.iter().chain(inputs).chain(shard) {
            let path = file.remote_rel_path.as_str();
            if path.len() > 200
                || paths.iter().any(|p| {
                    *p == path
                        || p.strip_prefix(path).is_some_and(|s| s.starts_with('/'))
                        || path.strip_prefix(*p).is_some_and(|s| s.starts_with('/'))
                })
            {
                return Err(bad_request(
                    "remote_engine_asset_collision",
                    format!("Duplicate, reserved, or too long engine input path '{path}'."),
                ));
            }
            paths.push(path);
        }
    }
    Ok(())
}

fn validate_gpu_partition(device: RequestedDevice, partition: Partition) -> Result<(), ApiError> {
    if device == RequestedDevice::Cpu && matches!(partition, Partition::Proxima) {
        return Err(bad_request(
            "microlab_cpu_partition_required",
            "Choose standard or proxima-cpu to reserve CPU only.".into(),
        ));
    }
    if device == RequestedDevice::Gpu && !matches!(partition, Partition::Proxima) {
        return Err(bad_request(
            "microlab_gpu_partition_required",
            "Forced GPU execution requires the 'proxima' GPU partition. CPU-only partitions ('proxima-cpu', 'standard') cannot silently satisfy GPU requests."
                .to_string(),
        ));
    }
    Ok(())
}

pub(super) fn minutes_to_slurm_hms(minutes: u32) -> String {
    let hours = minutes / 60;
    let mins = minutes % 60;
    format!("{hours:02}:{mins:02}:00")
}

fn handoff_plan(
    from: &str,
    source: EngineTarget,
    to: &str,
    target: EngineTarget,
    estimate: u64,
) -> StageHandoffPlan {
    let (direction, channel) = match (source.is_remote(), target.is_remote()) {
        (false, false) => (HandoffDirection::LocalToLocal, "Local project files"),
        (false, true) => (HandoffDirection::LocalToRemote, "SHA-256 verified upload"),
        (true, false) => (
            HandoffDirection::RemoteToLocal,
            "Complete verified local copy",
        ),
        (true, true) if source == EngineTarget::PcssReserved && source == target => (
            HandoffDirection::RemoteToRemoteSameWorker,
            "Verified local copy between executions",
        ),
        (true, true) => (
            HandoffDirection::RemoteToRemoteViaLocal,
            "Verified local copy and upload to the next allocation",
        ),
    };
    StageHandoffPlan {
        from_stage_id: from.to_string(),
        to_stage_id: to.to_string(),
        direction,
        transport_channel: channel.into(),
        artifacts: vec!["results.zarr/artifacts/m_final.json".into()],
        estimated_transfer_bytes: estimate,
        zero_home_bounce: !source.is_remote() && !target.is_remote(),
    }
}

fn build_run_detail(entry: &HybridRunEntry) -> Result<HybridRunDetail, ApiError> {
    let guard = entry.inner.lock().map_err(|_| coordinator_unavailable())?;
    Ok(HybridRunDetail {
        runner_id: entry.policy.runner_id,
        run_id: guard.run_id.clone(),
        name: guard.name.clone(),
        workspace_project_id: guard.workspace_project_id.clone(),
        project_id: entry.project_id,
        reservation_id: entry.reservation_id.clone(),
        status: guard.status,
        recovery: guard.recovery,
        transfer_mode: guard.transfer_mode,
        output_directory: entry.output_directory.to_string_lossy().into_owned(),
        stages: guard.stages.clone(),
        handoffs: guard.handoffs.clone(),
        created_at_ms: guard.created_at_ms,
        updated_at_ms: guard.updated_at_ms,
        ended_at_ms: guard.ended_at_ms,
    })
}

fn is_run_cancelled(entry: &HybridRunEntry) -> bool {
    entry
        .inner
        .lock()
        .map(|g| g.cancel_requested)
        .unwrap_or(true)
}

fn set_stage_status(
    entry: &HybridRunEntry,
    idx: usize,
    status: HybridStageStatus,
    started_at_ms: Option<u64>,
    ended_at_ms: Option<u64>,
) {
    if let Ok(mut guard) = entry.inner.lock() {
        let now = unix_time_ms();
        if let Some(st) = guard.stages.get_mut(idx) {
            st.status = status;
            if let Some(ts) = started_at_ms {
                st.started_at_ms = Some(ts);
            }
            if let Some(ts) = ended_at_ms {
                st.ended_at_ms = Some(ts);
            }
        }
        guard.updated_at_ms = now;
    }
}

fn write_stage_checkpoint(
    stage_dir: &Path,
    stage: &ResolvedHybridStage,
    resolved_execution: &serde_json::Value,
    output_files: &[PoolOutputFile],
) -> Result<String, String> {
    let payload = serde_json::json!({
        "schema": "fullmag.hybrid_stage_checkpoint.v1",
        "stage_index": stage.stage_index,
        "stage_id": stage.stage_id,
        "stage_kind": stage.stage_kind,
        "resolved_target": stage.resolved_target.as_str(),
        "script_sha256": stage.script_sha256,
        "resolved_execution": resolved_execution,
        "output_files": output_files,
        "completed_at_ms": unix_time_ms(),
    });
    let bytes = serde_json::to_vec_pretty(&payload).map_err(|e| e.to_string())?;
    write_result_atomic(stage_dir, "checkpoint.json", &bytes)
        .map_err(|e| format!("Failed to save verified stage checkpoint: {e}"))?;
    Ok(stage_dir
        .join("checkpoint.json")
        .to_string_lossy()
        .into_owned())
}

fn format_shard_err(err: ShardExecError) -> String {
    match err {
        ShardExecError::Transient(m) => m,
        ShardExecError::Deterministic { summary, .. }
        | ShardExecError::ExecutionLaneViolation { summary, .. } => summary,
        ShardExecError::Cancelled => "Hybrid run cancelled.".to_string(),
    }
}

fn prune_released_reservations(map: &mut HashMap<String, ReservedEngineLease>) {
    let mut stale: Vec<(u64, String)> = map
        .iter()
        .filter(|(_, r)| {
            matches!(
                r.status,
                ReservationStatus::Released | ReservationStatus::Failed
            )
        })
        .map(|(id, r)| (r.updated_at_ms, id.clone()))
        .collect();
    stale.sort_by_key(|(ts, _)| *ts);
    for (_, id) in stale.into_iter().take(16) {
        map.remove(&id);
    }
}

fn prune_terminal_runs(map: &mut HashMap<String, Arc<HybridRunEntry>>) {
    let mut stale: Vec<(u64, String)> = map
        .iter()
        .filter_map(|(id, entry)| {
            if !entry.attempts.lock().ok()?.is_empty() {
                return None;
            }
            let guard = entry.inner.lock().ok()?;
            (!guard.blocks_new_compute()).then_some((guard.updated_at_ms, id.clone()))
        })
        .collect();
    stale.sort_by_key(|(ts, _)| *ts);
    for (_, id) in stale.into_iter().take(16) {
        map.remove(&id);
    }
}

fn resolve_durable_state_file() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("FULLMAG_WORKSPACE_STATE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        return Some(dir.join("microlab").join(STATE_FILE_NAME));
    }
    if Path::new("/user-data").is_dir() {
        return Some(
            PathBuf::from("/user-data")
                .join("microlab")
                .join(STATE_FILE_NAME),
        );
    }
    fullmag_workspace::state_dir()
        .ok()
        .map(|d| d.join("microlab").join(STATE_FILE_NAME))
}

fn load_persisted_state(path: &Path) -> Option<PersistedCoordinatorState> {
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn bad_request(code: &'static str, message: String) -> ApiError {
    ApiError::with_status_and_code(StatusCode::BAD_REQUEST, code, message)
}

fn coordinator_unavailable() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::INTERNAL_SERVER_ERROR,
        "remote_engine_unavailable",
        "Remote Engine coordinator state is unavailable.",
    )
}

// ---------------------------------------------------------------------------
// Unit & Integration Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::super::pools::SubmissionError;
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::Request,
        Router,
    };
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use tower::ServiceExt;

    include!("remote_engine/live_test.rs");

    struct FakeDriver {
        next_task_id: AtomicU64,
        lose_submission: std::sync::atomic::AtomicBool,
        lose_release: std::sync::atomic::AtomicBool,
        cancelled_tasks: Mutex<Vec<u64>>,
        worker_url: String,
        worker_token: String,
        http_client: reqwest::Client,
    }

    impl FakeDriver {
        fn new(worker_url: String) -> Self {
            Self {
                next_task_id: AtomicU64::new(700),
                lose_submission: std::sync::atomic::AtomicBool::new(false),
                lose_release: std::sync::atomic::AtomicBool::new(false),
                cancelled_tasks: Mutex::new(Vec::new()),
                worker_url,
                worker_token: "test_worker_token_0123456789abcdef0123456789".to_string(),
                http_client: reqwest::Client::builder().no_proxy().build().unwrap(),
            }
        }
    }

    impl PoolControlDriver for FakeDriver {
        fn enqueue_worker<'a>(
            &'a self,
            _access_token: &'a str,
            _project_id: Option<u64>,
            _name: &'a str,
            _partition: Partition,
            _num_cpus: u32,
            _memory_gb: u32,
            _time_limit: &'a str,
            _request_id: Uuid,
        ) -> super::super::BoxFuture<'a, Result<u64, SubmissionError>> {
            let id = self.next_task_id.fetch_add(1, Ordering::SeqCst);
            if self.lose_submission.swap(false, Ordering::SeqCst) {
                return Box::pin(async move {
                    Err(SubmissionError {
                        message: "Admission response lost".into(),
                        unresolved: Some(serde_json::json!({"recovered":id})),
                    })
                });
            }
            Box::pin(async move { Ok(id) })
        }

        fn resolve_worker<'a>(
            &'a self,
            _: &'a str,
            body: &'a serde_json::Value,
        ) -> super::super::BoxFuture<'a, Result<Option<u64>, String>> {
            Box::pin(async move { Ok(body["recovered"].as_u64()) })
        }

        fn connect_worker<'a>(
            &'a self,
            _access_token: &'a str,
            _username: &'a str,
            _task_id: u64,
        ) -> super::super::BoxFuture<'a, Result<WorkerGrant, String>> {
            let grant = WorkerGrant {
                ready: true,
                base_url: self.worker_url.clone(),
                token: self.worker_token.clone(),
            };
            Box::pin(async move { Ok(grant) })
        }

        fn cancel_worker<'a>(
            &'a self,
            _access_token: &'a str,
            _user_id: i64,
            task_id: u64,
        ) -> super::super::BoxFuture<'a, Result<(), String>> {
            if self.lose_release.swap(false, Ordering::SeqCst) {
                return Box::pin(async { Err("lost release".into()) });
            }
            self.cancelled_tasks.lock().unwrap().push(task_id);
            Box::pin(async { Ok(()) })
        }

        fn worker_http_client(&self) -> Result<&reqwest::Client, String> {
            Ok(&self.http_client)
        }

        fn validate_worker_url(&self, _base_url: &str, _username: &str, _task_id: u64) -> bool {
            true
        }
    }

    struct StubAuth {
        expires_at_ms: u64,
    }

    impl super::super::MicroLabAuthenticator for StubAuth {
        fn cli_login<'a>(
            &'a self,
            _cli_token: &'a str,
        ) -> super::super::BoxFuture<
            'a,
            Result<super::super::UpstreamToken, super::super::UpstreamError>,
        > {
            let exp = self.expires_at_ms;
            Box::pin(async move {
                Ok(super::super::UpstreamToken {
                    access_token: "fresh-jwt-token".to_string(),
                    expires_at_ms: exp,
                })
            })
        }

        fn current_user<'a>(
            &'a self,
            _access_token: &'a str,
        ) -> super::super::BoxFuture<
            'a,
            Result<super::super::MicroLabUser, super::super::UpstreamError>,
        > {
            Box::pin(async {
                Ok(super::super::MicroLabUser {
                    id: 42,
                    username: "mzelent".to_string(),
                    is_active: true,
                    requires_two_fa_setup: false,
                })
            })
        }

        fn active_jobs_page<'a>(
            &'a self,
            _access_token: &'a str,
            _skip: usize,
            _limit: usize,
        ) -> super::super::BoxFuture<
            'a,
            Result<workspace::ActiveJobsPage, super::super::UpstreamError>,
        > {
            Box::pin(async { Err(super::super::UpstreamError::InvalidResponse) })
        }

        fn active_tasks_page<'a>(
            &'a self,
            _access_token: &'a str,
            _page: usize,
            _page_size: usize,
        ) -> super::super::BoxFuture<
            'a,
            Result<workspace::ActiveTasksPage, super::super::UpstreamError>,
        > {
            Box::pin(async { Err(super::super::UpstreamError::InvalidResponse) })
        }
    }

    #[test]
    fn canonical_catalog_exhaustively_covers_study_primitive_stage_kind() {
        let catalog = canonical_stage_catalog();
        assert_eq!(catalog.compute_stages.len(), 19);
        assert_eq!(catalog.pipeline_input_nodes.len(), 14);
        assert_eq!(catalog.groups.len(), 4);

        let compute_set: HashSet<&str> = catalog
            .compute_stages
            .iter()
            .map(|c| c.stage_kind)
            .collect();
        let config_set: HashSet<&str> = catalog
            .pipeline_input_nodes
            .iter()
            .map(|n| n.stage_kind)
            .collect();
        assert_eq!(compute_set.len(), 19, "Duplicate compute stage kinds");
        assert_eq!(config_set.len(), 14, "Duplicate pipeline input nodes");
        assert!(
            compute_set.is_disjoint(&config_set),
            "Compute stage and pipeline config node sets must be disjoint"
        );

        for kind in fullmag_authoring::StudyPrimitiveStageKind::ALL {
            let serialized = serde_json::to_value(kind).unwrap();
            let key = serialized.as_str().unwrap();
            assert!(
                compute_set.contains(key) || config_set.contains(key),
                "StudyPrimitiveStageKind::{kind:?} ('{key}') is missing from ComputeStageRoutingCatalog"
            );
        }
    }

    #[test]
    fn policy_enforces_gpu_fail_closed_and_reserved_duration_bounds() {
        let mut policy = RemoteEnginePolicy::default();
        assert_eq!(policy.pcss_defaults.requested_device, RequestedDevice::Gpu);
        assert_eq!(policy.pcss_defaults.num_cpus, MIN_PCSS_CPUS);
        assert_eq!(policy.pcss_defaults.memory_gb, MIN_PCSS_MEMORY_GB);
        assert!(policy.validate().is_ok());

        // Persisted settings remain readable. The allocation boundary enforces the new floor.
        let mut legacy_policy = RemoteEnginePolicy::default();
        legacy_policy.pcss_defaults.num_cpus = 4;
        legacy_policy.pcss_defaults.memory_gb = 1;
        assert!(legacy_policy.validate().is_ok());

        // Forced GPU on CPU partition must fail closed.
        policy.pcss_defaults.requested_device = RequestedDevice::Gpu;
        policy.pcss_defaults.partition = Partition::ProximaCpu;
        let err = policy.validate().unwrap_err();
        assert_eq!(err.code.as_deref(), Some("microlab_gpu_partition_required"));

        // Fix partition, test duration below 30m and above 7d (10080m).
        policy.pcss_defaults.partition = Partition::Proxima;
        policy.pcss_defaults.reserved_duration_minutes = 15;
        assert_eq!(
            policy.validate().unwrap_err().code.as_deref(),
            Some("remote_engine_invalid_duration")
        );
        policy.pcss_defaults.reserved_duration_minutes = 10_081;
        assert_eq!(
            policy.validate().unwrap_err().code.as_deref(),
            Some("remote_engine_invalid_duration")
        );
        policy.pcss_defaults.reserved_duration_minutes = 10_080;
        assert!(policy.validate().is_ok());
        assert_eq!(minutes_to_slurm_hms(30), "00:30:00");
        assert_eq!(minutes_to_slurm_hms(10_080), "168:00:00");
    }

    #[tokio::test]
    async fn temporary_engine_reconciles_lost_ack_without_resubmitting_or_reusing_stale_inputs() {
        let tmp = tempfile::tempdir().unwrap();
        let state_file = tmp.path().join("remote-engine-v1.json");
        let upload_count = Arc::new(AtomicUsize::new(0));
        let upload_count_srv = Arc::clone(&upload_count);

        let acks = Arc::new(AtomicUsize::new(0));
        let ack_count = Arc::clone(&acks);
        let solves = Arc::new(Mutex::new(HashMap::new()));
        let worker_runs = Arc::clone(&solves);
        let worker_router = Router::new().fallback(move |request: Request<Body>| {
            let uploads = Arc::clone(&upload_count_srv);
            let runs = Arc::clone(&worker_runs);
            let acks = Arc::clone(&ack_count);
            async move {
                use axum::response::IntoResponse;
                use serde_json::json;
                assert_eq!(request.headers()[header::AUTHORIZATION], "Bearer test_worker_token_0123456789abcdef0123456789");
                let path = request.uri().path().to_owned();
                if path == "/healthz" {
                    return Json(json!({"ok":true,"engine_protocol":1,"device":"gpu"})).into_response();
                }
                let parts: Vec<_> = path.strip_prefix("/v2/engine/").unwrap().split('/').collect();
                let id = parts[0].to_owned();
                match parts[1] {
                    "input" => {
                        let bytes = to_bytes(request.into_body(),65536).await.unwrap();
                        assert_eq!(sha256_hex(&bytes),parts[2]);
                        uploads.fetch_add(1,Ordering::SeqCst);
                        Json(json!({"sha256":parts[2],"size":bytes.len()})).into_response()
                    }
                    "solve" => {
                        assert_eq!(parts[3],"gpu");
                        let report = json!({"schema":"fullmag.run_manifest.v1","source":{"sha256":parts[2]},
                            "status":"completed","resolved":{"device":"gpu","backend":"fem"},"run_id":id}).to_string();
                        assert!(runs.lock().unwrap().insert(id.clone(),report).is_none());
                        Json(json!({"id":id})).into_response()
                    }
                    "manifest" | "file" | "ack" => {
                        let report = runs.lock().unwrap()[&id].clone();
                        let files = vec![PoolOutputFile {path:"results.zarr/fullmag-run.json".into(),
                            size:report.len() as u64,sha256:Some(sha256_hex(report.as_bytes()))}];
                        let digest = sha256_hex(&serde_json::to_vec(&files).unwrap());
                        if parts[1] == "manifest" {
                            Json(json!({"id":id,"count":1,"digest":digest,"files":files,"state":"completed"})).into_response()
                        } else if parts[1] == "file" {
                            report.into_response()
                        } else {
                            assert_eq!(parts[2],digest);
                            if acks.fetch_add(1,Ordering::SeqCst) == 0 {return StatusCode::BAD_GATEWAY.into_response();}
                            Json(json!({"removed":true,"digest":digest})).into_response()
                        }
                    }
                    _ => panic!("unexpected operation"),
                }
            }
        });

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, worker_router).await.unwrap();
        });

        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(StubAuth {
            expires_at_ms: unix_time_ms() + 3_600_000,
        })));
        let login = sessions
            .create("cli_valid_token_0123456789abcdef")
            .await
            .unwrap();
        let driver = Arc::new(FakeDriver::new(format!("http://{addr}")));
        let coord = Arc::new(HybridEngineCoordinator::for_tests(
            sessions,
            driver.clone(),
            PoolFsPolicy::for_tests(vec![tmp.path().to_path_buf()]),
            PoolTimingConfig {
                connect_poll_interval: Duration::from_millis(10),
                max_connect_polls: 10,
                command_initial_poll: Duration::from_millis(5),
                command_max_poll: Duration::from_millis(10),
                max_command_polls: 20,
            },
            Some(state_file.clone()),
            true,
        ));
        let r = routes::<()>(Arc::clone(&coord));
        let app = Router::new()
            .route("/catalog", r.catalog)
            .route("/state", r.state)
            .route("/policy", r.policy)
            .route("/reservations", r.reservations)
            .route(
                "/reservations/:reservation_id/control",
                r.reservation_control,
            )
            .route("/plan", r.plan)
            .route("/runs", r.runs)
            .route("/runs/:run_id", r.run_detail)
            .route("/runs/:run_id/control", r.run_control);

        // 1. Update policy to hybrid (mesh/relax local, run reserved, eigenmodes per_compute).
        let mut policy = RemoteEnginePolicy::default();
        policy.pcss_defaults.project_id = Some(9);
        policy
            .stage_kind_routes
            .insert("run".to_string(), EngineTarget::PcssReserved);
        policy
            .stage_kind_routes
            .insert("eigenmodes".to_string(), EngineTarget::PcssPerCompute);
        let put_resp = app
            .clone()
            .oneshot(
                Request::put("/policy")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(super::super::SESSION_HEADER, &login.session_handle)
                    .body(Body::from(serde_json::to_string(&policy).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_resp.status(), StatusCode::OK);
        assert!(
            state_file.exists(),
            "Policy must persist atomically to host state file"
        );

        // 1b. Reject undersized PCSS reservations locally before hitting MicroLab.
        let low_cpu_resp = app
            .clone()
            .oneshot(
                Request::post("/reservations")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(super::super::SESSION_HEADER, &login.session_handle)
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Too Few CPUs",
                            "project_id": 9,
                            "partition": "proxima",
                            "requested_device": "gpu",
                            "num_cpus": 2,
                            "memory_gb": 16,
                            "duration_minutes": 60
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(low_cpu_resp.status(), StatusCode::BAD_REQUEST);

        let low_memory_resp = app
            .clone()
            .oneshot(
                Request::post("/reservations")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(super::super::SESSION_HEADER, &login.session_handle)
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Too Little Memory",
                            "project_id": 9,
                            "partition": "proxima",
                            "requested_device": "gpu",
                            "num_cpus": 10,
                            "memory_gb": 23,
                            "duration_minutes": 60
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(low_memory_resp.status(), StatusCode::BAD_REQUEST);

        // 2. Allocate 3-day (4320m) Reserved Engine — verify multi-day JWT warning since no host token saved.
        let res_resp = app
            .clone()
            .oneshot(
                Request::post("/reservations")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(super::super::SESSION_HEADER, &login.session_handle)
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Antidot GPU Reserve",
                            "project_id": 9,
                            "workspace_project_id": "proj-antidot",
                            "partition": "proxima",
                            "requested_device": "gpu",
                            "num_cpus": 10,
                            "memory_gb": 24,
                            "duration_minutes": 4320,
                            "idle_auto_release_minutes": 60
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_resp.status(), StatusCode::CREATED);
        let res_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(res_resp.into_body(), 16_384).await.unwrap()).unwrap();
        let res_id = res_json["reservation_id"].as_str().unwrap().to_string();
        assert_eq!(res_json["time_limit"], "72:00:00");
        assert!(!res_json["warnings"].as_array().unwrap().is_empty());

        // Give background startup monitor a moment to reach Ready.
        tokio::time::sleep(Duration::from_millis(80)).await;

        // 3. Plan a 3-stage hybrid DAG: mesh (Local) -> run (PCSS Reserved) -> eigenmodes (PCSS Per-Compute).
        let plan_resp = app
            .clone()
            .oneshot(
                Request::post("/plan")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(super::super::SESSION_HEADER, &login.session_handle)
                    .body(Body::from(
                        serde_json::json!({
                            "workspace_project_id": "proj-antidot",
                            "reservation_id": res_id,
                            "stages": [
                                {"stage_id": "s_mesh", "label": "FEM Mesh", "stage_kind": "mesh", "estimated_output_bytes": 20},
                                {"stage_id": "s_run", "label": "Pulse LLG", "stage_kind": "run", "estimated_output_bytes": 100,
                                 "input_asset_sha256s": ["a".repeat(64)]},
                                {"stage_id": "s_eig", "label": "Eigenmodes", "stage_kind": "eigenmodes", "sweep_points": 12,
                                 "estimated_output_bytes": 5}
                            ]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(plan_resp.status(), StatusCode::OK);
        let plan_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(plan_resp.into_body(), 32_768).await.unwrap())
                .unwrap();
        assert_eq!(plan_json["ready"], true);
        assert!(plan_json["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message.as_str().unwrap().contains("exclude input assets")));
        assert_eq!(plan_json["cache_saved_bytes"], 0);
        assert_eq!(plan_json["total_estimated_upload_bytes"], 120);
        assert_eq!(plan_json["total_estimated_download_bytes"], 105);
        for bad in [
            serde_json::json!({"stage_id":"a","label":"A","stage_kind":"invalid"}),
            serde_json::json!({"stage_id":"s_mesh","label":"A","stage_kind":"run"}),
            serde_json::json!({"stage_id":"a","label":"A","stage_kind":"run","sweep_points":0}),
            serde_json::json!({"stage_id":"a","label":"A","stage_kind":"run","input_asset_sha256s":["invalid"]}),
        ] {
            let req = Request::post("/plan")
                .header(header::CONTENT_TYPE, "application/json")
                .header(super::super::SESSION_HEADER, &login.session_handle)
                .body(Body::from(
                    serde_json::json!({"stages":[
                        {"stage_id":"s_mesh","label":"Mesh","stage_kind":"mesh"}, bad,
                    ]})
                    .to_string(),
                ))
                .unwrap();
            assert_eq!(
                app.clone().oneshot(req).await.unwrap().status(),
                StatusCode::BAD_REQUEST
            );
        }
        assert_eq!(plan_json["stages"][0]["resolved_target"], "local");
        assert_eq!(plan_json["stages"][1]["resolved_target"], "pcss_reserved");
        assert_eq!(
            plan_json["stages"][2]["resolved_target"],
            "pcss_per_compute"
        );
        assert_eq!(plan_json["stages"][2]["planned_workers"], 4);
        assert_eq!(plan_json["handoffs"][0]["direction"], "local_to_remote");
        assert_eq!(
            plan_json["handoffs"][1]["direction"],
            "remote_to_remote_via_local"
        );
        assert_eq!(plan_json["handoffs"][1]["zero_home_bounce"], false);

        // Unscoped preloading must not claim assets survive a new worker or scratch leaf.
        let before_uploads = upload_count.load(Ordering::SeqCst);
        for _ in 0..2 {
            let sync_resp = app
                .clone()
                .oneshot(
                    Request::post(format!("/reservations/{res_id}/control"))
                        .header(header::CONTENT_TYPE, "application/json")
                        .header(super::super::SESSION_HEADER, &login.session_handle)
                        .body(Body::from(
                            serde_json::json!({
                                "action": "sync_assets",
                                "assets": [{
                                    "remote_name": "mesh/antidot.msh",
                                    "content_utf8": "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n"
                                }]
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(sync_resp.status(), StatusCode::BAD_REQUEST);
        }
        assert_eq!(upload_count.load(Ordering::SeqCst), before_uploads,);
        let run = |project, kind: &str| {
            Request::post("/runs")
            .header(header::CONTENT_TYPE, "application/json")
            .header(super::super::SESSION_HEADER, &login.session_handle)
            .body(Body::from(serde_json::json!({
                "name":"Test", "project_id":project, "reservation_id":res_id,
                "stages":[{"stage_id":"a","label":"A","stage_kind":kind,"script_source":"pass"}]
            }).to_string())).unwrap()
        };
        assert_eq!(
            app.clone().oneshot(run(10, "run")).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            app.clone().oneshot(run(9, "mesh")).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        // Verify two independent headless scripts, reserved and per-compute.
        let run_resp = app
            .clone()
            .oneshot(
                Request::post("/runs")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(super::super::SESSION_HEADER, &login.session_handle)
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Antidot Hybrid Run",
                            "workspace_project_id": "proj-antidot",
                            "project_id": 9,
                            "reservation_id": res_id,
                            "shared_assets": [{
                                "remote_name": "mesh/antidot.msh",
                                "content_utf8": "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n"
                            }],
                            "stages": [
                                {"stage_id": "s_run", "label": "Pulse LLG", "stage_kind": "run", "script_source": "import fullmag as fm\n# run"},
                                {"stage_id": "s_eig", "label": "Eigenmodes", "stage_kind": "eigenmodes", "script_source": "import fullmag as fm\n# eigen"}
                            ]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(run_resp.status(), StatusCode::CREATED);
        let run_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(run_resp.into_body(), 32_768).await.unwrap()).unwrap();
        let run_id = run_json["run_id"].as_str().unwrap().to_string();

        assert_eq!(run_json["handoffs"], serde_json::json!([]));

        // The worker has already removed the first copy but the HTTP ack was lost.
        driver.lose_release.store(true, Ordering::SeqCst);
        let mut resumed = 0;
        let mut final_run = serde_json::Value::Null;
        for _ in 0..200 {
            let poll = app
                .clone()
                .oneshot(
                    Request::get(format!("/runs/{run_id}"))
                        .header(super::super::SESSION_HEADER, &login.session_handle)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            final_run =
                serde_json::from_slice(&to_bytes(poll.into_body(), 32_768).await.unwrap()).unwrap();
            if final_run["status"] == "failed" && resumed < 2 {
                assert_eq!(final_run["recovery"], "resume_or_stop");
                assert!(coord.inner.lock().unwrap().runs[&run_id]
                    .inner
                    .lock()
                    .unwrap()
                    .blocks_new_compute());
                assert_eq!(solves.lock().unwrap().len(), 1 + resumed, "{final_run}");
                assert_eq!(acks.load(Ordering::SeqCst), 1 + 2 * resumed, "{final_run}");
                if resumed == 1 {
                    assert!(final_run["stages"][1]["error_summary"]
                        .as_str()
                        .unwrap()
                        .contains("release unconfirmed"));
                }
                assert!(driver.cancelled_tasks.lock().unwrap().is_empty());
                let response = app
                    .clone()
                    .oneshot(
                        Request::post(format!("/runs/{run_id}/control"))
                            .header(header::CONTENT_TYPE, "application/json")
                            .header(super::super::SESSION_HEADER, &login.session_handle)
                            .body(Body::from(r#"{"action":"resume_from_failed_stage"}"#))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert!(response.status().is_success());
                resumed += 1;
                continue;
            }
            if final_run["status"] == "completed" || final_run["status"] == "failed" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(final_run["status"], "completed", "Run output: {final_run}");
        assert_eq!(final_run["stages"][0]["status"], "completed");
        assert_eq!(final_run["stages"][1]["status"], "completed");
        assert_eq!(resumed, 2);
        assert!(final_run.get("recovery").is_none());
        assert!(!coord.inner.lock().unwrap().runs[&run_id]
            .inner
            .lock()
            .unwrap()
            .blocks_new_compute());
        assert_eq!(solves.lock().unwrap().len(), 2);
        assert_eq!(acks.load(Ordering::SeqCst), 3);
        assert_eq!(upload_count.load(Ordering::SeqCst), 4);
        assert_eq!(final_run["stages"][1]["cache_hits"], 0);
        for stage in final_run["stages"].as_array().unwrap() {
            assert!(Path::new(stage["checkpoint_path"].as_str().unwrap()).is_file());
        }

        // Ephemeral per-compute worker (task 701) must be released automatically, while reserved (700) stays live!
        {
            let cancelled = driver.cancelled_tasks.lock().unwrap();
            assert!(
                cancelled.contains(&701),
                "Per-compute worker must be released automatically"
            );
            assert!(
                !cancelled.contains(&700),
                "Reserved worker must stay warm after run"
            );
        }

        // 6. Explicitly release Reserved Engine -> Slurm task 700 cancelled.
        let rel_resp = app
            .clone()
            .oneshot(
                Request::post(format!("/reservations/{res_id}/control"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(super::super::SESSION_HEADER, &login.session_handle)
                    .body(Body::from(r#"{"action":"release"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rel_resp.status(), StatusCode::OK);
        assert!(driver.cancelled_tasks.lock().unwrap().contains(&700));

        // A dropped enqueue response must not strand the task or allow a
        // duplicate allocation. Resume recovers it. Stop performs reads only.
        for (task, action, expected) in [
            (702u64, "resume_from_failed_stage", "completed"),
            (703, "cancel", "cancelled"),
        ] {
            driver.lose_submission.store(true, Ordering::SeqCst);
            let request = Request::post("/runs")
                .header(header::CONTENT_TYPE, "application/json")
                .header(super::super::SESSION_HEADER, &login.session_handle)
                .body(Body::from(serde_json::json!({
                    "name":"lost reply", "project_id":9,
                    "stages":[{"stage_id":"lost","label":"A","stage_kind":"eigenmodes","script_source":"import fullmag as fm\n# eigen"}]
                }).to_string())).unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            let created: serde_json::Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 32_768).await.unwrap())
                    .unwrap();
            let id = created["run_id"]
                .as_str()
                .unwrap_or_else(|| panic!("{created}"));
            let headers = |req: axum::http::request::Builder| {
                req.header(super::super::SESSION_HEADER, &login.session_handle)
            };
            let mut controlled = false;
            let mut last = serde_json::Value::Null;
            for _ in 0..200 {
                let read = headers(Request::get(format!("/runs/{id}")))
                    .body(Body::empty())
                    .unwrap();
                let reply = app.clone().oneshot(read).await.unwrap();
                last = serde_json::from_slice(&to_bytes(reply.into_body(), 32_768).await.unwrap())
                    .unwrap();
                if last["status"] == expected {
                    break;
                }
                if last["status"] == "failed" && !controlled {
                    assert_eq!(last["recovery"], "resume_or_stop", "{last}");
                    let call = headers(Request::post(format!("/runs/{id}/control")))
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(serde_json::json!({"action":action}).to_string()))
                        .unwrap();
                    assert!(app
                        .clone()
                        .oneshot(call)
                        .await
                        .unwrap()
                        .status()
                        .is_success());
                    controlled = true;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(controlled);
            assert_eq!(last["status"], expected, "{last}");
            assert_eq!(
                last["stages"][0]["worker_task_ids"],
                serde_json::json!([task])
            );
            assert_eq!(driver.next_task_id.load(Ordering::SeqCst), task + 1);
            assert!(driver.cancelled_tasks.lock().unwrap().contains(&task));
        }
    }
}
