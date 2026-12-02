"use client";

import {
  Activity,
  Box,
  ChartSpline,
  Check,
  ChevronDown,
  Columns2,
  Grid3x3,
  LayoutGrid,
  MoreHorizontal,
  X,
  type LucideIcon,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react";

import { AnalyzeTopBarControls } from "@/modules/analysis-plots/public";
import { Button } from "@/shared/ui/Button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/shared/ui/DropdownMenu";
import { PanelChrome } from "@/shared/ui/PanelFrame";
import {
  ResizableHandle,
  ResizablePanel,
  ResizablePanelGroup,
} from "@/shared/ui/Resizable";
import { Tabs, TabsList, TabsTrigger } from "@/shared/ui/Tabs";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/shared/ui/Tooltip";

import { useKernel } from "../KernelContext";

import type { ViewportCompanionPlacement } from "./layoutTypes";
import { MountedModule } from "./SlotHost";
import { useLayoutActions, useLayoutSelector } from "./useLayout";
import {
  availableCompanionModules,
  canPairAsViewportCompanion,
  countActiveWebGlViewports,
  filterAllowedViewportModules,
  isAnalyzeViewportModule,
  resolveSplitCompanionPresets,
  resolveViewportCompanionModule,
  resolveViewportTabDisabledState,
  resolveViewportTabDisplayMeta,
  selectActiveViewportModule,
  selectDefaultCompanionModule,
  toggleViewportCompanionPlacement,
  type ViewportSplitPreset,
} from "./ViewportTabHost.model";
import { useWorkspaceSessionMode } from "./WorkspaceContentScope";
import { workspaceSurfaceForViewportModule } from "./workspaceSessionMode";

/* Center surfaces use domain icons and colors:
   3D View (Blue), 2D View (Teal), Live Charts (Green), Analyze (Mauve). */
const VIEWPORT_SURFACE_ICONS: Record<string, LucideIcon> = {
  "analysis-plots": ChartSpline,
  "field-map": Grid3x3,
  "live-charts": Activity,
  "viewport-3d": Box,
};

export interface ViewportTabHostProps {
  /** Optional allowlist of viewport-main module IDs. */
  allowedModuleIds?: readonly string[];
  /** Legacy compatibility prop; Analyze Studio now owns saved/offline inspection. */
  savedOnly?: boolean;
}

export function ViewportTabHost({
  allowedModuleIds,
  savedOnly = false,
}: ViewportTabHostProps = {}) {
  const kernel = useKernel();
  const sessionMode = useWorkspaceSessionMode();
  const allModules = useMemo(
    () => kernel.modules.forSlot("viewport-main"),
    [kernel.modules],
  );
  const modules = useMemo(() => {
    const allowed = filterAllowedViewportModules(allModules, allowedModuleIds);
    return savedOnly
      ? allowed.filter(
          (module) =>
            module.id === "analysis-plots" ||
            module.id === "viewport-3d" ||
            module.id === "field-map",
        )
      : allowed;
  }, [allModules, allowedModuleIds, savedOnly]);

  const activeModuleId = useLayoutSelector(
    (layout) => layout.activeViewportMainModuleId,
  );
  const companion = useLayoutSelector(
    (layout) => layout.viewportCompanion ?? null,
  );
  const { setActiveViewportMainModule, setViewportCompanion } =
    useLayoutActions();

  // Surfaces ease in only after the user has switched tabs, not on page load.
  const [userSwitched, setUserSwitched] = useState(false);

  const activeModule = useMemo(() => {
    const resolved = selectActiveViewportModule(modules, activeModuleId);
    if (!resolved) return null;
    if (
      sessionMode !== "live-session" &&
      resolveViewportTabDisabledState(resolved.id, sessionMode).disabled
    ) {
      return (
        modules.find((module) => isAnalyzeViewportModule(module.id)) ?? resolved
      );
    }
    return resolved;
  }, [activeModuleId, modules, sessionMode]);

  const isAnalyzeActive = activeModule
    ? isAnalyzeViewportModule(activeModule.id)
    : false;
  const workspaceSurface = activeModule
    ? workspaceSurfaceForViewportModule(activeModule.id)
    : "live";

  // Call A: Live-only split companion; AnalyzeStudioHost exclusively owns its own split.
  const allowLiveSplit =
    !savedOnly && sessionMode === "live-session" && !isAnalyzeActive;

  const companionModule = allowLiveSplit
    ? resolveViewportCompanionModule(modules, activeModule, companion)
    : null;

  const companionCandidates = useMemo(
    () =>
      !allowLiveSplit || !activeModule
        ? []
        : availableCompanionModules(modules, activeModule.id),
    [activeModule, allowLiveSplit, modules],
  );
  const defaultCompanion = useMemo(
    () =>
      !allowLiveSplit || !activeModule
        ? null
        : selectDefaultCompanionModule(modules, activeModule.id),
    [activeModule, allowLiveSplit, modules],
  );
  const splitPresets = useMemo(
    () => (!allowLiveSplit ? [] : resolveSplitCompanionPresets(modules)),
    [allowLiveSplit, modules],
  );
  const activeWebGlContexts = countActiveWebGlViewports(
    activeModule,
    companionModule,
  );

  // MWG tabs + menu: measure overflowing tab triggers with IntersectionObserver
  // and hide clipped triggers via `visibility: hidden` (no layout oscillation),
  // exposing them in an overflow menu outside the `tablist`.
  const tabsListRef = useRef<HTMLDivElement | null>(null);
  const [overflowedTabIds, setOverflowedTabIds] = useState<ReadonlySet<string>>(
    () => new Set(),
  );

  useEffect(() => {
    const root = tabsListRef.current;
    if (!root || typeof IntersectionObserver !== "function") {
      setOverflowedTabIds(new Set());
      return;
    }
    const targets = Array.from(
      root.querySelectorAll<HTMLElement>("[data-viewport-tab-id]"),
    );
    if (targets.length === 0) return;

    const visibility = new Map<string, boolean>();
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          const id = (entry.target as HTMLElement).dataset.viewportTabId;
          if (!id) continue;
          // Guard against zero-rect unmeasured environments (jsdom/SSR).
          const rect = entry.boundingClientRect;
          if (rect.width === 0 && rect.height === 0) {
            visibility.set(id, true);
          } else {
            visibility.set(id, entry.intersectionRatio >= 0.98);
          }
        }
        const nextOverflow = new Set<string>();
        for (const [id, visible] of visibility.entries()) {
          if (!visible) nextOverflow.add(id);
        }
        setOverflowedTabIds((prev) => {
          if (prev.size === nextOverflow.size) {
            let identical = true;
            for (const id of prev) {
              if (!nextOverflow.has(id)) {
                identical = false;
                break;
              }
            }
            if (identical) return prev;
          }
          return nextOverflow;
        });
      },
      { root, threshold: [0, 0.98, 1] },
    );

    for (const target of targets) {
      observer.observe(target);
    }
    return () => observer.disconnect();
  }, [modules]);

  useEffect(() => {
    if (activeModule && activeModule.id !== activeModuleId) {
      setActiveViewportMainModule(activeModule.id);
    }
  }, [activeModule, activeModuleId, setActiveViewportMainModule]);

  useEffect(() => {
    if (companion && !companionModule && !isAnalyzeActive) {
      setViewportCompanion(null);
    }
  }, [companion, companionModule, isAnalyzeActive, setViewportCompanion]);

  const handleSelectTab = useCallback(
    (moduleId: string) => {
      const disabledState = resolveViewportTabDisabledState(
        moduleId,
        sessionMode,
      );
      if (disabledState.disabled) return;
      setUserSwitched(true);
      setActiveViewportMainModule(moduleId);
    },
    [sessionMode, setActiveViewportMainModule],
  );

  const openCompanion = useCallback(
    (
      moduleId: string,
      placement: ViewportCompanionPlacement = companion?.placement ?? "beside",
    ) => {
      if (
        !allowLiveSplit ||
        !activeModule ||
        !canPairAsViewportCompanion(activeModule.id, moduleId)
      ) {
        return;
      }
      setViewportCompanion({ moduleId, placement });
    },
    [activeModule, allowLiveSplit, companion?.placement, setViewportCompanion],
  );

  const applySplitPreset = useCallback(
    (preset: ViewportSplitPreset) => {
      if (
        !allowLiveSplit ||
        !canPairAsViewportCompanion(preset.primaryId, preset.companionId)
      ) {
        return;
      }
      const placement: ViewportCompanionPlacement =
        companion?.placement ?? "beside";
      setUserSwitched(true);
      setActiveViewportMainModule(preset.primaryId);
      setViewportCompanion({ moduleId: preset.companionId, placement });
    },
    [
      allowLiveSplit,
      companion?.placement,
      setActiveViewportMainModule,
      setViewportCompanion,
    ],
  );

  const togglePlacement = useCallback(() => {
    if (!companion || !companionModule) return;
    setViewportCompanion({
      moduleId: companionModule.id,
      placement: toggleViewportCompanionPlacement(companion.placement),
    });
  }, [companion, companionModule, setViewportCompanion]);

  if (!activeModule) {
    return (
      <section className="fm-slot" data-slot-id="viewport-main">
        <div className="fm-slot__empty">No module mounted</div>
      </section>
    );
  }

  const CompanionIcon = companionModule
    ? VIEWPORT_SURFACE_ICONS[companionModule.id] ?? LayoutGrid
    : Columns2;
  const activePlacement: ViewportCompanionPlacement =
    companion?.placement ?? "beside";
  const activeDisplayMeta = resolveViewportTabDisplayMeta(
    activeModule.id,
    activeModule.title,
  );
  const companionDisplayMeta = companionModule
    ? resolveViewportTabDisplayMeta(companionModule.id, companionModule.title)
    : null;
  const overflowedModules = modules.filter((module) =>
    overflowedTabIds.has(module.id),
  );

  const surfaceStyle = {
    "--fm-workspace-surface": workspaceSurface,
  } as CSSProperties;

  return (
    <section
      className="fm-slot fm-viewport-tabs"
      data-active-module-id={activeModule.id}
      data-companion-module-id={companionModule?.id}
      data-companion-placement={
        companionModule && companion ? companion.placement : undefined
      }
      data-slot-id="viewport-main"
      data-webgl-contexts={activeWebGlContexts}
      data-workspace-session-mode={sessionMode}
      data-workspace-surface={workspaceSurface}
      style={surfaceStyle}
    >
      <Tabs
        className="fm-viewport-tabs__root"
        onValueChange={handleSelectTab}
        value={activeModule.id}
      >
        <PanelChrome className="fm-viewport-tabs__bar">
          <TooltipProvider delayDuration={300}>
            <div className="fm-viewport-tabs__strip">
              <TabsList
                aria-label="Viewport surfaces"
                className="fm-viewport-tabs__list"
                ref={tabsListRef}
              >
                {modules.map((module) => {
                  const Icon = VIEWPORT_SURFACE_ICONS[module.id] ?? LayoutGrid;
                  const meta = resolveViewportTabDisplayMeta(
                    module.id,
                    module.title,
                  );
                  const disabledState = resolveViewportTabDisabledState(
                    module.id,
                    sessionMode,
                  );
                  const isCompanion = module.id === companionModule?.id;
                  const isOverflowed = overflowedTabIds.has(module.id);
                  const tooltipText = disabledState.reason
                    ? `${meta.shortLabel} — ${disabledState.reason}`
                    : isCompanion
                      ? `${meta.shortLabel} (split companion — click to swap)`
                      : meta.shortLabel;

                  return (
                    <Tooltip key={module.id}>
                      <TooltipTrigger asChild>
                        <TabsTrigger
                          aria-disabled={disabledState.disabled || undefined}
                          aria-label={meta.shortLabel}
                          className="fm-viewport-tabs__trigger"
                          data-companion={isCompanion || undefined}
                          data-domain={meta.domain}
                          data-overflowed={isOverflowed ? "true" : undefined}
                          data-viewport-tab-id={module.id}
                          onClick={
                            disabledState.disabled
                              ? (event) => {
                                  event.preventDefault();
                                  event.stopPropagation();
                                }
                              : undefined
                          }
                          value={module.id}
                        >
                          <Icon
                            aria-hidden="true"
                            className="fm-viewport-tabs__icon"
                            size={16}
                            strokeWidth={1.75}
                          />
                          <span className="fm-viewport-tabs__label">
                            {meta.shortLabel}
                          </span>
                          <span
                            aria-hidden="true"
                            className="fm-viewport-tabs__label--compact"
                          >
                            {meta.compactLabel}
                          </span>
                          {isCompanion ? (
                            <span
                              aria-hidden="true"
                              className="fm-viewport-tabs__companion-dot"
                            />
                          ) : null}
                        </TabsTrigger>
                      </TooltipTrigger>
                      <TooltipContent side="bottom">
                        {tooltipText}
                      </TooltipContent>
                    </Tooltip>
                  );
                })}
              </TabsList>

              {overflowedModules.length > 0 ? (
                <DropdownMenu>
                  <DropdownMenuTrigger asChild>
                    <button
                      aria-label="More viewport tabs"
                      className="fm-viewport-tabs__overflow-btn"
                      data-viewport-overflow-menu="true"
                      type="button"
                    >
                      <MoreHorizontal aria-hidden="true" size={16} />
                    </button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="start">
                    <DropdownMenuLabel>Viewport surfaces</DropdownMenuLabel>
                    {overflowedModules.map((module) => {
                      const Icon =
                        VIEWPORT_SURFACE_ICONS[module.id] ?? LayoutGrid;
                      const meta = resolveViewportTabDisplayMeta(
                        module.id,
                        module.title,
                      );
                      const disabledState = resolveViewportTabDisabledState(
                        module.id,
                        sessionMode,
                      );
                      const selected = module.id === activeModule.id;
                      return (
                        <DropdownMenuItem
                          disabled={disabledState.disabled}
                          key={module.id}
                          onSelect={() => handleSelectTab(module.id)}
                        >
                          <span className="fm-viewport-tabs__menu-item">
                            <Icon aria-hidden="true" size={14} />
                            <span>{meta.shortLabel}</span>
                            {selected ? (
                              <Check
                                aria-hidden="true"
                                className="fm-viewport-tabs__menu-check"
                                size={13}
                              />
                            ) : null}
                          </span>
                        </DropdownMenuItem>
                      );
                    })}
                  </DropdownMenuContent>
                </DropdownMenu>
              ) : null}
            </div>

            {isAnalyzeActive ? (
              <div
                aria-label="Analyze Studio top bar controls"
                className="fm-viewport-tabs__actions fm-viewport-tabs__analyze-controls"
                data-analyze-topbar-slot="true"
                role="group"
              >
                <span aria-hidden="true" className="fm-viewport-tabs__divider" />
                <AnalyzeTopBarControls store={kernel.analysisContext} />
              </div>
            ) : companionCandidates.length > 0 ? (
              <div
                aria-label="Split companion controls"
                className="fm-viewport-tabs__actions"
                role="group"
              >
                <span aria-hidden="true" className="fm-viewport-tabs__divider" />
                {companionModule && companion && companionDisplayMeta ? (
                  <>
                    <DropdownMenu>
                      <DropdownMenuTrigger asChild>
                        <button
                          aria-label={`Split companion: ${companionDisplayMeta.shortLabel}. Change split view`}
                          className="fm-viewport-tabs__split-chip"
                          data-active="true"
                          type="button"
                        >
                          <span
                            aria-hidden="true"
                            className="fm-viewport-tabs__split-dot"
                          />
                          <CompanionIcon
                            aria-hidden="true"
                            size={14}
                            strokeWidth={1.75}
                          />
                          <span className="fm-viewport-tabs__split-label">
                            {companionDisplayMeta.shortLabel}
                          </span>
                          <ChevronDown aria-hidden="true" size={12} />
                        </button>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="end">
                        <DropdownMenuLabel>
                          Pair beside {activeDisplayMeta.shortLabel}
                        </DropdownMenuLabel>
                        {companionCandidates.map((candidate) => {
                          const CandidateIcon =
                            VIEWPORT_SURFACE_ICONS[candidate.id] ?? LayoutGrid;
                          const candidateMeta = resolveViewportTabDisplayMeta(
                            candidate.id,
                            candidate.title,
                          );
                          const selected = candidate.id === companionModule.id;
                          return (
                            <DropdownMenuItem
                              key={candidate.id}
                              onSelect={() =>
                                openCompanion(candidate.id, activePlacement)
                              }
                            >
                              <span className="fm-viewport-tabs__menu-item">
                                <CandidateIcon aria-hidden="true" size={14} />
                                <span>{candidateMeta.shortLabel}</span>
                                {selected ? (
                                  <Check
                                    aria-hidden="true"
                                    className="fm-viewport-tabs__menu-check"
                                    size={13}
                                  />
                                ) : null}
                              </span>
                            </DropdownMenuItem>
                          );
                        })}
                        {splitPresets.length > 0 ? (
                          <>
                            <DropdownMenuSeparator />
                            <DropdownMenuLabel>
                              Live split presets
                            </DropdownMenuLabel>
                            {splitPresets.map((preset) => {
                              const presetActive =
                                (activeModule.id === preset.primaryId &&
                                  companionModule.id === preset.companionId) ||
                                (activeModule.id === preset.companionId &&
                                  companionModule.id === preset.primaryId);
                              return (
                                <DropdownMenuItem
                                  key={preset.id}
                                  onSelect={() => applySplitPreset(preset)}
                                >
                                  <span className="fm-viewport-tabs__menu-item">
                                    <Columns2 aria-hidden="true" size={14} />
                                    <span>{preset.label}</span>
                                    {presetActive ? (
                                      <Check
                                        aria-hidden="true"
                                        className="fm-viewport-tabs__menu-check"
                                        size={13}
                                      />
                                    ) : null}
                                  </span>
                                </DropdownMenuItem>
                              );
                            })}
                          </>
                        ) : null}
                        <DropdownMenuSeparator />
                        <DropdownMenuLabel>Split orientation</DropdownMenuLabel>
                        <DropdownMenuItem
                          onSelect={() =>
                            openCompanion(companionModule.id, "beside")
                          }
                        >
                          <span className="fm-viewport-tabs__menu-item">
                            <Columns2 aria-hidden="true" size={14} />
                            <span>Side by side (50/50)</span>
                            {companion.placement === "beside" ? (
                              <Check
                                aria-hidden="true"
                                className="fm-viewport-tabs__menu-check"
                                size={13}
                              />
                            ) : null}
                          </span>
                        </DropdownMenuItem>
                        <DropdownMenuItem
                          onSelect={() =>
                            openCompanion(companionModule.id, "below")
                          }
                        >
                          <span className="fm-viewport-tabs__menu-item">
                            <Columns2
                              aria-hidden="true"
                              className="fm-viewport-tabs__icon--rows"
                              size={14}
                            />
                            <span>Stacked top &amp; bottom (50/50)</span>
                            {companion.placement === "below" ? (
                              <Check
                                aria-hidden="true"
                                className="fm-viewport-tabs__menu-check"
                                size={13}
                              />
                            ) : null}
                          </span>
                        </DropdownMenuItem>
                      </DropdownMenuContent>
                    </DropdownMenu>

                    <Tooltip>
                      <TooltipTrigger asChild>
                        <button
                          aria-label={
                            companion.placement === "below"
                              ? "Place split side by side"
                              : "Stack split top and bottom"
                          }
                          aria-pressed={companion.placement === "below"}
                          className="fm-viewport-tabs__split-btn"
                          type="button"
                          onClick={togglePlacement}
                        >
                          <Columns2
                            aria-hidden="true"
                            className={
                              companion.placement === "below"
                                ? "fm-viewport-tabs__icon--rows"
                                : undefined
                            }
                            size={15}
                          />
                        </button>
                      </TooltipTrigger>
                      <TooltipContent side="bottom">
                        {companion.placement === "below"
                          ? "Switch to side-by-side split"
                          : "Switch to top/bottom split"}
                      </TooltipContent>
                    </Tooltip>

                    <Tooltip>
                      <TooltipTrigger asChild>
                        <Button
                          aria-label={`Close ${companionDisplayMeta.shortLabel} split view`}
                          className="fm-viewport-tabs__split-btn"
                          size="icon"
                          type="button"
                          variant="ghost"
                          onClick={() => setViewportCompanion(null)}
                        >
                          <X aria-hidden="true" size={14} />
                        </Button>
                      </TooltipTrigger>
                      <TooltipContent side="bottom">
                        Close {companionDisplayMeta.shortLabel} split view
                      </TooltipContent>
                    </Tooltip>
                  </>
                ) : defaultCompanion ? (
                  <>
                    <Tooltip>
                      <TooltipTrigger asChild>
                        <button
                          aria-label={`Split view with ${resolveViewportTabDisplayMeta(defaultCompanion.id, defaultCompanion.title).shortLabel}`}
                          aria-pressed={false}
                          className="fm-viewport-tabs__split-chip"
                          type="button"
                          onClick={() =>
                            openCompanion(defaultCompanion.id, "beside")
                          }
                        >
                          <Columns2 aria-hidden="true" size={14} />
                          <span className="fm-viewport-tabs__split-label">
                            Split
                          </span>
                        </button>
                      </TooltipTrigger>
                      <TooltipContent side="bottom">
                        Open{" "}
                        {
                          resolveViewportTabDisplayMeta(
                            defaultCompanion.id,
                            defaultCompanion.title,
                          ).shortLabel
                        }{" "}
                        beside {activeDisplayMeta.shortLabel}
                      </TooltipContent>
                    </Tooltip>

                    {companionCandidates.length > 1 ||
                    splitPresets.length > 0 ? (
                      <DropdownMenu>
                        <DropdownMenuTrigger asChild>
                          <button
                            aria-label="Choose split companion view"
                            className="fm-viewport-tabs__split-btn"
                            type="button"
                          >
                            <ChevronDown aria-hidden="true" size={14} />
                          </button>
                        </DropdownMenuTrigger>
                        <DropdownMenuContent align="end">
                          <DropdownMenuLabel>
                            Open beside {activeDisplayMeta.shortLabel}
                          </DropdownMenuLabel>
                          {companionCandidates.map((candidate) => {
                            const CandidateIcon =
                              VIEWPORT_SURFACE_ICONS[candidate.id] ??
                              LayoutGrid;
                            const candidateMeta = resolveViewportTabDisplayMeta(
                              candidate.id,
                              candidate.title,
                            );
                            return (
                              <DropdownMenuItem
                                key={candidate.id}
                                onSelect={() =>
                                  openCompanion(candidate.id, "beside")
                                }
                              >
                                <span className="fm-viewport-tabs__menu-item">
                                  <CandidateIcon aria-hidden="true" size={14} />
                                  <span>{candidateMeta.shortLabel}</span>
                                </span>
                              </DropdownMenuItem>
                            );
                          })}
                          {splitPresets.length > 0 ? (
                            <>
                              <DropdownMenuSeparator />
                              <DropdownMenuLabel>
                                Live split presets
                              </DropdownMenuLabel>
                              {splitPresets.map((preset) => (
                                <DropdownMenuItem
                                  key={preset.id}
                                  onSelect={() => applySplitPreset(preset)}
                                >
                                  <span className="fm-viewport-tabs__menu-item">
                                    <Columns2 aria-hidden="true" size={14} />
                                    <span>{preset.label}</span>
                                  </span>
                                </DropdownMenuItem>
                              ))}
                            </>
                          ) : null}
                        </DropdownMenuContent>
                      </DropdownMenu>
                    ) : null}
                  </>
                ) : null}
              </div>
            ) : null}
          </TooltipProvider>
        </PanelChrome>

        <div
          className="fm-viewport-tabs__surface"
          data-surface-motion={userSwitched || undefined}
        >
          {companionModule && companion ? (
            // Live-only split: each module keeps a single mounted instance and
            // at most one WebGL context (`viewport-3d`) is active across the split.
            <ResizablePanelGroup
              autoSaveId={`fullmag.viewport-main.split.${companion.placement}`}
              direction={
                companion.placement === "below" ? "vertical" : "horizontal"
              }
              panelCount={2}
            >
              <ResizablePanel
                defaultSize={50}
                id={`viewport-main:${activeModule.id}`}
                minSize={25}
              >
                <div className="fm-viewport-tabs__pane">
                  <MountedModule
                    key={activeModule.id}
                    kernel={kernel}
                    manifest={activeModule}
                    slotId="viewport-main"
                  />
                </div>
              </ResizablePanel>
              <ResizableHandle
                aria-label={
                  companion.placement === "below"
                    ? `Resize ${activeDisplayMeta.shortLabel} and ${companionDisplayMeta?.shortLabel ?? companionModule.title} vertically`
                    : `Resize ${activeDisplayMeta.shortLabel} and ${companionDisplayMeta?.shortLabel ?? companionModule.title} horizontally`
                }
                className={
                  companion.placement === "below"
                    ? "fm-resize-handle--horizontal"
                    : "fm-resize-handle--vertical"
                }
              />
              <ResizablePanel
                defaultSize={50}
                id={`viewport-main:${companionModule.id}`}
                minSize={25}
              >
                <div className="fm-viewport-tabs__pane">
                  <MountedModule
                    key={companionModule.id}
                    kernel={kernel}
                    manifest={companionModule}
                    slotId="viewport-main"
                  />
                </div>
              </ResizablePanel>
            </ResizablePanelGroup>
          ) : (
            <MountedModule
              key={activeModule.id}
              kernel={kernel}
              manifest={activeModule}
              slotId="viewport-main"
            />
          )}
        </div>
      </Tabs>
    </section>
  );
}
