import {
  buildActiveStudySourceId,
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  resolveStageAnalyzeTarget,
  type ActiveStudyAnalysisSource,
  type AnalysisDatasetKind,
  type AnalysisSourceCapabilities,
  type AnalyzeModuleId,
  type OpenAnalyzeForSourceInput,
  type StageAnalyzeTarget,
} from "@/kernel/analysis";

import type {
  ExplorerIconToken,
  ExplorerNode,
  ModelTreeSnapshot,
  ModelTreeStudyStageSnapshot,
  StageResultLink,
} from "../explorerTypes";
import type { ModelTreeResources } from "./explorerNodeContract";

export const MODEL_RESULTS_SHORTCUTS_ROOT_ID = "model:results:shortcuts";

const MODULE_DISPLAY_LABELS: Readonly<Record<string, string>> = {
  "analysis.runs": "Runs & Sweeps",
  "analysis.dispersion": "Dispersion",
  "analysis.resonance": "FMR & Resonance",
  "analysis.eigensolve": "Eigensolve",
  "analysis.hysteresis": "Hysteresis",
  "analysis.postprocess": "Postprocess",
};

const STAGE_KINDS_WITH_ANALYSIS_RESULTS = new Set<string>([
  "eigenmodes",
  "eigen",
  "modal_eigen",
  "frequency_response",
  "driven_response",
  "fft_response",
  "dynamic_structure_factor",
  "hysteresis",
  "hysteresis_loop",
  "hysteresis_family",
  "run",
  "relax",
  "autosave",
  "table_autosave",
  "time_domain",
  "antenna_field_solve",
]);

const TIME_DOMAIN_STAGE_KINDS = new Set<string>([
  "run",
  "autosave",
  "table_autosave",
  "time_domain",
]);

export function analyzeModuleDisplayLabel(moduleId: AnalyzeModuleId): string {
  return MODULE_DISPLAY_LABELS[moduleId] ?? moduleId.replace(/^analysis\./, "");
}

/**
 * Returns true for internal frequency-domain/eigenmode field stores (e.g.
 * `eigen/mode_fields.zarr`) that use `.zarr` storage but are NOT time-domain
 * trajectories.
 */
export function isModalFieldStorePath(path: string | null | undefined): boolean {
  if (!path) return false;
  const normalized = path.trim().replace(/\\/g, "/").toLowerCase();
  return (
    normalized.endsWith("/mode_fields.zarr") ||
    normalized === "mode_fields.zarr" ||
    normalized.includes("/mode_fields.zarr/") ||
    normalized.includes("/frequency_domain/") ||
    normalized.includes("/eigen/")
  );
}

export function isTrajectoryArtifactPath(path: string | null | undefined): boolean {
  if (!path || isModalFieldStorePath(path)) return false;
  const lower = path.trim().toLowerCase();
  return (
    lower.endsWith(".zarr") ||
    lower.endsWith(".zarr.zip") ||
    lower.endsWith(".h5") ||
    lower.endsWith(".hdf5") ||
    lower.includes(".zarr/")
  );
}

export function stageConfigFromModelSnapshot(
  stage: ModelTreeStudyStageSnapshot,
): Record<string, unknown> {
  const config: Record<string, unknown> = {};
  const mode = stage.calculationMode ?? stage.fftAnalysis ?? null;
  if (mode) {
    config.calculation_mode = mode;
    config.mode = mode;
  }
  if (stage.fftAnalysis?.toLowerCase() === "finite_k") {
    config.finite_k = true;
  }
  if (stage.kSamplingKind) {
    config.k_sampling = { kind: stage.kSamplingKind };
  }
  return config;
}

export function resolveModelStageAnalyzeTarget(
  stage: ModelTreeStudyStageSnapshot,
): StageAnalyzeTarget {
  return resolveStageAnalyzeTarget(stage.kind, stageConfigFromModelSnapshot(stage));
}

export function buildActiveStudyAnalysisSource(options: {
  readonly runId?: string | null;
  readonly sessionId?: string | null;
  readonly sessionScopeKey?: string | null;
  readonly apiBaseUrl?: string | null;
  readonly stageId?: string;
  readonly status?: "running" | "partial" | "completed" | "failed";
  readonly label?: string;
  readonly discretization?: "fdm" | "fem";
}): ActiveStudyAnalysisSource {
  const runId = options.runId?.trim() || "current";
  const sessionId = options.sessionId?.trim() || "current";
  return {
    kind: "active-study",
    id: buildActiveStudySourceId({
      apiBaseUrl: options.apiBaseUrl,
      sessionId,
      sessionScopeKey: options.sessionScopeKey,
      runId,
    }),
    sessionId,
    runId,
    ...(options.stageId ? { stageId: options.stageId } : {}),
    status: options.status ?? "completed",
    label: options.label ?? (runId === "current" ? "Active Study" : `Run ${runId}`),
    ...(options.discretization ? { discretization: options.discretization } : {}),
  };
}

export function buildOpenAnalyzeInputForLink(
  link: StageResultLink,
  options: {
    readonly runId?: string | null;
    readonly sessionId?: string | null;
    readonly sessionScopeKey?: string | null;
    readonly apiBaseUrl?: string | null;
    readonly label?: string;
    readonly discretization?: "fdm" | "fem";
  } = {},
): OpenAnalyzeForSourceInput {
  const sourceStatus: ActiveStudyAnalysisSource["status"] =
    link.status === "partial" ? "partial" : "completed";
  return {
    source: buildActiveStudyAnalysisSource({
      runId: options.runId,
      sessionId: options.sessionId,
      sessionScopeKey: options.sessionScopeKey,
      apiBaseUrl: options.apiBaseUrl,
      stageId: link.stageId,
      status: sourceStatus,
      label: options.label,
      discretization: options.discretization,
    }),
    moduleId: link.moduleId,
    ...(link.stageId ? { focus: { stageId: link.stageId } } : {}),
    ...(link.rightToolId ? { rightToolId: link.rightToolId } : {}),
    ...(link.viewSurface ? { viewSurface: link.viewSurface } : {}),
    ...(link.splitMode ? { splitMode: link.splitMode } : {}),
  };
}

function hasResourcesTrajectoryOutputs(resources?: ModelTreeResources): boolean {
  if (!resources) return false;
  const artifacts = resources.artifacts?.data ?? [];
  if (artifacts.some((artifact) => isTrajectoryArtifactPath(artifact.path))) {
    return true;
  }
  const frames = resources.observationFrames?.data?.frames ?? [];
  if (frames.length > 0) return true;
  const datasets = resources.analysisCapabilities?.availableDatasets ?? [];
  return (
    datasets.includes("time_trajectory") ||
    datasets.includes("stft_spectrogram") ||
    datasets.includes("core_trajectory")
  );
}

function stageHasMatchingPublishedDataset(
  stageId: string,
  resources?: ModelTreeResources,
): boolean {
  const datasets = resources?.analysisDatasets ?? [];
  return datasets.some(
    (dataset) =>
      dataset.stage_id === stageId &&
      (dataset.status.resource === "ready" || dataset.status.execution === "published"),
  );
}

function formatStageResultBadgeLabel(
  stage: ModelTreeStudyStageSnapshot,
  target: StageAnalyzeTarget,
  linkStatus: "ready" | "partial",
): string {
  const normalizedKind = stage.kind.trim().toLowerCase();
  const count =
    typeof stage.resultOutputCount === "number" &&
    Number.isFinite(stage.resultOutputCount) &&
    stage.resultOutputCount > 0
      ? Math.floor(stage.resultOutputCount)
      : null;

  if (target.moduleId === "analysis.eigensolve") {
    if (linkStatus === "partial") return count ? `${count} modes (live) ↗` : "Partial modes ↗";
    return count ? `${count} modes ↗` : "Modes ↗";
  }
  if (target.moduleId === "analysis.dispersion") {
    if (linkStatus === "partial") return "Partial f(k) ↗";
    return "Dispersion ↗";
  }
  if (target.moduleId === "analysis.resonance") {
    if (normalizedKind === "antenna_field_solve") {
      return linkStatus === "partial" ? "Partial antenna ↗" : "Antenna ↗";
    }
    return linkStatus === "partial" ? "Partial FMR ↗" : "FMR ↗";
  }
  if (target.moduleId === "analysis.hysteresis") {
    const pointCount =
      count ??
      (typeof stage.hysteresisCurrentPointIndex === "number" &&
      stage.hysteresisCurrentPointIndex >= 0
        ? stage.hysteresisCurrentPointIndex + 1
        : null);
    if (linkStatus === "partial") {
      return pointCount ? `${pointCount} pts ↗` : "Partial M(H) ↗";
    }
    return pointCount ? `${pointCount} pts ↗` : "M(H) loop ↗";
  }
  if (target.moduleId === "analysis.postprocess") {
    if (normalizedKind === "relax") {
      return linkStatus === "partial" ? "Partial field ↗" : "Field ↗";
    }
    if (count) {
      return linkStatus === "partial" ? `${count} frames (live) ↗` : `${count} frames ↗`;
    }
    if (isTrajectoryArtifactPath(stage.artifactName) || stage.hasAutosaveTrajectory) {
      return linkStatus === "partial" ? "Partial .zarr ↗" : "Trajectory ↗";
    }
    return linkStatus === "partial" ? "Partial frames ↗" : "Postprocess ↗";
  }
  return linkStatus === "partial" ? "Partial ↗" : "Analyze ↗";
}

/**
 * Computes the clickable COMSOL-style `StageResultLink` metadata for a Study
 * stage whenever it has ready OR running/partial outputs. Returns `null` for
 * stages that have not produced outputs yet or do not map to an Analyze module.
 */
export function buildStageResultLink(
  stage: ModelTreeStudyStageSnapshot,
  resources?: ModelTreeResources,
): StageResultLink | null {
  const normalizedKind = stage.kind.trim().toLowerCase();
  if (!STAGE_KINDS_WITH_ANALYSIS_RESULTS.has(normalizedKind)) {
    return null;
  }

  const stageId = stage.stageId ?? `${stage.index}`;
  const isCompleted = stage.status === "completed";
  const isRunningOrPaused = stage.status === "running" || stage.status === "paused";
  const hasPublishedDataset = stageHasMatchingPublishedDataset(stageId, resources);
  const hasTrajectoryEvidence =
    Boolean(stage.hasAutosaveTrajectory) ||
    isTrajectoryArtifactPath(stage.artifactName) ||
    hasResourcesTrajectoryOutputs(resources);

  let linkStatus: "ready" | "partial" | null = null;
  if (isCompleted || hasPublishedDataset) {
    linkStatus = "ready";
  } else if (TIME_DOMAIN_STAGE_KINDS.has(normalizedKind)) {
    const hasPartialEvidence =
      Boolean(stage.hasPartialOutputs) ||
      hasTrajectoryEvidence ||
      (typeof stage.resultOutputCount === "number" && stage.resultOutputCount > 0);
    if (isRunningOrPaused && hasPartialEvidence) {
      linkStatus = "partial";
    } else if (stage.hasPartialOutputs) {
      linkStatus = "partial";
    }
  } else {
    const hasHysteresisPartial =
      normalizedKind.startsWith("hysteresis") &&
      (stage.hysteresisCurrentPointIndex != null || stage.hysteresisExecutionTree != null);
    if (isRunningOrPaused || stage.hasPartialOutputs || hasHysteresisPartial) {
      linkStatus = "partial";
    }
  }

  if (!linkStatus) return null;

  const target = resolveModelStageAnalyzeTarget(stage);
  const moduleLabel = analyzeModuleDisplayLabel(target.moduleId);

  return {
    moduleId: target.moduleId,
    moduleLabel,
    badgeLabel: formatStageResultBadgeLabel(stage, target, linkStatus),
    status: linkStatus,
    stageId,
    stageKind: normalizedKind,
    ...(target.rightToolId ? { rightToolId: target.rightToolId } : {}),
    ...(target.viewSurface ? { viewSurface: target.viewSurface } : {}),
    ...(target.splitMode ? { splitMode: target.splitMode } : {}),
  };
}

interface ShortcutAvailability {
  readonly status: "ready" | "partial" | "analytic";
  readonly stageId?: string;
  readonly rightToolId?: string;
  readonly badge: string;
}

function isAnalysisCapabilitiesInput(
  value: AnalysisSourceCapabilities | ModelTreeResources | null | undefined,
): value is AnalysisSourceCapabilities {
  return Boolean(
    value &&
      typeof value === "object" &&
      "availableDatasets" in value &&
      Array.isArray((value as AnalysisSourceCapabilities).availableDatasets),
  );
}

function manifestStudyProduct(resources?: ModelTreeResources): {
  readonly product: string | null;
  readonly isDispersion: boolean;
} {
  const manifest = resources?.frequencyDomainManifest?.result_manifest;
  if (!manifest || manifest.status !== "ready") {
    return { product: null, isDispersion: false };
  }
  const payload =
    manifest.payload && typeof manifest.payload === "object" && !Array.isArray(manifest.payload)
      ? (manifest.payload as Record<string, unknown>)
      : null;
  if (!payload) return { product: null, isDispersion: false };
  const product = typeof payload.study_product === "string" ? payload.study_product : null;
  const kSampling =
    payload.k_sampling && typeof payload.k_sampling === "object"
      ? (payload.k_sampling as Record<string, unknown>)
      : null;
  const kKind = typeof kSampling?.kind === "string" ? kSampling.kind.toLowerCase() : "";
  const isDispersion =
    kKind === "path" ||
    kKind === "grid" ||
    resources?.frequencyDomainDispersion?.status === "ready";
  return { product, isDispersion };
}

function hasDatasetKind(
  capabilities: AnalysisSourceCapabilities | null,
  kinds: readonly AnalysisDatasetKind[],
): boolean {
  if (!capabilities) return false;
  return kinds.some((kind) => capabilities.availableDatasets.includes(kind));
}

function resolveShortcutStatus(
  moduleId: AnalyzeModuleId,
  stageLinks: readonly StageResultLink[],
  _snapshot: ModelTreeSnapshot | null,
  resources: ModelTreeResources | undefined,
  capabilities: AnalysisSourceCapabilities | null,
): ShortcutAvailability | null {
  const matchingLinks = stageLinks.filter((link) => link.moduleId === moduleId);
  const readyLink = matchingLinks.find((link) => link.status === "ready");
  const partialLink = matchingLinks.find((link) => link.status === "partial");
  const manifestInfo = manifestStudyProduct(resources);
  const catalogDatasets = resources?.analysisDatasets ?? [];

  if (moduleId === "analysis.eigensolve") {
    if (readyLink) {
      return { status: "ready", stageId: readyLink.stageId, badge: readyLink.badgeLabel };
    }
    if (
      hasDatasetKind(capabilities, ["eigen_spectrum"]) ||
      (manifestInfo.product === "modal_eigen" && !manifestInfo.isDispersion) ||
      resources?.frequencyDomainSpectrum?.status === "ready" ||
      catalogDatasets.some((ds) => ds.product_kind === "modal_eigen")
    ) {
      return { status: "ready", badge: "Modes ↗" };
    }
    if (partialLink) {
      return { status: "partial", stageId: partialLink.stageId, badge: partialLink.badgeLabel };
    }
    return null;
  }

  if (moduleId === "analysis.dispersion") {
    if (readyLink) {
      return { status: "ready", stageId: readyLink.stageId, badge: readyLink.badgeLabel };
    }
    if (
      hasDatasetKind(capabilities, ["dispersion_1d", "dispersion_2d_ifc", "dsf_1d", "dsf_3d"]) ||
      manifestInfo.isDispersion ||
      resources?.frequencyDomainDispersion?.status === "ready"
    ) {
      return { status: "ready", badge: "Dispersion ↗" };
    }
    if (partialLink) {
      return { status: "partial", stageId: partialLink.stageId, badge: partialLink.badgeLabel };
    }
    return null;
  }

  if (moduleId === "analysis.resonance") {
    if (readyLink) {
      return {
        status: "ready",
        stageId: readyLink.stageId,
        ...(readyLink.rightToolId ? { rightToolId: readyLink.rightToolId } : {}),
        badge: readyLink.badgeLabel,
      };
    }
    if (
      hasDatasetKind(capabilities, ["fmr_spectrum", "fmr_field_map", "folder_sweep_map"]) ||
      (manifestInfo.product === "driven_response" && !manifestInfo.isDispersion) ||
      resources?.frequencyDomainResponseSweep?.status === "ready" ||
      catalogDatasets.some((ds) => ds.product_kind === "driven_response")
    ) {
      return { status: "ready", badge: "FMR ↗" };
    }
    if (partialLink) {
      return {
        status: "partial",
        stageId: partialLink.stageId,
        ...(partialLink.rightToolId ? { rightToolId: partialLink.rightToolId } : {}),
        badge: partialLink.badgeLabel,
      };
    }
    return null;
  }

  if (moduleId === "analysis.hysteresis") {
    if (readyLink) {
      return { status: "ready", stageId: readyLink.stageId, badge: readyLink.badgeLabel };
    }
    if (
      hasDatasetKind(capabilities, ["hysteresis_loop"]) ||
      catalogDatasets.some((ds) => ds.product_kind === "hysteresis_loop")
    ) {
      return { status: "ready", badge: "M(H) loop ↗" };
    }
    if (partialLink) {
      return { status: "partial", stageId: partialLink.stageId, badge: partialLink.badgeLabel };
    }
    return null;
  }

  if (moduleId === "analysis.postprocess") {
    // Only dynamic time-domain stages or explicit trajectory archives (.zarr/.h5,
    // excluding internal modal field stores like eigen/mode_fields.zarr) populate
    // the "Time-Domain .zarr / .h5" shortcut. Static equilibrium `relax` keeps
    // its own `[Field ↗]` badge on the Study stage node without fabricating a
    // time-domain trajectory entry under Results.
    const dynamicLinks = matchingLinks.filter((link) => link.stageKind !== "relax");
    const readyDynamic = dynamicLinks.find((link) => link.status === "ready");
    const partialDynamic = dynamicLinks.find((link) => link.status === "partial");
    if (readyDynamic) {
      return { status: "ready", stageId: readyDynamic.stageId, badge: readyDynamic.badgeLabel };
    }
    if (hasResourcesTrajectoryOutputs(resources)) {
      return { status: "ready", badge: ".zarr / .h5 ↗" };
    }
    if (partialDynamic) {
      return { status: "partial", stageId: partialDynamic.stageId, badge: partialDynamic.badgeLabel };
    }
    return null;
  }

  return null;
}

interface PhysicsShortcutSpec {
  readonly idSuffix: string;
  readonly label: string;
  readonly icon: ExplorerIconToken;
  readonly moduleId: AnalyzeModuleId;
}

const PHYSICS_SHORTCUT_SPECS: readonly PhysicsShortcutSpec[] = [
  { idSuffix: "eigensolve", label: "Eigenmodes", icon: "sparkles", moduleId: "analysis.eigensolve" },
  { idSuffix: "dispersion", label: "Dispersion f(k)", icon: "wave", moduleId: "analysis.dispersion" },
  { idSuffix: "resonance", label: "FMR / χ(f)", icon: "activity", moduleId: "analysis.resonance" },
  { idSuffix: "hysteresis", label: "Hysteresis M(H)", icon: "magnet", moduleId: "analysis.hysteresis" },
  {
    idSuffix: "postprocess",
    label: "Time-Domain .zarr / .h5",
    icon: "database",
    moduleId: "analysis.postprocess",
  },
];

/**
 * Builds the lightweight COMSOL-style `Results` shortcut branch appended at
 * the bottom of `Session Model` (below `Study`).
 *
 * Shows ONLY applicable ready/partial/analytic physics shortcuts plus the
 * always-visible `All Runs & Folders…` entry. Never creates storage topology
 * subtrees (`SolutionSet/Member/Projection`) or `contract gap` error nodes.
 */
export function buildModelResultsShortcutsNode(
  snapshot: ModelTreeSnapshot | null,
  capabilitiesOrResources?: AnalysisSourceCapabilities | ModelTreeResources | null,
): ExplorerNode {
  const capabilities = isAnalysisCapabilitiesInput(capabilitiesOrResources)
    ? capabilitiesOrResources
    : (capabilitiesOrResources?.analysisCapabilities ?? null);
  const resources = isAnalysisCapabilitiesInput(capabilitiesOrResources)
    ? undefined
    : (capabilitiesOrResources ?? undefined);

  const stages = snapshot?.study?.stages ?? [];
  const stageLinks = stages
    .map((stage) => buildStageResultLink(stage, resources))
    .filter((link): link is StageResultLink => link !== null);

  const runId = resources?.currentRun?.run_id ?? null;
  const sessionId = resources?.currentRun?.session_id ?? resources?.activeSessionId ?? null;
  const sessionScopeKey = resources?.sessionScopeKey ?? null;
  const apiBaseUrl = resources?.apiBaseUrl ?? null;
  const discretization = snapshot?.domainDiscretization ?? undefined;

  const shortcutChildren: ExplorerNode[] = [];
  for (const spec of PHYSICS_SHORTCUT_SPECS) {
    const resolved = resolveShortcutStatus(
      spec.moduleId,
      stageLinks,
      snapshot,
      resources,
      capabilities,
    );
    if (!resolved) continue;

    const moduleLabel = analyzeModuleDisplayLabel(spec.moduleId);
    const link: StageResultLink = {
      moduleId: spec.moduleId,
      moduleLabel,
      badgeLabel: resolved.badge,
      status: resolved.status,
      ...(resolved.stageId ? { stageId: resolved.stageId } : {}),
      ...(resolved.rightToolId ? { rightToolId: resolved.rightToolId } : {}),
    };
    const commandInput = buildOpenAnalyzeInputForLink(link, {
      runId,
      sessionId,
      sessionScopeKey,
      apiBaseUrl,
      ...(discretization ? { discretization } : {}),
    });

    shortcutChildren.push({
      id: `${MODEL_RESULTS_SHORTCUTS_ROOT_ID}:${spec.idSuffix}`,
      kind: "model.results.shortcut",
      label: spec.label,
      parentId: MODEL_RESULTS_SHORTCUTS_ROOT_ID,
      badge: resolved.badge,
      icon: spec.icon,
      selectable: false,
      status: resolved.status === "partial" ? "running" : "ready",
      stageResultLink: link,
      contextCommands: [OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID],
      contextCommandLabels: {
        [OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID]: `Open in Analyze → ${moduleLabel}`,
      },
      contextCommandInputs: {
        [OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID]: commandInput,
      },
    });
  }

  const allRunsLink: StageResultLink = {
    moduleId: "analysis.runs",
    moduleLabel: analyzeModuleDisplayLabel("analysis.runs"),
    badgeLabel: "Analyze ↗",
    status: "ready",
  };
  shortcutChildren.push({
    id: `${MODEL_RESULTS_SHORTCUTS_ROOT_ID}:runs`,
    kind: "model.results.shortcut",
    label: "All Runs & Folders…",
    parentId: MODEL_RESULTS_SHORTCUTS_ROOT_ID,
    badge: "Analyze ↗",
    icon: "folder",
    selectable: false,
    status: "ready",
    stageResultLink: allRunsLink,
    contextCommands: [OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID],
    contextCommandLabels: {
      [OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID]: "Open in Analyze → Runs & Sweeps",
    },
    contextCommandInputs: {
      [OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID]: buildOpenAnalyzeInputForLink(allRunsLink, {
        runId,
        sessionId,
        sessionScopeKey,
        apiBaseUrl,
        ...(discretization ? { discretization } : {}),
      }),
    },
  });

  const physicsCount = shortcutChildren.length - 1;
  return {
    id: MODEL_RESULTS_SHORTCUTS_ROOT_ID,
    kind: "model.results.shortcuts",
    label: "Results",
    parentId: "model:session",
    badge: physicsCount > 0 ? `${physicsCount} ready` : "Analyze",
    icon: "activity",
    selectable: false,
    status: "ready",
    contextCommands: ["explorer.expand-all", "explorer.collapse-all"],
    children: shortcutChildren,
  };
}
