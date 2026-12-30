"use client";

import {
  AlertTriangle,
  Atom,
  BarChart3,
  BookOpen,
  Database,
  ExternalLink,
  Folder,
  FolderKanban,
  Lock,
  Play,
  Plus,
  Sparkles,
  Waves,
} from "lucide-react";
import { useMemo, useState } from "react";

import {
  ANALYZE_MODULE_REGISTRY,
  ANALYZE_STARTER_TEMPLATES,
  createAnalyzeDraftInstance,
  evaluateDefinitionAvailability,
  instantiateAnalyzeTemplate,
  openAnalyzeSource,
  type AnalysisContextStore,
  type AnalysisFolderNode,
  type AnalysisInstance,
  type AnalysisSource,
  type AnalyticalModelInstance,
  type AnalyzeModuleId,
  type AnalyzeModuleRegistry,
  type AnalyzeWorkspaceRuntimeState,
  type AnalyzeWorkspaceStore,
} from "@/kernel/analysis";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";

import {
  formatInstanceStatusLabel,
  formatSolverStageStatusLabel,
} from "./analyzeTreeModel";
import { navigateToStudyStage } from "./SolverResultStageWorkspace";

export interface AnalyzeCenterFallbackStageProps {
  readonly state: AnalyzeWorkspaceRuntimeState;
  readonly workspace: AnalyzeWorkspaceStore;
  readonly contextStore: AnalysisContextStore;
  readonly registry?: AnalyzeModuleRegistry;
  readonly selectedSource?: AnalysisSource | null;
  readonly selectedFolder?: AnalysisFolderNode | null;
  readonly selectedModel?: AnalyticalModelInstance | null;
  readonly draftInstanceNeedingCompute?: AnalysisInstance | null;
  readonly onComputeInstance?: (instanceId: string) => void;
}

const FEATURED_POSTPROCESSING_IDS: readonly AnalyzeModuleId[] = [
  "analysis.fft-spectrum",
  "analysis.stft",
  "analysis.space-time-fft",
  "analysis.comparison",
];

/**
 * Unified Analyze Studio entry & non-result workspace surface:
 * - Landing (`none`) works identically for active simulation, empty session, and archive:
 *   Shared Data Sources bar directly above the 3 visible working sections:
 *     1. Solver Results (automatic from Study stages & inspected archives)
 *     2. Postprocessing (manually added transforms with explicit Compute)
 *     3. Analytical Studies (standalone theories & Analytical Model Library without simulation)
 * - ZERO implicit Compute or Evaluate calls on open, source switch, or selection.
 */
export function AnalyzeCenterFallbackStage({
  state,
  workspace,
  contextStore,
  registry = ANALYZE_MODULE_REGISTRY,
  selectedSource = null,
  selectedFolder = null,
  selectedModel = null,
  draftInstanceNeedingCompute = null,
  onComputeInstance,
}: AnalyzeCenterFallbackStageProps) {
  const kernel = useOptionalKernel();
  const [chosenSourceId, setChosenSourceId] = useState<string>("__default__");
  const [archiveOpenerOpen, setArchiveOpenerOpen] = useState(false);
  const [archivePathInput, setArchivePathInput] = useState("");

  const activeEntrySource = useMemo<AnalysisSource | null>(() => {
    if (selectedSource) return selectedSource;
    if (chosenSourceId !== "__default__") {
      const exact = state.sources.find((s) => s.id === chosenSourceId);
      if (exact) return exact;
    }
    return state.sources[0] ?? null;
  }, [chosenSourceId, selectedSource, state.sources]);

  const openCatalog = () => {
    analyzeShellState.setLeftDrawerView("analyze-catalog");
  };

  const handleOpenArchivePath = () => {
    const trimmed = archivePathInput.trim();
    if (!trimmed) return;
    const isH5 = /\.h5$/i.test(trimmed) || /\.hdf5$/i.test(trimmed);
    const isZarrZip = /\.zarr\.zip$/i.test(trimmed);
    const fileName = trimmed.split(/[\\/]/).filter(Boolean).pop() ?? trimmed;
    const nextSource: AnalysisSource = {
      kind: "standalone-file",
      id: `standalone-file:${trimmed}`,
      path: trimmed,
      format: isH5 ? "hdf5" : isZarrZip ? "zarr_zip" : "zarr_v2",
      label: fileName,
    };
    void openAnalyzeSource(
      { source: nextSource, preserveDrawerView: true },
      {
        api: kernel?.api,
        analysisContext: contextStore,
        analyzeWorkspace: workspace,
        derivedRegistry: kernel?.derivedDatasets,
        layout: kernel?.layout,
      },
    );
    setChosenSourceId(nextSource.id);
    setArchivePathInput("");
    setArchiveOpenerOpen(false);
  };

  const renderOpenNotice = () => {
    if (!state.openNotice) return null;
    return (
      <div
        className="fm-analyze-stage__notice"
        data-analyze-open-notice={state.openNotice.code}
        role="alert"
      >
        <AlertTriangle aria-hidden="true" size={16} />
        <div>
          <strong>{state.openNotice.title}</strong>
          <p>{state.openNotice.message}</p>
        </div>
      </div>
    );
  };

  // 1. Draft / unmaterialized view prompt
  if (draftInstanceNeedingCompute) {
    const def = registry.getDefinition(draftInstanceNeedingCompute.moduleId);
    const activeView = draftInstanceNeedingCompute.views.find(
      (v) => v.viewId === draftInstanceNeedingCompute.activeViewId,
    );
    return (
      <div className="fm-analyze-stage" data-analyze-center-stage="draft-prompt">
        {renderOpenNotice()}
        <div className="fm-analyze-stage__card">
          <div className="fm-analyze-stage__eyebrow">
            <Sparkles aria-hidden="true" size={15} />
            <span>{def?.title ?? draftInstanceNeedingCompute.moduleId}</span>
            <Badge variant="secondary">
              {formatInstanceStatusLabel(draftInstanceNeedingCompute.status)}
            </Badge>
          </div>
          <h2 className="fm-analyze-stage__heading">{draftInstanceNeedingCompute.label}</h2>
          <p className="fm-analyze-stage__copy">
            {activeView
              ? `View "${activeView.label}" has not been computed yet. Configure Input, Target, and Method in the right Inspector, then run Compute explicitly.`
              : "Configure Input, Target, and Method in the right Inspector, then press Compute. Opening or selecting a draft never runs computations automatically."}
          </p>
          <div className="fm-analyze-stage__actions">
            <Button
              size="sm"
              type="button"
              variant="secondary"
              onClick={() => {
                analyzeShellState.setRightAnalyzeToolActive(true);
                onComputeInstance?.(draftInstanceNeedingCompute.instanceId);
              }}
            >
              <Play aria-hidden="true" data-icon="inline-start" size={14} />
              <span>Open Inspector to Compute</span>
            </Button>
          </div>
        </div>
      </div>
    );
  }

  // 2. Selected Data Source overview + matching catalog suggestions
  if (selectedSource) {
    const inspection = state.sourceInspections[selectedSource.id];
    const sourceDiscretization =
      selectedSource.kind === "active-study" || selectedSource.kind === "saved-run"
        ? selectedSource.discretization
        : undefined;
    const definitions = registry.listDefinitions();
    const matching = definitions
      .map((def) => ({
        def,
        availability: evaluateDefinitionAvailability(def, {
          activeSource: selectedSource,
          capabilities: inspection?.capabilities ?? null,
          datasets: inspection?.datasets ?? null,
          isInspecting: inspection?.status === "inspecting",
          isFemNodalTrajectory:
            inspection?.isFemNodalTrajectory ?? sourceDiscretization === "fem",
          spatialAxisCount: inspection?.spatialAxisCount ?? null,
          isPartialSource: inspection?.isPartial ?? false,
          isSyntheticSource: inspection?.isSynthetic ?? false,
        }),
      }))
      .filter((entry) => entry.def.inputContract !== "none");

    return (
      <div className="fm-analyze-stage" data-analyze-center-stage="source-overview">
        {renderOpenNotice()}
        <div className="fm-analyze-stage__card">
          <div className="fm-analyze-stage__eyebrow">
            <Database aria-hidden="true" size={15} />
            <span>Data Source</span>
            {sourceDiscretization ? (
              <Badge variant="secondary">{sourceDiscretization.toUpperCase()}</Badge>
            ) : null}
          </div>
          <h2 className="fm-analyze-stage__heading">{selectedSource.label}</h2>
          <p className="fm-analyze-stage__copy">
            {inspection?.status === "inspecting"
              ? "Inspecting source metadata and published datasets…"
              : inspection?.status === "error"
                ? `Inspection error: ${inspection.errorMessage ?? "Unable to read metadata."}`
                : `Source registered (${selectedSource.kind}). Choose an analysis below to create an independent draft — no computations start automatically.`}
          </p>

          <div className="fm-analyze-stage__suggestions">
            {matching.slice(0, 6).map(({ def, availability }) => (
              <div
                className="fm-analyze-stage__suggestion"
                data-availability={availability.status}
                key={def.id}
              >
                <div>
                  <strong>{def.title}</strong>
                  <p>
                    {availability.status === "unavailable"
                      ? availability.reason
                      : def.description}
                  </p>
                </div>
                <Button
                  disabled={availability.status !== "available"}
                  disabledReason={
                    availability.status !== "available" ? availability.reason : undefined
                  }
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={() =>
                    createAnalyzeDraftInstance(
                      { moduleId: def.id, source: selectedSource },
                      {
                        analyzeWorkspace: workspace,
                        analysisContext: contextStore,
                        moduleRegistry: registry,
                      },
                    )
                  }
                >
                  <Plus aria-hidden="true" data-icon="inline-start" size={13} />
                  <span>Add</span>
                </Button>
              </div>
            ))}
          </div>

          <div className="fm-analyze-stage__actions">
            <Button size="sm" type="button" variant="ghost" onClick={openCatalog}>
              <Plus aria-hidden="true" data-icon="inline-start" size={14} />
              <span>Browse full catalog</span>
            </Button>
          </div>
        </div>
      </div>
    );
  }

  // 3. Selected Folder overview
  if (selectedFolder) {
    const childInstances = state.instances.filter(
      (i) => i.folderId === selectedFolder.folderId,
    );
    const childModels = state.analyticalModels.filter(
      (m) => m.folderId === selectedFolder.folderId,
    );
    return (
      <div className="fm-analyze-stage" data-analyze-center-stage="folder-overview">
        {renderOpenNotice()}
        <div className="fm-analyze-stage__card">
          <div className="fm-analyze-stage__eyebrow">
            <Folder aria-hidden="true" size={15} />
            <span>Folder</span>
            <Badge variant="secondary">
              {childInstances.length + childModels.length} items
            </Badge>
          </div>
          <h2 className="fm-analyze-stage__heading">{selectedFolder.label}</h2>
          <p className="fm-analyze-stage__copy">
            Folders organize analyses visually without imposing data sources, execution order,
            or compute dependencies.
          </p>
          {childInstances.length > 0 ? (
            <div className="fm-analyze-stage__suggestions">
              {childInstances.map((inst) => (
                <div className="fm-analyze-stage__suggestion" key={inst.instanceId}>
                  <div>
                    <strong>{inst.label}</strong>
                    <p>{inst.moduleId}</p>
                  </div>
                  <Button
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() =>
                      workspace.select({
                        kind: "analysis-instance",
                        instanceId: inst.instanceId,
                        viewId: inst.activeViewId,
                      })
                    }
                  >
                    <span>Open</span>
                  </Button>
                </div>
              ))}
            </div>
          ) : null}
        </div>
      </div>
    );
  }

  // 4. Selected Analytical Model overview
  if (selectedModel) {
    return (
      <div className="fm-analyze-stage" data-analyze-center-stage="analytical-model">
        {renderOpenNotice()}
        <div className="fm-analyze-stage__card">
          <div className="fm-analyze-stage__eyebrow">
            <BookOpen aria-hidden="true" size={15} />
            <span>Analytical Model</span>
            <Badge variant="secondary">{formatInstanceStatusLabel(selectedModel.status)}</Badge>
          </div>
          <h2 className="fm-analyze-stage__heading">{selectedModel.label}</h2>
          <p className="fm-analyze-stage__copy">
            Model {selectedModel.modelId} (v{selectedModel.modelVersion}, formulation{" "}
            {selectedModel.formulationId}). Edit SI parameters and evaluate in the right
            Inspector, or attach this model via Link, Copy, or Pin inside any compatible
            analysis.
          </p>
          <div className="fm-analyze-stage__actions">
            <Button
              size="sm"
              type="button"
              variant="secondary"
              onClick={() => analyzeShellState.setRightAnalyzeToolActive(true)}
            >
              <span>Inspect model parameters</span>
            </Button>
          </div>
        </div>
      </div>
    );
  }

  // 5. Unified 3-Section Analyze Studio Entry (Active Study, Empty Session, or Archive)
  const entryInspection = activeEntrySource
    ? state.sourceInspections[activeEntrySource.id]
    : undefined;
  const entryDiscretization =
    activeEntrySource &&
    (activeEntrySource.kind === "active-study" || activeEntrySource.kind === "saved-run")
      ? activeEntrySource.discretization
      : undefined;

  const availabilityCtx = {
    activeSource: activeEntrySource,
    capabilities: entryInspection?.capabilities ?? null,
    datasets: entryInspection?.datasets ?? null,
    isInspecting: entryInspection?.status === "inspecting",
    isFemNodalTrajectory:
      entryInspection?.isFemNodalTrajectory ?? entryDiscretization === "fem",
    spatialAxisCount: entryInspection?.spatialAxisCount ?? null,
    isPartialSource: entryInspection?.isPartial ?? false,
    isSyntheticSource: entryInspection?.isSynthetic ?? false,
    availableInstanceCount: state.instances.length,
    availableAnalyticalModelCount: state.analyticalModels.length,
  };

  const eigensolveDef = registry.getDefinition("analysis.eigensolve") ?? null;
  const eigensolveAvailability = eigensolveDef
    ? evaluateDefinitionAvailability(eigensolveDef, availabilityCtx)
    : null;
  const hasAnyEigenSolverNode = state.solverResults.some(
    (node) =>
      node.stageKind === "eigenmodes" ||
      node.stageKind === "eigen" ||
      node.stageKind === "modal_eigen" ||
      node.stageKind === "eigensolve",
  );

  const featuredPostprocessing = FEATURED_POSTPROCESSING_IDS.map((id) => {
    const def = registry.getDefinition(id);
    if (!def) return null;
    return {
      def,
      availability: evaluateDefinitionAvailability(def, availabilityCtx),
    };
  }).filter((entry): entry is NonNullable<typeof entry> => entry !== null);

  const postprocessingInstances = state.instances.filter(
    (i) => i.moduleId !== "analysis.analytical-study",
  );
  const analyticalStudyInstances = state.instances.filter(
    (i) => i.moduleId === "analysis.analytical-study",
  );

  return (
    <div className="fm-analyze-stage" data-analyze-center-stage="empty">
      {renderOpenNotice()}

      {/* Shared Source Switcher directly above the 3 visible working sections */}
      <section
        aria-label="Shared Data Source selector"
        className="fm-analyze-entry__source-bar"
        data-analyze-entry-source-bar="true"
      >
        <div className="fm-analyze-entry__source-summary">
          <div className="fm-analyze-stage__eyebrow">
            <Database aria-hidden="true" size={14} />
            <span>Data Sources</span>
            <Badge variant="secondary">{state.sources.length}</Badge>
          </div>
          <p className="fm-analyze-entry__source-caption">
            Choose an active Study, saved run, or `.zarr`/`.h5` archive shared across Solver
            Results and Postprocessing. Analytical Studies work with or without a source.
          </p>
        </div>

        <div className="fm-analyze-entry__source-controls">
          {state.sources.length > 0 ? (
            <Select
              value={activeEntrySource?.id ?? ""}
              onValueChange={(id) => {
                setChosenSourceId(id);
                const src = state.sources.find((s) => s.id === id);
                if (src) contextStore.setActiveSource(src);
              }}
            >
              <SelectTrigger
                aria-label="Active Analyze data source"
                className="fm-analyze-entry__source-select"
                data-analyze-entry-source-select="true"
              >
                <SelectValue placeholder="Select data source…" />
              </SelectTrigger>
              <SelectContent>
                {state.sources.map((src) => (
                  <SelectItem key={src.id} value={src.id}>
                    {src.label} · {src.kind}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          ) : (
            <Badge variant="secondary">No simulation or archive loaded</Badge>
          )}
          <Button
            data-analyze-entry-open-archive="true"
            size="sm"
            type="button"
            variant="secondary"
            onClick={() => setArchiveOpenerOpen((v) => !v)}
          >
            <Plus aria-hidden="true" data-icon="inline-start" size={13} />
            <span>Open Archive / File…</span>
          </Button>
        </div>

        {archiveOpenerOpen ? (
          <div className="fm-analyze-entry__archive-row">
            <Input
              aria-label="Archive or trajectory path (.zarr, .zarr.zip, .h5)"
              placeholder="/path/to/run.zarr, archive.zarr.zip, or trajectory.h5"
              value={archivePathInput}
              onChange={(e) => setArchivePathInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  handleOpenArchivePath();
                }
              }}
            />
            <Button
              disabled={!archivePathInput.trim()}
              size="sm"
              type="button"
              variant="secondary"
              onClick={handleOpenArchivePath}
            >
              Open Read-Only
            </Button>
          </div>
        ) : null}
      </section>

      {/* Three visible working sections */}
      <div className="fm-analyze-entry__grid" data-analyze-entry-sections="true">
        {/* 1. Solver Results */}
        <section
          aria-label="Solver Results"
          className="fm-analyze-entry__section-card"
          data-analyze-entry-section="solver-results"
        >
          <div className="fm-analyze-entry__section-head">
            <div className="fm-analyze-stage__eyebrow">
              <Waves aria-hidden="true" size={15} />
              <span>1. Solver Results</span>
            </div>
            <Badge variant="secondary">{state.solverResults.length}</Badge>
          </div>
          <p className="fm-analyze-stage__copy">
            Automatically mirrors configured Study stages (before and after Solve) and
            confirmed solver outputs in opened archives.
          </p>

          {state.solverResults.length > 0 ? (
            <div className="fm-analyze-stage__suggestions">
              {state.solverResults.map((stage) => (
                <div
                  className="fm-analyze-stage__suggestion"
                  data-entry-solver-stage={stage.stageId}
                  data-status={stage.status}
                  key={stage.nodeId}
                >
                  <div>
                    <strong>{stage.label}</strong>
                    <p>
                      {formatSolverStageStatusLabel(stage.status)}
                      {stage.isMultiK ? " · Multi-k Modal Dispersion" : ""}
                      {stage.fieldRetentionPolicy === "spectrum_only"
                        ? " · Spectrum only"
                        : ""}
                    </p>
                  </div>
                  <div className="fm-analyze-stage__actions">
                    {stage.status === "pending" && !stage.isArchiveBacked ? (
                      <Button
                        size="sm"
                        type="button"
                        variant="ghost"
                        onClick={() => navigateToStudyStage(kernel, stage)}
                      >
                        <ExternalLink aria-hidden="true" data-icon="inline-start" size={12} />
                        <span>Study</span>
                      </Button>
                    ) : null}
                    <Button
                      size="sm"
                      type="button"
                      variant="secondary"
                      onClick={() =>
                        workspace.select({
                          kind: "solver-result",
                          sourceId: stage.sourceId,
                          stageId: stage.stageId,
                        })
                      }
                    >
                      <span>Open</span>
                    </Button>
                  </div>
                </div>
              ))}
            </div>
          ) : (
            <div className="fm-analyze-entry__empty-box" data-solver-results-empty="true">
              No Study stages or archive solver outputs found yet. Program stages in Study or
              open a saved archive above.
            </div>
          )}

          {/* Explicit disabled Eigensolve notice when absent (e.g. LLG-only or empty session) */}
          {!hasAnyEigenSolverNode && eigensolveAvailability?.status === "unavailable" ? (
            <div
              className="fm-analyze-entry__disabled-hint"
              data-eigensolve-unavailable="true"
            >
              <Lock aria-hidden="true" size={13} />
              <div>
                <strong>Eigensolve (Unavailable)</strong>
                <p>{eigensolveAvailability.reason}</p>
              </div>
            </div>
          ) : null}
        </section>

        {/* 2. Postprocessing */}
        <section
          aria-label="Postprocessing"
          className="fm-analyze-entry__section-card"
          data-analyze-entry-section="postprocessing"
        >
          <div className="fm-analyze-entry__section-head">
            <div className="fm-analyze-stage__eyebrow">
              <BarChart3 aria-hidden="true" size={15} />
              <span>2. Postprocessing</span>
            </div>
            <Badge variant="secondary">{postprocessingInstances.length}</Badge>
          </div>
          <p className="fm-analyze-stage__copy">
            Add independent transforms (FFT Spectrum, STFT, Space-Time FFT, Comparison) over
            confirmed `.zarr` / `.h5` data with explicit Compute.
          </p>

          <div className="fm-analyze-stage__suggestions">
            {featuredPostprocessing.map(({ def, availability }) => (
              <div
                className="fm-analyze-stage__suggestion"
                data-availability={availability.status}
                data-entry-postprocess-module={def.id}
                key={def.id}
              >
                <div>
                  <strong>{def.title}</strong>
                  <p>
                    {availability.status === "unavailable"
                      ? availability.reason
                      : def.description}
                  </p>
                </div>
                <Button
                  disabled={availability.status !== "available"}
                  disabledReason={
                    availability.status !== "available" ? availability.reason : undefined
                  }
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={() =>
                    createAnalyzeDraftInstance(
                      {
                        moduleId: def.id,
                        source: def.inputContract === "none" ? null : activeEntrySource,
                      },
                      {
                        analyzeWorkspace: workspace,
                        analysisContext: contextStore,
                        moduleRegistry: registry,
                      },
                    )
                  }
                >
                  <Plus aria-hidden="true" data-icon="inline-start" size={13} />
                  <span>Add</span>
                </Button>
              </div>
            ))}
          </div>

          <div className="fm-analyze-stage__actions">
            <Button size="sm" type="button" variant="secondary" onClick={openCatalog}>
              <Plus aria-hidden="true" data-icon="inline-start" size={14} />
              <span>Add Analysis</span>
            </Button>
          </div>
        </section>

        {/* 3. Analytical Studies */}
        <section
          aria-label="Analytical Studies"
          className="fm-analyze-entry__section-card"
          data-analyze-entry-section="analytical-studies"
        >
          <div className="fm-analyze-entry__section-head">
            <div className="fm-analyze-stage__eyebrow">
              <Atom aria-hidden="true" size={15} />
              <span>3. Analytical Studies</span>
            </div>
            <Badge variant="secondary">
              {state.analyticalModels.length + analyticalStudyInstances.length}
            </Badge>
          </div>
          <p className="fm-analyze-stage__copy">
            Run publication-verified theories (Kittel, Kalinikos–Slavin, Damon–Eshbach, SAF
            Bilayer, Gilbert, Thiele) standalone without any simulation, or Link them across
            compatible analyses.
          </p>

          <div className="fm-analyze-stage__actions">
            <Button
              data-entry-add-analytical-study="true"
              size="sm"
              type="button"
              variant="primary"
              onClick={() =>
                analyzeShellState.openAnalyticalLibraryDialog({
                  intent: "create-study",
                  initialSourceTab: "builtin",
                })
              }
            >
              <Plus aria-hidden="true" data-icon="inline-start" size={14} />
              <span>Add Analytical Study</span>
            </Button>
            <Button
              data-entry-open-model-library="true"
              size="sm"
              type="button"
              variant="secondary"
              onClick={() =>
                analyzeShellState.openAnalyticalLibraryDialog({
                  intent: "add-project-model",
                  initialSourceTab: "builtin",
                })
              }
            >
              <BookOpen aria-hidden="true" data-icon="inline-start" size={14} />
              <span>New Analytical Model</span>
            </Button>
          </div>

          {state.analyticalModels.length > 0 ? (
            <div className="fm-analyze-stage__suggestions">
              {state.analyticalModels.slice(0, 4).map((model) => (
                <div className="fm-analyze-stage__suggestion" key={model.modelInstanceId}>
                  <div>
                    <strong>{model.label}</strong>
                    <p>
                      {model.modelId}@{model.modelVersion}
                    </p>
                  </div>
                  <Button
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() =>
                      workspace.select({
                        kind: "analytical-model",
                        modelInstanceId: model.modelInstanceId,
                      })
                    }
                  >
                    <span>Open</span>
                  </Button>
                </div>
              ))}
            </div>
          ) : null}

          <div className="fm-analyze-stage__templates">
            <span className="fm-analyze-stage__templates-label">Starter templates</span>
            <div className="fm-analyze-stage__template-chips">
              {ANALYZE_STARTER_TEMPLATES.map((tpl) => (
                <Button
                  key={tpl.templateId}
                  size="sm"
                  type="button"
                  variant="ghost"
                  onClick={() =>
                    instantiateAnalyzeTemplate(
                      { template: tpl, source: activeEntrySource },
                      {
                        analyzeWorkspace: workspace,
                        analysisContext: contextStore,
                        moduleRegistry: registry,
                      },
                    )
                  }
                >
                  <FolderKanban aria-hidden="true" data-icon="inline-start" size={13} />
                  <span>{tpl.title}</span>
                </Button>
              ))}
            </div>
          </div>
        </section>
      </div>
    </div>
  );
}
