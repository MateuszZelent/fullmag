import {
  evaluateDefinitionAvailability,
  type AnalysisSource,
  type AnalyzeCatalogCategory,
  type AnalyzeModuleDefinition,
  type AnalyzeModuleRegistry,
  type AnalyzeStarterTemplate,
  type AnalyzeWorkspaceRuntimeState,
  type AnalyticalModelCatalogSummary,
  type CreateDraftInstanceIntentInput,
  type ExtendedModuleAvailabilityContext,
  type ModuleAvailabilityStatus,
  type SolverResultStageNode,
} from "@/kernel/analysis";

export const ANALYZE_CATALOG_CATEGORY_LABELS: Readonly<Record<AnalyzeCatalogCategory, string>> = {
  "spectroscopy": "Spectroscopy",
  "spin-waves": "Spin Waves",
  "time-domain": "Time Domain",
  "eigenmodes": "Eigenmodes",
  "magnetic-textures": "Magnetic Textures",
  "quasi-static": "Quasi-Static",
  "magnetic-imaging": "Magnetic Imaging",
  "analytical-models": "Analytical Models",
  "comparisons": "Comparisons",
};

const CATEGORY_ORDER: readonly AnalyzeCatalogCategory[] = [
  "spectroscopy",
  "spin-waves",
  "time-domain",
  "eigenmodes",
  "magnetic-textures",
  "quasi-static",
  "magnetic-imaging",
  "analytical-models",
  "comparisons",
];

export interface EvaluatedCatalogModuleItem {
  readonly definition: AnalyzeModuleDefinition;
  readonly availability: ModuleAvailabilityStatus;
}

export interface AnalyzeCatalogCategoryGroup {
  readonly category: AnalyzeCatalogCategory;
  readonly label: string;
  readonly items: readonly EvaluatedCatalogModuleItem[];
}

/** Entry shortcuts and catalog cards must evaluate the same source and evidence. */
export function buildAnalyzeAvailabilityContext(
  state: AnalyzeWorkspaceRuntimeState,
  source: AnalysisSource | null,
  registry: AnalyzeModuleRegistry,
  hasLiveSessionScene: boolean,
): ExtendedModuleAvailabilityContext {
  const inspection = source ? state.sourceInspections[source.id] : undefined;
  const discretization =
    source?.kind === "active-study" || source?.kind === "saved-run"
      ? source.discretization
      : undefined;
  return {
    activeSource: source,
    capabilities: inspection?.capabilities ?? null,
    datasets: inspection?.datasets ??
      (source?.kind === "active-study" && source.runId === "pending-study" ? [] : null),
    isInspecting: inspection?.status === "inspecting",
    isFemNodalTrajectory: inspection?.isFemNodalTrajectory ?? discretization === "fem",
    spatialAxisCount: inspection?.spatialAxisCount ?? null,
    isPartialSource:
      inspection?.isPartial ?? (source?.kind === "active-study" && source.status === "partial"),
    isSyntheticSource: inspection?.isSynthetic ?? false,
    hasLiveSessionScene,
    solverResults: state.solverResults,
    availableInstanceCount: state.instances.length,
    availableAnalyticalModelCount: state.analyticalModels.length,
    availableParentOutputKinds: state.instances.flatMap((instance) => {
      if (instance.status !== "ready" && instance.status !== "stale") return [];
      return registry.getDefinition(instance.moduleId)?.outputKinds ?? [];
    }),
  };
}

/** A shortcut on a stage must bind a specific time series, even in a multi-stage run. */
export function resolveStageFftDraft(
  stage: SolverResultStageNode,
  context: ExtendedModuleAvailabilityContext,
  registry: AnalyzeModuleRegistry,
): CreateDraftInstanceIntentInput | null {
  const source = context.activeSource;
  const fft = registry.getDefinition("analysis.fft-spectrum");
  if (!source || stage.sourceId !== source.id || !fft) return null;
  const products = stage.products.filter(
    (product) =>
      (product.status === "ready" || product.status === "partial") &&
      product.datasetKind &&
      fft.requiredDatasetKinds.includes(product.datasetKind),
  );
  if (!products.length || evaluateDefinitionAvailability(fft, context).status !== "available") {
    return null;
  }

  const candidates = context.datasets?.filter(
    (dataset) =>
      dataset.sourceId === source.id &&
      dataset.revision &&
      products.some((product) => {
        if (product.datasetKind !== dataset.kind) return false;
        // Archive nodes have synthetic stage IDs, but retain the inspected dataset ID.
        if (stage.isArchiveBacked || !dataset.stageId) {
          return product.datasetId === dataset.datasetId;
        }
        return dataset.stageId === stage.stageId;
      }),
  );
  // Ambiguous datasets remain selectable in the full Postprocessing catalog.
  if (!candidates || candidates.length !== 1) return null;
  const dataset = candidates[0]!;
  return {
    moduleId: fft.id,
    source,
    label: `FFT Spectrum · ${stage.label}`,
    inputBindings: [
      {
        kind: "source_dataset",
        role: fft.inputRoles[0]?.role,
        runId: source.kind === "active-study" || source.kind === "saved-run"
          ? source.runId
          : source.id,
        sourceId: source.id,
        stageId: dataset.stageId,
        datasetId: dataset.datasetId,
        datasetRevision: dataset.revision,
        label: dataset.label,
      },
    ],
  };
}

function matchesSearch(query: string, ...tokens: readonly (string | undefined)[]): boolean {
  if (!query) return true;
  for (const token of tokens) {
    if (token && token.toLowerCase().includes(query)) return true;
  }
  return false;
}

/**
 * Pure catalog filtering & category grouping for `＋ Add Analysis` (Spec 36 §2 & §4).
 * Searches across module title, short title, description, physical reference quantities,
 * and declared method labels. Evaluates fail-closed availability with concrete reasons.
 */
export function buildAnalyzeCatalogGroups(
  definitions: readonly AnalyzeModuleDefinition[],
  context: ExtendedModuleAvailabilityContext,
  searchQuery: string,
): readonly AnalyzeCatalogCategoryGroup[] {
  const query = searchQuery.trim().toLowerCase();
  const byCategory = new Map<AnalyzeCatalogCategory, EvaluatedCatalogModuleItem[]>();

  for (const def of definitions) {
    // Stage 4 cutover: retired monolithic Postprocess and transitional bridges never appear in catalog.
    if (def.isLegacyBridge || def.id === "analysis.postprocess") {
      continue;
    }
    const quantityTokens = def.acceptedReferenceQuantities.join(" ");
    const methodTokens = def.methods.map((m) => `${m.id} ${m.label}`).join(" ");
    if (
      !matchesSearch(
        query,
        def.id,
        def.title,
        def.shortTitle,
        def.description,
        def.category,
        ANALYZE_CATALOG_CATEGORY_LABELS[def.category],
        quantityTokens,
        methodTokens,
      )
    ) {
      continue;
    }
    const availability = evaluateDefinitionAvailability(def, context);
    const list = byCategory.get(def.category) ?? [];
    list.push({ definition: def, availability });
    byCategory.set(def.category, list);
  }

  const groups: AnalyzeCatalogCategoryGroup[] = [];
  for (const category of CATEGORY_ORDER) {
    const items = byCategory.get(category);
    if (!items || items.length === 0) continue;
    groups.push({
      category,
      label: ANALYZE_CATALOG_CATEGORY_LABELS[category],
      items,
    });
  }
  return groups;
}

export function filterCatalogTemplates(
  templates: readonly AnalyzeStarterTemplate[],
  searchQuery: string,
): readonly AnalyzeStarterTemplate[] {
  const query = searchQuery.trim().toLowerCase();
  if (!query) return templates;
  return templates.filter((tpl) =>
    matchesSearch(
      query,
      tpl.title,
      tpl.description,
      tpl.category,
      tpl.steps.map((s) => `${s.label} ${s.moduleId}`).join(" "),
    ),
  );
}

export function filterCatalogAnalyticalModels<TModel extends AnalyticalModelCatalogSummary>(
  models: readonly TModel[],
  searchQuery: string,
): readonly TModel[] {
  const query = searchQuery.trim().toLowerCase();
  if (!query) return models;
  return models.filter((model) =>
    matchesSearch(
      query,
      model.title,
      model.modelId,
      model.category,
      model.outputQuantities.join(" "),
    ),
  );
}
