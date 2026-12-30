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
} from "@/kernel/analysis";

export type AnalyzeTreeRowKind =
  | "source"
  | "folder"
  | "analytical-model"
  | "analysis-instance"
  | "analysis-view"
  | "analysis-reference";

export interface AnalyzeTreeFlatRow {
  readonly rowKey: string;
  readonly kind: AnalyzeTreeRowKind;
  readonly section: "sources" | "analytical-models" | "analyses";
  readonly id: string;
  readonly label: string;
  readonly depth: number;
  readonly parentId: string | null;
  readonly expandable: boolean;
  readonly expanded: boolean;
  readonly selected: boolean;
  readonly status?: AnalysisInstanceStatus | "inspecting" | "error";
  readonly badgeText?: string;
  readonly subtitle?: string;
  readonly requiresCompute?: boolean;
  readonly source?: AnalysisSource;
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
  readonly section: "sources" | "analytical-models" | "analyses";
  readonly title: string;
  readonly totalCount: number;
  readonly rows: readonly AnalyzeTreeFlatRow[];
}

export interface AnalyzeTreeProjection {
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

/**
 * Pure projection of `AnalyzeWorkspaceState` into 3 sections (`Data Sources`,
 * `Analytical Models`, `Analyses`) with search filtering that strictly keeps
 * every ancestor folder/instance along the path to matching nodes (Spec 36 §2).
 */
export function buildAnalyzeTreeProjection(
  state: AnalyzeWorkspaceState | AnalyzeWorkspaceRuntimeState,
  expandedInstanceIds: ReadonlySet<string> = new Set(),
): AnalyzeTreeProjection {
  const query = state.searchQuery.trim().toLowerCase();
  const isSearching = query.length > 0;
  const inspections =
    "sourceInspections" in state ? state.sourceInspections : {};

  // 1. Data Sources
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

  // Folder helper shared by Analytical Models and Analyses sections
  const foldersBySection = (section: "analytical-models" | "analyses") =>
    state.folders
      .filter((f) => f.section === section)
      .sort((a, b) => a.sortOrder - b.sortOrder || a.folderId.localeCompare(b.folderId));

  // 2. Analytical Models (with optional folders)
  const modelFolders = foldersBySection("analytical-models");
  const modelsSorted = [...state.analyticalModels].sort(
    (a, b) => a.sortOrder - b.sortOrder || a.modelInstanceId.localeCompare(b.modelInstanceId),
  );

  const modelRows: AnalyzeTreeFlatRow[] = [];
  const collectModelFolder = (
    parentFolderId: string | null,
    depth: number,
  ): AnalyzeTreeFlatRow[] => {
    const collected: AnalyzeTreeFlatRow[] = [];
    const childFolders = modelFolders.filter((f) => f.parentFolderId === parentFolderId);
    for (const folder of childFolders) {
      const folderSelfMatch = matchesQuery(query, folder.label, folder.folderId);
      const childRows = collectModelFolder(folder.folderId, depth + 1);
      if (!isSearching || folderSelfMatch || childRows.length > 0) {
        const expanded = isSearching ? true : !folder.collapsed;
        const selection: AnalyzeTreeSelection = { kind: "folder", folderId: folder.folderId };
        collected.push({
          rowKey: `folder:${folder.folderId}`,
          kind: "folder",
          section: "analytical-models",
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
        section: "analytical-models",
        id: model.modelInstanceId,
        label: model.label,
        depth,
        parentId: parentFolderId,
        expandable: false,
        expanded: false,
        selected: isSelectionMatch(state.selection, selection),
        status: model.status,
        badgeText: formatInstanceStatusLabel(model.status),
        subtitle: model.modelId,
        model,
        selection,
        reorderableKind: "analytical-model",
      });
    }

    return collected;
  };
  modelRows.push(...collectModelFolder(null, 0));

  // 3. Analyses (folders -> instances -> views + References)
  const analysisFolders = foldersBySection("analyses");
  const instancesSorted = [...state.instances].sort(
    (a, b) => a.sortOrder - b.sortOrder || a.instanceId.localeCompare(b.instanceId),
  );

  const buildInstanceSubtree = (
    inst: AnalysisInstance,
    depth: number,
  ): AnalyzeTreeFlatRow[] => {
    const selfMatch = matchesQuery(
      query,
      inst.label,
      inst.moduleId,
      inst.instanceId,
      inst.status,
    );

    const viewRows: AnalyzeTreeFlatRow[] = [];
    for (const view of inst.views) {
      const viewMatch =
        selfMatch || matchesQuery(query, view.label, view.kind, view.outputKey, view.viewId);
      if (isSearching && !viewMatch) continue;
      const viewSel: AnalyzeTreeSelection = {
        kind: "analysis-instance",
        instanceId: inst.instanceId,
        viewId: view.viewId,
      };
      viewRows.push({
        rowKey: `view:${inst.instanceId}:${view.viewId}`,
        kind: "analysis-view",
        section: "analyses",
        id: view.viewId,
        label: view.label,
        depth: depth + 1,
        parentId: inst.instanceId,
        expandable: false,
        expanded: false,
        selected: isSelectionMatch(state.selection, viewSel),
        requiresCompute: view.requiresCompute,
        badgeText: view.requiresCompute ? "Compute" : undefined,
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
        section: "analyses",
        id: ref.referenceId,
        label: ref.label,
        depth: depth + 1,
        parentId: inst.instanceId,
        expandable: false,
        expanded: false,
        selected: isSelectionMatch(state.selection, refSel),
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

    const isSelectedParent =
      state.selection.kind === "analysis-instance" &&
      state.selection.instanceId === inst.instanceId &&
      (state.selection.viewId == null || inst.views.length === 0);
    const expanded = hasChildren && (isSearching || expandedInstanceIds.has(inst.instanceId));
    const instSel: AnalyzeTreeSelection = {
      kind: "analysis-instance",
      instanceId: inst.instanceId,
      viewId: inst.activeViewId,
    };

    const rows: AnalyzeTreeFlatRow[] = [
      {
        rowKey: `instance:${inst.instanceId}`,
        kind: "analysis-instance",
        section: "analyses",
        id: inst.instanceId,
        label: inst.label,
        depth,
        parentId: inst.folderId,
        expandable: hasChildren,
        expanded,
        selected: isSelectedParent,
        status: inst.status,
        badgeText: formatInstanceStatusLabel(inst.status),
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

  const collectAnalysisFolder = (
    parentFolderId: string | null,
    depth: number,
  ): AnalyzeTreeFlatRow[] => {
    const collected: AnalyzeTreeFlatRow[] = [];
    const childFolders = analysisFolders.filter((f) => f.parentFolderId === parentFolderId);
    for (const folder of childFolders) {
      const folderSelfMatch = matchesQuery(query, folder.label, folder.folderId);
      const childRows = collectAnalysisFolder(folder.folderId, depth + 1);
      if (!isSearching || folderSelfMatch || childRows.length > 0) {
        const expanded = isSearching ? true : !folder.collapsed;
        const selection: AnalyzeTreeSelection = { kind: "folder", folderId: folder.folderId };
        collected.push({
          rowKey: `folder:${folder.folderId}`,
          kind: "folder",
          section: "analyses",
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

    const childInstances = instancesSorted.filter((i) => i.folderId === parentFolderId);
    for (const inst of childInstances) {
      collected.push(...buildInstanceSubtree(inst, depth));
    }
    return collected;
  };

  const analysisRows = collectAnalysisFolder(null, 0);

  const sections: AnalyzeTreeSectionProjection[] = [
    {
      section: "sources",
      title: "Data Sources",
      totalCount: state.sources.length,
      rows: sourceRows,
    },
    {
      section: "analytical-models",
      title: "Analytical Models",
      totalCount: state.analyticalModels.length,
      rows: modelRows,
    },
    {
      section: "analyses",
      title: "Analyses",
      totalCount: state.instances.length,
      rows: analysisRows,
    },
  ];

  const allRows = [...sourceRows, ...modelRows, ...analysisRows];
  return {
    sections,
    allRows,
    matchCount: allRows.length,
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
