import type { EChartsOption } from "echarts";

import type {
  ActiveResultFieldPlane,
  ActiveResultFieldRef,
  AnalysisContextStore,
  AnalysisDatasetDescriptor,
  AnalysisFocus,
  AnalysisSource,
  FolderBatchOverlayBundlePayload,
} from "@/kernel/analysis";
import { analysisContextStore } from "@/kernel/analysis";
import { analyzeSessionTabs } from "@/kernel/layout/analyzeSessionTabs";
import type {
  HysteresisBranchesResource,
  HysteresisBranchSchema,
  HysteresisMetricsResource,
  HysteresisMetricsSchema,
  HysteresisMinorLoopSchema,
  HysteresisMinorLoopsResource,
  HysteresisPointSchema,
  HysteresisPointsResource,
  HysteresisSupervisorLogResource,
} from "@/kernel/api/apiTypes";
import {
  minMaxFinite,
  type ResolvedChartThemePalette,
} from "@/shared/charts/ScientificEChart";
import type { ModeScalarRepresentation } from "@/shared/domain/analysis/modeDiagnostics";
import {
  buildScalarTableSeries,
  type TableRowsLike,
} from "@/shared/domain/analysis/scalarTableChart";
import {
  fetchRunScopedHysteresis,
  type RunScopedHysteresisRequest,
  type TrajectoryPostprocessingClient,
  type TrajectoryPostprocessingClientOptions,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import {
  buildHysteresisChartOption,
  getPointYValue,
  resolveHysteresisChartPointById,
  type HysteresisChartColors,
  type YAxisKey,
} from "@/shared/domain/study/HysteresisChart";

export type HysteresisViewMode =
  | "full"
  | "virgin"
  | "forward"
  | "return"
  | "minor"
  | "oop-ip-overlay"
  | "rgb-overlay";

export type HysteresisFieldUnit = "mT" | "kA/m";

export type ArchivedTraceMode = "magnetization" | "energies";

export interface HysteresisMarkerVisibility {
  readonly coercivity: boolean;
  readonly remanence: boolean;
  readonly saturation: boolean;
  readonly switching: boolean;
  readonly reversals: boolean;
  readonly adaptive: boolean;
  readonly supervisor: boolean;
}

export interface HysteresisStageTarget {
  readonly runId: string;
  readonly stageId: string;
  readonly folderPath?: string;
  readonly projectId?: string;
  readonly discretization: "fdm" | "fem";
  readonly sourceId: string;
  readonly sourceLabel: string;
}

export interface HysteresisStageOption {
  readonly stageId: string;
  readonly label: string;
}

export interface HysteresisStageData {
  readonly runId: string;
  readonly stageId: string;
  readonly revision: number | null;
  readonly revisionConsistent?: boolean;
  readonly points: readonly HysteresisPointSchema[];
  readonly branches: readonly HysteresisBranchSchema[];
  readonly minorLoops: readonly HysteresisMinorLoopSchema[];
  readonly metrics: HysteresisMetricsSchema | null;
  readonly supervisorLog?: HysteresisSupervisorLogResource | null;
  readonly warnings: readonly string[];
}

export interface HysteresisOverlayRun {
  readonly source: AnalysisSource;
  readonly label: string;
  readonly stageId: string;
  readonly points: readonly HysteresisPointSchema[];
  readonly metrics: HysteresisMetricsSchema | null;
  readonly error?: string | null;
}

export interface ArchivedTraceSeries {
  readonly id: string;
  readonly label: string;
  readonly unit: string;
  readonly values: readonly number[];
}

export interface ArchivedScalarTraceDataset {
  readonly sourceLabel: string;
  readonly xAxisLabel: string;
  readonly xAxisUnit: string;
  readonly xValues: readonly number[];
  readonly magnetizationSeries: readonly ArchivedTraceSeries[];
  readonly energySeries: readonly ArchivedTraceSeries[];
}

export interface HysteresisMetricCardItem {
  readonly id: string;
  readonly symbol: string;
  readonly subscript?: string;
  readonly superscript?: string;
  readonly label: string;
  readonly formattedValue: string;
  readonly estimated: boolean;
}

export interface HysteresisCompareDeltaRow {
  readonly sourceId: string;
  readonly label: string;
  readonly pointCount: number;
  readonly hcPlusDisplay: string;
  readonly hcDeltaDisplay: string;
  readonly mrPlusDisplay: string;
  readonly mrDeltaDisplay: string;
  readonly visible: boolean;
  readonly error?: string | null;
}

export interface HysteresisViewSettings {
  readonly stageId: string | null;
  /** Source ID that `stageId` was explicitly selected for (prevents stale cross-source bleed). */
  readonly stageSourceId: string | null;
  readonly viewMode: HysteresisViewMode;
  readonly yAxisKey: YAxisKey;
  readonly fieldUnit: HysteresisFieldUnit;
  readonly markerVisibility: HysteresisMarkerVisibility;
  readonly activePointId: number | null;
  readonly archivedTraceMode: ArchivedTraceMode;
  readonly hiddenCompareIds: readonly string[];
  readonly fieldRepresentation: ModeScalarRepresentation;
  readonly fieldComponent: NonNullable<ActiveResultFieldRef["component"]>;
  readonly fieldPlane: ActiveResultFieldPlane;
  readonly sliceFraction: number;
  readonly showNodes: boolean;
  readonly showArrows: boolean;
}

export interface HysteresisSessionlessLoadDeps {
  readonly client?: TrajectoryPostprocessingClient;
  readonly clientOptions?: TrajectoryPostprocessingClientOptions;
  readonly fetchHysteresis?: <TResponse = unknown>(
    request: RunScopedHysteresisRequest,
    signal?: AbortSignal,
  ) => Promise<TResponse>;
}

/** Exact mu_0 conversion factor matching `HysteresisChart.tsx`: 1 kA/m = 0.4 * pi mT. */
export const MU0_MT_PER_KA_M = 4 * Math.PI * 0.1;

const UNICODE_MINUS = "\u2212";
const THIN_SPACE = "\u2009";

export const DEFAULT_HYSTERESIS_MARKER_VISIBILITY: HysteresisMarkerVisibility = {
  coercivity: true,
  remanence: true,
  saturation: true,
  switching: true,
  reversals: true,
  adaptive: true,
  supervisor: true,
};

export const DEFAULT_HYSTERESIS_VIEW_SETTINGS: HysteresisViewSettings = {
  stageId: null,
  stageSourceId: null,
  viewMode: "full",
  yAxisKey: "m_parallel",
  fieldUnit: "mT",
  markerVisibility: DEFAULT_HYSTERESIS_MARKER_VISIBILITY,
  activePointId: null,
  archivedTraceMode: "magnetization",
  hiddenCompareIds: [],
  fieldRepresentation: "phasor",
  fieldComponent: "z",
  fieldPlane: "xy",
  sliceFraction: 0.5,
  showNodes: false,
  showArrows: true,
};

type ViewListener = () => void;

export class HysteresisViewStore {
  private state: HysteresisViewSettings;
  private stageData: HysteresisStageData | null = null;
  private overlays: readonly HysteresisOverlayRun[] = [];
  private readonly listeners = new Set<ViewListener>();

  constructor(initial?: Partial<HysteresisViewSettings>) {
    this.state = {
      ...DEFAULT_HYSTERESIS_VIEW_SETTINGS,
      ...initial,
      markerVisibility: {
        ...DEFAULT_HYSTERESIS_MARKER_VISIBILITY,
        ...(initial?.markerVisibility ?? {}),
      },
      hiddenCompareIds: [...(initial?.hiddenCompareIds ?? [])],
    };
  }

  get(): HysteresisViewSettings {
    return this.state;
  }

  getStageData(): HysteresisStageData | null {
    return this.stageData;
  }

  getOverlays(): readonly HysteresisOverlayRun[] {
    return this.overlays;
  }

  patch(update: Partial<HysteresisViewSettings>): void {
    this.state = {
      ...this.state,
      ...update,
      ...(update.markerVisibility
        ? {
            markerVisibility: {
              ...this.state.markerVisibility,
              ...update.markerVisibility,
            },
          }
        : {}),
    };
    this.notify();
  }

  setStageData(data: HysteresisStageData | null): void {
    this.stageData = data;
    this.notify();
  }

  setOverlays(overlays: readonly HysteresisOverlayRun[]): void {
    this.overlays = overlays;
    this.notify();
  }

  toggleMarker(key: keyof HysteresisMarkerVisibility): void {
    this.state = {
      ...this.state,
      markerVisibility: {
        ...this.state.markerVisibility,
        [key]: !this.state.markerVisibility[key],
      },
    };
    this.notify();
  }

  toggleCompareVisibility(sourceId: string): void {
    const exists = this.state.hiddenCompareIds.includes(sourceId);
    const next = exists
      ? this.state.hiddenCompareIds.filter((id) => id !== sourceId)
      : [...this.state.hiddenCompareIds, sourceId];
    this.state = { ...this.state, hiddenCompareIds: next };
    this.notify();
  }

  reset(): void {
    this.state = {
      ...DEFAULT_HYSTERESIS_VIEW_SETTINGS,
      markerVisibility: { ...DEFAULT_HYSTERESIS_MARKER_VISIBILITY },
      hiddenCompareIds: [],
    };
    this.stageData = null;
    this.overlays = [];
    this.notify();
  }

  subscribe(listener: ViewListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private notify(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export const hysteresisViewStore = new HysteresisViewStore();

const tabHysteresisViewStores = new Map<string, HysteresisViewStore>();
let tabCleanupUnsubscribe: (() => void) | null = null;

function ensureTabStoreCleanupSubscribed(): void {
  if (tabCleanupUnsubscribe) return;
  tabCleanupUnsubscribe = analyzeSessionTabs.subscribe(() => {
    const openTabIds = new Set(
      analyzeSessionTabs.getSnapshot().tabs.map((tab) => tab.id),
    );
    for (const tabId of tabHysteresisViewStores.keys()) {
      if (!openTabIds.has(tabId)) {
        tabHysteresisViewStores.delete(tabId);
      }
    }
  });
}

/**
 * Returns the isolated `HysteresisViewStore` bound to an independent Analyze
 * session tab (`analyze-*`), or the default live-session store when `tabId` is
 * `null`. Ensures switching between Analyze tabs never leaks stage selection,
 * active point, or display settings across tabs.
 */
export function getHysteresisViewStoreForTab(
  tabId: string | null,
): HysteresisViewStore {
  if (!tabId) return hysteresisViewStore;
  ensureTabStoreCleanupSubscribed();
  let store = tabHysteresisViewStores.get(tabId);
  if (!store) {
    store = new HysteresisViewStore();
    tabHysteresisViewStores.set(tabId, store);
  }
  return store;
}

/** Returns the `HysteresisViewStore` for whichever Analyze tab (or live session) is currently active. */
export function getActiveHysteresisViewStore(): HysteresisViewStore {
  return getHysteresisViewStoreForTab(analyzeSessionTabs.getSnapshot().activeTabId);
}

/** Clears per-tab hysteresis stores and resets the default live store (for unit tests). */
export function resetHysteresisTabStoresForTests(): void {
  tabCleanupUnsubscribe?.();
  tabCleanupUnsubscribe = null;
  tabHysteresisViewStores.clear();
  hysteresisViewStore.reset();
}

/**
 * Resolves the effective user-selected stage ID for `source`, ignoring any
 * `stageId` that belonged to a different `AnalysisSource`.
 */
export function resolvePreferredStageIdForSource(
  settings: Pick<HysteresisViewSettings, "stageId" | "stageSourceId">,
  source: AnalysisSource | null,
): string | null {
  const stageId = settings.stageId?.trim() || null;
  if (!stageId) return null;
  if (
    settings.stageSourceId &&
    source &&
    settings.stageSourceId !== source.id
  ) {
    return null;
  }
  return stageId;
}

export function convertFieldFromMt(
  fieldMt: number,
  unit: HysteresisFieldUnit,
): number {
  if (unit === "kA/m") return fieldMt / MU0_MT_PER_KA_M;
  return fieldMt;
}

export function formatSignedNumber(value: number, digits = 2): string {
  if (!Number.isFinite(value)) return "—";
  const rounded = Object.is(value, -0) ? (0).toFixed(digits) : value.toFixed(digits);
  return rounded.startsWith("-") ? `${UNICODE_MINUS}${rounded.slice(1)}` : rounded;
}

export function formatFieldWithUnit(
  fieldMt: number | null | undefined,
  unit: HysteresisFieldUnit,
  digits = 2,
): string {
  if (typeof fieldMt !== "number" || !Number.isFinite(fieldMt)) return "—";
  const converted = convertFieldFromMt(fieldMt, unit);
  return `${formatSignedNumber(converted, digits)}${THIN_SPACE}${unit}`;
}

export function formatMomentValue(
  value: number | null | undefined,
  digits = 4,
): string {
  if (typeof value !== "number" || !Number.isFinite(value)) return "—";
  return formatSignedNumber(value, digits);
}

export function getHysteresisPointYValue(
  point: HysteresisPointSchema,
  yAxisKey: YAxisKey,
): number {
  return getPointYValue(point, yAxisKey);
}

/**
 * Resolves the run-scoped hysteresis query target directly from `AnalysisContextStore.activeSource`
 * and `focus`, completely independent of `kernel.selection.ref.type` (permanently resolving `#82`).
 */
export function resolveHysteresisTargetFromSource(
  source: AnalysisSource | null,
  focus?: AnalysisFocus | null,
  preferredStageId?: string | null,
): HysteresisStageTarget | null {
  if (!source || source.kind === "standalone-file") return null;

  const sourceStageId =
    source.kind === "active-study" ? source.stageId?.trim() || undefined : undefined;
  const focusStageId = focus?.stageId?.trim() || undefined;
  const preferred = preferredStageId?.trim() || undefined;
  const effectiveFocusStage =
    focusStageId &&
    !(
      (focusStageId === "hysteresis" || focusStageId === "default") &&
      sourceStageId &&
      sourceStageId !== "hysteresis" &&
      sourceStageId !== "default"
    )
      ? focusStageId
      : undefined;
  const explicitStage =
    preferred || effectiveFocusStage || sourceStageId || "hysteresis";

  if (source.kind === "active-study") {
    return {
      runId: source.runId,
      stageId: explicitStage,
      discretization: source.discretization ?? "fdm",
      sourceId: source.id,
      sourceLabel: source.label,
    };
  }

  if (source.kind === "saved-run") {
    return {
      runId: source.runId,
      stageId: explicitStage,
      ...(source.folderPath ? { folderPath: source.folderPath } : {}),
      ...(source.projectId ? { projectId: source.projectId } : {}),
      discretization: source.discretization ?? "fdm",
      sourceId: source.id,
      sourceLabel: source.label,
    };
  }

  // Folder batch: target the root folder or first member directory.
  const firstFolderMember =
    source.memberPaths.find(
      (p) =>
        !p.toLowerCase().endsWith(".zarr") &&
        !p.toLowerCase().endsWith(".zarr.zip") &&
        !p.toLowerCase().endsWith(".h5") &&
        !p.toLowerCase().endsWith(".hdf5"),
    ) ?? source.rootPath;

  const baseName =
    firstFolderMember.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || source.label;

  return {
    runId: baseName,
    stageId: explicitStage,
    folderPath: firstFolderMember,
    discretization: "fdm",
    sourceId: source.id,
    sourceLabel: source.label,
  };
}

export function discoverHysteresisStagesFromDatasets(
  datasets: readonly AnalysisDatasetDescriptor[],
): readonly HysteresisStageOption[] {
  const seen = new Map<string, HysteresisStageOption>();
  for (const descriptor of datasets) {
    if (descriptor.kind !== "hysteresis_loop") continue;
    const stageId = descriptor.stageId?.trim() || descriptor.datasetId;
    if (!seen.has(stageId)) {
      seen.set(stageId, {
        stageId,
        label: descriptor.label || stageId,
      });
    }
  }
  return Array.from(seen.values());
}

/**
 * Loads hysteresis points, metrics, branches, and minor loops sessionlessly via
 * `fetchRunScopedHysteresis` (Decision 1B — works with empty session and partial files).
 */
export async function loadSessionlessHysteresisStage(
  target: HysteresisStageTarget,
  deps: HysteresisSessionlessLoadDeps = {},
  signal?: AbortSignal,
): Promise<HysteresisStageData> {
  const fetcher =
    deps.fetchHysteresis ??
    (<TResponse = unknown>(request: RunScopedHysteresisRequest, sig?: AbortSignal) =>
      fetchRunScopedHysteresis<TResponse>(
        request,
        deps.client ?? { sessionless: true, ...deps.clientOptions },
        { signal: sig },
      ));

  const baseReq = {
    runId: target.runId,
    stageId: target.stageId,
    ...(target.folderPath ? { folderPath: target.folderPath } : {}),
    ...(target.projectId ? { projectId: target.projectId } : {}),
  };

  const warnings: string[] = [];

  const [
    pointsResult,
    metricsResult,
    branchesResult,
    minorLoopsResult,
    supervisorLogResult,
  ] = await Promise.allSettled([
    fetcher<HysteresisPointsResource>({ ...baseReq, endpoint: "points" }, signal),
    fetcher<HysteresisMetricsResource>({ ...baseReq, endpoint: "metrics" }, signal),
    fetcher<HysteresisBranchesResource>({ ...baseReq, endpoint: "branches" }, signal),
    fetcher<HysteresisMinorLoopsResource>({ ...baseReq, endpoint: "minor-loops" }, signal),
    fetcher<HysteresisSupervisorLogResource>(
      { ...baseReq, endpoint: "supervisor-log" },
      signal,
    ),
  ]);

  const pointsRes = pointsResult.status === "fulfilled" ? pointsResult.value : null;
  const metricsRes = metricsResult.status === "fulfilled" ? metricsResult.value : null;
  const branchesRes = branchesResult.status === "fulfilled" ? branchesResult.value : null;
  const minorLoopsRes = minorLoopsResult.status === "fulfilled" ? minorLoopsResult.value : null;
  const supervisorLogRes =
    supervisorLogResult.status === "fulfilled" ? supervisorLogResult.value : null;

  if (!pointsRes && !branchesRes) {
    const firstError =
      pointsResult.status === "rejected"
        ? pointsResult.reason
        : branchesResult.status === "rejected"
          ? branchesResult.reason
          : new Error("Hysteresis stage data not found.");
    throw firstError instanceof Error ? firstError : new Error(String(firstError));
  }

  if (metricsResult.status === "rejected") {
    warnings.push("Metrics artifact not published — computing client summary where possible.");
  }
  if (branchesResult.status === "rejected") {
    warnings.push("Branch decomposition not published — plotting raw point sequence.");
  }

  const canonicalStageId = pointsRes?.stage_id ?? branchesRes?.stage_id ?? target.stageId;
  const canonicalRevision = pointsRes?.revision ?? branchesRes?.revision ?? metricsRes?.revision ?? null;
  let revisionConsistent = true;

  const isCoherentResponse = (
    label: string,
    res: { stage_id?: string | null; revision?: number | null } | null,
  ): boolean => {
    if (!res) return false;
    if (res.stage_id && canonicalStageId && res.stage_id !== canonicalStageId) {
      revisionConsistent = false;
      warnings.push(
        `Discarded mismatched ${label} response (stage '${res.stage_id}' != '${canonicalStageId}').`,
      );
      return false;
    }
    if (
      res.revision != null &&
      canonicalRevision != null &&
      res.revision !== canonicalRevision
    ) {
      revisionConsistent = false;
      warnings.push(
        `Discarded stale ${label} response (revision ${res.revision} != ${canonicalRevision}).`,
      );
      return false;
    }
    return true;
  };

  const coherentBranchesRes = isCoherentResponse("branches", branchesRes) ? branchesRes : null;
  const coherentMetricsRes = isCoherentResponse("metrics", metricsRes) ? metricsRes : null;
  const coherentMinorLoopsRes = isCoherentResponse("minor-loops", minorLoopsRes)
    ? minorLoopsRes
    : null;

  const branches = Array.isArray(coherentBranchesRes?.branches)
    ? coherentBranchesRes.branches
    : [];
  const points =
    Array.isArray(pointsRes?.points) && pointsRes.points.length > 0
      ? pointsRes.points
      : branches.flatMap((b) => b.points);
  const minorLoops = Array.isArray(coherentMinorLoopsRes?.minor_loops)
    ? coherentMinorLoopsRes.minor_loops
    : [];

  return {
    runId: target.runId,
    stageId: canonicalStageId,
    revision: canonicalRevision,
    revisionConsistent,
    points,
    branches,
    minorLoops,
    metrics: coherentMetricsRes?.metrics ?? null,
    supervisorLog: supervisorLogRes,
    warnings,
  };
}

/**
 * Builds the canonical `ActiveResultFieldRef` for a clicked hysteresis field point `H_i`
 * so `SpatialModeViewerPane` displays the domain state in Analyze 2D / Analyze 3D without
 * ever leaving `Analyze` or touching Live 3D.
 */
export function buildHysteresisResultFieldRef({
  point,
  source,
  stageId,
  settings,
  revision,
}: {
  readonly point: HysteresisPointSchema;
  readonly source: AnalysisSource;
  readonly stageId: string;
  readonly settings: Pick<
    HysteresisViewSettings,
    | "fieldRepresentation"
    | "fieldComponent"
    | "fieldPlane"
    | "sliceFraction"
    | "showNodes"
    | "showArrows"
    | "fieldUnit"
  >;
  readonly revision?: number | null;
}): ActiveResultFieldRef {
  const discretization: "fdm" | "fem" =
    (source.kind === "saved-run" || source.kind === "active-study") &&
    source.discretization === "fem"
      ? "fem"
      : "fdm";
  const runId =
    source.kind === "active-study" || source.kind === "saved-run"
      ? source.runId
      : source.label;
  const folderPath =
    source.kind === "saved-run"
      ? source.folderPath
      : source.kind === "folder-batch"
        ? source.rootPath
        : undefined;
  const projectId = source.kind === "saved-run" ? source.projectId : undefined;
  const fieldLabel = formatFieldWithUnit(point.field_value_mT, settings.fieldUnit, 2);

  return {
    id: `hysteresis-step:${source.id}:${stageId}:${point.point_id}`,
    sourceId: source.id,
    sourceKind: "hysteresis-step",
    discretization,
    label: `H = ${fieldLabel} (pt #${point.point_id})`,
    runId,
    ...(projectId ? { projectId } : {}),
    ...(folderPath ? { folderPath } : {}),
    stageId,
    datasetId: `hysteresis:${stageId}`,
    ...(revision != null ? { datasetRevision: String(revision) } : {}),
    quantityId: "m",
    pointId: point.point_id,
    ...(point.snapshot_id ? { snapshotId: point.snapshot_id } : {}),
    fieldValueT: point.field_value_mT * 1e-3,
    representation: settings.fieldRepresentation,
    component: settings.fieldComponent,
    showNodes: settings.showNodes,
    showArrows: settings.showArrows,
    plane: settings.fieldPlane,
    sliceFraction: settings.sliceFraction,
  };
}

/**
 * Selects a hysteresis field point `H_i` into `AnalysisContextStore` (`activeResultFieldRef`
 * + `focus`) without changing `activeModuleId` or leaving `Analyze`.
 */
export function selectHysteresisPointIntoContext({
  point,
  source,
  stageId,
  settings,
  revision,
  store = analysisContextStore,
  viewStore = getActiveHysteresisViewStore(),
}: {
  readonly point: HysteresisPointSchema;
  readonly source: AnalysisSource;
  readonly stageId: string;
  readonly settings: HysteresisViewSettings;
  readonly revision?: number | null;
  readonly store?: AnalysisContextStore;
  readonly viewStore?: HysteresisViewStore;
}): ActiveResultFieldRef | null {
  viewStore.patch({ activePointId: point.point_id });
  store.patchFocus({
    stageId,
    pointIndex: point.point_id,
    fieldValueT: point.field_value_mT * 1e-3,
  });

  // Never emit a snapshot-less hysteresis field reference, because the plain field endpoint
  // falls back to `fields/m/latest.json` and would mislabel the final state as point H_i.
  const hasSnapshot =
    typeof point.snapshot_id === "string" && point.snapshot_id.trim().length > 0;
  if (!hasSnapshot) {
    const fieldLabel = formatFieldWithUnit(point.field_value_mT, settings.fieldUnit, 2);
    store.setActiveResultFieldRef(null);
    store.setAnalyticOnlyNotice(
      true,
      `No spatial magnetization snapshot was recorded at H = ${fieldLabel} (pt #${point.point_id}).`,
    );
    return null;
  }

  const fieldRef = buildHysteresisResultFieldRef({
    point,
    source,
    stageId,
    settings,
    revision,
  });
  store.setAnalyticOnlyNotice(false, null);
  store.setActiveResultFieldRef(fieldRef);
  return fieldRef;
}

export function resolveHysteresisPaletteColors(
  palette: ResolvedChartThemePalette,
): HysteresisChartColors {
  return {
    active: palette.series[4] ?? palette.accent, // Mauve
    axis: palette.textSecondary,
    border: palette.borderSubtle,
    branchDescending: palette.series[0] ?? palette.accent, // Blue
    branchAscending: palette.series[1] ?? palette.live, // Teal
    metric: palette.series[3] ?? palette.warning, // Peach
    remanence: palette.series[2] ?? palette.success, // Green
    surface: palette.panelBackground,
    text: palette.textPrimary,
    textMuted: palette.textMuted,
  };
}

function filterMetricsByMarkerVisibility(
  metrics: HysteresisMetricsSchema | null | undefined,
  visibility: HysteresisMarkerVisibility,
): HysteresisMetricsSchema | null {
  if (!metrics) return null;
  return {
    ...metrics,
    H_c_plus: visibility.coercivity ? metrics.H_c_plus : null,
    H_c_minus: visibility.coercivity ? metrics.H_c_minus : null,
    M_r_plus: visibility.remanence ? metrics.M_r_plus : null,
    M_r_minus: visibility.remanence ? metrics.M_r_minus : null,
    saturation_preparation_field_mT: visibility.saturation
      ? metrics.saturation_preparation_field_mT
      : null,
    switching_field_candidates: visibility.switching
      ? metrics.switching_field_candidates
      : [],
  };
}

function filterPointsByMarkerVisibility(
  points: readonly HysteresisPointSchema[],
  visibility: HysteresisMarkerVisibility,
): HysteresisPointSchema[] {
  return points.map((pt) => ({
    ...pt,
    is_reversal_field: visibility.reversals ? pt.is_reversal_field : false,
    adaptive_inserted: visibility.adaptive ? pt.adaptive_inserted : false,
  }));
}

/**
 * Pure ECharts option builder for the Analyze Studio M(H) loop.
 * Reuses `buildHysteresisChartOption` from `@/shared/domain/study/HysteresisChart`,
 * enforces flat Catppuccin tokens, horizontal-only dashed gridlines, 8x8 square legend
 * swatches, flat unshadowed series styling, and layers pinned comparison overlays.
 */
export function buildHysteresisLoopChartOption({
  stageData,
  settings,
  palette,
  overlays = [],
  overlayBundle = null,
}: {
  readonly stageData: HysteresisStageData;
  readonly settings: HysteresisViewSettings;
  readonly palette: ResolvedChartThemePalette;
  readonly overlays?: readonly HysteresisOverlayRun[];
  readonly overlayBundle?: FolderBatchOverlayBundlePayload | null;
}): EChartsOption {
  const colors = resolveHysteresisPaletteColors(palette);
  const formatXValue = (fieldMt: number) =>
    convertFieldFromMt(fieldMt, settings.fieldUnit);

  const visiblePoints = filterPointsByMarkerVisibility(
    stageData.points,
    settings.markerVisibility,
  );
  const filteredMetrics = filterMetricsByMarkerVisibility(
    stageData.metrics,
    settings.markerVisibility,
  );

  const activePoint =
    settings.activePointId != null
      ? resolveHysteresisChartPointById(
          stageData.points,
          [...stageData.branches],
          [...stageData.minorLoops],
          settings.activePointId,
        )
      : null;

  const baseOption = buildHysteresisChartOption({
    activePoint,
    angularFamily: null,
    branchMode: null,
    branches: stageData.branches.map((branch) => ({
      ...branch,
      points: filterPointsByMarkerVisibility(branch.points, settings.markerVisibility),
    })),
    colors,
    formatXValue,
    liveFieldValue: null,
    liveSweep: false,
    liveYValue: null,
    metrics: filteredMetrics,
    minorLoops: [...stageData.minorLoops],
    points: visiblePoints,
    preserveZoomWindow: false,
    viewMode: settings.viewMode,
    xAxisUnit: settings.fieldUnit,
    yAxisKey: settings.yAxisKey,
  });

  const baseSeries = Array.isArray(baseOption.series) ? [...baseOption.series] : [];
  const hiddenSet = new Set(settings.hiddenCompareIds);

  overlays.forEach((overlay, idx) => {
    if (hiddenSet.has(overlay.source.id) || overlay.points.length === 0) return;
    const strokeColor =
      palette.series[(idx + 3) % palette.series.length] ?? palette.accent;
    baseSeries.push({
      id: `compare:${overlay.source.id}`,
      name: `${overlay.label} (compare)`,
      type: "line",
      smooth: false,
      showSymbol: false,
      lineStyle: {
        width: 2,
        type: "dashed",
        color: strokeColor,
      },
      itemStyle: { color: strokeColor },
      data: overlay.points.map((pt) => [
        formatXValue(pt.field_value_mT),
        getHysteresisPointYValue(pt, settings.yAxisKey),
        pt.point_id,
      ]),
    });
  });

  if (
    settings.markerVisibility.supervisor &&
    stageData.supervisorLog?.events?.length &&
    stageData.points.length > 0
  ) {
    const markerEvents = stageData.supervisorLog.events.filter(
      (ev) =>
        ev.action === "rollback_and_shrink" ||
        ev.action === "escalate_solver" ||
        ev.outcome === "saddle_escaped" ||
        ev.outcome === "saddle_not_escaped" ||
        ev.outcome === "minimum_certified",
    );
    if (markerEvents.length > 0) {
      const markerData = markerEvents.map((ev) => {
        let nearest = stageData.points[0]!;
        let bestDist = Math.abs(nearest.field_value_mT - ev.field_mT);
        for (const pt of stageData.points) {
          const dist = Math.abs(pt.field_value_mT - ev.field_mT);
          if (dist < bestDist) {
            bestDist = dist;
            nearest = pt;
          }
        }
        const isEscape = ev.outcome === "saddle_escaped";
        const isRollback = ev.action === "rollback_and_shrink";
        const markerColor = isEscape
          ? palette.danger
          : isRollback
            ? palette.accent
            : ev.outcome === "minimum_certified"
              ? palette.success
              : palette.warning;
        return {
          name: `${ev.action.replace(/_/g, " ")} (${ev.outcome.replace(/_/g, " ")}) · ${ev.message}`,
          value: [
            formatXValue(ev.field_mT),
            getHysteresisPointYValue(nearest, settings.yAxisKey),
            nearest.point_id,
          ],
          symbol: isEscape ? "diamond" : isRollback ? "triangle" : "circle",
          symbolSize: isEscape ? 11 : 9,
          itemStyle: {
            color: markerColor,
            borderColor: palette.panelBackground,
            borderWidth: 1.5,
          },
        };
      });
      baseSeries.push({
        id: "supervisor:events",
        name: "Supervisor events",
        type: "scatter",
        z: 12,
        data: markerData,
      });
    }
  }

  // Note: `overlayBundle` contains frequency-domain spectra (frequenciesHz vs psd) and must
  // NEVER be plotted onto the M(H) applied-field axis. Keep parameter for API compatibility.
  void overlayBundle;

  return {
    ...baseOption,
    animation: false,
    backgroundColor: "transparent",
    legend: {
      top: 4,
      right: 12,
      type: "scroll",
      icon: "rect",
      itemWidth: 8,
      itemHeight: 8,
      textStyle: {
        color: palette.textSecondary,
        fontFamily: palette.fontFamily,
        fontSize: 11,
      },
    },
    grid: {
      left: 56,
      right: 20,
      top: 44,
      bottom: 52,
      containLabel: false,
    },
    xAxis: {
      ...(typeof baseOption.xAxis === "object" && !Array.isArray(baseOption.xAxis)
        ? baseOption.xAxis
        : {}),
      name:
        settings.fieldUnit === "mT"
          ? "Applied Field μ₀H [mT]"
          : "Applied Field H [kA/m]",
      nameTextStyle: {
        color: palette.textSecondary,
        fontFamily: palette.fontFamily,
        fontSize: 11,
      },
      axisLine: { lineStyle: { color: palette.borderControl } },
      axisLabel: {
        color: palette.textSecondary,
        fontFamily: palette.fontFamily,
        fontSize: 11,
      },
      splitLine: { show: false },
    },
    yAxis: {
      ...(typeof baseOption.yAxis === "object" && !Array.isArray(baseOption.yAxis)
        ? baseOption.yAxis
        : {}),
      nameTextStyle: {
        color: palette.textSecondary,
        fontFamily: palette.fontFamily,
        fontSize: 11,
      },
      axisLine: { lineStyle: { color: palette.borderControl } },
      axisLabel: {
        color: palette.textSecondary,
        fontFamily: palette.fontFamily,
        fontSize: 11,
      },
      splitLine: {
        show: true,
        lineStyle: { type: "dashed", color: palette.borderSubtle },
      },
    },
    series: baseSeries as EChartsOption["series"],
  };
}

/**
 * Extracts non-live archived scalar traces (`⟨m⟩` and optional `E(t)`) from saved hysteresis
 * points and/or an archived scalar table snapshot. Strictly archived snapshot — independent of Live Charts.
 */
export function buildArchivedScalarTracesFromHysteresis(
  points: readonly HysteresisPointSchema[],
  sourceLabel: string,
  archivedTable?: TableRowsLike | null,
): ArchivedScalarTraceDataset {
  if (archivedTable && archivedTable.columns.length >= 2) {
    const colIds = archivedTable.columns.map((c) => c.column_id);
    const xAxisId = colIds.includes("time")
      ? "time"
      : colIds.includes("t")
        ? "t"
        : colIds.includes("step")
          ? "step"
          : (colIds[0] ?? "step");
    const built = buildScalarTableSeries({
      table: archivedTable,
      tableId: "archived-snapshot",
      xAxisId,
    });
    const xCol = archivedTable.columns.find((c) => c.column_id === xAxisId);
    const energySeries: ArchivedTraceSeries[] = [];
    const magnetizationSeries: ArchivedTraceSeries[] = [];
    let xValues: number[] = [];

    for (const series of built) {
      const idLower = (series.columnId ?? series.id).toLowerCase();
      if (xValues.length === 0 && series.points.length > 0) {
        xValues = series.points.map((p) => p.x);
      }
      const entry: ArchivedTraceSeries = {
        id: series.columnId ?? series.id,
        label: series.label,
        unit: series.unit,
        values: series.points.map((p) => p.y),
      };
      if (
        idLower.startsWith("e_") ||
        idLower.includes("energy") ||
        series.unit.toLowerCase().includes("j")
      ) {
        energySeries.push(entry);
      } else if (
        idLower.includes("m_") ||
        idLower === "mx" ||
        idLower === "my" ||
        idLower === "mz" ||
        idLower.includes("mag")
      ) {
        magnetizationSeries.push(entry);
      }
    }

    if (magnetizationSeries.length > 0 || energySeries.length > 0) {
      return {
        sourceLabel,
        xAxisLabel: xCol?.label || xAxisId,
        xAxisUnit: xCol?.unit || "",
        xValues,
        magnetizationSeries,
        energySeries,
      };
    }
  }

  const xValues: number[] = [];
  const mx: number[] = [];
  const my: number[] = [];
  const mz: number[] = [];
  const mParallel: number[] = [];

  for (let i = 0; i < points.length; i += 1) {
    const pt = points[i];
    if (!pt) continue;
    xValues.push(pt.point_id);
    mx.push(pt.m_avg[0] ?? 0);
    my.push(pt.m_avg[1] ?? 0);
    mz.push(pt.m_avg[2] ?? 0);
    mParallel.push(pt.m_parallel);
  }

  return {
    sourceLabel,
    xAxisLabel: "Field Step Index",
    xAxisUnit: "",
    xValues,
    magnetizationSeries:
      xValues.length > 0
        ? [
            { id: "m_parallel", label: "⟨m∥⟩", unit: "M/Ms", values: mParallel },
            { id: "m_avg_x", label: "⟨mx⟩", unit: "M/Ms", values: mx },
            { id: "m_avg_y", label: "⟨my⟩", unit: "M/Ms", values: my },
            { id: "m_avg_z", label: "⟨mz⟩", unit: "M/Ms", values: mz },
          ]
        : [],
    energySeries: [],
  };
}

export function buildArchivedScalarTraceOption(
  dataset: ArchivedScalarTraceDataset,
  mode: ArchivedTraceMode,
  palette: ResolvedChartThemePalette,
): EChartsOption {
  const chosenSeries =
    mode === "energies" ? dataset.energySeries : dataset.magnetizationSeries;

  const seriesColors =
    mode === "magnetization"
      ? [palette.series[4] ?? palette.accent, palette.axisX, palette.axisY, palette.axisZ]
      : palette.series;

  const allValues: number[] = [];
  for (const s of chosenSeries) {
    for (let i = 0; i < s.values.length; i += 1) {
      const val = s.values[i];
      if (val !== undefined && Number.isFinite(val)) {
        allValues.push(val);
      }
    }
  }
  const extrema = minMaxFinite(allValues);
  const yUnit = chosenSeries[0]?.unit ?? (mode === "energies" ? "J" : "M/Ms");

  return {
    animation: false,
    backgroundColor: "transparent",
    legend: {
      top: 4,
      right: 12,
      type: "scroll",
      icon: "rect",
      itemWidth: 8,
      itemHeight: 8,
      textStyle: {
        color: palette.textSecondary,
        fontFamily: palette.fontFamily,
        fontSize: 11,
      },
    },
    tooltip: {
      trigger: "axis",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderControl,
      textStyle: {
        color: palette.textPrimary,
        fontFamily: palette.fontFamily,
        fontSize: 11,
      },
    },
    grid: {
      left: 56,
      right: 16,
      top: 44,
      bottom: 36,
      containLabel: false,
    },
    xAxis: {
      type: "value",
      scale: true,
      name: dataset.xAxisUnit
        ? `${dataset.xAxisLabel} [${dataset.xAxisUnit}]`
        : dataset.xAxisLabel,
      nameLocation: "middle",
      nameGap: 22,
      nameTextStyle: {
        color: palette.textSecondary,
        fontFamily: palette.fontFamily,
        fontSize: 11,
      },
      axisLine: { lineStyle: { color: palette.borderControl } },
      axisLabel: {
        color: palette.textSecondary,
        fontFamily: palette.fontFamily,
        fontSize: 11,
      },
      splitLine: { show: false },
    },
    yAxis: {
      type: "value",
      scale: true,
      ...(extrema && extrema.min === extrema.max
        ? { min: extrema.min - 0.1, max: extrema.max + 0.1 }
        : {}),
      name: mode === "energies" ? `Energy [${yUnit}]` : `⟨m⟩ [${yUnit}]`,
      nameTextStyle: {
        color: palette.textSecondary,
        fontFamily: palette.fontFamily,
        fontSize: 11,
      },
      axisLine: { lineStyle: { color: palette.borderControl } },
      axisLabel: {
        color: palette.textSecondary,
        fontFamily: palette.fontFamily,
        fontSize: 11,
      },
      splitLine: {
        show: true,
        lineStyle: { type: "dashed", color: palette.borderSubtle },
      },
    },
    series: chosenSeries.map((s, idx) => {
      const color = seriesColors[idx % seriesColors.length] ?? palette.accent;
      const coords: [number, number][] = [];
      const count = Math.min(dataset.xValues.length, s.values.length);
      for (let i = 0; i < count; i += 1) {
        const x = dataset.xValues[i];
        const y = s.values[i];
        if (x !== undefined && y !== undefined && Number.isFinite(x) && Number.isFinite(y)) {
          coords.push([x, y]);
        }
      }
      return {
        id: `archived:${s.id}`,
        name: s.label,
        type: "line",
        showSymbol: false,
        smooth: false,
        lineStyle: { width: 2, color },
        itemStyle: { color },
        data: coords,
      };
    }),
  };
}

function isVirginBranchPoint(point: HysteresisPointSchema): boolean {
  const role = (point.protocol_role ?? "").toLowerCase();
  if (role === "virgin" || role === "initial" || role.includes("virgin")) return true;
  const seg = (point.segment_id ?? "").toLowerCase();
  if (seg.startsWith("virgin") || seg.startsWith("initial")) return true;
  const b = (point.branch_id ?? "").toLowerCase();
  return b.includes("virgin") || b.includes("initial");
}

function isMinorBranchPoint(point: HysteresisPointSchema): boolean {
  if (point.minor_loop_id != null && point.minor_loop_id !== "") return true;
  return (point.protocol_role ?? "").toLowerCase() === "minor";
}

/**
 * Separates major-loop points from virgin/initial magnetization curves and minor loops.
 * Respects explicit `protocol_role` / `segment_id` / `branch_id` tags first, and falls back
 * to monotonic-segment detection for untagged 3-segment `0 -> +-Hmax -> -+Hmax -> +-Hmax` sweeps.
 */
export function extractMajorLoopPoints(
  points: readonly HysteresisPointSchema[],
): readonly HysteresisPointSchema[] {
  const nonMinor = points.filter((pt) => !isMinorBranchPoint(pt));
  const hasExplicitVirgin = nonMinor.some((pt) => isVirginBranchPoint(pt));
  if (hasExplicitVirgin) {
    return nonMinor.filter((pt) => !isVirginBranchPoint(pt));
  }
  if (nonMinor.length < 4) return nonMinor;

  // Detect untagged 3-segment virgin-then-major trajectory (0 -> extremum -> opposite extremum -> return)
  const segments: { dir: number; start: number; end: number }[] = [];
  let segStart = 0;
  let activeDir = 0;
  for (let i = 1; i < nonMinor.length; i += 1) {
    const dH = nonMinor[i]!.field_value_mT - nonMinor[i - 1]!.field_value_mT;
    const dir = Math.abs(dH) <= 1e-9 ? activeDir : dH > 0 ? 1 : -1;
    if (activeDir === 0) {
      activeDir = dir;
    } else if (dir !== 0 && dir !== activeDir) {
      segments.push({ dir: activeDir, start: segStart, end: i - 1 });
      segStart = i - 1;
      activeDir = dir;
    }
  }
  segments.push({ dir: activeDir, start: segStart, end: nonMinor.length - 1 });

  if (segments.length >= 3) {
    const s0 = segments[0]!;
    const s1 = segments[1]!;
    const s2 = segments[2]!;
    if (s0.dir !== 0 && s1.dir === -s0.dir && s2.dir === s0.dir) {
      let maxAbsH = 0;
      for (let i = 0; i < nonMinor.length; i += 1) {
        const absH = Math.abs(nonMinor[i]!.field_value_mT);
        if (absH > maxAbsH) maxAbsH = absH;
      }
      if (maxAbsH > 1e-12) {
        const hStart = nonMinor[s0.start]!.field_value_mT;
        const hPeak1 = nonMinor[s0.end]!.field_value_mT;
        const hPeak2 = nonMinor[s1.end]!.field_value_mT;
        const hEnd = nonMinor[s2.end]!.field_value_mT;
        const startsNearZero = Math.abs(hStart) <= 0.05 * maxAbsH;
        const reachesExtremum = Math.abs(hPeak1) >= 0.8 * maxAbsH;
        const crossesOpposite = hPeak1 * hPeak2 < 0;
        const returnsTowardPeak =
          Math.abs(hEnd - hPeak1) <= 0.25 * Math.abs(hPeak1 - hPeak2);
        if (startsNearZero && reachesExtremum && crossesOpposite && returnsTowardPeak) {
          return nonMinor.slice(s0.end);
        }
      }
    }
  }

  return nonMinor;
}

function isClosedMajorLoop(
  loopPts: readonly HysteresisPointSchema[],
  metrics?: HysteresisMetricsSchema | null,
): boolean {
  const closureStatus = metrics?.loop_closure_summary?.status;
  if (closureStatus === "open" || closureStatus === "unavailable") {
    return false;
  }
  if (closureStatus === "closed") {
    return true;
  }
  if (loopPts.length < 4) return false;

  let hasAsc = false;
  let hasDesc = false;
  let minH = Number.POSITIVE_INFINITY;
  let maxH = Number.NEGATIVE_INFINITY;
  for (let i = 0; i < loopPts.length; i += 1) {
    const h = loopPts[i]!.field_value_mT;
    if (h < minH) minH = h;
    if (h > maxH) maxH = h;
    if (i > 0) {
      const dH = h - loopPts[i - 1]!.field_value_mT;
      if (dH > 1e-9) hasAsc = true;
      if (dH < -1e-9) hasDesc = true;
    }
  }
  if (!hasAsc || !hasDesc) return false;

  const spanH = Math.max(1e-9, maxH - minH);
  const first = loopPts[0]!;
  const last = loopPts[loopPts.length - 1]!;
  const fieldGap = Math.abs(last.field_value_mT - first.field_value_mT);
  const mGap = Math.abs(last.m_parallel - first.m_parallel);
  return fieldGap <= Math.max(1e-3, 0.05 * spanH) && mGap <= 0.1;
}

function estimateFallbackCoercivityAndRemanence(
  points: readonly HysteresisPointSchema[],
): {
  hcPlus: number | null;
  hcMinus: number | null;
  mrPlus: number | null;
  mrMinus: number | null;
  hSat: number | null;
  maxAbsM: number;
  isSaturated: boolean;
} {
  if (points.length < 2) {
    return {
      hcPlus: null,
      hcMinus: null,
      mrPlus: null,
      mrMinus: null,
      hSat: null,
      maxAbsM: 0,
      isSaturated: false,
    };
  }

  // Separate virgin/initial curve and minor loops from major branches
  const loopPts = extractMajorLoopPoints(points);
  if (loopPts.length < 2) {
    return {
      hcPlus: null,
      hcMinus: null,
      mrPlus: null,
      mrMinus: null,
      hSat: null,
      maxAbsM: 0,
      isSaturated: false,
    };
  }

  let maxAbsM = 0;
  for (let i = 0; i < loopPts.length; i += 1) {
    const pt = loopPts[i];
    if (!pt) continue;
    const absM = Math.abs(pt.m_parallel);
    if (absM > maxAbsM) maxAbsM = absM;
  }

  // m_parallel is normalized M / Ms in [-1, 1]. Require true physical saturation (|m| >= 0.95)
  // AND plateau confirmation (>= 2 points at >= 0.99 * maxAbsM) rather than reporting endpoint |H| on an unsaturated ramp.
  const isSaturated = maxAbsM >= 0.95;
  let hSat: number | null = null;
  if (isSaturated) {
    const satThreshold = 0.99 * maxAbsM;
    let satPointCount = 0;
    let minSatField = Number.POSITIVE_INFINITY;
    for (let i = 0; i < loopPts.length; i += 1) {
      const pt = loopPts[i];
      if (!pt) continue;
      if (Math.abs(pt.m_parallel) >= satThreshold) {
        satPointCount += 1;
        const absH = Math.abs(pt.field_value_mT);
        if (absH < minSatField) minSatField = absH;
      }
    }
    if (satPointCount >= 2 && Number.isFinite(minSatField) && minSatField > 0) {
      hSat = minSatField;
    }
  }

  let hcPlus: number | null = null;
  let hcMinus: number | null = null;
  let mrPlus: number | null = null;
  let mrMinus: number | null = null;

  for (let i = 1; i < loopPts.length; i += 1) {
    const a = loopPts[i - 1];
    const b = loopPts[i];
    if (!a || !b) continue;
    const dH = b.field_value_mT - a.field_value_mT;
    if (Math.abs(dH) <= 1e-12) continue;

    // Zero crossing of M_parallel -> H_c classified strictly by sweep branch direction (NOT sign of H!)
    // so strongly exchange-biased loops with both H_c > 0 still resolve H_c↑ (ascending) and H_c↓ (descending).
    if ((a.m_parallel <= 0 && b.m_parallel > 0) || (a.m_parallel >= 0 && b.m_parallel < 0)) {
      const denom = b.m_parallel - a.m_parallel;
      if (Math.abs(denom) > 1e-12) {
        const frac = (0 - a.m_parallel) / denom;
        const hCross = a.field_value_mT + frac * dH;
        if (dH > 0 && hcPlus === null) hcPlus = hCross;
        if (dH < 0 && hcMinus === null) hcMinus = hCross;
      }
    }

    // Zero crossing of H -> M_r classified strictly by sweep branch direction (descending -> M_r+, ascending -> M_r-)
    if (
      (a.field_value_mT <= 0 && b.field_value_mT > 0) ||
      (a.field_value_mT >= 0 && b.field_value_mT < 0)
    ) {
      const frac = (0 - a.field_value_mT) / dH;
      const mCross = a.m_parallel + frac * (b.m_parallel - a.m_parallel);
      if (dH < 0 && mrPlus === null) mrPlus = mCross;
      if (dH > 0 && mrMinus === null) mrMinus = mCross;
    }
  }

  return {
    hcPlus,
    hcMinus,
    mrPlus,
    mrMinus,
    hSat,
    maxAbsM,
    isSaturated,
  };
}

export interface ExtendedHysteresisPhysicsSummary {
  /** Squareness ratio S = <|M_r|> / M_s in [0, 1] (null if loop is unsaturated). */
  readonly squareness: number | null;
  /** Exchange bias field H_eb = (H_c↑ + H_c↓) / 2 in mT. */
  readonly exchangeBiasMt: number | null;
  /** Intrinsic coercivity H_c = (H_c↑ - H_c↓) / 2 in mT. */
  readonly intrinsicCoercivityMt: number | null;
  /** Closed-cycle normalized loop integral |∮ (mu_0 H) d(M/Ms)| in mT (null for open trajectories!). */
  readonly loopAreaMt: number | null;
  /** Volumetric energy loss density |∮ (mu_0 H) dM| in J/m³ (only when loop is closed AND M_s is supplied). */
  readonly energyLossJPerM3: number | null;
  /** True when the major loop forms a genuinely closed hysteresis cycle. */
  readonly isClosedLoop: boolean;
  /** Peak secant differential susceptibility max |Δm / Δ(mu_0 H)| in T^-1. */
  readonly maxDiffSusceptibilityPerT: number | null;
}

/**
 * Computes extended physical hysteresis observables: squareness S = M_r / M_s (only on saturated loops),
 * exchange bias H_eb = (H_c↑ + H_c↓)/2, intrinsic coercivity H_c = (H_c↑ - H_c↓)/2,
 * closed-cycle loop integral |∮ (μ₀H) d(M/M_s)| (and energy loss in J/m³ when M_s is provided),
 * and peak secant differential susceptibility max |Δm/Δ(μ₀H)|.
 */
export function computeExtendedHysteresisPhysics(
  metrics: HysteresisMetricsSchema | null,
  points: readonly HysteresisPointSchema[],
  options?: { readonly msApm?: number },
): ExtendedHysteresisPhysicsSummary {
  const est = estimateFallbackCoercivityAndRemanence(points);
  const hcPlus = metrics?.H_c_plus ?? est.hcPlus;
  const hcMinus = metrics?.H_c_minus ?? est.hcMinus;
  const mrPlus = metrics?.M_r_plus ?? est.mrPlus;
  const mrMinus = metrics?.M_r_minus ?? est.mrMinus;

  const exchangeBiasMt =
    hcPlus != null && hcMinus != null ? 0.5 * (hcPlus + hcMinus) : null;
  const intrinsicCoercivityMt =
    hcPlus != null && hcMinus != null ? 0.5 * (hcPlus - hcMinus) : null;

  const mrSamples = [mrPlus, mrMinus].filter(
    (v): v is number => typeof v === "number" && Number.isFinite(v),
  );
  const avgAbsMr =
    mrSamples.length > 0
      ? mrSamples.reduce((acc, v) => acc + Math.abs(v), 0) / mrSamples.length
      : null;

  // m_parallel is already normalized M/Ms: NEVER divide |M_r| by observed max|m| < 1 on an unsaturated curve.
  const saturatedConfirmed = est.isSaturated || metrics?.saturation_status === "saturated";
  const squareness =
    avgAbsMr != null && saturatedConfirmed ? Math.min(1, avgAbsMr) : null;

  const loopPts = extractMajorLoopPoints(points);
  const closedLoop = isClosedMajorLoop(loopPts, metrics);

  // Trapezoidal loop integral |∮ (mu_0 H) d(M/Ms)| in mT + peak secant susceptibility |Δm/Δ(mu_0 H)|
  let signedAreaMt = 0;
  let maxChiPerT = 0;
  for (let i = 1; i < loopPts.length; i += 1) {
    const a = loopPts[i - 1]!;
    const b = loopPts[i]!;
    const dM = b.m_parallel - a.m_parallel;
    const dHMt = b.field_value_mT - a.field_value_mT;
    signedAreaMt += 0.5 * (a.field_value_mT + b.field_value_mT) * dM;
    if (Math.abs(dHMt) > 1e-6) {
      const chiPerT = Math.abs(dM / (dHMt * 1e-3));
      if (Number.isFinite(chiPerT) && chiPerT > maxChiPerT) {
        maxChiPerT = chiPerT;
      }
    }
  }

  const loopAreaMt = !closedLoop
    ? null
    : typeof metrics?.loop_area === "number" && Number.isFinite(metrics.loop_area)
      ? Math.abs(metrics.loop_area)
      : Math.abs(signedAreaMt);

  const msApm = options?.msApm;
  const energyLossJPerM3 =
    loopAreaMt != null && typeof msApm === "number" && Number.isFinite(msApm) && msApm > 0
      ? loopAreaMt * 1e-3 * msApm
      : null;

  return {
    squareness,
    exchangeBiasMt,
    intrinsicCoercivityMt,
    loopAreaMt,
    energyLossJPerM3,
    isClosedLoop: closedLoop,
    maxDiffSusceptibilityPerT: maxChiPerT > 0 ? maxChiPerT : null,
  };
}

export function computeLoopMetricsSummary(
  metrics: HysteresisMetricsSchema | null,
  points: readonly HysteresisPointSchema[],
  unit: HysteresisFieldUnit,
): readonly HysteresisMetricCardItem[] {
  const est = estimateFallbackCoercivityAndRemanence(points);
  const hcPlus = metrics?.H_c_plus ?? est.hcPlus;
  const hcMinus = metrics?.H_c_minus ?? est.hcMinus;
  const mrPlus = metrics?.M_r_plus ?? est.mrPlus;
  const mrMinus = metrics?.M_r_minus ?? est.mrMinus;
  // Physical saturation field H_sat must come from a verified plateau, NOT from saturation_preparation_field_mT
  const hSat = est.hSat;

  return [
    {
      id: "hc-plus",
      symbol: "H",
      subscript: "c",
      superscript: "↑",
      label: "Ascending coercivity",
      formattedValue: formatFieldWithUnit(hcPlus, unit, 2),
      estimated: metrics?.H_c_plus == null && est.hcPlus != null,
    },
    {
      id: "hc-minus",
      symbol: "H",
      subscript: "c",
      superscript: "↓",
      label: "Descending coercivity",
      formattedValue: formatFieldWithUnit(hcMinus, unit, 2),
      estimated: metrics?.H_c_minus == null && est.hcMinus != null,
    },
    {
      id: "mr-plus",
      symbol: "M",
      subscript: "r",
      superscript: "↓",
      label: "Descending remanence",
      formattedValue: formatMomentValue(mrPlus, 3),
      estimated: metrics?.M_r_plus == null && est.mrPlus != null,
    },
    {
      id: "mr-minus",
      symbol: "M",
      subscript: "r",
      superscript: "↑",
      label: "Ascending remanence",
      formattedValue: formatMomentValue(mrMinus, 3),
      estimated: metrics?.M_r_minus == null && est.mrMinus != null,
    },
    {
      id: "hsat",
      symbol: "H",
      subscript: "sat",
      label: "Saturation field (99% plateau)",
      formattedValue: formatFieldWithUnit(hSat, unit, 1),
      estimated: est.hSat != null,
    },
  ];
}

export function buildCompareMetricsDeltas(
  activeMetrics: HysteresisMetricsSchema | null,
  activePoints: readonly HysteresisPointSchema[],
  overlays: readonly HysteresisOverlayRun[],
  hiddenCompareIds: readonly string[],
  unit: HysteresisFieldUnit,
): readonly HysteresisCompareDeltaRow[] {
  const hiddenSet = new Set(hiddenCompareIds);
  const activeEst = estimateFallbackCoercivityAndRemanence(activePoints);
  const baseHc = activeMetrics?.H_c_plus ?? activeEst.hcPlus;
  const baseMr = activeMetrics?.M_r_plus ?? activeEst.mrPlus;

  return overlays.map((overlay) => {
    const est = estimateFallbackCoercivityAndRemanence(overlay.points);
    const hc = overlay.metrics?.H_c_plus ?? est.hcPlus;
    const mr = overlay.metrics?.M_r_plus ?? est.mrPlus;
    const hcDelta =
      hc != null && baseHc != null ? convertFieldFromMt(hc - baseHc, unit) : null;
    const mrDelta = mr != null && baseMr != null ? mr - baseMr : null;

    return {
      sourceId: overlay.source.id,
      label: overlay.label,
      pointCount: overlay.points.length,
      hcPlusDisplay: formatFieldWithUnit(hc, unit, 2),
      hcDeltaDisplay:
        hcDelta != null
          ? `${hcDelta >= 0 ? "+" : ""}${formatSignedNumber(hcDelta, 2)}${THIN_SPACE}${unit}`
          : "—",
      mrPlusDisplay: formatMomentValue(mr, 3),
      mrDeltaDisplay:
        mrDelta != null
          ? `${mrDelta >= 0 ? "+" : ""}${formatSignedNumber(mrDelta, 3)}`
          : "—",
      visible: !hiddenSet.has(overlay.source.id),
      error: overlay.error ?? null,
    };
  });
}

export interface HysteresisCsvExportMetadata {
  readonly runId?: string;
  readonly stageId?: string;
  readonly revision?: number | null;
  readonly yAxisKey?: string;
  readonly metrics?: HysteresisMetricsSchema | null;
}

export function exportHysteresisPointsCsv(
  points: readonly HysteresisPointSchema[],
  unit: HysteresisFieldUnit,
  meta?: HysteresisCsvExportMetadata,
): string {
  const metaLines: string[] = [];
  if (meta) {
    metaLines.push(
      `# fullmag_hysteresis_csv field_unit=${unit} magnetization_normalization=unit_normalized_m_over_Ms`,
    );
    if (meta.runId || meta.stageId || meta.revision != null) {
      metaLines.push(
        `# run_id=${meta.runId ?? ""} stage_id=${meta.stageId ?? ""} revision=${meta.revision ?? ""} y_axis=${meta.yAxisKey ?? "m_parallel"}`,
      );
    }
    if (meta.metrics) {
      const m = meta.metrics;
      metaLines.push(
        `# metrics_mT H_c_plus=${m.H_c_plus ?? ""} H_c_minus=${m.H_c_minus ?? ""} M_r_plus=${m.M_r_plus ?? ""} M_r_minus=${m.M_r_minus ?? ""} loop_area=${m.loop_area ?? ""}`,
      );
    }
  }
  const header = [
    "point_id",
    unit === "mT" ? "H_mT" : "H_kA_per_m",
    "m_parallel",
    "m_oop",
    "m_ip",
    "m_avg_x",
    "m_avg_y",
    "m_avg_z",
    "branch_id",
    "snapshot_id",
  ].join(",");

  const rows = points.map((pt) =>
    [
      pt.point_id,
      convertFieldFromMt(pt.field_value_mT, unit).toFixed(6),
      pt.m_parallel.toFixed(6),
      pt.m_oop.toFixed(6),
      pt.m_ip.toFixed(6),
      (pt.m_avg[0] ?? 0).toFixed(6),
      (pt.m_avg[1] ?? 0).toFixed(6),
      (pt.m_avg[2] ?? 0).toFixed(6),
      pt.branch_id ?? "",
      pt.snapshot_id ?? "",
    ].join(","),
  );

  return [...metaLines, header, ...rows].join("\n");
}

export function generateHysteresisPythonScript(
  target: HysteresisStageTarget | null,
  unit: HysteresisFieldUnit,
  viewMode: HysteresisViewMode,
): string {
  const folder = target?.folderPath ?? target?.runId ?? "/path/to/run";
  const stageId = target?.stageId ?? "hysteresis";
  const scaleFactor = unit === "kA/m" ? `1.0 / (0.4 * np.pi)` : "1.0";
  return [
    "import json",
    "import pathlib",
    "import numpy as np",
    "import matplotlib.pyplot as plt",
    "",
    `RUN_DIR = pathlib.Path(${JSON.stringify(folder)})`,
    `STAGE_ID = ${JSON.stringify(stageId)}`,
    `VIEW_MODE = ${JSON.stringify(viewMode)}`,
    `UNIT = ${JSON.stringify(unit)}`,
    "",
    'points_file = next(RUN_DIR.rglob("*hysteresis*points*.json"))',
    "payload = json.loads(points_file.read_text())",
    'pts = payload["points"] if isinstance(payload, dict) else payload',
    `H = np.array([p["field_value_mT"] for p in pts], dtype=float) * (${scaleFactor})`,
    'M = np.array([p["m_parallel"] for p in pts], dtype=float)',
    "",
    "fig, ax = plt.subplots(figsize=(6, 4))",
    'ax.plot(H, M, marker="o", markersize=3, linewidth=1.6)',
    'ax.axhline(0.0, linestyle="--", linewidth=0.8)',
    'ax.axvline(0.0, linestyle="--", linewidth=0.8)',
    'ax.set_xlabel(f"Applied Field H [{UNIT}]")',
    'ax.set_ylabel("M / Ms")',
    'ax.set_title(f"Hysteresis Loop ({STAGE_ID}, {VIEW_MODE})")',
    "plt.tight_layout()",
    "plt.show()",
  ].join("\n");
}
