"use client";

import {
  AlertTriangle,
  BookOpen,
  Database,
  Folder,
  FolderKanban,
  Play,
  Plus,
  Sparkles,
} from "lucide-react";

import {
  ANALYZE_MODULE_REGISTRY,
  ANALYZE_STARTER_TEMPLATES,
  createAnalyzeDraftInstance,
  evaluateDefinitionAvailability,
  instantiateAnalyzeTemplate,
  type AnalysisContextStore,
  type AnalysisFolderNode,
  type AnalysisInstance,
  type AnalysisSource,
  type AnalyticalModelInstance,
  type AnalyzeModuleRegistry,
  type AnalyzeWorkspaceRuntimeState,
  type AnalyzeWorkspaceStore,
} from "@/kernel/analysis";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";

import { formatInstanceStatusLabel } from "./analyzeTreeModel";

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

/**
 * Center workspace surface for non-result states in Modular Analyze Studio (Spec 36 §2):
 * - Empty state (`none`): actions to add analysis, create an analytical model without simulation,
 *   or start from a template — ZERO auto-compute.
 * - Selected `Data Source`: metadata preview + matching catalog analyses ready to instantiate.
 * - Selected `Folder`: child analyses & models summary.
 * - Selected `Analytical Model`: standalone model overview (until Stage 1E mounts the 7-tab card).
 * - Selected `Draft` / `requiresCompute` view: explicit Compute CTA explaining what is missing.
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
  const openCatalog = () => {
    analyzeShellState.setLeftDrawerView("analyze-catalog");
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

  // 5. Empty landing (no node selected)
  return (
    <div className="fm-analyze-stage" data-analyze-center-stage="empty">
      {renderOpenNotice()}
      <div className="fm-analyze-stage__card">
        <div className="fm-analyze-stage__eyebrow">
          <Sparkles aria-hidden="true" size={15} />
          <span>Analyze Studio</span>
        </div>
        <h2 className="fm-analyze-stage__heading">Build your analysis tree</h2>
        <p className="fm-analyze-stage__copy">
          Add independent analyses from the catalog, work with analytical models without a
          simulation session, or start from a reusable study template.
        </p>

        <div className="fm-analyze-stage__actions">
          <Button size="sm" type="button" variant="secondary" onClick={openCatalog}>
            <Plus aria-hidden="true" data-icon="inline-start" size={14} />
            <span>Add Analysis</span>
          </Button>
          <Button
            size="sm"
            type="button"
            variant="ghost"
            onClick={() => {
              workspace.createAnalyticalModelInstance({
                modelId: "fmr.kittel",
                label: "Kittel · Free Layer",
                formulationId: "uniform_saturated",
                enabledEffects: ["demagnetization_shape"],
                select: true,
              });
              analyzeShellState.setRightAnalyzeToolActive(true);
            }}
          >
            <BookOpen aria-hidden="true" data-icon="inline-start" size={14} />
            <span>New Analytical Model</span>
          </Button>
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
                    { template: tpl, source: state.sources[0] ?? null },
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
    </div>
  );
}
