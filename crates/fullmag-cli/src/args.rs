use clap::{Parser, Subcommand, ValueEnum};
use fullmag_ir::{
    BackendTarget, ExecutionMode, ExecutionPrecision, ExistingOutputIR, OutputDataFormatIR,
    TempCleanupIR,
};
use serde::Serialize;
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "fullmag", version = fullmag_build_info::version())]
#[command(
    about = "Rust-hosted Fullmag CLI for Python-authored ProblemIR validation, planning, and execution"
)]
#[command(
    override_usage = "fullmag <COMMAND>\n       fullmag [-i|--interactive] [--dev] <script.py> [--backend <auto|fdm|fem|hybrid>] [--mode <strict|extended|hybrid>] [--precision <single|double>] [--headless] [--checkpoint-only]"
)]
#[command(
    after_help = "Script mode examples:\n  fullmag examples/exchange_relax.py\n  fullmag --dev examples/exchange_relax.py\n  fullmag -i examples/exchange_relax.py\n\nBy default script.py writes one sibling script.zarr result bundle; --output-dir overrides that location.\nThe launcher gets the run horizon from the script itself.\nFor time evolution scripts define DEFAULT_UNTIL in the script.\nFor relaxation studies Fullmag derives the execution horizon from the study settings.\nDefault behavior serves the built control room from the embedded API unless --headless is passed.\nUse --dev to run the Next.js control room in dev mode.\nUse -i / --interactive to keep the session alive after the scripted stages finish so that more run/relax commands can be queued from the control room or API.\nUse --checkpoint-only with --headless to run supported FDM Run/Relax stages without periodic field or table output; the script must contain exactly one explicit SaveState stage."
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Parser, Debug)]
pub(crate) struct ScriptCli {
    pub script: PathBuf,
    #[arg(short = 'i', long, default_value_t = false)]
    pub interactive: bool,
    #[arg(long, value_enum)]
    pub backend: Option<BackendArg>,
    #[arg(long, value_enum, help = "Override execution device (auto, cpu, gpu).")]
    pub device: Option<DeviceArg>,
    #[arg(
        long,
        value_name = "TARGET",
        help = "Override GPU selection: auto, GPU-<uuid>, comma-separated UUID pool, or CUDA ordinal."
    )]
    pub gpu: Option<String>,
    #[arg(
        long,
        value_enum,
        help = "Smart GPU selection policy (auto, most_free_vram, least_utilized, highest_compute_capability)."
    )]
    pub gpu_policy: Option<GpuPolicyArg>,
    #[arg(long, value_enum)]
    pub mode: Option<ModeArg>,
    #[arg(long, value_enum)]
    pub precision: Option<PrecisionArg>,
    #[arg(long, help = "Explicit result directory override; default is a script sibling .zarr bundle.")]
    pub output_dir: Option<PathBuf>,
    #[arg(long, help = "Parent directory for private run scratch.")]
    pub temp_dir: Option<PathBuf>,
    #[arg(long, value_enum, help = "Override the authored result format.")]
    pub data_format: Option<OutputDataFormatArg>,
    #[arg(long, value_enum, help = "Override private-scratch cleanup policy.")]
    pub temp_cleanup: Option<TempCleanupArg>,
    #[arg(long, value_enum, help = "Behavior when the requested result directory exists.")]
    pub existing_output: Option<ExistingOutputArg>,
    #[arg(long)]
    pub initial_magnetization_state: Option<PathBuf>,
    #[arg(long)]
    pub initial_magnetization_state_format: Option<String>,
    #[arg(long)]
    pub initial_magnetization_state_dataset: Option<String>,
    #[arg(long)]
    pub initial_magnetization_state_sample_index: Option<i64>,
    #[arg(long = "workspace-root", default_value = ".fullmag/local-live/history")]
    pub session_root: PathBuf,
    #[arg(long, default_value_t = false)]
    pub headless: bool,
    #[arg(
        long,
        default_value_t = false,
        help = "Run headlessly without periodic/table artifacts; requires one explicit SaveState stage in a supported FDM Run/Relax pipeline."
    )]
    pub checkpoint_only: bool,
    #[arg(long, default_value_t = false)]
    pub dev: bool,
    #[arg(long)]
    pub json: bool,
    #[arg(
        long,
        help = "Port for the dev control room frontend (auto-selects 3000-3010 if omitted)"
    )]
    pub web_port: Option<u16>,
    #[arg(
        long,
        value_enum,
        help = "Where the Control Room opens: browser (default), desktop (Fullmag window) or none (same as --headless)."
    )]
    pub ui: Option<UiModeArg>,
    #[arg(
        long,
        help = "Explicit API port for this run; it must be free or already serve a compatible API."
    )]
    pub api_port: Option<u16>,
    #[arg(
        long,
        default_value_t = false,
        help = "Materialize the script, then wait for COMPUTE in the Control Room."
    )]
    pub wait_for_solve: bool,
    #[arg(
        long,
        value_name = "SHA256",
        help = "Abort with exit code 11, before executing anything, when the script bytes differ."
    )]
    pub expect_script_sha256: Option<String>,
    #[arg(
        long,
        value_name = "PATH",
        help = "Write a fullmag.script_run_receipt.v1 JSON document here on every exit path."
    )]
    pub receipt: Option<PathBuf>,
    #[arg(long, value_enum, hide = true)]
    pub launched_by: Option<LaunchedByArg>,
    #[arg(
        long,
        value_name = "ABS_PATH",
        help = "Explicit Python interpreter; ignored with a note when a packaged bundle owns Python."
    )]
    pub python: Option<PathBuf>,
}

impl ScriptCli {
    /// True when any option that makes this a host-managed run is present.
    /// Only managed runs use the documented exit codes and write receipts.
    pub(crate) fn is_managed(&self) -> bool {
        self.receipt.is_some() || self.expect_script_sha256.is_some() || self.launched_by.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum UiModeArg {
    Browser,
    Desktop,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum LaunchedByArg {
    Desktop,
    Cli,
    Python,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    Doctor,
    /// Serve FullMag API (and optionally static WebUI + runtime service) for local or remote/PCSS deployments
    Serve(ServeCli),
    /// Launch desktop UI shell
    Ui(UiCli),
    #[command(subcommand)]
    Runtime(RuntimeCommand),
    ExampleIr,
    ReferenceExchangeDemo {
        #[arg(long, default_value_t = 10)]
        steps: usize,
        #[arg(long, default_value_t = 1e-13)]
        dt: f64,
    },
    ValidateJson {
        path: PathBuf,
        #[arg(long, default_value_t = false)]
        migrate_v04: bool,
    },
    /// Export only the immutable preparation inputs of one verified saved antenna source.
    ExportAntennaSourcePreparation {
        #[arg(long)] store: PathBuf,
        #[arg(long)] source: PathBuf,
        #[arg(long)] output: PathBuf,
    },
    PlanJson {
        path: PathBuf,
        #[arg(long)]
        backend: Option<BackendArg>,
        #[arg(long, default_value_t = false)]
        execution_plan: bool,
    },
    /// Prepare submission JSON without accepting a run or starting a solver.
    PrepareRunJson {
        /// JSON containing the exact archive, expected_revision, explicit
        /// run_authoring, compiled Study/catalog and asset_paths.
        path: PathBuf,
        #[arg(long)]
        project_id: String,
        #[arg(long)]
        api_url: String,
    },
    /// Submit and materialize an immutable accepted-run request through the public API v2.
    RunJson {
        /// JSON containing archive_base64, RunIntent, StudyPlan, and StudyProblemCatalog.
        path: PathBuf,
        /// Fullmag API origin, for example http://127.0.0.1:8000.
        #[arg(long)]
        api_url: String,
        /// Accept the immutable intent without materializing its task catalog.
        #[arg(long, default_value_t = false)]
        submit_only: bool,
    },
    /// Capture a trusted readonly DSL script and submit its typed inspection pipeline.
    RunScriptAccepted {
        script: PathBuf,
        #[arg(long)] project: PathBuf,
        /// Published execution_profile.v1 JSON; Submit verifies its immutable version.
        #[arg(long)] execution_profile: PathBuf,
        /// Explicit CPU/memory/storage minimum reservation JSON.
        #[arg(long)] resources: PathBuf,
        #[arg(long)] idempotency_key: String,
        #[arg(long, required_unless_present = "prepare_only")] api_url: Option<String>,
        #[arg(long, default_value_t=false, conflicts_with = "prepare_only")] submit_only: bool,
        /// Capture and compile the exact request without Submit or Solve; preparation may run Python/meshing.
        #[arg(long, default_value_t=false)] prepare_only: bool,
    },
    /// Deprecated compatibility alias for `run-json`.
    #[command(hide = true)]
    SubmitRunJson {
        /// JSON containing archive_base64, RunIntent, StudyPlan, and StudyProblemCatalog.
        path: PathBuf,
        /// Fullmag API origin, for example http://127.0.0.1:8000.
        #[arg(long)]
        api_url: String,
        /// Accept the immutable intent without materializing its task catalog.
        #[arg(long, default_value_t = false)]
        submit_only: bool,
    },
    /// Execute a canonical ProblemIR directly for internal qualification tooling.
    #[command(hide = true)]
    RunProblemJsonDirect {
        path: PathBuf,
        #[arg(long)]
        until: f64,
        #[arg(long, default_value = "run_output")]
        output_dir: PathBuf,
    },
    /// Execute a kernel-level verification probe on the reference Rust FDM CPU elastodynamics engine.
    #[command(name = "fdm-cpu-mechanics-probe", hide = true)]
    FdmCpuMechanicsProbe {
        #[arg(long)]
        case: String,
    },
    #[command(name = "fdm-gpu-mechanics-probe", hide = true)]
    FdmGpuMechanicsProbe {
        #[arg(long)]
        case: String,
    },
    /// Execute a kernel-level verification probe on the ADR-0032 native CPU HPC FDM backend.
    #[command(name = "fdm-cpu-hpc-probe", hide = true)]
    FdmCpuHpcProbe {
        #[arg(long)]
        case: String,
    },
    /// Execute a kernel-level verification probe on the native FEM CPU mechanics core (Task 10).
    #[command(name = "fem-cpu-mechanics-probe", hide = true)]
    FemCpuMechanicsProbe {
        #[arg(long)]
        case: String,
    },
    /// Execute a kernel-level verification probe on the native FEM GPU mechanics core (Task 11).
    #[command(name = "fem-gpu-mechanics-probe", hide = true)]
    FemGpuMechanicsProbe {
        #[arg(long)]
        case: String,
    },
    /// Execute a kernel-level verification probe on the native FEM CPU HPC solvers (Task 12).
    #[command(name = "fem-cpu-hpc-probe", hide = true)]
    FemCpuHpcProbe {
        #[arg(long)]
        case: String,
    },
    /// Execute a kernel-level verification probe on the coupled FEM magnon-polaron solver (Task 13).
    #[command(name = "fem-magnon-polaron-probe", hide = true)]
    FemMagnonPolaronProbe {
        #[arg(long)]
        case: String,
    },
    /// Execute a kernel-level verification probe on the coupled FDM spectral solvers (Task 14).
    #[command(name = "fdm-spectral-probe", hide = true)]
    FdmSpectralProbe {
        #[arg(long)]
        case: String,
    },
    /// Resume an exact FDM CPU checkpoint, including Frozen Spins state.
    ResumeJson {
        /// Canonical ProblemIR JSON used to recreate and validate the plan.
        path: PathBuf,
        /// Raw FDM checkpoint JSON or a fullmag.backend_state.v1 envelope.
        #[arg(long)]
        checkpoint: PathBuf,
        /// Absolute simulation end time in seconds.
        #[arg(long)]
        until: f64,
    },
    #[command(hide = true)]
    ResolveRuntimeInvocation {
        #[arg(long, default_value_t = false)]
        shell: bool,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        raw_args: Vec<OsString>,
    },
    /// Internal allowlisted FEM eigen k worker.  This command is launched
    /// only by the runner's process pool and exchanges data through files.
    #[command(name = "__eigen-k-worker", hide = true)]
    EigenKWorker {
        #[arg(long)]
        request: PathBuf,
    },
    /// Session persistence commands (save, open, inspect, recover, gc)
    #[command(subcommand)]
    Session(SessionSubcommand),
    /// Project definition commands.  These never restore or start a runtime.
    #[command(subcommand)]
    Project(ProjectSubcommand),
    /// Static operations on a Python script. These never execute the script.
    #[command(subcommand)]
    Script(ScriptSubcommand),
}

#[derive(Subcommand)]
pub(crate) enum ScriptSubcommand {
    /// Print static facts about a script (hash, syntax, imports, environment reads).
    Inspect {
        /// Path to the Python script; it is read and parsed, never executed.
        path: PathBuf,
        /// Print the `fullmag.script_inspect.v1` JSON document.
        #[arg(long, default_value_t = false)]
        json: bool,
        /// Absolute path of the Python interpreter to use. Ignored, with a
        /// note in the output, when a packaged bundle owns Python.
        #[arg(long)]
        python: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
pub(crate) enum ProjectSubcommand {
    /// Open a project definition through the shared application repository.
    Open {
        /// Path to a current or legacy `.fms` project archive.
        path: PathBuf,
    },
}

#[derive(Subcommand)]
pub(crate) enum SessionSubcommand {
    /// Export the current session store as a portable .fms file
    Save {
        /// Output path for the .fms file
        path: PathBuf,
        /// Save profile: compact, solved, resume, archive
        #[arg(long, value_enum, default_value = "resume")]
        profile: SaveProfileArg,
        /// Session name override
        #[arg(long)]
        name: Option<String>,
    },
    /// Import and restore a .fms file into the session store
    Open {
        /// Path to the .fms file
        path: PathBuf,
    },
    /// Inspect a .fms file without importing
    Inspect {
        /// Path to the .fms file
        path: PathBuf,
    },
    /// List and manage crash-recovery snapshots
    Recover {
        /// Clear all recovery snapshots instead of listing them
        #[arg(long, default_value_t = false)]
        clear: bool,
    },
    /// Preview garbage collection; deletion requires --apply and a reviewed plan
    Gc {
        /// Session store root (defaults to .fullmag/local-live/session-store)
        #[arg(long)]
        store: Option<PathBuf>,
        /// Delete only candidates in --plan after revalidating the explicit --store
        #[arg(long, requires_all = ["store", "plan"])]
        apply: bool,
        /// JSON preview previously returned by this command
        #[arg(long)]
        plan: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum SaveProfileArg {
    Compact,
    Solved,
    Resume,
    Archive,
}

impl From<SaveProfileArg> for fullmag_session::SaveProfile {
    fn from(a: SaveProfileArg) -> Self {
        match a {
            SaveProfileArg::Compact => fullmag_session::SaveProfile::Compact,
            SaveProfileArg::Solved => fullmag_session::SaveProfile::Solved,
            SaveProfileArg::Resume => fullmag_session::SaveProfile::Resume,
            SaveProfileArg::Archive => fullmag_session::SaveProfile::Archive,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum ServeModeArg {
    Local,
    Remote,
    #[value(name = "remote-controlled")]
    RemoteControlled,
}

impl ServeModeArg {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
            Self::RemoteControlled => "remote-controlled",
        }
    }
}

#[derive(Parser, Debug)]
pub(crate) struct ServeCli {
    /// Server deployment mode (local, remote, or remote-controlled)
    #[arg(long, value_enum, default_value_t = ServeModeArg::Remote)]
    pub mode: ServeModeArg,
    /// TCP bind IP address (defaults to 127.0.0.1 for local, 0.0.0.0 for remote/remote-controlled)
    #[arg(long, value_name = "IP")]
    pub bind: Option<String>,
    /// TCP bind port (defaults to FULLMAG_API_PORT or 8081)
    #[arg(long, value_name = "PORT")]
    pub port: Option<u16>,
    /// Primary server data root directory for projects, scripts, results, and session files
    #[arg(long, value_name = "PATH")]
    pub data_root: Option<PathBuf>,
    /// Additional allowed server data root directory (repeatable)
    #[arg(long = "extra-data-root", value_name = "PATH")]
    pub extra_data_roots: Vec<PathBuf>,
    /// Node-local POSIX state root for SessionStore, CAS, locks, and temp staging
    #[arg(long, value_name = "PATH")]
    pub state_root: Option<PathBuf>,
    /// Node-local POSIX directory for workspace.db (defaults to state-root)
    #[arg(long, value_name = "PATH")]
    pub workspace_state_dir: Option<PathBuf>,
    /// Maximum streaming multipart upload size in bytes (1 MiB ..= 16 GiB, default 512 MiB)
    #[arg(long, value_name = "BYTES")]
    pub max_upload_bytes: Option<u64>,
    /// Static Control Room WebUI bundle directory (rejected in remote-controlled mode)
    #[arg(long, value_name = "PATH")]
    pub static_web_dir: Option<PathBuf>,
    /// Environment variable name supplying the Bearer auth token
    #[arg(long, value_name = "VAR", default_value = "FULLMAG_API_AUTH_TOKEN")]
    pub auth_token_env: String,
    /// Generate a cryptographically random 256-bit Bearer token and print it once (or write to --auth-token-file)
    #[arg(long, default_value_t = false)]
    pub generate_auth_token: bool,
    /// Write the generated auth token to a mode-0600 file instead of printing it on stderr
    #[arg(long, value_name = "PATH", requires = "generate_auth_token")]
    pub auth_token_file: Option<PathBuf>,
    /// Comma-separated allowed CORS origins for cross-origin browser access
    #[arg(long, value_name = "ORIGINS")]
    pub cors_allow_origins: Option<String>,
    /// Explicitly allow non-loopback startup without Bearer auth (only behind an authenticating OAuth proxy)
    #[arg(long, default_value_t = false)]
    pub allow_insecure_no_auth: bool,
    /// Disable supervision of fullmag-runtime-service and run fullmag-api standalone
    #[arg(long, default_value_t = false)]
    pub no_runtime_service: bool,
}

#[derive(Parser, Debug)]
pub(crate) struct UiCli {
    /// Optional script to open directly in workspace
    pub script: Option<PathBuf>,
    #[arg(long, value_enum)]
    pub backend: Option<BackendArg>,
    #[arg(long, value_enum, help = "Override execution device (auto, cpu, gpu).")]
    pub device: Option<DeviceArg>,
    #[arg(
        long,
        value_name = "TARGET",
        help = "Override GPU selection: auto, GPU-<uuid>, comma-separated UUID pool, or CUDA ordinal."
    )]
    pub gpu: Option<String>,
    #[arg(
        long,
        value_enum,
        help = "Smart GPU selection policy (auto, most_free_vram, least_utilized, highest_compute_capability)."
    )]
    pub gpu_policy: Option<GpuPolicyArg>,
    #[arg(long, value_enum)]
    pub mode: Option<ModeArg>,
    #[arg(long, value_enum)]
    pub precision: Option<PrecisionArg>,
    /// Use the frontend dev server with hot updates instead of static assets
    #[arg(long, default_value_t = false)]
    pub dev: bool,
    #[arg(
        long,
        help = "Port for the dev control room frontend (auto-selects 3000-3010 if omitted)"
    )]
    pub web_port: Option<u16>,
}

#[derive(Subcommand)]
pub(crate) enum RuntimeCommand {
    /// Inspect an existing quiescent ledger without initializing or mutating it.
    #[command(name = "ledger-relocation-inspect", hide = true)]
    LedgerRelocationInspect {
        #[arg(long)]
        ledger_root: PathBuf,
        #[arg(long)]
        host_id: String,
        /// Keep native read fences until the exact stdin command "release\n".
        #[arg(long)]
        hold_fence: bool,
    },
    /// Validate a copied ledger against exact native source evidence.
    #[command(name = "ledger-relocation-preview", hide = true)]
    LedgerRelocationPreview {
        #[arg(long)]
        ledger_root: PathBuf,
        #[arg(long)]
        host_id: String,
        #[arg(long)]
        expected_inspection: PathBuf,
        #[arg(long)]
        expected_inspection_sha256: String,
    },
    /// Internal native-thread proof of the observer pause protocol.
    #[command(hide = true)]
    VerifyDevelopmentObserverPause,
    /// Internal managed end-to-end proof of the native restart consumer.
    #[command(hide = true)]
    VerifyDevelopmentRestartConsumer,
    /// Internal managed diagnostic for the native CLI owner protocol.
    #[command(hide = true)]
    VerifyDevelopmentApiOwner,
    /// Internal managed probe of the native replacement completion client.
    #[command(hide = true)]
    VerifyDevelopmentCompletionOwner,
    /// Initialize only a new explicitly scoped accepted store.
    #[command(hide = true)]
    InitializeScopedAcceptedStore,
    /// Bootstrap the fixed accepted store inside the attested Docker runtime.
    #[command(hide = true)]
    InitializeDockerAcceptedStore,
    /// Initialize a pinned host policy for a never-started application store.
    #[command(hide = true)]
    InitializeHostApplication {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        config_sha256: String,
    },
    /// Read-only canonical terminal-run evidence for a pinned application.
    #[command(name = "service-inspect-terminal-run", hide = true)]
    ServiceInspectTerminalRun {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        config_sha256: String,
        #[arg(long)]
        run_id: String,
    },
    /// Read-only canonical held-manual evidence for explicit v4 recovery.
    #[command(name = "service-inspect-held-manual-run", hide = true)]
    ServiceInspectHeldManualRun {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        config_sha256: String,
        #[arg(long)]
        run_id: String,
    },
    /// Recover one exactly pinned unknown native service owner after a durable
    /// empty-store and host-quiescence proof.
    ServiceRecover {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        request: PathBuf,
        #[arg(long)]
        request_sha256: String,
    },
    /// Validate a retained runtime snapshot without changing the runtime or store.
    #[command(name = "validate-retained-snapshot")]
    ValidateRetainedSnapshot {
        #[arg(long)]
        store: PathBuf,
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        config_sha256: String,
        #[arg(long)]
        request: PathBuf,
        #[arg(long)]
        request_sha256: String,
    },
    /// Report recovery request support without opening a store or config.
    #[command(name = "service-container-recovery-capabilities", hide = true)]
    ServiceContainerRecoveryCapabilities,
    /// Recover one exactly pinned stopped Docker service container namespace
    /// after an authoritative managed teardown attestation.
    #[command(name = "service-recover-container", hide = true)]
    ServiceRecoverContainer {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        request: PathBuf,
        #[arg(long)]
        request_sha256: String,
        #[arg(long)]
        attestation: PathBuf,
        #[arg(long)]
        attestation_sha256: String,
    },
    /// Validate container recovery under native locks without writing runtime evidence.
    #[command(name = "service-preview-container-recovery", hide = true)]
    ServicePreviewContainerRecovery {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        request: PathBuf,
        #[arg(long)]
        request_sha256: String,
        #[arg(long)]
        attestation: PathBuf,
        #[arg(long)]
        attestation_sha256: String,
    },
    /// Internal managed proof of one-shot durable handoff acceptance.
    #[command(hide = true)]
    VerifyDevelopmentHandoffCommit {
        #[arg(long)]
        store: PathBuf,
        #[arg(long)]
        corrupt_store: PathBuf,
    },
    /// Internal managed proof of an existing cold accepted-store reservation.
    #[command(hide = true)]
    VerifyDevelopmentColdIdle {
        #[arg(long)]
        config: PathBuf,
    },
    /// Internal managed proof of the production client's idle service drain.
    #[command(hide = true)]
    VerifyDevelopmentServiceDrain {
        #[arg(long)]
        config: PathBuf,
    },
    /// Internal operator-level start/attach for an explicitly selected store.
    #[command(hide = true)]
    ServiceEnsure {
        #[arg(long)]
        config: PathBuf,
    },
    /// Internal pinned terminal drain for a container-owned accepted service.
    #[command(hide = true)]
    ServiceDrainConfirmed {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        expected_owner: PathBuf,
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(1..=30))]
        timeout_seconds: u64,
    },
    /// Observe an already running native service without starting or stopping it.
    ServiceStatus {
        #[arg(long)]
        store: PathBuf,
        #[arg(long)]
        target: String,
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u64).range(1..=30))]
        timeout_seconds: u64,
    },
    /// Internal read-only cold integrity gate for one pinned completed inspection.
    #[command(hide = true)]
    VerifySavedInspection {
        #[arg(long)] store: PathBuf,
        #[arg(long)] project_id: String,
        #[arg(long)] run_id: String,
        #[arg(long)] task_id: String,
        #[arg(long)] attempt_id: String,
        #[arg(long)] ownership_epoch: u64,
        #[arg(long)] object_ref: String,
    },
    /// Internal cold integrity gate for an explicitly pinned saved FEM tensor.
    #[command(hide = true)]
    VerifySavedFemSnapshot {
        #[arg(long)]
        store: std::path::PathBuf,
        #[arg(long)]
        source: std::path::PathBuf,
        #[arg(long)]
        source_artifact_id: String,
    },
    /// Diagnose installed runtime packs and host capabilities
    Doctor,
    /// Print native FEM CPU/GPU availability from the linked runtime
    FemAvailability {
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// List physical GPUs, compiled CUDA architecture compatibility, reservations, and smart recommendation
    Gpus {
        #[arg(long, default_value_t = false)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DeviceArg {
    Auto,
    Cpu,
    Gpu,
}

#[derive(Debug, Clone, Copy, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub(crate) enum GpuPolicyArg {
    Auto,
    MostFreeVram,
    LeastUtilized,
    HighestComputeCapability,
}

impl From<GpuPolicyArg> for fullmag_ir::GpuSelectionPolicyIR {
    fn from(value: GpuPolicyArg) -> Self {
        match value {
            GpuPolicyArg::Auto => Self::Auto,
            GpuPolicyArg::MostFreeVram => Self::MostFreeVram,
            GpuPolicyArg::LeastUtilized => Self::LeastUtilized,
            GpuPolicyArg::HighestComputeCapability => Self::HighestComputeCapability,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BackendArg {
    Auto,
    Fdm,
    Fem,
    Hybrid,
}

#[derive(Debug, Clone, Copy, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ModeArg {
    Strict,
    Extended,
    Hybrid,
}

#[derive(Debug, Clone, Copy, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PrecisionArg {
    Single,
    Double,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum OutputDataFormatArg {
    Zarr,
    #[value(alias = "h5")]
    Hdf5,
}

impl From<OutputDataFormatArg> for OutputDataFormatIR {
    fn from(value: OutputDataFormatArg) -> Self {
        match value {
            OutputDataFormatArg::Zarr => Self::Zarr,
            OutputDataFormatArg::Hdf5 => Self::Hdf5,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum TempCleanupArg {
    OnSuccess,
    Always,
    Never,
}

impl From<TempCleanupArg> for TempCleanupIR {
    fn from(value: TempCleanupArg) -> Self {
        match value {
            TempCleanupArg::OnSuccess => Self::OnSuccess,
            TempCleanupArg::Always => Self::Always,
            TempCleanupArg::Never => Self::Never,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum ExistingOutputArg {
    Timestamp,
    Error,
    /// Start or resume a headless FEM script with Zarr output.
    Continue,
}

impl From<ExistingOutputArg> for ExistingOutputIR {
    fn from(value: ExistingOutputArg) -> Self {
        match value {
            ExistingOutputArg::Timestamp => Self::Timestamp,
            ExistingOutputArg::Error => Self::Error,
            ExistingOutputArg::Continue => Self::Continue,
        }
    }
}

impl From<BackendArg> for BackendTarget {
    fn from(value: BackendArg) -> Self {
        match value {
            BackendArg::Auto => BackendTarget::Auto,
            BackendArg::Fdm => BackendTarget::Fdm,
            BackendArg::Fem => BackendTarget::Fem,
            BackendArg::Hybrid => BackendTarget::Hybrid,
        }
    }
}

impl From<ModeArg> for ExecutionMode {
    fn from(value: ModeArg) -> Self {
        match value {
            ModeArg::Strict => ExecutionMode::Strict,
            ModeArg::Extended => ExecutionMode::Extended,
            ModeArg::Hybrid => ExecutionMode::Hybrid,
        }
    }
}

impl From<PrecisionArg> for ExecutionPrecision {
    fn from(value: PrecisionArg) -> Self {
        match value {
            PrecisionArg::Single => ExecutionPrecision::Single,
            PrecisionArg::Double => ExecutionPrecision::Double,
        }
    }
}

pub(crate) fn backend_target_name(value: BackendTarget) -> &'static str {
    match value {
        BackendTarget::Auto => "auto",
        BackendTarget::Fdm => "fdm",
        BackendTarget::Fem => "fem",
        BackendTarget::Hybrid => "hybrid",
    }
}

pub(crate) fn execution_mode_name(value: ExecutionMode) -> &'static str {
    match value {
        ExecutionMode::Strict => "strict",
        ExecutionMode::Extended => "extended",
        ExecutionMode::Hybrid => "hybrid",
    }
}

pub(crate) fn execution_precision_name(value: ExecutionPrecision) -> &'static str {
    match value {
        ExecutionPrecision::Single => "single",
        ExecutionPrecision::Double => "double",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_mode_accepts_checkpoint_only_flag() {
        let parsed = ScriptCli::try_parse_from([
            "fullmag",
            "--headless",
            "--checkpoint-only",
            "examples/she_m1.py",
        ])
        .expect("checkpoint-only arguments should parse");
        assert!(parsed.headless);
        assert!(parsed.checkpoint_only);
    }

    #[test]
    fn script_mode_accepts_device_gpu_and_gpu_policy_flags() {
        let parsed = ScriptCli::try_parse_from([
            "fullmag",
            "--device",
            "gpu",
            "--gpu",
            "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f",
            "--gpu-policy",
            "most-free-vram",
            "examples/exchange_relax.py",
        ])
        .expect("GPU flags should parse");
        assert!(matches!(parsed.device, Some(DeviceArg::Gpu)));
        assert_eq!(
            parsed.gpu.as_deref(),
            Some("GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f")
        );
        assert!(matches!(
            parsed.gpu_policy,
            Some(GpuPolicyArg::MostFreeVram)
        ));
    }
}
