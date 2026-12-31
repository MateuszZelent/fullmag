"use client";

import { Check, ChevronDown, Layers } from "lucide-react";
import { useCallback, useMemo, useRef, useSyncExternalStore } from "react";

import {
  ANALYZE_MODULE_REGISTRY,
  selectActiveAnalyticalModel,
  selectActiveFolder,
  selectActiveInstance,
  selectActiveSolverResult,
  selectActiveSource,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useAnalyzeWorkspaceSelector,
  useAnalyzeWorkspaceStore,
  type AnalysisContextStore,
  type AnalyzeModuleRegistry,
  type AnalyzeSplitMode,
  type AnalyzeViewSurface,
  type AnalyzeWorkspaceStore,
} from "@/kernel/analysis";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/shared/ui/DropdownMenu";
import { useToolbarRovingFocus } from "@/shared/ui/useToolbarRovingFocus";
import { cn } from "@/shared/utils/className";

import { resolveAnalyzeTopBarState } from "./analyzeTopBarModel";

export {
  ANALYZE_SPLIT_MODE_ITEMS,
  ANALYZE_VIEW_SURFACE_ITEMS,
  formatAnalyzeModuleFallbackLabel,
  resolveAnalyzeTopBarState,
  type AnalyzeTopBarSplitOption,
  type AnalyzeTopBarSurfaceOption,
  type ResolvedAnalyzeTopBarState,
  type ResolvedTopBarButtonState,
} from "./analyzeTopBarModel";

export interface AnalyzeTopBarControlsProps {
  readonly store?: AnalysisContextStore;
  readonly workspaceStore?: AnalyzeWorkspaceStore;
  readonly registry?: AnalyzeModuleRegistry;
  readonly className?: string;
  readonly onViewSurfaceChange?: (surface: AnalyzeViewSurface) => void;
  readonly onSplitModeChange?: (splitMode: AnalyzeSplitMode) => void;
}

/**
 * Compact single-row right-side controls mounted inside `ViewportTabHost`
 * strictly when `Analyze` is active:
 *   `[Active Module pill]  [Charts | Analyze 2D | Analyze 3D]  [Solo | + 2D | + 3D | A vs B]`
 *
 * Uses `role="toolbar"`, `aria-pressed`, `aria-disabled`, roving keyboard focus,
 * and responsive `@container` label compaction with zero wrapping.
 */
export function AnalyzeTopBarControls({
  store: explicitStore,
  workspaceStore: explicitWorkspaceStore,
  registry = ANALYZE_MODULE_REGISTRY,
  className,
  onViewSurfaceChange,
  onSplitModeChange,
}: AnalyzeTopBarControlsProps = {}) {
  const store = useAnalysisContextStore(explicitStore);
  const workspace = useAnalyzeWorkspaceStore(explicitWorkspaceStore);
  const toolbarRef = useRef<HTMLDivElement | null>(null);
  const workspaceState = useAnalyzeWorkspaceSelector((s) => s, { store: workspace });
  const selectedInstance = selectActiveInstance(workspaceState);
  const selectedSolverStage = selectActiveSolverResult(workspaceState)?.stage ?? null;
  const activeResultFieldRef = useAnalysisContextSelector((s) => s.activeResultFieldRef, { store });
  const selectedSource =
    workspaceState.selection.kind === "source" ? selectActiveSource(workspaceState) : null;
  const selectedModel = selectActiveAnalyticalModel(workspaceState);
  const selectedFolder = selectActiveFolder(workspaceState);
  const contextModuleId = useAnalysisContextSelector((s) => s.activeModuleId, { store });
  const activeModuleId = selectedInstance?.moduleId ?? contextModuleId;
  const viewSurface = useAnalysisContextSelector((s) => s.viewSurface, { store });
  const splitMode = useAnalysisContextSelector((s) => s.splitMode, { store });

  const manifest = useSyncExternalStore(
    useCallback((listener) => registry.subscribe(listener), [registry]),
    useCallback(() => registry.getManifest(activeModuleId) ?? null, [registry, activeModuleId]),
    useCallback(() => registry.getManifest(activeModuleId) ?? null, [registry, activeModuleId]),
  );

  const resolved = useMemo(
    () => resolveAnalyzeTopBarState(
      { activeModuleId, viewSurface, splitMode, activeResultFieldRef }, manifest, selectedSolverStage,
    ),
    [activeModuleId, viewSurface, splitMode, activeResultFieldRef, manifest, selectedSolverStage],
  );
  const pillLabel =
    selectedInstance?.label ??
    selectedSolverStage?.label ??
    selectedModel?.label ??
    selectedSource?.label ??
    selectedFolder?.label ??
    resolved.activeModuleLabel;

  const onToolbarKeyDown = useToolbarRovingFocus(toolbarRef, {
    orientation: "horizontal",
    itemSelector: "button",
    deps: [activeModuleId, viewSurface, splitMode],
  });

  const handleSurfaceSelect = useCallback(
    (nextSurface: AnalyzeViewSurface, disabled: boolean) => {
      if (disabled) return;
      store.setViewSurface(nextSurface);
      onViewSurfaceChange?.(nextSurface);
    },
    [onViewSurfaceChange, store],
  );

  const handleSplitSelect = useCallback(
    (nextSplit: AnalyzeSplitMode, disabled: boolean) => {
      if (disabled) return;
      if (store.get().viewSurface !== "charts") {
        store.setViewSurface("charts");
        onViewSurfaceChange?.("charts");
      }
      store.setSplitMode(nextSplit);
      onSplitModeChange?.(nextSplit);
    },
    [onSplitModeChange, onViewSurfaceChange, store],
  );

  const ModuleIcon = manifest?.icon ?? Layers;

  return (
    <div
      aria-label="Analyze studio controls"
      aria-orientation="horizontal"
      className={cn("fm-analyze-topbar", className)}
      data-analyze-module-id={resolved.activeModuleId}
      data-analyze-split-mode={resolved.splitMode}
      data-analyze-view-surface={resolved.viewSurface}
      onKeyDown={onToolbarKeyDown}
      ref={toolbarRef}
      role="toolbar"
    >
      <span
        aria-label={`Active analysis node: ${pillLabel}`}
        className="fm-analyze-topbar__module-pill"
        title={pillLabel}
      >
        <ModuleIcon aria-hidden="true" size={13} strokeWidth={2} />
        <span className="fm-analyze-topbar__module-label">{pillLabel}</span>
      </span>

      <span aria-hidden="true" className="fm-analyze-topbar__divider" />

      <div aria-label="Analyze view surface" className="fm-analyze-topbar__group" role="group">
        {resolved.surfaceButtons.map((btn) => (
          <button
            aria-disabled={btn.disabled ? "true" : undefined}
            aria-pressed={btn.pressed}
            className="fm-analyze-topbar__btn"
            data-surface-option={btn.id}
            key={btn.id}
            onClick={() => handleSurfaceSelect(btn.id, btn.disabled)}
            title={btn.disabledReason ?? btn.label}
            type="button"
          >
            <span className="fm-analyze-topbar__label-full">{btn.label}</span>
            <span className="fm-analyze-topbar__label-short">{btn.shortLabel}</span>
          </button>
        ))}
      </div>

      <div aria-label="Analyze master-detail split" className="fm-analyze-topbar__group" role="group">
        {resolved.splitButtons.map((btn) => (
          <button
            aria-disabled={btn.disabled ? "true" : undefined}
            aria-pressed={btn.pressed}
            className="fm-analyze-topbar__btn"
            data-split-option={btn.id}
            key={btn.id}
            onClick={() => handleSplitSelect(btn.id, btn.disabled)}
            title={btn.disabledReason ?? btn.label}
            type="button"
          >
            <span className="fm-analyze-topbar__label-full">{btn.label}</span>
            <span className="fm-analyze-topbar__label-short">{btn.shortLabel}</span>
          </button>
        ))}
      </div>

      {/* Compact overflow menu for narrow topbars (<= 540px) so split modes stay reachable */}
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <button
            aria-label="Analyze split layout options"
            className="fm-analyze-topbar__group fm-analyze-topbar__btn fm-analyze-topbar__split-overflow"
            data-split-overflow-trigger="true"
            type="button"
          >
            <span>
              {resolved.splitButtons.find((b) => b.pressed)?.shortLabel ?? "Split"}
            </span>
            <ChevronDown aria-hidden="true" size={12} />
          </button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          <DropdownMenuLabel>Split layout</DropdownMenuLabel>
          {resolved.splitButtons.map((btn) => (
            <DropdownMenuItem
              disabled={btn.disabled}
              key={btn.id}
              onSelect={() => handleSplitSelect(btn.id, btn.disabled)}
            >
              <span className="fm-viewport-tabs__menu-item">
                <span>{btn.label}</span>
                {btn.pressed ? (
                  <Check aria-hidden="true" className="fm-viewport-tabs__menu-check" size={13} />
                ) : null}
              </span>
            </DropdownMenuItem>
          ))}
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}
