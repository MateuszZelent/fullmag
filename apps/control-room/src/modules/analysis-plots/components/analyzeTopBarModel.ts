import type {
  AnalysisContextState,
  AnalyzeModuleId,
  AnalyzeModuleManifest,
  AnalyzeSpatialCapabilities,
  AnalyzeSplitMode,
  AnalyzeViewSurface,
} from "@/kernel/analysis";

export interface AnalyzeTopBarSurfaceOption {
  readonly id: AnalyzeViewSurface;
  readonly label: string;
  readonly shortLabel: string;
}

export interface AnalyzeTopBarSplitOption {
  readonly id: AnalyzeSplitMode;
  readonly label: string;
  readonly shortLabel: string;
}

export const ANALYZE_VIEW_SURFACE_ITEMS: readonly AnalyzeTopBarSurfaceOption[] = [
  { id: "charts", label: "Charts", shortLabel: "Charts" },
  { id: "analyze-2d", label: "Analyze 2D", shortLabel: "2D" },
  { id: "analyze-3d", label: "Analyze 3D", shortLabel: "3D" },
];

export const ANALYZE_SPLIT_MODE_ITEMS: readonly AnalyzeTopBarSplitOption[] = [
  { id: "solo", label: "Solo", shortLabel: "Solo" },
  { id: "split-2d", label: "+ 2D", shortLabel: "+2D" },
  { id: "split-3d", label: "+ 3D", shortLabel: "+3D" },
  { id: "compare-ab", label: "A vs B", shortLabel: "A/B" },
];

export interface ResolvedTopBarButtonState<TId extends string> {
  readonly id: TId;
  readonly label: string;
  readonly shortLabel: string;
  readonly pressed: boolean;
  readonly disabled: boolean;
  readonly disabledReason: string | null;
}

export interface ResolvedAnalyzeTopBarState {
  readonly activeModuleId: AnalyzeModuleId;
  readonly activeModuleLabel: string;
  readonly viewSurface: AnalyzeViewSurface;
  readonly splitMode: AnalyzeSplitMode;
  readonly surfaceButtons: readonly ResolvedTopBarButtonState<AnalyzeViewSurface>[];
  readonly splitButtons: readonly ResolvedTopBarButtonState<AnalyzeSplitMode>[];
}

const DEFAULT_SPATIAL_CAPABILITIES: AnalyzeSpatialCapabilities = {
  supports2D: true,
  supports3D: true,
  supportsCompareAB: true,
  supportsRoiBrushing: false,
  defaultSplitMode: "solo",
};

/**
 * Formats a fallback module label from an `AnalyzeModuleId` without ever emitting "unknown".
 */
export function formatAnalyzeModuleFallbackLabel(moduleId: AnalyzeModuleId): string {
  const suffix = moduleId.startsWith("analysis.")
    ? moduleId.slice("analysis.".length)
    : moduleId;
  if (!suffix) return "Analyze";
  return suffix
    .split(/[-_.]/)
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join(" ");
}

export function resolveAnalyzeTopBarState(
  state: Pick<AnalysisContextState, "activeModuleId" | "viewSurface" | "splitMode">,
  manifest?: Pick<AnalyzeModuleManifest, "id" | "label" | "spatialCapabilities"> | null,
): ResolvedAnalyzeTopBarState {
  const caps = manifest?.spatialCapabilities ?? DEFAULT_SPATIAL_CAPABILITIES;
  const activeModuleLabel =
    manifest?.label?.trim() || formatAnalyzeModuleFallbackLabel(state.activeModuleId);

  const surfaceButtons: ResolvedTopBarButtonState<AnalyzeViewSurface>[] =
    ANALYZE_VIEW_SURFACE_ITEMS.map((item) => {
      const disabled =
        (item.id === "analyze-2d" && !caps.supports2D) ||
        (item.id === "analyze-3d" && !caps.supports3D);
      return {
        ...item,
        pressed: state.viewSurface === item.id,
        disabled,
        disabledReason: disabled
          ? `${activeModuleLabel} does not provide ${item.label} spatial slices`
          : null,
      };
    });

  const splitButtons: ResolvedTopBarButtonState<AnalyzeSplitMode>[] =
    ANALYZE_SPLIT_MODE_ITEMS.map((item) => {
      const disabled =
        (item.id === "split-2d" && !caps.supports2D) ||
        (item.id === "split-3d" && !caps.supports3D) ||
        (item.id === "compare-ab" && !caps.supportsCompareAB);
      return {
        ...item,
        pressed: state.viewSurface === "charts" && state.splitMode === item.id,
        disabled,
        disabledReason: disabled
          ? `${activeModuleLabel} does not support ${item.label} mode`
          : null,
      };
    });

  return {
    activeModuleId: state.activeModuleId,
    activeModuleLabel,
    viewSurface: state.viewSurface,
    splitMode: state.splitMode,
    surfaceButtons,
    splitButtons,
  };
}
