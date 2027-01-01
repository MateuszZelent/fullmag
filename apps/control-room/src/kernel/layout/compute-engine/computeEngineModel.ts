import type {
  ComputeStageCatalogEntry,
  ComputeStageRoutingCatalog,
  EngineTarget,
  HandoffDirection,
  HybridRunSummary,
  LocalExecutionLane,
  MicroLabPoolPartition,
  MicroLabRequestedDevice,
  RemoteEnginePolicy,
  StageFamilyId,
  StudySweepDagPlanPreview,
  SubmitStudySweepDagRequest,
  SweepStatePolicyKind,
} from "@/kernel/api/apiTypes";
import {
  primaryRunnerDevice,
  runnerSupportsCapability,
  type RunnerConfiguration,
} from "@/kernel/api/microLabRunners";
import {
  readStudyStageSource,
  type StudyPipelineSweepNodeSnapshot,
  type StudyPipelineTreeNode,
} from "@/shared/domain/study/studyStageSource";
import {
  PCSS_DEFAULT_MEMORY_GB,
  PCSS_DEFAULT_NUM_CPUS,
} from "@/shared/compute/pcssResourceLimits";
import {
  computeEffectiveSweepParallelism,
  computeSweepAxisCaseCount,
  inferSweepInvalidationScope,
  MAX_SWEEP_WORKERS,
  type ResolvedSweepInvalidationScope,
} from "@/shared/domain/study/sweepLoopModel";

export interface ReservedDurationPreset {
  readonly minutes: number;
  readonly shortLabel: string;
  readonly slurmHms: string;
  readonly detail: string;
}

export const RESERVED_DURATION_PRESETS: readonly ReservedDurationPreset[] = [
  { minutes: 30, shortLabel: "30m", slurmHms: "00:30:00", detail: "Quick interactive check" },
  { minutes: 60, shortLabel: "1h", slurmHms: "01:00:00", detail: "Short solve block" },
  { minutes: 120, shortLabel: "2h", slurmHms: "02:00:00", detail: "Iterative prototyping" },
  { minutes: 240, shortLabel: "4h", slurmHms: "04:00:00", detail: "Half-day warm engine" },
  { minutes: 480, shortLabel: "8h", slurmHms: "08:00:00", detail: "Full workday session" },
  { minutes: 720, shortLabel: "12h", slurmHms: "12:00:00", detail: "Overnight warm engine" },
  { minutes: 1440, shortLabel: "24h", slurmHms: "24:00:00", detail: "1-day multi-study block" },
  { minutes: 4320, shortLabel: "3d", slurmHms: "72:00:00", detail: "Multi-day campaign" },
  { minutes: 10080, shortLabel: "7d", slurmHms: "168:00:00", detail: "Maximum 7-day lease" },
];

export const MULTI_DAY_JWT_WARNING_MINUTES = 480;

export const FALLBACK_STAGE_CATALOG: ComputeStageRoutingCatalog = {
  schema_version: "fullmag.compute_stage_routing_catalog.v1",
  groups: [
    {
      group_id: "domain_mesh_aux",
      label: "Domain, Mesh & Auxiliary Solvers",
      description: "Geometry discretization, shared-domain FEM/FDM meshes, antenna fields, and field/energy evaluation.",
    },
    {
      group_id: "equilibrium_time",
      label: "Equilibrium & Time-Domain",
      description: "Magnetization relaxation, LLG/STT/SOT time evolution, and FFT spectral postprocessing.",
    },
    {
      group_id: "spectral_modal_nonlinear",
      label: "Spectral, Modal & Nonlinear",
      description: "Linear/nonlinear eigensolvers, FMR frequency response, dispersion, Floquet stability, NEP, and auto-oscillators.",
    },
    {
      group_id: "sweeps_macro",
      label: "Sweeps & Macro Loops",
      description: "Hysteresis loops, I-V and bias current sweeps, RF sweeps, and parameter batch expansions.",
    },
  ],
  compute_stages: [
    { stage_kind: "mesh", display_name: "Mesh Build (FEM / FDM)", group_id: "domain_mesh_aux", supports_pool: false, sequential_only: true, recommended_hybrid_target: "local", description: "Gmsh tetrahedral FEM shared-domain mesh or FDM grid materialization.", handoff_artifacts: ["mesh.msh", "mesh_content_sha256", "node_indexing_sha256"] },
    { stage_kind: "antenna_field_solve", display_name: "Antenna Field Solve", group_id: "domain_mesh_aux", supports_pool: false, sequential_only: true, recommended_hybrid_target: "local", description: "Conductor electrostatics/magnetostatics V/J/H excitation field solve.", handoff_artifacts: ["antenna_fields.zarr", "conductor_manifest.json"] },
    { stage_kind: "compute_fields", display_name: "Compute Fields", group_id: "domain_mesh_aux", supports_pool: false, sequential_only: true, recommended_hybrid_target: "local", description: "Materialize effective fields and observables.", handoff_artifacts: ["fields.zarr", "scalar_summary.json"] },
    { stage_kind: "compute_energies", display_name: "Compute Energies", group_id: "domain_mesh_aux", supports_pool: false, sequential_only: true, recommended_hybrid_target: "local", description: "Evaluate micromagnetic energy terms.", handoff_artifacts: ["energies.json"] },
    { stage_kind: "relax", display_name: "Relax / Equilibrium", group_id: "equilibrium_time", supports_pool: false, sequential_only: true, recommended_hybrid_target: "local", description: "Overdamped LLG, energy minimization, and certified FEM equilibrium.", handoff_artifacts: ["m_relaxed.zarr", "FMMRHL01.cert", "operator_input_signature_sha256"] },
    { stage_kind: "run", display_name: "Time Evolution (Run)", group_id: "equilibrium_time", supports_pool: false, sequential_only: true, recommended_hybrid_target: "pcss_reserved", description: "Time-domain LLG/STT/SOT/thermal integration and RF pulse dynamics.", handoff_artifacts: ["table.csv", "trajectory.zarr", "final_m.zarr"] },
    { stage_kind: "fft_response", display_name: "FFT Response", group_id: "equilibrium_time", supports_pool: false, sequential_only: true, recommended_hybrid_target: "local", description: "Time-to-frequency FFT spectral response from trajectory snapshots.", handoff_artifacts: ["fft_spectrum.zarr", "fft_peaks.json"] },
    { stage_kind: "eigenmodes", display_name: "Eigenmodes (Modal)", group_id: "spectral_modal_nonlinear", supports_pool: true, sequential_only: false, recommended_hybrid_target: "pcss_per_compute", description: "Matrix-free Krylov / dense modal eigensolve across k-points or bias sweeps.", handoff_artifacts: ["eigenmodes.zarr", "frequencies.csv", "mode_profiles.zarr"] },
    { stage_kind: "frequency_response", display_name: "Frequency Response (FMR)", group_id: "spectral_modal_nonlinear", supports_pool: true, sequential_only: false, recommended_hybrid_target: "pcss_per_compute", description: "Linear dynamic susceptibility and FMR absorption spectra.", handoff_artifacts: ["fmr_spectrum.csv", "susceptibility.zarr"] },
    { stage_kind: "nonlinear_frequency_response", display_name: "Nonlinear Frequency Response (PALC)", group_id: "spectral_modal_nonlinear", supports_pool: true, sequential_only: false, recommended_hybrid_target: "pcss_per_compute", description: "Pseudo-arclength continuation of nonlinear forced periodic orbits.", handoff_artifacts: ["palc_branches.zarr", "bifurcations.json"] },
    { stage_kind: "nonlinear_dispersion", display_name: "Nonlinear Dispersion", group_id: "spectral_modal_nonlinear", supports_pool: true, sequential_only: false, recommended_hybrid_target: "pcss_per_compute", description: "Amplitude-dependent spin-wave dispersion shifts.", handoff_artifacts: ["nonlinear_dispersion.zarr"] },
    { stage_kind: "floquet_stability", display_name: "Floquet Stability", group_id: "spectral_modal_nonlinear", supports_pool: true, sequential_only: false, recommended_hybrid_target: "pcss_per_compute", description: "Floquet multiplier and parametric instability analysis.", handoff_artifacts: ["floquet_multipliers.zarr", "stability_map.json"] },
    { stage_kind: "dispersive_nep", display_name: "Dispersive NEP", group_id: "spectral_modal_nonlinear", supports_pool: true, sequential_only: false, recommended_hybrid_target: "pcss_per_compute", description: "Nonlinear eigenvalue problem for frequency-dispersive dynamic demag.", handoff_artifacts: ["nep_roots.zarr"] },
    { stage_kind: "nonlinear_auto_oscillator", display_name: "Nonlinear Auto-Oscillator", group_id: "spectral_modal_nonlinear", supports_pool: true, sequential_only: false, recommended_hybrid_target: "pcss_per_compute", description: "Limit-cycle continuation and phase-noise analysis for STNO/SHNO.", handoff_artifacts: ["limit_cycles.zarr", "oscillator_metrics.json"] },
    { stage_kind: "hysteresis", display_name: "Hysteresis Loop", group_id: "sweeps_macro", supports_pool: false, sequential_only: true, recommended_hybrid_target: "pcss_reserved", description: "History-dependent sequential field sweep with branch continuation.", handoff_artifacts: ["hysteresis_loop.csv", "branch_states.zarr"] },
    { stage_kind: "iv_sweep", display_name: "I-V Sweep", group_id: "sweeps_macro", supports_pool: true, sequential_only: false, recommended_hybrid_target: "pcss_per_compute", description: "Current-voltage sweep across transport/MTJ operating points.", handoff_artifacts: ["iv_curve.csv", "iv_states.zarr"] },
    { stage_kind: "bias_current_sweep", display_name: "Bias Current Sweep", group_id: "sweeps_macro", supports_pool: true, sequential_only: false, recommended_hybrid_target: "pcss_per_compute", description: "Sweep of DC bias current density across spin-torque regimes.", handoff_artifacts: ["bias_current_sweep.csv", "states.zarr"] },
    { stage_kind: "rf_frequency_sweep", display_name: "RF Frequency Sweep", group_id: "sweeps_macro", supports_pool: true, sequential_only: false, recommended_hybrid_target: "pcss_per_compute", description: "Driven RF excitation frequency sweep.", handoff_artifacts: ["rf_sweep.csv", "rf_response.zarr"] },
    { stage_kind: "parameter_sweep", display_name: "Parameter Sweep (Batch)", group_id: "sweeps_macro", supports_pool: true, sequential_only: false, recommended_hybrid_target: "pcss_per_compute", description: "General multi-parameter sweep / batch expansion manifest.", handoff_artifacts: ["sweep_manifest.json", "sweep_results.zarr"] },
  ],
  pipeline_input_nodes: [
    { stage_kind: "set_field", display_name: "Set Field", role: "Pipeline input configuration" },
    { stage_kind: "set_current", display_name: "Set Current", role: "Pipeline input configuration" },
    { stage_kind: "set_transport_current", display_name: "Set Transport Current", role: "Pipeline input configuration" },
    { stage_kind: "set_spin_torque_enabled", display_name: "Toggle Spin Torque", role: "Pipeline input configuration" },
    { stage_kind: "add_field_drive", display_name: "Add Field Drive", role: "Pipeline input configuration" },
    { stage_kind: "add_mask_field_drive", display_name: "Add Mask Field Drive", role: "Pipeline input configuration" },
    { stage_kind: "update_mask_field_drive", display_name: "Update Mask Field Drive", role: "Pipeline input configuration" },
    { stage_kind: "remove_field_drive", display_name: "Remove Field Drive", role: "Pipeline input configuration" },
    { stage_kind: "table_autosave", display_name: "Table Autosave", role: "Output schedule configuration" },
    { stage_kind: "autosave", display_name: "Field Autosave", role: "Output schedule configuration" },
    { stage_kind: "change_device", display_name: "Change Device", role: "Runtime device transition directive" },
    { stage_kind: "save_state", display_name: "Save State", role: "State checkpoint I/O" },
    { stage_kind: "load_state", display_name: "Load State", role: "State hydration I/O" },
    { stage_kind: "export", display_name: "Export Artifact", role: "Artifact export step" },
  ],
  reserved_duration_presets_minutes: RESERVED_DURATION_PRESETS.map((p) => p.minutes),
  min_reserved_minutes: 30,
  max_reserved_minutes: 10080,
};

export function createDefaultRemoteEnginePolicy(
  catalog: ComputeStageRoutingCatalog = FALLBACK_STAGE_CATALOG,
): RemoteEnginePolicy {
  const stage_kind_routes: Record<string, EngineTarget> = {};
  for (const stage of catalog.compute_stages) {
    stage_kind_routes[stage.stage_kind] = "local";
  }
  return {
    default_target: "local",
    local_lane: "auto",
    transfer_mode: "smart_sync",
    stage_kind_routes,
    stage_overrides: {},
    pcss_defaults: {
      partition: "proxima",
      requested_device: "gpu",
      num_cpus: PCSS_DEFAULT_NUM_CPUS,
      memory_gb: PCSS_DEFAULT_MEMORY_GB,
      reserved_duration_minutes: 240,
      idle_auto_release_minutes: 60,
      pool_max_workers: 4,
      per_compute_time_limit: "02:00:00",
      failure_policy: "continue_independent",
      share_reservation_across_projects: true,
      non_blocking_per_compute: true,
    },
  };
}

export type RoutingPresetId = "all-local" | "hybrid-spectral" | "all-reserved" | "all-batch";

export function applyRoutingPreset(
  policy: RemoteEnginePolicy,
  preset: RoutingPresetId,
  catalog: ComputeStageRoutingCatalog,
): RemoteEnginePolicy {
  const stage_kind_routes: Record<string, EngineTarget> = {};
  for (const stage of catalog.compute_stages) {
    if (preset === "all-local") {
      stage_kind_routes[stage.stage_kind] = "local";
    } else if (preset === "hybrid-spectral") {
      stage_kind_routes[stage.stage_kind] = stage.recommended_hybrid_target;
    } else if (preset === "all-reserved") {
      stage_kind_routes[stage.stage_kind] = "pcss_reserved";
    } else {
      stage_kind_routes[stage.stage_kind] = "pcss_per_compute";
    }
  }
  const default_target: EngineTarget =
    preset === "all-local" || preset === "hybrid-spectral"
      ? "local"
      : preset === "all-reserved"
        ? "pcss_reserved"
        : "pcss_per_compute";
  return {
    ...policy,
    default_target,
    stage_kind_routes,
    stage_overrides: {},
  };
}

export function applyGroupRouting(
  policy: RemoteEnginePolicy,
  groupId: StageFamilyId,
  target: EngineTarget,
  catalog: ComputeStageRoutingCatalog,
): RemoteEnginePolicy {
  const nextRoutes = { ...policy.stage_kind_routes };
  for (const stage of catalog.compute_stages) {
    if (stage.group_id === groupId) {
      nextRoutes[stage.stage_kind] = target;
    }
  }
  return {
    ...policy,
    stage_kind_routes: nextRoutes,
  };
}

export function detectActivePreset(
  policy: RemoteEnginePolicy,
  catalog: ComputeStageRoutingCatalog,
): RoutingPresetId | null {
  if (Object.keys(policy.stage_overrides).length > 0) return null;
  const presets: RoutingPresetId[] = [
    "all-local",
    "hybrid-spectral",
    "all-reserved",
    "all-batch",
  ];
  for (const preset of presets) {
    const candidate = applyRoutingPreset(policy, preset, catalog);
    const matches = catalog.compute_stages.every(
      (s) =>
        (policy.stage_kind_routes[s.stage_kind] ?? policy.default_target) ===
        candidate.stage_kind_routes[s.stage_kind],
    );
    if (matches) return preset;
  }
  return null;
}

export interface StudyDagStageItem {
  readonly stage_id: string;
  readonly label: string;
  readonly stage_kind: string;
  readonly enabled: boolean;
  readonly grouped: boolean;
  readonly macro: boolean;
}

const PIPELINE_CONFIG_KIND_SET = new Set(
  FALLBACK_STAGE_CATALOG.pipeline_input_nodes.map((n) => n.stage_kind),
);
const RUNNER_UNSUPPORTED_CONTROL_KINDS = new Set(["change_device", "save_state", "load_state", "export"]);

function normalizeStageKindForUi(raw: string): string {
  const lower = raw.trim().toLowerCase();
  switch (lower) {
    case "relaxation":
    case "relax_run":
      return "relax";
    case "time_evolution":
      return "run";
    case "flat_eigenmodes":
    case "fem_eigenmodes":
    case "kpoint":
    case "kpath":
    case "bias_field_sweep":
      return "eigenmodes";
    case "hysteresis_loop":
    case "field_sweep_relax":
    case "field_sweep_relax_snapshot":
      return "hysteresis";
    case "field_only":
      return "compute_fields";
    case "mesh_build":
    case "build_mesh":
      return "mesh";
    default:
      return lower;
  }
}

function record(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null ? value as Record<string, unknown> : {};
}

function unsupportedRunnerNodeReason(node: unknown): "macro" | "control" | null {
  const stage = record(node);
  if (stage.enabled === false) return null;
  if (stage.node_kind === "macro" || typeof stage.macro_kind === "string") return "macro";
  const rawKind = typeof stage.kind === "string" ? stage.kind : stage.stage_kind;
  if (typeof rawKind === "string" && RUNNER_UNSUPPORTED_CONTROL_KINDS.has(normalizeStageKindForUi(rawKind))) {
    return "control";
  }
  if (Array.isArray(stage.children)) {
    for (const child of stage.children) {
      const reason = unsupportedRunnerNodeReason(child);
      if (reason) return reason;
    }
  }
  return null;
}

/** Match the committed SceneDocument, including legacy flat studies. */
export function extractStudyDagStages(scene: unknown): readonly StudyDagStageItem[] {
  const root = record(scene);
  const study = record(root.study ?? record(root.scene).study ?? root);
  const pipeline = record(study.study_pipeline);
  const extracted: StudyDagStageItem[] = [];
  const visit = (nodes: unknown[], flat: boolean, grouped: boolean) => {
    nodes.forEach((value, index) => {
      const stage = record(value);
      if (stage.enabled === false) return;
      if (Array.isArray(stage.children)) {
        visit(stage.children, false, true);
        return;
      }
      const rawKind = flat ? stage.kind : stage.stage_kind ?? stage.macro_kind;
      if (typeof rawKind !== "string") return;
      const kind = normalizeStageKindForUi(rawKind);
      if (PIPELINE_CONFIG_KIND_SET.has(kind)) return;
      const id = flat ? stage.stage_id : stage.id;
      extracted.push({
        stage_id: typeof id === "string" && id.trim() ? id : "scene-stage-" + index,
        label: typeof stage.label === "string" && stage.label.trim()
          ? stage.label.trim()
          : kind.replaceAll("_", " "),
        stage_kind: kind,
        enabled: true,
        grouped,
        macro: (!flat && stage.node_kind === "macro") || typeof stage.macro_kind === "string",
      });
    });
  };
  if (Array.isArray(pipeline.nodes)) visit(pipeline.nodes, false, false);
  else if (Array.isArray(study.stages)) visit(study.stages, true, false);
  return extracted;
}

/** The MPI bridge preserves state only between consecutive primitive Run stages. */
export function cpuMpiStudyStagesProblem(scene: unknown): string | null {
  const unsupported = "CPU MPI requires a linear sequence of Run stages without groups, macros or sweeps.";
  const override = "CPU MPI requires default magnetization continuation between Run stages.";
  const root = record(scene);
  const study = record(root.study ?? record(root.scene).study ?? root);
  const pipeline = study.study_pipeline;
  const nodes = pipeline != null ? record(pipeline).nodes : study.stages;
  if (!Array.isArray(nodes) || nodes.length > 128) return unsupported;
  let active = 0;
  const ids = new Set<string>();
  for (const [index, value] of nodes.entries()) {
    const node = record(value);
    if ((node.node_kind != null && node.node_kind !== "primitive") || Array.isArray(node.children) ||
        typeof node.macro_kind === "string") return unsupported;
    const kind = pipeline != null ? node.stage_kind : node.kind;
    if (typeof kind !== "string" || normalizeStageKindForUi(kind) !== "run") return unsupported;
    const rawId = pipeline != null ? node.id : node.stage_id ?? `scene-stage-${index}`;
    if (typeof rawId !== "string" || !/^[A-Za-z0-9._-]{1,128}$/.test(rawId) ||
        rawId === "." || rawId === ".." || ids.has(rawId)) {
      return "CPU MPI requires distinct, valid Run stage IDs.";
    }
    const payload = pipeline != null ? record(node.payload) : node;
    if (["initial_state_ref", "initial_state", "initial_state_overlay", "state_source", "start_from",
         "magnetization_assignments", "initial_magnetization", "stage_magnetization_assignments", "inputs"]
        .some(key => Object.hasOwn(payload, key))) return override;
    if (payload.interactive_session_requested === true || payload.wait_for_solve === true) return unsupported;
    ids.add(rawId);
    if (node.enabled !== false) active++;
  }
  if (active > 1 && study.initial_state != null) return override;
  return active ? null : unsupported;
}

/** Informative preflight. The coordinator rechecks the frozen study and the image pin. */
export function runnerStudyProblem(
  scene: unknown,
  runner: { configuration: Pick<RunnerConfiguration, "partition">; lanes: readonly string[] },
): string | null {
  const root = record(scene);
  const study = record(root.study ?? record(root.scene).study ?? root);
  const method = typeof study.requested_backend === "string"
    ? study.requested_backend.toLowerCase()
    : null;
  const precision = typeof study.requested_precision === "string"
    ? study.requested_precision.toLowerCase()
    : null;
  const requested = study.requested_device;
  const primaryDevice = primaryRunnerDevice(runner.configuration.partition);
  if (!primaryDevice) {
    return "The runner's primary device is not recognized. Choose a runner with a reported CPU or GPU allocation.";
  }
  if (requested != null && requested !== "auto" && requested !== "cpu" && requested !== "gpu") {
    return "This simulation's device request is not recognized. Choose Auto, CPU or GPU in its execution settings.";
  }
  const device = requested === "cpu" || requested === "gpu" ? requested : primaryDevice;
  if (device === "gpu" && primaryDevice === "cpu") {
    return "This reservation is CPU-only. Choose a node with a GPU or set this simulation's device to Auto or CPU.";
  }
  if (method !== "fdm" && method !== "fem") {
    return "This simulation's solver is not recognized. Select FDM or FEM in its execution settings before using a shared runner.";
  }
  if (precision !== "single" && precision !== "double") {
    return "This simulation's precision is not recognized. Select Single or Double in its execution settings before using a shared runner.";
  }
  if (!runnerSupportsCapability(runner.lanes, runner.configuration.partition, device, method, precision)) {
    const solverLabel = method.toUpperCase();
    const precisionLabel = precision === "single" ? "Single" : "Double";
    const deviceLabel = device.toUpperCase();
    const deviceNote = requested === "cpu" || requested === "gpu"
      ? ` The requested ${deviceLabel} device will not be replaced automatically.`
      : " Auto uses the allocation's primary device and does not fall back.";
    return `This runner has no reported ${deviceLabel} ${solverLabel} ${precisionLabel} capability. Choose a runner with that capability or change this simulation's execution settings.${deviceNote}`;
  }
  if (study.requested_mode != null && study.requested_mode !== "strict") {
    return "Shared runners require strict execution mode.";
  }
  const pipeline = record(study.study_pipeline);
  const nodes = Array.isArray(pipeline.nodes)
    ? pipeline.nodes
    : Array.isArray(study.stages) ? study.stages : [];
  for (const node of nodes) {
    const reason = unsupportedRunnerNodeReason(node);
    if (reason === "macro") {
      return "Shared runners do not support study macro stages yet. Expand the macro into supported primitive stages first.";
    }
    if (reason === "control") {
      return "Shared runners do not support runtime device changes, state I/O or artifact export directives yet.";
    }
  }
  return null;
}

export type ComputeMode = "local" | "pcss" | "hybrid";
export type RemoteTarget = Exclude<EngineTarget, "local">;

function withoutSharedRunner(policy: RemoteEnginePolicy): RemoteEnginePolicy {
  const next = { ...policy };
  delete next.runner_id;
  delete next.continue_run_id;
  return next;
}

function localSessionPolicy(policy: RemoteEnginePolicy): RemoteEnginePolicy {
  const stage_kind_routes: Record<string, EngineTarget> = Object.fromEntries(
    Object.keys(policy.stage_kind_routes).map(kind => [kind, "local" as const]),
  );
  return {
    ...withoutSharedRunner(policy),
    default_target: "local",
    stage_kind_routes,
    stage_override_session_id: undefined,
    stage_overrides: {},
  };
}

export function forSession(policy: RemoteEnginePolicy, sessionId?: string): RemoteEnginePolicy {
  const sessionScoped = Boolean(policy.stage_override_session_id);
  if (sessionScoped && policy.stage_override_session_id !== sessionId) return localSessionPolicy(policy);
  if ((policy.runner_id || policy.continue_run_id) && !policy.stage_override_session_id) {
    return localSessionPolicy(policy);
  }
  return policy;
}

export function studyTargets(policy: RemoteEnginePolicy, stages: readonly StudyDagStageItem[]): EngineTarget[] {
  return stages.map((s) => resolveEffectiveTarget(policy, s.stage_id, s.stage_kind).target);
}

export function studyMode(policy: RemoteEnginePolicy, stages: readonly StudyDagStageItem[]): ComputeMode {
  const targets = stages.length ? studyTargets(policy, stages) : [policy.default_target];
  if (targets.every((target) => target === "local")) return "local";
  if (targets.some((target) => target === "local")) return "hybrid";
  return "pcss";
}

export function canSplitStudy(stages: readonly StudyDagStageItem[]): boolean {
  return stages.length >= 2 && stages.every((s) => !s.grouped && !s.macro && ["relax", "run"].includes(s.stage_kind));
}

export function setStudyRouting(
  policy: RemoteEnginePolicy,
  mode: ComputeMode,
  remote: RemoteTarget,
  stages: readonly StudyDagStageItem[],
  sessionId?: string,
  localStages?: ReadonlySet<string>,
): RemoteEnginePolicy {
  const target = mode === "pcss" ? remote : "local";
  const usesSharedRunner = mode !== "local" && remote === "pcss_runner";
  const hybrid = mode === "hybrid";
  const local = localStages ?? new Set(stages.slice(0, 1).map((s) => s.stage_id));
  const next: RemoteEnginePolicy = {
    ...policy,
    default_target: target,
    stage_kind_routes: Object.fromEntries(Object.keys(policy.stage_kind_routes).map((kind) => [kind, target])),
    // Every workspace write is scoped. The backend uses this identity to
    // attach or detach the shared runner for this one study only.
    stage_override_session_id: sessionId,
    stage_overrides: hybrid ? Object.fromEntries(
      stages.map((s) => [s.stage_id, local.has(s.stage_id) ? "local" : remote]),
    ) : {},
    transfer_mode: "full_mirror",
  };
  return usesSharedRunner ? next : withoutSharedRunner(next);
}

export function resolveEffectiveTarget(
  policy: RemoteEnginePolicy,
  stageId: string,
  stageKind: string,
): { readonly target: EngineTarget; readonly overridden: boolean } {
  const override = policy.stage_overrides[stageId];
  if (override) return { target: override, overridden: true };
  const route = policy.stage_kind_routes[stageKind] ?? policy.default_target;
  return { target: route, overridden: false };
}

export function describeHandoff(
  from: EngineTarget, to: EngineTarget,
): { direction: HandoffDirection; label: string; zeroBounce: boolean } {
  if (from === "local" && to === "local") {
    return { direction: "local_to_local", label: "Local files", zeroBounce: true };
  }
  if (from === "local") return { direction: "local_to_remote", label: "Verified upload", zeroBounce: false };
  if (to === "local") return { direction: "remote_to_local", label: "Verified local copy", zeroBounce: false };
  return {
    direction: from === "pcss_reserved" && to === from ? "remote_to_remote_same_worker" : "remote_to_remote_via_local",
    label: "Verified local copy between executions", zeroBounce: false,
  };
}

export function validateGpuPartitionChoice(
  device: MicroLabRequestedDevice,
  partition: MicroLabPoolPartition,
): string | null {
  if (device === "cpu" && partition === "proxima") return "Select standard or proxima-cpu to use CPU only.";
  if (device === "gpu" && partition !== "proxima") {
    return "Forced GPU execution requires the 'proxima' GPU partition. CPU-only partitions cannot silently satisfy GPU requests.";
  }
  return null;
}

export function formatMinutesAsLabel(minutes: number): string {
  const match = RESERVED_DURATION_PRESETS.find((p) => p.minutes === minutes);
  if (match) return `${match.shortLabel} (${match.slurmHms})`;
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}:00`;
}

export function formatBytesCompact(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GiB`;
}

export function formatLocalLaneLabel(lane: LocalExecutionLane): string {
  switch (lane) {
    case "fdm_cpu":
      return "FDM CPU";
    case "fdm_gpu":
      return "FDM GPU";
    case "fem_cpu":
      return "FEM CPU";
    case "fem_gpu":
      return "FEM GPU";
    default:
      return "Auto";
  }
}

export function formatEngineTargetShort(target: EngineTarget): string {
  switch (target) {
    case "local":
      return "Local";
    case "pcss_reserved":
      return "MicroLab Reserved";
    case "pcss_per_compute":
      return "MicroLab Queue";
    case "pcss_runner":
      return "Shared MicroLab runner";
  }
}

// A failed local observation can leave a remote execution or its results pending.
export function unconfirmedRunLabel(run: Pick<HybridRunSummary, "status" | "recovery">) {
  if (run.status !== "failed") return null;
  if (run.recovery === "confirm_stop") return "Stop unconfirmed";
  if (run.recovery === "resume_or_stop") return "Status unconfirmed";
  return null;
}

export function summarizeActiveComputeChip(
  microLabEnabled: boolean,
  signedIn: boolean,
  policy: RemoteEnginePolicy,
  activeReservationLabel: string | null,
): { readonly label: string; readonly tone: "local" | "hybrid" | "remote" | "warn" } {
  if (!microLabEnabled) {
    return {
      label: `Local · ${formatLocalLaneLabel(policy.local_lane)}`,
      tone: "local",
    };
  }
  const targets = [...Object.values(policy.stage_kind_routes), ...Object.values(policy.stage_overrides)];
  const remoteCount = targets.filter((t) => t !== "local").length;
  const localCount = targets.filter((t) => t === "local").length;
  const usesSharedRunner = targets.includes("pcss_runner");
  if (remoteCount === 0) {
    return {
      label: `Local · ${formatLocalLaneLabel(policy.local_lane)}`,
      tone: "local",
    };
  }
  if (!signedIn) {
    return { label: "MicroLab · Sign in", tone: "warn" };
  }
  if (localCount > 0) {
    return {
      label: activeReservationLabel ? `Hybrid · ${activeReservationLabel}`
        : usesSharedRunner ? "Hybrid · Shared runner" : "Hybrid · MicroLab",
      tone: "hybrid",
    };
  }
  return {
    label: activeReservationLabel ? `MicroLab · ${activeReservationLabel}`
      : usesSharedRunner ? "MicroLab · Shared runner" : "MicroLab Queue",
    tone: "remote",
  };
}

export function groupCatalogStages(
  catalog: ComputeStageRoutingCatalog,
  filterText: string,
): Array<{
  readonly group: ComputeStageRoutingCatalog["groups"][number];
  readonly stages: readonly ComputeStageCatalogEntry[];
}> {
  const q = filterText.trim().toLowerCase();
  return catalog.groups.map((group) => ({
    group,
    stages: catalog.compute_stages.filter((stage) => {
      if (stage.group_id !== group.group_id) return false;
      if (!q) return true;
      return (
        stage.stage_kind.toLowerCase().includes(q) ||
        stage.display_name.toLowerCase().includes(q) ||
        stage.description.toLowerCase().includes(q)
      );
    }),
  }));
}

export interface ActiveStudySweepSummary {
  readonly sweepNodeId: string;
  readonly label: string;
  readonly totalCases: number;
  readonly statePolicyKind: SweepStatePolicyKind;
  readonly invalidationScope: ResolvedSweepInvalidationScope;
  readonly defaultMaxWorkers: number;
  readonly hasStatelessDownstreamStage: boolean;
  readonly sequentialPrefixUntilStageId: string | null;
  readonly stageCount: number;
  readonly axesSummary: string;
  readonly sceneRevision: number | null;
  readonly isFmrFieldMap?: boolean;
}

export interface StudySweepPoolPreviewSummary {
  readonly totalCases: number;
  readonly requestedMaxWorkers: number;
  readonly effectiveMaxWorkers: number;
  readonly statePolicy: SweepStatePolicyKind;
  readonly invalidationScope: ResolvedSweepInvalidationScope;
  readonly sharedMeshPinned: boolean;
  readonly clampingReason: string | null;
  readonly isSequentialContinuation: boolean;
  readonly headline: string;
  readonly clampingExplanation: string | null;
  readonly stagesPerCase: number;
  readonly totalDagShards: number;
}

export function extractSceneRevision(scene: unknown): number | null {
  const root = record(scene);
  const candidate = root.revision ?? root.scene_revision ?? record(root.scene).revision;
  return typeof candidate === "number" && Number.isInteger(candidate) && candidate >= 0
    ? candidate
    : null;
}

function findFirstEnabledSweepNode(
  nodes: readonly StudyPipelineTreeNode[],
  sweepId?: string,
): StudyPipelineSweepNodeSnapshot | null {
  for (const node of nodes) {
    if (node.nodeKind === "sweep") {
      if (node.sweep.enabled && (!sweepId || node.sweep.id === sweepId)) return node.sweep;
      continue;
    }
    if (node.nodeKind === "group" && node.enabled) {
      const nested = findFirstEnabledSweepNode(node.children, sweepId);
      if (nested) return nested;
    }
  }
  return null;
}

function flattenEnabledComputeStages(
  nodes: readonly StudyPipelineTreeNode[],
): Array<{ readonly stageId: string; readonly stageKind: string; readonly payload: Record<string, unknown> }> {
  const out: Array<{ readonly stageId: string; readonly stageKind: string; readonly payload: Record<string, unknown> }> = [];
  for (const node of nodes) {
    if (node.nodeKind === "stage") {
      if (!node.entry.enabled) continue;
      const rawKind = node.entry.stageKind ?? "";
      const normalized = normalizeStageKindForUi(rawKind);
      if (!normalized || PIPELINE_CONFIG_KIND_SET.has(normalized)) continue;
      const rawId = node.entry.queueId ??
        (typeof node.entry.payload.id === "string" ? node.entry.payload.id : `stage-${node.entryIndex}`);
      out.push({ stageId: rawId, stageKind: normalized, payload: node.entry.payload });
    } else if (node.nodeKind === "group" && node.enabled) {
      out.push(...flattenEnabledComputeStages(node.children));
    }
  }
  return out;
}

// Python may serialize an unspecified RF wave vector as an empty string.
// Match the API's three-component SI input without coercing booleans or blanks.
function isZeroRfWaveVector(value: unknown): boolean {
  if (value == null) return true;
  if (Array.isArray(value)) return value.length === 3 && value.every(component => component === 0);
  if (typeof value !== "string") return false;
  if (!value.trim()) return true;
  const components = value.split(",");
  return components.length === 3 && components.every(component =>
    /^[+-]?(?:0+(?:\.0*)?|\.0+)(?:[eE][+-]?\d+)?$/.test(component.trim()));
}

export function extractActiveSweepLoopFromScene(scene: unknown, sweepId?: string): ActiveStudySweepSummary | null {
  const root = record(scene);
  const study = root.study ?? record(root.scene).study ?? root;
  const source = readStudyStageSource(study);
  if (source.kind !== "pipeline" || !source.treeNodes?.length) return null;
  const sweep = findFirstEnabledSweepNode(source.treeNodes, sweepId);
  if (!sweep) return null;

  const caseCountResult = computeSweepAxisCaseCount(sweep.axes, sweep.combinator);
  const totalCases = Math.max(1, caseCountResult.count || 1);
  const computeStages = flattenEnabledComputeStages(sweep.children);
  const response = computeStages.find(stage => stage.stageKind === "frequency_response")?.payload;
  const atKZero = isZeroRfWaveVector(response?.frequency_k_vector) &&
    isZeroRfWaveVector(response?.k_vector) &&
    response?.frequency_k_sampling == null && response?.k_sampling == null;
  const sequentialPrefixUntilStageId =
    sweep.state_policy.kind === "pipelined_continuation"
      ? sweep.state_policy.sequential_prefix_until_stage_id
      : null;
  // The FMR executor accepts direct primitive SetField inputs and exactly Relax -> RF.
  const hasDirectFmrStages = sweep.children.every(node => {
    if (node.nodeKind !== "stage" || node.entry.stageKind?.startsWith("macro:")) return false;
    if (!node.entry.enabled) return true;
    const kind = normalizeStageKindForUi(node.entry.stageKind ?? "");
    return kind === "set_field" || kind === "relax" || kind === "frequency_response";
  }) && computeStages.length === 2 &&
    computeStages[0]?.stageKind === "relax" && computeStages[1]?.stageKind === "frequency_response" &&
    computeStages[0]?.stageId === sequentialPrefixUntilStageId;

  let hasStatelessDownstreamStage = false;
  if (sweep.state_policy.kind === "pipelined_continuation") {
    const prefixIdx = computeStages.findIndex((s) => s.stageId === sequentialPrefixUntilStageId);
    hasStatelessDownstreamStage =
      prefixIdx >= 0
        ? prefixIdx < computeStages.length - 1
        : computeStages.length > 1;
  } else if (sweep.state_policy.kind === "independent") {
    hasStatelessDownstreamStage = computeStages.length > 0;
  }

  const rawMaxWorkers = sweep.compute_routing?.max_workers;
  const defaultMaxWorkers =
    typeof rawMaxWorkers === "number" && Number.isFinite(rawMaxWorkers) && rawMaxWorkers >= 1
      ? Math.min(MAX_SWEEP_WORKERS, Math.round(rawMaxWorkers))
      : 4;

  const axesSummary = sweep.axes
    .map((axis) => `${axis.name || "axis"} (${axis.values_si.length || 0})`)
    .join(" × ");

  return {
    sweepNodeId: sweep.id,
    label: sweep.label || sweep.id,
    totalCases,
    statePolicyKind: sweep.state_policy.kind,
    invalidationScope: inferSweepInvalidationScope(sweep.axes, sweep.invalidation_scope),
    defaultMaxWorkers,
    hasStatelessDownstreamStage,
    sequentialPrefixUntilStageId,
    stageCount: Math.max(1, computeStages.length),
    axesSummary: axesSummary || "1 axis",
    sceneRevision: extractSceneRevision(scene),
    isFmrFieldMap: sweep.state_policy.kind === "pipelined_continuation" &&
      sweep.axes.length === 1 && sweep.axes[0].si_unit === "A/m" &&
      /^interactions\.zeeman\.field_a_per_m\[[012]\]$/.test(sweep.axes[0].target_path) &&
      atKZero && hasDirectFmrStages &&
      response?.frequency_equilibrium_source === "relax" &&
      response?.frequency_observable === "absorbed_power_density",
  };
}

export function extractStudySweepLoopsFromScene(scene: unknown): ActiveStudySweepSummary[] {
  const root = record(scene);
  const source = readStudyStageSource(root.study ?? record(root.scene).study ?? root);
  if (source.kind !== "pipeline" || !source.treeNodes) return [];
  const ids: string[] = [];
  const collect = (nodes: readonly StudyPipelineTreeNode[]) => {
    for (const node of nodes) {
      if (node.nodeKind === "sweep" && node.sweep.enabled) ids.push(node.sweep.id);
      if (node.nodeKind === "group" && node.enabled) collect(node.children);
    }
  };
  collect(source.treeNodes);
  return ids.flatMap(id => {
    const sweep = extractActiveSweepLoopFromScene(scene, id);
    return sweep ? [sweep] : [];
  });
}

function formatRequestedDeviceTag(device: MicroLabRequestedDevice): string {
  switch (device) {
    case "gpu":
      return "GPU";
    case "cpu":
      return "CPU";
    case "auto":
      return "Auto";
  }
}

const SLURM_TIME_LIMIT_RE = /^(?:(\d{1,3})-)?(\d{1,2}):([0-5]\d):([0-5]\d)$/;

/**
 * Matches backend `pools::is_valid_slurm_time_limit` (`HH:MM:SS` with 1-2 digit
 * hours or `D-HH:MM:SS`) bounded to `1..=604_800` seconds (up to 7 days).
 */
export function isValidSlurmTimeLimit(raw: string): boolean {
  const match = SLURM_TIME_LIMIT_RE.exec(raw.trim());
  if (!match) return false;
  const days = match[1] !== undefined ? Number(match[1]) : 0;
  const hours = Number(match[2]);
  const minutes = Number(match[3]);
  const seconds = Number(match[4]);
  if (match[1] !== undefined && hours > 23) return false;
  const totalSeconds = days * 86_400 + hours * 3_600 + minutes * 60 + seconds;
  return totalSeconds >= 1 && totalSeconds <= 604_800;
}

export function computeStudySweepPoolPreview(input: {
  readonly sweep: ActiveStudySweepSummary;
  readonly requestedMaxWorkers: number;
  readonly partition: MicroLabPoolPartition;
  readonly requestedDevice: MicroLabRequestedDevice;
  readonly serverPlan?: StudySweepDagPlanPreview | null;
}): StudySweepPoolPreviewSummary {
  const { sweep, partition, requestedDevice, serverPlan } = input;
  const clampedRequested = Math.max(
    1,
    Math.min(MAX_SWEEP_WORKERS, Math.round(input.requestedMaxWorkers || 1)),
  );
  const matchingServerPlan =
    serverPlan &&
    !serverPlan.pilot_only &&
    serverPlan.sweep_node_id === sweep.sweepNodeId &&
    serverPlan.requested_max_workers === clampedRequested &&
    serverPlan.partition === partition &&
    serverPlan.requested_device === requestedDevice
      ? serverPlan
      : null;
  const localPolicy =
    sweep.statePolicyKind === "pipelined_continuation"
      ? {
          kind: "pipelined_continuation" as const,
          sequential_prefix_until_stage_id: sweep.sequentialPrefixUntilStageId ?? "",
        }
      : { kind: sweep.statePolicyKind };

  const localEstimate = computeEffectiveSweepParallelism(
    localPolicy,
    sweep.totalCases,
    clampedRequested,
    sweep.hasStatelessDownstreamStage,
  );

  const totalCases = matchingServerPlan?.total_cases ?? sweep.totalCases;
  const statePolicy = matchingServerPlan?.state_policy ?? sweep.statePolicyKind;
  const effectiveMaxWorkers =
    matchingServerPlan?.effective_max_workers ?? localEstimate.effectiveWorkers;
  const clampingReason = matchingServerPlan
    ? (matchingServerPlan.clamping_reason ?? null)
    : localEstimate.clampedReason;
  const invalidationScope: ResolvedSweepInvalidationScope =
    matchingServerPlan?.invalidation_scope ?? sweep.invalidationScope;
  const sharedMeshPinned =
    matchingServerPlan?.shared_mesh_pinned ??
    (invalidationScope === "spectral_only" || invalidationScope === "equilibrium_fixed_mesh");

  const isSequentialContinuation =
    statePolicy === "continuation" ||
    (effectiveMaxWorkers === 1 && clampingReason === "no_stateless_downstream_stage");

  const deviceTag = formatRequestedDeviceTag(requestedDevice);
  const headline = isSequentialContinuation
    ? "1 worker (sequential continuation)"
    : `${totalCases} ${totalCases === 1 ? "case" : "cases"} · effective ${effectiveMaxWorkers} parallel ${effectiveMaxWorkers === 1 ? "worker" : "workers"} on ${partition} ${deviceTag}`;

  const clampingExplanation =
    statePolicy === "continuation"
      ? "Pure Continuation hysteresis sweeps carry magnetization causally from case i−1 to case i, so the pool is clamped to 1 serial worker to preserve physical branch causality."
      : clampingReason === "no_stateless_downstream_stage"
        ? "Pipelined Continuation requires at least one stateless downstream stage (such as Eigenmodes or Frequency Response) after the sequential prefix; clamped to 1 serial worker."
        : null;

  const stagesPerCase = matchingServerPlan?.stages_per_case ?? sweep.stageCount;
  const totalDagShards = matchingServerPlan?.total_dag_shards ?? totalCases * stagesPerCase;

  return {
    totalCases,
    requestedMaxWorkers: clampedRequested,
    effectiveMaxWorkers,
    statePolicy,
    invalidationScope,
    sharedMeshPinned,
    clampingReason,
    isSequentialContinuation,
    headline,
    clampingExplanation,
    stagesPerCase,
    totalDagShards,
  };
}

export function buildSubmitStudySweepDagRequest(input: {
  readonly sessionId: string;
  readonly sceneRevision: number;
  readonly projectId: number;
  readonly partition: MicroLabPoolPartition;
  readonly requestedDevice: MicroLabRequestedDevice;
  readonly maxWorkers: number;
  readonly numCpus: number;
  readonly memoryGb: number;
  readonly timeLimit: string;
  readonly pilotOnly: boolean;
  readonly sweepNodeId: string;
  readonly outputDirectory?: string;
  readonly requestId?: string;
  readonly local?: boolean;
  readonly fmrMeshNodes?: number;
  readonly fmrMaxBandSize?: number;
}): SubmitStudySweepDagRequest {
  const clampedWorkers = Math.max(
    1,
    Math.min(MAX_SWEEP_WORKERS, Math.round(input.maxWorkers || 1)),
  );
  const req: SubmitStudySweepDagRequest = {
    session_id: input.sessionId,
    scene_revision: input.sceneRevision,
    request_id: input.requestId ?? crypto.randomUUID(),
    project_id: input.projectId,
    partition: input.partition,
    requested_device: input.requestedDevice,
    max_workers: clampedWorkers,
    num_cpus: Math.max(1, Math.round(input.numCpus || 1)),
    memory_gb: Math.max(1, Math.round(input.memoryGb || 1)),
    time_limit: input.timeLimit.trim(),
    pilot_only: input.pilotOnly,
    sweep_node_id: input.sweepNodeId,
    ...(input.local ? { local: true } : {}),
    ...(input.fmrMeshNodes !== undefined ? { fmr_mesh_nodes: input.fmrMeshNodes } : {}),
    ...(input.fmrMaxBandSize !== undefined ? { fmr_max_band_size: input.fmrMaxBandSize } : {}),
    ...(input.outputDirectory?.trim()
      ? { output_directory: input.outputDirectory.trim() }
      : {}),
  };
  return req;
}
