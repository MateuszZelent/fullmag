"use client";

import { useSignalSetup } from "./SignalSetupDialog";
import {
  DndContext,
  PointerSensor,
  closestCenter,
  useSensor,
  useSensors,
  type DragEndEvent,
} from "@dnd-kit/core";
import {
  SortableContext,
  useSortable,
  verticalListSortingStrategy,
} from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import {
  ArrowDown,
  ArrowUp,
  Atom,
  BookOpen,
  ChevronDown,
  ChevronRight,
  Copy,
  Database,
  Ellipsis,
  ExternalLink,
  Eye,
  Folder,
  FolderOpen,
  FolderPlus,
  GitCompare,
  House,
  Layers,
  Link2,
  Lock,
  Pencil,
  Play,
  Plus,
  RotateCcw,
  Save,
  Search,
  Sparkles,
  Trash2,
  Waves,
  X,
} from "lucide-react";
import {
  useCallback,
  useMemo,
  useState,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";

import {
  ANALYZE_CREATE_DRAFT_INSTANCE_COMMAND_ID,
  ANALYZE_MODULE_REGISTRY,
  spectrumViewInput,
  ANALYZE_NODE_INSPECTOR_TOOL_ID,
  ANALYZE_SAVE_WORKSPACE_COMMAND_ID,
  createAnalyzeDraftInstance,
  openAnalyzeSource,
  saveAnalyzeWorkspace,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useAnalyzeWorkspaceSelector,
  useAnalyzeWorkspaceStore,
  type AnalysisContextStore,
  type AnalyzeWorkspaceStore,
  type DeleteGuardResult,
} from "@/kernel/analysis";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";
import { useWorkspaceSessionMode } from "@/kernel/layout/WorkspaceContentScope";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/shared/ui/AlertDialog";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
  ContextMenuTrigger,
} from "@/shared/ui/ContextMenu";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/shared/ui/DropdownMenu";
import { Input } from "@/shared/ui/Input";
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
} from "@/shared/ui/InputGroup";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { ScrollArea } from "@/shared/ui/ScrollArea";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/shared/ui/Tooltip";
import { cn } from "@/shared/utils/className";

import { buildAnalyzeAvailabilityContext, resolveStageFftDraft } from "./analyzeCatalogModel";
import {
  buildAnalyzeTreeProjection,
  computeNextTreeRowIndex,
  resolveAnalyzeSource,
  type AnalyzeTreeFlatRow,
} from "./analyzeTreeModel";
import { navigateToStudyStage } from "./SolverResultStageWorkspace";

export interface AnalyzeTreePanelProps {
  readonly workspaceStore?: AnalyzeWorkspaceStore;
  readonly contextStore?: AnalysisContextStore;
  readonly onOpenCatalog?: (section?: "modules" | "templates" | "models") => void;
}

interface BlockedDeleteDialogState {
  readonly title: string;
  readonly reason: string;
  readonly consumers: readonly { readonly label: string; readonly kind: string }[];
}

function rowIcon(row: AnalyzeTreeFlatRow) {
  switch (row.kind) {
    case "source":
      return Database;
    case "solver-stage":
      return row.solverStage?.stageKind === "eigenmodes" ||
        row.solverStage?.stageKind === "modal_eigen"
        ? Atom
        : Waves;
    case "solver-product":
      return row.solverProduct?.status === "unavailable" ? Lock : Layers;
    case "folder":
      return row.expanded ? FolderOpen : Folder;
    case "analytical-model":
      return BookOpen;
    case "analysis-instance":
      return Sparkles;
    case "analysis-view":
      return Eye;
    case "analysis-reference":
      return Link2;
  }
}

function SortableTreeRowWrapper({
  row,
  children,
}: {
  readonly row: AnalyzeTreeFlatRow;
  readonly children: React.ReactNode;
}) {
  const draggable = Boolean(row.reorderableKind);
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } =
    useSortable({
      id: row.rowKey,
      disabled: !draggable,
      data: {
        kind: row.reorderableKind,
        nodeId: row.id,
        parentId: row.parentId,
        section: row.section,
      },
    });

  const style: CSSProperties = {
    transform: CSS.Transform.toString(transform),
    transition,
    opacity: isDragging ? 0.65 : undefined,
  };

  return (
    <div
      className="fm-analyze-tree__sortable"
      data-dragging={isDragging ? "true" : undefined}
      ref={setNodeRef}
      style={style}
      {...(draggable ? attributes : {})}
      {...(draggable ? listeners : {})}
    >
      {children}
    </div>
  );
}

/**
 * Modular Analyze Studio Tree panel (`Data Sources`, `Analytical Models`, `Analyses`)
 * implementing Spec 36 §2:
 * - Search preserving ancestor paths;
 * - Folders, inline rename, duplicate, drag & keyboard reorder (`Alt+ArrowUp/Down`);
 * - Radix ContextMenu & overflow menu with consumer-guarded delete warnings;
 * - Clicking any node/view selects it cleanly with ZERO automatic Compute requests.
 */
export function AnalyzeTreePanel({
  workspaceStore: explicitWorkspaceStore,
  contextStore: explicitContextStore,
  onOpenCatalog,
}: AnalyzeTreePanelProps = {}) {
  const kernel = useOptionalKernel();
  const workspace = useAnalyzeWorkspaceStore(
    explicitWorkspaceStore ?? kernel?.analyzeWorkspace,
  );
  const contextStore = useAnalysisContextStore(
    explicitContextStore ?? kernel?.analysisContext,
  );

  const state = useAnalyzeWorkspaceSelector((s) => s, { store: workspace });
  const { configure, dialog } = useSignalSetup(workspace);
  const [expandedInstanceIds, setExpandedInstanceIds] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const [renamingRowKey, setRenamingRowKey] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [blockedDelete, setBlockedDelete] = useState<BlockedDeleteDialogState | null>(null);
  const [openArchiveInputVisible, setOpenArchiveInputVisible] = useState(false);
  const [archivePathDraft, setArchivePathDraft] = useState("");

  const contextSourceId = useAnalysisContextSelector((s) => s.activeSource?.id ?? null, {
    store: contextStore,
  });
  const activeSource = resolveAnalyzeSource(state, contextSourceId);
  const activeSourceId = activeSource?.id ?? null;
  const sessionMode = useWorkspaceSessionMode();
  const availabilityContext = useMemo(
    () =>
      buildAnalyzeAvailabilityContext(
        state,
        activeSource,
        ANALYZE_MODULE_REGISTRY,
        sessionMode === "live-session",
      ),
    [state, activeSource, sessionMode],
  );

  const sensors = useSensors(
    useSensor(PointerSensor, {
      activationConstraint: { distance: 6 },
    }),
  );

  // Reveal the selected transform output once. Keep the chevron usable while it is active.
  const [collapsedOutput, setCollapsedOutput] = useState<string | null>(null);
  const selectedId = state.selection.kind === "analysis-instance" ? state.selection.instanceId : null;
  const transform = state.instances.find((row) => row.instanceId === selectedId);
  const revealOutput = transform && (transform.activeViewId?.startsWith("mode:") ||
      (transform.moduleId === "analysis.space-time-fft" && transform.resultRevision > 0))
    ? `${transform.instanceId}:${transform.activeViewId}:${transform.resultRevision}` : null;
  const projection = useMemo(
    () => buildAnalyzeTreeProjection(state,
      selectedId && revealOutput && collapsedOutput !== revealOutput
        ? new Set([...expandedInstanceIds, selectedId]) : expandedInstanceIds,
      { activeSourceId }),
    [activeSourceId, collapsedOutput, expandedInstanceIds, revealOutput, selectedId, state],
  );

  const analysisFolders = useMemo(
    () => state.folders.filter((f) => f.section === "analyses"),
    [state.folders],
  );

  const openCatalogView = useCallback(
    (section?: "modules" | "templates" | "models") => {
      if (onOpenCatalog) {
        onOpenCatalog(section);
        return;
      }
      analyzeShellState.setLeftDrawerView("analyze-catalog");
    },
    [onOpenCatalog],
  );

  const toggleExpand = useCallback(
    (row: AnalyzeTreeFlatRow) => {
      if (row.kind === "folder") {
        workspace.toggleFolderCollapsed(row.id);
        return;
      }
      if (row.kind === "analysis-instance" || row.kind === "solver-stage") {
        if (row.id === selectedId && revealOutput) setCollapsedOutput(row.expanded ? revealOutput : null);
        setExpandedInstanceIds((prev) => {
          const next = new Set(prev);
          if (row.expanded) next.delete(row.id);
          else next.add(row.id);
          return next;
        });
      }
    },
    [revealOutput, selectedId, workspace],
  );

  const handleSelectRow = useCallback(
    (row: AnalyzeTreeFlatRow) => {
      if (row.kind === "analysis-view" && row.disabledReason) return;
      workspace.select(row.selection);
      if (row.kind === "source" && row.source) {
        contextStore.setActiveSource(row.source);
      } else if (
        (row.kind === "analysis-instance" ||
          row.kind === "analysis-view" ||
          row.kind === "analysis-reference") &&
        row.instance
      ) {
        const pluginId = ANALYZE_MODULE_REGISTRY.resolveLegacyPluginId(
          row.instance.moduleId,
        );
        const boundSource = row.instance.sourceId
          ? state.sources.find((s) => s.id === row.instance!.sourceId) ?? null
          : null;
        if (boundSource) {
          contextStore.applyOpenTarget({
            source: boundSource,
            moduleId: pluginId,
            rightToolId: ANALYZE_NODE_INSPECTOR_TOOL_ID,
          });
        } else {
          contextStore.setActiveModuleId(pluginId);
          contextStore.setActiveRightToolId(pluginId, ANALYZE_NODE_INSPECTOR_TOOL_ID);
        }
      }
      analyzeShellState.setRightAnalyzeToolActive(true);
    },
    [contextStore, state.sources, workspace],
  );

  const startRename = useCallback((row: AnalyzeTreeFlatRow) => {
    if (
      row.kind !== "analysis-instance" &&
      row.kind !== "analytical-model" &&
      row.kind !== "folder"
    ) {
      return;
    }
    setRenamingRowKey(row.rowKey);
    setRenameDraft(row.label);
  }, []);

  const commitRename = useCallback(
    (row: AnalyzeTreeFlatRow) => {
      const trimmed = renameDraft.trim();
      setRenamingRowKey(null);
      if (!trimmed || trimmed === row.label) return;
      if (row.kind === "analysis-instance") {
        workspace.renameInstance(row.id, trimmed);
      } else if (row.kind === "analytical-model") {
        workspace.renameAnalyticalModelInstance(row.id, trimmed);
      } else if (row.kind === "folder") {
        workspace.renameFolder(row.id, trimmed);
      }
    },
    [renameDraft, workspace],
  );

  const handleDeleteRow = useCallback(
    (row: AnalyzeTreeFlatRow) => {
      let guard: DeleteGuardResult = { ok: true };
      if (row.kind === "source") {
        guard = workspace.removeSource(row.id);
      } else if (row.kind === "analysis-instance") {
        guard = workspace.deleteInstance(row.id);
      } else if (row.kind === "analytical-model") {
        guard = workspace.deleteAnalyticalModelInstance(row.id);
      } else if (row.kind === "folder") {
        workspace.deleteFolder(row.id);
        return;
      } else if (row.kind === "analysis-reference" && row.instance) {
        workspace.detachAnalyticalReference(row.instance.instanceId, row.id);
        return;
      }

      if (!guard.ok) {
        setBlockedDelete({
          title: `Cannot delete "${row.label}"`,
          reason: guard.reason,
          consumers: guard.consumers.map((c) => ({ label: c.label, kind: c.kind })),
        });
      }
    },
    [workspace],
  );

  const handleDuplicateRow = useCallback(
    (row: AnalyzeTreeFlatRow) => {
      if (row.kind === "analysis-instance") {
        const copy = workspace.duplicateInstance(row.id);
        if (copy) {
          setExpandedInstanceIds((prev) => new Set([...prev, copy.instanceId]));
        }
      } else if (row.kind === "analytical-model") {
        workspace.duplicateAnalyticalModelInstance(row.id);
      }
    },
    [workspace],
  );

  const handleCompareWith = useCallback(
    (row: AnalyzeTreeFlatRow) => {
      if (row.kind !== "analysis-instance" || !row.instance) return;
      const binding = {
        kind: "instance_output" as const,
        instanceId: row.instance.instanceId,
        outputId: row.instance.views[0]?.outputKey ?? "primary",
        outputRevision: String(row.instance.resultRevision),
        role: "series",
        label: row.instance.label,
      };
      if (kernel?.commands?.get?.(ANALYZE_CREATE_DRAFT_INSTANCE_COMMAND_ID)) {
        void kernel.commands.execute(
          ANALYZE_CREATE_DRAFT_INSTANCE_COMMAND_ID,
          createCommandContext("analysis-plots", kernel, {
            input: {
              moduleId: "analysis.comparison",
              label: `Comparison · ${row.instance.label}`,
              inputBindings: [binding],
            },
          }),
        );
        return;
      }
      createAnalyzeDraftInstance(
        {
          moduleId: "analysis.comparison",
          label: `Comparison · ${row.instance.label}`,
          inputBindings: [binding],
        },
        { analyzeWorkspace: workspace, analysisContext: contextStore },
      );
    },
    [contextStore, kernel, workspace],
  );

  const handleAddAnalyticalModel = useCallback(() => {
    analyzeShellState.openAnalyticalLibraryDialog({
      intent: "add-project-model",
      initialSourceTab: "builtin",
    });
  }, []);

  const handleAddAnalyticalStudy = useCallback(() => {
    analyzeShellState.openAnalyticalLibraryDialog({
      intent: "create-study",
      initialSourceTab: "builtin",
    });
  }, []);

  const handleOpenArchivePath = useCallback(() => {
    const trimmed = archivePathDraft.trim();
    if (!trimmed) return;
    const isH5 = /\.h5$/i.test(trimmed) || /\.hdf5$/i.test(trimmed);
    const isZarrZip = /\.zarr\.zip$/i.test(trimmed);
    const format = isH5 ? "hdf5" : isZarrZip ? "zarr_zip" : "zarr_v2";
    const fileName = trimmed.split(/[\\/]/).filter(Boolean).pop() ?? trimmed;
    void openAnalyzeSource(
      {
        source: {
          kind: "standalone-file",
          id: `standalone-file:${trimmed}`,
          path: trimmed,
          format,
          label: fileName,
        },
      },
      {
        api: kernel?.api,
        analysisContext: contextStore,
        analyzeWorkspace: workspace,
        derivedRegistry: kernel?.derivedDatasets,
        layout: kernel?.layout,
      },
    );
    setArchivePathDraft("");
    setOpenArchiveInputVisible(false);
  }, [archivePathDraft, contextStore, kernel, workspace]);

  const handleCreateFolder = useCallback(() => {
    workspace.createFolder({
      label: `Folder ${analysisFolders.length + 1}`,
      section: "analyses",
      select: true,
    });
  }, [analysisFolders.length, workspace]);

  const handleDragEnd = useCallback(
    (event: DragEndEvent) => {
      const { active, over } = event;
      if (!over || active.id === over.id) return;
      const activeRow = projection.allRows.find((r) => r.rowKey === String(active.id));
      const overRow = projection.allRows.find((r) => r.rowKey === String(over.id));
      if (!activeRow?.reorderableKind || !overRow) return;

      // Dropping onto a folder moves the item into that folder (if same section).
      if (
        overRow.kind === "folder" &&
        activeRow.section === overRow.section &&
        activeRow.id !== overRow.id
      ) {
        workspace.moveNodeToFolder(activeRow.reorderableKind, activeRow.id, overRow.id);
        return;
      }

      // Reordering within the same sibling parent group.
      if (
        activeRow.reorderableKind === overRow.reorderableKind &&
        activeRow.parentId === overRow.parentId &&
        activeRow.section === overRow.section
      ) {
        const siblings = projection.allRows.filter(
          (r) =>
            r.reorderableKind === activeRow.reorderableKind &&
            r.parentId === activeRow.parentId &&
            r.section === activeRow.section,
        );
        const targetIndex = siblings.findIndex((r) => r.rowKey === overRow.rowKey);
        if (targetIndex >= 0) {
          workspace.reorderNode(activeRow.reorderableKind, activeRow.id, { targetIndex });
        }
      }
    },
    [projection.allRows, workspace],
  );

  const handleRowKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>, row: AnalyzeTreeFlatRow, flatIndex: number) => {
      if (renamingRowKey === row.rowKey) return;

      // Keyboard reorder: Alt+ArrowUp / Alt+ArrowDown
      if (event.altKey && row.reorderableKind) {
        if (event.key === "ArrowUp") {
          event.preventDefault();
          workspace.reorderNode(row.reorderableKind, row.id, { direction: "up" });
          return;
        }
        if (event.key === "ArrowDown") {
          event.preventDefault();
          workspace.reorderNode(row.reorderableKind, row.id, { direction: "down" });
          return;
        }
      }

      if (event.key === "F2") {
        event.preventDefault();
        startRename(row);
        return;
      }

      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "d") {
        event.preventDefault();
        handleDuplicateRow(row);
        return;
      }

      if (event.key === "Delete") {
        event.preventDefault();
        handleDeleteRow(row);
        return;
      }

      if (event.key === "ArrowRight" && row.expandable && !row.expanded) {
        event.preventDefault();
        toggleExpand(row);
        return;
      }

      if (event.key === "ArrowLeft" && row.expandable && row.expanded) {
        event.preventDefault();
        toggleExpand(row);
        return;
      }

      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        handleSelectRow(row);
        return;
      }

      const nextIndex = computeNextTreeRowIndex(flatIndex, projection.allRows.length, event.key);
      if (nextIndex !== null && nextIndex !== flatIndex) {
        event.preventDefault();
        const nextRow = projection.allRows[nextIndex];
        if (nextRow) {
          handleSelectRow(nextRow);
          const container = event.currentTarget.closest('[role="tree"]');
          const escapedKey =
            typeof globalThis.CSS?.escape === "function"
              ? globalThis.CSS.escape(nextRow.rowKey)
              : nextRow.rowKey.replace(/"/g, '\\"');
          const nextEl = container?.querySelector<HTMLElement>(
            `[data-analyze-tree-row="${escapedKey}"]`,
          );
          nextEl?.focus();
        }
      }
    },
    [
      handleDeleteRow,
      handleDuplicateRow,
      handleSelectRow,
      projection.allRows,
      renamingRowKey,
      startRename,
      toggleExpand,
      workspace,
    ],
  );

  const renderContextMenuItems = (row: AnalyzeTreeFlatRow) => {
    if (row.kind === "solver-stage" && row.solverStage) {
      const stage = row.solverStage;
      const fftDraft = resolveStageFftDraft(stage, availabilityContext, ANALYZE_MODULE_REGISTRY);
      return (
        <>
          <ContextMenuItem onSelect={() => handleSelectRow(row)}>
            <Eye aria-hidden="true" size={14} />
            <span>Inspect solver result</span>
          </ContextMenuItem>
          {!stage.isArchiveBacked ? (
            <ContextMenuItem onSelect={() => navigateToStudyStage(kernel, stage)}>
              <ExternalLink aria-hidden="true" size={14} />
              <span>Open stage in Study</span>
            </ContextMenuItem>
          ) : null}
          {fftDraft ? (
            <ContextMenuItem
              onSelect={() =>
                configure(fftDraft, input => createAnalyzeDraftInstance(input, {
                  analyzeWorkspace: workspace,
                  analysisContext: contextStore,
                  layout: kernel?.layout,
                }))
              }
            >
              <Plus aria-hidden="true" size={14} />
              <span>Add FFT Spectrum in Postprocessing…</span>
            </ContextMenuItem>
          ) : null}
        </>
      );
    }

    if (row.kind === "source") {
      return (
        <>
          <ContextMenuItem onSelect={() => openCatalogView("modules")}>
            <Plus aria-hidden="true" size={14} />
            <span>Add analysis…</span>
          </ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem onSelect={() => handleDeleteRow(row)}>
            <Trash2 aria-hidden="true" size={14} />
            <span>Remove from tree</span>
          </ContextMenuItem>
        </>
      );
    }

    if (row.kind === "folder") {
      return (
        <>
          <ContextMenuItem onSelect={() => openCatalogView("modules")}>
            <Plus aria-hidden="true" size={14} />
            <span>Add analysis…</span>
          </ContextMenuItem>
          <ContextMenuItem onSelect={() => startRename(row)}>
            <Pencil aria-hidden="true" size={14} />
            <span>Rename</span>
          </ContextMenuItem>
          <ContextMenuItem
            onSelect={() => workspace.reorderNode("folder", row.id, { direction: "up" })}
          >
            <ArrowUp aria-hidden="true" size={14} />
            <span>Move up</span>
          </ContextMenuItem>
          <ContextMenuItem
            onSelect={() => workspace.reorderNode("folder", row.id, { direction: "down" })}
          >
            <ArrowDown aria-hidden="true" size={14} />
            <span>Move down</span>
          </ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem onSelect={() => handleDeleteRow(row)}>
            <Trash2 aria-hidden="true" size={14} />
            <span>Delete folder (keep items)</span>
          </ContextMenuItem>
        </>
      );
    }

    if (row.kind === "analytical-model") {
      return (
        <>
          <ContextMenuItem onSelect={() => handleSelectRow(row)}>
            <Play aria-hidden="true" size={14} />
            <span>Open model inspector</span>
          </ContextMenuItem>
          <ContextMenuItem onSelect={() => handleDuplicateRow(row)}>
            <Copy aria-hidden="true" size={14} />
            <span>Duplicate</span>
          </ContextMenuItem>
          <ContextMenuItem onSelect={() => startRename(row)}>
            <Pencil aria-hidden="true" size={14} />
            <span>Rename</span>
          </ContextMenuItem>
          <ContextMenuItem
            onSelect={() =>
              workspace.reorderNode("analytical-model", row.id, { direction: "up" })
            }
          >
            <ArrowUp aria-hidden="true" size={14} />
            <span>Move up</span>
          </ContextMenuItem>
          <ContextMenuItem
            onSelect={() =>
              workspace.reorderNode("analytical-model", row.id, { direction: "down" })
            }
          >
            <ArrowDown aria-hidden="true" size={14} />
            <span>Move down</span>
          </ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem onSelect={() => handleDeleteRow(row)}>
            <Trash2 aria-hidden="true" size={14} />
            <span>Delete</span>
          </ContextMenuItem>
        </>
      );
    }

    if (row.kind === "analysis-instance" && row.instance) {
      const spectrum = spectrumViewInput(row.instance);
      const canRevert =
        row.instance.status === "stale" || row.instance.committedParams !== null;
      return (
        <>
          <ContextMenuItem onSelect={() => handleSelectRow(row)}>
            <Play aria-hidden="true" size={14} />
            <span>{spectrum ? "Inspect linked spectrum" : "Inspect & Compute"}</span>
          </ContextMenuItem>
          {!spectrum && (
            <ContextMenuItem
              disabled={!canRevert}
              onSelect={() => workspace.revertInstance(row.id)}
            >
              <RotateCcw aria-hidden="true" size={14} />
              <span>Revert to last Compute</span>
            </ContextMenuItem>
          )}
          <ContextMenuItem onSelect={() => handleDuplicateRow(row)}>
            <Copy aria-hidden="true" size={14} />
            <span>Duplicate</span>
          </ContextMenuItem>
          <ContextMenuItem onSelect={() => handleCompareWith(row)}>
            <GitCompare aria-hidden="true" size={14} />
            <span>Compare with…</span>
          </ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem onSelect={() => startRename(row)}>
            <Pencil aria-hidden="true" size={14} />
            <span>Rename</span>
          </ContextMenuItem>
          <ContextMenuItem
            onSelect={() =>
              workspace.reorderNode("analysis-instance", row.id, { direction: "up" })
            }
          >
            <ArrowUp aria-hidden="true" size={14} />
            <span>Move up</span>
          </ContextMenuItem>
          <ContextMenuItem
            onSelect={() =>
              workspace.reorderNode("analysis-instance", row.id, { direction: "down" })
            }
          >
            <ArrowDown aria-hidden="true" size={14} />
            <span>Move down</span>
          </ContextMenuItem>
          {analysisFolders.length > 0 ? (
            <ContextMenuSub>
              <ContextMenuSubTrigger>
                <Folder aria-hidden="true" size={14} />
                <span>Move to folder</span>
              </ContextMenuSubTrigger>
              <ContextMenuSubContent>
                <ContextMenuItem
                  onSelect={() =>
                    workspace.moveNodeToFolder("analysis-instance", row.id, null)
                  }
                >
                  <span>Top level</span>
                </ContextMenuItem>
                {analysisFolders.map((folder) => (
                  <ContextMenuItem
                    key={folder.folderId}
                    onSelect={() =>
                      workspace.moveNodeToFolder(
                        "analysis-instance",
                        row.id,
                        folder.folderId,
                      )
                    }
                  >
                    <span>{folder.label}</span>
                  </ContextMenuItem>
                ))}
              </ContextMenuSubContent>
            </ContextMenuSub>
          ) : null}
          <ContextMenuSeparator />
          <ContextMenuItem onSelect={() => handleDeleteRow(row)}>
            <Trash2 aria-hidden="true" size={14} />
            <span>Delete</span>
          </ContextMenuItem>
        </>
      );
    }

    if (row.kind === "analysis-reference") {
      return (
        <ContextMenuItem onSelect={() => handleDeleteRow(row)}>
          <Trash2 aria-hidden="true" size={14} />
          <span>Detach reference</span>
        </ContextMenuItem>
      );
    }

    return null;
  };

  const flatIndexByRowKey = useMemo(
    () => new Map(projection.allRows.map((row, idx) => [row.rowKey, idx] as const)),
    [projection.allRows],
  );

  const [saveStatus, setSaveStatus] = useState<{
    readonly state: "idle" | "saving" | "saved" | "error";
    readonly message: string | null;
  }>({ state: "idle", message: null });

  const handleSaveWorkspace = useCallback(async () => {
    setSaveStatus({ state: "saving", message: "Saving workspace…" });
    try {
      if (kernel?.commands?.get(ANALYZE_SAVE_WORKSPACE_COMMAND_ID)) {
        const res = await kernel.commands.execute(
          ANALYZE_SAVE_WORKSPACE_COMMAND_ID,
          createCommandContext("analysis-plots", kernel, {
            analysisContext: contextStore,
            analyzeWorkspace: workspace,
          }),
        );
        if (res.status === "completed") {
          setSaveStatus({
            state: "saved",
            message: res.message ?? "Saved workspace.",
          });
        } else {
          setSaveStatus({
            state: "error",
            message: res.message ?? "Failed to save workspace.",
          });
        }
        return;
      }
      const outcome = await saveAnalyzeWorkspace({
        api: kernel?.api,
        analysisContext: contextStore,
        analyzeWorkspace: workspace,
        derivedRegistry: kernel?.derivedDatasets,
        layout: kernel?.layout,
      });
      if (outcome.ok) {
        setSaveStatus({
          state: "saved",
          message: `Saved (r${outcome.revision ?? 1})`,
        });
      } else {
        setSaveStatus({
          state: "error",
          message: outcome.error ?? "Failed to save workspace.",
        });
      }
    } catch (error) {
      setSaveStatus({
        state: "error",
        message: error instanceof Error ? error.message : "Failed to save workspace.",
      });
    }
  }, [contextStore, kernel, workspace]);

  return (
    <TooltipProvider delayDuration={300}>
      {dialog}
      <div className="fm-analyze-tree" data-analyze-tree-panel="true">
        <div className="fm-analyze-tree__header">
          <div className="fm-analyze-tree__title-row">
            <h2 className="fm-analyze-tree__title">Analyze Tree</h2>
            <div className="fm-analyze-tree__header-actions">
              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    aria-label="Save Analyze Workspace"
                    data-analyze-tree-save="true"
                    data-save-state={saveStatus.state}
                    disabled={saveStatus.state === "saving"}
                    size="icon"
                    type="button"
                    variant="ghost"
                    onClick={() => void handleSaveWorkspace()}
                  >
                    <Save aria-hidden="true" size={15} />
                  </Button>
                </TooltipTrigger>
                <TooltipContent side="bottom">
                  {state.sidecarMeta.revision !== null
                    ? `Save Workspace (r${state.sidecarMeta.revision})`
                    : "Save Workspace"}
                </TooltipContent>
              </Tooltip>
              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    aria-label="New analysis folder"
                    data-analyze-tree-new-folder="true"
                    size="icon"
                    type="button"
                    variant="ghost"
                    onClick={handleCreateFolder}
                  >
                    <FolderPlus aria-hidden="true" size={15} />
                  </Button>
                </TooltipTrigger>
                <TooltipContent side="bottom">New folder</TooltipContent>
              </Tooltip>
              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    aria-label="Add analysis from catalog"
                    data-analyze-tree-add-analysis="true"
                    size="icon"
                    type="button"
                    variant="ghost"
                    onClick={() => openCatalogView("modules")}
                  >
                    <Plus aria-hidden="true" size={15} />
                  </Button>
                </TooltipTrigger>
                <TooltipContent side="bottom">Add Analysis</TooltipContent>
              </Tooltip>
            </div>
          </div>

          <InputGroup className="fm-analyze-tree__search">
            <InputGroupAddon align="inline-start">
              <Search aria-hidden="true" size={13} />
            </InputGroupAddon>
            <InputGroupInput
              aria-label="Filter Analyze Tree"
              placeholder="Filter sources, models, analyses…"
              value={state.searchQuery}
              onChange={(event) => workspace.setSearchQuery(event.target.value)}
            />
            {state.searchQuery ? (
              <InputGroupAddon align="inline-end">
                <InputGroupButton
                  aria-label="Clear tree filter"
                  size="icon"
                  type="button"
                  onClick={() => workspace.setSearchQuery("")}
                >
                  <X aria-hidden="true" size={12} />
                </InputGroupButton>
              </InputGroupAddon>
            ) : null}
          </InputGroup>
          {saveStatus.message ? (
            <div
              className="mt-1.5 flex items-center justify-between gap-2 text-xs text-fm-muted"
              data-analyze-tree-save-status={saveStatus.state}
              role={saveStatus.state === "error" ? "alert" : "status"}
            >
              <span className="truncate">{saveStatus.message}</span>
              {state.sidecarMeta.revision !== null ? (
                <Badge variant="secondary">r{state.sidecarMeta.revision}</Badge>
              ) : null}
            </div>
          ) : null}

          {/* Shared Data Sources selector above the 3 working sections */}
          <div className="fm-analyze-tree__source-bar" data-analyze-shared-source-switcher="true">
            <div className="fm-analyze-tree__source-bar-head">
              <span className="fm-analyze-tree__section-title">Data Sources</span>
              <div className="fm-analyze-tree__section-actions">
                <Badge variant="secondary">{state.sources.length}</Badge>
                <Tooltip>
                  <TooltipTrigger asChild>
                    <Button
                      aria-label="Choose analysis"
                      data-analyze-tree-home="true"
                      size="icon"
                      type="button"
                      variant="ghost"
                      onClick={() => {
                        if (activeSource) {
                          workspace.select({ kind: "source", sourceId: activeSource.id });
                          contextStore.setActiveSource(activeSource);
                        } else {
                          workspace.select({ kind: "none" });
                          contextStore.setActiveModuleId("analysis.runs");
                        }
                      }}
                    >
                      <House aria-hidden="true" size={14} />
                    </Button>
                  </TooltipTrigger>
                  <TooltipContent side="right">Choose analysis</TooltipContent>
                </Tooltip>
                <Tooltip>
                  <TooltipTrigger asChild>
                    <Button
                      aria-label="Open archive or trajectory file"
                      data-analyze-open-archive-toggle="true"
                      size="icon"
                      type="button"
                      variant="ghost"
                      onClick={() => setOpenArchiveInputVisible((v) => !v)}
                    >
                      <Plus aria-hidden="true" size={13} />
                    </Button>
                  </TooltipTrigger>
                  <TooltipContent side="right">
                    Open .zarr, .zarr.zip, or .h5 archive
                  </TooltipContent>
                </Tooltip>
              </div>
            </div>

            {state.sources.length > 0 ? (
              <Select
                value={activeSourceId ?? ""}
                onValueChange={(sourceId) => {
                  const matched = state.sources.find((s) => s.id === sourceId);
                  if (!matched) return;
                  workspace.select({ kind: "source", sourceId: matched.id });
                  contextStore.setActiveSource(matched);
                }}
              >
                <SelectTrigger
                  aria-label="Shared data source selector"
                  className="fm-analyze-tree__source-select"
                  data-analyze-tree-source-select="true"
                >
                  <SelectValue placeholder="Select data source…" />
                </SelectTrigger>
                <SelectContent>
                  {state.sources.map((src) => (
                    <SelectItem key={src.id} value={src.id}>
                      {src.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            ) : (
              <p className="fm-analyze-tree__empty">
                Open a study or a Zarr or HDF5 file.
              </p>
            )}

            {openArchiveInputVisible ? (
              <div className="fm-analyze-tree__archive-form" data-analyze-archive-form="true">
                <Input
                  aria-label="Archive or trajectory path (.zarr, .zarr.zip, .h5)"
                  placeholder="/path/to/trajectory.zarr or .h5"
                  value={archivePathDraft}
                  onChange={(e) => setArchivePathDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      handleOpenArchivePath();
                    }
                  }}
                />
                <Button
                  disabled={!archivePathDraft.trim()}
                  disabledReason="Enter a file path."
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={handleOpenArchivePath}
                >
                  Open
                </Button>
              </div>
            ) : null}
          </div>
        </div>

        <ScrollArea className="fm-analyze-tree__scroll">
          <DndContext
            collisionDetection={closestCenter}
            sensors={sensors}
            onDragEnd={handleDragEnd}
          >
            <div
              aria-label="Analyze Tree hierarchy"
              className="fm-analyze-tree__body"
              role="tree"
            >
              {projection.sections.map((section) => (
                <section
                  aria-label={section.title}
                  className="fm-analyze-tree__section"
                  data-analyze-tree-section={section.section}
                  key={section.section}
                >
                  <div className="fm-analyze-tree__section-head">
                    <span className="fm-analyze-tree__section-title">
                      {section.title}
                    </span>
                    <div className="fm-analyze-tree__section-actions">
                      <Badge variant="secondary">{section.totalCount}</Badge>
                      {section.section === "analytical-studies" ? (
                        <>
                          <Tooltip>
                            <TooltipTrigger asChild>
                              <Button
                                aria-label="Analytical Model Library"
                                data-analyze-open-library="true"
                                size="icon"
                                type="button"
                                variant="ghost"
                                onClick={handleAddAnalyticalModel}
                              >
                                <BookOpen aria-hidden="true" size={13} />
                              </Button>
                            </TooltipTrigger>
                            <TooltipContent side="right">
                              Analytical Model Library
                            </TooltipContent>
                          </Tooltip>
                          <Tooltip>
                            <TooltipTrigger asChild>
                              <Button
                                aria-label="Add Analytical Study"
                                data-analyze-add-model="true"
                                size="icon"
                                type="button"
                                variant="ghost"
                                onClick={handleAddAnalyticalStudy}
                              >
                                <Plus aria-hidden="true" size={13} />
                              </Button>
                            </TooltipTrigger>
                            <TooltipContent side="right">
                              Add Analytical Study
                            </TooltipContent>
                          </Tooltip>
                        </>
                      ) : section.section === "postprocessing" ? (
                        <Tooltip>
                          <TooltipTrigger asChild>
                            <Button
                              aria-label="Add Analysis"
                              data-analyze-add-postprocessing="true"
                              size="icon"
                              type="button"
                              variant="ghost"
                              onClick={() => openCatalogView("modules")}
                            >
                              <Plus aria-hidden="true" size={13} />
                            </Button>
                          </TooltipTrigger>
                          <TooltipContent side="right">Add Analysis</TooltipContent>
                        </Tooltip>
                      ) : null}
                    </div>
                  </div>

                  {section.rows.length === 0 ? (
                    <p className="fm-analyze-tree__empty">
                      {state.searchQuery.trim()
                        ? "No matching entries."
                        : section.section === "solver-results"
                          ? "Study stages and saved results appear here."
                          : section.section === "analytical-studies"
                            ? "No analytical studies or models yet. Open Analytical Model Library."
                            : "Add a postprocessing analysis from the catalog."}
                    </p>
                  ) : (
                    <SortableContext
                      items={section.rows.map((r) => r.rowKey)}
                      strategy={verticalListSortingStrategy}
                    >
                      <div className="fm-analyze-tree__rows">
                        {section.rows.map((row) => {
                          const flatIndex = flatIndexByRowKey.get(row.rowKey) ?? 0;
                          const Icon = rowIcon(row);
                          const isRenaming = renamingRowKey === row.rowKey;
                          const menuItems = renderContextMenuItems(row);

                          const rowNode = (
                            <div
                              aria-disabled={row.kind === "analysis-view" && row.disabledReason ? true : undefined}
                              aria-expanded={row.expandable ? row.expanded : undefined}
                              aria-level={row.depth + 1}
                              aria-selected={row.selected}
                              className={cn(
                                "fm-analyze-tree__row",
                                row.selected && "fm-analyze-tree__row--selected",
                              )}
                              data-analyze-tree-kind={row.kind}
                              data-study-stage={row.kind === "solver-stage" && row.subtitle ? "true" : undefined}
                              data-analyze-tree-row={row.rowKey}
                              data-selected={row.selected ? "true" : undefined}
                              data-status={row.status ?? undefined}
                              role="treeitem"
                              style={
                                {
                                  "--fm-tree-depth": row.depth,
                                } as CSSProperties
                              }
                              tabIndex={row.selected || flatIndex === 0 ? 0 : -1}
                              onClick={() => handleSelectRow(row)}
                              onDoubleClick={() => startRename(row)}
                              onKeyDown={(e) => handleRowKeyDown(e, row, flatIndex)}
                            >
                              {row.expandable ? (
                                <Button
                                  aria-label={row.expanded ? "Collapse" : "Expand"}
                                  className="fm-analyze-tree__chevron"
                                  size="icon"
                                  tabIndex={-1}
                                  type="button"
                                  variant="ghost"
                                  onClick={(event) => {
                                    event.stopPropagation();
                                    toggleExpand(row);
                                  }}
                                >
                                  {row.expanded ? (
                                    <ChevronDown aria-hidden="true" size={13} />
                                  ) : (
                                    <ChevronRight aria-hidden="true" size={13} />
                                  )}
                                </Button>
                              ) : (
                                <span
                                  aria-hidden="true"
                                  className="fm-analyze-tree__chevron-spacer"
                                />
                              )}

                              <Icon
                                aria-hidden="true"
                                className="fm-analyze-tree__row-icon"
                                size={14}
                              />

                              {isRenaming ? (
                                <Input
                                  aria-label={`Rename ${row.label}`}
                                  autoFocus
                                  className="fm-analyze-tree__rename-input"
                                  value={renameDraft}
                                  onBlur={() => commitRename(row)}
                                  onChange={(e) => setRenameDraft(e.target.value)}
                                  onClick={(e) => e.stopPropagation()}
                                  onKeyDown={(e) => {
                                    if (e.key === "Enter") {
                                      e.preventDefault();
                                      commitRename(row);
                                    } else if (e.key === "Escape") {
                                      e.preventDefault();
                                      setRenamingRowKey(null);
                                    }
                                  }}
                                />
                              ) : (
                                <span
                                  className="fm-analyze-tree__row-label"
                                  title={row.disabledReason ? `${row.label} · ${row.disabledReason}` : row.label}
                                >
                                  {row.label}
                                </span>
                              )}

                              {row.kind === "solver-stage" && row.subtitle ? (
                                <span className="fm-analyze-tree__stage-detail">{row.subtitle}</span>
                              ) : null}
                              {row.badgeText ? (
                                <span
                                  className="fm-analyze-tree__row-badge"
                                  data-status={row.status ?? undefined}
                                >
                                  {row.badgeText}
                                </span>
                              ) : null}

                              {row.kind === "analysis-instance" ||
                              row.kind === "analytical-model" ||
                              row.kind === "folder" ? (
                                <DropdownMenu>
                                  <DropdownMenuTrigger asChild>
                                    <Button
                                      aria-label={`Actions for ${row.label}`}
                                      className="fm-analyze-tree__row-menu"
                                      size="icon"
                                      tabIndex={-1}
                                      type="button"
                                      variant="ghost"
                                      onClick={(e) => e.stopPropagation()}
                                    >
                                      <Ellipsis aria-hidden="true" size={13} />
                                    </Button>
                                  </DropdownMenuTrigger>
                                  <DropdownMenuContent align="end">
                                    <DropdownMenuItem onSelect={() => startRename(row)}>
                                      <Pencil aria-hidden="true" size={13} />
                                      <span>Rename</span>
                                    </DropdownMenuItem>
                                    {row.kind !== "folder" ? (
                                      <DropdownMenuItem
                                        onSelect={() => handleDuplicateRow(row)}
                                      >
                                        <Copy aria-hidden="true" size={13} />
                                        <span>Duplicate</span>
                                      </DropdownMenuItem>
                                    ) : null}
                                    {row.reorderableKind ? (
                                      <>
                                        <DropdownMenuItem
                                          onSelect={() =>
                                            workspace.reorderNode(
                                              row.reorderableKind!,
                                              row.id,
                                              { direction: "up" },
                                            )
                                          }
                                        >
                                          <ArrowUp aria-hidden="true" size={13} />
                                          <span>Move up</span>
                                        </DropdownMenuItem>
                                        <DropdownMenuItem
                                          onSelect={() =>
                                            workspace.reorderNode(
                                              row.reorderableKind!,
                                              row.id,
                                              { direction: "down" },
                                            )
                                          }
                                        >
                                          <ArrowDown aria-hidden="true" size={13} />
                                          <span>Move down</span>
                                        </DropdownMenuItem>
                                      </>
                                    ) : null}
                                    <DropdownMenuSeparator />
                                    <DropdownMenuItem onSelect={() => handleDeleteRow(row)}>
                                      <Trash2 aria-hidden="true" size={13} />
                                      <span>Delete</span>
                                    </DropdownMenuItem>
                                  </DropdownMenuContent>
                                </DropdownMenu>
                              ) : null}
                            </div>
                          );

                          return (
                            <SortableTreeRowWrapper key={row.rowKey} row={row}>
                              {menuItems ? (
                                <ContextMenu>
                                  <ContextMenuTrigger asChild>{rowNode}</ContextMenuTrigger>
                                  <ContextMenuContent>{menuItems}</ContextMenuContent>
                                </ContextMenu>
                              ) : (
                                rowNode
                              )}
                            </SortableTreeRowWrapper>
                          );
                        })}
                      </div>
                    </SortableContext>
                  )}
                </section>
              ))}
            </div>
          </DndContext>
        </ScrollArea>

        <AlertDialog
          open={blockedDelete !== null}
          onOpenChange={(open) => {
            if (!open) setBlockedDelete(null);
          }}
        >
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>{blockedDelete?.title}</AlertDialogTitle>
              <AlertDialogDescription>
                {blockedDelete?.reason} Detach, rebind, or pin dependent analyses first:
              </AlertDialogDescription>
            </AlertDialogHeader>
            {blockedDelete && blockedDelete.consumers.length > 0 ? (
              <ul className="fm-analyze-tree__consumer-list">
                {blockedDelete.consumers.map((consumer, idx) => (
                  <li key={`${consumer.label}-${idx}`}>
                    {consumer.label} ({consumer.kind})
                  </li>
                ))}
              </ul>
            ) : null}
            <AlertDialogFooter>
              <AlertDialogCancel>Close</AlertDialogCancel>
              <AlertDialogAction onClick={() => setBlockedDelete(null)}>
                Understood
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </div>
    </TooltipProvider>
  );
}
