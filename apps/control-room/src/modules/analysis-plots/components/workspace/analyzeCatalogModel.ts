import {
  evaluateDefinitionAvailability,
  type AnalyzeCatalogCategory,
  type AnalyzeModuleDefinition,
  type AnalyzeStarterTemplate,
  type AnalyticalModelCatalogSummary,
  type ExtendedModuleAvailabilityContext,
  type ModuleAvailabilityStatus,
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
