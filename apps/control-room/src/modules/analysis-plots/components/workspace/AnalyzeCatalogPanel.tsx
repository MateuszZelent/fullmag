"use client";

import {
  AlertCircle,
  BookOpen,
  FolderKanban,
  Loader2,
  Plus,
  Search,
  Sparkles,
  X,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";

import {
  ANALYZE_CREATE_DRAFT_INSTANCE_COMMAND_ID,
  ANALYZE_INSTANTIATE_TEMPLATE_COMMAND_ID,
  ANALYZE_MODULE_REGISTRY,
  ANALYZE_STARTER_TEMPLATES,
  createAnalyzeDraftInstance,
  instantiateAnalyzeTemplate,
  openAnalyzeSource,
  useAnalysisContextStore,
  useAnalyzeWorkspaceSelector,
  useAnalyzeWorkspaceStore,
  type AnalysisContextStore,
  type AnalyticalModelCatalogSummary,
  type AnalyzeModuleDefinition,
  type AnalyzeModuleRegistry,
  type AnalyzeStarterTemplate,
  type AnalyzeWorkspaceStore,
  type ExtendedModuleAvailabilityContext,
} from "@/kernel/analysis";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";
import { useWorkspaceSessionMode } from "@/kernel/layout/WorkspaceContentScope";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
} from "@/shared/ui/InputGroup";
import { ScrollArea } from "@/shared/ui/ScrollArea";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/shared/ui/Tabs";

import {
  buildAnalyzeCatalogGroups,
  filterCatalogAnalyticalModels,
  filterCatalogTemplates,
} from "./analyzeCatalogModel";

export interface AnalyzeCatalogPanelProps {
  readonly workspaceStore?: AnalyzeWorkspaceStore;
  readonly contextStore?: AnalysisContextStore;
  readonly registry?: AnalyzeModuleRegistry;
  readonly analyticalModelsCatalog?: readonly AnalyticalModelCatalogSummary[];
  readonly initialTab?: "modules" | "templates" | "models";
}

const DEFAULT_BUILTIN_MODEL_SUMMARIES: readonly AnalyticalModelCatalogSummary[] = [
  {
    modelId: "fmr.kittel",
    modelVersion: "1.0.0",
    title: "Kittel / Smit–Beljers FMR",
    category: "FMR & Resonance",
    outputQuantities: ["f0_scalar", "f_of_H", "ellipticity_of_H"],
    supportsEvaluate: true,
    supportsFit: true,
    supportsValidate: true,
    supportsParameterSweep: true,
  },
  {
    modelId: "dispersion.kalinikos_slavin",
    modelVersion: "1.0.0",
    title: "Kalinikos–Slavin Diagonal Spin-Wave Dispersion",
    category: "Spin Waves",
    outputQuantities: ["f_of_k", "f_of_kx_ky", "v_g_of_k"],
    supportsEvaluate: true,
    supportsFit: true,
    supportsValidate: true,
    supportsParameterSweep: true,
  },
];

function useRegistryRevision(registry: AnalyzeModuleRegistry): number {
  return useSyncExternalStore(
    useCallback((cb) => registry.subscribe(cb), [registry]),
    useCallback(() => registry.getRevision(), [registry]),
    useCallback(() => registry.getRevision(), [registry]),
  );
}

/**
 * `＋ Add Analysis` catalog drawer (Spec 36 §2 & §4):
 * - Searches across module names, physical quantities, methods, templates, and analytical models;
 * - Local preview source selector evaluates module availability WITHOUT rebinding other instances;
 * - Unavailable modules display explicit concrete reasons & missing requirements;
 * - Adding a module or template creates draft instances only (ZERO automatic Compute).
 */
export function AnalyzeCatalogPanel({
  workspaceStore: explicitWorkspaceStore,
  contextStore: explicitContextStore,
  registry = ANALYZE_MODULE_REGISTRY,
  analyticalModelsCatalog = DEFAULT_BUILTIN_MODEL_SUMMARIES,
  initialTab = "modules",
}: AnalyzeCatalogPanelProps = {}) {
  const kernel = useOptionalKernel();
  const workspace = useAnalyzeWorkspaceStore(
    explicitWorkspaceStore ?? kernel?.analyzeWorkspace,
  );
  const contextStore = useAnalysisContextStore(
    explicitContextStore ?? kernel?.analysisContext,
  );
  const sessionMode = useWorkspaceSessionMode();

  const state = useAnalyzeWorkspaceSelector((s) => s, { store: workspace });
  const registryRev = useRegistryRevision(registry);

  const [tab, setTab] = useState<"modules" | "templates" | "models">(initialTab);
  const [searchQuery, setSearchQuery] = useState("");
  // Local source selector strictly scoped to catalog preview (never mutates existing instances).
  const [previewSourceId, setPreviewSourceId] = useState<string>("__auto__");

  const resolvedPreviewSource = useMemo(() => {
    if (previewSourceId !== "__auto__") {
      return state.sources.find((s) => s.id === previewSourceId) ?? null;
    }
    const sel = state.selection;
    if (sel.kind === "source") {
      return state.sources.find((s) => s.id === sel.sourceId) ?? null;
    }
    return state.sources[0] ?? null;
  }, [previewSourceId, state.selection, state.sources]);

  // Read-only metadata inspection backfill if a source was restored (e.g. from sessionStorage)
  // without an existing `sourceInspections` record — ZERO compute requests.
  const backfilledInspectionIdsRef = useRef<Set<string>>(new Set());
  const previewSourceIdKey = resolvedPreviewSource?.id ?? null;
  const hasPreviewInspection = Boolean(
    previewSourceIdKey && state.sourceInspections[previewSourceIdKey],
  );
  const hasRestoredWorkspaceNodes =
    state.instances.length > 0 || state.analyticalModels.length > 0;

  useEffect(() => {
    if (!kernel?.api || !resolvedPreviewSource || hasPreviewInspection) return;
    if (backfilledInspectionIdsRef.current.has(resolvedPreviewSource.id)) return;
    backfilledInspectionIdsRef.current.add(resolvedPreviewSource.id);
    void openAnalyzeSource(
      {
        source: resolvedPreviewSource,
        preserveDrawerView: true,
        skipSidecarHydrate: hasRestoredWorkspaceNodes,
      },
      {
        api: kernel.api,
        analysisContext: contextStore,
        analyzeWorkspace: workspace,
        derivedRegistry: kernel.derivedDatasets,
        layout: kernel.layout,
      },
    );
  }, [
    contextStore,
    hasPreviewInspection,
    hasRestoredWorkspaceNodes,
    kernel,
    resolvedPreviewSource,
    workspace,
  ]);

  const availabilityContext = useMemo<ExtendedModuleAvailabilityContext>(() => {
    const inspection = resolvedPreviewSource
      ? state.sourceInspections[resolvedPreviewSource.id]
      : undefined;
    const previewDiscretization =
      resolvedPreviewSource &&
      (resolvedPreviewSource.kind === "active-study" ||
        resolvedPreviewSource.kind === "saved-run")
        ? resolvedPreviewSource.discretization
        : undefined;
    const parentOutputKinds = state.instances.flatMap((inst) => {
      if (inst.status !== "ready" && inst.status !== "stale") return [];
      const def = registry.getDefinition(inst.moduleId);
      return def ? [...def.outputKinds] : [];
    });

    return {
      activeSource: resolvedPreviewSource,
      capabilities: inspection?.capabilities ?? null,
      datasets: inspection?.datasets ?? null,
      isInspecting: inspection?.status === "inspecting",
      isFemNodalTrajectory:
        inspection?.isFemNodalTrajectory ?? previewDiscretization === "fem",
      spatialAxisCount: inspection?.spatialAxisCount ?? null,
      isPartialSource:
        inspection?.isPartial ??
        (resolvedPreviewSource?.kind === "active-study" &&
          resolvedPreviewSource.status === "partial"),
      isSyntheticSource: inspection?.isSynthetic ?? false,
      hasLiveSessionScene: sessionMode === "live-session",
      availableInstanceCount: state.instances.length,
      availableAnalyticalModelCount: state.analyticalModels.length,
      availableParentOutputKinds: parentOutputKinds,
    };
  }, [
    registry,
    resolvedPreviewSource,
    sessionMode,
    state.analyticalModels.length,
    state.instances,
    state.sourceInspections,
  ]);

  const definitions = useMemo(() => {
    void registryRev;
    return registry.listDefinitions();
  }, [registry, registryRev]);

  const moduleGroups = useMemo(
    () => buildAnalyzeCatalogGroups(definitions, availabilityContext, searchQuery),
    [availabilityContext, definitions, searchQuery],
  );

  const visibleTemplates = useMemo(
    () => filterCatalogTemplates(ANALYZE_STARTER_TEMPLATES, searchQuery),
    [searchQuery],
  );

  const visibleModels = useMemo(
    () => filterCatalogAnalyticalModels(analyticalModelsCatalog, searchQuery),
    [analyticalModelsCatalog, searchQuery],
  );

  const handleAddModule = useCallback(
    (definition: AnalyzeModuleDefinition) => {
      const targetSource =
        definition.inputContract === "none" ? null : resolvedPreviewSource;
      if (kernel?.commands?.get?.(ANALYZE_CREATE_DRAFT_INSTANCE_COMMAND_ID)) {
        void kernel.commands.execute(
          ANALYZE_CREATE_DRAFT_INSTANCE_COMMAND_ID,
          createCommandContext("analysis-plots", kernel, {
            input: {
              moduleId: definition.id,
              source: targetSource,
            },
          }),
        );
        return;
      }
      createAnalyzeDraftInstance(
        {
          moduleId: definition.id,
          source: targetSource,
        },
        {
          analyzeWorkspace: workspace,
          analysisContext: contextStore,
          moduleRegistry: registry,
          layout: kernel?.layout,
        },
      );
    },
    [contextStore, kernel, registry, resolvedPreviewSource, workspace],
  );

  const handleInstantiateTemplate = useCallback(
    (template: AnalyzeStarterTemplate) => {
      if (kernel?.commands?.get?.(ANALYZE_INSTANTIATE_TEMPLATE_COMMAND_ID)) {
        void kernel.commands.execute(
          ANALYZE_INSTANTIATE_TEMPLATE_COMMAND_ID,
          createCommandContext("analysis-plots", kernel, {
            input: {
              template,
              source: resolvedPreviewSource,
            },
          }),
        );
        return;
      }
      instantiateAnalyzeTemplate(
        {
          template,
          source: resolvedPreviewSource,
        },
        {
          analyzeWorkspace: workspace,
          analysisContext: contextStore,
          moduleRegistry: registry,
          layout: kernel?.layout,
        },
      );
    },
    [contextStore, kernel, registry, resolvedPreviewSource, workspace],
  );

  const handleAddAnalyticalModel = useCallback(
    (model: AnalyticalModelCatalogSummary) => {
      const defaultFormulationId =
        model.modelId === "fmr.kittel"
          ? "uniform_saturated"
          : model.modelId === "dispersion.kalinikos_slavin"
            ? "diagonal_unpinned"
            : "default";
      const defaultEnabledEffects =
        model.modelId === "fmr.kittel"
          ? ["demagnetization_shape"]
          : model.modelId === "dispersion.kalinikos_slavin"
            ? ["dipole_exchange"]
            : [];
      workspace.createAnalyticalModelInstance({
        modelId: model.modelId,
        modelVersion: model.modelVersion,
        formulationId: defaultFormulationId,
        enabledEffects: defaultEnabledEffects,
        label: model.title,
        select: true,
      });
      analyzeShellState.setLeftDrawerView("analyze-tree");
      analyzeShellState.setRightAnalyzeToolActive(true);
    },
    [workspace],
  );

  return (
    <div className="fm-analyze-catalog" data-analyze-catalog-panel="true">
      <div className="fm-analyze-catalog__header">
        <div className="fm-analyze-catalog__title-row">
          <h2 className="fm-analyze-catalog__title">Add Analysis</h2>
          <Badge variant="secondary">{definitions.length}</Badge>
        </div>

        <InputGroup className="fm-analyze-catalog__search">
          <InputGroupAddon align="inline-start">
            <Search aria-hidden="true" size={13} />
          </InputGroupAddon>
          <InputGroupInput
            aria-label="Search analysis modules, quantities, or models"
            placeholder="Search by name, quantity (f(k), f₀), method…"
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
          />
          {searchQuery ? (
            <InputGroupAddon align="inline-end">
              <InputGroupButton
                aria-label="Clear catalog search"
                size="icon"
                type="button"
                onClick={() => setSearchQuery("")}
              >
                <X aria-hidden="true" size={12} />
              </InputGroupButton>
            </InputGroupAddon>
          ) : null}
        </InputGroup>

        {state.sources.length > 0 ? (
          <div className="fm-analyze-catalog__source-picker">
            <span className="fm-analyze-catalog__source-label">Target source</span>
            <Select
              value={previewSourceId}
              onValueChange={(value) => setPreviewSourceId(value)}
            >
              <SelectTrigger aria-label="Catalog target data source">
                <SelectValue placeholder="Active source" />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="__auto__">
                  Active ({resolvedPreviewSource?.label ?? "None"})
                </SelectItem>
                {state.sources.map((src) => (
                  <SelectItem key={src.id} value={src.id}>
                    {src.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        ) : null}
      </div>

      <Tabs
        className="fm-analyze-catalog__tabs"
        value={tab}
        onValueChange={(v) => setTab(v as "modules" | "templates" | "models")}
      >
        <TabsList className="fm-analyze-catalog__tablist">
          <TabsTrigger value="modules">
            <Sparkles aria-hidden="true" size={13} />
            <span>Modules</span>
          </TabsTrigger>
          <TabsTrigger value="templates">
            <FolderKanban aria-hidden="true" size={13} />
            <span>Templates</span>
          </TabsTrigger>
          <TabsTrigger value="models">
            <BookOpen aria-hidden="true" size={13} />
            <span>Models</span>
          </TabsTrigger>
        </TabsList>

        <ScrollArea className="fm-analyze-catalog__scroll">
          <TabsContent className="fm-analyze-catalog__content" value="modules">
            {moduleGroups.length === 0 ? (
              <p className="fm-analyze-catalog__empty">
                No analysis modules match &ldquo;{searchQuery}&rdquo;.
              </p>
            ) : (
              moduleGroups.map((group) => (
                <section
                  aria-label={group.label}
                  className="fm-analyze-catalog__group"
                  data-catalog-category={group.category}
                  key={group.category}
                >
                  <h3 className="fm-analyze-catalog__group-title">{group.label}</h3>
                  <div className="fm-analyze-catalog__cards">
                    {group.items.map(({ definition, availability }) => {
                      const ModIcon = definition.icon;
                      const isAvailable = availability.status === "available";
                      const isInspecting = availability.status === "inspecting";
                      return (
                        <div
                          className="fm-analyze-catalog__card"
                          data-availability={availability.status}
                          data-catalog-module-id={definition.id}
                          key={definition.id}
                        >
                          <div className="fm-analyze-catalog__card-head">
                            <span className="fm-analyze-catalog__card-name">
                              <ModIcon aria-hidden="true" size={14} />
                              <span>{definition.title}</span>
                            </span>
                            {definition.isLegacyBridge ? (
                              <Badge variant="secondary">Bridge</Badge>
                            ) : null}
                          </div>

                          <p className="fm-analyze-catalog__card-desc">
                            {definition.description}
                          </p>

                          {availability.status === "unavailable" ? (
                            <div
                              className="fm-analyze-catalog__reason"
                              data-unavailable-reason="true"
                              role="status"
                            >
                              <AlertCircle aria-hidden="true" size={13} />
                              <span>{availability.reason}</span>
                            </div>
                          ) : isInspecting ? (
                            <div className="fm-analyze-catalog__reason" role="status">
                              <Loader2 aria-hidden="true" size={13} />
                              <span>{availability.reason}</span>
                            </div>
                          ) : null}

                          <div className="fm-analyze-catalog__card-actions">
                            <Button
                              disabled={!isAvailable}
                              disabledReason={
                                availability.status !== "available"
                                  ? availability.reason
                                  : undefined
                              }
                              size="sm"
                              type="button"
                              variant={isAvailable ? "secondary" : "ghost"}
                              onClick={() => handleAddModule(definition)}
                            >
                              <Plus aria-hidden="true" data-icon="inline-start" size={13} />
                              <span>Add</span>
                            </Button>
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </section>
              ))
            )}
          </TabsContent>

          <TabsContent className="fm-analyze-catalog__content" value="templates">
            <div className="fm-analyze-catalog__cards">
              {visibleTemplates.map((template) => (
                <div
                  className="fm-analyze-catalog__card"
                  data-catalog-template-id={template.templateId}
                  key={template.templateId}
                >
                  <div className="fm-analyze-catalog__card-head">
                    <span className="fm-analyze-catalog__card-name">
                      <FolderKanban aria-hidden="true" size={14} />
                      <span>{template.title}</span>
                    </span>
                    <Badge variant="secondary">
                      {template.steps.length}{" "}
                      {template.steps.length === 1 ? "step" : "steps"}
                    </Badge>
                  </div>
                  <p className="fm-analyze-catalog__card-desc">{template.description}</p>
                  <div className="fm-analyze-catalog__card-actions">
                    <Button
                      size="sm"
                      type="button"
                      variant="secondary"
                      onClick={() => handleInstantiateTemplate(template)}
                    >
                      <Plus aria-hidden="true" data-icon="inline-start" size={13} />
                      <span>Add from template</span>
                    </Button>
                  </div>
                </div>
              ))}
            </div>
          </TabsContent>

          <TabsContent className="fm-analyze-catalog__content" value="models">
            <div className="fm-analyze-catalog__cards">
              {visibleModels.map((model) => (
                <div
                  className="fm-analyze-catalog__card"
                  data-catalog-analytical-model-id={model.modelId}
                  key={model.modelId}
                >
                  <div className="fm-analyze-catalog__card-head">
                    <span className="fm-analyze-catalog__card-name">
                      <BookOpen aria-hidden="true" size={14} />
                      <span>{model.title}</span>
                    </span>
                    <Badge variant="secondary">v{model.modelVersion}</Badge>
                  </div>
                  <p className="fm-analyze-catalog__card-desc">
                    Outputs: {model.outputQuantities.join(", ")}
                  </p>
                  <div className="fm-analyze-catalog__card-actions">
                    <Button
                      size="sm"
                      type="button"
                      variant="secondary"
                      onClick={() => handleAddAnalyticalModel(model)}
                    >
                      <Plus aria-hidden="true" data-icon="inline-start" size={13} />
                      <span>Add model</span>
                    </Button>
                  </div>
                </div>
              ))}
            </div>
          </TabsContent>
        </ScrollArea>
      </Tabs>
    </div>
  );
}
