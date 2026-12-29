"use client";

import {
  Activity,
  Ban,
  Box,
  Braces,
  ChevronRight,
  Circle,
  CircleCheck,
  CircleHelp,
  CircleX,
  Clock3,
  Compass,
  Database,
  Eye,
  File,
  Folder,
  Gauge,
  History,
  Layers,
  Magnet,
  Pause,
  Play,
  Settings,
  Shield,
  SkipForward,
  Sparkles,
  Square,
  Triangle,
  TriangleAlert,
  Waves,
} from "lucide-react";
import {
  memo,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
} from "react";

import { workspaceNavigation } from "@/kernel/layout/workspaceNavigation";
import { createCommandContext } from "@/kernel/commands/commandContext";
import {
  OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
  openAnalyzeForSource,
  type OpenAnalyzeForSourceInput,
} from "@/kernel/analysis";
import type {
  CommandActiveResource,
  CommandContext,
  CommandContribution,
} from "@/kernel/commands/commandTypes";
import {
  useCommandDetailResource,
  useRuntimeCommandControlResourceData,
} from "@/kernel/resources/studyRuntimeResources";
import {
  MODEL_SCENE_PATH,
  VISUALIZATION_STATE_PATH,
} from "@/kernel/api/apiPaths";
import {
  geometryGhostVisibilityStore,
  geometryOperandGhostKey,
} from "@/kernel/visualization/geometryGhostVisibilityStore";
import { useVisualizationStateResource } from "@/kernel/visualization/useVisualizationStateResource";
import type { KernelApi, ModuleId } from "@/kernel/types";
import { CommandDetailDialog } from "@/shared/runtime/CommandDetailDialog";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuLabel,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/shared/ui/ContextMenu";

import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/shared/ui/Tooltip";

import {
  orderedSelectedObjectIds,
  selectionRoleBadgeForObject,
} from "@/kernel/selection/selectionTypes";
import { useScriptEditorState } from "@/modules/script-editor/public";
import { selectExplorerNode, selectionFromExplorerNode } from "./explorerSelection";
import { explorerStatusClassName, explorerStatusLabel } from "./explorerStatusClass";
import { cn } from "@/shared/utils/className";
import {
  setExplorerKeyboardRow,
  toggleExplorerNode,
} from "./explorerStore";
import {
  activateAndJumpToScript,
  resolveModelNodeScriptTarget,
} from "./ScriptOutlinePanel";
import type {
  ExplorerIconToken,
  ExplorerNode,
  ExplorerNodeStatus,
  ExplorerTabId,
  StageResultLink,
} from "./explorerTypes";
import { buildOpenAnalyzeInputForLink } from "./builders/modelResultsShortcuts";

const ICONS: Record<ExplorerIconToken, ReactNode> = {
  activity: <Activity size={14} />,
  box: <Box size={14} />,
  braces: <Braces size={14} />,
  circle: <Circle size={14} />,
  compass: <Compass size={14} />,
  database: <Database size={14} />,
  file: <File size={14} />,
  folder: <Folder size={14} />,
  gauge: <Gauge size={14} />,
  layers: <Layers size={14} />,
  magnet: <Magnet size={14} />,
  mesh: <Triangle size={14} />,
  play: <Play size={14} />,
  settings: <Settings size={14} />,
  shield: <Shield size={14} />,
  sparkles: <Sparkles size={14} />,
  triangle: <Triangle size={14} />,
  wave: <Waves size={14} />,
};

const STATUS_ICONS: Record<ExplorerNodeStatus, ReactNode> = {
  ready: <Circle size={12} />,
  "primitive-only": <Box size={12} />,
  "mesh-stale": <History size={12} />,
  "mesh-building": <Activity size={12} />,
  "mesh-ready": <CircleCheck size={12} />,
  "mesh-failed": <CircleX size={12} />,
  "validation-blocked": <Ban size={12} />,
  stale: <History size={12} />,
  queued: <Clock3 size={12} />,
  running: <Play size={12} />,
  paused: <Pause size={12} />,
  completed: <CircleCheck size={12} />,
  skipped: <SkipForward size={12} />,
  cancelled: <Square size={12} />,
  failed: <CircleX size={12} />,
  degraded: <TriangleAlert size={12} />,
  warning: <TriangleAlert size={12} />,
  unavailable: <CircleHelp size={12} />,
  unsupported: <Ban size={12} />,
};

const EXPLORER_ROW_HEIGHT = 28;
const EXPLORER_ROW_OVERSCAN = 8;
const EXPLORER_VIRTUALIZATION_THRESHOLD = 200;

export function resolveExplorerRevealScrollTop({
  activeNodeId,
  paddingTop = 0,
  rowHeight,
  rowIds,
  scrollTop,
  viewportHeight,
}: {
  activeNodeId: string | null;
  paddingTop?: number;
  rowHeight: number;
  rowIds: readonly string[];
  scrollTop: number;
  viewportHeight: number;
}): number | null {
  if (!activeNodeId) return null;
  const index = rowIds.indexOf(activeNodeId);
  if (index < 0) return null;
  const rowTop = paddingTop + index * rowHeight;
  const rowBottom = rowTop + rowHeight;
  if (rowTop < scrollTop) return rowTop;
  if (rowBottom > scrollTop + viewportHeight) {
    return Math.max(rowBottom - viewportHeight, 0);
  }
  return null;
}

function statusLabel(status: ExplorerNodeStatus | undefined): string {
  if (!status) return "ready";
  return status;
}

function contextCommandsForNode(
  kernel: KernelApi,
  node: ExplorerNode,
): CommandContribution[] {
  const commands: CommandContribution[] = [];

  for (const commandId of node.contextCommands ?? []) {
    const command = kernel.commands.get(commandId);
    if (command) {
      commands.push(command);
    }
  }

  return commands;
}

function commandContextForNode(
  kernel: KernelApi,
  node: ExplorerNode,
  commandId: string,
  resourceData: Readonly<Record<string, unknown>>,
  sessionScopeKey?: CommandContext["sessionScopeKey"],
): CommandContext {
  const input = node.contextCommandInputs?.[commandId];
  return createCommandContext("explorer", kernel, {
    ...(input !== undefined ? { input } : {}),
    resourceData,
    sessionScopeKey,
  });
}

const MENU_SCOPE_CHANGED_REASON = "The workspace changed. Reopen the context menu.";

export interface ExplorerContextCommandItem {
  active: boolean;
  activeResource: CommandActiveResource | null;
  command: CommandContribution;
  context: CommandContext;
  disabled: boolean;
  disabledReason: string | null;
}

export function contextCommandItemsForNode({
  kernel,
  node,
  resourceData,
  sessionScopeKey,
}: {
  kernel: KernelApi;
  node: ExplorerNode;
  resourceData: Readonly<Record<string, unknown>>;
  sessionScopeKey?: CommandContext["sessionScopeKey"];
}): ExplorerContextCommandItem[] {
  const scopeChanged = sessionScopeKey !== undefined &&
    (kernel.commands.getSessionScopeKey() ?? null) !== sessionScopeKey;
  return contextCommandsForNode(kernel, node).map((command) => {
    const context = commandContextForNode(
      kernel,
      node,
      command.id,
      resourceData,
      sessionScopeKey,
    );
    const active = !scopeChanged && kernel.commands.isActive(command.id, context);
    return {
      active,
      activeResource: active ? command.activeResource?.(context) ?? null : null,
      command,
      context,
      disabled: scopeChanged || !kernel.commands.isEnabled(command.id, context),
      disabledReason: scopeChanged
        ? MENU_SCOPE_CHANGED_REASON
        : command.disabledReason?.(context) ?? null,
    };
  });
}

interface ExplorerTreeRowModel {
  depth: number;
  expanded: boolean;
  hasChildren: boolean;
  loopRailGuideIndices: readonly number[];
  node: ExplorerNode;
}

interface ExplorerVisibleRowSlice {
  bottomPadding: number;
  rows: ExplorerTreeRowModel[];
  start: number;
  topPadding: number;
}

export function resolveExplorerFocusableRowId({
  activeNodeId,
  keyboardRowId,
  rowIds,
}: {
  activeNodeId: string | null;
  keyboardRowId: string | null;
  rowIds: readonly string[];
}): string | null {
  const visibleIds = new Set(rowIds);
  if (keyboardRowId && visibleIds.has(keyboardRowId)) return keyboardRowId;
  if (activeNodeId && visibleIds.has(activeNodeId)) return activeNodeId;
  return rowIds[0] ?? null;
}

export function resolveExplorerKeyboardTargetRowId({
  currentNodeId,
  key,
  rowIds,
}: {
  currentNodeId: string;
  key: string;
  rowIds: readonly string[];
}): string | null {
  const currentIndex = rowIds.indexOf(currentNodeId);
  if (currentIndex < 0) return null;

  if (key === "ArrowDown") {
    return rowIds[Math.min(rowIds.length - 1, currentIndex + 1)] ?? null;
  }
  if (key === "ArrowUp") {
    return rowIds[Math.max(0, currentIndex - 1)] ?? null;
  }
  if (key === "Home") return rowIds[0] ?? null;
  if (key === "End") return rowIds.at(-1) ?? null;
  return null;
}

export function sliceVisibleExplorerRows({
  overscan,
  rowHeight,
  rows,
  scrollTop,
  viewportHeight,
}: {
  overscan: number;
  rowHeight: number;
  rows: readonly ExplorerTreeRowModel[];
  scrollTop: number;
  viewportHeight: number;
}): ExplorerVisibleRowSlice {
  const start = Math.max(0, Math.floor(scrollTop / rowHeight) - overscan);
  const visibleCount = Math.ceil(viewportHeight / rowHeight) + overscan * 2;
  const end = Math.min(rows.length, start + visibleCount);

  return {
    bottomPadding: Math.max(0, (rows.length - end) * rowHeight),
    rows: rows.slice(start, end),
    start,
    topPadding: start * rowHeight,
  };
}

export function flattenVisibleExplorerRows(
  nodes: readonly ExplorerNode[],
  expandedIds: ReadonlySet<string>,
  depth = 0,
  activeLoopGuides: readonly number[] = [],
): ExplorerTreeRowModel[] {
  const rows: ExplorerTreeRowModel[] = [];

  for (const node of nodes) {
    const hasChildren = Boolean(node.children?.length);
    const expanded = hasChildren && expandedIds.has(node.id);
    const isSweepLoop = node.kind === "study.stage.sweep_loop";
    const rowLoopGuides = isSweepLoop
      ? activeLoopGuides
      : activeLoopGuides.length > 0
        ? activeLoopGuides
        : typeof node.loopRailDepth === "number" && node.loopRailDepth > 0
          ? Array.from(
              { length: Math.min(node.loopRailDepth, 4) },
              (_, idx) => Math.max(0, depth - Math.min(node.loopRailDepth!, 4) + idx),
            )
          : [];
    const childLoopGuides = isSweepLoop
      ? [...activeLoopGuides, depth]
      : activeLoopGuides;
    rows.push({
      depth,
      expanded,
      hasChildren,
      loopRailGuideIndices: rowLoopGuides,
      node,
    });
    if (expanded && node.children) {
      rows.push(
        ...flattenVisibleExplorerRows(
          node.children,
          expandedIds,
          depth + 1,
          childLoopGuides,
        ),
      );
    }
  }

  return rows;
}

function ExplorerContextCommands({
  kernel,
  node,
  resourceData,
  tabId,
  onInspectCommand,
  onSelectNode,
}: {
  kernel: KernelApi;
  node: ExplorerNode;
  resourceData: Readonly<Record<string, unknown>>;
  tabId: ExplorerTabId;
  onInspectCommand: (commandId: string) => void;
  onSelectNode?: () => void;
}) {
  const { commands } = kernel;
  const [menuScopeKey] = useState(() => commands.getSessionScopeKey() ?? null);
  const subscribe = useCallback((listener: () => void) => commands.subscribe(listener), [commands]);
  const getVersion = useCallback(() => commands.getVersion(), [commands]);
  useSyncExternalStore(subscribe, getVersion, getVersion);
  const subscribeScope = useCallback((listener: () => void) => commands.subscribeSessionScope(listener), [commands]);
  const getScope = useCallback(() => commands.getSessionScopeKey() ?? null, [commands]);
  const currentScopeKey = useSyncExternalStore(subscribeScope, getScope, getScope);
  const scopeChanged = currentScopeKey !== menuScopeKey;
  const menuScopeIsCurrent = () => getScope() === menuScopeKey;
  const selectScriptTarget = useCallback(
    (state: Parameters<typeof resolveModelNodeScriptTarget>[1]) =>
      tabId === "model" ? resolveModelNodeScriptTarget(node, state) : null,
    [node, tabId],
  );
  const scriptTarget = useScriptEditorState(selectScriptTarget, {
    isEqual: (prev, next) =>
      prev?.byteStart === next?.byteStart &&
      prev?.byteEnd === next?.byteEnd &&
      prev?.line === next?.line,
  });

  const commandItems = contextCommandItemsForNode({
    kernel,
    node,
    resourceData,
    sessionScopeKey: menuScopeKey,
  });
  const activeCommandItems = commandItems.reduce<typeof commandItems>((items, item) => {
    if (item.activeResource?.kind === "command") items.push(item);
    return items;
  }, []);
  return (
    <>
      {onSelectNode ? (
        <ContextMenuItem
          disabled={scopeChanged}
          title={scopeChanged ? MENU_SCOPE_CHANGED_REASON : undefined}
          onSelect={() => {
            if (menuScopeIsCurrent()) onSelectNode();
          }}
        >
          Select
        </ContextMenuItem>
      ) : null}
      {tabId === "model" ? (
        <ContextMenuItem
          disabled={scopeChanged || !scriptTarget}
          title={
            scopeChanged
              ? MENU_SCOPE_CHANGED_REASON
              : scriptTarget
                ? `Jump to line ${scriptTarget.line ?? 1} in Python script`
                : "No bound statement for this item in the active Python script"
          }
          onSelect={() => {
            if (scriptTarget && menuScopeIsCurrent()) {
              activateAndJumpToScript(kernel, {
                byteStart: scriptTarget.byteStart,
                byteEnd: scriptTarget.byteEnd,
                line: scriptTarget.line,
                source: "explorer",
              });
            }
          }}
        >
          <span>Go to Script</span>
          {scriptTarget?.line !== undefined ? (
            <span className="fm-context-menu-item__meta">L{scriptTarget.line}</span>
          ) : null}
        </ContextMenuItem>
      ) : null}
      {commandItems.map(({ active, command, context, disabled, disabledReason }) => (
        <ContextMenuItem
          key={command.id}
          data-active={active}
          disabled={disabled}
          title={disabledReason ?? (active ? "Command active" : undefined)}
          onSelect={() => {
            if (!disabled && menuScopeIsCurrent()) {
              void commands.execute(command.id, context);
            }
          }}
        >
          <span>{node.contextCommandLabels?.[command.id] ?? command.title}</span>
          {active ? (
            <span className="fm-context-menu-item__meta">active</span>
          ) : null}
        </ContextMenuItem>
      ))}
      {activeCommandItems.length > 0 ? (
        <>
          <ContextMenuSeparator />
          {activeCommandItems.map((item) => (
              <ContextMenuItem
                key={`${item.command.id}:detail`}
                onSelect={() => {
                  const commandId = item.activeResource?.commandId;
                  if (commandId && menuScopeIsCurrent()) onInspectCommand(commandId);
                }}
              >
                <span>{item.command.title} detail</span>
              </ContextMenuItem>
            ))}
        </>
      ) : null}
    </>
  );
}

const ExplorerTreeRow = memo(function ExplorerTreeRow({
  active,
  depth,
  expanded,
  focusable,
  hasChildren,
  kernel,
  loopRailGuideIndices,
  moduleId,
  multiSelected,
  node,
  resourceData,
  roleBadge,
  rowIds,
  tabId,
  visibleObjectIds,
}: {
  active: boolean;
  depth: number;
  expanded: boolean;
  focusable: boolean;
  hasChildren: boolean;
  kernel: KernelApi;
  loopRailGuideIndices: readonly number[];
  moduleId: ModuleId;
  multiSelected: boolean;
  node: ExplorerNode;
  resourceData: Readonly<Record<string, unknown>>;
  roleBadge: string | null;
  rowIds: readonly string[];
  tabId: ExplorerTabId;
  visibleObjectIds: readonly string[];
}) {
  const statusReasonId = useId();
  const [selectedCommandId, setSelectedCommandId] = useState<string | null>(null);
  const commandDetail = useCommandDetailResource(selectedCommandId);
  const pointerSelectedRef = useRef(false);
  const selectable = node.selectable !== false;

  function handleOpenAnalyzeLink(link: StageResultLink): void {
    const rawInput = node.contextCommandInputs?.[OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID];
    const input: OpenAnalyzeForSourceInput =
      rawInput &&
      typeof rawInput === "object" &&
      "source" in (rawInput as Record<string, unknown>)
        ? (rawInput as OpenAnalyzeForSourceInput)
        : buildOpenAnalyzeInputForLink(link, {
            sessionId: kernel.api?.getActiveSessionId?.() ?? null,
            sessionScopeKey: kernel.api?.getSessionScopeKey?.() ?? null,
            apiBaseUrl: kernel.api?.getBaseUrl?.() ?? null,
          });
    if (kernel.commands?.get?.(OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID)) {
      void kernel.commands.execute(
        OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID,
        createCommandContext("explorer", kernel, {
          input,
          resourceData,
        }),
      );
      return;
    }
    void openAnalyzeForSource(input, {
      analysisContext: kernel.analysisContext,
      api: kernel.api,
      layout: kernel.layout,
    });
  }

  function handleSelect(modifiers?: {
    ctrlKey?: boolean;
    metaKey?: boolean;
    shiftKey?: boolean;
  }): void {
    // Re-selecting the same row emits no selection event, but supersedes a pending link.
    const navigation = workspaceNavigation(kernel);
    const pending = navigation.getSnapshot().restore;
    if (pending) navigation.cancelRestore(pending.id);
    if (node.kind === "model.results.shortcut" && node.stageResultLink) {
      handleOpenAnalyzeLink(node.stageResultLink);
      setExplorerKeyboardRow(node.id);
      return;
    }
    const canMultiSelect =
      (node.kind === "object.root" || node.kind === "object.geometry") &&
      Boolean(node.objectId);
    if (canMultiSelect && node.objectId && modifiers?.shiftKey) {
      kernel.selection.rangeSelectObjects(
        visibleObjectIds,
        node.objectId,
        selectionFromExplorerNode(node),
        moduleId,
      );
      setExplorerKeyboardRow(node.id);
      return;
    }
    if (
      canMultiSelect &&
      node.objectId &&
      (modifiers?.ctrlKey || modifiers?.metaKey)
    ) {
      kernel.selection.toggleObjectSelection(
        node.objectId,
        selectionFromExplorerNode(node),
        moduleId,
      );
      setExplorerKeyboardRow(node.id);
      return;
    }
    selectExplorerNode(kernel, node, moduleId);
    setExplorerKeyboardRow(node.id);
  }

  function handleToggle(): void {
    if (hasChildren) {
      toggleExplorerNode(tabId, node.id);
    }
  }

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>): void {
    if (
      event.altKey &&
      (event.key === "ArrowUp" || event.key === "ArrowDown") &&
      node.kind === "object.geometry.node" &&
      node.objectId &&
      node.operandId
    ) {
      const commandId =
        event.key === "ArrowUp"
          ? "geometry.operand-move-up"
          : "geometry.operand-move-down";
      const command = kernel.commands.get(commandId);
      if (command) {
        event.preventDefault();
        const context = commandContextForNode(
          kernel,
          node,
          commandId,
          resourceData,
        );
        if (kernel.commands.isEnabled(commandId, context)) {
          void kernel.commands.execute(commandId, context);
        }
        return;
      }
    }

    const navigationTarget = resolveExplorerKeyboardTargetRowId({
      currentNodeId: node.id,
      key: event.key,
      rowIds,
    });

    if (navigationTarget) {
      event.preventDefault();
      setExplorerKeyboardRow(navigationTarget);
      const tree = event.currentTarget.closest('[role="tree"]');
      const targetRow = Array.from(
        tree?.querySelectorAll<HTMLElement>("[data-node-id]") ?? [],
      ).find((row) => row.dataset.nodeId === navigationTarget);
      targetRow?.focus();
      return;
    }

    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      if (selectable) handleSelect();
      return;
    }
    if (event.key === "ArrowRight" && hasChildren && !expanded) {
      event.preventDefault();
      toggleExplorerNode(tabId, node.id);
      return;
    }
    if (event.key === "ArrowLeft" && hasChildren && expanded) {
      event.preventDefault();
      toggleExplorerNode(tabId, node.id);
    }
  }

  const tooltipParts: string[] = [node.label];
  if (roleBadge) tooltipParts.push(`[${roleBadge}]`);
  if (node.status && node.status !== "ready") tooltipParts.push(`[${explorerStatusLabel(node.status)}]`);
  if (node.activeAnalysisField) tooltipParts.push("Active field");
  if (node.badge) tooltipParts.push(`— ${node.badge}`);
  if (node.statusReason) tooltipParts.push(node.statusReason);

  const clickable =
    selectable || (node.kind === "model.results.shortcut" && Boolean(node.stageResultLink));

  const loopRailDepth = Math.min(loopRailGuideIndices.length, 4);

  const row = (
    <div
      className={cn(
        "fm-explorer-tree-row",
        node.activeAnalysisField && "fm-explorer-tree-row--active-analysis-field",
        loopRailDepth > 0 && "fm-explorer-tree-row--loop-rail",
        node.kind === "study.stage.sweep_loop" && "fm-explorer-tree-row--sweep-loop",
        explorerStatusClassName(node.status),
      )}
      data-active={active}
      data-loop-rail-depth={loopRailDepth > 0 ? loopRailDepth : undefined}
      data-multi-selected={multiSelected ? "true" : undefined}
      data-active-analysis-field={node.activeAnalysisField ? "true" : undefined}
      data-node-id={node.id}
      data-status={statusLabel(node.status)}
      role="treeitem"
      tabIndex={focusable ? 0 : -1}
      aria-label={node.label}
      aria-level={depth + 1}
      aria-describedby={tooltipParts.length > 1 ? statusReasonId : undefined}
      aria-expanded={hasChildren ? expanded : undefined}
      aria-selected={selectable ? active || multiSelected : undefined}
      onClick={
        clickable
          ? (event) => {
              if (pointerSelectedRef.current) {
                pointerSelectedRef.current = false;
                return;
              }
              handleSelect({
                ctrlKey: event.ctrlKey,
                metaKey: event.metaKey,
                shiftKey: event.shiftKey,
              });
            }
          : undefined
      }
      onPointerDown={
        clickable
          ? (event) => {
              if (event.button !== 0) return;
              if (
                event.target instanceof Element &&
                (event.target.closest(".fm-explorer-tree-row__branch") ||
                  event.target.closest(".fm-explorer-tree-row__result-link"))
              ) {
                return;
              }
              if (event.ctrlKey || event.metaKey || event.shiftKey) {
                pointerSelectedRef.current = false;
                return;
              }
              pointerSelectedRef.current = true;
              handleSelect();
            }
          : undefined
      }
      onDoubleClick={handleToggle}
      onFocus={() => setExplorerKeyboardRow(node.id)}
      onKeyDown={handleKeyDown}
      style={{ "--fm-tree-depth": depth } as CSSProperties}
    >
      {depth > 0
        ? Array.from({ length: depth }, (_, i) => (
            <span
              key={i}
              aria-hidden="true"
              className="fm-explorer-tree-guide"
              style={{ left: `calc(var(--fm-space-1) + ${i} * var(--fm-tree-indent) + var(--fm-tree-guide-offset))` } as CSSProperties}
            />
          ))
        : null}
      {loopRailDepth > 0
        ? loopRailGuideIndices.slice(0, 4).map((guideIndex, railIdx) => (
            <span
              key={`loop-rail-${guideIndex}`}
              aria-hidden="true"
              className={cn(
                "fm-explorer-tree-loop-rail",
                railIdx > 0 && "fm-explorer-tree-loop-rail--nested",
              )}
              data-rail-guide-index={guideIndex}
              data-rail-level={railIdx + 1}
              style={{
                left: `calc(var(--fm-space-1) + ${guideIndex} * var(--fm-tree-indent) + var(--fm-tree-guide-offset) - 1px)`,
              } as CSSProperties}
            />
          ))
        : null}
      <span
        className="fm-explorer-tree-row__branch"
        aria-hidden="true"
        onClick={
          hasChildren
            ? (event) => {
                event.stopPropagation();
                handleToggle();
              }
            : undefined
        }
      >
        {hasChildren ? (
          <ChevronRight size={13} data-expanded={expanded} />
        ) : null}
      </span>
      <span
        className="fm-explorer-tree-row__icon"
        aria-hidden="true"
        data-icon={node.icon ?? "file"}
      >
        {node.icon ? ICONS[node.icon] : ICONS.file}
      </span>
      {tooltipParts.length > 1 ? <span id={statusReasonId} className="fm-explorer-tree-row__description sr-only">{tooltipParts.slice(1).join(" ")}</span> : null}
      <span className="fm-explorer-tree-row__label">{node.label}</span>
      <span className="fm-explorer-tree-row__metadata" aria-hidden="true">
        {node.status && node.status !== "ready" ? (
          <span className="fm-explorer-tree-row__status">
            <span className="fm-explorer-tree-row__status-icon">{STATUS_ICONS[node.status]}</span>
            <span className="fm-explorer-tree-row__status-text">{explorerStatusLabel(node.status)}</span>
          </span>
        ) : null}
        {node.activeAnalysisField ? (
          <span className="fm-explorer-tree-row__active-field"><Eye size={12} /><span className="fm-explorer-tree-row__active-text">active</span></span>
        ) : null}
        {roleBadge ? (
          <span
            className="fm-explorer-tree-row__badge fm-explorer-tree-row__badge--selection-role"
            data-selection-role={roleBadge}
          >
            {roleBadge}
          </span>
        ) : null}
        {node.badge ? <span className="fm-explorer-tree-row__badge">{node.badge}</span> : null}
      </span>
      {node.stageResultLink && node.kind !== "model.results.shortcut" ? (
        <button
          aria-label={`Open in Analyze → ${node.stageResultLink.moduleLabel}`}
          className="fm-explorer-tree-row__badge fm-explorer-tree-row__result-link"
          data-analyze-module={node.stageResultLink.moduleId}
          data-result-link-status={node.stageResultLink.status}
          title={`Open in Analyze → ${node.stageResultLink.moduleLabel}`}
          type="button"
          onClick={(event) => {
            event.stopPropagation();
            handleOpenAnalyzeLink(node.stageResultLink!);
          }}
          onPointerDown={(event) => {
            event.stopPropagation();
          }}
        >
          {node.stageResultLink.badgeLabel}
        </button>
      ) : null}
    </div>
  );

  return (
    <ContextMenu>
      <Tooltip>
        <TooltipTrigger asChild><ContextMenuTrigger asChild>{row}</ContextMenuTrigger></TooltipTrigger>
        <TooltipContent side="right" align="start" className="fm-explorer-node-tooltip">{tooltipParts.join(" ")}</TooltipContent>
      </Tooltip>
      <ContextMenuContent>
        <ContextMenuLabel>{node.label}</ContextMenuLabel>
        <ContextMenuSeparator />
        <ExplorerContextCommands
          kernel={kernel}
          node={node}
          resourceData={resourceData}
          tabId={tabId}
          onInspectCommand={setSelectedCommandId}
          onSelectNode={selectable ? handleSelect : undefined}
        />
      </ContextMenuContent>
      <CommandDetailDialog
        commandId={selectedCommandId}
        detail={commandDetail}
        onOpenChange={(open) => {
          if (!open) setSelectedCommandId(null);
        }}
      />
    </ContextMenu>
  );
});

interface ExplorerTreeViewProps {
  activeNodeId: string | null;
  expandedIds: ReadonlySet<string>;
  keyboardRowId: string | null;
  kernel: KernelApi;
  moduleId: ModuleId;
  nodes: readonly ExplorerNode[];
  restoring?: boolean;
  sceneResourceData: unknown;
  sessionScopeKey?: string | null;
  sharedCommandResources: Readonly<Record<string, unknown>>;
  tabId: ExplorerTabId;
}

export function ExplorerTreeView({
  activeNodeId,
  expandedIds,
  keyboardRowId,
  kernel,
  moduleId,
  nodes,
  restoring = false,
  sceneResourceData,
  sessionScopeKey,
  sharedCommandResources,
  tabId,
}: ExplorerTreeViewProps) {
  const treeRef = useRef<HTMLDivElement | null>(null);
  const scrollKey = sessionScopeKey ? `fullmag.explorer.scroll.v1:${tabId}:${sessionScopeKey}` : null;
  const position = useRef<{ pending: number | null; latest: number | null }>({ pending: null, latest: null });
  const previousRevealTarget = useRef<{
    activeNodeId: string | null;
    materialized: boolean;
  }>({ activeNodeId: null, materialized: false });
  const [viewport, setViewport] = useState({ height: 420, scrollTop: 0 });
  const runtimeResourceData = useRuntimeCommandControlResourceData({
    includeSharedDomainReadiness: false,
    includeStageExecution: false,
  });
  const visualizationState = useVisualizationStateResource();
  const commandResourceData = useMemo(
    () => ({
      ...runtimeResourceData,
      ...sharedCommandResources,
      [MODEL_SCENE_PATH]: sceneResourceData,
      [VISUALIZATION_STATE_PATH]: visualizationState.data,
    }),
    [runtimeResourceData, sceneResourceData, sharedCommandResources, visualizationState.data],
  );
  const subscribeSelection = useCallback(
    (listener: () => void) =>
      kernel.selection?.subscribe ? kernel.selection.subscribe(listener) : () => undefined,
    [kernel.selection],
  );
  const getSelectionSnapshot = useCallback(
    () => (kernel.selection?.get ? kernel.selection.get() : null),
    [kernel.selection],
  );
  const currentSelection = useSyncExternalStore(
    subscribeSelection,
    getSelectionSnapshot,
    () => null,
  );
  const selectedObjectIds = useMemo(
    () => (currentSelection ? orderedSelectedObjectIds(currentSelection) : []),
    [currentSelection],
  );
  const ghostOperandKeys = useSyncExternalStore(
    geometryGhostVisibilityStore.subscribe,
    geometryGhostVisibilityStore.getSnapshot,
    geometryGhostVisibilityStore.getServerSnapshot,
  );
  const selectedObjectIdSet = useMemo(
    () => new Set(selectedObjectIds),
    [selectedObjectIds],
  );
  const rows = useMemo(
    () => flattenVisibleExplorerRows(nodes, expandedIds),
    [expandedIds, nodes],
  );
  const visibleObjectIds = useMemo(
    () =>
      rows
        .filter((row) => row.node.kind === "object.root" && Boolean(row.node.objectId))
        .map((row) => row.node.objectId as string),
    [rows],
  );
  const virtualized = rows.length > EXPLORER_VIRTUALIZATION_THRESHOLD;
  const visibleRows = useMemo(
    () =>
      virtualized
        ? sliceVisibleExplorerRows({
            overscan: EXPLORER_ROW_OVERSCAN,
            rowHeight: EXPLORER_ROW_HEIGHT,
            rows,
            scrollTop: viewport.scrollTop,
            viewportHeight: viewport.height,
          })
        : {
            bottomPadding: 0,
            rows,
            start: 0,
            topPadding: 0,
          },
    [rows, viewport.height, viewport.scrollTop, virtualized],
  );
  const visibleRowIds = useMemo(
    () => visibleRows.rows.map((row) => row.node.id),
    [visibleRows.rows],
  );
  const focusableRowId = useMemo(
    () =>
      resolveExplorerFocusableRowId({
        activeNodeId,
        keyboardRowId,
        rowIds: visibleRowIds,
      }),
    [activeNodeId, keyboardRowId, visibleRowIds],
  );

  useEffect(() => {
    const tree = treeRef.current;
    if (!tree) return;

    const updateHeight = () => {
      setViewport((current) => ({
        ...current,
        height: tree.clientHeight,
      }));
    };
    updateHeight();

    const observer = new ResizeObserver(updateHeight);
    observer.observe(tree);
    return () => observer.disconnect();
  }, []);

  useLayoutEffect(() => {
    previousRevealTarget.current = { activeNodeId: null, materialized: false };
    position.current = { pending: null, latest: null };
    const memory = position.current;
    if (!scrollKey) return;
    let restored = 0;
    try {
      const saved = Number(window.sessionStorage.getItem(scrollKey));
      if (Number.isFinite(saved) && saved > 0) restored = saved;
    } catch {
      // Storage can be blocked. Selection reveal still works.
    }
    memory.pending = restored;
    // Keep storage off the scroll path and never persist a temporary clamp
    // from an incomplete tree while the URL is being resolved.
    const save = () => {
      if (memory.latest === null || memory.pending !== null || memory.latest === restored) return;
      try {
        window.sessionStorage.setItem(scrollKey, String(memory.latest));
        restored = memory.latest;
      } catch {
        // A layout preference must not block navigation.
      }
    };
    const tree = treeRef.current;
    const onPageHide = () => {
      // F5 can arrive before the browser delivers the last scroll event.
      if (tree?.clientHeight) memory.latest = tree.scrollTop;
      save();
    };
    window.addEventListener("pagehide", onPageHide);
    return () => {
      window.removeEventListener("pagehide", onPageHide);
      save();
    };
  }, [scrollKey]);

  const handleScroll = useCallback(() => {
    const tree = treeRef.current;
    if (!tree) return;
    const memory = position.current;
    if (tree.scrollTop !== memory.latest) {
      memory.pending = null;
      memory.latest = tree.scrollTop;
    }
    setViewport((current) =>
      current.scrollTop === tree.scrollTop
        ? current
        : { ...current, scrollTop: tree.scrollTop },
    );
  }, []);

  useLayoutEffect(() => {
    const tree = treeRef.current;
    if (!tree || restoring || !rows.length || (scrollKey && !tree.clientHeight)) return;
    const previous = previousRevealTarget.current;
    const selectionChanged = activeNodeId !== previous.activeNodeId;
    const wasMaterialized = !selectionChanged && previous.materialized;
    const isMaterialized =
      activeNodeId !== null &&
      rows.some((row) => row.node.id === activeNodeId);
    const shouldReveal =
      activeNodeId !== null &&
      isMaterialized &&
      (selectionChanged || !wasMaterialized);
    previousRevealTarget.current = {
      activeNodeId,
      materialized: activeNodeId !== null && (wasMaterialized || isMaterialized),
    };
    const memory = position.current;
    if (memory.pending !== null) {
      // A short tree can clamp the initial offset before its rows arrive.
      // Stop retrying when the linked row is ready or the user scrolls.
      tree.scrollTop = memory.pending;
      memory.latest = tree.scrollTop;
      if (isMaterialized || Math.abs(tree.scrollTop - memory.pending) < 1) memory.pending = null;
    }
    if (!shouldReveal) return;
    const nextScrollTop = resolveExplorerRevealScrollTop({
      activeNodeId,
      paddingTop: Number.parseFloat(window.getComputedStyle(tree).paddingTop) || 0,
      rowHeight: EXPLORER_ROW_HEIGHT,
      rowIds: rows.map((row) => row.node.id),
      scrollTop: tree.scrollTop,
      viewportHeight: tree.clientHeight || viewport.height,
    });
    if (nextScrollTop === null) return;
    tree.scrollTop = nextScrollTop;
    memory.latest = tree.scrollTop;
  }, [activeNodeId, restoring, rows, scrollKey, viewport.height]);

  return (
    <TooltipProvider delayDuration={350}>
      <div
        ref={treeRef}
        className="fm-explorer-tree"
        role="tree"
        aria-label="Explorer tree"
        onScroll={handleScroll}
      >
        {visibleRows.topPadding > 0 ? (
          <div
            aria-hidden="true"
            style={{ height: visibleRows.topPadding }}
          />
        ) : null}
        {visibleRows.rows.map(({ depth, expanded, hasChildren, loopRailGuideIndices, node }) => {
          const isObjectRoot = node.kind === "object.root" && Boolean(node.objectId);
          const multiSelected =
            isObjectRoot &&
            selectedObjectIds.length >= 2 &&
            selectedObjectIdSet.has(node.objectId as string);
          const roleBadge = isObjectRoot
            ? selectionRoleBadgeForObject(
                { objectId: selectedObjectIds[0] ?? null, selectedObjectIds },
                node.objectId,
              )
            : node.kind === "object.geometry.node" &&
                node.objectId &&
                node.operandId &&
                ghostOperandKeys.has(
                  geometryOperandGhostKey(node.objectId, node.operandId),
                )
              ? "Ghost"
              : null;
          return (
            <ExplorerTreeRow
              key={node.id}
              active={activeNodeId === node.id}
              depth={depth}
              expanded={expanded}
              focusable={focusableRowId === node.id}
              hasChildren={hasChildren}
              kernel={kernel}
              loopRailGuideIndices={loopRailGuideIndices}
              moduleId={moduleId}
              multiSelected={multiSelected}
              node={node}
              resourceData={commandResourceData}
              roleBadge={roleBadge}
              rowIds={visibleRowIds}
              tabId={tabId}
              visibleObjectIds={visibleObjectIds}
            />
          );
        })}
        {visibleRows.bottomPadding > 0 ? (
          <div
            aria-hidden="true"
            style={{ height: visibleRows.bottomPadding }}
          />
        ) : null}
      </div>
    </TooltipProvider>
  );
}
