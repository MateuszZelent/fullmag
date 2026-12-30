"use client";

import {
  AlertTriangle,
  BookOpen,
  Copy,
  FlaskConical,
  Link2,
  Pin,
  Plus,
  Search,
  Sparkles,
  User,
  X,
} from "lucide-react";
import { useCallback, useMemo, useState, type JSX } from "react";

import {
  ANALYZE_MODULE_REGISTRY,
  ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
  createAnalyzeDraftInstance,
  matchCompatibleAnalyticalModels,
  useAnalysisContextStore,
  useAnalyzeWorkspaceSelector,
  useAnalyzeWorkspaceStore,
  useDerivedDatasetRegistry,
  type AnalysisContextStore,
  type AnalyticalModelInstance,
  type AnalyticalQuantityKind,
  type AnalyticalReferenceBinding,
  type AnalyzeWorkspaceStore,
  type DerivedDatasetRegistry,
} from "@/kernel/analysis";
import { useOptionalKernel } from "@/kernel/KernelContext";
import {
  analyzeShellState,
  useAnalyzeShellState,
  type AnalyticalLibraryDialogState,
} from "@/kernel/layout/analyzeShellState";
import { useAnalyticalModelLibraryResource } from "@/kernel/resources/analyticalModelLibraryResources";
import { AnalyticalModelCard } from "@/shared/analysis/AnalyticalModelCard";
import {
  applyPresetToAnalyticalStudyDraft,
  assessSavedAnalyticalModelRecord,
  createDefaultAnalyticalStudyDraft,
  formatRecordCompatibilityStatusLabel,
  fromWireSavedModelCompatibility,
  toAnalyticalModelCatalogSummary,
  type AnalyticalModelManifestDto,
  type AnalyticalStudyDraft,
  type EvaluateResultDto,
  type UserAnalyticalModelLibraryEntryDto,
} from "@/shared/domain/analysis/analyticalStudyModel";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
} from "@/shared/ui/InputGroup";
import { ScrollArea } from "@/shared/ui/ScrollArea";
import { Tabs, TabsList, TabsTrigger } from "@/shared/ui/Tabs";
import { cn } from "@/shared/utils/className";

export interface AnalyticalModelLibraryDialogProps {
  readonly workspaceStore?: AnalyzeWorkspaceStore;
  readonly contextStore?: AnalysisContextStore;
  readonly derivedRegistry?: DerivedDatasetRegistry;
  /** Optional override manifests & user models for deterministic isolated tests. */
  readonly manifestsOverride?: readonly AnalyticalModelManifestDto[];
  readonly userModelsOverride?: readonly UserAnalyticalModelLibraryEntryDto[];
}

const CATEGORY_LABELS: Readonly<Record<string, string>> = {
  ferromagnetic_resonance: "Ferromagnetic Resonance",
  spin_wave_dispersion: "Spin Wave Dispersion",
  coupled_magnetic_layers: "Coupled Magnetic Layers",
  damping_linewidth: "Damping & Linewidth",
  magnetic_textures: "Magnetic Textures",
  nonlinear_dynamics: "Nonlinear Dynamics",
};

let dialogRefNonce = 0;

function nextDialogRefId(prefix: string): string {
  dialogRefNonce += 1;
  return `${prefix}-${Date.now().toString(36)}-${dialogRefNonce}`;
}

function hasWorkspaceAnalyticalModelsApi(api: unknown): boolean {
  if (!api || typeof api !== "object") return false;
  const ws = (api as { workspace?: { analyticalModels?: { list?: unknown } } }).workspace;
  return typeof ws?.analyticalModels?.list === "function";
}

function buildModelInstanceFromManifest(
  manifest: AnalyticalModelManifestDto,
  draft: AnalyticalStudyDraft,
  options: {
    readonly label?: string;
    readonly customLibraryId?: string | null;
    readonly select?: boolean;
  } = {},
) {
  return {
    modelId: manifest.model_id,
    modelVersion: manifest.model_version,
    contractVersion: manifest.contract_version ?? ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
    label: options.label?.trim() || manifest.short_title || manifest.title,
    formulationId: draft.formulationId,
    enabledEffects: [...draft.enabledEffects],
    draftParams: { ...draft.parametersSi },
    samplingSpec: {
      quantity: draft.quantity,
      ...draft.sampling,
    },
    presetId: draft.presetId,
    customLibraryId: options.customLibraryId ?? null,
    select: options.select ?? true,
  };
}

function createLinkedBinding(
  model: AnalyticalModelInstance,
  quantityKind: AnalyticalQuantityKind,
): AnalyticalReferenceBinding {
  return {
    referenceId: nextDialogRefId("ref-link"),
    label: model.label,
    bindingMode: "link",
    quantityKind,
    targetModelInstanceId: model.modelInstanceId,
    presentation: { visible: true, lineStyle: "dashed" },
    status: model.status === "ready" ? "ready" : "draft",
    applicabilityStatus: "unknown",
    applicabilityReasons: [],
    evaluatedRevision: model.computeRevision,
  };
}

function createCopiedBinding(
  model: AnalyticalModelInstance,
  quantityKind: AnalyticalQuantityKind,
): AnalyticalReferenceBinding {
  return {
    referenceId: nextDialogRefId("ref-copy"),
    label: `${model.label} (Copy)`,
    bindingMode: "copy",
    quantityKind,
    copiedConfig: {
      contractVersion: model.contractVersion ?? null,
      modelId: model.modelId,
      modelVersion: model.modelVersion,
      formulationId: model.formulationId,
      enabledEffects: [...model.enabledEffects],
      parametersSi: { ...model.draftParams },
      label: `${model.label} (Copy)`,
    },
    presentation: { visible: true, lineStyle: "dotted" },
    status: "draft",
    applicabilityStatus: "unknown",
    applicabilityReasons: [],
    evaluatedRevision: 0,
  };
}

function createPinnedBinding(
  model: AnalyticalModelInstance,
  quantityKind: AnalyticalQuantityKind,
  result: EvaluateResultDto,
): AnalyticalReferenceBinding {
  const provenance = result.provenance;
  const pinnedAtIso = new Date().toISOString();
  const payload = result.payload;
  const firstBranch = payload.kind === "curve1_d" ? payload.branches[0] : undefined;
  const firstGrid = payload.kind === "surface2_d" ? payload.grids[0] : undefined;
  return {
    referenceId: nextDialogRefId("ref-pin"),
    label: `${model.label} (Pinned)`,
    bindingMode: "pin",
    quantityKind,
    branchId:
      payload.kind === "scalar"
        ? payload.branch_id
        : (firstBranch?.branch_id ?? firstGrid?.branch_id),
    modeId:
      payload.kind === "scalar"
        ? (payload.mode_id ?? undefined)
        : (firstBranch?.mode_id ?? firstGrid?.mode_id ?? undefined),
    pinnedSnapshot: {
      pinnedAtIso,
      quantityKind,
      provenance: {
        contractVersion: provenance.contract_version ?? null,
        modelId: provenance.model_id,
        modelVersion: provenance.model_version,
        implementationVersion: provenance.implementation_version,
        formulationId: provenance.formulation_id,
        enabledEffects: [...(provenance.enabled_effects ?? [])],
        effectiveParametersSi: { ...(provenance.effective_parameters_si ?? {}) },
        samplingSpec: { ...((provenance.sampling ?? {}) as Record<string, unknown>) },
        publications: (provenance.publications ?? []).map((pub) => ({
          authors: pub.authors,
          title: pub.title,
          journal: pub.journal,
          year: pub.year,
          ...(pub.doi ? { doi: pub.doi } : {}),
          ...(pub.equations ? { equations: [...pub.equations] } : {}),
        })),
        implementationValidationStatus: provenance.implementation_validation_status,
        applicabilityStatus: provenance.applicability_status,
        ...(provenance.applicability_reasons
          ? { applicabilityReasons: [...provenance.applicability_reasons] }
          : {}),
        evaluatedAtIso: pinnedAtIso,
      },
      evaluatedData: {
        quantity: result.quantity,
        payload,
      },
    },
    presentation: { visible: true, lineStyle: "solid" },
    status: "ready",
    applicabilityStatus: provenance.applicability_status,
    applicabilityReasons: [...(provenance.applicability_reasons ?? [])],
    evaluatedRevision: model.computeRevision,
  };
}

function ConnectedAnalyticalModelLibraryDialogBody({
  dialogState,
  workspace,
  contextStore,
  derivedRegistry,
}: {
  readonly dialogState: AnalyticalLibraryDialogState;
  readonly workspace: AnalyzeWorkspaceStore;
  readonly contextStore: AnalysisContextStore;
  readonly derivedRegistry: DerivedDatasetRegistry;
}): JSX.Element {
  const library = useAnalyticalModelLibraryResource({ enabled: dialogState.open });
  return (
    <AnalyticalModelLibraryDialogContent
      contextStore={contextStore}
      derivedRegistry={derivedRegistry}
      dialogState={dialogState}
      errorMessage={library.error ? String(library.error) : null}
      isLoading={library.status === "loading" && !library.data}
      manifests={library.data?.models ?? []}
      userModels={library.data?.user_models ?? []}
      workspace={workspace}
    />
  );
}

function AnalyticalModelLibraryDialogContent({
  dialogState,
  workspace,
  contextStore,
  derivedRegistry,
  manifests,
  userModels,
  isLoading,
  errorMessage,
}: {
  readonly dialogState: AnalyticalLibraryDialogState;
  readonly workspace: AnalyzeWorkspaceStore;
  readonly contextStore: AnalysisContextStore;
  readonly derivedRegistry: DerivedDatasetRegistry;
  readonly manifests: readonly AnalyticalModelManifestDto[];
  readonly userModels: readonly UserAnalyticalModelLibraryEntryDto[];
  readonly isLoading: boolean;
  readonly errorMessage: string | null;
}): JSX.Element {
  const workspaceState = useAnalyzeWorkspaceSelector((s) => s, { store: workspace });
  const [sourceTab, setSourceTab] = useState<"builtin" | "my-models" | "project">(
    dialogState.intent === "attach-reference" && workspaceState.analyticalModels.length > 0
      ? "project"
      : dialogState.initialSourceTab,
  );
  const [searchQuery, setSearchQuery] = useState("");
  const [categoryFilter, setCategoryFilter] = useState<string>("all");
  const [selectedModelId, setSelectedModelId] = useState<string>(
    dialogState.initialModelId ?? "",
  );
  const [selectedUserModelId, setSelectedUserModelId] = useState<string>("");
  const [selectedProjectModelId, setSelectedProjectModelId] = useState<string>("");
  const [selectedPresetId, setSelectedPresetId] = useState<string | null>(null);

  const hostInstance = useMemo(
    () =>
      dialogState.hostInstanceId
        ? workspaceState.instances.find(
            (inst) => inst.instanceId === dialogState.hostInstanceId,
          ) ?? null
        : null,
    [dialogState.hostInstanceId, workspaceState.instances],
  );

  const hostDefinition = useMemo(
    () =>
      hostInstance
        ? ANALYZE_MODULE_REGISTRY.getDefinition(hostInstance.moduleId) ?? null
        : null,
    [hostInstance],
  );

  const hostAcceptedQuantities = useMemo(
    () => hostDefinition?.acceptedReferenceQuantities ?? [],
    [hostDefinition],
  );

  const isAttachMode =
    dialogState.intent === "attach-reference" &&
    hostInstance !== null &&
    hostAcceptedQuantities.length > 0;

  // Quantity + SI unit + dimensionality compatibility map when attaching to a host analysis
  const compatibleQuantityMap = useMemo(() => {
    if (!isAttachMode) return null;
    const summaries = manifests.map((m) => toAnalyticalModelCatalogSummary(m));
    const matches = matchCompatibleAnalyticalModels(hostAcceptedQuantities, summaries);
    return new Map(matches.map((m) => [m.model.modelId, m.matchedQuantities]));
  }, [hostAcceptedQuantities, isAttachMode, manifests]);

  const categories = useMemo(() => {
    const set = new Set<string>();
    for (const m of manifests) set.add(m.category);
    return Array.from(set).sort();
  }, [manifests]);

  const filteredManifests = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return manifests.filter((m) => {
      if (compatibleQuantityMap && !compatibleQuantityMap.has(m.model_id)) {
        return false;
      }
      if (categoryFilter !== "all" && m.category !== categoryFilter) {
        return false;
      }
      if (!q) return true;
      const haystack = [
        m.model_id,
        m.title,
        m.short_title,
        m.summary,
        m.category,
        ...(m.outputs ?? []).map((o) => `${o.kind} ${o.label}`),
        ...(m.publications ?? []).map((p) => `${p.authors} ${p.title} ${p.year}`),
      ]
        .join(" ")
        .toLowerCase();
      return haystack.includes(q);
    });
  }, [categoryFilter, compatibleQuantityMap, manifests, searchQuery]);

  const assessedUserModels = useMemo(
    () =>
      userModels.map((entry) => {
        const compat = entry.record_compatibility
          ? fromWireSavedModelCompatibility(entry.record_compatibility)
          : assessSavedAnalyticalModelRecord(
              {
                modelId: entry.model_id,
                modelVersion: entry.model_version,
                contractVersion: entry.contract_version ?? null,
                formulationId: entry.formulation_id,
                enabledEffects: entry.enabled_effects,
                parametersSi: entry.parameters_si,
              },
              manifests,
            );
        return { entry, compatibility: compat };
      }),
    [manifests, userModels],
  );

  const filteredUserModels = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return assessedUserModels.filter(({ entry }) => {
      if (compatibleQuantityMap && !compatibleQuantityMap.has(entry.model_id)) {
        return false;
      }
      if (!q) return true;
      return `${entry.name} ${entry.model_id} ${(entry.tags ?? []).join(" ")} ${entry.notes ?? ""}`
        .toLowerCase()
        .includes(q);
    });
  }, [assessedUserModels, compatibleQuantityMap, searchQuery]);

  const compatibleProjectModels = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return workspaceState.analyticalModels
      .map((model) => {
        const matchedQuantities = compatibleQuantityMap
          ? (compatibleQuantityMap.get(model.modelId) ?? [])
          : (manifests
              .find((m) => m.model_id === model.modelId)
              ?.outputs.map((o) => o.kind) ?? []);
        return { model, matchedQuantities };
      })
      .filter(({ model, matchedQuantities }) => {
        if (compatibleQuantityMap && matchedQuantities.length === 0) return false;
        if (!q) return true;
        return `${model.label} ${model.modelId} ${model.formulationId}`
          .toLowerCase()
          .includes(q);
      });
  }, [compatibleQuantityMap, manifests, searchQuery, workspaceState.analyticalModels]);

  const activeUserModel = useMemo(
    () =>
      sourceTab === "my-models"
        ? (filteredUserModels.find((u) => u.entry.id === selectedUserModelId) ??
            filteredUserModels[0] ??
            null)
        : null,
    [filteredUserModels, selectedUserModelId, sourceTab],
  );

  const activeProjectModelEntry = useMemo(
    () =>
      sourceTab === "project"
        ? (compatibleProjectModels.find(
            (p) => p.model.modelInstanceId === selectedProjectModelId,
          ) ??
            compatibleProjectModels[0] ??
            null)
        : null,
    [compatibleProjectModels, selectedProjectModelId, sourceTab],
  );

  const activeManifest = useMemo(() => {
    if (sourceTab === "my-models" && activeUserModel) {
      return (
        manifests.find((m) => m.model_id === activeUserModel.entry.model_id) ?? null
      );
    }
    if (sourceTab === "project" && activeProjectModelEntry) {
      return (
        manifests.find((m) => m.model_id === activeProjectModelEntry.model.modelId) ??
        null
      );
    }
    const exact =
      filteredManifests.find((m) => m.model_id === selectedModelId) ??
      manifests.find((m) => m.model_id === selectedModelId) ??
      null;
    return exact ?? filteredManifests[0] ?? null;
  }, [
    activeProjectModelEntry,
    activeUserModel,
    filteredManifests,
    manifests,
    selectedModelId,
    sourceTab,
  ]);

  const previewDraft = useMemo<AnalyticalStudyDraft | null>(() => {
    if (!activeManifest) return null;
    if (sourceTab === "my-models" && activeUserModel) {
      const base = createDefaultAnalyticalStudyDraft(activeManifest);
      return {
        ...base,
        formulationId: activeUserModel.entry.formulation_id || base.formulationId,
        enabledEffects: [...activeUserModel.entry.enabled_effects],
        parametersSi: { ...base.parametersSi, ...activeUserModel.entry.parameters_si },
      };
    }
    if (sourceTab === "project" && activeProjectModelEntry) {
      const base = createDefaultAnalyticalStudyDraft(activeManifest);
      return {
        ...base,
        formulationId: activeProjectModelEntry.model.formulationId || base.formulationId,
        enabledEffects: [...activeProjectModelEntry.model.enabledEffects],
        parametersSi: {
          ...base.parametersSi,
          ...activeProjectModelEntry.model.draftParams,
        },
      };
    }
    const base = createDefaultAnalyticalStudyDraft(activeManifest);
    if (selectedPresetId) {
      return applyPresetToAnalyticalStudyDraft(activeManifest, selectedPresetId, base);
    }
    return base;
  }, [activeManifest, activeProjectModelEntry, activeUserModel, selectedPresetId, sourceTab]);

  const isSelectedUserModelBlocked =
    sourceTab === "my-models" &&
    activeUserModel?.compatibility.status === "blocked_read_only";

  const activeProjectEvalResult = useMemo<EvaluateResultDto | null>(() => {
    const model = activeProjectModelEntry?.model;
    if (!model) return null;
    const ds = model.resultDatasetId
      ? derivedRegistry.get(model.resultDatasetId)
      : derivedRegistry.getLatestForProducer(model.modelInstanceId);
    if (!ds) return null;
    const payload = derivedRegistry.getPayload<EvaluateResultDto>(ds.payloadLeaseId);
    return payload && payload.payload && payload.provenance ? payload : null;
  }, [activeProjectModelEntry, derivedRegistry]);

  const handleClose = useCallback(() => {
    analyzeShellState.closeAnalyticalLibraryDialog();
  }, []);

  const handleAddToProjectModels = useCallback(() => {
    if (!activeManifest || !previewDraft || isSelectedUserModelBlocked) return;
    const label =
      sourceTab === "my-models" && activeUserModel
        ? activeUserModel.entry.name
        : activeManifest.short_title || activeManifest.title;
    workspace.createAnalyticalModelInstance(
      buildModelInstanceFromManifest(activeManifest, previewDraft, {
        label,
        customLibraryId: sourceTab === "my-models" ? activeUserModel?.entry.id ?? null : null,
        select: true,
      }),
    );
    analyzeShellState.setLeftDrawerView("analyze-tree");
    analyzeShellState.setRightAnalyzeToolActive(true);
    handleClose();
  }, [
    activeManifest,
    activeUserModel,
    handleClose,
    isSelectedUserModelBlocked,
    previewDraft,
    sourceTab,
    workspace,
  ]);

  const handleCreateAnalyticalStudy = useCallback(() => {
    if (!activeManifest || !previewDraft || isSelectedUserModelBlocked) return;
    let modelInstance: AnalyticalModelInstance;
    if (sourceTab === "project" && activeProjectModelEntry) {
      modelInstance = activeProjectModelEntry.model;
    } else {
      const label =
        sourceTab === "my-models" && activeUserModel
          ? activeUserModel.entry.name
          : activeManifest.short_title || activeManifest.title;
      modelInstance = workspace.createAnalyticalModelInstance(
        buildModelInstanceFromManifest(activeManifest, previewDraft, {
          label,
          customLibraryId:
            sourceTab === "my-models" ? activeUserModel?.entry.id ?? null : null,
          select: false,
        }),
      );
    }

    createAnalyzeDraftInstance(
      {
        moduleId: "analysis.analytical-study",
        label: `Study · ${modelInstance.label}`,
        source: null,
        inputBindings: [
          {
            kind: "analytical_model",
            modelInstanceId: modelInstance.modelInstanceId,
            modelRevision: String(modelInstance.computeRevision),
            role: "primary",
            quantityId: previewDraft.quantity,
            label: modelInstance.label,
          },
        ],
        draftParams: {
          modelInstanceId: modelInstance.modelInstanceId,
          modelId: modelInstance.modelId,
          quantity: previewDraft.quantity,
        },
      },
      {
        analyzeWorkspace: workspace,
        analysisContext: contextStore,
      },
    );
    analyzeShellState.setLeftDrawerView("analyze-tree");
    analyzeShellState.setRightAnalyzeToolActive(true);
    handleClose();
  }, [
    activeManifest,
    activeProjectModelEntry,
    activeUserModel,
    contextStore,
    handleClose,
    isSelectedUserModelBlocked,
    previewDraft,
    sourceTab,
    workspace,
  ]);

  const handleAttachToHost = useCallback(
    (mode: "link" | "copy" | "pin") => {
      if (!hostInstance || !activeManifest || !previewDraft || isSelectedUserModelBlocked) {
        return;
      }
      const matched = compatibleQuantityMap?.get(activeManifest.model_id) ?? [];
      const quantityKind = matched[0] ?? previewDraft.quantity;

      if (sourceTab === "project" && activeProjectModelEntry) {
        const model = activeProjectModelEntry.model;
        if (mode === "link") {
          workspace.attachAnalyticalReference(
            hostInstance.instanceId,
            createLinkedBinding(model, quantityKind),
          );
        } else if (mode === "copy") {
          workspace.attachAnalyticalReference(
            hostInstance.instanceId,
            createCopiedBinding(model, quantityKind),
          );
        } else if (mode === "pin" && activeProjectEvalResult) {
          workspace.attachAnalyticalReference(
            hostInstance.instanceId,
            createPinnedBinding(model, quantityKind, activeProjectEvalResult),
          );
        }
        handleClose();
        return;
      }

      const label =
        sourceTab === "my-models" && activeUserModel
          ? activeUserModel.entry.name
          : activeManifest.short_title || activeManifest.title;
      const created = workspace.createAnalyticalModelInstance(
        buildModelInstanceFromManifest(activeManifest, previewDraft, {
          label,
          customLibraryId:
            sourceTab === "my-models" ? activeUserModel?.entry.id ?? null : null,
          select: false,
        }),
      );
      workspace.attachAnalyticalReference(
        hostInstance.instanceId,
        mode === "copy"
          ? createCopiedBinding(created, quantityKind)
          : createLinkedBinding(created, quantityKind),
      );
      handleClose();
    },
    [
      activeManifest,
      activeProjectEvalResult,
      activeProjectModelEntry,
      activeUserModel,
      compatibleQuantityMap,
      handleClose,
      hostInstance,
      isSelectedUserModelBlocked,
      previewDraft,
      sourceTab,
      workspace,
    ],
  );

  return (
    <Dialog open={dialogState.open} onOpenChange={(open) => !open && handleClose()}>
      <DialogContent
        className="flex h-[82vh] max-h-[820px] w-[92vw] max-w-[1040px] flex-col gap-fm-2 overflow-hidden p-fm-4"
        data-analytical-library-dialog="true"
        data-dialog-intent={dialogState.intent}
      >
        <DialogHeader>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <BookOpen aria-hidden="true" className="text-fm-accent" size={16} />
              <DialogTitle>Analytical Model Library</DialogTitle>
              <Badge variant="secondary">{manifests.length} built-in</Badge>
              <Badge variant="secondary">{userModels.length} My Models</Badge>
            </div>
            {isAttachMode && hostInstance ? (
              <Badge variant="accent">
                Filtered for {hostInstance.label} ({hostAcceptedQuantities.join(", ")})
              </Badge>
            ) : null}
          </div>
          <DialogDescription>
            Inspect governing equations, SI parameters, publications, validation benchmarks, and
            Python recipes before adding a shared project model or creating an Analytical Study.
            Browsing or cancelling never modifies your project.
          </DialogDescription>
        </DialogHeader>

        <div className="flex min-h-0 flex-1 gap-fm-3 overflow-hidden">
          {/* Left pane: Search + Library / My Models / Project list */}
          <div className="flex w-80 shrink-0 flex-col gap-fm-2 overflow-hidden border-r border-fm-border-subtle pr-fm-3">
            <InputGroup>
              <InputGroupAddon align="inline-start">
                <Search aria-hidden="true" size={13} />
              </InputGroupAddon>
              <InputGroupInput
                aria-label="Search analytical model library"
                placeholder="Search model, author, f(k), f₀…"
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
              />
              {searchQuery ? (
                <InputGroupAddon align="inline-end">
                  <InputGroupButton
                    aria-label="Clear library search"
                    size="icon"
                    type="button"
                    onClick={() => setSearchQuery("")}
                  >
                    <X aria-hidden="true" size={12} />
                  </InputGroupButton>
                </InputGroupAddon>
              ) : null}
            </InputGroup>

            <Tabs
              value={sourceTab}
              onValueChange={(v) => {
                setSourceTab(v as "builtin" | "my-models" | "project");
                setSelectedPresetId(null);
              }}
            >
              <TabsList className="w-full">
                <TabsTrigger className="flex-1 text-xs" value="builtin">
                  Library ({filteredManifests.length})
                </TabsTrigger>
                <TabsTrigger className="flex-1 text-xs" value="my-models">
                  My Models ({filteredUserModels.length})
                </TabsTrigger>
                {isAttachMode ? (
                  <TabsTrigger className="flex-1 text-xs" value="project">
                    Project ({compatibleProjectModels.length})
                  </TabsTrigger>
                ) : null}
              </TabsList>
            </Tabs>

            {sourceTab === "builtin" && categories.length > 1 ? (
              <div className="flex flex-wrap gap-1">
                <button
                  className={cn(
                    "rounded-full border px-2 py-0.5 text-[10px] transition-colors",
                    categoryFilter === "all"
                      ? "border-fm-accent bg-fm-accent/15 text-fm-accent"
                      : "border-fm-border-subtle bg-fm-field text-fm-secondary hover:text-fm-primary",
                  )}
                  type="button"
                  onClick={() => setCategoryFilter("all")}
                >
                  All
                </button>
                {categories.map((cat) => (
                  <button
                    className={cn(
                      "rounded-full border px-2 py-0.5 text-[10px] transition-colors",
                      categoryFilter === cat
                        ? "border-fm-accent bg-fm-accent/15 text-fm-accent"
                        : "border-fm-border-subtle bg-fm-field text-fm-secondary hover:text-fm-primary",
                    )}
                    key={cat}
                    type="button"
                    onClick={() => setCategoryFilter(cat)}
                  >
                    {CATEGORY_LABELS[cat] ?? cat}
                  </button>
                ))}
              </div>
            ) : null}

            <ScrollArea className="min-h-0 flex-1">
              {isLoading ? (
                <p className="p-2 text-xs text-fm-muted">
                  Loading Analytical Model Library from API…
                </p>
              ) : errorMessage ? (
                <div className="rounded-fm-input border border-fm-danger/40 bg-fm-danger/10 p-2 text-xs text-fm-danger">
                  {errorMessage}
                </div>
              ) : sourceTab === "builtin" ? (
                <div className="flex flex-col gap-1 pr-1" role="listbox" aria-label="Built-in analytical models">
                  {filteredManifests.map((m) => {
                    const isSelected = activeManifest?.model_id === m.model_id;
                    return (
                      <button
                        aria-selected={isSelected}
                        className={cn(
                          "flex flex-col gap-1 rounded-fm-input border px-2.5 py-2 text-left transition-colors",
                          isSelected
                            ? "border-fm-accent bg-fm-accent/10"
                            : "border-fm-border-subtle bg-fm-field hover:bg-fm-panel",
                        )}
                        data-library-model-id={m.model_id}
                        key={m.model_id}
                        role="option"
                        type="button"
                        onClick={() => {
                          setSelectedModelId(m.model_id);
                          setSelectedPresetId(null);
                        }}
                      >
                        <div className="flex items-center justify-between gap-1">
                          <span className="truncate text-xs font-medium text-fm-primary">
                            {m.short_title || m.title}
                          </span>
                          <Badge variant="secondary">v{m.model_version}</Badge>
                        </div>
                        <span className="truncate font-fm-mono text-[10px] text-fm-muted">
                          {m.model_id}
                        </span>
                        <div className="flex flex-wrap gap-1">
                          {(m.outputs ?? []).map((o) => (
                            <Badge key={o.kind} variant="secondary">
                              {o.kind}
                            </Badge>
                          ))}
                        </div>
                      </button>
                    );
                  })}
                  {filteredManifests.length === 0 ? (
                    <p className="p-2 text-xs text-fm-muted">
                      No analytical models match the current filter.
                    </p>
                  ) : null}
                </div>
              ) : sourceTab === "my-models" ? (
                <div className="flex flex-col gap-1 pr-1" role="listbox" aria-label="My Models">
                  {filteredUserModels.map(({ entry, compatibility }) => {
                    const isSelected = activeUserModel?.entry.id === entry.id;
                    const blocked = compatibility.status === "blocked_read_only";
                    return (
                      <button
                        aria-selected={isSelected}
                        className={cn(
                          "flex flex-col gap-1 rounded-fm-input border px-2.5 py-2 text-left transition-colors",
                          isSelected
                            ? "border-fm-accent bg-fm-accent/10"
                            : "border-fm-border-subtle bg-fm-field hover:bg-fm-panel",
                        )}
                        data-library-user-model-id={entry.id}
                        key={entry.id}
                        role="option"
                        type="button"
                        onClick={() => setSelectedUserModelId(entry.id)}
                      >
                        <div className="flex items-center justify-between gap-1">
                          <span className="flex items-center gap-1 truncate text-xs font-medium text-fm-primary">
                            <User aria-hidden="true" size={12} />
                            {entry.name}
                          </span>
                          {blocked ? (
                            <Badge variant="danger">Read-only</Badge>
                          ) : compatibility.status === "proven_migration" ? (
                            <Badge variant="warning">v1 → v2</Badge>
                          ) : (
                            <Badge variant="success">Compatible</Badge>
                          )}
                        </div>
                        <span className="truncate font-fm-mono text-[10px] text-fm-muted">
                          {entry.model_id}@{entry.model_version} · {entry.formulation_id}
                        </span>
                      </button>
                    );
                  })}
                  {filteredUserModels.length === 0 ? (
                    <p className="p-2 text-xs text-fm-muted">
                      No saved entries in My Models yet.
                    </p>
                  ) : null}
                </div>
              ) : (
                <div className="flex flex-col gap-1 pr-1" role="listbox" aria-label="Project analytical models">
                  {compatibleProjectModels.map(({ model, matchedQuantities }) => {
                    const isSelected =
                      activeProjectModelEntry?.model.modelInstanceId === model.modelInstanceId;
                    return (
                      <button
                        aria-selected={isSelected}
                        className={cn(
                          "flex flex-col gap-1 rounded-fm-input border px-2.5 py-2 text-left transition-colors",
                          isSelected
                            ? "border-fm-accent bg-fm-accent/10"
                            : "border-fm-border-subtle bg-fm-field hover:bg-fm-panel",
                        )}
                        data-library-project-model-id={model.modelInstanceId}
                        key={model.modelInstanceId}
                        role="option"
                        type="button"
                        onClick={() => setSelectedProjectModelId(model.modelInstanceId)}
                      >
                        <div className="flex items-center justify-between gap-1">
                          <span className="truncate text-xs font-medium text-fm-primary">
                            {model.label}
                          </span>
                          <Badge variant="secondary">{model.status}</Badge>
                        </div>
                        <span className="truncate font-fm-mono text-[10px] text-fm-muted">
                          {model.modelId} · {matchedQuantities.join(", ")}
                        </span>
                      </button>
                    );
                  })}
                  {compatibleProjectModels.length === 0 ? (
                    <p className="p-2 text-xs text-fm-muted">
                      No compatible project models yet. Switch to Library to add one.
                    </p>
                  ) : null}
                </div>
              )}
            </ScrollArea>
          </div>

          {/* Right pane: Wide 7-tab AnalyticalModelCard */}
          <div className="min-h-0 flex-1 overflow-y-auto pr-1">
            {isSelectedUserModelBlocked && activeUserModel ? (
              <div
                className="mb-fm-2 flex items-start gap-2 rounded-fm-card border border-fm-danger/40 bg-fm-danger/10 p-fm-3 text-xs text-fm-danger"
                role="alert"
              >
                <AlertTriangle aria-hidden="true" className="mt-0.5 shrink-0" size={15} />
                <div className="flex flex-col gap-1">
                  <span className="font-semibold">
                    Record Compatibility:{" "}
                    {formatRecordCompatibilityStatusLabel(activeUserModel.compatibility.status)}
                  </span>
                  <p className="text-fm-primary">{activeUserModel.compatibility.reason}</p>
                </div>
              </div>
            ) : null}

            {activeManifest && previewDraft ? (
              <AnalyticalModelCard
                draft={previewDraft}
                manifest={activeManifest}
                onApplyPreset={(presetId) => setSelectedPresetId(presetId)}
              />
            ) : (
              <div className="flex h-full flex-col items-center justify-center gap-2 text-center text-xs text-fm-muted">
                <Sparkles aria-hidden="true" size={20} />
                <p>Select an analytical model to inspect its equations, parameters, and validation.</p>
              </div>
            )}
          </div>
        </div>

        <DialogFooter className="flex flex-wrap items-center justify-between gap-2 border-t border-fm-border-subtle pt-fm-2">
          <Button size="sm" type="button" variant="ghost" onClick={handleClose}>
            Cancel
          </Button>
          <div className="flex flex-wrap items-center gap-fm-1.5">
            {isAttachMode && hostInstance ? (
              sourceTab === "project" && activeProjectModelEntry ? (
                <>
                  <Button
                    disabled={!activeManifest || isSelectedUserModelBlocked}
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => handleAttachToHost("copy")}
                  >
                    <Copy aria-hidden="true" data-icon="inline-start" size={13} />
                    Create Independent Copy
                  </Button>
                  <Button
                    disabled={!activeProjectEvalResult || isSelectedUserModelBlocked}
                    disabledReason={
                      !activeProjectEvalResult
                        ? "Evaluate this project model first before pinning its result."
                        : undefined
                    }
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => handleAttachToHost("pin")}
                  >
                    <Pin aria-hidden="true" data-icon="inline-start" size={13} />
                    Pin Current Result
                  </Button>
                  <Button
                    disabled={!activeManifest || isSelectedUserModelBlocked}
                    size="sm"
                    type="button"
                    variant="primary"
                    onClick={() => handleAttachToHost("link")}
                  >
                    <Link2 aria-hidden="true" data-icon="inline-start" size={13} />
                    Link Existing Model
                  </Button>
                </>
              ) : (
                <>
                  <Button
                    disabled={!activeManifest || isSelectedUserModelBlocked}
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => handleAttachToHost("copy")}
                  >
                    <Copy aria-hidden="true" data-icon="inline-start" size={13} />
                    Attach Independent Copy
                  </Button>
                  <Button
                    disabled={!activeManifest || isSelectedUserModelBlocked}
                    size="sm"
                    type="button"
                    variant="primary"
                    onClick={() => handleAttachToHost("link")}
                  >
                    <Link2 aria-hidden="true" data-icon="inline-start" size={13} />
                    Add &amp; Link to {hostInstance.label}
                  </Button>
                </>
              )
            ) : (
              <>
                <Button
                  disabled={!activeManifest || isSelectedUserModelBlocked}
                  disabledReason={
                    isSelectedUserModelBlocked
                      ? (activeUserModel?.compatibility.reason ??
                        "Incompatible saved model record.")
                      : undefined
                  }
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={handleAddToProjectModels}
                >
                  <Plus aria-hidden="true" data-icon="inline-start" size={13} />
                  Add Model to Project
                </Button>
                <Button
                  disabled={!activeManifest || isSelectedUserModelBlocked}
                  disabledReason={
                    isSelectedUserModelBlocked
                      ? (activeUserModel?.compatibility.reason ??
                        "Incompatible saved model record.")
                      : undefined
                  }
                  size="sm"
                  type="button"
                  variant="primary"
                  onClick={handleCreateAnalyticalStudy}
                >
                  <FlaskConical aria-hidden="true" data-icon="inline-start" size={13} />
                  Create Analytical Study
                </Button>
              </>
            )}
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/**
 * Shared wide 7-tab Analytical Model Library modal mounted once in `AnalyzeStudioHost`
 * and invoked from every Analyze entrypoint (`Add Analysis → Models`, `New Analytical Model`,
 * Analyze Tree `+`, and `Analytical Models` Inspector section).
 */
export function AnalyticalModelLibraryDialog({
  workspaceStore: explicitWorkspaceStore,
  contextStore: explicitContextStore,
  derivedRegistry: explicitDerivedRegistry,
  manifestsOverride,
  userModelsOverride,
}: AnalyticalModelLibraryDialogProps = {}): JSX.Element | null {
  const kernel = useOptionalKernel();
  const workspace = useAnalyzeWorkspaceStore(
    explicitWorkspaceStore ?? kernel?.analyzeWorkspace,
  );
  const contextStore = useAnalysisContextStore(
    explicitContextStore ?? kernel?.analysisContext,
  );
  const derivedRegistry = useDerivedDatasetRegistry(
    explicitDerivedRegistry ?? kernel?.derivedDatasets,
  );
  const dialogState = useAnalyzeShellState((s) => s.analyticalLibraryDialog);

  if (!dialogState.open) return null;

  if (
    manifestsOverride === undefined &&
    kernel &&
    hasWorkspaceAnalyticalModelsApi(kernel.api)
  ) {
    return (
      <ConnectedAnalyticalModelLibraryDialogBody
        contextStore={contextStore}
        derivedRegistry={derivedRegistry}
        dialogState={dialogState}
        workspace={workspace}
      />
    );
  }

  return (
    <AnalyticalModelLibraryDialogContent
      contextStore={contextStore}
      derivedRegistry={derivedRegistry}
      dialogState={dialogState}
      errorMessage={null}
      isLoading={false}
      manifests={manifestsOverride ?? []}
      userModels={userModelsOverride ?? []}
      workspace={workspace}
    />
  );
}
