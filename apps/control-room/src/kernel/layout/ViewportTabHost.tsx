"use client";

import {
  Activity,
  ArrowLeftRight,
  Box,
  ChartSpline,
  Check,
  ChevronDown,
  Columns2,
  FileCode2,
  Grid3x3,
  LayoutGrid,
  MoreHorizontal,
  Rows2,
  Square,
  X,
  type LucideIcon,
} from "lucide-react";
import {
  Fragment,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
} from "react";
import { createPortal } from "react-dom";

import { AnalyzeTopBarControls } from "@/modules/analysis-plots/public";
import { Button } from "@/shared/ui/Button";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/shared/ui/ContextMenu";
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
import type { ModuleId, ModuleManifest } from "../types";

import type { CenterPaneFocus, ViewportCompanionPlacement } from "./layoutTypes";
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
  type ViewportSplitPreset,
} from "./ViewportTabHost.model";
import { useWorkspaceSessionMode } from "./WorkspaceContentScope";
import { workspaceSurfaceForViewportModule } from "./workspaceSessionMode";

/* Center surfaces use domain icons and colors:
   3D View (Blue), 2D View (Teal), Live Charts (Green), Analyze (Mauve), Script (Neutral). */
const VIEWPORT_SURFACE_ICONS: Record<string, LucideIcon> = {
  "analysis-plots": ChartSpline,
  "field-map": Grid3x3,
  "live-charts": Activity,
  "script-editor": FileCode2,
  "viewport-3d": Box,
};

const SLOT_PANEL_IDS_SINGLE = ["viewport-main:slot-0"] as const;
const SLOT_PANEL_IDS_SPLIT = [
  "viewport-main:slot-0",
  "viewport-main:slot-1",
] as const;

const EMPTY_PORTAL_HOSTS: Readonly<Record<ModuleId, HTMLDivElement>> = {};
const SUBSCRIBE_NOOP = () => () => {};
const GET_IS_CLIENT = () => true;
const GET_IS_SERVER = () => false;

/**
 * Owns one persistent portal host DOM container per currently visible center
 * module so React's `createPortal(child, containerInfo)` never sees its
 * `containerInfo` change when modules move between visual slot 0 and slot 1
 * (on Swap, orientation change, or closing primary in a Live split).
 * Re-parenting the host element via `appendChild` moves live DOM nodes
 * (including WebGL canvases) synchronously before paint with zero remounts.
 */
class CenterPortalHostStore {
  private readonly hosts = new Map<ModuleId, HTMLDivElement>();
  private readonly listeners = new Set<() => void>();
  private snapshot: Readonly<Record<ModuleId, HTMLDivElement>> =
    EMPTY_PORTAL_HOSTS;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getSnapshot = (): Readonly<Record<ModuleId, HTMLDivElement>> => this.snapshot;

  sync(
    slot0ModuleId: ModuleId | null,
    slot0Container: HTMLDivElement | null,
    slot1ModuleId: ModuleId | null,
    slot1Container: HTMLDivElement | null,
  ): void {
    const visible = new Set<ModuleId>();
    if (slot0ModuleId) visible.add(slot0ModuleId);
    if (slot1ModuleId) visible.add(slot1ModuleId);

    let changed = false;
    for (const [id, host] of this.hosts) {
      if (!visible.has(id)) {
        if (host.parentNode) {
          host.parentNode.removeChild(host);
        }
        this.hosts.delete(id);
        changed = true;
      }
    }

    const ensureHost = (id: ModuleId): HTMLDivElement => {
      let host = this.hosts.get(id);
      if (!host) {
        host = document.createElement("div");
        host.className = "fm-viewport-tabs__portal-host";
        host.setAttribute("data-portal-module-id", id);
        this.hosts.set(id, host);
        changed = true;
      }
      return host;
    };

    if (slot0ModuleId && slot0Container) {
      const host0 = ensureHost(slot0ModuleId);
      if (host0.parentNode !== slot0Container) {
        slot0Container.appendChild(host0);
      }
    }
    if (slot1ModuleId && slot1Container) {
      const host1 = ensureHost(slot1ModuleId);
      if (host1.parentNode !== slot1Container) {
        slot1Container.appendChild(host1);
      }
    }

    if (changed) {
      const next: Record<ModuleId, HTMLDivElement> = {};
      for (const [id, host] of this.hosts) {
        next[id] = host;
      }
      this.snapshot = next;
      for (const listener of this.listeners) {
        listener();
      }
    }
  }

  dispose(): void {
    for (const host of this.hosts.values()) {
      if (host.parentNode) {
        host.parentNode.removeChild(host);
      }
    }
    this.hosts.clear();
    this.snapshot = EMPTY_PORTAL_HOSTS;
  }
}

interface VisualPaneAssignment {
  module: ModuleManifest;
  pane: CenterPaneFocus;
}

interface ViewportPaneHeaderProps {
  closeAriaLabel: string;
  focused: boolean;
  module: ModuleManifest;
  modules: ModuleManifest[];
  onClose: () => void;
  onFlipOrientation: () => void;
  onSelectModule: (moduleId: ModuleId) => void;
  pane: CenterPaneFocus;
  splitPlacement: ViewportCompanionPlacement;
}

function ViewportPaneHeader({
  closeAriaLabel,
  focused,
  module,
  modules,
  onClose,
  onFlipOrientation,
  onSelectModule,
  pane,
  splitPlacement,
}: ViewportPaneHeaderProps) {
  const Icon = VIEWPORT_SURFACE_ICONS[module.id] ?? LayoutGrid;
  const meta = resolveViewportTabDisplayMeta(module.id, module.title);
  const FlipIcon = splitPlacement === "below" ? Columns2 : Rows2;
  const flipLabel =
    splitPlacement === "below"
      ? "Switch to side-by-side split"
      : "Switch to top-bottom split";

  return (
    <div
      className="fm-viewport-tabs__pane-header"
      data-pane-focused={focused ? "true" : undefined}
      data-pane-header={pane}
    >
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <button
            aria-label={`Switch ${pane} pane surface`}
            className="fm-viewport-tabs__pane-switcher"
            data-pane-switcher={pane}
            type="button"
          >
            <Icon aria-hidden="true" data-icon="inline-start" size={13} strokeWidth={1.75} />
            <span className="fm-viewport-tabs__pane-title">{meta.shortLabel}</span>
            <ChevronDown aria-hidden="true" data-icon="inline-end" size={12} />
          </button>
        </DropdownMenuTrigger>
        <DropdownMenuContent
          align="start"
          onClick={(event) => event.stopPropagation()}
          onPointerDown={(event) => event.stopPropagation()}
        >
          {modules.map((candidate) => {
            const CandidateIcon =
              VIEWPORT_SURFACE_ICONS[candidate.id] ?? LayoutGrid;
            const candidateMeta = resolveViewportTabDisplayMeta(
              candidate.id,
              candidate.title,
            );
            return (
              <DropdownMenuItem
                key={candidate.id}
                data-pane-option={candidate.id}
                onSelect={() => onSelectModule(candidate.id)}
              >
                <CandidateIcon aria-hidden="true" size={14} strokeWidth={1.75} />
                <span>{candidateMeta.shortLabel}</span>
              </DropdownMenuItem>
            );
          })}
        </DropdownMenuContent>
      </DropdownMenu>

      <TooltipProvider delayDuration={300}>
        <div className="fm-viewport-tabs__pane-actions">
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                aria-label={flipLabel}
                className="fm-viewport-tabs__pane-action"
                size="icon"
                type="button"
                variant="ghost"
                onClick={(event) => {
                  event.stopPropagation();
                  onFlipOrientation();
                }}
              >
                <FlipIcon aria-hidden="true" data-icon size={13} strokeWidth={1.75} />
              </Button>
            </TooltipTrigger>
            <TooltipContent side="bottom">{flipLabel}</TooltipContent>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                aria-label={closeAriaLabel}
                className="fm-viewport-tabs__pane-action"
                size="icon"
                type="button"
                variant="ghost"
                onClick={(event) => {
                  event.stopPropagation();
                  onClose();
                }}
              >
                <X aria-hidden="true" data-icon size={13} strokeWidth={1.75} />
              </Button>
            </TooltipTrigger>
            <TooltipContent side="bottom">{closeAriaLabel}</TooltipContent>
          </Tooltip>
        </div>
      </TooltipProvider>
    </div>
  );
}

interface ViewportSplitControlsProps {
  activeModule: ModuleManifest;
  companionCandidates: ModuleManifest[];
  companionModule: ModuleManifest | null;
  isReversed: boolean;
  isSplit: boolean;
  onApplyPreset: (preset: ViewportSplitPreset) => void;
  onCloseSplit: () => void;
  onOpenSplit: (
    placement: ViewportCompanionPlacement,
    companionModuleId?: ModuleId,
  ) => void;
  onSwapSplit: () => void;
  splitPlacement: ViewportCompanionPlacement;
  splitPresets: readonly ViewportSplitPreset[];
}

function ViewportSplitControls({
  activeModule,
  companionCandidates,
  companionModule,
  isReversed,
  isSplit,
  onApplyPreset,
  onCloseSplit,
  onOpenSplit,
  onSwapSplit,
  splitPlacement,
  splitPresets,
}: ViewportSplitControlsProps) {
  const activeMeta = resolveViewportTabDisplayMeta(
    activeModule.id,
    activeModule.title,
  );
  const companionMeta = companionModule
    ? resolveViewportTabDisplayMeta(companionModule.id, companionModule.title)
    : null;

  return (
    <div
      aria-label="Split view controls"
      className="fm-viewport-tabs__actions fm-viewport-tabs__split-controls"
      role="group"
    >
      <span aria-hidden="true" className="fm-viewport-tabs__divider" />
      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            aria-label="Single view"
            aria-pressed={!isSplit}
            className="fm-viewport-tabs__split-btn"
            data-active={!isSplit || undefined}
            size="icon"
            type="button"
            variant="ghost"
            onClick={onCloseSplit}
          >
            <Square aria-hidden="true" data-icon size={14} strokeWidth={1.75} />
          </Button>
        </TooltipTrigger>
        <TooltipContent side="bottom">Single view</TooltipContent>
      </Tooltip>

      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            aria-label="Split right"
            aria-pressed={isSplit && splitPlacement === "beside"}
            className="fm-viewport-tabs__split-btn"
            data-active={(isSplit && splitPlacement === "beside") || undefined}
            size="icon"
            type="button"
            variant="ghost"
            onClick={() => onOpenSplit("beside")}
          >
            <Columns2 aria-hidden="true" data-icon size={14} strokeWidth={1.75} />
          </Button>
        </TooltipTrigger>
        <TooltipContent side="bottom">Split right</TooltipContent>
      </Tooltip>

      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            aria-label="Split down"
            aria-pressed={isSplit && splitPlacement === "below"}
            className="fm-viewport-tabs__split-btn"
            data-active={(isSplit && splitPlacement === "below") || undefined}
            size="icon"
            type="button"
            variant="ghost"
            onClick={() => onOpenSplit("below")}
          >
            <Rows2 aria-hidden="true" data-icon size={14} strokeWidth={1.75} />
          </Button>
        </TooltipTrigger>
        <TooltipContent side="bottom">Split down</TooltipContent>
      </Tooltip>

      {isSplit ? (
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              aria-label="Swap split panes"
              className="fm-viewport-tabs__split-btn"
              data-active={isReversed || undefined}
              size="icon"
              type="button"
              variant="ghost"
              onClick={onSwapSplit}
            >
              <ArrowLeftRight aria-hidden="true" data-icon size={14} strokeWidth={1.75} />
            </Button>
          </TooltipTrigger>
          <TooltipContent side="bottom">Swap split panes</TooltipContent>
        </Tooltip>
      ) : (
        <Button
          aria-label="Swap split panes"
          className="fm-viewport-tabs__split-btn"
          disabled
          disabledReason="Open split view to swap panes."
          size="icon"
          type="button"
          variant="ghost"
        >
          <ArrowLeftRight aria-hidden="true" data-icon size={14} strokeWidth={1.75} />
        </Button>
      )}

      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            aria-label="Choose split companion"
            className="fm-viewport-tabs__companion-picker"
            size="sm"
            type="button"
            variant="ghost"
          >
            <span className="fm-viewport-tabs__companion-picker-label">
              {companionMeta ? companionMeta.shortLabel : "Split with…"}
            </span>
            <ChevronDown aria-hidden="true" data-icon="inline-end" size={13} />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          <DropdownMenuLabel>
            Pair beside {activeMeta.shortLabel}
          </DropdownMenuLabel>
          {companionCandidates.map((candidate) => {
            const CandidateIcon =
              VIEWPORT_SURFACE_ICONS[candidate.id] ?? LayoutGrid;
            const candidateMeta = resolveViewportTabDisplayMeta(
              candidate.id,
              candidate.title,
            );
            const selected = candidate.id === companionModule?.id;
            return (
              <DropdownMenuItem
                key={candidate.id}
                data-companion-option={candidate.id}
                onSelect={() => onOpenSplit(splitPlacement, candidate.id)}
              >
                <span className="fm-viewport-tabs__menu-item">
                  <CandidateIcon aria-hidden="true" size={14} strokeWidth={1.75} />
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
              <DropdownMenuLabel>Live split presets</DropdownMenuLabel>
              {splitPresets.map((preset) => {
                const presetActive = Boolean(
                  companionModule &&
                    ((activeModule.id === preset.primaryId &&
                      companionModule.id === preset.companionId) ||
                      (activeModule.id === preset.companionId &&
                        companionModule.id === preset.primaryId)),
                );
                return (
                  <DropdownMenuItem
                    key={preset.id}
                    onSelect={() => onApplyPreset(preset)}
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
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}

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
  const liveSplitModules = useMemo(
    () => modules.filter((module) => !isAnalyzeViewportModule(module.id)),
    [modules],
  );
  const liveSplitModuleIds = useMemo(
    () => liveSplitModules.map((module) => module.id),
    [liveSplitModules],
  );

  const activeModuleId = useLayoutSelector(
    (layout) => layout.activeViewportMainModuleId,
  );
  const companion = useLayoutSelector(
    (layout) => layout.viewportCompanion ?? null,
  );
  const focusedCenterPane = useLayoutSelector(
    (layout) => layout.focusedCenterPane ?? "primary",
  );
  const {
    openCenterSplit,
    selectCenterTabForFocusedPane,
    setActiveViewportMainModule,
    setFocusedCenterPane,
    setViewportCompanion,
    swapViewportSplit,
    toggleViewportSplitPlacement,
  } = useLayoutActions();

  // Surfaces ease in only after the user has switched tabs, not on page load.
  const [userSwitched, setUserSwitched] = useState(false);
  const [portalStore] = useState(() => new CenterPortalHostStore());
  const portalHosts = useSyncExternalStore(
    portalStore.subscribe,
    portalStore.getSnapshot,
    () => EMPTY_PORTAL_HOSTS,
  );
  const isClient = useSyncExternalStore(
    SUBSCRIBE_NOOP,
    GET_IS_CLIENT,
    GET_IS_SERVER,
  );
  const slot0BodyRef = useRef<HTMLDivElement | null>(null);
  const slot1BodyRef = useRef<HTMLDivElement | null>(null);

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
  const isSplit = Boolean(companionModule && companion);
  const splitPlacement: ViewportCompanionPlacement =
    companion?.placement ?? "beside";
  const isReversed = Boolean(isSplit && companion?.reversed);
  const focusedTabId =
    isSplit && focusedCenterPane === "companion" && companionModule
      ? companionModule.id
      : activeModule?.id ?? "";

  // Visual slot 0 is always left/top and visual slot 1 is always right/bottom
  // so react-resizable-panels pointer drag and arrow keys never invert.
  const slot0: VisualPaneAssignment | null = activeModule
    ? isSplit && isReversed && companionModule
      ? { module: companionModule, pane: "companion" }
      : { module: activeModule, pane: "primary" }
    : null;
  const slot1: VisualPaneAssignment | null =
    isSplit && activeModule && companionModule
      ? isReversed
        ? { module: activeModule, pane: "primary" }
        : { module: companionModule, pane: "companion" }
      : null;

  // Keep every visible module inside one stable keyed React list sorted by
  // module.id so Swap, orientation change, and closing primary never alter a
  // surviving module's React parent or unmount/remount WebGL.
  const mountedPortalEntries: VisualPaneAssignment[] = [];
  if (activeModule) {
    mountedPortalEntries.push({ module: activeModule, pane: "primary" });
  }
  if (isSplit && companionModule) {
    mountedPortalEntries.push({ module: companionModule, pane: "companion" });
  }
  mountedPortalEntries.sort((left, right) =>
    left.module.id.localeCompare(right.module.id),
  );

  const slot0ModuleId = slot0?.module.id ?? null;
  const slot1ModuleId = slot1?.module.id ?? null;

  const companionCandidates = useMemo(
    () =>
      !allowLiveSplit || !activeModule
        ? []
        : availableCompanionModules(modules, activeModule.id),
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
  // and ResizeObserver rect checks, hiding clipped triggers via
  // `visibility: hidden` (no layout oscillation) and exposing them in an
  // overflow menu outside the `tablist`.
  const tabsListRef = useRef<HTMLDivElement | null>(null);
  const [overflowedTabIds, setOverflowedTabIds] = useState<ReadonlySet<string>>(
    () => new Set(),
  );

  useEffect(() => {
    const root = tabsListRef.current;
    if (
      !root ||
      typeof root.querySelectorAll !== "function" ||
      typeof root.getBoundingClientRect !== "function"
    ) {
      setOverflowedTabIds(new Set());
      return;
    }
    const targets = Array.from(
      root.querySelectorAll<HTMLElement>("[data-viewport-tab-id]"),
    );
    if (targets.length === 0) {
      setOverflowedTabIds(new Set());
      return;
    }

    const commitOverflow = (nextOverflow: Set<string>) => {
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
    };

    const visibility = new Map<string, boolean>();

    const measureRectOverflow = (): boolean => {
      const rootRect = root.getBoundingClientRect();
      // Guard against zero-rect unmeasured environments (jsdom/SSR).
      if (rootRect.width === 0 && rootRect.height === 0) {
        return false;
      }
      const nextOverflow = new Set<string>();
      for (const target of targets) {
        const id =
          target.getAttribute("data-viewport-tab-id") ??
          target.dataset?.viewportTabId;
        if (!id || typeof target.getBoundingClientRect !== "function") continue;
        const rect = target.getBoundingClientRect();
        if (rect.width === 0 && rect.height === 0) {
          visibility.set(id, true);
          continue;
        }
        const clipped =
          rect.right > rootRect.right + 1 || rect.left < rootRect.left - 1;
        visibility.set(id, !clipped);
        if (clipped) nextOverflow.add(id);
      }
      commitOverflow(nextOverflow);
      return true;
    };

    let intersectionObserver: IntersectionObserver | null = null;
    if (typeof IntersectionObserver === "function") {
      intersectionObserver = new IntersectionObserver(
        (entries) => {
          if (measureRectOverflow()) return;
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
          commitOverflow(nextOverflow);
        },
        { root, threshold: [0, 0.98, 1] },
      );
      for (const target of targets) {
        intersectionObserver.observe(target);
      }
    }

    let resizeObserver: ResizeObserver | null = null;
    if (typeof ResizeObserver === "function") {
      resizeObserver = new ResizeObserver(() => {
        measureRectOverflow();
      });
      resizeObserver.observe(root);
      if (root.parentElement) {
        resizeObserver.observe(root.parentElement);
      }
    }

    measureRectOverflow();
    const rafId =
      typeof window !== "undefined" &&
      typeof window.requestAnimationFrame === "function"
        ? window.requestAnimationFrame(() => {
            measureRectOverflow();
          })
        : null;

    return () => {
      if (
        rafId !== null &&
        typeof window !== "undefined" &&
        typeof window.cancelAnimationFrame === "function"
      ) {
        window.cancelAnimationFrame(rafId);
      }
      intersectionObserver?.disconnect();
      resizeObserver?.disconnect();
    };
  }, [isAnalyzeActive, isSplit, modules]);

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

  useLayoutEffect(() => {
    if (!isClient) return;
    portalStore.sync(
      slot0ModuleId,
      slot0BodyRef.current,
      slot1ModuleId,
      slot1BodyRef.current,
    );
  }, [isClient, portalStore, slot0ModuleId, slot1ModuleId, isSplit]);

  useEffect(() => () => portalStore.dispose(), [portalStore]);

  const handleSelectTab = useCallback(
    (moduleId: string) => {
      const disabledState = resolveViewportTabDisabledState(
        moduleId,
        sessionMode,
      );
      if (disabledState.disabled) return;
      setUserSwitched(true);
      selectCenterTabForFocusedPane(moduleId);
    },
    [selectCenterTabForFocusedPane, sessionMode],
  );

  const handleOpenSplit = useCallback(
    (placement: ViewportCompanionPlacement, targetModuleId?: ModuleId) => {
      if (!allowLiveSplit) return;
      if (
        targetModuleId !== undefined &&
        activeModule &&
        !canPairAsViewportCompanion(activeModule.id, targetModuleId)
      ) {
        return;
      }
      setUserSwitched(true);
      openCenterSplit(placement, targetModuleId, liveSplitModuleIds);
    },
    [activeModule, allowLiveSplit, liveSplitModuleIds, openCenterSplit],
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
      kernel.layout.replace({
        ...kernel.layout.get(),
        activeViewportMainModuleId: preset.primaryId,
        viewportCompanion: { moduleId: preset.companionId, placement },
        suspendedViewportCompanion: null,
        focusedCenterPane: "primary",
      });
    },
    [allowLiveSplit, companion?.placement, kernel.layout],
  );

  if (!activeModule || !slot0) {
    return (
      <section className="fm-slot" data-slot-id="viewport-main">
        <div className="fm-slot__empty">No module mounted</div>
      </section>
    );
  }

  function renderPaneHeader(assignment: VisualPaneAssignment) {
    if (!isSplit || !companionModule) return null;
    const isPrimaryPane = assignment.pane === "primary";
    const meta = resolveViewportTabDisplayMeta(
      assignment.module.id,
      assignment.module.title,
    );
    return (
      <ViewportPaneHeader
        closeAriaLabel={
          isPrimaryPane
            ? `Close ${meta.shortLabel} pane`
            : `Close ${meta.shortLabel} split view`
        }
        focused={focusedCenterPane === assignment.pane}
        module={assignment.module}
        modules={liveSplitModules}
        pane={assignment.pane}
        splitPlacement={splitPlacement}
        onClose={() => {
          if (isPrimaryPane) {
            setUserSwitched(true);
            // Promote the surviving companion to primary atomically so Call A's
            // live-tab swap never re-opens the closed pane and WebGL never remounts.
            kernel.layout.replace({
              ...kernel.layout.get(),
              activeViewportMainModuleId: companionModule.id,
              viewportCompanion: null,
              suspendedViewportCompanion: null,
              focusedCenterPane: "primary",
            });
          } else {
            setViewportCompanion(null);
          }
        }}
        onFlipOrientation={() => toggleViewportSplitPlacement()}
        onSelectModule={(targetId) => {
          setUserSwitched(true);
          setFocusedCenterPane(assignment.pane);
          selectCenterTabForFocusedPane(targetId);
        }}
      />
    );
  }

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
      data-focused-pane={isSplit ? focusedCenterPane : undefined}
      data-slot-id="viewport-main"
      data-webgl-contexts={activeWebGlContexts}
      data-workspace-session-mode={sessionMode}
      data-workspace-surface={workspaceSurface}
      style={surfaceStyle}
    >
      <Tabs
        className="fm-viewport-tabs__root"
        onValueChange={handleSelectTab}
        value={focusedTabId}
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
                  const isActivePrimary = module.id === activeModule.id;
                  const isCompanion = module.id === companionModule?.id;
                  const isOverflowed = overflowedTabIds.has(module.id);
                  const canSplitTab =
                    allowLiveSplit &&
                    !disabledState.disabled &&
                    !isAnalyzeViewportModule(module.id);
                  const canPairTab =
                    canSplitTab &&
                    canPairAsViewportCompanion(activeModule.id, module.id);
                  const tooltipText = disabledState.reason
                    ? `${meta.shortLabel} — ${disabledState.reason}`
                    : isCompanion
                      ? `${meta.shortLabel} (split companion — click to swap)`
                      : canPairTab
                        ? `${meta.shortLabel} (Alt+Click to split)`
                        : meta.shortLabel;

                  const trigger = (
                    <TabsTrigger
                      aria-disabled={disabledState.disabled || undefined}
                      aria-label={meta.shortLabel}
                      className="fm-viewport-tabs__trigger"
                      data-companion={isCompanion || undefined}
                      data-domain={meta.domain}
                      data-overflowed={isOverflowed ? "true" : undefined}
                      data-viewport-tab-id={module.id}
                      onAuxClick={
                        canSplitTab
                          ? (event) => {
                              if (event.button !== 1) return;
                              event.preventDefault();
                              if (canPairTab) {
                                handleOpenSplit(splitPlacement, module.id);
                              }
                            }
                          : undefined
                      }
                      onClick={(event) => {
                        if (disabledState.disabled) {
                          event.preventDefault();
                          event.stopPropagation();
                          return;
                        }
                        if (!canSplitTab || !event.altKey) return;
                        event.preventDefault();
                        event.stopPropagation();
                        if (canPairTab) {
                          handleOpenSplit(splitPlacement, module.id);
                        }
                      }}
                      onMouseDown={
                        canSplitTab
                          ? (event) => {
                              if (
                                event.button === 1 ||
                                (event.altKey && event.button === 0)
                              ) {
                                event.preventDefault();
                              }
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
                  );

                  if (!canSplitTab) {
                    return (
                      <Tooltip key={module.id}>
                        <TooltipTrigger asChild>{trigger}</TooltipTrigger>
                        <TooltipContent side="bottom">
                          {tooltipText}
                        </TooltipContent>
                      </Tooltip>
                    );
                  }

                  return (
                    <ContextMenu key={module.id}>
                      <Tooltip>
                        <ContextMenuTrigger asChild>
                          <TooltipTrigger asChild>{trigger}</TooltipTrigger>
                        </ContextMenuTrigger>
                        <TooltipContent side="bottom">
                          {tooltipText}
                        </TooltipContent>
                      </Tooltip>
                      <ContextMenuContent>
                        <ContextMenuItem
                          disabled={isActivePrimary || !canPairTab}
                          onSelect={() => handleOpenSplit("beside", module.id)}
                        >
                          Open in split right
                        </ContextMenuItem>
                        <ContextMenuItem
                          disabled={isActivePrimary || !canPairTab}
                          onSelect={() => handleOpenSplit("below", module.id)}
                        >
                          Open in split down
                        </ContextMenuItem>
                        {isSplit ? (
                          <>
                            <ContextMenuSeparator />
                            <ContextMenuItem
                              onSelect={() => setViewportCompanion(null)}
                            >
                              Close split
                            </ContextMenuItem>
                          </>
                        ) : null}
                      </ContextMenuContent>
                    </ContextMenu>
                  );
                })}
              </TabsList>

              {overflowedModules.length > 0 ? (() => {
                const activeInOverflow = overflowedModules.find(
                  (m) => m.id === activeModule.id,
                );
                const activeOverflowMeta = activeInOverflow
                  ? resolveViewportTabDisplayMeta(
                      activeInOverflow.id,
                      activeInOverflow.title,
                    )
                  : null;
                return (
                <DropdownMenu>
                  <DropdownMenuTrigger asChild>
                    <button
                      aria-label={
                        activeOverflowMeta
                          ? `More viewport tabs (active: ${activeOverflowMeta.shortLabel})`
                          : "More viewport tabs"
                      }
                      className="fm-viewport-tabs__overflow-btn"
                      data-has-active={activeOverflowMeta ? "true" : undefined}
                      data-viewport-overflow-menu="true"
                      type="button"
                    >
                      {activeOverflowMeta ? (
                        <span>{activeOverflowMeta.compactLabel}</span>
                      ) : null}
                      <MoreHorizontal aria-hidden="true" size={15} />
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
                );
              })() : null}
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
            ) : allowLiveSplit && companionCandidates.length > 0 ? (
              <ViewportSplitControls
                activeModule={activeModule}
                companionCandidates={companionCandidates}
                companionModule={companionModule}
                isReversed={isReversed}
                isSplit={isSplit}
                splitPlacement={splitPlacement}
                splitPresets={splitPresets}
                onApplyPreset={applySplitPreset}
                onCloseSplit={() => setViewportCompanion(null)}
                onOpenSplit={handleOpenSplit}
                onSwapSplit={() => swapViewportSplit()}
              />
            ) : null}
          </TooltipProvider>
        </PanelChrome>

        {/* Keep ResizablePanelGroup in native visual order (slot 0 = left/top,
            slot 1 = right/bottom) so pointer drag and arrow keys never invert,
            while portaling each visible MountedModule from one stable keyed
            list so toggling split, swapping, or closing primary never remounts
            WebGL (ADR 0070, ADR 0091). */}
        <div
          className="fm-viewport-tabs__surface"
          data-surface-motion={userSwitched || undefined}
        >
          <ResizablePanelGroup
            autoSaveId={
              isSplit
                ? `fullmag.viewport-main.split.${splitPlacement}`
                : undefined
            }
            className="fm-viewport-tabs__split-group"
            data-placement={isSplit ? splitPlacement : undefined}
            data-reversed={isReversed ? "true" : undefined}
            data-split={isSplit ? "true" : undefined}
            direction={
              isSplit && splitPlacement === "below" ? "vertical" : "horizontal"
            }
            panelCount={isSplit ? 2 : 1}
            panelIds={isSplit ? SLOT_PANEL_IDS_SPLIT : SLOT_PANEL_IDS_SINGLE}
          >
            <ResizablePanel
              className="fm-viewport-tabs__panel"
              id="viewport-main:slot-0"
              minSize="25%"
            >
              <div
                className="fm-viewport-tabs__pane"
                data-pane={slot0.pane}
                data-pane-focused={
                  isSplit && focusedCenterPane === slot0.pane
                    ? "true"
                    : undefined
                }
                data-slot-index="0"
                data-slot-module-id={slot0.module.id}
                data-split={isSplit ? "true" : undefined}
                onFocusCapture={
                  isSplit
                    ? () => setFocusedCenterPane(slot0.pane)
                    : undefined
                }
                onPointerDown={
                  isSplit
                    ? () => setFocusedCenterPane(slot0.pane)
                    : undefined
                }
              >
                {renderPaneHeader(slot0)}
                <div
                  className="fm-viewport-tabs__pane-body"
                  data-slot-body="0"
                  ref={slot0BodyRef}
                >
                  {!isClient ? (
                    <MountedModule
                      key={slot0.module.id}
                      kernel={kernel}
                      manifest={slot0.module}
                      slotId="viewport-main"
                    />
                  ) : null}
                </div>
              </div>
            </ResizablePanel>
            {isSplit && slot1 ? (
              <ResizableHandle
                aria-label={
                  splitPlacement === "below"
                    ? `Resize ${activeDisplayMeta.shortLabel} and ${companionDisplayMeta?.shortLabel ?? companionModule?.title ?? "split"} vertically`
                    : `Resize ${activeDisplayMeta.shortLabel} and ${companionDisplayMeta?.shortLabel ?? companionModule?.title ?? "split"} horizontally`
                }
                className={
                  splitPlacement === "below"
                    ? "fm-viewport-tabs__split-handle fm-resize-handle--horizontal"
                    : "fm-viewport-tabs__split-handle fm-resize-handle--vertical"
                }
              />
            ) : null}
            {isSplit && slot1 ? (
              <ResizablePanel
                className="fm-viewport-tabs__panel"
                defaultSize="50%"
                id="viewport-main:slot-1"
                minSize="25%"
              >
                <div
                  className="fm-viewport-tabs__pane"
                  data-pane={slot1.pane}
                  data-pane-focused={
                    focusedCenterPane === slot1.pane ? "true" : undefined
                  }
                  data-slot-index="1"
                  data-slot-module-id={slot1.module.id}
                  data-split="true"
                  onFocusCapture={() => setFocusedCenterPane(slot1.pane)}
                  onPointerDown={() => setFocusedCenterPane(slot1.pane)}
                >
                  {renderPaneHeader(slot1)}
                  <div
                    className="fm-viewport-tabs__pane-body"
                    data-slot-body="1"
                    ref={slot1BodyRef}
                  >
                    {!isClient ? (
                      <MountedModule
                        key={slot1.module.id}
                        kernel={kernel}
                        manifest={slot1.module}
                        slotId="viewport-main"
                      />
                    ) : null}
                  </div>
                </div>
              </ResizablePanel>
            ) : null}
          </ResizablePanelGroup>

          {isClient
            ? mountedPortalEntries.map((entry) => {
                const host = portalHosts[entry.module.id];
                if (!host) return null;
                return (
                  <Fragment key={entry.module.id}>
                    {createPortal(
                      <div
                        className="fm-viewport-tabs__portal-inner"
                        onFocusCapture={
                          isSplit
                            ? () => setFocusedCenterPane(entry.pane)
                            : undefined
                        }
                        onPointerDown={
                          isSplit
                            ? () => setFocusedCenterPane(entry.pane)
                            : undefined
                        }
                      >
                        <MountedModule
                          kernel={kernel}
                          manifest={entry.module}
                          slotId="viewport-main"
                        />
                      </div>,
                      host,
                    )}
                  </Fragment>
                );
              })
            : null}
        </div>
      </Tabs>
    </section>
  );
}
