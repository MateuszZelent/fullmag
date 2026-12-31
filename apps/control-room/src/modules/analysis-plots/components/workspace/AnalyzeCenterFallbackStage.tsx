"use client";

import { useSignalSetup } from "./SignalSetupDialog";
import {
  AlertTriangle,
  Atom,
  BarChart3,
  BookOpen,
  Database,
  ExternalLink,
  Folder,
  FolderKanban,
  FolderOpen,
  Lock,
  Play,
  Plus,
  Sparkles,
  Waves,
} from "lucide-react";
import { useState } from "react";

import {
  ANALYZE_MODULE_REGISTRY,
  ANALYZE_STARTER_TEMPLATES,
  createAnalyzeDraftInstance,
  evaluateDefinitionAvailability,
  instantiateAnalyzeTemplate,
  openAnalyzeSource,
  useAnalysisContextSelector,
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
import { useWorkspaceSessionMode } from "@/kernel/layout/WorkspaceContentScope";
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

import { buildAnalyzeAvailabilityContext } from "./analyzeCatalogModel";
import {
  formatInstanceStatusLabel,
  formatSolverStageDetail,
  formatSolverStageLabel,
  formatSolverStageStatusLabel,
  resolveAnalyzeSource,
  solverStagesForSource,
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
  const sessionMode = useWorkspaceSessionMode();
  const contextSourceId = useAnalysisContextSelector((s) => s.activeSource?.id ?? null, {
    store: contextStore,
  });
  const activeEntrySource = selectedSource ?? resolveAnalyzeSource(state, contextSourceId);
  const { configure, dialog } = useSignalSetup(workspace);
  const [archiveOpenerOpen, setArchiveOpenerOpen] = useState(false);
  const [archivePathInput, setArchivePathInput] = useState("");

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
      { source: nextSource },
      {
        api: kernel?.api,
        analysisContext: contextStore,
        analyzeWorkspace: workspace,
        derivedRegistry: kernel?.derivedDatasets,
        layout: kernel?.layout,
      },
    );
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

  // 2. Selected Folder overview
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

  // 3. Selected Analytical Model overview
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

  // 4. The same three choices stay available when a source is selected.
  const entryInspection = activeEntrySource
    ? state.sourceInspections[activeEntrySource.id]
    : undefined;
  const entryDiscretization =
    activeEntrySource &&
    (activeEntrySource.kind === "active-study" || activeEntrySource.kind === "saved-run")
      ? activeEntrySource.discretization
      : undefined;

  const availabilityCtx = buildAnalyzeAvailabilityContext(
    state,
    activeEntrySource,
    registry,
    sessionMode === "live-session",
  );
  const solverStages = solverStagesForSource(state.solverResults, activeEntrySource?.id);
  const eigensolveDef = registry.getDefinition("analysis.eigensolve");
  const eigensolveAvailability =
    eigensolveDef && !solverStages.some((stage) => stage.targetModuleId === eigensolveDef.id)
      ? evaluateDefinitionAvailability(eigensolveDef, availabilityCtx)
      : null;

  const featuredPostprocessing = FEATURED_POSTPROCESSING_IDS.map((id) => {
    const def = registry.getDefinition(id);
    if (!def) return null;
    return {
      def,
      availability: evaluateDefinitionAvailability(def, availabilityCtx),
    };
  }).filter((entry): entry is NonNullable<typeof entry> => entry !== null);

  return (
    <div
      className="fm-analyze-stage fm-analyze-entry"
      data-analyze-center-stage={selectedSource ? "source-overview" : "empty"}
    >
      {dialog}
      {renderOpenNotice()}
      <section
        aria-label="Shared Data Source selector"
        className="fm-analyze-entry__source-bar"
        data-analyze-entry-source-bar="true"
      >
        <div className="fm-analyze-entry__source-controls">
          <div className="fm-analyze-entry__source-label">
            <Database aria-hidden="true" size={14} />
            <span>Data source</span>
          </div>
          {state.sources.length > 0 ? (
            <Select
              value={activeEntrySource?.id ?? ""}
              onValueChange={(id) => {
                const src = state.sources.find((s) => s.id === id);
                if (!src) return;
                workspace.select({ kind: "source", sourceId: src.id });
                contextStore.setActiveSource(src);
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
                    {src.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          ) : (
            <span className="fm-analyze-entry__no-source">No study or file selected</span>
          )}
          {entryDiscretization ? (
            <Badge variant="secondary">{entryDiscretization.toUpperCase()}</Badge>
          ) : null}
          <Button
            aria-expanded={archiveOpenerOpen}
            data-analyze-entry-open-archive="true"
            size="sm"
            type="button"
            variant="secondary"
            onClick={() => setArchiveOpenerOpen((v) => !v)}
          >
            <FolderOpen aria-hidden="true" data-icon="inline-start" size={14} />
            <span>Open file…</span>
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
              disabledReason="Enter a file path."
              size="sm"
              type="button"
              variant="secondary"
              onClick={handleOpenArchivePath}
            >
              Open read-only
            </Button>
          </div>
        ) : null}
        {entryInspection?.status === "inspecting" ? (
          <p role="status">Checking available results…</p>
        ) : entryInspection?.status === "error" ? (
          <p role="alert">{entryInspection.errorMessage || "Unable to read this source."}</p>
        ) : null}
      </section>

      <div className="fm-analyze-entry__grid" data-analyze-entry-sections="true">
        <section
          aria-label="Solver Results"
          className="fm-analyze-entry__section-card"
          data-analyze-entry-section="solver-results"
        >
          <h2 className="fm-analyze-entry__section-head">
            <Waves aria-hidden="true" size={16} />
            Solver Results
          </h2>
          <p>Study stages and saved results appear automatically.</p>
          {solverStages.length ? (
            solverStages.map((stage) => {
              const label = formatSolverStageLabel(stage);
              const detail = formatSolverStageDetail(stage);
              const description = [detail, formatSolverStageStatusLabel(stage.status)]
                .filter(Boolean).join(" · ");
              return (
                <div
                  className="fm-analyze-entry__solver"
                  data-entry-solver-stage={stage.stageId}
                  data-status={stage.status}
                  key={stage.nodeId}
                >
                  <Button
                    aria-label={`Open ${label} · ${description}`}
                    className="fm-analyze-entry__solver-open"
                    size="sm"
                    title={stage.statusReason || label}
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
                    <span>{label}</span>
                    <span className="fm-analyze-entry__solver-status">
                      {description}
                      {stage.fieldRetentionPolicy === "spectrum_only" ? " · Spectrum only" : ""}
                    </span>
                  </Button>
                  {stage.status === "pending" && !stage.isArchiveBacked ? (
                    <Button
                      aria-label={`Open ${label} in Study`}
                      size="sm"
                      title="Open stage in Study"
                      type="button"
                      variant="ghost"
                      onClick={() => navigateToStudyStage(kernel, stage)}
                    >
                      <ExternalLink aria-hidden="true" data-icon="inline-start" size={12} />
                      <span>Study</span>
                    </Button>
                  ) : null}
                </div>
              );
            })
          ) : (
            <div className="fm-analyze-entry__empty-box" data-solver-results-empty="true">
              {activeEntrySource
                ? "No solver stages in this source."
                : "Configure a stage in Study or open a results file."}
            </div>
          )}

          {eigensolveAvailability?.status === "unavailable" ? (
            <div
              className="fm-analyze-entry__disabled-hint"
              data-eigensolve-unavailable="true"
            >
              <Lock aria-hidden="true" size={13} />
              <span>{eigensolveAvailability.reason}</span>
            </div>
          ) : null}
        </section>

        <section
          aria-label="Postprocessing"
          className="fm-analyze-entry__section-card"
          data-analyze-entry-section="postprocessing"
        >
          <h2 className="fm-analyze-entry__section-head">
            <BarChart3 aria-hidden="true" size={16} />
            Postprocessing
          </h2>
          <p>Add an analysis of Zarr or HDF5 data, then choose Compute.</p>
          <Button size="sm" type="button" variant="primary" onClick={openCatalog}>
            <Plus aria-hidden="true" data-icon="inline-start" size={14} />
            <span>Add Analysis</span>
          </Button>
          {featuredPostprocessing.map(({ def, availability }) => {
            const Icon = def.icon;
            return (
              <div
                className="fm-analyze-entry__shortcut"
                data-availability={availability.status}
                data-entry-postprocess-module={def.id}
                key={def.id}
              >
                <Button
                  disabled={availability.status !== "available"}
                  disabledReason={availability.reason}
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={() =>
                    configure(
                      {
                        moduleId: def.id,
                        source: def.inputContract === "none" ? null : activeEntrySource,
                      },
                      input => createAnalyzeDraftInstance(input, {
                        analyzeWorkspace: workspace,
                        analysisContext: contextStore,
                        moduleRegistry: registry,
                        layout: kernel?.layout,
                      }),
                    )
                  }
                >
                  <Icon aria-hidden="true" data-icon="inline-start" size={14} />
                  <span>
                    {def.title}
                    {def.id === "analysis.fft-spectrum" ? " · FMR peaks" : ""}
                    {def.id === "analysis.space-time-fft" ? " · Dispersion" : ""}
                  </span>
                </Button>
              </div>
            );
          })}
        </section>

        <section
          aria-label="Analytical Studies"
          className="fm-analyze-entry__section-card"
          data-analyze-entry-section="analytical-studies"
        >
          <h2 className="fm-analyze-entry__section-head">
            <Atom aria-hidden="true" size={16} />
            Analytical Studies
          </h2>
          <p>Explore a model on its own or compare it with a simulation.</p>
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
            data-entry-browse-model-library="true"
            size="sm"
            type="button"
            variant="secondary"
            onClick={() =>
              analyzeShellState.openAnalyticalLibraryDialog({
                intent: "browse",
                initialSourceTab: "builtin",
              })
            }
          >
            <BookOpen aria-hidden="true" data-icon="inline-start" size={14} />
            <span>Model Library</span>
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
            <Plus aria-hidden="true" data-icon="inline-start" size={14} />
            <span>New Analytical Model</span>
          </Button>
          {state.analyticalModels.slice(0, 4).map((model) => (
            <Button
              key={model.modelInstanceId}
              size="sm"
              type="button"
              variant="ghost"
              onClick={() =>
                workspace.select({
                  kind: "analytical-model",
                  modelInstanceId: model.modelInstanceId,
                })
              }
            >
              <Atom aria-hidden="true" data-icon="inline-start" size={14} />
              <span>{model.label}</span>
            </Button>
          ))}
        </section>
      </div>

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
    </div>
  );
}
