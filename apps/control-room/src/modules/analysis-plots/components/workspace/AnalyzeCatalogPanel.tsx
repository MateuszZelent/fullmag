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
  ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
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
import { useAnalyticalModelLibraryResource } from "@/kernel/resources/analyticalModelLibraryResources";
import {
  createDefaultAnalyticalStudyDraft,
  toAnalyticalModelCatalogSummary,
  type AnalyticalModelManifestDto,
  type UserAnalyticalModelLibraryEntryDto,
} from "@/shared/domain/analysis/analyticalStudyModel";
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
  readonly analyticalModelManifests?: readonly AnalyticalModelManifestDto[];
  readonly userAnalyticalModels?: readonly UserAnalyticalModelLibraryEntryDto[];
  readonly initialTab?: "modules" | "templates" | "models";
}

function hasWorkspaceAnalyticalModelsApi(api: unknown): boolean {
  if (!api || typeof api !== "object") return false;
  const ws = (api as { workspace?: { analyticalModels?: { list?: unknown } } }).workspace;
  return typeof ws?.analyticalModels?.list === "function";
}

function ConnectedAnalyzeCatalogPanel(
  props: AnalyzeCatalogPanelProps,
) {
  const library = useAnalyticalModelLibraryResource({ enabled: true });
  return (
    <AnalyzeCatalogPanelBody
      {...props}
      analyticalModelManifests={
        props.analyticalModelManifests ?? library.data?.models ?? []
      }
      userAnalyticalModels={
        props.userAnalyticalModels ?? library.data?.user_models ?? []
      }
      libraryLoading={library.status === "loading" && !library.data}
    />
  );
}

function useRegistryRevision(registry: AnalyzeModuleRegistry): number {
  return useSyncExternalStore(
    useCallback((cb) => registry.subscribe(cb), [registry]),
    useCallback(() => registry.getRevision(), [registry]),
    useCallback(() => registry.getRevision(), [registry]),
  );
}

/**
 * `＋ Add Analysis` catalog drawer (Spec 36 §2 & §4):
 * - Searches across module names, physical quantities, methods, templates, and the live
 *   Analytical Model Library (`useAnalyticalModelLibraryResource` + `My Models`);
 * - Local preview source selector evaluates module availability WITHOUT rebinding other instances;
 * - Unavailable modules display explicit concrete reasons & missing requirements;
 * - Adding a module or template creates draft instances only (ZERO automatic Compute).
 */
export function AnalyzeCatalogPanel(props: AnalyzeCatalogPanelProps = {}) {
  const kernel = useOptionalKernel();
  if (
    props.analyticalModelManifests === undefined &&
    props.analyticalModelsCatalog === undefined &&
    kernel &&
    hasWorkspaceAnalyticalModelsApi(kernel.api)
  ) {
    return <ConnectedAnalyzeCatalogPanel {...props} />;
  }
  return <AnalyzeCatalogPanelBody {...props} libraryLoading={false} />;
}

function AnalyzeCatalogPanelBody({
  workspaceStore: explicitWorkspaceStore,
  contextStore: explicitContextStore,
  registry = ANALYZE_MODULE_REGISTRY,
  analyticalModelsCatalog,
  analyticalModelManifests = [],
  userAnalyticalModels = [],
  libraryLoading = false,
  initialTab = "modules",
}: AnalyzeCatalogPanelProps & { readonly libraryLoading?: boolean }) {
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

  const resolvedModelSummaries = useMemo<readonly AnalyticalModelCatalogSummary[]>(() => {
    if (analyticalModelManifests.length > 0) {
      return analyticalModelManifests.map((m) => toAnalyticalModelCatalogSummary(m));
    }
    return analyticalModelsCatalog ?? [];
  }, [analyticalModelManifests, analyticalModelsCatalog]);

  const manifestById = useMemo(
    () => new Map(analyticalModelManifests.map((m) => [m.model_id, m])),
    [analyticalModelManifests],
  );

  const visibleModels = useMemo(
    () => filterCatalogAnalyticalModels(resolvedModelSummaries, searchQuery),
    [resolvedModelSummaries, searchQuery],
  );

  const visibleUserModels = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return userAnalyticalModels;
    return userAnalyticalModels.filter((entry) =>
      `${entry.name} ${entry.model_id} ${entry.formulation_id} ${(entry.tags ?? []).join(" ")}`
        .toLowerCase()
        .includes(q),
    );
  }, [searchQuery, userAnalyticalModels]);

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
      const manifest = manifestById.get(model.modelId);
      if (manifest) {
        const defaultDraft = createDefaultAnalyticalStudyDraft(manifest);
        workspace.createAnalyticalModelInstance({
          modelId: manifest.model_id,
          modelVersion: manifest.model_version,
          contractVersion:
            manifest.contract_version ?? ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
          formulationId: defaultDraft.formulationId,
          enabledEffects: [...defaultDraft.enabledEffects],
          draftParams: { ...defaultDraft.parametersSi },
          samplingSpec: {
            quantity: defaultDraft.quantity,
            ...defaultDraft.sampling,
          },
          presetId: defaultDraft.presetId,
          label: manifest.short_title || manifest.title,
          select: true,
        });
      } else {
        workspace.createAnalyticalModelInstance({
          modelId: model.modelId,
          modelVersion: model.modelVersion,
          contractVersion: model.contractVersion ?? ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
          formulationId: "default",
          enabledEffects: [],
          label: model.title,
          select: true,
        });
      }
      analyzeShellState.setLeftDrawerView("analyze-tree");
      analyzeShellState.setRightAnalyzeToolActive(true);
    },
    [manifestById, workspace],
  );

  const handleOpenModelCard = useCallback((modelId?: string | null) => {
    analyzeShellState.openAnalyticalLibraryDialog({
      intent: "browse",
      initialSourceTab: "builtin",
      initialModelId: modelId ?? null,
    });
  }, []);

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
            <div className="mb-fm-2 flex items-center justify-between gap-2">
              <span className="text-[11px] text-fm-secondary">
                {visibleModels.length} library · {visibleUserModels.length} My Models
              </span>
              <Button
                size="sm"
                type="button"
                variant="secondary"
                onClick={() => handleOpenModelCard(null)}
              >
                <BookOpen aria-hidden="true" data-icon="inline-start" size={13} />
                <span>Open Full Library…</span>
              </Button>
            </div>
            {libraryLoading ? (
              <p className="fm-analyze-catalog__empty">
                Loading Analytical Model Library…
              </p>
            ) : visibleModels.length === 0 && visibleUserModels.length === 0 ? (
              <p className="fm-analyze-catalog__empty">
                No analytical models match &ldquo;{searchQuery}&rdquo;.
              </p>
            ) : (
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
                        variant="ghost"
                        onClick={() => handleOpenModelCard(model.modelId)}
                      >
                        <span>Inspect Card</span>
                      </Button>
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

                {visibleUserModels.map((entry) => (
                  <div
                    className="fm-analyze-catalog__card"
                    data-catalog-user-model-id={entry.id}
                    key={entry.id}
                  >
                    <div className="fm-analyze-catalog__card-head">
                      <span className="fm-analyze-catalog__card-name">
                        <BookOpen aria-hidden="true" size={14} />
                        <span>{entry.name}</span>
                      </span>
                      <Badge variant="secondary">My Models</Badge>
                    </div>
                    <p className="fm-analyze-catalog__card-desc">
                      {entry.model_id}@{entry.model_version} · {entry.formulation_id}
                    </p>
                    <div className="fm-analyze-catalog__card-actions">
                      <Button
                        size="sm"
                        type="button"
                        variant="secondary"
                        onClick={() =>
                          analyzeShellState.openAnalyticalLibraryDialog({
                            intent: "browse",
                            initialSourceTab: "my-models",
                            initialModelId: entry.model_id,
                          })
                        }
                      >
                        <span>Inspect in Library</span>
                      </Button>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </TabsContent>
        </ScrollArea>
      </Tabs>
    </div>
  );
}
