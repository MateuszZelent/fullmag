import { describeSpectrumView } from "@/kernel/analysis";
import type {
  AnalysisFolderNode,
  AnalysisInstance,
  AnalysisInstanceStatus,
  AnalysisSource,
  AnalysisViewNode,
  AnalyticalModelInstance,
  AnalyticalReferenceBinding,
  AnalyzeTreeSelection,
  AnalyzeWorkspaceRuntimeState,
  AnalyzeWorkspaceState,
  SolverResultProductDescriptor,
  SolverResultStageNode,
  SolverResultStageStatus,
} from "@/kernel/analysis";

export type AnalyzeTreeSectionId =
  | "solver-results"
  | "postprocessing"
  | "analytical-studies";

export type AnalyzeTreeRowKind =
  | "source"
  | "solver-stage"
  | "solver-product"
  | "folder"
  | "analytical-model"
  | "analysis-instance"
  | "analysis-view"
  | "analysis-reference";

export interface AnalyzeTreeFlatRow {
  readonly rowKey: string;
  readonly kind: AnalyzeTreeRowKind;
  readonly section: "sources" | AnalyzeTreeSectionId;
  readonly id: string;
  readonly label: string;
  readonly depth: number;
  readonly parentId: string | null;
  readonly expandable: boolean;
  readonly expanded: boolean;
  readonly selected: boolean;
  readonly status?:
    | AnalysisInstanceStatus
    | SolverResultStageStatus
    | "inspecting"
    | "error";
  readonly badgeText?: string;
  readonly subtitle?: string;
  readonly requiresCompute?: boolean;
  readonly disabledReason?: string | null;
  readonly source?: AnalysisSource;
  readonly solverStage?: SolverResultStageNode;
  readonly solverProduct?: SolverResultProductDescriptor;
  readonly folder?: AnalysisFolderNode;
  readonly model?: AnalyticalModelInstance;
  readonly instance?: AnalysisInstance;
  readonly view?: AnalysisViewNode;
  readonly reference?: AnalyticalReferenceBinding;
  readonly selection: AnalyzeTreeSelection;
  /** Reorderable entity identity (folder, instance, or analytical model). */
  readonly reorderableKind?: "analysis-instance" | "analytical-model" | "folder";
}

export interface AnalyzeTreeSectionProjection {
  readonly section: AnalyzeTreeSectionId;
  readonly title: string;
  readonly totalCount: number;
  readonly rows: readonly AnalyzeTreeFlatRow[];
}

export interface AnalyzeTreeProjection {
  /** Shared Data Sources available above the 3 working sections. */
  readonly sourceRows: readonly AnalyzeTreeFlatRow[];
  /** Three canonical working sections: Solver Results, Postprocessing, Analytical Studies. */
  readonly sections: readonly AnalyzeTreeSectionProjection[];
  readonly allRows: readonly AnalyzeTreeFlatRow[];
  readonly matchCount: number;
}

function matchesQuery(query: string, ...fields: readonly (string | null | undefined)[]): boolean {
  if (!query) return true;
  for (const field of fields) {
    if (field && field.toLowerCase().includes(query)) return true;
  }
  return false;
}

function isSelectionMatch(a: AnalyzeTreeSelection, b: AnalyzeTreeSelection): boolean {
  if (a.kind !== b.kind) return false;
  switch (a.kind) {
    case "none":
      return true;
    case "source":
      return b.kind === "source" && a.sourceId === b.sourceId;
    case "solver-result":
      return (
        b.kind === "solver-result" &&
        a.sourceId === b.sourceId &&
        a.stageId === b.stageId &&
        (a.productId ?? null) === (b.productId ?? null)
      );
    case "analytical-model":
      return b.kind === "analytical-model" && a.modelInstanceId === b.modelInstanceId;
    case "folder":
      return b.kind === "folder" && a.folderId === b.folderId;
    case "analysis-reference":
      return (
        b.kind === "analysis-reference" &&
        a.instanceId === b.instanceId &&
        a.referenceId === b.referenceId
      );
    case "analysis-instance":
      return (
        b.kind === "analysis-instance" &&
        a.instanceId === b.instanceId &&
        (a.viewId ?? null) === (b.viewId ?? null)
      );
  }
}

export function formatInstanceStatusLabel(status: AnalysisInstanceStatus): string {
  switch (status) {
    case "draft":
      return "Draft";
    case "running":
      return "Running";
    case "ready":
      return "Ready";
    case "stale":
      return "Stale";
    case "failed":
      return "Failed";
  }
}

/** Selection takes priority. Model and folder selections keep the previous data source. */
export function resolveAnalyzeSource(
  state: Pick<AnalyzeWorkspaceState, "sources" | "selection">,
  contextSourceId: string | null,
): AnalysisSource | null {
  const { selection, sources } = state;
  if (selection.kind === "source" || selection.kind === "solver-result") {
    const selected = sources.find((source) => source.id === selection.sourceId);
    if (selected) return selected;
  }
  return sources.find((source) => source.id === contextSourceId) ?? sources[0] ?? null;
}

export function solverStagesForSource(
  stages: readonly SolverResultStageNode[],
  sourceId?: string | null,
): readonly SolverResultStageNode[] {
  return sourceId ? stages.filter((stage) => stage.sourceId === sourceId) : stages;
}

export function formatSolverStageLabel(stage: SolverResultStageNode): string {
  if (stage.targetModuleId !== "analysis.eigensolve") return stage.label;
  const mode = stage.metadata?.calculationMode;
  const qualifier = stage.isMultiK
    ? "Multi-k"
    : mode === "fmr_modal" || mode === "fmr_modal_driven"
      ? "FMR"
      : null;
  if (!qualifier || stage.label.toLowerCase().includes(qualifier.toLowerCase())) {
    return stage.label;
  }
  return `${stage.label} · ${qualifier}`;
}

export function formatSolverStageDetail(stage: SolverResultStageNode): string | undefined {
  if (stage.isArchiveBacked) return undefined;
  const count = stage.metadata?.modeCount;
  const ordinal = `Stage ${stage.entryIndex + 1}`;
  return typeof count === "number"
    ? `${ordinal} · ${count} ${count === 1 ? "mode" : "modes"}`
    : ordinal;
}

export function formatSolverStageStatusLabel(status: SolverResultStageStatus): string {
  switch (status) {
    case "pending":
      return "Pending";
    case "running":
      return "Running";
    case "partial":
      return "Partial";
    case "ready":
      return "Ready";
    case "stale":
      return "Stale";
    case "failed":
      return "Failed";
    case "unavailable":
      return "Unavailable";
  }
}

/**
 * Pure projection of `AnalyzeWorkspaceState` into:
 * - Shared `sourceRows` (rendered in the shared Data Sources selector above the tree)
 * - Three canonical working sections:
 *   1. `Solver Results` (automatic from Study stages & inspected archives)
 *   2. `Postprocessing` (user-added transform instances, folders, views, references)
 *   3. `Analytical Studies` (shared analytical models & standalone Analytical Studies)
 *
 * Search filtering strictly keeps every ancestor along the path to matching nodes.
 */
export function buildAnalyzeTreeProjection(
  state: AnalyzeWorkspaceState | AnalyzeWorkspaceRuntimeState,
  expandedNodeIds: ReadonlySet<string> = new Set(),
  options?: {
    /** Optional active source filter for Solver Results when multiple sources are loaded. */
    readonly activeSourceId?: string | null;
  },
): AnalyzeTreeProjection {
  const query = state.searchQuery.trim().toLowerCase();
  const isSearching = query.length > 0;
  const inspections = "sourceInspections" in state ? state.sourceInspections : {};
  const solverResults = "solverResults" in state ? state.solverResults : [];

  // Shared Data Sources (rendered in switcher above the 3 sections)
  const sourceRows: AnalyzeTreeFlatRow[] = [];
  for (const source of state.sources) {
    const inspection = inspections[source.id];
    const domainCount = inspection?.metadata?.domainCount;
    const discretization =
      source.kind === "active-study" || source.kind === "saved-run"
        ? source.discretization
        : undefined;
    const badgeText =
      inspection?.status === "inspecting"
        ? "Inspecting…"
        : inspection?.status === "error"
          ? "Error"
          : domainCount && domainCount > 0
            ? `${domainCount} ${domainCount === 1 ? "domain" : "domains"}`
            : discretization?.toUpperCase();

    if (
      !matchesQuery(
        query,
        source.label,
        source.id,
        source.kind,
        discretization,
        source.kind === "saved-run" ? source.runId : null,
      )
    ) {
      continue;
    }

    const selection: AnalyzeTreeSelection = { kind: "source", sourceId: source.id };
    sourceRows.push({
      rowKey: `source:${source.id}`,
      kind: "source",
      section: "sources",
      id: source.id,
      label: source.label,
      depth: 0,
      parentId: null,
      expandable: false,
      expanded: false,
      selected: isSelectionMatch(state.selection, selection),
      status:
        inspection?.status === "inspecting"
          ? "inspecting"
          : inspection?.status === "error"
            ? "error"
            : undefined,
      badgeText,
      subtitle: source.kind,
      source,
      selection,
    });
  }

  // 1. Solver Results (automatic 1:1 from Study stages & inspected archives)
  const filteredSolverStages = solverStagesForSource(solverResults, options?.activeSourceId);

  const solverRows: AnalyzeTreeFlatRow[] = [];
  for (const stage of filteredSolverStages) {
    const label = formatSolverStageLabel(stage);
    const detail = formatSolverStageDetail(stage);
    const selfMatch = matchesQuery(
      query,
      label,
      detail,
      stage.targetModuleId,
      stage.stageId,
      stage.stageKind,
      stage.status,
      stage.isMultiK ? "dispersion multi-k" : null,
    );

    const productRows: AnalyzeTreeFlatRow[] = [];
    for (const product of stage.products) {
      const prodMatch =
        selfMatch ||
        matchesQuery(query, product.label, product.productId, product.kind, product.status);
      if (isSearching && !prodMatch) continue;
      const prodSelection: AnalyzeTreeSelection = {
        kind: "solver-result",
        sourceId: stage.sourceId,
        stageId: stage.stageId,
        productId: product.productId,
      };
      productRows.push({
        rowKey: `solver-product:${stage.nodeId}:${product.productId}`,
        kind: "solver-product",
        section: "solver-results",
        id: product.productId,
        label: product.label,
        depth: 1,
        parentId: stage.nodeId,
        expandable: false,
        expanded: false,
        selected: isSelectionMatch(state.selection, prodSelection),
        status: product.status,
        badgeText:
          product.status === "unavailable"
            ? "No fields"
            : product.status === "pending" && stage.status !== "pending"
              ? "Pending"
              : product.status === "running" && stage.status !== "running"
                ? "Running"
                : undefined,
        disabledReason: product.unavailableReason ?? null,
        solverStage: stage,
        solverProduct: product,
        selection: prodSelection,
      });
    }

    const hasChildren = stage.products.length > 0;
    if (isSearching && !selfMatch && productRows.length === 0) {
      continue;
    }

    const isSelectedStage =
      state.selection.kind === "solver-result" &&
      state.selection.sourceId === stage.sourceId &&
      state.selection.stageId === stage.stageId &&
      (state.selection.productId == null || !hasChildren);
    const isStageOrChildSelected =
      state.selection.kind === "solver-result" &&
      state.selection.sourceId === stage.sourceId &&
      state.selection.stageId === stage.stageId;
    const expanded =
      hasChildren &&
      (isSearching || isStageOrChildSelected || expandedNodeIds.has(stage.nodeId));
    const stageSel: AnalyzeTreeSelection = {
      kind: "solver-result",
      sourceId: stage.sourceId,
      stageId: stage.stageId,
    };

    solverRows.push({
      rowKey: `solver-stage:${stage.nodeId}`,
      kind: "solver-stage",
      section: "solver-results",
      id: stage.nodeId,
      label,
      depth: 0,
      parentId: null,
      expandable: hasChildren,
      expanded,
      selected: isSelectedStage,
      status: stage.status,
      badgeText: formatSolverStageStatusLabel(stage.status),
      subtitle: detail,
      disabledReason: stage.statusReason ?? null,
      solverStage: stage,
      selection: stageSel,
    });
    if (expanded) {
      solverRows.push(...productRows);
    }
  }

  // Helper to build instance + view + reference subtrees for either Postprocessing or Analytical Studies
  const buildInstanceSubtree = (
    inst: AnalysisInstance,
    targetSection: "postprocessing" | "analytical-studies",
    depth: number,
  ): AnalyzeTreeFlatRow[] => {
    const selfMatch = matchesQuery(
      query,
      inst.label,
      inst.moduleId,
      inst.instanceId,
      inst.status,
    );

    const spectrum = describeSpectrumView(inst, state.instances);
    const viewRows: AnalyzeTreeFlatRow[] = [];
    for (const view of inst.views) {
      const viewMatch =
        selfMatch || matchesQuery(query, view.label, view.kind, view.outputKey, view.viewId);
      if (isSearching && !viewMatch) continue;
      const unavailableIfc = view.kind === "ifc" && spectrum?.singleAxis;
      const viewSel: AnalyzeTreeSelection = {
        kind: "analysis-instance",
        instanceId: inst.instanceId,
        viewId: view.viewId,
      };
      viewRows.push({
        rowKey: `view:${inst.instanceId}:${view.viewId}`,
        kind: "analysis-view",
        section: targetSection,
        id: view.viewId,
        label: view.label,
        depth: depth + 1,
        parentId: inst.instanceId,
        expandable: false,
        expanded: false,
        selected: isSelectionMatch(state.selection, viewSel),
        requiresCompute: !spectrum && view.requiresCompute,
        badgeText: unavailableIfc ? "Needs 2D k" : !spectrum && view.requiresCompute ? "Compute" : undefined,
        disabledReason: unavailableIfc ? "IFC requires two wavevector axes. Choose S(kx, ky, f)." : null,
        instance: inst,
        view,
        selection: viewSel,
      });
    }

    const refRows: AnalyzeTreeFlatRow[] = [];
    for (const ref of inst.analyticalRefs) {
      const refMatch =
        selfMatch ||
        matchesQuery(query, ref.label, ref.quantityKind, ref.bindingMode, ref.referenceId);
      if (isSearching && !refMatch) continue;
      const refSel: AnalyzeTreeSelection = {
        kind: "analysis-reference",
        instanceId: inst.instanceId,
        referenceId: ref.referenceId,
      };
      refRows.push({
        rowKey: `ref:${inst.instanceId}:${ref.referenceId}`,
        kind: "analysis-reference",
        section: targetSection,
        id: ref.referenceId,
        label: ref.label,
        depth: depth + 1,
        parentId: inst.instanceId,
        expandable: false,
        expanded: false,
        selected: isSelectionMatch(state.selection, refSel),
        status: ref.status === "stale" ? "stale" : ref.status === "ready" ? "ready" : undefined,
        badgeText: `${ref.bindingMode} · ${ref.quantityKind}`,
        instance: inst,
        reference: ref,
        selection: refSel,
      });
    }

    const hasChildren = inst.views.length > 0 || inst.analyticalRefs.length > 0;
    const childMatched = viewRows.length > 0 || refRows.length > 0;
    if (isSearching && !selfMatch && !childMatched) {
      return [];
    }

    const expanded = hasChildren && (isSearching || expandedNodeIds.has(inst.instanceId));
    const isSelectedParent =
      state.selection.kind === "analysis-instance" &&
      state.selection.instanceId === inst.instanceId &&
      (state.selection.viewId == null || !expanded || inst.views.length === 0);
    const instSel: AnalyzeTreeSelection = {
      kind: "analysis-instance",
      instanceId: inst.instanceId,
      viewId: inst.activeViewId,
    };

    const rows: AnalyzeTreeFlatRow[] = [
      {
        rowKey: `instance:${inst.instanceId}`,
        kind: "analysis-instance",
        section: targetSection,
        id: inst.instanceId,
        label: inst.label,
        depth,
        parentId: inst.folderId,
        expandable: hasChildren,
        expanded,
        selected: isSelectedParent,
        status: spectrum?.stale ? "stale" : inst.status,
        badgeText: spectrum
          ? spectrum.revision ? `${spectrum.status} · r${spectrum.revision}` : spectrum.status
          : formatInstanceStatusLabel(inst.status),
        subtitle: inst.moduleId,
        instance: inst,
        selection: instSel,
        reorderableKind: "analysis-instance",
      },
    ];

    if (expanded) {
      rows.push(...viewRows, ...refRows);
    }
    return rows;
  };

  const foldersBySection = (section: "analytical-models" | "analyses") =>
    state.folders
      .filter((f) => f.section === section)
      .sort((a, b) => a.sortOrder - b.sortOrder || a.folderId.localeCompare(b.folderId));

  const postprocessingInstances = state.instances
    .filter((inst) => inst.moduleId !== "analysis.analytical-study")
    .sort((a, b) => a.sortOrder - b.sortOrder || a.instanceId.localeCompare(b.instanceId));

  const analyticalStudyInstances = state.instances
    .filter((inst) => inst.moduleId === "analysis.analytical-study")
    .sort((a, b) => a.sortOrder - b.sortOrder || a.instanceId.localeCompare(b.instanceId));

  // 2. Postprocessing (user-added instances & folders)
  const postprocessingFolders = foldersBySection("analyses");
  const collectPostprocessingFolder = (
    parentFolderId: string | null,
    depth: number,
  ): AnalyzeTreeFlatRow[] => {
    const collected: AnalyzeTreeFlatRow[] = [];
    const childFolders = postprocessingFolders.filter(
      (f) => f.parentFolderId === parentFolderId,
    );
    for (const folder of childFolders) {
      const folderSelfMatch = matchesQuery(query, folder.label, folder.folderId);
      const childRows = collectPostprocessingFolder(folder.folderId, depth + 1);
      if (!isSearching || folderSelfMatch || childRows.length > 0) {
        const expanded = isSearching ? true : !folder.collapsed;
        const selection: AnalyzeTreeSelection = { kind: "folder", folderId: folder.folderId };
        collected.push({
          rowKey: `folder:${folder.folderId}`,
          kind: "folder",
          section: "postprocessing",
          id: folder.folderId,
          label: folder.label,
          depth,
          parentId: parentFolderId,
          expandable: true,
          expanded,
          selected: isSelectionMatch(state.selection, selection),
          folder,
          selection,
          reorderableKind: "folder",
        });
        if (expanded) {
          collected.push(...childRows);
        }
      }
    }

    const childInstances = postprocessingInstances.filter((i) => i.folderId === parentFolderId);
    for (const inst of childInstances) {
      collected.push(...buildInstanceSubtree(inst, "postprocessing", depth));
    }
    return collected;
  };
  const postprocessingRows = collectPostprocessingFolder(null, 0);

  // 3. Analytical Studies (shared project Analytical Models + standalone Analytical Studies)
  const analyticalFolders = foldersBySection("analytical-models");
  const modelsSorted = [...state.analyticalModels].sort(
    (a, b) => a.sortOrder - b.sortOrder || a.modelInstanceId.localeCompare(b.modelInstanceId),
  );

  const collectAnalyticalFolder = (
    parentFolderId: string | null,
    depth: number,
  ): AnalyzeTreeFlatRow[] => {
    const collected: AnalyzeTreeFlatRow[] = [];
    const childFolders = analyticalFolders.filter(
      (f) => f.parentFolderId === parentFolderId,
    );
    for (const folder of childFolders) {
      const folderSelfMatch = matchesQuery(query, folder.label, folder.folderId);
      const childRows = collectAnalyticalFolder(folder.folderId, depth + 1);
      if (!isSearching || folderSelfMatch || childRows.length > 0) {
        const expanded = isSearching ? true : !folder.collapsed;
        const selection: AnalyzeTreeSelection = { kind: "folder", folderId: folder.folderId };
        collected.push({
          rowKey: `folder:${folder.folderId}`,
          kind: "folder",
          section: "analytical-studies",
          id: folder.folderId,
          label: folder.label,
          depth,
          parentId: parentFolderId,
          expandable: true,
          expanded,
          selected: isSelectionMatch(state.selection, selection),
          folder,
          selection,
          reorderableKind: "folder",
        });
        if (expanded) {
          collected.push(...childRows);
        }
      }
    }

    const childModels = modelsSorted.filter((m) => m.folderId === parentFolderId);
    for (const model of childModels) {
      if (
        !matchesQuery(
          query,
          model.label,
          model.modelId,
          model.modelInstanceId,
          model.formulationId,
        )
      ) {
        continue;
      }
      const selection: AnalyzeTreeSelection = {
        kind: "analytical-model",
        modelInstanceId: model.modelInstanceId,
      };
      collected.push({
        rowKey: `model:${model.modelInstanceId}`,
        kind: "analytical-model",
        section: "analytical-studies",
        id: model.modelInstanceId,
        label: model.label,
        depth,
        parentId: parentFolderId,
        expandable: false,
        expanded: false,
        selected: isSelectionMatch(state.selection, selection),
        status: model.status,
        badgeText:
          model.recordCompatibility?.status === "blocked_read_only"
            ? "Read-Only"
            : formatInstanceStatusLabel(model.status),
        subtitle: model.modelId,
        model,
        selection,
        reorderableKind: "analytical-model",
      });
    }

    // Standalone Analytical Study instances belong to Analytical Studies section
    const childStudies = analyticalStudyInstances.filter(
      (i) => (i.folderId ?? null) === parentFolderId,
    );
    for (const inst of childStudies) {
      collected.push(...buildInstanceSubtree(inst, "analytical-studies", depth));
    }

    return collected;
  };
  const analyticalStudyRows = collectAnalyticalFolder(null, 0);

  const sections: AnalyzeTreeSectionProjection[] = [
    {
      section: "solver-results",
      title: "Solver Results",
      totalCount: filteredSolverStages.length,
      rows: solverRows,
    },
    {
      section: "postprocessing",
      title: "Postprocessing",
      totalCount: postprocessingInstances.length,
      rows: postprocessingRows,
    },
    {
      section: "analytical-studies",
      title: "Analytical Studies",
      totalCount: state.analyticalModels.length + analyticalStudyInstances.length,
      rows: analyticalStudyRows,
    },
  ];

  const allRows = [...solverRows, ...postprocessingRows, ...analyticalStudyRows];
  return {
    sourceRows,
    sections,
    allRows,
    matchCount: allRows.length + sourceRows.length,
  };
}

/**
 * Pure keyboard focus step for the Analyze Tree (`ArrowDown`, `ArrowUp`, `Home`, `End`).
 */
export function computeNextTreeRowIndex(
  currentIndex: number,
  totalRows: number,
  key: string,
): number | null {
  if (totalRows <= 0) return null;
  if (currentIndex < 0 || currentIndex >= totalRows) {
    return key === "End" ? totalRows - 1 : 0;
  }
  switch (key) {
    case "ArrowDown":
      return Math.min(totalRows - 1, currentIndex + 1);
    case "ArrowUp":
      return Math.max(0, currentIndex - 1);
    case "Home":
      return 0;
    case "End":
      return totalRows - 1;
    default:
      return null;
  }
}
