import type {
  StageExecutionResource,
  StudyStageResult,
  StudyStageResultsResource,
} from "@/kernel/api/apiTypes";
import { runtimeStagesByOwner } from "@/shared/domain/study/stageExecutionIdentity";
import {
  readStudyStageSource,
  type StudyPipelineTreeNode,
  type StudyStageSourceEntry,
} from "@/shared/domain/study/studyStageSource";

import type {
  AnalysisDatasetDescriptor,
  AnalysisDatasetKind,
  AnalysisSource,
  AnalyzeModuleId,
} from "../analysisContextTypes";
import { resolveStageAnalyzeTarget } from "../openAnalyzeForSource";
import type { SourceInspectionRecord } from "./analyzeWorkspaceStore";
import type {
  SolverResultProductDescriptor,
  SolverResultStageNode,
  SolverResultStageStatus,
} from "./analyzeWorkspaceTypes";

export interface ProjectSolverResultsInput {
  /** Authoring `scene.study` document (supports flat stages and `study_pipeline` v1–v3 including Python script imports). */
  readonly study?: unknown;
  /** Current live stage execution state from `useStageExecutionResource`. */
  readonly stageExecution?: StageExecutionResource | null;
  /** Persisted/accepted stage results from `useStudyStageResultsResource`. */
  readonly studyStageResults?: StudyStageResultsResource | null;
  /** Canonical source ID for the active Study (e.g. `active-study:<runId>` or `"active-study:current"`). */
  readonly activeStudySourceId?: string | null;
  /** Registered workspace Data Sources (active study, saved runs, standalone `.zarr`/`.h5` archives). */
  readonly sources: readonly AnalysisSource[];
  /** Read-only metadata inspection records keyed by `source.id`. */
  readonly sourceInspections: Readonly<Record<string, SourceInspectionRecord>>;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function readString(
  rec: Record<string, unknown> | null | undefined,
  keys: readonly string[],
): string | null {
  if (!rec) return null;
  for (const key of keys) {
    const val = rec[key];
    if (typeof val === "string" && val.trim().length > 0) {
      return val.trim();
    }
  }
  return null;
}

function normalizeStageKind(entry: StudyStageSourceEntry): string {
  const raw =
    entry.stageKind ??
    readString(entry.payload, ["stage_kind", "kind", "type", "action", "solver_kind"]) ??
    "unknown";
  return raw
    .trim()
    .toLowerCase()
    .replace(/^macro:/, "")
    .replace(/^study\.stage\./, "");
}

function isPureSetupStageKind(kind: string): boolean {
  return (
    kind === "add_field_drive" ||
    kind === "set_magnetization" ||
    kind === "reset_state" ||
    kind === "load_state"
  );
}

function canonicalStageLabel(kind: string, payload: Record<string, unknown>): string {
  const targetSuffix = readString(payload, [
    "target_label",
    "target_name",
    "ferromagnet",
    "layer_label",
    "layer_name",
    "region_label",
    "object_label",
  ]);
  let base: string;
  switch (kind) {
    case "eigenmodes":
    case "eigen":
    case "modal_eigen":
    case "eigensolve":
      base = "Eigensolve";
      break;
    case "run":
    case "time_domain":
    case "llg":
      base = "LLG · Time Domain";
      break;
    case "relax":
      base = "Relaxation";
      break;
    case "autosave":
    case "table_autosave":
      base = "LLG · Autosave";
      break;
    case "hysteresis":
    case "hysteresis_loop":
    case "hysteresis_family":
      base = "Hysteresis";
      break;
    case "frequency_response":
    case "driven_response":
      base = "Frequency Response";
      break;
    case "fft_response":
      base = "FFT Response";
      break;
    case "dynamic_structure_factor":
      base = "Dynamic Structure Factor";
      break;
    case "antenna_field_solve":
    case "antenna":
      base = "Antenna Field Solve";
      break;
    default:
      base = kind
        .split(/[_-]+/)
        .filter(Boolean)
        .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
        .join(" ");
      break;
  }
  return targetSuffix ? `${base} · ${targetSuffix}` : base;
}

function isMultiKStageConfig(
  payload: Record<string, unknown>,
  enclosingHasKAxis: boolean,
): boolean {
  if (enclosingHasKAxis) return true;
  if (payload.finite_k === true || payload.multi_k === true) return true;
  const modeHint = (
    readString(payload, ["calculation_mode", "k_mode", "mode", "product_kind"]) ?? ""
  ).toLowerCase();
  if (
    modeHint === "dispersion_modal" ||
    modeHint.includes("dispersion") ||
    modeHint.includes("finite_k") ||
    modeHint.includes("multi_k")
  ) {
    return true;
  }
  const kSampling = asRecord(payload.k_sampling);
  if (kSampling) {
    const kind = (readString(kSampling, ["kind", "mode", "type"]) ?? "").toLowerCase();
    if (
      kind.includes("path") ||
      kind.includes("grid") ||
      kind.includes("dispersion") ||
      kind.includes("finite_k") ||
      kind.includes("list")
    ) {
      return true;
    }
    const count = typeof kSampling.count === "number" ? kSampling.count : 0;
    if (count > 1) return true;
  }
  if (Array.isArray(payload.k_points) && payload.k_points.length > 1) return true;
  if (Array.isArray(payload.k_vectors) && payload.k_vectors.length > 1) return true;
  if (Array.isArray(payload.wavevectors) && payload.wavevectors.length > 1) return true;
  return false;
}

function resolveFieldRetentionPolicy(
  payload: Record<string, unknown>,
  enclosingPolicy: "all" | "top_modes" | "stride" | "spectrum_only" | null,
): SolverResultStageNode["fieldRetentionPolicy"] {
  const direct = payload.field_retention;
  if (
    direct === "all" ||
    direct === "top_modes" ||
    direct === "stride" ||
    direct === "spectrum_only"
  ) {
    return direct;
  }
  const directRec = asRecord(direct);
  if (directRec) {
    const pol = directRec.policy;
    if (
      pol === "all" ||
      pol === "top_modes" ||
      pol === "stride" ||
      pol === "spectrum_only"
    ) {
      return pol;
    }
  }
  if (
    payload.save_eigenvectors === false ||
    payload.store_modes === false ||
    payload.save_mode_fields === false ||
    payload.spectrum_only === true
  ) {
    return "spectrum_only";
  }
  return enclosingPolicy ?? "all";
}

function mapRuntimeStageStatus(
  rawStatus: string | null | undefined,
): SolverResultStageStatus | null {
  const s = (rawStatus ?? "").trim().toLowerCase();
  if (!s) return null;
  if (s === "running" || s === "executing" || s === "in_progress" || s === "queued") {
    return "running";
  }
  if (s === "failed" || s === "error") return "failed";
  if (s === "partial" || s === "cancelled" || s === "canceled" || s === "stopped") {
    return "partial";
  }
  if (s === "completed" || s === "succeeded" || s === "done" || s === "ready") {
    return "ready";
  }
  if (s === "pending" || s === "idle" || s === "not_started") return "pending";
  return null;
}

function buildProductsForStage(options: {
  readonly stageKind: string;
  readonly stageStatus: SolverResultStageStatus;
  readonly isMultiK: boolean;
  readonly fieldRetentionPolicy: SolverResultStageNode["fieldRetentionPolicy"];
  readonly supportsMagnetizationInput: boolean;
  readonly hasSavedFields: boolean;
  readonly datasetId?: string | null;
}): readonly SolverResultProductDescriptor[] {
  const {
    stageKind,
    stageStatus,
    isMultiK,
    fieldRetentionPolicy,
    supportsMagnetizationInput,
    hasSavedFields,
    datasetId = null,
  } = options;

  switch (stageKind) {
    case "eigenmodes":
    case "eigen":
    case "modal_eigen":
    case "eigensolve": {
      const spectrumOnly = fieldRetentionPolicy === "spectrum_only" || !hasSavedFields;
      const products: SolverResultProductDescriptor[] = [
        {
          productId: "eigenfrequencies",
          label: "Eigenfrequencies",
          kind: "eigenfrequencies",
          status: stageStatus,
          datasetKind: "eigen_spectrum",
          datasetId,
        },
        {
          productId: "eigenmodes",
          label: "Eigenmodes",
          kind: "eigenmodes",
          status: stageStatus,
          datasetKind: "eigen_spectrum",
          datasetId,
        },
      ];
      if (isMultiK) {
        products.push({
          productId: "modal_dispersion",
          label: "Modal Dispersion",
          kind: "modal_dispersion",
          status: stageStatus,
          datasetKind: "dispersion_1d",
          datasetId,
        });
      }
      products.push({
        productId: "mode_visualization",
        label: "Mode Visualization",
        kind: "mode_visualization",
        status: spectrumOnly ? "unavailable" : stageStatus,
        datasetKind: "eigen_spectrum",
        datasetId,
        requiresSavedFields: true,
        unavailableReason: spectrumOnly
          ? "Mode field vectors were not saved for this stage (spectrum-only retention). Eigenfrequencies remain available."
          : null,
      });
      return products;
    }

    case "run":
    case "relax":
    case "time_domain":
    case "llg":
    case "autosave":
    case "table_autosave":
    case "save_state": {
      const fieldsBlocked = !hasSavedFields && stageStatus === "ready";
      return [
        {
          productId: "time_traces",
          label: "Time Traces",
          kind: "time_traces",
          status: stageStatus,
          datasetKind: "saved_scalar_trace",
          datasetId,
        },
        {
          productId: "magnetization",
          label: "Magnetization",
          kind: "magnetization",
          status:
            stageStatus === "ready" && !supportsMagnetizationInput
              ? "unavailable"
              : stageStatus,
          datasetKind: "time_trajectory",
          datasetId,
          unavailableReason:
            stageStatus === "ready" && !supportsMagnetizationInput
              ? "Magnetization snapshot was not retained for this stage."
              : null,
        },
        {
          productId: "saved_fields",
          label: "Saved Fields",
          kind: "saved_fields",
          status: fieldsBlocked ? "unavailable" : stageStatus,
          datasetKind: "time_trajectory",
          datasetId,
          requiresSavedFields: true,
          unavailableReason: fieldsBlocked
            ? "Spatial field snapshots were not saved by this stage; scalar time traces remain available."
            : null,
        },
      ];
    }

    case "hysteresis":
    case "hysteresis_loop":
    case "hysteresis_family":
      return [
        {
          productId: "hysteresis_loop",
          label: "M(H) Loop",
          kind: "hysteresis_loop",
          status: stageStatus,
          datasetKind: "hysteresis_loop",
          datasetId,
        },
        {
          productId: "hysteresis_branches",
          label: "Branches",
          kind: "hysteresis_branches",
          status: stageStatus,
          datasetKind: "hysteresis_loop",
          datasetId,
        },
      ];

    case "frequency_response":
    case "driven_response":
      return [
        {
          productId: "frequency_response",
          label: "Frequency Response",
          kind: "frequency_response",
          status: stageStatus,
          datasetKind: "fmr_spectrum",
          datasetId,
        },
      ];

    case "fft_response":
    case "dynamic_structure_factor":
      return [
        {
          productId: "dynamic_structure_factor",
          label: "Dynamic Structure Factor",
          kind: "dynamic_structure_factor",
          status: stageStatus,
          datasetKind: "dsf_1d",
          datasetId,
        },
      ];

    default:
      return [
        {
          productId: "stage_output",
          label: "Stage Output",
          kind: "generic_result",
          status: stageStatus,
          datasetId,
        },
      ];
  }
}

function collectSweepContextByEntryIndex(
  treeNodes: readonly StudyPipelineTreeNode[] | undefined,
): Map<
  number,
  {
    readonly fieldRetention: "all" | "top_modes" | "stride" | "spectrum_only";
    readonly hasKAxis: boolean;
  }
> {
  const map = new Map<
    number,
    {
      readonly fieldRetention: "all" | "top_modes" | "stride" | "spectrum_only";
      readonly hasKAxis: boolean;
    }
  >();
  if (!treeNodes) return map;

  const visit = (
    nodes: readonly StudyPipelineTreeNode[],
    inheritedRetention: "all" | "top_modes" | "stride" | "spectrum_only" | null,
    inheritedHasKAxis: boolean,
  ) => {
    for (const node of nodes) {
      if (node.nodeKind === "stage") {
        if (inheritedRetention !== null || inheritedHasKAxis) {
          map.set(node.entryIndex, {
            fieldRetention: inheritedRetention ?? "all",
            hasKAxis: inheritedHasKAxis,
          });
        }
      } else if (node.nodeKind === "group") {
        visit(node.children, inheritedRetention, inheritedHasKAxis);
      } else if (node.nodeKind === "sweep") {
        const sweepHasK =
          inheritedHasKAxis ||
          node.sweep.axes.some((axis) =>
            /(^|[._])k([xyz]|_?vec|_?mag)?($|[._])/i.test(
              `${axis.name} ${axis.target_path}`,
            ),
          );
        visit(node.sweep.children, node.sweep.field_retention.policy, sweepHasK);
      }
    }
  };

  visit(treeNodes, null, false);
  return map;
}

function projectArchiveSourceSolverResults(
  source: AnalysisSource,
  inspection: SourceInspectionRecord | undefined,
): SolverResultStageNode[] {
  // The accepted Study artifact itself identifies the saved state. Do not look
  // up a potentially different artifact from the active run or a folder scan.
  if (source.kind === "saved-run" && source.studyStageResult) {
    const result = source.studyStageResult;
    const stageId = result.authored_stage_id ?? result.source.step_id;
    if (!stageId || !result.artifact_id || !result.artifact_sha256 ||
        source.runId !== result.source.run_id || (source.projectId && source.projectId !== result.project_id)) return [];
    return [{
      nodeId: `${source.id}::${stageId}`,
      sourceId: source.id,
      stageId,
      stageKind: "run",
      label: source.label,
      entryIndex: 0,
      enabled: true,
      status: "ready",
      isMultiK: false,
      fieldRetentionPolicy: "unknown",
      products: buildProductsForStage({
        stageKind: "run",
        stageStatus: "ready",
        isMultiK: false,
        fieldRetentionPolicy: "unknown",
        supportsMagnetizationInput: result.supports_magnetization_input,
        hasSavedFields: result.supports_magnetization_input,
        datasetId: result.artifact_id,
      }),
      targetModuleId: "analysis.time-traces",
      artifactId: result.artifact_id,
      runId: result.source.run_id,
      studyStageResult: result,
      authoredRelation: result.authored_relation,
      isArchiveBacked: true,
    }];
  }
  if (!inspection || inspection.status === "error" || inspection.status === "inspecting") {
    return [];
  }
  const datasets: readonly AnalysisDatasetDescriptor[] = inspection.datasets ?? [];
  const confirmedKinds = new Set<AnalysisDatasetKind>([
    ...(inspection.capabilities?.availableDatasets ?? []),
    ...datasets.map((d) => d.kind),
  ]);
  if (confirmedKinds.size === 0) return [];

  const nodes: SolverResultStageNode[] = [];
  let idx = 0;

  const findDataset = (kinds: readonly AnalysisDatasetKind[]) =>
    datasets.find((d) => kinds.includes(d.kind)) ?? null;

  // 1. Confirmed Eigenmodes in archive (never fabricated for LLG-only archives!)
  if (confirmedKinds.has("eigen_spectrum") || confirmedKinds.has("parametric_cube")) {
    const eigenDs = findDataset(["eigen_spectrum", "parametric_cube"]);
    const prov = asRecord(eigenDs?.provenance);
    const hasMultiK =
      confirmedKinds.has("dispersion_1d") ||
      confirmedKinds.has("dispersion_2d_ifc") ||
      confirmedKinds.has("parametric_cube") ||
      prov?.multiK === true ||
      prov?.finite_k === true;
    const spectrumOnly =
      prov?.fieldRetention === "spectrum_only" ||
      prov?.field_retention === "spectrum_only" ||
      prov?.hasModeFields === false ||
      prov?.save_eigenvectors === false;
    const stageId = `archive:eigenmodes:${eigenDs?.datasetId ?? source.id}`;
    const retention: SolverResultStageNode["fieldRetentionPolicy"] = spectrumOnly
      ? "spectrum_only"
      : "all";
    nodes.push({
      nodeId: `${source.id}::${stageId}`,
      sourceId: source.id,
      stageId,
      stageKind: "eigenmodes",
      label: `Eigensolve · ${source.label}`,
      entryIndex: idx++,
      enabled: true,
      status: "ready",
      statusReason: null,
      isMultiK: hasMultiK,
      fieldRetentionPolicy: retention,
      products: buildProductsForStage({
        stageKind: "eigenmodes",
        stageStatus: "ready",
        isMultiK: hasMultiK,
        fieldRetentionPolicy: retention,
        supportsMagnetizationInput: true,
        hasSavedFields: !spectrumOnly,
        datasetId: eigenDs?.datasetId ?? null,
      }),
      targetModuleId: "analysis.eigensolve",
      runId: source.kind === "saved-run" ? source.runId : null,
      isArchiveBacked: true,
      metadata: {
        sourceKind: source.kind,
        datasetId: eigenDs?.datasetId ?? null,
      },
    });
  }

  // 2. Confirmed Hysteresis loop in archive
  if (confirmedKinds.has("hysteresis_loop")) {
    const hystDs = findDataset(["hysteresis_loop"]);
    const stageId = `archive:hysteresis:${hystDs?.datasetId ?? source.id}`;
    nodes.push({
      nodeId: `${source.id}::${stageId}`,
      sourceId: source.id,
      stageId,
      stageKind: "hysteresis",
      label: `Hysteresis · ${source.label}`,
      entryIndex: idx++,
      enabled: true,
      status: "ready",
      statusReason: null,
      isMultiK: false,
      fieldRetentionPolicy: "all",
      products: buildProductsForStage({
        stageKind: "hysteresis",
        stageStatus: "ready",
        isMultiK: false,
        fieldRetentionPolicy: "all",
        supportsMagnetizationInput: true,
        hasSavedFields: true,
        datasetId: hystDs?.datasetId ?? null,
      }),
      targetModuleId: "analysis.hysteresis",
      runId: source.kind === "saved-run" ? source.runId : null,
      isArchiveBacked: true,
      metadata: {
        sourceKind: source.kind,
        datasetId: hystDs?.datasetId ?? null,
      },
    });
  }

  // 3. Confirmed Time-Domain LLG / Trajectory in archive
  if (confirmedKinds.has("time_trajectory") || confirmedKinds.has("saved_scalar_trace")) {
    const trajDs = findDataset(["time_trajectory", "saved_scalar_trace"]);
    const hasFields = confirmedKinds.has("time_trajectory");
    const stageId = `archive:time_domain:${trajDs?.datasetId ?? source.id}`;
    nodes.push({
      nodeId: `${source.id}::${stageId}`,
      sourceId: source.id,
      stageId,
      stageKind: "run",
      label: `LLG · ${source.label}`,
      entryIndex: idx++,
      enabled: true,
      status: "ready",
      statusReason: null,
      isMultiK: false,
      fieldRetentionPolicy: hasFields ? "all" : "spectrum_only",
      products: buildProductsForStage({
        stageKind: "run",
        stageStatus: "ready",
        isMultiK: false,
        fieldRetentionPolicy: hasFields ? "all" : "spectrum_only",
        supportsMagnetizationInput: hasFields,
        hasSavedFields: hasFields,
        datasetId: trajDs?.datasetId ?? null,
      }),
      targetModuleId: "analysis.time-traces",
      runId: source.kind === "saved-run" ? source.runId : null,
      isArchiveBacked: true,
      metadata: {
        sourceKind: source.kind,
        datasetId: trajDs?.datasetId ?? null,
        trajectoryPath: inspection.trajectoryPath ?? null,
      },
    });
  }

  // 4. Confirmed Driven / Frequency Response in archive
  if (confirmedKinds.has("fmr_spectrum") || confirmedKinds.has("fmr_field_map")) {
    const fmrDs = findDataset(["fmr_spectrum", "fmr_field_map"]);
    const stageId = `archive:frequency_response:${fmrDs?.datasetId ?? source.id}`;
    nodes.push({
      nodeId: `${source.id}::${stageId}`,
      sourceId: source.id,
      stageId,
      stageKind: "frequency_response",
      label: `Frequency Response · ${source.label}`,
      entryIndex: idx++,
      enabled: true,
      status: "ready",
      statusReason: null,
      isMultiK: false,
      fieldRetentionPolicy: "all",
      products: buildProductsForStage({
        stageKind: "frequency_response",
        stageStatus: "ready",
        isMultiK: false,
        fieldRetentionPolicy: "all",
        supportsMagnetizationInput: false,
        hasSavedFields: false,
        datasetId: fmrDs?.datasetId ?? null,
      }),
      targetModuleId: "analysis.resonance",
      runId: source.kind === "saved-run" ? source.runId : null,
      isArchiveBacked: true,
    });
  }

  // 5. Confirmed Dynamic Structure Factor in archive
  if (confirmedKinds.has("dsf_1d") || confirmedKinds.has("dsf_3d")) {
    const dsfDs = findDataset(["dsf_1d", "dsf_3d"]);
    const stageId = `archive:dsf:${dsfDs?.datasetId ?? source.id}`;
    nodes.push({
      nodeId: `${source.id}::${stageId}`,
      sourceId: source.id,
      stageId,
      stageKind: "dynamic_structure_factor",
      label: `Dynamic Structure Factor · ${source.label}`,
      entryIndex: idx++,
      enabled: true,
      status: "ready",
      statusReason: null,
      isMultiK: true,
      fieldRetentionPolicy: "all",
      products: buildProductsForStage({
        stageKind: "dynamic_structure_factor",
        stageStatus: "ready",
        isMultiK: true,
        fieldRetentionPolicy: "all",
        supportsMagnetizationInput: false,
        hasSavedFields: false,
        datasetId: dsfDs?.datasetId ?? null,
      }),
      targetModuleId: "analysis.dispersion",
      runId: source.kind === "saved-run" ? source.runId : null,
      isArchiveBacked: true,
    });
  }

  return nodes;
}

/**
 * Pure 1:1 projection of `Solver Results` nodes from:
 *   1. Active Study stages (`readStudyStageSource` + `useStageExecutionResource` + `useStudyStageResultsResource`)
 *   2. Confirmed sessionless archive datasets (`saved-run`, `standalone-file`, `folder-batch`).
 *
 * Guarantees:
 * - Every configured Study stage appears BEFORE Solve (`status: "pending"`), then updates in place.
 * - Distinct stages of the same type keep separate nodes keyed by stable `stageId`.
 * - Multi-`k` Eigensolve keeps `analysis.eigensolve` identity with a `Modal Dispersion` product view.
 * - `spectrum_only` retention blocks only `Mode Visualization`, never `Eigenfrequencies`.
 * - Zero fake solver entries in empty or LLG-only studies; zero Compute calls triggered.
 */
export function projectSolverResults(
  input: ProjectSolverResultsInput,
): readonly SolverResultStageNode[] {
  const resultNodes: SolverResultStageNode[] = [];
  const runtimeByOwner = runtimeStagesByOwner(input.stageExecution ?? null);
  const activeStudySource = input.activeStudySourceId
    ? input.sources.find((source) => source.id === input.activeStudySourceId)
    : input.sources.find((source) => source.kind === "active-study");
  const requestedRun = activeStudySource?.kind === "active-study" ? activeStudySource.runId : null;
  const resultsByStageId = new Map<string, StudyStageResult>();
  for (const result of input.studyStageResults?.results ?? []) {
    if (result.authored_relation === "stage_absent") continue;
    if (requestedRun && requestedRun !== "pending-study" && requestedRun !== result.source.run_id) continue;
    const owner = result.authored_stage_id ?? result.source.step_id;
    if (!owner) continue;
    const previous = resultsByStageId.get(owner);
    if (!previous || Date.parse(result.accepted_at) > Date.parse(previous.accepted_at)) {
      resultsByStageId.set(owner, result);
    }
  }
  const effectiveStudySourceId =
    input.activeStudySourceId ?? activeStudySource?.id ?? "active-study:current";

  // 1. Active Study stages (UI & Python script_imported via canonical `readStudyStageSource`)
  if (input.study !== undefined && input.study !== null) {
    const parsed = readStudyStageSource(input.study);
    if (parsed.kind !== "invalid") {
      const sweepCtxByIndex = collectSweepContextByEntryIndex(parsed.treeNodes);
      for (let i = 0; i < parsed.entries.length; i += 1) {
        const entry = parsed.entries[i]!;
        const stageKind = normalizeStageKind(entry);
        const stageId =
          (entry.queueId && entry.queueId.trim()) ||
          readString(entry.payload, ["id", "stage_id", "authored_stage_id", "node_id"]) ||
          `stage-${i}`;
        const latestResult = resultsByStageId.get(stageId) ?? null;

        if (isPureSetupStageKind(stageKind) && !latestResult) {
          continue;
        }

        const runtimeStage = runtimeByOwner.get(stageId) ?? null;
        const runtimeStatus = mapRuntimeStageStatus(runtimeStage?.status);
        const sweepCtx = sweepCtxByIndex.get(i);
        const fieldRetention = resolveFieldRetentionPolicy(
          entry.payload,
          sweepCtx?.fieldRetention ?? null,
        );
        const isMultiK = isMultiKStageConfig(
          entry.payload,
          sweepCtx?.hasKAxis ?? false,
        );

        let status: SolverResultStageStatus;
        let statusReason: string | null = null;
        if (runtimeStatus === "running") {
          status = "running";
          statusReason = "Solver stage is currently running.";
        } else if (runtimeStatus === "failed") {
          status = "failed";
          statusReason = "Solver stage failed; inspect logs or stage parameters in Study.";
        } else if (latestResult) {
          if (latestResult.authored_relation === "authored_input_changed") {
            status = "stale";
            statusReason =
              "Study parameters changed since this result was produced. Re-run Solve in Study to refresh.";
          } else if (runtimeStatus === "partial") {
            status = "partial";
            statusReason = "Stage stopped early with partial saved results.";
          } else {
            status = "ready";
          }
        } else if (runtimeStatus === "ready") {
          status = "ready";
        } else if (runtimeStatus === "partial") {
          status = "partial";
          statusReason = "Stage completed partially.";
        } else if (!entry.enabled) {
          status = "unavailable";
          statusReason = "Stage is disabled in Study.";
        } else {
          status = "pending";
          statusReason = "Configured in Study — awaiting Solve.";
        }

        const explicitLabel =
          (entry.label && entry.label.trim()) ||
          readString(entry.payload, ["label", "name", "title"]);
        const label = explicitLabel || canonicalStageLabel(stageKind, entry.payload);
        const target: AnalyzeModuleId = resolveStageAnalyzeTarget(
          stageKind,
          entry.payload,
        ).moduleId;

        const requestedModes = target === "analysis.eigensolve"
          ? entry.payload.count ?? entry.payload.eigen_count
          : null;
        const supportsMag = latestResult?.supports_magnetization_input ?? false;
        const hasSavedFields = fieldRetention !== "spectrum_only" &&
          (target === "analysis.eigensolve" || supportsMag);

        resultNodes.push({
          nodeId: `${effectiveStudySourceId}::${stageId}`,
          sourceId: effectiveStudySourceId,
          stageId,
          stageKind,
          label,
          entryIndex: i,
          enabled: entry.enabled,
          status,
          statusReason,
          isMultiK,
          fieldRetentionPolicy: fieldRetention,
          products: buildProductsForStage({
            stageKind,
            stageStatus: status,
            isMultiK,
            fieldRetentionPolicy: fieldRetention,
            supportsMagnetizationInput: supportsMag,
            hasSavedFields,
            datasetId: latestResult?.artifact_id ?? null,
          }),
          targetModuleId: target,
          studyStageResult: latestResult,
          artifactId: latestResult?.artifact_id ?? null,
          runId:
            latestResult?.source.run_id ??
            (activeStudySource?.kind === "active-study"
              ? activeStudySource.runId
              : null),
          authoredRelation: latestResult?.authored_relation ?? null,
          isArchiveBacked: false,
          metadata: {
            groupIds: entry.groupIds,
            calculationMode: readString(entry.payload, ["calculation_mode", "eigen_calculation_mode"]),
            modeCount: typeof requestedModes === "number" &&
              Number.isSafeInteger(requestedModes) && requestedModes > 0
              ? requestedModes
              : null,
            authoredSource: readString(entry.payload, ["source", "origin"]),
            ...(latestResult?.completion ? { completion: latestResult.completion } : {}),
          },
        });
      }
    }
  }

  // 2. Sessionless archive sources (`saved-run`, `standalone-file`, `folder-batch`)
  for (const source of input.sources) {
    if (source.kind === "active-study") continue;
    const archiveNodes = projectArchiveSourceSolverResults(
      source,
      input.sourceInspections[source.id],
    );
    resultNodes.push(...archiveNodes);
  }

  return resultNodes;
}
