"use client";

import { useSignalSetup } from "./SignalSetupDialog";
import {
  AlertCircle,
  Atom,
  BarChart3,
  CheckCircle2,
  Clock,
  ExternalLink,
  Layers,
  Loader2,
  Lock,
  Plus,
  Waves,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";

import {
  ANALYZE_MODULE_REGISTRY,
  createAnalyzeDraftInstance,
  useAnalyzeWorkspaceSelector,
  type AnalysisContextStore,
  type AnalysisSource,
  type AnalyzeModuleId,
  type AnalyzeModuleRegistry,
  type AnalyzeWorkspaceStore,
  type SolverResultProductDescriptor,
  type SolverResultStageNode,
} from "@/kernel/analysis";
import { useOptionalKernel } from "@/kernel/KernelContext";
import type { SelectionRef } from "@/kernel/selection/selectionTypes";
import type { KernelApi } from "@/kernel/types";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";

import {
  loadAnalyzePluginState,
  type AnalyzePluginLoadState,
} from "../analyzeStudioHostModel";
import { SolverTimeDomainResult, isTimeProduct } from "./SolverTimeDomainResult";
import { buildAnalyzeAvailabilityContext, resolveStageFftDraft } from "./analyzeCatalogModel";
import {
  formatSolverStageDetail,
  formatSolverStageLabel,
  formatSolverStageStatusLabel,
} from "./analyzeTreeModel";

export interface SolverResultStageWorkspaceProps {
  readonly stage: SolverResultStageNode;
  readonly activeProductId: string | null;
  readonly source: AnalysisSource | null;
  readonly workspace: AnalyzeWorkspaceStore;
  readonly contextStore: AnalysisContextStore;
  readonly registry?: AnalyzeModuleRegistry;
  readonly kernel?: KernelApi | null;
  readonly onOpenStageInStudy?: (stage: SolverResultStageNode) => void;
}

function studyStageSelectionKindFor(
  stageKind: string,
): Extract<SelectionRef, { type: "study-stage" }>["kind"] {
  switch (stageKind) {
    case "eigenmodes":
    case "eigen":
    case "modal_eigen":
    case "eigensolve":
      return "study.stage.eigenmodes";
    case "hysteresis":
    case "hysteresis_loop":
      return "study.stage.hysteresis";
    case "frequency_response":
    case "driven_response":
      return "study.stage.frequency_response";
    case "fft_response":
      return "study.stage.fft_response";
    case "relax":
    case "autosave":
    case "table_autosave":
    case "save_state":
    case "set_field":
    case "add_field_drive":
    case "mask_field_drive":
    case "change_device":
    case "antenna_field_solve":
    case "sweep_loop":
      return `study.stage.${stageKind}`;
    case "run":
    case "time_domain":
    case "llg":
      return "study.stage.run";
    default:
      return "study.stage.action";
  }
}

export function navigateToStudyStage(
  kernel: KernelApi | null | undefined,
  stage: SolverResultStageNode,
): void {
  if (!kernel || stage.isArchiveBacked || !stage.stageId || stage.entryIndex < 0) return;
  const kind = studyStageSelectionKindFor(stage.stageKind);
  const nodeId = `model:study:stages:stage:${stage.stageId}`;
  kernel.layout.setActiveViewportMainModule("viewport-3d");
  kernel.layout.setActiveTab("study");
  kernel.layout.setPanelVisible("left", true);
  kernel.layout.setPanelVisible("right", true);
  kernel.bus.emit("explorer:tab-requested", {
    source: "explorer",
    tab: "model",
  });
  kernel.selection.set(
    {
      kind,
      label: stage.label,
      nodeId,
      objectId: null,
      ref: {
        type: "study-stage",
        kind,
        nodeId,
        stageId: stage.stageId,
        stageIndex: stage.entryIndex,
      },
    },
    "analysis-plots",
  );
}

/**
 * Center workspace for automatically projected `Solver Results` nodes (Active Study
 * stages and sessionless archives).
 *
 * - Before Solve (`pending` / `running`): displays truthful status + `"Open stage in Study"`
 *   without fabricating charts or triggering Compute/Solve.
 * - After Solve (`ready` / `partial` / `stale`) or Archive: switches between confirmed
 *   stage products (preserving `Eigensolve` identity for multi-`k` `Modal Dispersion`,
 *   and honoring `spectrum_only` so missing mode fields never block `Eigenfrequencies`).
 * - Clicking any product NEVER triggers automatic `Solve` or `Compute`.
 */
export function SolverResultStageWorkspace({
  stage,
  activeProductId,
  source,
  workspace,
  contextStore,
  registry = ANALYZE_MODULE_REGISTRY,
  kernel: explicitKernel,
  onOpenStageInStudy,
}: SolverResultStageWorkspaceProps) {
  const contextKernel = useOptionalKernel();
  const kernel = explicitKernel ?? contextKernel;

  const { configure, dialog } = useSignalSetup(workspace);
  const activeProduct: SolverResultProductDescriptor | null = useMemo(() => {
    if (activeProductId) {
      const exact = stage.products.find((p) => p.productId === activeProductId);
      if (exact) return exact;
    }
    return (
      stage.products.find((p) => p.status !== "unavailable") ??
      stage.products[0] ??
      null
    );
  }, [activeProductId, stage.products]);

  const isStageExecutableResultReady =
    stage.status === "ready" || stage.status === "partial" || stage.status === "stale";

  const state = useAnalyzeWorkspaceSelector((snapshot) => snapshot, { store: workspace });
  const inspection = state.sourceInspections[stage.sourceId];

  // Time-domain products have their own read-only views. The legacy stage target
  // can be an FFT module and must never own a solver result.
  const embeddedModuleId: AnalyzeModuleId | null = useMemo(() => {
    if (!isStageExecutableResultReady || !activeProduct) return null;
    if (activeProduct.status === "unavailable" || isTimeProduct(activeProduct)) return null;
    if (!source) return null;
    if (stage.stageKind === "eigenmodes" || stage.stageKind === "modal_eigen") {
      // Multi-k modal dispersion stays inside Eigensolve identity.
      return "analysis.eigensolve";
    }
    return stage.targetModuleId;
  }, [activeProduct, isStageExecutableResultReady, source, stage.stageKind, stage.targetModuleId]);

  const currentEmbedKey = `${stage.nodeId}::${activeProduct?.productId ?? ""}`;
  const [embeddedKey, setEmbeddedKey] = useState<string | null>(null);
  const embedPlugin = embeddedKey === currentEmbedKey;
  const cachedPlugin =
    embedPlugin && embeddedModuleId
      ? (registry.getLoadedPlugin(embeddedModuleId) ?? null)
      : null;
  const [asyncPluginLoadState, setAsyncPluginLoadState] =
    useState<AnalyzePluginLoadState | null>(null);

  useEffect(() => {
    if (!embedPlugin || !embeddedModuleId || cachedPlugin) return;
    let cancelled = false;
    void loadAnalyzePluginState(registry, embeddedModuleId).then((res) => {
      if (!cancelled) setAsyncPluginLoadState(res);
    });
    return () => {
      cancelled = true;
    };
  }, [cachedPlugin, embedPlugin, embeddedModuleId, registry]);

  const pluginLoadState: AnalyzePluginLoadState | null = cachedPlugin && embeddedModuleId
    ? {
        status: "ready",
        moduleId: embeddedModuleId,
        plugin: cachedPlugin,
        error: null,
      }
    : asyncPluginLoadState;

  const handleOpenInStudy = useCallback(() => {
    if (onOpenStageInStudy) {
      onOpenStageInStudy(stage);
      return;
    }
    navigateToStudyStage(kernel, stage);
  }, [kernel, onOpenStageInStudy, stage]);

  const handleSelectProduct = useCallback(
    (product: SolverResultProductDescriptor) => {
      workspace.select({
        kind: "solver-result",
        sourceId: stage.sourceId,
        stageId: stage.stageId,
        productId: product.productId,
      });
    },
    [stage.sourceId, stage.stageId, workspace],
  );

  const handleOpenEmbeddedViewer = useCallback(() => {
    if (!source || !embeddedModuleId) return;
    contextStore.applyOpenTarget({
      source,
      moduleId: registry.resolveLegacyPluginId(embeddedModuleId),
      viewSurface: "charts",
      splitMode: "solo",
    });
    setEmbeddedKey(currentEmbedKey);
  }, [contextStore, currentEmbedKey, embeddedModuleId, registry, source]);

  const StatusIcon =
    stage.status === "ready"
      ? CheckCircle2
      : stage.status === "running"
        ? Loader2
        : stage.status === "failed"
          ? AlertCircle
          : Clock;

  const isEigenStage =
    stage.stageKind === "eigenmodes" ||
    stage.stageKind === "eigen" ||
    stage.stageKind === "modal_eigen" ||
    stage.stageKind === "eigensolve";
  const fftDraft = activeProduct && isTimeProduct(activeProduct) &&
    inspection?.status === "ready" && !inspection.isSynthetic && !inspection.trajectoryInspect?.synthetic_fallback
    ? resolveStageFftDraft(
        stage,
        buildAnalyzeAvailabilityContext(state, source, registry, source?.kind === "active-study"),
        registry,
      )
    : null;

  return (
    <div
      className="fm-analyze-stage"
      data-analyze-center-stage="solver-result"
      data-solver-archive={stage.isArchiveBacked ? "true" : "false"}
      data-solver-multi-k={stage.isMultiK ? "true" : "false"}
      data-solver-product-id={activeProduct?.productId ?? ""}
      data-solver-stage-id={stage.stageId}
      data-solver-stage-status={stage.status}
    >
      {dialog}
      <div className="fm-analyze-stage__card fm-analyze-stage__card--wide">
        <div className="fm-analyze-stage__eyebrow">
          {isEigenStage ? (
            <Atom aria-hidden="true" size={15} />
          ) : (
            <Waves aria-hidden="true" size={15} />
          )}
          <span>{stage.isArchiveBacked ? "Archive Solver Result" : "Solver Results"}</span>
          <Badge variant={stage.status === "ready" ? "default" : "secondary"}>
            <StatusIcon
              aria-hidden="true"
              className={stage.status === "running" ? "animate-spin" : undefined}
              size={12}
            />
            <span className="ml-1">{formatSolverStageStatusLabel(stage.status)}</span>
          </Badge>
          {stage.isMultiK ? <Badge variant="secondary">Multi-k Modal Dispersion</Badge> : null}
          {stage.fieldRetentionPolicy === "spectrum_only" ? (
            <Badge variant="secondary">Spectrum-Only Retention</Badge>
          ) : null}
        </div>

        <div className="fm-analyze-stage__header-row">
          <div>
            <h2 className="fm-analyze-stage__heading">{formatSolverStageLabel(stage)}</h2>
            <p className="fm-analyze-stage__copy">
              {!stage.isArchiveBacked ? `${formatSolverStageDetail(stage)} · ` : ""}
              Stage ID <code>{stage.stageId}</code>
              {source ? ` · Source: ${source.label}` : ""}
              {stage.artifactId ? ` · Artifact: ${stage.artifactId}` : ""}
            </p>
          </div>
          <div className="fm-analyze-stage__actions">
            {!stage.isArchiveBacked ? (
              <Button
                data-solver-open-in-study="true"
                size="sm"
                type="button"
                variant={stage.status === "pending" ? "primary" : "secondary"}
                onClick={handleOpenInStudy}
              >
                <ExternalLink aria-hidden="true" data-icon="inline-start" size={14} />
                <span>Open stage in Study</span>
              </Button>
            ) : null}
            {fftDraft ? (
              <Button
                data-solver-add-fft="true"
                size="sm"
                type="button"
                variant="secondary"
                onClick={() => configure(fftDraft, input => createAnalyzeDraftInstance(input, {
                  analyzeWorkspace: workspace,
                  analysisContext: contextStore,
                  moduleRegistry: registry,
                }))}
              >
                <Plus aria-hidden="true" data-icon="inline-start" size={14} />
                <span>Add FFT Spectrum</span>
              </Button>
            ) : null}
          </div>
        </div>

        {/* Product switcher strip */}
        {stage.products.length > 0 ? (
          <div
            aria-label="Solver stage products"
            className="fm-analyze-stage__product-tabs"
            role="tablist"
          >
            {stage.products.map((product) => {
              const selected = activeProduct?.productId === product.productId;
              const unavailable = product.status === "unavailable";
              return (
                <Button
                  aria-selected={selected}
                  data-solver-product-tab={product.productId}
                  data-solver-product-status={product.status}
                  key={product.productId}
                  role="tab"
                  size="sm"
                  type="button"
                  variant={selected ? "secondary" : "ghost"}
                  onClick={() => handleSelectProduct(product)}
                >
                  {unavailable ? (
                    <Lock aria-hidden="true" data-icon="inline-start" size={12} />
                  ) : (
                    <Layers aria-hidden="true" data-icon="inline-start" size={12} />
                  )}
                  <span>{product.label}</span>
                </Button>
              );
            })}
          </div>
        ) : null}

        {/* Product body */}
        {!isStageExecutableResultReady ? (
          <div className="fm-analyze-stage__status-box" data-solver-awaiting="true">
            <StatusIcon
              aria-hidden="true"
              className={stage.status === "running" ? "animate-spin" : undefined}
              size={18}
            />
            <div>
              <strong>
                {stage.status === "running"
                  ? "Solver stage is executing"
                  : stage.status === "failed"
                    ? "Solver stage failed"
                    : stage.status === "unavailable"
                      ? "Stage unavailable"
                      : "Awaiting Solve in Study"}
              </strong>
              <p>
                {stage.statusReason ??
                  "This stage is programmed in Study and will publish results here automatically once Solve completes. Opening Analyze never launches Solve automatically."}
              </p>
            </div>
          </div>
        ) : activeProduct?.status === "unavailable" ? (
          <div
            className="fm-analyze-stage__status-box fm-analyze-stage__status-box--warning"
            data-solver-product-blocked={activeProduct.productId}
            role="status"
          >
            <Lock aria-hidden="true" size={18} />
            <div>
              <strong>{activeProduct.label} is unavailable for this stage</strong>
              <p>
                {activeProduct.unavailableReason ??
                  "Required field artifacts were not retained by this stage."}
              </p>
              {isEigenStage ? (
                <div className="mt-2">
                  <Button
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => {
                      const freqProd = stage.products.find(
                        (p) => p.productId === "eigenfrequencies",
                      );
                      if (freqProd) handleSelectProduct(freqProd);
                    }}
                  >
                    <BarChart3 aria-hidden="true" data-icon="inline-start" size={13} />
                    <span>View Eigenfrequencies</span>
                  </Button>
                </div>
              ) : null}
            </div>
          </div>
        ) : activeProduct && isTimeProduct(activeProduct) ? (
          <SolverTimeDomainResult
            key={JSON.stringify([
              stage.nodeId, stage.artifactId, stage.studyStageResult?.artifact_sha256, activeProduct.productId,
              inspection?.inspectedRevision, inspection?.trajectoryPath, inspection?.trajectoryInspect?.selected_array,
            ])}
            inspection={inspection}
            product={activeProduct}
            source={source}
            stage={stage}
          />
        ) : embedPlugin &&
          pluginLoadState?.status === "ready" &&
          pluginLoadState.moduleId === embeddedModuleId ? (
          <div
            className="fm-analyze-stage__embedded-viewer"
            data-solver-embedded-module={embeddedModuleId}
          >
            <pluginLoadState.plugin.CenterWorkspace
              moduleId={embeddedModuleId}
              splitMode="solo"
              viewSurface="charts"
            />
          </div>
        ) : (
          <div
            className="fm-analyze-stage__ready-panel"
            data-solver-product-ready={activeProduct?.productId ?? "primary"}
          >
            <div className="fm-analyze-stage__ready-summary">
              <strong>
                {activeProduct?.label ?? stage.label} —{" "}
                {stage.status === "stale" ? "Stale (Study modified)" : "Ready"}
              </strong>
              <p>
                {activeProduct?.kind === "modal_dispersion"
                  ? "Multi-k Eigensolve modal dispersion f_n(k) preserved under Eigensolve identity (read-only view of solved eigenbranches — zero re-solve)."
                  : activeProduct?.kind === "eigenfrequencies"
                    ? "Solved eigenfrequencies and mode table are ready for inspection without re-running Eigensolve."
                    : "Confirmed solver output is ready for read-only inspection (0 automatic Solve/Compute calls)."}
              </p>
              {stage.status === "stale" && stage.statusReason ? (
                <p className="text-xs text-fm-warning">{stage.statusReason}</p>
              ) : null}
            </div>
            {embeddedModuleId && source ? (
              <div className="fm-analyze-stage__actions">
                <Button
                  data-solver-open-viewer="true"
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={handleOpenEmbeddedViewer}
                >
                  <BarChart3 aria-hidden="true" data-icon="inline-start" size={14} />
                  <span>Open interactive {activeProduct?.label ?? "result"} viewer</span>
                </Button>
              </div>
            ) : null}
          </div>
        )}
      </div>
    </div>
  );
}
