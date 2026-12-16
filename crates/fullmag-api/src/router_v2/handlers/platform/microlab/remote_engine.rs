//! Hybrid Local-UI + Remote PCSS Compute ("Remote Engine") coordinator.
//!
//! Keeps local Control Room authoring, 3D viewport, geometry, materials, and `.fms`
//! projects responsive while dispatching chosen compute stages to PCSS/MicroLab:
//! - **PCSS Reserved Engine (`30 min – 7 days`, `00:30:00` – `168:00:00`)**: warm
//!   `mode: "remote-controlled"` daemon, attachable across `.fms` projects, with
//!   SHA-256 delta-sync cache, idle auto-release guard, and silent multi-day JWT
//!   refresh from the encrypted local host vault.
//! - **PCSS Per-Compute / Pool**: immutable snapshot per compute, parallel `N`-worker
//!   pools for `supports_pool` stages, zero idle grant billing, immediate Slurm release.
//! - **Full 19-Stage Canonical Catalog**: schema-driven directly from Fullmag's
//!   canonical compute stages + `StudyPrimitiveStageKind::ALL`.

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
        bind_worker_script, collect_worker_outputs, ensure_worker_success, infer_script_backend,
        is_valid_slurm_time_limit, parse_worker_json, resolve_staged_files, sanitize_worker_label,
        send_worker_request, sha256_hex, upload_verified_file, write_confined_output_atomic,
        FailurePolicy, PoolControlDriver, PoolFsPolicy, PoolInputFile, PoolOutputFile,
        PoolTimingConfig, RequestedDevice, ReqwestPoolControlDriver, ResolvedStagedFile,
        ShardExecError, WorkerGrant, MAX_SCRIPT_BYTES, SESSION_SCOPE_HEADER,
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
    30,     // 30m
    60,     // 1h
    120,    // 2h
    240,    // 4h
    480,    // 8h
    720,    // 12h
    1440,   // 24h (1d)
    4320,   // 72h (3d)
    10080,  // 168h (7d)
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
}

impl EngineTarget {
    fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::PcssReserved => "pcss_reserved",
            Self::PcssPerCompute => "pcss_per_compute",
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
            num_cpus: 8,
            memory_gb: 32,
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
    pub(super) default_target: EngineTarget,
    pub(super) local_lane: LocalExecutionLane,
    pub(super) transfer_mode: TransferMode,
    pub(super) stage_kind_routes: BTreeMap<String, EngineTarget>,
    pub(super) stage_overrides: BTreeMap<String, EngineTarget>,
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
            default_target: EngineTarget::Local,
            local_lane: LocalExecutionLane::Auto,
            transfer_mode: TransferMode::SmartSync,
            stage_kind_routes,
            stage_overrides: BTreeMap::new(),
            pcss_defaults: PcssEngineDefaults::default(),
        }
    }
}

impl RemoteEnginePolicy {
    fn validate(&self) -> Result<(), ApiError> {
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
        if p.num_cpus == 0 || p.num_cpus > 256 {
            return Err(bad_request(
                "remote_engine_invalid_cpus",
                "num_cpus must be between 1 and 256.".to_string(),
            ));
        }
        if p.memory_gb == 0 || p.memory_gb > 2048 {
            return Err(bad_request(
                "remote_engine_invalid_memory",
                "memory_gb must be between 1 and 2048.".to_string(),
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
        if !is_valid_slurm_time_limit(&p.per_compute_time_limit) {
            return Err(bad_request(
                "remote_engine_invalid_time_limit",
                "per_compute_time_limit must be formatted as HH:MM:SS or D-HH:MM:SS.".to_string(),
            ));
        }
        validate_gpu_partition(p.requested_device, p.partition)?;
        Ok(())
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
            override_lines.push(format!(
                "        {:?}: \"{}\",",
                stage_id,
                target.as_str()
            ));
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

# Opt-in MicroLab PCSS Remote Engine (fails closed if MicroLab is disabled or signed out)
with fm.remote_engine(
    routing=routing,
    partition="{partition_str}",
    device="{device}",
    num_cpus={num_cpus},
    memory_gb={memory_gb},
    reserved_duration="{duration_hms}",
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
    #[serde(skip_serializing)]
    #[serde(default)]
    pub(super) owner_username: String,
    pub(super) name: String,
    pub(super) project_id: u64,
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
    /// SHA-256 digests already uploaded to this warm worker (never contains secrets).
    #[serde(skip_serializing)]
    #[serde(default)]
    pub(super) cached_sha256_by_path: BTreeMap<String, (String, u64)>,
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
    Completed,
    Failed,
    Cancelled,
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
    pub(super) run_id: String,
    pub(super) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) workspace_project_id: Option<String>,
    pub(super) status: HybridRunStatus,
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
    RemoteToRemoteLustreCas,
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
    pub(super) run_id: String,
    pub(super) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) workspace_project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) project_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reservation_id: Option<String>,
    pub(super) status: HybridRunStatus,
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
    name: String,
    project_id: u64,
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
    stages: Vec<HybridStageRunInput>,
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
    schema_version: String,
    policy: RemoteEnginePolicy,
    reservations: Vec<ReservedEngineLease>,
    cache_stats: CacheStats,
}

#[derive(Clone)]
struct ResolvedHybridStage {
    stage_index: usize,
    stage_id: String,
    label: String,
    stage_kind: String,
    resolved_target: EngineTarget,
    planned_workers: usize,
    script_source: String,
    script_sha256: String,
    backend_hint: &'static str,
    input_files: Vec<ResolvedStagedFile>,
    shards: Vec<ResolvedStageShard>,
}

#[derive(Clone)]
struct ResolvedStageShard {
    shard_id: String,
    label: String,
    script_source: String,
    script_sha256: String,
    backend_hint: &'static str,
    input_files: Vec<ResolvedStagedFile>,
}

struct HybridRunEntry {
    owner_id: i64,
    username: String,
    session_handle: String,
    access_token: String,
    project_id: Option<u64>,
    reservation_id: Option<String>,
    output_directory: PathBuf,
    shared_files: Vec<ResolvedStagedFile>,
    resolved_stages: Vec<ResolvedHybridStage>,
    inner: Mutex<HybridRunInner>,
    notify: Notify,
}

struct HybridRunInner {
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
}

impl HybridRunInner {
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
            run_id: self.run_id.clone(),
            name: self.name.clone(),
            workspace_project_id: self.workspace_project_id.clone(),
            status: self.status,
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
    policy: RemoteEnginePolicy,
    reservations: HashMap<String, ReservedEngineLease>,
    /// Live worker connection grants kept strictly in RAM (never serialized to disk/JSON).
    live_grants: HashMap<String, WorkerGrant>,
    cache_stats: CacheStats,
    runs: HashMap<String, Arc<HybridRunEntry>>,
}

pub(super) struct HybridEngineCoordinator {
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
            Arc::new(ReqwestPoolControlDriver::new()),
            PoolFsPolicy::from_env(),
            PoolTimingConfig::default(),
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
                schema_version: REMOTE_ENGINE_SCHEMA_VERSION.to_string(),
                policy: RemoteEnginePolicy::default(),
                reservations: Vec::new(),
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

        let mut reservations = HashMap::new();
        for mut lease in persisted.reservations {
            // Re-attachable live leases survive backend restart as Detached until refreshed.
            if lease.status == ReservationStatus::Busy {
                lease.status = ReservationStatus::Detached;
            }
            reservations.insert(lease.reservation_id.clone(), lease);
        }

        Self {
            sessions,
            driver,
            fs_policy,
            timings,
            state_file_path,
            local_mode_override,
            inner: Mutex::new(CoordinatorInner {
                policy,
                reservations,
                live_grants: HashMap::new(),
                cache_stats: persisted.cache_stats,
                runs: HashMap::new(),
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
        let Some(ref path) = self.state_file_path else {
            return;
        };
        let Some(parent) = path.parent() else {
            return;
        };
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            return;
        };
        let snapshot = PersistedCoordinatorState {
            schema_version: REMOTE_ENGINE_SCHEMA_VERSION.to_string(),
            policy: guard.policy.clone(),
            reservations: guard.reservations.values().cloned().collect(),
            cache_stats: guard.cache_stats.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&snapshot) {
            let _ = write_confined_output_atomic(parent, file_name, &bytes);
        }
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
                multi_day_safe: host_token_saved,
            },
        )
    }

    async fn get_state(&self, headers: &HeaderMap) -> Result<RemoteEngineStateResponse, ApiError> {
        self.require_local_deployment()?;
        let (auth, auth_preflight) = self.resolve_optional_auth(headers).await;
        let owner_id = auth.as_ref().map(|(id, _, _, _)| *id);

        let guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
        let mut reservations: Vec<ReservedEngineLease> = guard
            .reservations
            .values()
            .filter(|r| match owner_id {
                Some(uid) => r.owner_id == 0 || r.owner_id == uid,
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

        Ok(RemoteEngineStateResponse {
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

        {
            let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            guard.policy = policy;
            self.persist_locked(&guard);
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
        if req.project_id == 0 {
            return Err(bad_request(
                "remote_engine_invalid_project",
                "A valid MicroLab project_id >= 1 is required.".to_string(),
            ));
        }
        if req.num_cpus == 0 || req.num_cpus > 256 || req.memory_gb == 0 || req.memory_gb > 2048 {
            return Err(bad_request(
                "remote_engine_invalid_resources",
                "num_cpus (1..=256) and memory_gb (1..=2048) must be within bounds.".to_string(),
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
        let reservation_id = Uuid::new_v4().to_string();
        let request_id = format!("res-{}", &reservation_id[..8]);
        let worker_name = format!(
            "{}-engine",
            sanitize_worker_label(name)
        );
        let host_token_saved = self.sessions.vault.has_saved_token();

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
                &request_id,
            )
            .await
            .map_err(|err| {
                ApiError::with_status_and_code(
                    StatusCode::BAD_GATEWAY,
                    "remote_engine_enqueue_failed",
                    workspace::redact_and_truncate(Some(err), 256)
                        .unwrap_or_else(|| "Failed to reserve PCSS worker.".to_string()),
                )
            })?;

        let now = unix_time_ms();
        let expires_at_ms = now.saturating_add(u64::from(req.duration_minutes) * 60_000);
        let lease = ReservedEngineLease {
            reservation_id: reservation_id.clone(),
            task_id: Some(task_id),
            owner_id: user.id,
            owner_username: user.username.clone(),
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
            expires_at_ms: Some(expires_at_ms),
            last_activity_ms: Some(now),
            updated_at_ms: now,
            cached_sha256_by_path: BTreeMap::new(),
        };

        {
            let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            if guard.reservations.len() >= MAX_RESERVATIONS_IN_MEMORY {
                prune_released_reservations(&mut guard.reservations);
            }
            guard.reservations.insert(reservation_id.clone(), lease.clone());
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

    async fn monitor_reservation_startup(
        self: Arc<Self>,
        reservation_id: String,
        task_id: u64,
        owner_id: i64,
        username: String,
        handle: String,
        initial_access_token: String,
    ) {
        let mut access_token = initial_access_token;
        for _ in 0..self.timings.max_connect_polls {
            // Stop polling if user released/cancelled the reservation while pending in Slurm.
            let still_provisioning = self
                .inner
                .lock()
                .ok()
                .and_then(|g| g.reservations.get(&reservation_id).map(|r| r.status))
                .is_some_and(|st| st == ReservationStatus::Provisioning);
            if !still_provisioning {
                return;
            }

            // Refresh JWT silently from host vault if approaching expiry.
            if let Ok(fresh) = self
                .sessions
                .ensure_fresh_access_token(&handle, &access_token)
                .await
            {
                access_token = fresh;
            }

            match self
                .driver
                .connect_worker(&access_token, &username, task_id)
                .await
            {
                Ok(grant) if grant.ready => {
                    let now = unix_time_ms();
                    let requested_device = self
                        .inner
                        .lock()
                        .ok()
                        .and_then(|g| g.reservations.get(&reservation_id).map(|r| r.requested_device))
                        .unwrap_or(RequestedDevice::Auto);

                    // Probe remote worker `/v2/platform/capabilities` for schema/GPU compatibility.
                    let (resolved_exec, probe_warning, fatal_gpu_err) =
                        self.probe_worker_capabilities(&grant, requested_device).await;

                    if let Some(fatal_err) = fatal_gpu_err {
                        let _ = self
                            .driver
                            .cancel_worker(&access_token, owner_id, task_id)
                            .await;
                        if let Ok(mut guard) = self.inner.lock() {
                            if let Some(lease) = guard.reservations.get_mut(&reservation_id) {
                                lease.status = ReservationStatus::Failed;
                                lease.last_error = Some(fatal_err);
                                lease.updated_at_ms = unix_time_ms();
                            }
                            self.persist_locked(&guard);
                        }
                        return;
                    }

                    if let Ok(mut guard) = self.inner.lock() {
                        if let Some(lease) = guard.reservations.get_mut(&reservation_id) {
                            if lease.status == ReservationStatus::Provisioning {
                                lease.status = if lease.attached_workspace_project_id.is_some() {
                                    ReservationStatus::Ready
                                } else {
                                    ReservationStatus::Detached
                                };
                                lease.ready_at_ms = Some(now);
                                lease.last_activity_ms = Some(now);
                                lease.expires_at_ms = Some(
                                    now.saturating_add(u64::from(lease.duration_minutes) * 60_000),
                                );
                                lease.worker_host_summary =
                                    Some(format!("PCSS task #{task_id} (warm & ready)"));
                                lease.resolved_execution = resolved_exec;
                                if let Some(warn) = probe_warning {
                                    lease.warnings.push(warn);
                                }
                                lease.updated_at_ms = now;
                            }
                        }
                        guard.live_grants.insert(reservation_id.clone(), grant);
                        self.persist_locked(&guard);
                    }
                    return;
                }
                Ok(_) => {}
                Err(err) => {
                    if let Ok(mut guard) = self.inner.lock() {
                        if let Some(lease) = guard.reservations.get_mut(&reservation_id) {
                            lease.last_error = workspace::redact_and_truncate(Some(err), 256);
                            lease.updated_at_ms = unix_time_ms();
                        }
                    }
                }
            }

            tokio::time::sleep(self.timings.connect_poll_interval).await;
        }

        // Timed out waiting in Slurm queue -> fail closed & clean up.
        let _ = self
            .driver
            .cancel_worker(&access_token, owner_id, task_id)
            .await;
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(lease) = guard.reservations.get_mut(&reservation_id) {
                if lease.status == ReservationStatus::Provisioning {
                    lease.status = ReservationStatus::Failed;
                    lease.last_error = Some(
                        "Timed out waiting for PCSS Reserved Engine Slurm allocation.".to_string(),
                    );
                    lease.updated_at_ms = unix_time_ms();
                }
            }
            self.persist_locked(&guard);
        }
    }

    async fn probe_worker_capabilities(
        &self,
        grant: &WorkerGrant,
        requested_device: RequestedDevice,
    ) -> (Option<serde_json::Value>, Option<String>, Option<String>) {
        let Ok(client) = self.driver.worker_http_client() else {
            return (None, None, None);
        };
        let base_url = grant.base_url.trim_end_matches('/');
        let Ok(resp) = client
            .get(format!("{base_url}/v2/platform/capabilities"))
            .bearer_auth(&grant.token)
            .header(header::ACCEPT, "application/json")
            .timeout(Duration::from_secs(10))
            .send()
            .await
        else {
            return (
                None,
                Some("Worker capabilities probe unreachable; schema compatibility will be checked on first run.".to_string()),
                None,
            );
        };
        if !resp.status().is_success() {
            return (None, None, None);
        }
        let Ok(doc) = resp.json::<serde_json::Value>().await else {
            return (None, None, None);
        };

        // Fail-closed GPU guard if worker explicitly advertises gpu_available: false.
        if requested_device == RequestedDevice::Gpu
            && doc.get("gpu_available").and_then(serde_json::Value::as_bool) == Some(false)
        {
            return (
                Some(doc),
                None,
                Some(
                    "Reserved PCSS worker reported no usable GPU while requested_device='gpu' (fail-closed; allocation released)."
                        .to_string(),
                ),
            );
        }
        (Some(doc), None, None)
    }

    async fn control_reservation(
        self: &Arc<Self>,
        headers: &HeaderMap,
        reservation_id: &str,
        req: ReservationControlRequest,
    ) -> Result<ReservedEngineLease, ApiError> {
        self.require_local_deployment()?;
        let handle = session_handle(headers)?;
        let (session, user) = self.sessions.revalidate_session(&handle).await?;

        let (task_id, current_lease) = {
            let guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            let lease = guard
                .reservations
                .get(reservation_id)
                .filter(|r| r.owner_id == 0 || r.owner_id == user.id)
                .cloned()
                .ok_or_else(|| {
                    ApiError::with_status_and_code(
                        StatusCode::NOT_FOUND,
                        "remote_engine_reservation_not_found",
                        "Reserved Engine lease not found.",
                    )
                })?;
            (lease.task_id, lease)
        };

        match req.action {
            ReservationControlAction::Attach => {
                if !current_lease.status.is_live() {
                    return Err(bad_request(
                        "remote_engine_reservation_not_live",
                        "Cannot attach a released or failed reservation.".to_string(),
                    ));
                }
                let mut refreshed_grant: Option<WorkerGrant> = None;
                if let Some(tid) = task_id {
                    if let Ok(grant) = self
                        .driver
                        .connect_worker(&session.access_token, &user.username, tid)
                        .await
                    {
                        if grant.ready {
                            refreshed_grant = Some(grant);
                        }
                    }
                }
                let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
                if let Some(grant) = refreshed_grant {
                    guard.live_grants.insert(reservation_id.to_string(), grant);
                }
                let lease = guard.reservations.get_mut(reservation_id).ok_or_else(|| {
                    ApiError::with_status_and_code(
                        StatusCode::NOT_FOUND,
                        "remote_engine_reservation_not_found",
                        "Reserved Engine lease not found.",
                    )
                })?;
                lease.attached_workspace_project_id = req
                    .workspace_project_id
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .or_else(|| lease.attached_workspace_project_id.clone());
                if lease.status == ReservationStatus::Detached {
                    lease.status = ReservationStatus::Ready;
                }
                let now = unix_time_ms();
                lease.last_activity_ms = Some(now);
                lease.updated_at_ms = now;
                let updated = lease.clone();
                self.persist_locked(&guard);
                Ok(updated)
            }
            ReservationControlAction::Detach => {
                let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
                let lease = guard.reservations.get_mut(reservation_id).ok_or_else(|| {
                    ApiError::with_status_and_code(
                        StatusCode::NOT_FOUND,
                        "remote_engine_reservation_not_found",
                        "Reserved Engine lease not found.",
                    )
                })?;
                if lease.status == ReservationStatus::Ready {
                    lease.status = ReservationStatus::Detached;
                }
                lease.attached_workspace_project_id = None;
                lease.updated_at_ms = unix_time_ms();
                let updated = lease.clone();
                self.persist_locked(&guard);
                Ok(updated)
            }
            ReservationControlAction::Release => {
                if let Some(tid) = task_id {
                    let _ = self
                        .driver
                        .cancel_worker(&session.access_token, user.id, tid)
                        .await;
                    self.sessions.invalidate_history_cache(user.id);
                }
                let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
                guard.live_grants.remove(reservation_id);
                let lease = guard.reservations.get_mut(reservation_id).ok_or_else(|| {
                    ApiError::with_status_and_code(
                        StatusCode::NOT_FOUND,
                        "remote_engine_reservation_not_found",
                        "Reserved Engine lease not found.",
                    )
                })?;
                lease.status = ReservationStatus::Released;
                lease.attached_workspace_project_id = None;
                lease.worker_host_summary = Some("Released (Slurm job cancelled)".to_string());
                lease.updated_at_ms = unix_time_ms();
                let updated = lease.clone();
                self.persist_locked(&guard);
                Ok(updated)
            }
            ReservationControlAction::SyncAssets => {
                let staged = resolve_staged_files(&req.assets, &self.fs_policy)?;
                let grant = self
                    .ensure_live_reservation_grant(
                        reservation_id,
                        &session.access_token,
                        &user.username,
                    )
                    .await?;
                let client = self.driver.worker_http_client().map_err(|e| {
                    ApiError::with_status_and_code(StatusCode::BAD_GATEWAY, "worker_client_err", e)
                })?;

                let mut session_scope: Option<String> = None;
                let mut uploaded_entries: Vec<(String, String, u64)> = Vec::new();
                let mut hits: u64 = 0;
                let mut saved_bytes: u64 = 0;

                let existing_cache: BTreeMap<String, (String, u64)> = self
                    .inner
                    .lock()
                    .ok()
                    .and_then(|g| {
                        g.reservations
                            .get(reservation_id)
                            .map(|r| r.cached_sha256_by_path.clone())
                    })
                    .unwrap_or_default();

                for file in &staged {
                    if let Some((cached_sha, cached_sz)) = existing_cache.get(&file.remote_rel_path)
                    {
                        if cached_sha.eq_ignore_ascii_case(&file.sha256) {
                            hits += 1;
                            saved_bytes = saved_bytes.saturating_add(*cached_sz);
                            continue;
                        }
                    }
                    upload_verified_file(
                        client,
                        grant.base_url.trim_end_matches('/'),
                        &grant.token,
                        &mut session_scope,
                        &file.target_dir,
                        &file.file_name,
                        file.bytes.as_slice(),
                        &file.sha256,
                    )
                    .await
                    .map_err(|err| {
                        ApiError::with_status_and_code(
                            StatusCode::BAD_GATEWAY,
                            "remote_engine_asset_sync_failed",
                            format!("Asset sync failed: {err:?}"),
                        )
                    })?;
                    uploaded_entries.push((
                        file.remote_rel_path.clone(),
                        file.sha256.clone(),
                        file.bytes.len() as u64,
                    ));
                }

                let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
                guard.cache_stats.hit_count = guard.cache_stats.hit_count.saturating_add(hits);
                guard.cache_stats.saved_bytes =
                    guard.cache_stats.saved_bytes.saturating_add(saved_bytes);

                let lease = guard.reservations.get_mut(reservation_id).ok_or_else(|| {
                    ApiError::with_status_and_code(
                        StatusCode::NOT_FOUND,
                        "remote_engine_reservation_not_found",
                        "Reserved Engine lease not found.",
                    )
                })?;
                for (path, sha, sz) in uploaded_entries {
                    lease.cached_sha256_by_path.insert(path, (sha, sz));
                }
                lease.cached_assets_count = lease.cached_sha256_by_path.len();
                lease.cached_bytes = lease
                    .cached_sha256_by_path
                    .values()
                    .map(|(_, sz)| *sz)
                    .sum();
                let now = unix_time_ms();
                lease.last_activity_ms = Some(now);
                lease.updated_at_ms = now;
                let updated = lease.clone();
                recompute_global_cache_totals(&mut guard);
                self.persist_locked(&guard);
                Ok(updated)
            }
        }
    }

    async fn ensure_live_reservation_grant(
        &self,
        reservation_id: &str,
        access_token: &str,
        username: &str,
    ) -> Result<WorkerGrant, ApiError> {
        let (existing_grant, task_id) = {
            let guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            let lease = guard.reservations.get(reservation_id).ok_or_else(|| {
                ApiError::with_status_and_code(
                    StatusCode::NOT_FOUND,
                    "remote_engine_reservation_not_found",
                    "Reserved Engine lease not found.",
                )
            })?;
            if !lease.status.is_live() {
                return Err(bad_request(
                    "remote_engine_reservation_not_live",
                    "Selected PCSS Reserved Engine is no longer active.".to_string(),
                ));
            }
            (guard.live_grants.get(reservation_id).cloned(), lease.task_id)
        };

        if let Some(grant) = existing_grant {
            if grant.ready {
                return Ok(grant);
            }
        }
        let Some(tid) = task_id else {
            return Err(bad_request(
                "remote_engine_reservation_not_ready",
                "Reserved Engine does not have a Slurm task ID yet.".to_string(),
            ));
        };
        let grant = self
            .driver
            .connect_worker(access_token, username, tid)
            .await
            .map_err(|err| {
                ApiError::with_status_and_code(
                    StatusCode::BAD_GATEWAY,
                    "remote_engine_connect_failed",
                    err,
                )
            })?;
        if !grant.ready {
            return Err(ApiError::with_status_and_code(
                StatusCode::CONFLICT,
                "remote_engine_reservation_provisioning",
                "Reserved Engine is still waiting in the PCSS Slurm queue.",
            ));
        }
        if let Ok(mut guard) = self.inner.lock() {
            guard
                .live_grants
                .insert(reservation_id.to_string(), grant.clone());
        }
        Ok(grant)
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
        let policy = &guard.policy;

        let active_reservation = req
            .reservation_id
            .as_deref()
            .and_then(|id| guard.reservations.get(id))
            .filter(|r| r.status.is_live() && owner_id.is_some_and(|uid| r.owner_id == uid || r.owner_id == 0))
            .or_else(|| {
                guard.reservations.values().find(|r| {
                    r.status.is_live()
                        && owner_id.is_some_and(|uid| r.owner_id == uid || r.owner_id == 0)
                        && (req.workspace_project_id.is_none()
                            || r.attached_workspace_project_id == req.workspace_project_id
                            || policy.pcss_defaults.share_reservation_across_projects)
                })
            });

        let cached_shas: HashSet<String> = active_reservation
            .map(|r| {
                r.cached_sha256_by_path
                    .values()
                    .map(|(sha, _)| sha.to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default();

        let mut blockers = Vec::new();
        let mut warnings = Vec::new();
        let mut planned_stages = Vec::with_capacity(req.stages.len());
        let mut any_remote = false;
        let mut any_reserved = false;

        if let Err(err) = validate_gpu_partition(
            policy.pcss_defaults.requested_device,
            policy.pcss_defaults.partition,
        ) {
            blockers.push(err.message);
        }

        for stage in &req.stages {
            let norm_kind = normalize_stage_kind(&stage.stage_kind);
            let catalog_entry = find_catalog_stage(&norm_kind);
            let supports_pool = catalog_entry.as_ref().is_some_and(|c| c.supports_pool);
            let (resolved_target, source) = policy.resolve_stage_target(
                &stage.stage_id,
                &norm_kind,
                stage.target_override,
            );
            if resolved_target == EngineTarget::Local {
                blockers.push(unsupported_local_stage(&stage.stage_id));
            }
            if resolved_target.is_remote() {
                any_remote = true;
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
                        policy.pcss_defaults.requested_device.as_str().to_uppercase()
                    ),
                ),
                EngineTarget::PcssPerCompute => (
                    policy.pcss_defaults.requested_device.as_str().to_string(),
                    if planned_workers > 1 {
                        format!(
                            "PCSS Pool ({planned_workers}× {:?} · {})",
                            policy.pcss_defaults.partition,
                            policy.pcss_defaults.requested_device.as_str().to_uppercase()
                        )
                    } else {
                        format!(
                            "PCSS Per-Compute ({:?} · {})",
                            policy.pcss_defaults.partition,
                            policy.pcss_defaults.requested_device.as_str().to_uppercase()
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

        if any_remote && !auth_preflight.signed_in {
            blockers.push(
                "One or more stages are routed to PCSS, but no MicroLab account is signed in."
                    .to_string(),
            );
        }
        if any_reserved && active_reservation.is_none() {
            warnings.push(
                "At least one stage targets PCSS Reserved, and no warm reservation is currently active. Reserve an engine (30m–7d) in Tab 2 before running."
                    .to_string(),
            );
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

        let mut handoffs = Vec::new();
        let mut total_upload: u64 = 0;
        let mut total_download: u64 = 0;
        let mut cache_saved: u64 = 0;

        for pair in planned_stages.windows(2).enumerate() {
            let (idx, pair_slice) = pair;
            let from = &pair_slice[0];
            let to = &pair_slice[1];
            let artifacts: Vec<String> = find_catalog_stage(&from.stage_kind)
                .map(|c| c.handoff_artifacts.iter().map(|s| (*s).to_string()).collect())
                .unwrap_or_else(|| vec!["stage_state.zarr".to_string()]);
            let est_bytes = req.stages[idx]
                .estimated_output_bytes
                .unwrap_or(default_stage_output_bytes(&from.stage_kind));

            let (direction, channel, transfer_bytes, zero_home_bounce) =
                match (from.resolved_target, to.resolved_target) {
                    (EngineTarget::Local, EngineTarget::Local) => (
                        HandoffDirection::LocalToLocal,
                        "Local RAM / project storage".to_string(),
                        0,
                        true,
                    ),
                    (EngineTarget::Local, EngineTarget::PcssReserved)
                    | (EngineTarget::Local, EngineTarget::PcssPerCompute) => {
                        let all_cached = !req.stages[idx + 1].input_asset_sha256s.is_empty()
                            && req.stages[idx + 1]
                                .input_asset_sha256s
                                .iter()
                                .all(|sha| cached_shas.contains(&sha.to_ascii_lowercase()));
                        let tx = if all_cached {
                            cache_saved = cache_saved.saturating_add(est_bytes);
                            0
                        } else {
                            total_upload = total_upload.saturating_add(est_bytes);
                            est_bytes
                        };
                        let label = if from.stage_kind == "mesh" {
                            "SHA-256 delta-sync (exact .msh + node_indexing_sha256, no remote remesh)"
                                .to_string()
                        } else if from.stage_kind == "relax" {
                            "SHA-256 delta-sync (FMMRHL01 equilibrium + operator signature)"
                                .to_string()
                        } else {
                            "SHA-256 delta-sync upload".to_string()
                        };
                        (HandoffDirection::LocalToRemote, label, tx, false)
                    }
                    (EngineTarget::PcssReserved, EngineTarget::PcssReserved) => (
                        HandoffDirection::RemoteToRemoteSameWorker,
                        "0 B home bounce (in-place on warm PCSS Reserved worker)".to_string(),
                        0,
                        true,
                    ),
                    (EngineTarget::PcssReserved, EngineTarget::PcssPerCompute)
                    | (EngineTarget::PcssPerCompute, EngineTarget::PcssReserved)
                    | (EngineTarget::PcssPerCompute, EngineTarget::PcssPerCompute) => (
                        HandoffDirection::RemoteToRemoteLustreCas,
                        "0 B home bounce (PCSS Lustre Scratch CAS .fullmag_cas/<sha256>)"
                            .to_string(),
                        0,
                        true,
                    ),
                    (EngineTarget::PcssReserved, EngineTarget::Local)
                    | (EngineTarget::PcssPerCompute, EngineTarget::Local) => {
                        let dl = match policy.transfer_mode {
                            TransferMode::MetadataOnly => est_bytes / 20,
                            TransferMode::SmartSync => est_bytes / 4,
                            TransferMode::FullMirror => est_bytes,
                        };
                        total_download = total_download.saturating_add(dl);
                        (
                            HandoffDirection::RemoteToLocal,
                            format!(
                                "PCSS → Local ({} to <project>/runs/)",
                                policy.transfer_mode.as_str()
                            ),
                            dl,
                            false,
                        )
                    }
                };

            handoffs.push(StageHandoffPlan {
                from_stage_id: from.stage_id.clone(),
                to_stage_id: to.stage_id.clone(),
                direction,
                transport_channel: channel,
                artifacts,
                estimated_transfer_bytes: transfer_bytes,
                zero_home_bounce,
            });
        }

        // Include final stage download estimate if last stage runs remotely.
        if let Some(last) = planned_stages.last() {
            if last.resolved_target.is_remote() {
                let last_est = req
                    .stages
                    .last()
                    .and_then(|s| s.estimated_output_bytes)
                    .unwrap_or(default_stage_output_bytes(&last.stage_kind));
                let dl = match policy.transfer_mode {
                    TransferMode::MetadataOnly => last_est / 20,
                    TransferMode::SmartSync => last_est / 3,
                    TransferMode::FullMirror => last_est,
                };
                total_download = total_download.saturating_add(dl);
            }
        }

        Ok(HybridExecutionPlan {
            ready: blockers.is_empty(),
            blockers,
            warnings,
            stages: planned_stages,
            handoffs,
            total_estimated_upload_bytes: total_upload,
            total_estimated_download_bytes: total_download,
            cache_saved_bytes: cache_saved,
        })
    }

    async fn create_run(
        self: &Arc<Self>,
        headers: &HeaderMap,
        req: CreateHybridRunRequest,
    ) -> Result<HybridRunDetail, ApiError> {
        self.require_local_deployment()?;
        let handle = session_handle(headers)?;
        let (session, user) = self.sessions.revalidate_session(&handle).await?;

        let run_name = req.name.trim();
        if run_name.is_empty() || run_name.len() > 128 {
            return Err(bad_request(
                "remote_engine_invalid_run_name",
                "Run name must be 1..=128 characters.".to_string(),
            ));
        }
        if req.stages.is_empty() || req.stages.len() > 128 {
            return Err(bad_request(
                "remote_engine_invalid_stage_list",
                "Hybrid run must include 1..=128 stages.".to_string(),
            ));
        }

        let (policy, selected_reservation_id) = {
            let guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            let res_id = req.reservation_id.clone().or_else(|| {
                guard
                    .reservations
                    .values()
                    .find(|r| {
                        r.status.is_live()
                            && (r.owner_id == user.id || r.owner_id == 0)
                            && (req.workspace_project_id.is_none()
                                || r.attached_workspace_project_id == req.workspace_project_id
                                || guard.policy.pcss_defaults.share_reservation_across_projects)
                    })
                    .map(|r| r.reservation_id.clone())
            });
            (guard.policy.clone(), res_id)
        };

        validate_gpu_partition(
            policy.pcss_defaults.requested_device,
            policy.pcss_defaults.partition,
        )?;

        // Validate the entire route before reading assets or dispatching any PCSS stage.
        // The local workspace executor has not been wired into this coordinator.
        for stage in &req.stages {
            let kind = normalize_stage_kind(&stage.stage_kind);
            let (target, _) =
                policy.resolve_stage_target(&stage.stage_id, &kind, stage.target_override);
            if target == EngineTarget::Local {
                return Err(bad_request(
                    "remote_engine_local_stage_unavailable",
                    unsupported_local_stage(&stage.stage_id),
                ));
            }
        }

        let shared_files = resolve_staged_files(&req.shared_assets, &self.fs_policy)?;
        let run_id = Uuid::new_v4().to_string();
        let output_dir = self.fs_policy.resolve_confined_output_dir(
            req.output_directory
                .as_deref()
                .or(policy.pcss_defaults.output_directory.as_deref()),
            &format!("hybrid-{run_id}"),
        )?;

        let transfer_mode = req.transfer_mode.unwrap_or(policy.transfer_mode);
        let project_id = req.project_id.or(policy.pcss_defaults.project_id);

        let mut resolved_stages = Vec::with_capacity(req.stages.len());
        let mut stage_execs = Vec::with_capacity(req.stages.len());
        let mut any_remote = false;
        let mut any_reserved = false;

        for (idx, st) in req.stages.iter().enumerate() {
            if st.script_source.trim().is_empty() || st.script_source.len() > MAX_SCRIPT_BYTES {
                return Err(bad_request(
                    "remote_engine_invalid_script",
                    format!("Stage '{}' script_source must be 1 B..=1 MiB.", st.stage_id),
                ));
            }
            let norm_kind = normalize_stage_kind(&st.stage_kind);
            let supports_pool = find_catalog_stage(&norm_kind).is_some_and(|c| c.supports_pool);
            let (resolved_target, _) =
                policy.resolve_stage_target(&st.stage_id, &norm_kind, st.target_override);

            if resolved_target.is_remote() {
                any_remote = true;
            }
            if resolved_target == EngineTarget::PcssReserved {
                any_reserved = true;
            }

            let input_files = resolve_staged_files(&st.input_assets, &self.fs_policy)?;
            let mut shards = Vec::with_capacity(st.shards.len());
            for sh in &st.shards {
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
                    backend_hint: infer_script_backend(&sh.script_source),
                    script_source: sh.script_source.clone(),
                    input_files: shard_inputs,
                });
            }

            let planned_workers = match resolved_target {
                EngineTarget::PcssPerCompute if supports_pool && !shards.is_empty() => st
                    .max_workers
                    .unwrap_or(policy.pcss_defaults.pool_max_workers)
                    .clamp(1, 32)
                    .min(shards.len()),
                _ => 1,
            };

            resolved_stages.push(ResolvedHybridStage {
                stage_index: idx,
                stage_id: st.stage_id.clone(),
                label: st.label.clone(),
                stage_kind: norm_kind.clone(),
                resolved_target,
                planned_workers,
                script_sha256: sha256_hex(st.script_source.as_bytes()),
                backend_hint: infer_script_backend(&st.script_source),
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

        if any_remote && project_id.is_none() && selected_reservation_id.is_none() {
            return Err(bad_request(
                "remote_engine_project_required",
                "Remote PCSS stages require a configured MicroLab project_id or an active Reserved Engine."
                    .to_string(),
            ));
        }
        if any_reserved && selected_reservation_id.is_none() {
            return Err(bad_request(
                "remote_engine_reservation_required",
                "A stage targets pcss_reserved, but no active PCSS Reserved Engine lease is attached."
                    .to_string(),
            ));
        }

        // Build handoff metadata for the run detail.
        let mut handoffs = Vec::new();
        for pair in resolved_stages.windows(2) {
            let from = &pair[0];
            let to = &pair[1];
            let (direction, channel, zero_home_bounce) =
                match (from.resolved_target, to.resolved_target) {
                    (EngineTarget::Local, EngineTarget::Local) => (
                        HandoffDirection::LocalToLocal,
                        "Local RAM / project storage".to_string(),
                        true,
                    ),
                    (EngineTarget::Local, EngineTarget::PcssReserved)
                    | (EngineTarget::Local, EngineTarget::PcssPerCompute) => (
                        HandoffDirection::LocalToRemote,
                        "SHA-256 delta-sync upload".to_string(),
                        false,
                    ),
                    (EngineTarget::PcssReserved, EngineTarget::PcssReserved) => (
                        HandoffDirection::RemoteToRemoteSameWorker,
                        "0 B home bounce (warm Reserved worker)".to_string(),
                        true,
                    ),
                    (EngineTarget::PcssReserved, EngineTarget::PcssPerCompute)
                    | (EngineTarget::PcssPerCompute, EngineTarget::PcssReserved)
                    | (EngineTarget::PcssPerCompute, EngineTarget::PcssPerCompute) => (
                        HandoffDirection::RemoteToRemoteLustreCas,
                        "0 B home bounce (PCSS Lustre Scratch CAS)".to_string(),
                        true,
                    ),
                    (EngineTarget::PcssReserved, EngineTarget::Local)
                    | (EngineTarget::PcssPerCompute, EngineTarget::Local) => (
                        HandoffDirection::RemoteToLocal,
                        format!("PCSS → Local ({})", transfer_mode.as_str()),
                        false,
                    ),
                };
            handoffs.push(StageHandoffPlan {
                from_stage_id: from.stage_id.clone(),
                to_stage_id: to.stage_id.clone(),
                direction,
                transport_channel: channel,
                artifacts: find_catalog_stage(&from.stage_kind)
                    .map(|c| c.handoff_artifacts.iter().map(|s| (*s).to_string()).collect())
                    .unwrap_or_default(),
                estimated_transfer_bytes: 0,
                zero_home_bounce,
            });
        }

        let now = unix_time_ms();
        let entry = Arc::new(HybridRunEntry {
            owner_id: user.id,
            username: user.username,
            session_handle: handle,
            access_token: session.access_token.clone(),
            project_id,
            reservation_id: selected_reservation_id,
            output_directory: output_dir,
            shared_files,
            resolved_stages,
            inner: Mutex::new(HybridRunInner {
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
            }),
            notify: Notify::new(),
        });

        let detail = build_run_detail(&entry)?;
        {
            let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            if guard.runs.len() >= MAX_RUNS_IN_MEMORY {
                prune_terminal_runs(&mut guard.runs);
            }
            guard.runs.insert(run_id, Arc::clone(&entry));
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
        let (_session, user) = self.sessions.revalidate_session(&handle).await?;
        let entry = self.find_owned_run(run_id, user.id)?;

        match req.action {
            HybridRunControlAction::Cancel => {
                if let Ok(mut guard) = entry.inner.lock() {
                    guard.cancel_requested = true;
                    if !guard.status.is_terminal() {
                        guard.status = HybridRunStatus::Cancelled;
                        let now = unix_time_ms();
                        guard.updated_at_ms = now;
                        guard.ended_at_ms = Some(now);
                        for st in &mut guard.stages {
                            if matches!(
                                st.status,
                                HybridStageStatus::Pending
                                    | HybridStageStatus::Provisioning
                                    | HybridStageStatus::Syncing
                                    | HybridStageStatus::Running
                            ) {
                                st.status = HybridStageStatus::Cancelled;
                                st.ended_at_ms = Some(now);
                            }
                        }
                    }
                }
                entry.notify.notify_waiters();
                build_run_detail(&entry)
            }
            HybridRunControlAction::ResumeFromFailedStage => {
                let resume_idx = {
                    let mut guard = entry.inner.lock().map_err(|_| coordinator_unavailable())?;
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
        let policy = self
            .inner
            .lock()
            .map(|g| g.policy.clone())
            .unwrap_or_default();
        let mut access_token = entry.access_token.clone();

        for stage in entry.resolved_stages.iter().skip(start_index) {
            if is_run_cancelled(&entry) {
                return;
            }
            if let Ok(fresh) = self
                .sessions
                .ensure_fresh_access_token(&entry.session_handle, &access_token)
                .await
            {
                access_token = fresh;
            }

            let stage_dir = entry
                .output_directory
                .join(format!("stage_{:02}_{}", stage.stage_index, sanitize_worker_label(&stage.stage_id)));
            let started = unix_time_ms();
            set_stage_status(&entry, stage.stage_index, HybridStageStatus::Running, Some(started), None);

            let stage_result = match stage.resolved_target {
                // Defensive check for any locally routed stage reaching execution.
                EngineTarget::Local => Err(unsupported_local_stage(&stage.stage_id)),
                EngineTarget::PcssReserved => {
                    self.execute_stage_on_reserved(
                        &entry,
                        &policy,
                        &access_token,
                        stage,
                        &stage_dir,
                    )
                    .await
                }
                EngineTarget::PcssPerCompute => {
                    self.execute_stage_per_compute(
                        &entry,
                        &policy,
                        &access_token,
                        stage,
                        &stage_dir,
                    )
                    .await
                }
            };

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
                    let cancelled = is_run_cancelled(&entry);
                    if let Ok(mut guard) = entry.inner.lock() {
                        if let Some(st) = guard.stages.get_mut(stage.stage_index) {
                            st.status = if cancelled {
                                HybridStageStatus::Cancelled
                            } else {
                                HybridStageStatus::Failed
                            };
                            st.error_summary =
                                workspace::redact_and_truncate(Some(err_msg), 512);
                            st.ended_at_ms = Some(ended);
                        }
                        guard.status = if cancelled {
                            HybridRunStatus::Cancelled
                        } else {
                            HybridRunStatus::Failed
                        };
                        guard.updated_at_ms = ended;
                        guard.ended_at_ms = Some(ended);
                    }
                    return;
                }
            }
        }

        let finished = unix_time_ms();
        if let Ok(mut guard) = entry.inner.lock() {
            if !guard.status.is_terminal() {
                guard.status = HybridRunStatus::Completed;
                guard.updated_at_ms = finished;
                guard.ended_at_ms = Some(finished);
            }
        }
    }

    async fn execute_stage_on_reserved(
        &self,
        entry: &HybridRunEntry,
        policy: &RemoteEnginePolicy,
        access_token: &str,
        stage: &ResolvedHybridStage,
        stage_dir: &Path,
    ) -> Result<StageExecOutcome, String> {
        let reservation_id = entry
            .reservation_id
            .as_deref()
            .ok_or_else(|| "No active PCSS Reserved Engine lease attached.".to_string())?;
        let grant = self
            .ensure_live_reservation_grant(reservation_id, access_token, &entry.username)
            .await
            .map_err(|e| e.message)?;
        let task_id = self
            .inner
            .lock()
            .ok()
            .and_then(|g| g.reservations.get(reservation_id).and_then(|r| r.task_id));

        if let Ok(mut guard) = self.inner.lock() {
            if let Some(lease) = guard.reservations.get_mut(reservation_id) {
                lease.status = ReservationStatus::Busy;
                lease.last_activity_ms = Some(unix_time_ms());
                lease.updated_at_ms = unix_time_ms();
            }
        }

        let existing_cache: BTreeMap<String, (String, u64)> = self
            .inner
            .lock()
            .ok()
            .and_then(|g| {
                g.reservations
                    .get(reservation_id)
                    .map(|r| r.cached_sha256_by_path.clone())
            })
            .unwrap_or_default();

        let res = self
            .run_single_script_on_worker(
                entry,
                &grant,
                policy.pcss_defaults.requested_device,
                stage.backend_hint,
                &format!("{} :: {}", entry.inner.lock().map(|g| g.name.clone()).unwrap_or_default(), stage.label),
                &stage.script_source,
                &stage.script_sha256,
                &entry.shared_files,
                &stage.input_files,
                Some(&existing_cache),
                stage_dir,
            )
            .await;

        // Restore warm lease state to Ready and persist newly cached SHA-256 entries.
        if let Ok(mut guard) = self.inner.lock() {
            if let Ok(ref ok_out) = res {
                guard.cache_stats.hit_count = guard.cache_stats.hit_count.saturating_add(ok_out.cache_hits);
                guard.cache_stats.saved_bytes = guard.cache_stats.saved_bytes.saturating_add(ok_out.cache_saved_bytes);
            }
            if let Some(lease) = guard.reservations.get_mut(reservation_id) {
                if lease.status == ReservationStatus::Busy {
                    lease.status = ReservationStatus::Ready;
                }
                if let Ok(ref ok_out) = res {
                    for (path, sha, sz) in &ok_out.newly_cached {
                        lease.cached_sha256_by_path.insert(path.clone(), (sha.clone(), *sz));
                    }
                    lease.cached_assets_count = lease.cached_sha256_by_path.len();
                    lease.cached_bytes = lease.cached_sha256_by_path.values().map(|(_, s)| *s).sum();
                }
                let now = unix_time_ms();
                lease.last_activity_ms = Some(now);
                lease.updated_at_ms = now;
            }
            recompute_global_cache_totals(&mut guard);
            self.persist_locked(&guard);
        }

        let worker_out = res?;
        let checkpoint_path = write_stage_checkpoint(
            stage_dir,
            stage,
            &worker_out.resolved_execution,
            &worker_out.output_files,
        );
        Ok(StageExecOutcome {
            worker_task_ids: task_id.into_iter().collect(),
            cache_hits: worker_out.cache_hits,
            uploaded_bytes: worker_out.uploaded_bytes,
            downloaded_bytes: worker_out.downloaded_bytes,
            resolved_execution: worker_out.resolved_execution,
            output_files: worker_out.output_files,
            checkpoint_path,
        })
    }

    async fn execute_stage_per_compute(
        &self,
        entry: &HybridRunEntry,
        policy: &RemoteEnginePolicy,
        access_token: &str,
        stage: &ResolvedHybridStage,
        stage_dir: &Path,
    ) -> Result<StageExecOutcome, String> {
        let project_id = entry
            .project_id
            .or(policy.pcss_defaults.project_id)
            .ok_or_else(|| "Per-Compute stage requires a MicroLab project_id.".to_string())?;
        set_stage_status(
            entry,
            stage.stage_index,
            HybridStageStatus::Provisioning,
            None,
            None,
        );

        let request_id = format!("pc-{}", &Uuid::new_v4().to_string()[..8]);
        let worker_name = format!(
            "pc-{}-{}",
            sanitize_worker_label(&stage.stage_kind),
            sanitize_worker_label(&stage.stage_id)
        );
        let task_id = self
            .driver
            .enqueue_worker(
                access_token,
                project_id,
                &worker_name,
                policy.pcss_defaults.partition,
                policy.pcss_defaults.num_cpus,
                policy.pcss_defaults.memory_gb,
                &policy.pcss_defaults.per_compute_time_limit,
                &request_id,
            )
            .await?;

        // Poll until ephemeral worker becomes ready.
        let mut ready_grant: Option<WorkerGrant> = None;
        for _ in 0..self.timings.max_connect_polls {
            if is_run_cancelled(entry) {
                let _ = self
                    .driver
                    .cancel_worker(access_token, entry.owner_id, task_id)
                    .await;
                return Err("Hybrid run cancelled.".to_string());
            }
            match self
                .driver
                .connect_worker(access_token, &entry.username, task_id)
                .await
            {
                Ok(grant) if grant.ready => {
                    ready_grant = Some(grant);
                    break;
                }
                Ok(_) => {}
                Err(_) => {}
            }
            tokio::time::sleep(self.timings.connect_poll_interval).await;
        }

        let Some(grant) = ready_grant else {
            let _ = self
                .driver
                .cancel_worker(access_token, entry.owner_id, task_id)
                .await;
            return Err("Timed out waiting for Per-Compute PCSS worker allocation.".to_string());
        };

        set_stage_status(entry, stage.stage_index, HybridStageStatus::Running, None, None);

        // Execute either explicit shards (if provided) or the stage script on the ephemeral worker,
        // then IMMEDIATELY release the Slurm allocation regardless of success/failure.
        let exec_res = if stage.shards.is_empty() {
            self.run_single_script_on_worker(
                entry,
                &grant,
                policy.pcss_defaults.requested_device,
                stage.backend_hint,
                &stage.label,
                &stage.script_source,
                &stage.script_sha256,
                &entry.shared_files,
                &stage.input_files,
                None,
                stage_dir,
            )
            .await
        } else {
            let mut all_outputs = Vec::new();
            let mut total_up = 0u64;
            let mut total_down = 0u64;
            let mut last_resolved = serde_json::Value::Null;
            let mut failed: Option<String> = None;
            for sh in &stage.shards {
                let shard_dir = stage_dir.join(sanitize_worker_label(&sh.shard_id));
                match self
                    .run_single_script_on_worker(
                        entry,
                        &grant,
                        policy.pcss_defaults.requested_device,
                        sh.backend_hint,
                        &sh.label,
                        &sh.script_source,
                        &sh.script_sha256,
                        &entry.shared_files,
                        &sh.input_files,
                        None,
                        &shard_dir,
                    )
                    .await
                {
                    Ok(out) => {
                        total_up = total_up.saturating_add(out.uploaded_bytes);
                        total_down = total_down.saturating_add(out.downloaded_bytes);
                        last_resolved = out.resolved_execution;
                        all_outputs.extend(out.output_files);
                    }
                    Err(e) => {
                        failed = Some(e);
                        if policy.pcss_defaults.failure_policy == FailurePolicy::StopOnFirstError {
                            break;
                        }
                    }
                }
            }
            if let Some(err) = failed {
                Err(err)
            } else {
                Ok(WorkerRunOutput {
                    resolved_execution: last_resolved,
                    output_files: all_outputs,
                    cache_hits: 0,
                    cache_saved_bytes: 0,
                    uploaded_bytes: total_up,
                    downloaded_bytes: total_down,
                    newly_cached: Vec::new(),
                })
            }
        };

        // Always release ephemeral Slurm allocation immediately (0 idle grant minutes).
        let _ = self
            .driver
            .cancel_worker(access_token, entry.owner_id, task_id)
            .await;
        self.sessions.invalidate_history_cache(entry.owner_id);

        let worker_out = exec_res?;
        let checkpoint_path = write_stage_checkpoint(
            stage_dir,
            stage,
            &worker_out.resolved_execution,
            &worker_out.output_files,
        );
        Ok(StageExecOutcome {
            worker_task_ids: vec![task_id],
            cache_hits: worker_out.cache_hits,
            uploaded_bytes: worker_out.uploaded_bytes,
            downloaded_bytes: worker_out.downloaded_bytes,
            resolved_execution: worker_out.resolved_execution,
            output_files: worker_out.output_files,
            checkpoint_path,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_single_script_on_worker(
        &self,
        entry: &HybridRunEntry,
        grant: &WorkerGrant,
        requested_device: RequestedDevice,
        backend_hint: &'static str,
        session_label: &str,
        script_source: &str,
        script_sha256: &str,
        shared_files: &[ResolvedStagedFile],
        stage_files: &[ResolvedStagedFile],
        remote_cache: Option<&BTreeMap<String, (String, u64)>>,
        output_dir: &Path,
    ) -> Result<WorkerRunOutput, String> {
        let client = self.driver.worker_http_client()?;
        let base_url = grant.base_url.trim_end_matches('/');
        let token = &grant.token;
        let mut session_scope: Option<String> = None;

        // 1. Create / replace scratch session on remote worker.
        let create_resp = send_worker_request(
            client
                .post(format!("{base_url}/v2/sessions"))
                .bearer_auth(token)
                .header(header::ACCEPT, "application/json")
                .json(&serde_json::json!({
                    "name": session_label,
                    "backend": backend_hint,
                    "device": requested_device.as_str(),
                    "precision": "double",
                    "replace_current": true,
                })),
            &mut session_scope,
        )
        .await
        .map_err(format_shard_err)?;
        ensure_worker_success(create_resp, "session create")
            .await
            .map_err(format_shard_err)?;

        // 2. Verify active session status & hard GPU lane provenance.
        let mut effective_execution = serde_json::Value::Null;
        for _ in 0..20 {
            let mut req = client
                .get(format!("{base_url}/v2/sessions/current/status"))
                .bearer_auth(token)
                .header(header::ACCEPT, "application/json");
            if let Some(ref scope) = session_scope {
                req = req.header(SESSION_SCOPE_HEADER, scope);
            }
            let resp = send_worker_request(req, &mut session_scope)
                .await
                .map_err(format_shard_err)?;
            if resp.status() == StatusCode::NOT_FOUND {
                tokio::time::sleep(Duration::from_millis(25)).await;
                continue;
            }
            let status_doc: serde_json::Value = parse_worker_json(resp, "session status")
                .await
                .map_err(format_shard_err)?;
            effective_execution = status_doc["effective_execution"].clone();
            break;
        }
        if effective_execution.is_null() {
            return Err("Worker did not publish /v2/sessions/current/status.".to_string());
        }
        if requested_device == RequestedDevice::Gpu {
            let eff_dev = effective_execution["device"].as_str().unwrap_or("");
            if !eff_dev.eq_ignore_ascii_case("gpu") {
                return Err(
                    "Worker resolved CPU execution when GPU was requested (fail-closed)."
                        .to_string(),
                );
            }
        }

        // 3. Delta-sync input assets by SHA-256 (skip files already present on warm Reserved worker).
        let mut staged_paths = HashSet::new();
        let mut cache_hits = 0u64;
        let mut cache_saved_bytes = 0u64;
        let mut uploaded_bytes = 0u64;
        let mut newly_cached = Vec::new();

        for staged in shared_files.iter().chain(stage_files.iter()) {
            if is_run_cancelled(entry) {
                return Err("Hybrid run cancelled.".to_string());
            }
            staged_paths.insert(staged.remote_rel_path.clone());
            if let Some(cache) = remote_cache {
                if let Some((cached_sha, cached_sz)) = cache.get(&staged.remote_rel_path) {
                    if cached_sha.eq_ignore_ascii_case(&staged.sha256) {
                        cache_hits += 1;
                        cache_saved_bytes = cache_saved_bytes.saturating_add(*cached_sz);
                        continue;
                    }
                }
            }
            upload_verified_file(
                client,
                base_url,
                token,
                &mut session_scope,
                &staged.target_dir,
                &staged.file_name,
                staged.bytes.as_slice(),
                &staged.sha256,
            )
            .await
            .map_err(format_shard_err)?;
            let sz = staged.bytes.len() as u64;
            uploaded_bytes = uploaded_bytes.saturating_add(sz);
            newly_cached.push((staged.remote_rel_path.clone(), staged.sha256.clone(), sz));
        }

        let uploaded_script = upload_verified_file(
            client,
            base_url,
            token,
            &mut session_scope,
            "",
            "stage.py",
            script_source.as_bytes(),
            script_sha256,
        )
        .await
        .map_err(format_shard_err)?;
        staged_paths.insert("stage.py".to_string());
        uploaded_bytes = uploaded_bytes.saturating_add(script_source.len() as u64);

        // 4. Bind & apply script with explicit R3 SHA-256 execution consent.
        let (binding_id, binding_rev) = bind_worker_script(
            client,
            base_url,
            token,
            &mut session_scope,
            &uploaded_script.absolute_path,
        )
        .await
        .map_err(format_shard_err)?;

        let mut apply_req = client
            .post(format!("{base_url}/v2/sessions/current/model/script/apply"))
            .bearer_auth(token)
            .header(header::ACCEPT, "application/json")
            .json(&serde_json::json!({
                "source": script_source,
                "consent": {
                    "executed_by_user": true,
                    "script_sha256": script_sha256,
                    "script_binding_id": binding_id,
                    "binding_revision": binding_rev,
                }
            }));
        if let Some(ref scope) = session_scope {
            apply_req = apply_req.header(SESSION_SCOPE_HEADER, scope);
        }
        let apply_resp = send_worker_request(apply_req, &mut session_scope)
            .await
            .map_err(format_shard_err)?;
        ensure_worker_success(apply_resp, "script apply")
            .await
            .map_err(format_shard_err)?;

        // 5. Submit solve & poll command status.
        let mut resolved_execution = serde_json::json!({
            "requested_device": requested_device.as_str(),
            "effective_execution": effective_execution,
        });

        let mut solve_req = client
            .post(format!("{base_url}/v2/sessions/current/simulation/commands"))
            .bearer_auth(token)
            .header(header::ACCEPT, "application/json")
            .json(&serde_json::json!({ "kind": "solve" }));
        if let Some(ref scope) = session_scope {
            solve_req = solve_req.header(SESSION_SCOPE_HEADER, scope);
        }
        let solve_resp = send_worker_request(solve_req, &mut session_scope)
            .await
            .map_err(format_shard_err)?;
        let cmd_doc: serde_json::Value = parse_worker_json(solve_resp, "submit solve")
            .await
            .map_err(format_shard_err)?;
        if let Some(err_msg) = cmd_doc["error"].as_str().filter(|s| !s.is_empty()) {
            return Err(err_msg.to_string());
        }
        let command_id = cmd_doc["command_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Worker solve submission returned no command_id.".to_string())?
            .to_owned();

        let mut delay = self.timings.command_initial_poll;
        let mut finished = false;
        for _ in 0..self.timings.max_command_polls {
            if is_run_cancelled(entry) {
                return Err("Hybrid run cancelled.".to_string());
            }
            let mut poll_req = client
                .get(format!(
                    "{base_url}/v2/sessions/current/simulation/commands/{command_id}"
                ))
                .bearer_auth(token)
                .header(header::ACCEPT, "application/json");
            if let Some(ref scope) = session_scope {
                poll_req = poll_req.header(SESSION_SCOPE_HEADER, scope);
            }
            let poll_resp = send_worker_request(poll_req, &mut session_scope)
                .await
                .map_err(format_shard_err)?;
            let detail: serde_json::Value = parse_worker_json(poll_resp, "poll command")
                .await
                .map_err(format_shard_err)?;
            match detail["status"].as_str().unwrap_or("").to_ascii_lowercase().as_str() {
                "completed" | "succeeded" | "done" => {
                    if !detail["resolved_execution"].is_null() {
                        resolved_execution["command_resolved_execution"] =
                            detail["resolved_execution"].clone();
                        if requested_device == RequestedDevice::Gpu {
                            let dev = detail["resolved_execution"]["device"]
                                .as_str()
                                .or_else(|| detail["resolved_execution"]["effective_device"].as_str())
                                .unwrap_or("gpu");
                            if dev.eq_ignore_ascii_case("cpu") {
                                return Err(
                                    "Worker command resolved CPU when GPU was requested (fail-closed)."
                                        .to_string(),
                                );
                            }
                        }
                    }
                    finished = true;
                    break;
                }
                "failed" | "error" | "rejected" | "aborted" | "cancelled" => {
                    let msg = detail["error"]
                        .as_str()
                        .unwrap_or("Remote stage execution failed.")
                        .to_string();
                    return Err(msg);
                }
                _ => {}
            }
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = entry.notify.notified() => {}
            }
            delay = (delay * 2).min(self.timings.command_max_poll);
        }
        if !finished {
            return Err("Timed out polling remote worker solve command.".to_string());
        }

        // 6. Collect generated outputs into confined local host directory.
        let output_files = collect_worker_outputs(
            client,
            base_url,
            token,
            &mut session_scope,
            &staged_paths,
            output_dir,
        )
        .await
        .map_err(format_shard_err)?;
        let downloaded_bytes = output_files.iter().map(|f| f.size).sum();

        Ok(WorkerRunOutput {
            resolved_execution,
            output_files,
            cache_hits,
            cache_saved_bytes,
            uploaded_bytes,
            downloaded_bytes,
            newly_cached,
        })
    }
}

struct WorkerRunOutput {
    resolved_execution: serde_json::Value,
    output_files: Vec<PoolOutputFile>,
    cache_hits: u64,
    cache_saved_bytes: u64,
    uploaded_bytes: u64,
    downloaded_bytes: u64,
    newly_cached: Vec<(String, String, u64)>,
}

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

pub(super) fn routes<S: Clone + Send + Sync + 'static>(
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
        policy: layer(put(put_policy), 256 * 1024),
        reservations: layer(post(post_reservation), 64 * 1024),
        reservation_control: layer(post(post_reservation_control), 32 * 1024 * 1024),
        plan: layer(post(post_plan), 512 * 1024),
        runs: layer(post(post_run), 32 * 1024 * 1024),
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

async fn put_policy(
    Extension(coord): Extension<Arc<HybridEngineCoordinator>>,
    headers: HeaderMap,
    payload: Result<Json<RemoteEnginePolicy>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<RemoteEngineStateResponse>, ApiError> {
    let policy = payload
        .map_err(|_| bad_request("remote_engine_invalid_json", "Invalid RemoteEnginePolicy JSON.".to_string()))?
        .0;
    coord.update_policy(&headers, policy).await.map(Json)
}

async fn post_reservation(
    Extension(coord): Extension<Arc<HybridEngineCoordinator>>,
    headers: HeaderMap,
    payload: Result<Json<CreateReservationRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<(StatusCode, Json<ReservedEngineLease>), ApiError> {
    let req = payload
        .map_err(|_| bad_request("remote_engine_invalid_json", "Invalid CreateReservationRequest JSON.".to_string()))?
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
        .map_err(|_| bad_request("remote_engine_invalid_json", "Invalid ReservationControlRequest JSON.".to_string()))?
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
        .map_err(|_| bad_request("remote_engine_invalid_json", "Invalid PlanDagRequest JSON.".to_string()))?
        .0;
    coord.plan_dag(&headers, req).await.map(Json)
}

async fn post_run(
    Extension(coord): Extension<Arc<HybridEngineCoordinator>>,
    headers: HeaderMap,
    payload: Result<Json<CreateHybridRunRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<(StatusCode, Json<HybridRunDetail>), ApiError> {
    let req = payload
        .map_err(|_| bad_request("remote_engine_invalid_json", "Invalid CreateHybridRunRequest JSON.".to_string()))?
        .0;
    coord
        .create_run(&headers, req)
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
        .map_err(|_| bad_request("remote_engine_invalid_json", "Invalid HybridRunControlRequest JSON.".to_string()))?
        .0;
    coord.control_run(&headers, &run_id, req).await.map(Json)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn validate_gpu_partition(device: RequestedDevice, partition: Partition) -> Result<(), ApiError> {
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

fn default_stage_output_bytes(stage_kind: &str) -> u64 {
    match stage_kind {
        "mesh" => 18 * 1024 * 1024,
        "relax" => 24 * 1024 * 1024,
        "run" => 96 * 1024 * 1024,
        "eigenmodes" | "nonlinear_dispersion" | "floquet_stability" => 42 * 1024 * 1024,
        "hysteresis" | "parameter_sweep" => 64 * 1024 * 1024,
        _ => 12 * 1024 * 1024,
    }
}

fn build_run_detail(entry: &HybridRunEntry) -> Result<HybridRunDetail, ApiError> {
    let guard = entry.inner.lock().map_err(|_| coordinator_unavailable())?;
    Ok(HybridRunDetail {
        run_id: guard.run_id.clone(),
        name: guard.name.clone(),
        workspace_project_id: guard.workspace_project_id.clone(),
        project_id: entry.project_id,
        reservation_id: entry.reservation_id.clone(),
        status: guard.status,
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
) -> Option<String> {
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
    let bytes = serde_json::to_vec_pretty(&payload).ok()?;
    write_confined_output_atomic(stage_dir, "checkpoint.json", &bytes).ok()?;
    Some(stage_dir.join("checkpoint.json").to_string_lossy().into_owned())
}

fn format_shard_err(err: ShardExecError) -> String {
    match err {
        ShardExecError::Transient(m) => m,
        ShardExecError::Deterministic { summary, .. } => summary,
        ShardExecError::Cancelled => "Hybrid run cancelled.".to_string(),
    }
}

fn recompute_global_cache_totals(guard: &mut CoordinatorInner) {
    let mut unique: HashMap<String, u64> = HashMap::new();
    for lease in guard.reservations.values() {
        if lease.status.is_live() {
            for (sha, sz) in lease.cached_sha256_by_path.values() {
                unique.insert(sha.clone(), *sz);
            }
        }
    }
    guard.cache_stats.entries = unique.len();
    guard.cache_stats.total_bytes = unique.values().copied().sum();
}

fn prune_released_reservations(map: &mut HashMap<String, ReservedEngineLease>) {
    let mut stale: Vec<(u64, String)> = map
        .iter()
        .filter(|(_, r)| !r.status.is_live())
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
            let guard = entry.inner.lock().ok()?;
            guard
                .status
                .is_terminal()
                .then_some((guard.updated_at_ms, id.clone()))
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
        return Some(PathBuf::from("/user-data").join("microlab").join(STATE_FILE_NAME));
    }
    fullmag_workspace::state_dir()
        .ok()
        .map(|d| d.join("microlab").join(STATE_FILE_NAME))
}

fn load_persisted_state(path: &Path) -> Option<PersistedCoordinatorState> {
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn unsupported_local_stage(stage_id: &str) -> String {
    format!(
        "Remote Engine stage '{stage_id}' targets Local, but local stage execution and artifact handoff are not implemented. Run it in the local workspace; submit only remote stages with explicitly staged inputs."
    )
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
    use super::*;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use axum::{body::{to_bytes, Body}, http::Request, Router};
    use tower::ServiceExt;

    struct FakeDriver {
        next_task_id: AtomicU64,
        cancelled_tasks: Mutex<Vec<u64>>,
        worker_url: String,
        worker_token: String,
        http_client: reqwest::Client,
    }

    impl FakeDriver {
        fn new(worker_url: String) -> Self {
            Self {
                next_task_id: AtomicU64::new(700),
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
            _project_id: u64,
            _name: &'a str,
            _partition: Partition,
            _num_cpus: u32,
            _memory_gb: u32,
            _time_limit: &'a str,
            _request_id: &'a str,
        ) -> super::super::BoxFuture<'a, Result<u64, String>> {
            let id = self.next_task_id.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move { Ok(id) })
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
        ) -> super::super::BoxFuture<'a, Result<super::super::UpstreamToken, super::super::UpstreamError>>
        {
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
        ) -> super::super::BoxFuture<'a, Result<super::super::MicroLabUser, super::super::UpstreamError>>
        {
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
        ) -> super::super::BoxFuture<'a, Result<workspace::ActiveJobsPage, super::super::UpstreamError>>
        {
            Box::pin(async { Err(super::super::UpstreamError::InvalidResponse) })
        }

        fn active_tasks_page<'a>(
            &'a self,
            _access_token: &'a str,
            _page: usize,
            _page_size: usize,
        ) -> super::super::BoxFuture<'a, Result<workspace::ActiveTasksPage, super::super::UpstreamError>>
        {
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
        assert!(policy.validate().is_ok());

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
    async fn reserved_engine_lifecycle_dag_plan_and_delta_sync_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let state_file = tmp.path().join("remote-engine-v1.json");
        let upload_count = Arc::new(AtomicUsize::new(0));
        let upload_count_srv = Arc::clone(&upload_count);

        // Start a minimal mock remote-controlled Fullmag worker over loopback HTTP.
        let worker_router = Router::new()
            .route(
                "/v2/platform/capabilities",
                get(|| async { Json(serde_json::json!({"gpu_available": true, "schema": "v2"})) }),
            )
            .route(
                "/v2/sessions",
                post(|| async { (StatusCode::CREATED, Json(serde_json::json!({"id": "s1"}))) }),
            )
            .route(
                "/v2/sessions/current/status",
                get(|| async {
                    Json(serde_json::json!({
                        "effective_execution": { "backend": "fem", "device": "gpu", "precision": "double" }
                    }))
                }),
            )
            .route(
                "/v2/sessions/current/files/upload",
                post(move |body: axum::body::Bytes| {
                    let counter = Arc::clone(&upload_count_srv);
                    async move {
                        counter.fetch_add(1, Ordering::SeqCst);
                        // Extract file payload bytes between multipart headers and closing boundary.
                        let raw = body.as_ref();
                        let marker = b"application/octet-stream\r\n\r\n";
                        let start = raw
                            .windows(marker.len())
                            .position(|w| w == marker)
                            .map(|p| p + marker.len())
                            .unwrap_or(0);
                        let end = raw[start..]
                            .windows(4)
                            .position(|w| w == b"\r\n--")
                            .map(|p| start + p)
                            .unwrap_or(raw.len());
                        let digest = sha256_hex(&raw[start..end]);
                        Json(serde_json::json!({
                            "uploaded": [{
                                "sha256": digest,
                                "absolute_path": "/work/stage.py"
                            }]
                        }))
                    }
                }),
            )
            .route(
                "/v2/sessions/current/model/script/bind",
                post(|| async {
                    Json(serde_json::json!({
                        "script_binding_id": "bind-1",
                        "binding_revision": 1
                    }))
                }),
            )
            .route(
                "/v2/sessions/current/model/script/apply",
                post(|| async { Json(serde_json::json!({"ok": true})) }),
            )
            .route(
                "/v2/sessions/current/simulation/commands",
                post(|| async { Json(serde_json::json!({"command_id": "cmd-1"})) }),
            )
            .route(
                "/v2/sessions/current/simulation/commands/cmd-1",
                get(|| async {
                    Json(serde_json::json!({
                        "status": "completed",
                        "resolved_execution": {"device": "gpu", "backend": "fem"}
                    }))
                }),
            )
            .route(
                "/v2/sessions/current/files",
                get(|| async {
                    Json(serde_json::json!({
                        "entries": [
                            {"relative_path": "eigenmodes.csv", "kind": "file", "size_bytes": 12}
                        ]
                    }))
                }),
            )
            .route(
                "/v2/sessions/current/files/download",
                get(|| async { (StatusCode::OK, "f_ghz\n12.34\n") }),
            );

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
        let r = routes::<()>(coord);
        let app = Router::new()
            .route("/catalog", r.catalog)
            .route("/state", r.state)
            .route("/policy", r.policy)
            .route("/reservations", r.reservations)
            .route("/reservations/:reservation_id/control", r.reservation_control)
            .route("/plan", r.plan)
            .route("/runs", r.runs)
            .route("/runs/:run_id", r.run_detail);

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
        assert!(state_file.exists(), "Policy must persist atomically to host state file");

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
                            "num_cpus": 8,
                            "memory_gb": 32,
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
                                {"stage_id": "s_mesh", "label": "FEM Mesh", "stage_kind": "mesh"},
                                {"stage_id": "s_run", "label": "Pulse LLG", "stage_kind": "run"},
                                {"stage_id": "s_eig", "label": "Eigenmodes", "stage_kind": "eigenmodes", "sweep_points": 12}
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
        assert_eq!(plan_json["ready"], false);
        assert!(plan_json["blockers"].as_array().unwrap().iter().any(|message| {
            message.as_str().is_some_and(|text| text.contains("s_mesh"))
        }));
        assert_eq!(plan_json["stages"][0]["resolved_target"], "local");
        assert_eq!(plan_json["stages"][1]["resolved_target"], "pcss_reserved");
        assert_eq!(plan_json["stages"][2]["resolved_target"], "pcss_per_compute");
        assert_eq!(plan_json["stages"][2]["planned_workers"], 4);
        assert_eq!(plan_json["handoffs"][0]["direction"], "local_to_remote");
        assert_eq!(
            plan_json["handoffs"][1]["direction"],
            "remote_to_remote_lustre_cas"
        );
        assert_eq!(plan_json["handoffs"][1]["zero_home_bounce"], true);

        // A fresh run without a prepared mesh may not execute, even when a remote
        // stage precedes the unsupported local stage. Reject before dispatch.
        let before_enqueue = driver.next_task_id.load(Ordering::SeqCst);
        let before_requests = upload_count.load(Ordering::SeqCst);
        for stages in [
            serde_json::json!([
                {"stage_id": "s_mesh", "label": "FEM Mesh", "stage_kind": "mesh", "script_source": "import fullmag as fm"},
                {"stage_id": "s_run", "label": "Pulse LLG", "stage_kind": "run", "script_source": "import fullmag as fm"}
            ]),
            serde_json::json!([
                {"stage_id": "s_remote", "label": "Remote solve", "stage_kind": "eigenmodes", "script_source": "import fullmag as fm"},
                {"stage_id": "s_mesh", "label": "FEM Mesh", "stage_kind": "mesh", "script_source": "import fullmag as fm"}
            ]),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::post("/runs")
                        .header(header::CONTENT_TYPE, "application/json")
                        .header(super::super::SESSION_HEADER, &login.session_handle)
                        .body(Body::from(serde_json::json!({
                            "name": "Mesh handoff without a prepared mesh",
                            "project_id": 9,
                            "reservation_id": res_id,
                            "stages": stages
                        }).to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let error = String::from_utf8(
                to_bytes(response.into_body(), 16_384).await.unwrap().to_vec(),
            ).unwrap();
            assert!(error.contains("remote_engine_local_stage_unavailable"), "{error}");
            assert!(error.contains("s_mesh"), "{error}");
        }
        assert_eq!(driver.next_task_id.load(Ordering::SeqCst), before_enqueue);
        assert_eq!(upload_count.load(Ordering::SeqCst), before_requests);

        // 4. Sync a shared mesh asset twice -> second sync must be a SHA-256 cache hit (0 extra uploads).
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
            assert_eq!(sync_resp.status(), StatusCode::OK);
        }
        assert_eq!(
            upload_count.load(Ordering::SeqCst),
            before_uploads + 1,
            "Identical SHA-256 asset must not be uploaded twice to the warm Reserved worker"
        );

        // 5. Run remote-only with an explicitly pre-staged asset; no local mesh is claimed.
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

        // Poll until terminal completion.
        let mut final_run = serde_json::Value::Null;
        for _ in 0..40 {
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
            final_run = serde_json::from_slice(&to_bytes(poll.into_body(), 32_768).await.unwrap())
                .unwrap();
            if final_run["status"] == "completed" || final_run["status"] == "failed" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(final_run["status"], "completed", "Run output: {final_run}");
        assert_eq!(final_run["stages"][0]["status"], "completed");
        assert_eq!(final_run["stages"][1]["status"], "completed");
        assert_eq!(
            final_run["stages"][0]["cache_hits"].as_u64().unwrap(),
            1,
            "Warm reserved worker should hit SHA-256 cache for shared mesh"
        );

        // Ephemeral per-compute worker (task 701) must be released automatically, while reserved (700) stays live!
        {
            let cancelled = driver.cancelled_tasks.lock().unwrap();
            assert!(cancelled.contains(&701), "Per-compute worker must be released automatically");
            assert!(!cancelled.contains(&700), "Reserved worker must stay warm after run");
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
    }
}
