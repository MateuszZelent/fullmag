"use client";

import {
  Activity,
  ArrowLeftRight,
  Box,
  ChartSpline,
  ChevronDown,
  Columns2,
  Grid3x3,
  LayoutGrid,
  Rows2,
  Square,
  X,
  type LucideIcon,
} from "lucide-react";
import {
  Fragment,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { createPortal } from "react-dom";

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
import { selectActiveViewportModule } from "./ViewportTabHost.model";

/* Center surfaces use the same icon rail language as the side rails
   (specs/frontend-v2/10 §1a); unknown surfaces fall back to a grid glyph. */
const VIEWPORT_SURFACE_ICONS: Record<string, LucideIcon> = {
  "analysis-plots": ChartSpline,
  "field-map": Grid3x3,
  "live-charts": Activity,
  "viewport-3d": Box,
};

const SLOT_PANEL_IDS_SINGLE = ["viewport-main:slot-0"] as const;
const SLOT_PANEL_IDS_SPLIT = [
  "viewport-main:slot-0",
  "viewport-main:slot-1",
] as const;

const EMPTY_PORTAL_HOSTS: Readonly<Record<ModuleId, HTMLDivElement>> = {};

/**
 * Owns one persistent portal host DOM container per currently visible center
 * module so React's `createPortal(child, containerInfo)` never sees its
 * `containerInfo` change when modules move between visual slot 0 and slot 1
 * (on Swap, orientation change, or closing primary in `Analysis | 3D`).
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
  onFocusPane: () => void;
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
  onFocusPane,
  onSelectModule,
  pane,
  splitPlacement,
}: ViewportPaneHeaderProps) {
  const Icon = VIEWPORT_SURFACE_ICONS[module.id] ?? LayoutGrid;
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
      onClick={onFocusPane}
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
            <span className="fm-viewport-tabs__pane-title">{module.title}</span>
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
            return (
              <DropdownMenuItem
                key={candidate.id}
                data-pane-option={candidate.id}
                onSelect={() => onSelectModule(candidate.id)}
              >
                <CandidateIcon aria-hidden="true" size={14} strokeWidth={1.75} />
                <span>{candidate.title}</span>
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

export function ViewportTabHost({ savedOnly = false }: { savedOnly?: boolean }) {
  const kernel = useKernel();
  const modules = useMemo(
    () =>
      kernel.modules.forSlot("viewport-main").filter(
        (module) =>
          !savedOnly || module.id === "viewport-3d" || module.id === "field-map",
      ),
    [kernel.modules, savedOnly],
  );
  const moduleIds = useMemo(
    () => modules.map((module) => module.id),
    [modules],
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
  const slot0BodyRef = useRef<HTMLDivElement | null>(null);
  const slot1BodyRef = useRef<HTMLDivElement | null>(null);

  const activeModule = selectActiveViewportModule(modules, activeModuleId);
  const companionModule =
    !savedOnly && companion && companion.moduleId !== activeModule?.id
      ? modules.find((module) => module.id === companion.moduleId) ?? null
      : null;
  const isSplit = Boolean(companionModule && companion);
  const splitPlacement: ViewportCompanionPlacement =
    companion?.placement ?? "beside";
  const isReversed = Boolean(isSplit && companion?.reversed);
  const focusedTabId =
    isSplit && focusedCenterPane === "companion" && companionModule
      ? companionModule.id
      : activeModule?.id ?? "";
  const companionCandidates = useMemo(
    () =>
      activeModule
        ? modules.filter((candidate) => candidate.id !== activeModule.id)
        : [],
    [activeModule, modules],
  );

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

  useEffect(() => {
    if (activeModule && activeModule.id !== activeModuleId) {
      setActiveViewportMainModule(activeModule.id);
    }
  }, [activeModule, activeModuleId, setActiveViewportMainModule]);

  useLayoutEffect(() => {
    if (typeof document === "undefined") return;
    portalStore.sync(
      slot0ModuleId,
      slot0BodyRef.current,
      slot1ModuleId,
      slot1BodyRef.current,
    );
  }, [portalStore, slot0ModuleId, slot1ModuleId, isSplit]);

  useEffect(() => () => portalStore.dispose(), [portalStore]);

  if (!activeModule || !slot0) {
    return (
      <section className="fm-slot" data-slot-id="viewport-main">
        <div className="fm-slot__empty">No module mounted</div>
      </section>
    );
  }

  const isClient = typeof document !== "undefined";

  function renderPaneHeader(assignment: VisualPaneAssignment) {
    if (!isSplit || !companionModule) return null;
    const isPrimaryPane = assignment.pane === "primary";
    return (
      <ViewportPaneHeader
        closeAriaLabel={
          isPrimaryPane
            ? `Close ${assignment.module.title} pane`
            : `Close ${assignment.module.title} split view`
        }
        focused={focusedCenterPane === assignment.pane}
        module={assignment.module}
        modules={modules}
        pane={assignment.pane}
        splitPlacement={splitPlacement}
        onClose={() => {
          if (isPrimaryPane) {
            setUserSwitched(true);
            setActiveViewportMainModule(companionModule.id);
          } else {
            setViewportCompanion(null);
          }
        }}
        onFlipOrientation={() => toggleViewportSplitPlacement()}
        onFocusPane={() => setFocusedCenterPane(assignment.pane)}
        onSelectModule={(targetId) => {
          setUserSwitched(true);
          setFocusedCenterPane(assignment.pane);
          selectCenterTabForFocusedPane(targetId);
        }}
      />
    );
  }

  return (
    <section
      className="fm-slot fm-viewport-tabs"
      data-active-module-id={activeModule.id}
      data-companion-module-id={companionModule?.id}
      data-focused-pane={isSplit ? focusedCenterPane : undefined}
      data-slot-id="viewport-main"
    >
      <Tabs
        className="fm-viewport-tabs__root"
        onValueChange={(moduleId) => {
          setUserSwitched(true);
          selectCenterTabForFocusedPane(moduleId);
        }}
        value={focusedTabId}
      >
        <PanelChrome className="fm-viewport-tabs__bar">
          <TooltipProvider delayDuration={300}>
            <TabsList
              aria-label="Viewport surfaces"
              className="fm-viewport-tabs__list"
            >
              {modules.map((module) => {
                const Icon = VIEWPORT_SURFACE_ICONS[module.id] ?? LayoutGrid;
                const isActivePrimary = module.id === activeModule.id;
                const trigger = (
                  <TabsTrigger
                    aria-label={module.title}
                    className="fm-viewport-tabs__trigger"
                    data-companion={
                      module.id === companionModule?.id || undefined
                    }
                    onAuxClick={(event) => {
                      if (savedOnly || event.button !== 1) return;
                      event.preventDefault();
                      if (!isActivePrimary) {
                        setUserSwitched(true);
                        openCenterSplit(
                          companion?.placement ?? "beside",
                          module.id,
                          moduleIds,
                        );
                      }
                    }}
                    onClick={(event) => {
                      if (savedOnly || !event.altKey) return;
                      event.preventDefault();
                      event.stopPropagation();
                      if (!isActivePrimary) {
                        setUserSwitched(true);
                        openCenterSplit(
                          companion?.placement ?? "beside",
                          module.id,
                          moduleIds,
                        );
                      }
                    }}
                    onMouseDown={(event) => {
                      if (savedOnly) return;
                      if (
                        event.button === 1 ||
                        (event.altKey && event.button === 0)
                      ) {
                        event.preventDefault();
                      }
                    }}
                    value={module.id}
                  >
                    <Icon
                      aria-hidden="true"
                      data-icon
                      size={18}
                      strokeWidth={1.75}
                    />
                    <span className="sr-only">{module.title}</span>
                  </TabsTrigger>
                );

                if (savedOnly) {
                  return (
                    <Tooltip key={module.id}>
                      <TooltipTrigger asChild>{trigger}</TooltipTrigger>
                      <TooltipContent side="bottom">{module.title}</TooltipContent>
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
                        {`${module.title} (Alt+Click to split)`}
                      </TooltipContent>
                    </Tooltip>
                    <ContextMenuContent>
                      <ContextMenuItem
                        disabled={isActivePrimary}
                        onSelect={() => {
                          setUserSwitched(true);
                          openCenterSplit("beside", module.id, moduleIds);
                        }}
                      >
                        Open in split right
                      </ContextMenuItem>
                      <ContextMenuItem
                        disabled={isActivePrimary}
                        onSelect={() => {
                          setUserSwitched(true);
                          openCenterSplit("below", module.id, moduleIds);
                        }}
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

            {!savedOnly && modules.length > 1 ? (
              <div
                aria-label="Split view controls"
                className="fm-viewport-tabs__split-controls"
                role="group"
              >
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
                      onClick={() => setViewportCompanion(null)}
                    >
                      <Square
                        aria-hidden="true"
                        data-icon
                        size={14}
                        strokeWidth={1.75}
                      />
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
                      data-active={
                        (isSplit && splitPlacement === "beside") || undefined
                      }
                      size="icon"
                      type="button"
                      variant="ghost"
                      onClick={() => {
                        setUserSwitched(true);
                        openCenterSplit("beside", undefined, moduleIds);
                      }}
                    >
                      <Columns2
                        aria-hidden="true"
                        data-icon
                        size={14}
                        strokeWidth={1.75}
                      />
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
                      data-active={
                        (isSplit && splitPlacement === "below") || undefined
                      }
                      size="icon"
                      type="button"
                      variant="ghost"
                      onClick={() => {
                        setUserSwitched(true);
                        openCenterSplit("below", undefined, moduleIds);
                      }}
                    >
                      <Rows2
                        aria-hidden="true"
                        data-icon
                        size={14}
                        strokeWidth={1.75}
                      />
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
                        onClick={() => swapViewportSplit()}
                      >
                        <ArrowLeftRight
                          aria-hidden="true"
                          data-icon
                          size={14}
                          strokeWidth={1.75}
                        />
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
                    <ArrowLeftRight
                      aria-hidden="true"
                      data-icon
                      size={14}
                      strokeWidth={1.75}
                    />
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
                        {companionModule ? companionModule.title : "Split with…"}
                      </span>
                      <ChevronDown aria-hidden="true" data-icon="inline-end" size={13} />
                    </Button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="end">
                    {companionCandidates.map((candidate) => {
                      const CandidateIcon =
                        VIEWPORT_SURFACE_ICONS[candidate.id] ?? LayoutGrid;
                      return (
                        <DropdownMenuItem
                          key={candidate.id}
                          data-companion-option={candidate.id}
                          onSelect={() => {
                            setUserSwitched(true);
                            openCenterSplit(
                              companion?.placement ?? "beside",
                              candidate.id,
                              moduleIds,
                            );
                          }}
                        >
                          <CandidateIcon
                            aria-hidden="true"
                            size={14}
                            strokeWidth={1.75}
                          />
                          <span>{candidate.title}</span>
                        </DropdownMenuItem>
                      );
                    })}
                  </DropdownMenuContent>
                </DropdownMenu>
              </div>
            ) : null}
          </TooltipProvider>
        </PanelChrome>

        {/* Keep ResizablePanelGroup in native visual order (slot 0 = left/top,
            slot 1 = right/bottom) so pointer drag and arrow keys never invert,
            while portaling each visible MountedModule from one stable keyed
            list so toggling split, swapping, or closing primary never remounts
            WebGL (ADR 0070, ADR 0090). */}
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
