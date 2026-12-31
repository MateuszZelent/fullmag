"use client";

import { useCallback, useContext, useRef, useSyncExternalStore } from "react";

import { normalizeControlRoomApiBase } from "../api/apiRuntimeTarget";
import { KernelContext } from "../KernelContext";
import {
  derivedDatasetRegistry,
  type DerivedDatasetRegistry,
} from "./derivedDatasetRegistry";

import type {
  ActiveResultFieldRef,
  ActiveStudyAnalysisSource,
  AnalysisContextState,
  AnalysisFocus,
  AnalysisSource,
  AnalyzeModuleId,
  AnalyzeSpatialQuantityOption,
  AnalyzeSpatialVisualizationState,
  AnalyzeSplitMode,
  AnalyzeViewSurface,
  TextureSelectionState,
} from "./analysisContextTypes";
import type { TextureOverlaySpec } from "@/shared/domain/analysis/textureOverlay";

export const MAX_PINNED_COMPARE_SOURCES = 4;
export const ANALYZE_NODE_INSPECTOR_TOOL_ID = "__analyze-node-inspector__";
export const ANALYZE_SPATIAL_INSPECTOR_TOOL_ID = "__analyze-spatial-visualization__";
export const DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE =
  "No simulated spatial eigenmode for this point — showing analytic model";

export const DEFAULT_ANALYZE_SPATIAL_VISUALIZATION: AnalyzeSpatialVisualizationState = {
  selectedQuantityId: null,
  component: "z",
  colormap: "rdbu",
  rangeMode: "auto",
  rangeMin: null,
  rangeMax: null,
  rasterOpacity: 1,
  showColor: true,
  showArrows: true,
  showContours: false,
  showStreamlines: false,
  showMesh: false,
  vectorBudget: 400,
  vectorScale: 1,
  vectorOpacity: 0.85,
  vectorThickness: 1.2,
  vectorLengthMode: "magnitude",
  vectorColorMode: "monochrome",
  vectorMonochromeColor: "rgb(205, 214, 244)",
  plane: "xy",
  sliceFraction: 0.5,
  planarQuality: "interactive",
  resolutionWidth: 64,
  resolutionHeight: 64,
  renderMode3D: "scientific",
  qualityProfile3D: "balanced",
  surfaceRenderStyle3D: "surface",
  clipEnabled: false,
  clipAxis: "z",
  clipPositionPercent: 100,
  clipFlipped: false,
  amplitudeAlpha3D: false,
  colorbarVisible: true,
  colorbarLayout: "docked-right",
  colorbarFloatingCorner: "bottom-right",
};

export const DEFAULT_ANALYSIS_CONTEXT_STATE: AnalysisContextState = {
  activeSource: null,
  pinnedCompareSources: [],
  activeModuleId: "analysis.runs",
  viewSurface: "charts",
  splitMode: "solo",
  activeDerivedDatasetId: null,
  parametricCubeDatasetId: null,
  activeResultFieldRef: null,
  secondaryResultFieldRef: null,
  focus: null,
  activeRightToolIdByModule: {},
  availableSpatialQuantities: [],
  spatialVisualization: { ...DEFAULT_ANALYZE_SPATIAL_VISUALIZATION },
  spatialOverlay: null,
  textureSelection: null,
  /** Spec 36 §6: never attach or auto-render analytical overlays without explicit user action. */
  analyticOverlayEnabled: false,
  analyticOnlyNotice: false,
  analyticOnlyNoticeMessage: null,
};

export interface SetActiveSourceOptions {
  readonly preserveDerived?: boolean;
  readonly preserveField?: boolean;
  readonly preserveFocus?: boolean;
}

export interface ApplyOpenTargetInput {
  readonly source: AnalysisSource;
  readonly moduleId: AnalyzeModuleId;
  readonly derivedDatasetId?: string | null;
  readonly parametricCubeDatasetId?: string | null;
  readonly focus?: AnalysisFocus | null;
  readonly viewSurface?: AnalyzeViewSurface;
  readonly splitMode?: AnalyzeSplitMode;
  readonly rightToolId?: string;
  readonly activeResultFieldRef?: ActiveResultFieldRef | null;
  readonly availableSpatialQuantities?: readonly AnalyzeSpatialQuantityOption[];
  readonly spatialOverlay?: TextureOverlaySpec | null;
  readonly textureSelection?: TextureSelectionState | null;
}

type AnalysisContextListener = () => void;

/**
 * Single canonical kernel state owner for Analyze Studio identities,
 * compare pins (capped at 4), active module, internal surface/split mode,
 * active spatial result field references, and Decision 2B analytic overlay flags.
 *
 * Heavy numeric buffers NEVER live here; they live in `DerivedPayloadCache`.
 */
export class AnalysisContextStore {
  private state: AnalysisContextState;
  private readonly initialState: AnalysisContextState;
  private readonly listeners = new Set<AnalysisContextListener>();
  private resetGeneration = 0;

  constructor(initialPatch?: Partial<AnalysisContextState>) {
    this.initialState = {
      ...DEFAULT_ANALYSIS_CONTEXT_STATE,
      ...initialPatch,
      pinnedCompareSources: initialPatch?.pinnedCompareSources
        ? initialPatch.pinnedCompareSources.slice(0, MAX_PINNED_COMPARE_SOURCES)
        : [],
      activeRightToolIdByModule: {
        ...(initialPatch?.activeRightToolIdByModule ?? {}),
      },
    };
    this.state = this.initialState;
  }

  get(): AnalysisContextState {
    return this.state;
  }

  getSnapshot(): AnalysisContextState {
    return this.state;
  }

  getResetGeneration(): number {
    return this.resetGeneration;
  }

  bumpResetGeneration(): void {
    this.resetGeneration += 1;
  }

  subscribe(listener: AnalysisContextListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  reset(): void {
    this.resetGeneration += 1;
    this.commit({
      ...this.initialState,
      pinnedCompareSources: [...this.initialState.pinnedCompareSources],
      activeRightToolIdByModule: { ...this.initialState.activeRightToolIdByModule },
    });
  }

  /**
   * Preserves an explicit non-live source (e.g. `saved-run`, `standalone-file`, `folder-batch`)
   * across live-session switches while bumping `resetGeneration` to invalidate in-flight
   * live-session opens and stripping any stale `active-study` compare pins or pruned datasets.
   */
  clearLiveSessionArtifacts(options?: {
    readonly retainedDatasetIds?: ReadonlySet<string>;
  }): void {
    this.resetGeneration += 1;
    const nextPinned = this.state.pinnedCompareSources.filter(
      (source) => source.kind !== "active-study",
    );
    const datasetPruned =
      this.state.activeDerivedDatasetId !== null &&
      options?.retainedDatasetIds !== undefined &&
      !options.retainedDatasetIds.has(this.state.activeDerivedDatasetId);
    if (
      nextPinned.length === this.state.pinnedCompareSources.length &&
      !datasetPruned
    ) {
      return;
    }
    this.commit({
      ...this.state,
      pinnedCompareSources: nextPinned,
      ...(datasetPruned ? { activeDerivedDatasetId: null, focus: null } : {}),
    });
  }

  /**
   * Atomically swaps the full store snapshot (used when switching between
   * independent Analyze session tabs or returning to a live simulation tab).
   */
  replaceState(nextState: AnalysisContextState): void {
    this.resetGeneration += 1;
    this.commit({
      ...DEFAULT_ANALYSIS_CONTEXT_STATE,
      ...nextState,
      pinnedCompareSources: nextState.pinnedCompareSources
        .slice(0, MAX_PINNED_COMPARE_SOURCES),
      activeRightToolIdByModule: {
        ...nextState.activeRightToolIdByModule,
      },
      availableSpatialQuantities: Array.isArray(nextState.availableSpatialQuantities)
        ? [...nextState.availableSpatialQuantities]
        : [],
      spatialVisualization: {
        ...DEFAULT_ANALYZE_SPATIAL_VISUALIZATION,
        ...(nextState.spatialVisualization ?? {}),
      },
      focus: nextState.focus ? { ...nextState.focus } : null,
    });
  }

  setActiveSource(
    source: AnalysisSource | null,
    options: SetActiveSourceOptions = {},
  ): void {
    const previousId = this.state.activeSource?.id ?? null;
    const nextId = source?.id ?? null;
    const sourceChanged = previousId !== nextId;

    this.commit({
      ...this.state,
      activeSource: source,
      ...(sourceChanged && !options.preserveDerived
        ? { activeDerivedDatasetId: null, parametricCubeDatasetId: null }
        : {}),
      ...(sourceChanged && !options.preserveField
        ? {
            activeResultFieldRef: null,
            secondaryResultFieldRef: null,
            availableSpatialQuantities: [],
            spatialOverlay: null,
            textureSelection: null,
            spatialVisualization: {
              ...this.state.spatialVisualization,
              selectedQuantityId: null,
            },
            analyticOnlyNotice: false,
            analyticOnlyNoticeMessage: null,
          }
        : {}),
      ...(sourceChanged && !options.preserveFocus ? { focus: null } : {}),
    });
  }

  /**
   * Pins a comparison source (deduplicated by `source.id`, capped at `MAX_PINNED_COMPARE_SOURCES = 4`).
   * Returns `true` if pinned/updated, or `false` if already at the 4-source cap.
   */
  pinCompareSource(source: AnalysisSource): boolean {
    const existingIndex = this.state.pinnedCompareSources.findIndex(
      (item) => item.id === source.id,
    );
    if (existingIndex >= 0) {
      const next = [...this.state.pinnedCompareSources];
      next[existingIndex] = source;
      this.commit({ ...this.state, pinnedCompareSources: next });
      return true;
    }
    if (this.state.pinnedCompareSources.length >= MAX_PINNED_COMPARE_SOURCES) {
      return false;
    }
    this.commit({
      ...this.state,
      pinnedCompareSources: [...this.state.pinnedCompareSources, source],
    });
    return true;
  }

  unpinCompareSource(sourceId: string): void {
    const next = this.state.pinnedCompareSources.filter((item) => item.id !== sourceId);
    if (next.length === this.state.pinnedCompareSources.length) return;
    this.commit({ ...this.state, pinnedCompareSources: next });
  }

  clearPinnedCompareSources(): void {
    if (this.state.pinnedCompareSources.length === 0) return;
    this.commit({ ...this.state, pinnedCompareSources: [] });
  }

  setActiveModuleId(moduleId: AnalyzeModuleId): void {
    if (this.state.activeModuleId === moduleId) return;
    this.commit({ ...this.state, activeModuleId: moduleId });
  }

  setViewSurface(viewSurface: AnalyzeViewSurface): void {
    if (this.state.viewSurface === viewSurface) return;
    this.commit({ ...this.state, viewSurface });
  }

  setSplitMode(splitMode: AnalyzeSplitMode): void {
    if (this.state.splitMode === splitMode) return;
    this.commit({ ...this.state, splitMode });
  }

  setActiveDerivedDatasetId(activeDerivedDatasetId: string | null): void {
    if (this.state.activeDerivedDatasetId === activeDerivedDatasetId) return;
    this.commit({ ...this.state, activeDerivedDatasetId });
  }

  setParametricCubeDatasetId(parametricCubeDatasetId: string | null): void {
    const normalized = parametricCubeDatasetId?.trim() || null;
    if ((this.state.parametricCubeDatasetId ?? null) === normalized) return;
    this.commit({ ...this.state, parametricCubeDatasetId: normalized });
  }

  setActiveResultFieldRef(activeResultFieldRef: ActiveResultFieldRef | null): void {
    this.commit({
      ...this.state,
      activeResultFieldRef,
      ...(activeResultFieldRef !== null
        ? { analyticOnlyNotice: false, analyticOnlyNoticeMessage: null }
        : {}),
    });
  }

  setSecondaryResultFieldRef(secondaryResultFieldRef: ActiveResultFieldRef | null): void {
    this.commit({ ...this.state, secondaryResultFieldRef });
  }

  setSpatialOverlay(spatialOverlay: TextureOverlaySpec | null): void {
    if (this.state.spatialOverlay === spatialOverlay) return;
    this.commit({ ...this.state, spatialOverlay });
  }

  setTextureSelection(textureSelection: TextureSelectionState | null): void {
    if (this.state.textureSelection === textureSelection) return;
    this.commit({ ...this.state, textureSelection });
  }

  patchTextureSelection(patch: Partial<TextureSelectionState>): void {
    if (!this.state.textureSelection) return;
    this.commit({
      ...this.state,
      textureSelection: {
        ...this.state.textureSelection,
        ...patch,
      },
    });
  }

  setComparisonFieldRefs(
    primary: ActiveResultFieldRef | null,
    secondary: ActiveResultFieldRef | null,
    options: { readonly activateCompareAB?: boolean } = {},
  ): void {
    this.commit({
      ...this.state,
      activeResultFieldRef: primary,
      secondaryResultFieldRef: secondary,
      ...(primary !== null
        ? { analyticOnlyNotice: false, analyticOnlyNoticeMessage: null }
        : {}),
      ...(options.activateCompareAB ? { splitMode: "compare-ab" } : {}),
    });
  }

  setFocus(focus: AnalysisFocus | null): void {
    this.commit({ ...this.state, focus });
  }

  patchFocus(patch: Partial<AnalysisFocus>): void {
    this.commit({
      ...this.state,
      focus: { ...(this.state.focus ?? {}), ...patch },
    });
  }

  setActiveRightToolId(moduleId: AnalyzeModuleId, toolId: string): void {
    if (this.state.activeRightToolIdByModule[moduleId] === toolId) return;
    this.commit({
      ...this.state,
      activeRightToolIdByModule: {
        ...this.state.activeRightToolIdByModule,
        [moduleId]: toolId,
      },
    });
  }

  getActiveRightToolId(moduleId: AnalyzeModuleId): string | null {
    return this.state.activeRightToolIdByModule[moduleId] ?? null;
  }

  setAvailableSpatialQuantities(
    quantities: readonly AnalyzeSpatialQuantityOption[],
  ): void {
    const currentSelected = this.state.spatialVisualization.selectedQuantityId;
    const stillPresent =
      currentSelected !== null && quantities.some((q) => q.id === currentSelected);
    const nextSelected = stillPresent
      ? currentSelected
      : (quantities[0]?.id ?? null);
    const nextMeta = quantities.find((q) => q.id === nextSelected);
    const scalarSwitchPatch: Partial<AnalyzeSpatialVisualizationState> =
      nextMeta && !nextMeta.vector
        ? {
            component: "magnitude",
            showArrows: false,
            ...(this.state.spatialVisualization.colormap === "hsl_direction"
              ? { colormap: "viridis" }
              : {}),
          }
        : {};

    this.commit({
      ...this.state,
      availableSpatialQuantities: [...quantities],
      spatialVisualization: {
        ...this.state.spatialVisualization,
        selectedQuantityId: nextSelected,
        ...scalarSwitchPatch,
      },
    });
  }

  patchSpatialVisualization(
    patch: Partial<AnalyzeSpatialVisualizationState>,
  ): void {
    const nextViz: AnalyzeSpatialVisualizationState = {
      ...this.state.spatialVisualization,
      ...patch,
    };
    const nextRef = this.state.activeResultFieldRef
      ? {
          ...this.state.activeResultFieldRef,
          ...(patch.plane !== undefined ? { plane: patch.plane } : {}),
          ...(patch.sliceFraction !== undefined ? { sliceFraction: patch.sliceFraction } : {}),
          ...(patch.showArrows !== undefined ? { showArrows: patch.showArrows } : {}),
          ...(patch.showContours !== undefined ? { showNodes: patch.showContours } : {}),
          ...(patch.selectedQuantityId ? { quantityId: patch.selectedQuantityId } : {}),
        }
      : null;

    this.commit({
      ...this.state,
      spatialVisualization: nextViz,
      ...(nextRef !== null ? { activeResultFieldRef: nextRef } : {}),
    });
  }

  resetSpatialVisualization(): void {
    this.commit({
      ...this.state,
      spatialVisualization: {
        ...DEFAULT_ANALYZE_SPATIAL_VISUALIZATION,
        selectedQuantityId: this.state.availableSpatialQuantities[0]?.id ?? null,
      },
    });
  }

  setAnalyticOverlayEnabled(analyticOverlayEnabled: boolean): void {
    if (this.state.analyticOverlayEnabled === analyticOverlayEnabled) return;
    this.commit({ ...this.state, analyticOverlayEnabled });
  }

  setAnalyticOnlyNotice(active: boolean, message?: string | null): void {
    const nextMessage = active
      ? (message ?? DEFAULT_ANALYTIC_ONLY_NOTICE_MESSAGE)
      : null;
    if (
      this.state.analyticOnlyNotice === active &&
      this.state.analyticOnlyNoticeMessage === nextMessage
    ) {
      return;
    }
    this.commit({
      ...this.state,
      analyticOnlyNotice: active,
      analyticOnlyNoticeMessage: nextMessage,
      ...(active ? { activeResultFieldRef: null } : {}),
    });
  }

  /** Atomic single-notification update used by `analyze.openForSource`. */
  applyOpenTarget(input: ApplyOpenTargetInput): void {
    const sourceChanged = this.state.activeSource?.id !== input.source.id;
    const nextRightTools =
      input.rightToolId !== undefined
        ? {
            ...this.state.activeRightToolIdByModule,
            [input.moduleId]: input.rightToolId,
          }
        : this.state.activeRightToolIdByModule;

    const nextActiveFieldRef =
      input.activeResultFieldRef !== undefined
        ? input.activeResultFieldRef
        : sourceChanged
          ? null
          : this.state.activeResultFieldRef;
    const nextQuantities =
      input.availableSpatialQuantities !== undefined
        ? [...input.availableSpatialQuantities]
        : sourceChanged
          ? []
          : this.state.availableSpatialQuantities;
    const currentSelectedQty = this.state.spatialVisualization.selectedQuantityId;
    const nextSelectedQty =
      input.availableSpatialQuantities !== undefined
        ? currentSelectedQty !== null &&
          nextQuantities.some((q) => q.id === currentSelectedQty)
          ? currentSelectedQty
          : (nextQuantities[0]?.id ?? null)
        : sourceChanged
          ? null
          : currentSelectedQty;

    this.commit({
      ...this.state,
      activeSource: input.source,
      activeModuleId: input.moduleId,
      viewSurface: input.viewSurface ?? this.state.viewSurface,
      splitMode: input.splitMode ?? this.state.splitMode,
      activeDerivedDatasetId:
        input.derivedDatasetId !== undefined
          ? input.derivedDatasetId
          : sourceChanged
            ? null
            : this.state.activeDerivedDatasetId,
      parametricCubeDatasetId:
        input.parametricCubeDatasetId !== undefined
          ? input.parametricCubeDatasetId
          : sourceChanged
            ? null
            : (this.state.parametricCubeDatasetId ?? null),
      focus:
        input.focus !== undefined
          ? input.focus
          : sourceChanged
            ? null
            : this.state.focus,
      activeRightToolIdByModule: nextRightTools,
      activeResultFieldRef: nextActiveFieldRef,
      availableSpatialQuantities: nextQuantities,
      spatialVisualization: {
        ...this.state.spatialVisualization,
        selectedQuantityId: nextSelectedQty,
      },
      spatialOverlay:
        input.spatialOverlay !== undefined
          ? input.spatialOverlay
          : sourceChanged
            ? null
            : (this.state.spatialOverlay ?? null),
      textureSelection:
        input.textureSelection !== undefined
          ? input.textureSelection
          : sourceChanged
            ? null
            : (this.state.textureSelection ?? null),
      ...(sourceChanged || input.activeResultFieldRef !== undefined
        ? {
            secondaryResultFieldRef: null,
            analyticOnlyNotice: false,
            analyticOnlyNoticeMessage: null,
          }
        : {}),
    });
  }

  private commit(next: AnalysisContextState): void {
    this.state = next;
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export function createAnalysisContextStore(
  initialPatch?: Partial<AnalysisContextState>,
): AnalysisContextStore {
  return new AnalysisContextStore(initialPatch);
}

export const analysisContextStore = new AnalysisContextStore();

/**
 * Builds a collision-free `active-study` source ID scoped by optional backend `apiBaseUrl`,
 * `sessionId`, confirmed `sessionScopeKey` (generation/epoch), and `runId` so concurrent
 * sessions, same-ID session reopens (`A@1 -> A@2`), or remote backends with identical `runId`
 * (or `"current"`) never collide in `AnalysisContextStore`, derived registries, or recipes.
 */
export function buildActiveStudySourceId(options: {
  readonly apiBaseUrl?: string | null;
  readonly sessionId?: string | null;
  readonly sessionScopeKey?: string | null;
  readonly runId?: string | null;
}): string {
  const runId = options.runId?.trim() || "current";
  const sessionId = options.sessionId?.trim() || "current";
  const normalizedBase = options.apiBaseUrl
    ? (normalizeControlRoomApiBase(options.apiBaseUrl) ?? options.apiBaseUrl.trim())
    : null;
  const normalizedScope = options.sessionScopeKey?.trim() || null;
  const parts = [
    "active-study",
    ...(normalizedBase ? [encodeURIComponent(normalizedBase)] : []),
    encodeURIComponent(sessionId),
    ...(normalizedScope ? [`scope=${encodeURIComponent(normalizedScope)}`] : []),
    encodeURIComponent(runId),
  ];
  return parts.join(":");
}

export interface ActiveStudySourceIdentity {
  readonly apiBaseUrl: string | null;
  readonly sessionId: string | null;
  readonly sessionScopeKey: string | null;
}

/**
 * Extracts normalized `(apiBaseUrl, sessionId, sessionScopeKey)` embedded in an
 * `active-study` source built by `buildActiveStudySourceId`.
 */
export function extractActiveStudySourceIdentity(
  source: Pick<ActiveStudyAnalysisSource, "id" | "sessionId">,
): ActiveStudySourceIdentity {
  const segments = source.id.split(":");
  let sessionScopeKey: string | null = null;
  const nonScopeSegments: string[] = [];
  for (const segment of segments) {
    if (segment.startsWith("scope=")) {
      const encoded = segment.slice("scope=".length);
      try {
        const decoded = decodeURIComponent(encoded).trim();
        if (decoded.length > 0) {
          sessionScopeKey = decoded;
        }
      } catch {
        const raw = encoded.trim();
        if (raw.length > 0) {
          sessionScopeKey = raw;
        }
      }
    } else {
      nonScopeSegments.push(segment);
    }
  }

  let apiBaseUrl: string | null = null;
  if (nonScopeSegments[0] === "active-study" && nonScopeSegments.length >= 4) {
    try {
      const decoded = decodeURIComponent(nonScopeSegments[1] ?? "").trim();
      if (decoded.length > 0) {
        apiBaseUrl = normalizeControlRoomApiBase(decoded) ?? decoded;
      }
    } catch {
      // Ignore malformed base segment.
    }
  }

  const sessionId = source.sessionId?.trim() || null;
  return { apiBaseUrl, sessionId, sessionScopeKey };
}

/**
 * Returns true when `source` is an explicit disk/project source (`saved-run`,
 * `standalone-file`, or `folder-batch`) that is independent of ephemeral live-session
 * state and belongs to `backendBaseUrl` (when `apiBaseUrl` is stamped).
 *
 * Live-workspace runs stamped with a `sessionId` (and no explicit host `folderPath`
 * or `workspaceItemId`) remain bound to their live session so switching between open
 * session tabs never bleeds one model's run into another session tab.
 */
export function isExplicitNonLiveSourceForBackend(
  source: AnalysisSource | null,
  backendBaseUrl?: string | null,
): boolean {
  if (!source) return false;
  if (source.kind === "standalone-file" || source.kind === "folder-batch") {
    return true;
  }
  if (source.kind === "saved-run") {
    const hasExplicitExternalPath = Boolean(
      source.folderPath?.trim() || source.workspaceItemId?.trim(),
    );
    if (!hasExplicitExternalPath && source.sessionId?.trim()) {
      return false;
    }
    const sourceBase = source.apiBaseUrl
      ? (normalizeControlRoomApiBase(source.apiBaseUrl) ?? source.apiBaseUrl.trim())
      : null;
    const normalizedBackend = backendBaseUrl
      ? (normalizeControlRoomApiBase(backendBaseUrl) ?? backendBaseUrl.trim())
      : null;
    if (sourceBase && normalizedBackend && sourceBase !== normalizedBackend) {
      return false;
    }
    return Boolean(
      source.runId?.trim() ||
        source.folderPath?.trim() ||
        source.workspaceItemId?.trim(),
    );
  }
  return false;
}

/**
 * Returns true when `source` is a live-session-bound `saved-run` (produced by a live
 * workspace session without an explicit external host folder/workspace item) whose
 * `sessionId` disagrees with the active live session.
 */
export function isStaleSessionBoundSavedRunSource(
  source: AnalysisSource | null,
  liveScope: {
    readonly apiBaseUrl?: string | null;
    readonly sessionId?: string | null;
    readonly confirmedNoSession?: boolean;
  },
): boolean {
  if (!source || source.kind !== "saved-run") {
    return false;
  }
  if (source.folderPath?.trim() || source.workspaceItemId?.trim()) {
    return false;
  }
  const sourceSessionId = source.sessionId?.trim() || null;
  if (!sourceSessionId || sourceSessionId === "current") {
    return false;
  }
  const sourceBase = source.apiBaseUrl
    ? (normalizeControlRoomApiBase(source.apiBaseUrl) ?? source.apiBaseUrl.trim())
    : null;
  const normalizedLiveBase = liveScope.apiBaseUrl
    ? (normalizeControlRoomApiBase(liveScope.apiBaseUrl) ?? liveScope.apiBaseUrl.trim())
    : null;
  if (sourceBase && normalizedLiveBase && sourceBase !== normalizedLiveBase) {
    return false;
  }
  if (liveScope.confirmedNoSession) {
    return true;
  }
  const normalizedLiveSessionId = liveScope.sessionId?.trim() || null;
  return Boolean(
    normalizedLiveSessionId &&
      normalizedLiveSessionId !== "current" &&
      sourceSessionId !== normalizedLiveSessionId,
  );
}

/**
 * Returns true when `source` is an `active-study` source belonging to the same backend
 * whose embedded scope or session identity disagrees with the confirmed live session scope.
 */
export function isStaleActiveStudySource(
  source: AnalysisSource | null,
  liveScope: {
    readonly apiBaseUrl?: string | null;
    readonly sessionId?: string | null;
    readonly sessionScopeKey?: string | null;
    readonly confirmedNoSession?: boolean;
    readonly requireExplicitScope?: boolean;
  },
): boolean {
  if (!source || source.kind !== "active-study") {
    return false;
  }
  const embedded = extractActiveStudySourceIdentity(source);
  const normalizedLiveBase = liveScope.apiBaseUrl
    ? (normalizeControlRoomApiBase(liveScope.apiBaseUrl) ?? liveScope.apiBaseUrl.trim())
    : null;
  if (embedded.apiBaseUrl && normalizedLiveBase && embedded.apiBaseUrl !== normalizedLiveBase) {
    return false;
  }
  if (liveScope.confirmedNoSession) {
    return true;
  }
  const normalizedLiveScope = liveScope.sessionScopeKey?.trim() || null;
  if (normalizedLiveScope) {
    if (embedded.sessionScopeKey) {
      return embedded.sessionScopeKey !== normalizedLiveScope;
    }
    if (liveScope.requireExplicitScope) {
      return true;
    }
  }
  const normalizedLiveSessionId = liveScope.sessionId?.trim() || null;
  if (
    normalizedLiveSessionId &&
    embedded.sessionId &&
    embedded.sessionId !== "current" &&
    embedded.sessionId !== normalizedLiveSessionId
  ) {
    return true;
  }
  return false;
}

export interface UseAnalysisContextSelectorOptions<T> {
  readonly store?: AnalysisContextStore;
  readonly isEqual?: (previous: T, next: T) => boolean;
}

/**
 * Resolves the active `AnalysisContextStore` for the nearest `KernelProvider` (falling back
 * to the module default only outside a `KernelProvider` or when an explicit override is passed).
 */
export function useAnalysisContextStore(
  explicitStore?: AnalysisContextStore,
): AnalysisContextStore {
  const kernel = useContext(KernelContext);
  return explicitStore ?? kernel?.analysisContext ?? analysisContextStore;
}

/**
 * Resolves the active `DerivedDatasetRegistry` for the nearest `KernelProvider` (falling
 * back to the module default only outside a `KernelProvider` or when explicitly overridden).
 */
export function useDerivedDatasetRegistry(
  explicitRegistry?: DerivedDatasetRegistry,
): DerivedDatasetRegistry {
  const kernel = useContext(KernelContext);
  return explicitRegistry ?? kernel?.derivedDatasets ?? derivedDatasetRegistry;
}

/**
 * SSR-safe `useSyncExternalStore` selector hook for `AnalysisContextStore`.
 */
export function useAnalysisContextSelector<T>(
  selector: (state: AnalysisContextState) => T,
  options: UseAnalysisContextSelectorOptions<T> = {},
): T {
  const store = useAnalysisContextStore(options.store);
  const isEqual = options.isEqual ?? Object.is;
  const selectedRef = useRef<{ selected: T } | null>(null);

  const subscribe = useCallback(
    (onStoreChange: () => void) => store.subscribe(onStoreChange),
    [store],
  );

  const getSelectedSnapshot = useCallback(() => {
    const selected = selector(store.get());
    const previous = selectedRef.current;
    if (previous && isEqual(previous.selected, selected)) {
      return previous.selected;
    }
    selectedRef.current = { selected };
    return selected;
  }, [isEqual, selector, store]);

  return useSyncExternalStore(
    subscribe,
    getSelectedSnapshot,
    getSelectedSnapshot,
  );
}
