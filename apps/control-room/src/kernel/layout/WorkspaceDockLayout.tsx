"use client";

import {
  Fragment,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
} from "react";
import type {
  GroupImperativeHandle,
  Layout,
  PanelImperativeHandle,
} from "react-resizable-panels";
import { GripVertical } from "lucide-react";

import { useLiveChartsUiSelector } from "@/modules/live-charts/public";
import { Button } from "@/shared/ui/Button";
import { PanelChrome, PanelFrame } from "@/shared/ui/PanelFrame";
import {
  readPanelFramePreference,
  type PanelMode,
} from "@/shared/ui/panelFramePreferences";
import {
  readStoredPanelLayout,
  ResizableHandle,
  ResizablePanel,
  ResizablePanelGroup,
} from "@/shared/ui/Resizable";
import { SortableList } from "@/shared/ui/Sortable";
import { SortableItem } from "@/shared/ui/Sortable.presentation";

import { useKernel } from "../KernelContext";
import { workspaceNavigation } from "./workspaceNavigation";
import { AnalyzeLeftPanelHost } from "./AnalyzeLeftPanelHost";
import { useAnalyzeShellState } from "./analyzeShellState";
import { useBottomDockExpanded } from "./bottomDockPreference";
import {
  DEFAULT_WORKSPACE_LAYOUT,
  moveWorkspaceColumn,
  restoreWorkspaceLayout,
  serializeWorkspaceLayout,
  WORKSPACE_LAYOUT_RESTORED_EVENT,
  WORKSPACE_LAYOUT_STORAGE_KEY,
  type WorkspaceColumnLayout,
} from "./layoutModel";
import { LiveChartsLeftPanelHost } from "./LiveChartsLeftPanelHost";
import { SlotHost } from "./SlotHost";
import { useLayoutSelector } from "./useLayout";
import { ViewportTabHost } from "./ViewportTabHost";
import {
  isAnalyzeViewportModule,
  isLiveChartsViewportModule,
} from "./ViewportTabHost.model";
import { useWorkspaceSessionMode } from "./WorkspaceContentScope";
import { workspaceSurfaceForViewportModule } from "./workspaceSessionMode";
import { WorkspaceSideRail } from "./WorkspaceSideRail";

const BOTTOM_DOCK_LAYOUT_AUTO_SAVE_ID = "fullmag-workspace-main:retained-v1";
const BOTTOM_DOCK_MIN_RESTORED_PERCENT = 10;

/**
 * Earlier versions persisted a folded (42px, ~4-5%) or hidden (0%) ratio into
 * `fullmag-workspace-main:retained-v1`. Drop any such poisoned entry before the
 * vertical `ResizablePanelGroup` mounts so expanding opens to the default split.
 */
function sanitizeStoredBottomDockLayout(): void {
  if (typeof window === "undefined") return;
  try {
    const raw = window.localStorage.getItem(BOTTOM_DOCK_LAYOUT_AUTO_SAVE_ID);
    if (!raw) return;
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return;
    }
    const bottom = (parsed as Record<string, unknown>)["panel-bottom"];
    if (
      typeof bottom === "number" &&
      Number.isFinite(bottom) &&
      bottom < BOTTOM_DOCK_MIN_RESTORED_PERCENT
    ) {
      window.localStorage.removeItem(BOTTOM_DOCK_LAYOUT_AUTO_SAVE_ID);
    }
  } catch {
    /* Storage is optional. */
  }
}

interface SortableWorkspaceColumnProps {
  column: WorkspaceColumnLayout;
  showAnalyzeLeftPanel: boolean;
  showLiveChartsLeftPanel: boolean;
}

interface WorkspaceDockState {
  layout: typeof DEFAULT_WORKSPACE_LAYOUT;
  restored: boolean;
}

function WorkspaceColumnContent({
  showAnalyzeLeftPanel,
  showLiveChartsLeftPanel,
  slotId,
}: {
  showAnalyzeLeftPanel: boolean;
  showLiveChartsLeftPanel: boolean;
  slotId: WorkspaceColumnLayout["slotId"];
}) {
  if (slotId === "viewport-main") {
    return <ViewportTabHost />;
  }
  if (slotId === "panel-left") {
    // Keep ExplorerModule mounted (hidden + inert) when an Analyze plugin's
    // LeftPanel or the Live Charts Data Explorer is active so Model Builder /
    // Jobs / Diagnostics / Errors preserve expand/scroll state across transitions.
    const hideExplorerSlot = showAnalyzeLeftPanel || showLiveChartsLeftPanel;
    return (
      <>
        {showAnalyzeLeftPanel ? <AnalyzeLeftPanelHost /> : null}
        {showLiveChartsLeftPanel ? <LiveChartsLeftPanelHost /> : null}
        <div
          className="fm-workspace-left-slot-layer"
          hidden={hideExplorerSlot}
          inert={hideExplorerSlot ? true : undefined}
        >
          <SlotHost slotId="panel-left" />
        </div>
      </>
    );
  }
  return <SlotHost slotId={slotId} />;
}

function persistWorkspaceLayout(layout: typeof DEFAULT_WORKSPACE_LAYOUT): void {
  try {
    window.localStorage.setItem(
      WORKSPACE_LAYOUT_STORAGE_KEY,
      serializeWorkspaceLayout(layout),
    );
  } catch {
    return;
  }
}

function SortableWorkspaceColumn({
  column,
  showAnalyzeLeftPanel,
  showLiveChartsLeftPanel,
  visible,
  mode,
  changeMode,
  onHide,
  onMove,
}: SortableWorkspaceColumnProps & {
  visible: boolean;
  mode: PanelMode;
  changeMode: (id: string, mode: PanelMode) => void;
  onHide?: () => void;
  onMove: (direction: -1 | 1) => void;
}) {
  const nav = workspaceNavigation(useKernel());
  const restoringTree = useSyncExternalStore(
    nav.subscribe, () => nav.getSnapshot().restore !== null, () => false,
  );
  const onModeChange = useCallback(
    (nextMode: PanelMode) => changeMode(column.slotId, nextMode),
    [column.slotId, changeMode],
  );
  const title =
    column.slotId === "panel-left"
      ? showAnalyzeLeftPanel
        ? "Analyze"
        : showLiveChartsLeftPanel
          ? "Live Charts"
          : column.label
      : column.label;
  return (
    <SortableItem id={column.slotId}>
      {({ attributes, isDragging, listeners, setNodeRef, style }) => (
        <div
          ref={setNodeRef}
          className="fm-dock-column"
          data-dragging={isDragging}
          style={style}
        >
          <PanelFrame
            id={column.slotId}
            title={title}
            visible={visible}
            mode={mode}
            floatable={column.slotId !== "viewport-main"}
            suspendWhenHidden={column.slotId !== "panel-right" && !(restoringTree && column.slotId === "panel-left")}
            onModeChange={onModeChange}
            onHide={onHide}
            onMove={onMove}
            dockHandle={
              <Button
                className="fm-panel-move"
                size="icon"
                variant="ghost"
                aria-label={`Move ${title} panel`}
                {...attributes}
                {...listeners}
              >
                <GripVertical size={14} aria-hidden="true" />
              </Button>
            }
          >
            {column.slotId === "viewport-aux" ? (
              <PanelChrome>
                <span className="fm-panel-chrome__title">{column.label}</span>
              </PanelChrome>
            ) : null}
            <WorkspaceColumnContent
              showAnalyzeLeftPanel={showAnalyzeLeftPanel}
              showLiveChartsLeftPanel={showLiveChartsLeftPanel}
              slotId={column.slotId}
            />
          </PanelFrame>
        </div>
      )}
    </SortableItem>
  );
}

/**
 * Unified workspace dock layout shared across all 4 `workspaceSessionMode`s
 * (`live-session`, `empty-session`, `project-readonly`, `standalone-folder`).
 * Always renders left & right contextual `WorkspaceSideRail`s, `ViewportTabHost`,
 * `Inspector`, and the bottom diagnostics dock.
 */
export function WorkspaceDockLayout() {
  const kernel = useKernel();
  const sessionMode = useWorkspaceSessionMode();
  const panelVisible = useLayoutSelector((layout) => layout.panelVisible);
  const activeViewportId = useLayoutSelector(
    (layout) => layout.activeViewportMainModuleId,
  );
  const leftDrawerView = useAnalyzeShellState((s) => s.leftDrawerView);
  const liveChartsLeftDrawerMode = useLiveChartsUiSelector(
    (s) => s.leftDrawerMode,
  );
  const isAnalyze = isAnalyzeViewportModule(activeViewportId);
  const isLiveCharts = isLiveChartsViewportModule(activeViewportId);
  const showAnalyzeLeftPanel = isAnalyze && leftDrawerView !== "explorer";
  const showLiveChartsLeftPanel =
    isLiveCharts && liveChartsLeftDrawerMode === "live-charts";
  const surfaceTone = workspaceSurfaceForViewportModule(activeViewportId);

  const bottomDockExpanded = useBottomDockExpanded();
  const hasAuxViewportModule =
    sessionMode === "live-session" &&
    kernel.modules.forSlot("viewport-aux").length > 0;
  const [dockState, setDockState] = useState<WorkspaceDockState>({
    layout: DEFAULT_WORKSPACE_LAYOUT,
    restored: false,
  });
  const [panelModes, setPanelModes] = useState<Record<string, PanelMode>>({});
  const panels = useRef<Record<string, PanelImperativeHandle | null>>({});
  const columnGroup = useRef<GroupImperativeHandle | null>(null);
  // Docked and visible, but folded to its header like the collapsed ribbon.
  const bottomDockFolded =
    panelVisible.bottom &&
    !bottomDockExpanded &&
    (panelModes["panel-bottom"] ?? "docked") === "docked";

  // Narrow windows give the content the width: side panels collapse to their
  // rails at or below 768 px and come back as they were when the window widens.
  // A rail icon still opens a panel docked in a narrow window.
  const narrowRestore = useRef<{ left: boolean; right: boolean; layout?: Layout } | null>(null);
  const pendingWideLayout = useRef<Layout | undefined>(undefined);
  useEffect(() => {
    if (typeof window.matchMedia !== "function") return;
    const query = window.matchMedia("(max-width: 768px)");
    const apply = () => {
      const visibleNow = kernel.layout.get().panelVisible;
      if (query.matches && narrowRestore.current === null) {
        narrowRestore.current = {
          left: visibleNow.left,
          right: visibleNow.right,
          layout: columnGroup.current?.getLayout(),
        };
        kernel.layout.setPanelVisible("left", false);
        kernel.layout.setPanelVisible("right", false);
      } else if (!query.matches && narrowRestore.current !== null) {
        const previous = narrowRestore.current;
        narrowRestore.current = null;
        pendingWideLayout.current = previous.layout;
        kernel.layout.setPanelVisible("left", previous.left);
        kernel.layout.setPanelVisible("right", previous.right);
      }
    };
    apply();
    query.addEventListener("change", apply);
    return () => query.removeEventListener("change", apply);
  }, [kernel]);

  useEffect(() => {
    const restore = (event?: Event) => {
      sanitizeStoredBottomDockLayout();
      let layout = DEFAULT_WORKSPACE_LAYOUT;
      try {
        layout = restoreWorkspaceLayout(
          localStorage.getItem(WORKSPACE_LAYOUT_STORAGE_KEY),
        );
      } catch {
        /* Storage is optional. */
      }
      setDockState({ layout, restored: true });
      setPanelModes(
        event
          ? {}
          : Object.fromEntries(
              [...layout.columns.map((column) => column.slotId), "panel-bottom"].map(
                (id) => [id, readPanelFramePreference(id).mode],
              ),
            ),
      );
    };
    restore();
    window.addEventListener(WORKSPACE_LAYOUT_RESTORED_EVENT, restore);
    return () => {
      window.removeEventListener(WORKSPACE_LAYOUT_RESTORED_EVENT, restore);
    };
  }, []);

  useEffect(() => {
    if (dockState.restored) persistWorkspaceLayout(dockState.layout);
  }, [dockState]);

  const changeMode = useCallback((id: string, mode: PanelMode) => {
    setPanelModes((previous) =>
      previous[id] === mode ? previous : { ...previous, [id]: mode },
    );
  }, []);
  const changeBottomMode = useCallback(
    (mode: PanelMode) => changeMode("panel-bottom", mode),
    [changeMode],
  );
  const visible = useCallback(
    (id: string) =>
      id === "panel-left"
        ? panelVisible.left
        : id === "panel-right"
          ? panelVisible.right
          : true,
    [panelVisible.left, panelVisible.right],
  );
  const dockedPanels = useMemo<Record<string, boolean>>(
    () => ({
      ...Object.fromEntries(
        dockState.layout.columns.map(({ slotId }) => [
          slotId,
          visible(slotId) &&
            (slotId === "viewport-main" ||
              (panelModes[slotId] ?? "docked") === "docked"),
        ]),
      ),
      "panel-bottom":
        panelVisible.bottom &&
        bottomDockExpanded &&
        (panelModes["panel-bottom"] ?? "docked") === "docked",
    }),
    [
      bottomDockExpanded,
      dockState.layout.columns,
      panelModes,
      panelVisible.bottom,
      visible,
    ],
  );
  const bottomDockHidden = !dockedPanels["panel-bottom"] && !bottomDockFolded;
  const resetInspectorWidth = useCallback(() => {
    if (surfaceTone === "analyze") {
      panels.current["panel-right"]?.resize("22%");
      return;
    }
    const initial = DEFAULT_WORKSPACE_LAYOUT.columns.find(
      (column) => column.slotId === "panel-right",
    );
    if (initial) panels.current["panel-right"]?.resize(initial.defaultSize);
  }, [surfaceTone]);

  useEffect(() => {
    const group = columnGroup.current;
    const currentLayout = group?.getLayout();
    const savedLayout = pendingWideLayout.current;
    if (group && currentLayout && savedLayout && narrowRestore.current === null) {
      pendingWideLayout.current = undefined;
      const panelIds = Object.keys(currentLayout);
      if (panelIds.length === Object.keys(savedLayout).length && panelIds.every(id => id in savedLayout)) {
        group.setLayout(savedLayout);
      }
    }

    const hideNarrowSides = group && currentLayout &&
      "panel-left" in currentLayout && "panel-right" in currentLayout && "viewport-main" in currentLayout &&
      narrowRestore.current !== null && !dockedPanels["panel-left"] && !dockedPanels["panel-right"];
    if (hideNarrowSides) {
      const sideSize = currentLayout["panel-left"] + currentLayout["panel-right"];
      if (sideSize > 0) {
        // Apply both collapses together so the remaining panel minimums can fit.
        group.setLayout({
          ...currentLayout,
          "panel-left": 0,
          "panel-right": 0,
          "viewport-main": currentLayout["viewport-main"] + sideSize,
        });
      }
    }

    for (const [id, panel] of Object.entries(panels.current)) {
      if (!panel || dockedPanels[id] === undefined) continue;
      // Folded (42px) and hidden (0px) bottom dock heights are pinned via
      // data-folded / data-dock-hidden CSS flex rules so react-resizable-panels
      // keeps the user's expanded split ratio intact without resize/restore races.
      if (id === "panel-bottom") continue;
      if (hideNarrowSides && (id === "panel-left" || id === "panel-right")) continue;
      if (dockedPanels[id]) {
        if (panel.isCollapsed()) panel.expand();
      } else if (!panel.isCollapsed()) {
        panel.collapse();
      }
    }
  }, [dockedPanels, dockState.restored]);

  const columns = useMemo(
    () => dockState.layout.columns.filter(
      (column) => column.slotId !== "viewport-aux" || hasAuxViewportModule,
    ),
    [dockState.layout.columns, hasAuxViewportModule],
  );
  const columnLayoutKey = `fullmag-workspace-columns:${surfaceTone === "analyze" ? "analyze-v1" : "retained-v1"}:${columns.map((column) => column.slotId).join("|")}`;
  // A wider default Inspector can shorten the body and clamp scrollTop before
  // the group's imperative layout restoration takes effect.
  const initialColumnLayout = useMemo(
    () => dockState.restored
      ? readStoredPanelLayout(columnLayoutKey, columns.length, columns.map((column) => column.slotId))?.layout
      : undefined,
    [columnLayoutKey, columns, dockState.restored],
  );
  const move = (id: string, direction: -1 | 1) => {
    const index = columns.findIndex((column) => column.slotId === id);
    const neighbour = columns[index + direction];
    if (neighbour) {
      setDockState((current) => ({
        ...current,
        layout: moveWorkspaceColumn(current.layout, id, neighbour.slotId),
      }));
    }
  };

  const surfaceStyle = {
    "--fm-workspace-surface": surfaceTone,
  } as CSSProperties;

  if (!dockState.restored) {
    return (
      <div
        className="fm-workspace-body"
        data-dock-hydration-pending="true"
        data-workspace-session-mode={sessionMode}
        data-workspace-surface={surfaceTone}
        id="fm-main-content"
        style={surfaceStyle}
        tabIndex={-1}
      >
        {columns.map((column) =>
          visible(column.slotId) ? (
            <div key={column.slotId} className="fm-dock-column">
              <section
                className="fm-slot"
                data-slot-id={column.slotId}
                aria-label={column.label}
                aria-busy="true"
              />
            </div>
          ) : null,
        )}
        {panelVisible.bottom ? (
          <div className="fm-workspace-bottom-panel">
            <section
              className="fm-slot"
              data-slot-id="panel-bottom"
              aria-label="Diagnostics"
              aria-busy="true"
            />
          </div>
        ) : null}
      </div>
    );
  }

  return (
    <div
      className="fm-workspace-body"
      data-workspace-session-mode={sessionMode}
      data-workspace-surface={surfaceTone}
      id="fm-main-content"
      style={surfaceStyle}
      tabIndex={-1}
    >
      <ResizablePanelGroup
        autoSaveId={BOTTOM_DOCK_LAYOUT_AUTO_SAVE_ID}
        direction="vertical"
        panelCount={2}
      >
        <ResizablePanel id="workspace-main" minSize="160px">
          <div className="fm-workspace-main-row">
            <WorkspaceSideRail side="left" />
            <SortableList
              id="workspace-dock-columns"
              items={columns.map((column) => column.slotId)}
              onMove={(activeId, overId) =>
                setDockState((current) => ({
                  ...current,
                  layout: moveWorkspaceColumn(current.layout, activeId, overId),
                }))
              }
            >
              <ResizablePanelGroup
                autoSaveId={columnLayoutKey}
                defaultLayout={initialColumnLayout}
                direction="horizontal"
                panelCount={columns.length}
                groupRef={columnGroup}
              >
                {columns.map((column, index) => {
                  const isAnalyzeSurface = surfaceTone === "analyze";
                  const panelDefaultSize = isAnalyzeSurface
                    ? column.slotId === "panel-left"
                      ? "18%"
                      : column.slotId === "viewport-main"
                        ? "60%"
                        : column.slotId === "panel-right"
                          ? "22%"
                          : column.defaultSize
                    : column.slotId === "viewport-main" && !hasAuxViewportModule
                      ? "54%"
                      : column.defaultSize;
                  const panelMinSize =
                    column.slotId === "panel-right"
                      ? isAnalyzeSurface
                        ? "200px"
                        : "240px"
                      : column.slotId === "viewport-main"
                        ? "34%"
                        : "168px";
                  const panelMaxSize =
                    column.slotId === "panel-right"
                      ? isAnalyzeSurface
                        ? "460px"
                        : "560px"
                      : column.slotId === "panel-left"
                        ? "360px"
                        : column.maxSize;
                  const panelResizeBehavior =
                    column.slotId === "panel-right" && isAnalyzeSurface
                      ? "preserve-relative-size"
                      : column.resizeBehavior;

                  return (
                  <Fragment key={column.slotId}>
                    <ResizablePanel
                      id={column.slotId}
                      defaultSize={panelDefaultSize}
                      minSize={panelMinSize}
                      maxSize={panelMaxSize}
                      groupResizeBehavior={panelResizeBehavior}
                      collapsible
                      collapsedSize={0}
                      panelRef={(handle) => {
                        panels.current[column.slotId] = handle;
                      }}
                    >
                      <SortableWorkspaceColumn
                        column={column}
                        showAnalyzeLeftPanel={showAnalyzeLeftPanel}
                        showLiveChartsLeftPanel={showLiveChartsLeftPanel}
                        visible={visible(column.slotId)}
                        mode={panelModes[column.slotId] ?? "docked"}
                        changeMode={changeMode}
                        onHide={
                          column.slotId === "panel-left"
                            ? () => kernel.layout.setPanelVisible("left", false)
                            : column.slotId === "panel-right"
                              ? () => kernel.layout.setPanelVisible("right", false)
                              : undefined
                        }
                        onMove={(direction) => move(column.slotId, direction)}
                      />
                    </ResizablePanel>
                    {index < columns.length - 1 ? (
                      <ResizableHandle
                        className="fm-resize-handle--vertical"
                        aria-label={`Resize ${column.label} and ${columns[index + 1].label} panels`}
                        onDoubleClick={
                          column.slotId === "panel-right" ||
                          columns[index + 1].slotId === "panel-right"
                            ? resetInspectorWidth
                            : undefined
                        }
                        style={
                          dockedPanels[column.slotId] === false ||
                          dockedPanels[columns[index + 1].slotId] === false
                            ? { display: "none" }
                            : undefined
                        }
                      />
                    ) : null}
                  </Fragment>
                  );
                })}
              </ResizablePanelGroup>
            </SortableList>
            <WorkspaceSideRail side="right" />
          </div>
        </ResizablePanel>
        <ResizableHandle
          className="fm-resize-handle--horizontal"
          aria-label="Resize bottom diagnostics"
          disabled={bottomDockFolded || bottomDockHidden}
          style={bottomDockHidden ? { display: "none" } : undefined}
        />
        <ResizablePanel
          defaultSize={`${dockState.layout.bottomDockDefaultSize}%`}
          minSize="100px"
          className="fm-workspace-bottom-panel"
          data-folded={bottomDockFolded || undefined}
          data-dock-hidden={bottomDockHidden || undefined}
          id="panel-bottom"
          collapsible={false}
          style={bottomDockFolded ? { overflow: "hidden" } : undefined}
          panelRef={(handle) => {
            panels.current["panel-bottom"] = handle;
          }}
        >
          <PanelFrame
            id="panel-bottom"
            title="Diagnostics"
            visible={panelVisible.bottom}
            mode={panelModes["panel-bottom"] ?? "docked"}
            onModeChange={changeBottomMode}
            onHide={() => kernel.layout.setPanelVisible("bottom", false)}
          >
            <SlotHost slotId="panel-bottom" />
          </PanelFrame>
        </ResizablePanel>
      </ResizablePanelGroup>
      <div
        role="group"
        className="fm-panel-restore-bar"
        aria-label="Restore hidden panels"
      >
        {/* Explorer and Inspector reopen from their side rails. */}
        {!panelVisible.bottom ? (
          <Button
            data-restore-panel="panel-bottom"
            size="sm"
            variant="secondary"
            onClick={() => kernel.layout.setPanelVisible("bottom", true)}
          >
            Restore Diagnostics
          </Button>
        ) : null}
      </div>
    </div>
  );
}
