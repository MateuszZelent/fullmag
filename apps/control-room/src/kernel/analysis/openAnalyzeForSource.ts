import type {
  CommandContext,
  CommandContribution,
  CommandResult,
} from "@/kernel/commands/commandTypes";
import type { LayoutController } from "@/kernel/layout/LayoutController";

import type { ControlRoomApiTargetLike } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  analysisContextStore,
  buildActiveStudySourceId,
  extractActiveStudySourceIdentity,
  type AnalysisContextStore,
} from "./analysisContextStore";
import type {
  AnalysisSource,
  AnalysisSourceCapabilities,
  AnalyzeModuleId,
  AnalyzeSplitMode,
  AnalyzeViewSurface,
  OpenAnalyzeForSourceInput,
} from "./analysisContextTypes";
import {
  getAnalysisSourceAdapterRegistryForApi,
  type AnalysisSourceAdapterRegistry,
} from "./analysisSourceAdapters";
import type { DerivedDatasetRegistry } from "./derivedDatasetRegistry";

export const OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID = "analyze.openForSource";
export const ANALYZE_VIEWPORT_MODULE_ID = "analysis-plots";

export interface StageAnalyzeTarget {
  readonly moduleId: AnalyzeModuleId;
  readonly rightToolId?: string;
  readonly viewSurface?: AnalyzeViewSurface;
  readonly splitMode?: AnalyzeSplitMode;
}

function readLowerString(
  config: Readonly<Record<string, unknown>> | null | undefined,
  keys: readonly string[],
): string {
  if (!config) return "";
  for (const key of keys) {
    const val = config[key];
    if (typeof val === "string" && val.trim().length > 0) {
      return val.trim().toLowerCase();
    }
  }
  return "";
}

function hasMultiKConfig(
  config: Readonly<Record<string, unknown>> | null | undefined,
): boolean {
  if (!config) return false;
  if (config.finite_k === true) return true;
  const kSampling = config.k_sampling;
  if (kSampling && typeof kSampling === "object") {
    const kind = readLowerString(kSampling as Record<string, unknown>, [
      "kind",
      "mode",
      "type",
    ]);
    if (
      kind.includes("path") ||
      kind.includes("grid") ||
      kind.includes("dispersion") ||
      kind.includes("finite_k")
    ) {
      return true;
    }
  }
  return false;
}

/**
 * Canonical 1:1 mapping from Study stage kind & config to the target Mauve
 * Analyze Studio module (Spec §4.2).
 */
export function resolveStageAnalyzeTarget(
  stageKind: string,
  stageConfig?: Readonly<Record<string, unknown>> | null,
): StageAnalyzeTarget {
  const normalizedKind = stageKind.trim().toLowerCase();
  const modeHint = readLowerString(stageConfig, [
    "calculation_mode",
    "response_kind",
    "k_mode",
    "mode",
    "sweep_kind",
    "sweep",
    "product_kind",
  ]);

  switch (normalizedKind) {
    case "eigenmodes":
    case "eigen":
    case "modal_eigen": {
      if (
        modeHint === "dispersion_modal" ||
        modeHint.includes("dispersion") ||
        hasMultiKConfig(stageConfig)
      ) {
        return { moduleId: "analysis.dispersion" };
      }
      if (
        modeHint === "field-sweep" ||
        modeHint === "field_sweep" ||
        modeHint === "field"
      ) {
        return { moduleId: "analysis.resonance" };
      }
      return { moduleId: "analysis.eigensolve" };
    }

    case "frequency_response":
    case "driven_response": {
      if (
        modeHint === "response_map" ||
        modeHint.includes("dispersion") ||
        hasMultiKConfig(stageConfig)
      ) {
        return { moduleId: "analysis.dispersion" };
      }
      return { moduleId: "analysis.resonance" };
    }

    case "fft_response":
    case "dynamic_structure_factor": {
      if (
        modeHint === "finite_k" ||
        modeHint.includes("dispersion") ||
        modeHint.includes("dsf") ||
        hasMultiKConfig(stageConfig)
      ) {
        return { moduleId: "analysis.dispersion" };
      }
      return { moduleId: "analysis.resonance" };
    }

    case "hysteresis":
    case "hysteresis_loop":
    case "hysteresis_family":
      return { moduleId: "analysis.hysteresis" };

    case "run":
    case "relax":
    case "autosave":
    case "table_autosave":
    case "time_domain":
      return { moduleId: "analysis.postprocess" };

    case "antenna_field_solve":
    case "antenna":
      return { moduleId: "analysis.resonance", rightToolId: "antenna" };

    default:
      return { moduleId: "analysis.runs" };
  }
}

/**
 * Resolves the default Analyze module for a given `AnalysisSource` and its
 * inspected `AnalysisSourceCapabilities`, always falling back safely to
 * `"analysis.runs"`.
 */
export function resolveDefaultModuleForSource(
  source: AnalysisSource,
  capabilities?: AnalysisSourceCapabilities | null,
): AnalyzeModuleId {
  if (source.kind === "standalone-file") {
    return "analysis.postprocess";
  }

  const datasets = capabilities?.availableDatasets ?? [];
  const has = (kind: AnalysisSourceCapabilities["availableDatasets"][number]) =>
    datasets.includes(kind);

  if (source.kind === "folder-batch") {
    if (has("folder_sweep_map")) return "analysis.resonance";
    return "analysis.postprocess";
  }

  if (has("dispersion_2d_ifc") || has("dispersion_1d") || has("dsf_3d") || has("dsf_1d")) {
    return "analysis.dispersion";
  }
  if (has("fmr_field_map") || has("fmr_spectrum")) {
    return "analysis.resonance";
  }
  if (has("eigen_spectrum") || has("parametric_cube")) {
    return "analysis.eigensolve";
  }
  if (has("hysteresis_loop")) {
    return "analysis.hysteresis";
  }
  if (has("time_trajectory") || has("stft_spectrogram") || has("core_trajectory")) {
    return "analysis.postprocess";
  }

  return "analysis.runs";
}

export interface OpenAnalyzeForSourceLayoutLike {
  setActiveViewportMainModule(moduleId: string): void;
  setFocusedSlot?(slotId: Parameters<LayoutController["setFocusedSlot"]>[0]): void;
}

export interface OpenAnalyzeForSourceDeps {
  readonly api?: ControlRoomApiTargetLike;
  readonly analysisContext?: AnalysisContextStore;
  readonly derivedRegistry?: DerivedDatasetRegistry;
  readonly adapterRegistry?: AnalysisSourceAdapterRegistry;
  readonly layout?: OpenAnalyzeForSourceLayoutLike;
  /** Optional guard evaluated directly before applying the resolved open target. */
  readonly shouldApply?: () => boolean;
  readonly onOpened?: (result: {
    readonly source: AnalysisSource;
    readonly moduleId: AnalyzeModuleId;
  }) => void;
}

export interface OpenAnalyzeForSourceOutcome {
  readonly source: AnalysisSource;
  readonly moduleId: AnalyzeModuleId;
  /** True when the open was cancelled because owner/session/context changed before commit. */
  readonly cancelled?: boolean;
}

const openSequenceByStore = new WeakMap<AnalysisContextStore, number>();

function isValidAnalysisSource(value: unknown): value is AnalysisSource {
  if (!value || typeof value !== "object") return false;
  const rec = value as Record<string, unknown>;
  if (typeof rec.id !== "string" || rec.id.trim().length === 0) return false;
  return (
    rec.kind === "active-study" ||
    rec.kind === "saved-run" ||
    rec.kind === "folder-batch" ||
    rec.kind === "standalone-file"
  );
}

function parseOpenAnalyzeInput(input: unknown): OpenAnalyzeForSourceInput | null {
  if (!input || typeof input !== "object") return null;
  const candidate = input as Partial<OpenAnalyzeForSourceInput>;
  if (!isValidAnalysisSource(candidate.source)) return null;
  return candidate as OpenAnalyzeForSourceInput;
}

/**
 * Atomic kernel operation behind `analyze.openForSource`:
 * 1. Resolves target `moduleId` (explicit or inferred from `capabilities` with `"analysis.runs"` fallback)
 * 2. Updates `AnalysisContextStore` atomically (`source`, `moduleId`, `derivedDatasetId`, `focus`, `viewSurface`, `splitMode`, `rightToolId`)
 * 3. Switches `layout.activeViewportMainModuleId` to `"analysis-plots"` WITHOUT mutating
 *    `Model Builder` tree, `Selection` drafts, or Live `viewportCompanion` split state.
 */
function normalizeActiveStudySourceForApi(
  source: AnalysisSource,
  api?: ControlRoomApiTargetLike,
): AnalysisSource {
  if (!api || source.kind !== "active-study") {
    return source;
  }
  const rawSession = source.sessionId.trim();
  const apiSession = api.getActiveSessionId?.()?.trim() ?? "";
  const effectiveSessionId =
    rawSession.length > 0 && rawSession !== "current"
      ? rawSession
      : apiSession.length > 0
        ? apiSession
        : rawSession || "current";
  const scopedId = buildActiveStudySourceId({
    apiBaseUrl: api.getBaseUrl?.(),
    sessionId: effectiveSessionId,
    sessionScopeKey: api.getSessionScopeKey?.() ?? null,
    runId: source.runId,
  });
  if (source.id === scopedId && source.sessionId === effectiveSessionId) {
    return source;
  }
  return {
    ...source,
    id: scopedId,
    sessionId: effectiveSessionId,
  };
}

export async function openAnalyzeForSource(
  input: OpenAnalyzeForSourceInput,
  deps: OpenAnalyzeForSourceDeps = {},
): Promise<OpenAnalyzeForSourceOutcome> {
  const store = deps.analysisContext ?? analysisContextStore;
  const capturedResetGeneration = store.getResetGeneration();
  const capturedOpenSequence = (openSequenceByStore.get(store) ?? 0) + 1;
  openSequenceByStore.set(store, capturedOpenSequence);
  const capturedBaseUrl = deps.api?.getBaseUrl?.() ?? null;
  const capturedSessionId = deps.api?.getActiveSessionId?.() ?? null;
  const capturedSessionScopeKey = deps.api?.getSessionScopeKey?.() ?? null;
  const normalizedSource = normalizeActiveStudySourceForApi(input.source, deps.api);
  const embeddedActiveStudyScope =
    normalizedSource.kind === "active-study"
      ? extractActiveStudySourceIdentity(normalizedSource).sessionScopeKey
      : null;

  const isTargetStillCurrent = (): boolean => {
    if (store.getResetGeneration() !== capturedResetGeneration) return false;
    if (openSequenceByStore.get(store) !== capturedOpenSequence) return false;
    if (deps.api) {
      if ((deps.api.getBaseUrl?.() ?? null) !== capturedBaseUrl) return false;
      if ((deps.api.getActiveSessionId?.() ?? null) !== capturedSessionId) return false;
      const liveScopeKey = deps.api.getSessionScopeKey?.() ?? null;
      if (liveScopeKey !== capturedSessionScopeKey) return false;
      if (
        embeddedActiveStudyScope &&
        liveScopeKey &&
        embeddedActiveStudyScope !== liveScopeKey
      ) {
        return false;
      }
    }
    if (deps.shouldApply && !deps.shouldApply()) return false;
    return true;
  };

  const adapters =
    deps.adapterRegistry ??
    getAnalysisSourceAdapterRegistryForApi(deps.api, undefined, deps.derivedRegistry);

  let moduleId: AnalyzeModuleId;
  if (input.moduleId) {
    moduleId = input.moduleId;
  } else {
    let capabilities: AnalysisSourceCapabilities | null = null;
    try {
      capabilities = await adapters.inspectCapabilities(normalizedSource);
    } catch {
      capabilities = null;
    }
    moduleId = resolveDefaultModuleForSource(normalizedSource, capabilities);
  }

  if (!isTargetStillCurrent()) {
    return {
      source: normalizedSource,
      moduleId,
      cancelled: true,
    };
  }

  store.applyOpenTarget({
    source: normalizedSource,
    moduleId,
    ...(input.derivedDatasetId !== undefined
      ? { derivedDatasetId: input.derivedDatasetId }
      : {}),
    ...(input.parametricCubeDatasetId !== undefined
      ? { parametricCubeDatasetId: input.parametricCubeDatasetId }
      : {}),
    ...(input.focus !== undefined ? { focus: input.focus } : {}),
    ...(input.viewSurface !== undefined ? { viewSurface: input.viewSurface } : {}),
    ...(input.splitMode !== undefined ? { splitMode: input.splitMode } : {}),
    ...(input.rightToolId !== undefined ? { rightToolId: input.rightToolId } : {}),
    ...(input.activeResultFieldRef !== undefined
      ? { activeResultFieldRef: input.activeResultFieldRef }
      : {}),
    ...(input.availableSpatialQuantities !== undefined
      ? { availableSpatialQuantities: input.availableSpatialQuantities }
      : {}),
  });

  if (deps.layout) {
    deps.layout.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
    deps.layout.setFocusedSlot?.("viewport-main");
  }

  const outcome: OpenAnalyzeForSourceOutcome = {
    source: normalizedSource,
    moduleId,
  };
  deps.onOpened?.(outcome);
  return outcome;
}

export function createOpenAnalyzeForSourceCommand(
  deps: OpenAnalyzeForSourceDeps = {},
): CommandContribution {
  return {
    id: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
    title: "Open in Analyze Studio",
    group: "analysis",
    category: "Analysis",
    scope: "global",
    requiresInput: true,
    isEnabled: (context: CommandContext) => parseOpenAnalyzeInput(context.input) !== null,
    disabledReason: (context: CommandContext) =>
      parseOpenAnalyzeInput(context.input)
        ? null
        : "Provide a valid AnalysisSource to open in Analyze Studio.",
    run: async (context: CommandContext): Promise<CommandResult> => {
      const parsed = parseOpenAnalyzeInput(context.input);
      if (!parsed) {
        return {
          status: "failed",
          commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
          message: "Provide a valid AnalysisSource to open in Analyze Studio.",
        };
      }
      const layout = deps.layout ?? context.layout;
      const api = deps.api ?? context.api;
      const analysisContext = deps.analysisContext ?? context.analysisContext;
      const derivedRegistry = deps.derivedRegistry ?? context.derivedDatasets;
      const outcome = await openAnalyzeForSource(parsed, {
        ...deps,
        ...(analysisContext ? { analysisContext } : {}),
        ...(derivedRegistry ? { derivedRegistry } : {}),
        ...(api ? { api } : {}),
        ...(layout ? { layout } : {}),
        shouldApply: () => {
          if (context.signal?.aborted) return false;
          if (deps.shouldApply && !deps.shouldApply()) return false;
          return true;
        },
      });
      if (outcome.cancelled) {
        return {
          status: "cancelled",
          commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
          message: "Cancelled opening Analyze Studio because the active session changed.",
        };
      }
      return {
        status: "completed",
        commandId: OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
        message: `Opened ${outcome.source.label} in ${outcome.moduleId}.`,
      };
    },
  };
}
