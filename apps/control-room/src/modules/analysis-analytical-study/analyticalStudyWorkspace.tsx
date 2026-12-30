"use client";

import type { EChartsOption } from "echarts";
import {
  AlertTriangle,
  BookOpen,
  CheckCircle2,
  Play,
  Save,
  Sliders,
  Sparkles,
} from "lucide-react";
import { useMemo, useState, type JSX } from "react";

import type {
  AnalyticalExecutionMode,
  AnalyticalModelInstance,
  AnalyticalQuantityKind,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import { AnalyticalSurface3DCanvas } from "@/shared/analysis";
import {
  minMaxFinite,
  ScientificEChart,
  type ResolvedChartThemePalette,
} from "@/shared/charts/ScientificEChart";
import {
  applyPresetToAnalyticalStudyDraft,
  assessSavedAnalyticalModelRecord,
  buildDefaultSamplingForQuantity,
  buildDraftFromWorkspaceModel,
  buildEvaluateRequest,
  buildFitRequest,
  buildValidateRequest,
  createDefaultAnalyticalStudyDraft,
  deserializeProjectAnalyticalModel,
  formatApplicabilityStatusLabel,
  formatRecordCompatibilityStatusLabel,
  formatValidationStatusLabel,
  groupParametersByGroup,
  inferQuantityForSavedModel,
  parseTabularDataForFit,
  resolveVisibleParameters,
  serializeProjectAnalyticalModel,
  unitsForSiUnit,
  validateManifestComposition,
  validateManifestParameters,
  type AnalyticalFitWeightingMode,
  type AnalyticalModelManifestDto,
  type AnalyticalStudyDraft,
  type EvaluateRequestDto,
  type EvaluateResultDto,
  type FitRequestDto,
  type FitResultDto,
  type ProjectAnalyticalModelSnapshot,
  type SimulationContextMetadataDto,
  type ValidateRequestDto,
  type ValidateResultDto,
} from "@/shared/domain/analysis/analyticalStudyModel";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";
import { Textarea } from "@/shared/ui/Textarea";
import { cn } from "@/shared/utils/className";

import { AnalyticalModelCard } from "./components/AnalyticalModelCard";

export interface AnalyticalStudyExecutionClient {
  readonly evaluate: (
    modelId: string,
    request: EvaluateRequestDto,
    signal?: AbortSignal,
  ) => Promise<EvaluateResultDto>;
  readonly fit: (
    modelId: string,
    request: FitRequestDto,
    signal?: AbortSignal,
  ) => Promise<FitResultDto>;
  readonly validate: (
    modelId: string,
    request: ValidateRequestDto,
    signal?: AbortSignal,
  ) => Promise<ValidateResultDto>;
}

export interface AnalyticalStudyWorkspaceProps {
  /** Available library manifests (may be empty if opening a self-contained saved project snapshot). */
  readonly manifests?: readonly AnalyticalModelManifestDto[];
  /** Optional bound workspace `AnalyticalModelInstance` for live 2-way DAG & Stale sync. */
  readonly boundModelInstance?: AnalyticalModelInstance | null;
  /** Optional cached evaluate result already persisted in `DerivedDatasetRegistry` for `boundModelInstance`. */
  readonly boundEvaluateResult?: EvaluateResultDto | null;
  /** Self-contained project model copy reopened without requiring `My Models` access. */
  readonly savedProjectSnapshot?: ProjectAnalyticalModelSnapshot | null;
  /** Optional execution client (defaults to kernel `useAnalyticalModelExecution` when hosted). */
  readonly executionClient?: AnalyticalStudyExecutionClient | null;
  /** Optional simulation context metadata for applicability evaluation. */
  readonly simulationContext?: SimulationContextMetadataDto | null;
  /** Propagates draft edits directly into `AnalyzeWorkspaceStore` (marking `Link`ed consumers stale). */
  readonly onBoundDraftChange?: (nextDraft: AnalyticalStudyDraft) => void;
  /** Lifecycle callbacks notifying `AnalyzeWorkspaceStore` + `DerivedDatasetRegistry` on Evaluate. */
  readonly onBoundEvaluateBegin?: (attemptId: string) => void;
  readonly onBoundEvaluateComplete?: (
    attemptId: string,
    result: EvaluateResultDto,
    draft: AnalyticalStudyDraft,
  ) => void;
  readonly onBoundEvaluateFail?: (attemptId: string, error: string) => void;
  /** Callback when user explicitly saves the model copy into the project. */
  readonly onSaveToProject?: (snapshot: ProjectAnalyticalModelSnapshot) => void;
  readonly className?: string;
}

/**
 * Stage 1E `Analytical Study` Center Workspace.
 *
 * - Works in an empty workspace without any simulation session or run.
 * - Renders 7-tab manifest-driven Model Card (`Overview`, `Parameters`, `Equations`,
 *   `Assumptions`, `Publications`, `Validation`, `Python`).
 * - Supports `Evaluate`, `Fit` (never overwrites model without explicit Apply), and `Validate`.
 * - Renders 1D curves (`f(H)`, `f(k)`), 2D heatmaps (`f(kx,ky)`), and Z-sorted Canvas2D 3D surfaces
 *   (0 WebGL!) purely from `EvaluateResultDto.payload.kind` — ZERO publication-name branches!
 */
export function AnalyticalStudyWorkspace({
  manifests = [],
  boundModelInstance = null,
  boundEvaluateResult = null,
  savedProjectSnapshot = null,
  executionClient = null,
  simulationContext = null,
  onBoundDraftChange,
  onBoundEvaluateBegin,
  onBoundEvaluateComplete,
  onBoundEvaluateFail,
  onSaveToProject,
  className,
}: AnalyticalStudyWorkspaceProps): JSX.Element {
  const restored = useMemo(
    () =>
      savedProjectSnapshot
        ? deserializeProjectAnalyticalModel(savedProjectSnapshot)
        : null,
    [savedProjectSnapshot],
  );

  // Combine library manifests with any self-contained saved project manifest snapshot
  const availableManifests = useMemo(() => {
    const map = new Map<string, AnalyticalModelManifestDto>();
    for (const m of manifests) map.set(m.model_id, m);
    if (restored && !map.has(restored.manifestSnapshot.model_id)) {
      map.set(restored.manifestSnapshot.model_id, restored.manifestSnapshot);
    }
    return Array.from(map.values());
  }, [manifests, restored]);

  const [selectedModelId, setSelectedModelId] = useState<string>(
    () =>
      boundModelInstance?.modelId ??
      restored?.draft.modelId ??
      availableManifests[0]?.model_id ??
      "",
  );

  const effectiveSelectedModelId = boundModelInstance?.modelId ?? selectedModelId;
  const hasExplicitSavedTarget = Boolean(boundModelInstance || restored);

  // Fail-closed restoration invariant: when bound to a saved workspace model or
  // reopened project snapshot, NEVER fall back to `availableManifests[0]`.
  const activeManifest = useMemo(() => {
    const exact =
      availableManifests.find((m) => m.model_id === effectiveSelectedModelId) ?? null;
    if (exact) return exact;
    return hasExplicitSavedTarget ? null : (availableManifests[0] ?? null);
  }, [availableManifests, effectiveSelectedModelId, hasExplicitSavedTarget]);

  const recordCompatibility = useMemo(() => {
    if (boundModelInstance) {
      if (boundModelInstance.recordCompatibility?.status === "blocked_read_only") {
        return boundModelInstance.recordCompatibility;
      }
      if (manifests.length > 0 || boundModelInstance.contractVersion) {
        return assessSavedAnalyticalModelRecord(
          {
            modelId: boundModelInstance.modelId,
            modelVersion: boundModelInstance.modelVersion,
            contractVersion: boundModelInstance.contractVersion ?? null,
            formulationId: boundModelInstance.formulationId,
            enabledEffects: boundModelInstance.enabledEffects,
            parametersSi: boundModelInstance.draftParams,
            quantity: inferQuantityForSavedModel(boundModelInstance),
          },
          manifests,
        );
      }
      return boundModelInstance.recordCompatibility ?? null;
    }
    if (restored) {
      if (restored.recordCompatibility?.status === "blocked_read_only") {
        return restored.recordCompatibility;
      }
      if (manifests.length > 0 || restored.contractVersion) {
        return assessSavedAnalyticalModelRecord(
          {
            modelId: restored.draft.modelId,
            modelVersion: restored.draft.modelVersion,
            contractVersion:
              restored.contractVersion ?? restored.manifestSnapshot.contract_version ?? null,
            formulationId: restored.draft.formulationId,
            enabledEffects: restored.draft.enabledEffects,
            parametersSi: restored.draft.parametersSi,
            quantity: restored.draft.quantity,
          },
          manifests.length > 0 ? manifests : [restored.manifestSnapshot],
        );
      }
      return restored.recordCompatibility ?? null;
    }
    return null;
  }, [boundModelInstance, manifests, restored]);

  const isRecordBlockedReadOnly =
    recordCompatibility?.status === "blocked_read_only" ||
    (hasExplicitSavedTarget && !activeManifest);

  const [draft, setDraft] = useState<AnalyticalStudyDraft | null>(() => {
    if (boundModelInstance && activeManifest) {
      return buildDraftFromWorkspaceModel(activeManifest, boundModelInstance);
    }
    if (restored) return restored.draft;
    return activeManifest ? createDefaultAnalyticalStudyDraft(activeManifest) : null;
  });

  const [mode, setMode] = useState<AnalyticalExecutionMode>("evaluate");
  const [surfaceViewMode, setSurfaceViewMode] = useState<"2d-map" | "3d-surface">("2d-map");
  const [running, setRunning] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [localEvalResult, setLocalEvalResult] = useState<EvaluateResultDto | null>(
    () => restored?.committedResult ?? null,
  );
  const evalResult = boundEvaluateResult ?? localEvalResult;
  const [fitResult, setFitResult] = useState<FitResultDto | null>(null);
  const [validateResult, setValidateResult] = useState<ValidateResultDto | null>(null);
  const [savedBanner, setSavedBanner] = useState<string | null>(null);

  // Fit & Validate tabular data inputs
  const [rawTableText, setRawTableText] = useState<string>(
    "x,y\n0.05,2.8e9\n0.10,4.9e9\n0.20,8.7e9",
  );
  const [tableFormat, setTableFormat] = useState<"csv" | "json">("csv");
  const [xColumn, setXColumn] = useState<string>("x");
  const [yColumn, setYColumn] = useState<string>("y");
  const [xUnitKey, setXUnitKey] = useState<string>("T");
  const [yUnitKey, setYUnitKey] = useState<string>("Hz");
  const [fitWeighting, setFitWeighting] = useState<AnalyticalFitWeightingMode>("uniform");
  const [validateRelTol, setValidateRelTol] = useState<number>(0.05);

  const effectiveDraft = useMemo(() => {
    if (boundModelInstance && activeManifest) {
      return buildDraftFromWorkspaceModel(activeManifest, boundModelInstance);
    }
    if (draft && activeManifest && draft.modelId === activeManifest.model_id) {
      return draft;
    }
    return activeManifest ? createDefaultAnalyticalStudyDraft(activeManifest) : null;
  }, [activeManifest, boundModelInstance, draft]);

  const updateDraft = (next: AnalyticalStudyDraft): void => {
    setDraft(next);
    onBoundDraftChange?.(next);
  };

  const activeQuantityDescriptor = useMemo(
    () =>
      activeManifest?.outputs.find((o) => o.kind === effectiveDraft?.quantity) ??
      activeManifest?.outputs[0] ??
      null,
    [activeManifest, effectiveDraft?.quantity],
  );

  const compositionCheck = useMemo(() => {
    if (!activeManifest || !effectiveDraft) {
      return { valid: false, errors: ["No analytical model manifest selected."] };
    }
    return validateManifestComposition(
      activeManifest,
      effectiveDraft.formulationId,
      effectiveDraft.enabledEffects,
    );
  }, [activeManifest, effectiveDraft]);

  const paramErrors = useMemo(() => {
    if (!activeManifest || !effectiveDraft) return [];
    return validateManifestParameters(
      activeManifest,
      effectiveDraft.parametersSi,
      effectiveDraft.enabledEffects,
    );
  }, [activeManifest, effectiveDraft]);

  const visibleParams = useMemo(
    () =>
      activeManifest && effectiveDraft
        ? resolveVisibleParameters(activeManifest, effectiveDraft.enabledEffects)
        : [],
    [activeManifest, effectiveDraft],
  );

  const groupedParams = useMemo(
    () => groupParametersByGroup(visibleParams),
    [visibleParams],
  );

  const parsedTable = useMemo(
    () => parseTabularDataForFit(rawTableText, tableFormat),
    [rawTableText, tableFormat],
  );

  const xUnitOptions = useMemo(
    () => unitsForSiUnit(activeQuantityDescriptor?.x_unit_si),
    [activeQuantityDescriptor?.x_unit_si],
  );
  const yUnitOptions = useMemo(
    () => unitsForSiUnit(activeQuantityDescriptor?.y_unit_si),
    [activeQuantityDescriptor?.y_unit_si],
  );

  const effectiveXColumn = parsedTable.columns.some((c) => c.name === xColumn)
    ? xColumn
    : (parsedTable.columns[0]?.name ?? "");
  const effectiveYColumn = parsedTable.columns.some((c) => c.name === yColumn)
    ? yColumn
    : (parsedTable.columns[1]?.name ?? "");
  const effectiveXUnitKey = xUnitOptions.some((u) => u.key === xUnitKey)
    ? xUnitKey
    : (xUnitOptions[0]?.key ?? "1");
  const effectiveYUnitKey = yUnitOptions.some((u) => u.key === yUnitKey)
    ? yUnitKey
    : (yUnitOptions[0]?.key ?? "1");

  const selectModel = (modelId: string): void => {
    const nextManifest = availableManifests.find((m) => m.model_id === modelId);
    if (!nextManifest) return;
    setSelectedModelId(modelId);
    const nextDraft = createDefaultAnalyticalStudyDraft(nextManifest);
    updateDraft(nextDraft);
    setLocalEvalResult(null);
    setFitResult(null);
    setValidateResult(null);
    setErrorMsg(null);
  };

  const handleEvaluate = async (): Promise<void> => {
    if (isRecordBlockedReadOnly) {
      setErrorMsg(
        recordCompatibility?.reason ??
          "Saved analytical model record is read-only and blocked from recomputation.",
      );
      return;
    }
    if (!activeManifest || !effectiveDraft || !executionClient) return;
    if (!compositionCheck.valid || paramErrors.length > 0) {
      setErrorMsg(compositionCheck.errors[0] ?? paramErrors[0]?.message ?? "Invalid model state.");
      return;
    }
    const attemptId = `amodel-eval:${activeManifest.model_id}:${Date.now()}`;
    setRunning(true);
    setErrorMsg(null);
    onBoundEvaluateBegin?.(attemptId);
    try {
      const req = buildEvaluateRequest(effectiveDraft, simulationContext);
      const res = await executionClient.evaluate(activeManifest.model_id, req);
      setLocalEvalResult(res);
      onBoundEvaluateComplete?.(attemptId, res, effectiveDraft);
    } catch (error) {
      const msg = error instanceof Error ? error.message : String(error);
      setErrorMsg(msg);
      onBoundEvaluateFail?.(attemptId, msg);
    } finally {
      setRunning(false);
    }
  };

  const handleFit = async (): Promise<void> => {
    if (isRecordBlockedReadOnly) {
      setErrorMsg(
        recordCompatibility?.reason ??
          "Saved analytical model record is read-only and blocked from fitting.",
      );
      return;
    }
    if (!activeManifest || !effectiveDraft || !executionClient) return;
    if (!compositionCheck.valid) {
      setErrorMsg(compositionCheck.errors[0] ?? "Invalid composition.");
      return;
    }
    const xScale =
      xUnitOptions.find((u) => u.key === effectiveXUnitKey)?.toSiFactor ??
      xUnitOptions[0]?.toSiFactor ??
      1;
    const yScale =
      yUnitOptions.find((u) => u.key === effectiveYUnitKey)?.toSiFactor ??
      yUnitOptions[0]?.toSiFactor ??
      1;
    const { request, errors } = buildFitRequest(
      effectiveDraft,
      parsedTable,
      {
        xColumn: effectiveXColumn,
        yColumn: effectiveYColumn,
        xUnitToSiFactor: xScale,
        yUnitToSiFactor: yScale,
        weighting: fitWeighting,
      },
      simulationContext,
    );
    if (!request || errors.length > 0) {
      setErrorMsg(errors[0] ?? "Invalid fit mapping.");
      return;
    }
    setRunning(true);
    setErrorMsg(null);
    try {
      const res = await executionClient.fit(activeManifest.model_id, request);
      // CRITICAL: Never overwrite `draft.parametersSi` automatically! User must explicitly apply!
      setFitResult(res);
    } catch (error) {
      setErrorMsg(error instanceof Error ? error.message : String(error));
    } finally {
      setRunning(false);
    }
  };

  const handleValidate = async (): Promise<void> => {
    if (isRecordBlockedReadOnly) {
      setErrorMsg(
        recordCompatibility?.reason ??
          "Saved analytical model record is read-only and blocked from validation.",
      );
      return;
    }
    if (!activeManifest || !effectiveDraft || !executionClient) return;
    const xCol =
      parsedTable.columns.find((c) => c.name === effectiveXColumn) ?? parsedTable.columns[0];
    const yCol =
      parsedTable.columns.find((c) => c.name === effectiveYColumn) ?? parsedTable.columns[1];
    if (!xCol || !yCol) {
      setErrorMsg("Provide tabular simulation data with at least 2 numeric columns.");
      return;
    }
    const xScale =
      xUnitOptions.find((u) => u.key === effectiveXUnitKey)?.toSiFactor ?? 1;
    const yScale =
      yUnitOptions.find((u) => u.key === effectiveYUnitKey)?.toSiFactor ?? 1;
    const xSi = xCol.values.map((v) => v * xScale);
    const ySi = yCol.values.map((v) => v * yScale);

    setRunning(true);
    setErrorMsg(null);
    try {
      const req = buildValidateRequest(effectiveDraft, xSi, ySi, {
        sampleIds: parsedTable.sampleIds,
        toleranceRel: validateRelTol,
        simulationContext,
      });
      const res = await executionClient.validate(activeManifest.model_id, req);
      setValidateResult(res);
    } catch (error) {
      setErrorMsg(error instanceof Error ? error.message : String(error));
    } finally {
      setRunning(false);
    }
  };

  const handleSaveProjectCopy = (): void => {
    if (!activeManifest || !effectiveDraft) return;
    const snapshot = serializeProjectAnalyticalModel(
      activeManifest,
      effectiveDraft,
      evalResult,
      boundModelInstance?.modelInstanceId ??
        restored?.modelInstanceId ??
        `analytical-model:${activeManifest.model_id}`,
      boundModelInstance?.label ?? restored?.label ?? activeManifest.title,
    );
    onSaveToProject?.(snapshot);
    setSavedBanner(`Saved self-contained copy "${snapshot.label}" into project.`);
  };

  // Purely quantity-driven 1D curve ECharts option (ZERO model-name branches!)
  const curve1DOptionBuilder = useMemo(() => {
    if (evalResult?.payload.kind !== "curve1_d") return null;
    const payload = evalResult.payload;
    return (palette: ResolvedChartThemePalette): EChartsOption => ({
      animation: false,
      grid: { left: 68, right: 20, top: 28, bottom: 38 },
      tooltip: {
        trigger: "axis",
        backgroundColor: palette.tooltipBackground,
        borderColor: palette.borderSubtle,
        textStyle: { color: palette.textPrimary, fontSize: 11 },
      },
      legend: {
        top: 2,
        textStyle: { color: palette.textSecondary, fontSize: 11 },
      },
      xAxis: {
        type: "value",
        name: `${payload.x_label} [${payload.x_unit_si}]`,
        nameLocation: "middle",
        nameGap: 24,
        axisLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textMuted, fontSize: 10 },
      },
      yAxis: {
        type: "value",
        name: `${payload.y_label} [${payload.y_unit_si}]`,
        axisLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textMuted, fontSize: 10 },
        splitLine: { lineStyle: { color: palette.borderSubtle, opacity: 0.4 } },
      },
      series: payload.branches.map((branch, idx) => ({
        name: branch.label,
        type: "line",
        showSymbol: false,
        data: branch.x_si.map((xv, i) => [xv, branch.y_si[i] ?? 0]),
        lineStyle: {
          color: palette.series[idx % palette.series.length] ?? palette.accent,
          width: 1.8,
        },
      })),
    });
  }, [evalResult]);

  // Purely quantity-driven 2D map ECharts option for ANY `surface2_d` (ZERO model-name branches!)
  const surface2DMapOptionBuilder = useMemo(() => {
    if (evalResult?.payload.kind !== "surface2_d") return null;
    const payload = evalResult.payload;
    const grid = payload.grids[0];
    if (!grid) return null;
    const nx = grid.x_si.length;
    const ny = grid.y_si.length;
    const extrema = minMaxFinite(grid.z_si) ?? { min: 0, max: 1 };
    const cells: [number, number, number][] = [];
    for (let iy = 0; iy < ny; iy += 1) {
      for (let ix = 0; ix < nx; ix += 1) {
        const zv = grid.z_si[iy * nx + ix] ?? 0;
        cells.push([ix, iy, Number.isFinite(zv) ? zv : 0]);
      }
    }
    return (palette: ResolvedChartThemePalette): EChartsOption => ({
      animation: false,
      grid: { left: 60, right: 64, top: 24, bottom: 40 },
      tooltip: {
        backgroundColor: palette.tooltipBackground,
        borderColor: palette.borderSubtle,
        textStyle: { color: palette.textPrimary, fontSize: 11 },
      },
      xAxis: {
        type: "category",
        name: `${payload.x_label} [${payload.x_unit_si}]`,
        nameLocation: "middle",
        nameGap: 24,
        data: grid.x_si.map((v) => v.toExponential(1)),
        axisLabel: { color: palette.textMuted, fontSize: 9 },
      },
      yAxis: {
        type: "category",
        name: `${payload.y_label} [${payload.y_unit_si}]`,
        data: grid.y_si.map((v) => v.toExponential(1)),
        axisLabel: { color: palette.textMuted, fontSize: 9 },
      },
      visualMap: {
        min: extrema.min,
        max: extrema.max > extrema.min ? extrema.max : extrema.min + 1e-12,
        calculable: true,
        orient: "vertical",
        right: 4,
        top: "center",
        inRange: {
          color: [
            palette.series[0] ?? palette.accent,
            palette.series[1] ?? palette.live,
            palette.series[2] ?? palette.success,
            palette.series[6] ?? palette.warning,
            palette.series[5] ?? palette.danger,
          ],
        },
        textStyle: { color: palette.textMuted, fontSize: 10 },
      },
      series: [
        {
          name: grid.label,
          type: "heatmap",
          data: cells,
        },
      ],
    });
  }, [evalResult]);

  if (isRecordBlockedReadOnly) {
    const blockedModelId =
      boundModelInstance?.modelId ?? restored?.draft.modelId ?? effectiveSelectedModelId;
    const blockedModelVersion =
      boundModelInstance?.modelVersion ?? restored?.draft.modelVersion ?? "unknown";
    const blockedContractVersion =
      boundModelInstance?.contractVersion ??
      restored?.contractVersion ??
      recordCompatibility?.originalContractVersion ??
      "unspecified (legacy v1)";
    const blockedFormulation =
      boundModelInstance?.formulationId ?? restored?.draft.formulationId ?? "(unspecified)";
    const blockedEffects =
      boundModelInstance?.enabledEffects ?? restored?.draft.enabledEffects ?? [];
    const blockedParams =
      boundModelInstance?.draftParams ?? restored?.draft.parametersSi ?? {};
    const blockedReason =
      recordCompatibility?.reason ??
      `Model "${blockedModelId}@${blockedModelVersion}" is unavailable or incompatible with this contract. Original configuration and saved results are preserved read-only.`;

    return (
      <div
        className={cn(
          "flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto bg-fm-app p-fm-3",
          className,
        )}
        data-compatibility-status="blocked_read_only"
        data-model-id={blockedModelId}
        data-slot="analytical-study-blocked-readonly"
      >
        <div
          className="flex items-start gap-2 rounded-fm-card border border-fm-danger/40 bg-fm-danger/10 p-fm-3 text-xs text-fm-danger"
          data-slot="analytical-record-compatibility-blocked"
          role="alert"
        >
          <AlertTriangle size={16} className="mt-0.5 shrink-0" aria-hidden="true" />
          <div className="flex flex-col gap-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="font-semibold">
                Record Compatibility: {formatRecordCompatibilityStatusLabel("blocked_read_only")}
              </span>
              <Badge variant="danger">{recordCompatibility?.code ?? "unknown_model_id"}</Badge>
            </div>
            <p className="text-fm-primary">{blockedReason}</p>
            <p className="text-[11px] text-fm-secondary">
              Record compatibility is strictly separate from physics validation and simulation
              applicability. Original SI parameters, formulation, effects, and any saved results
              remain preserved read-only; recomputation is blocked.
            </p>
          </div>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel px-fm-3 py-fm-2">
          <div className="flex flex-wrap items-center gap-2 text-xs">
            <span className="font-medium text-fm-primary">
              {boundModelInstance?.label ?? restored?.label ?? blockedModelId}
            </span>
            <Badge variant="secondary">{blockedModelId}@{blockedModelVersion}</Badge>
            <Badge variant="secondary">Contract: {blockedContractVersion}</Badge>
          </div>
          <div className="flex items-center gap-1.5">
            <Button disabled disabledReason={blockedReason} size="sm" variant="primary">
              <Play size={12} data-icon="inline-start" aria-hidden="true" />
              Evaluate
            </Button>
          </div>
        </div>

        <section
          aria-label="Preserved original model record"
          className="flex flex-col gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-3 text-xs"
        >
          <span className="font-medium text-fm-primary">
            Preserved Original Record (Read-Only)
          </span>
          <div className="grid gap-1.5 sm:grid-cols-2">
            <div>
              <span className="text-fm-muted">Formulation: </span>
              <span className="font-fm-mono text-fm-primary">{blockedFormulation}</span>
            </div>
            <div>
              <span className="text-fm-muted">Enabled effects: </span>
              <span className="font-fm-mono text-fm-primary">
                {blockedEffects.length > 0 ? blockedEffects.join(", ") : "(none)"}
              </span>
            </div>
          </div>
          <div className="overflow-x-auto rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-2">
            <table className="w-full border-collapse text-left text-[11px]">
              <thead>
                <tr className="border-b border-fm-border-subtle text-fm-muted">
                  <th className="px-2 py-1 font-medium">SI Parameter</th>
                  <th className="px-2 py-1 font-medium">Preserved Value</th>
                </tr>
              </thead>
              <tbody>
                {Object.entries(blockedParams).map(([k, v]) => (
                  <tr className="border-b border-fm-border-subtle/50 last:border-b-0" key={k}>
                    <td className="px-2 py-1 font-fm-mono text-fm-primary">{k}</td>
                    <td className="px-2 py-1 font-fm-mono text-fm-primary">{String(v)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>

        {evalResult ? (
          <section
            aria-label="Preserved saved analytical result"
            className="flex flex-col gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-3"
            data-payload-kind={evalResult.payload.kind}
            data-slot="analytical-evaluate-output-readonly"
          >
            <div className="flex flex-wrap items-center gap-1.5 text-xs">
              <span className="font-medium text-fm-primary">
                Preserved Saved Result (Read-Only) · {evalResult.quantity}
              </span>
              <Badge variant="secondary">
                {formatValidationStatusLabel(
                  evalResult.provenance.implementation_validation_status,
                )}
              </Badge>
            </div>
            {evalResult.payload.kind === "scalar" ? (
              <div className="flex items-baseline justify-between rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-3">
                <span className="text-xs text-fm-secondary">{evalResult.payload.label}</span>
                <span className="font-fm-mono text-base font-semibold text-fm-primary">
                  {evalResult.payload.value_si.toPrecision(6)} {evalResult.payload.unit_si}
                </span>
              </div>
            ) : evalResult.payload.kind === "curve1_d" && curve1DOptionBuilder ? (
              <div className="h-64 w-full">
                <ScientificEChart
                  ariaLabel="Preserved analytical curve (read-only)"
                  optionBuilder={curve1DOptionBuilder}
                />
              </div>
            ) : evalResult.payload.kind === "surface2_d" && surface2DMapOptionBuilder ? (
              <div className="h-72 w-full">
                <ScientificEChart
                  ariaLabel="Preserved analytical surface (read-only)"
                  optionBuilder={surface2DMapOptionBuilder}
                />
              </div>
            ) : null}
          </section>
        ) : null}
      </div>
    );
  }

  if (!activeManifest || !effectiveDraft) {
    return (
      <div
        className={cn(
          "flex h-full flex-col items-center justify-center gap-fm-2 bg-fm-app p-fm-6 text-center",
          className,
        )}
        data-slot="analytical-study-empty"
      >
        <BookOpen size={24} className="text-fm-muted" aria-hidden="true" />
        <p className="text-sm font-medium text-fm-primary">
          Analytical Study (Standalone Workspace)
        </p>
        <p className="max-w-md text-xs text-fm-secondary">
          No analytical model manifests are loaded yet. Connect to the Analytical Model
          Library or reopen a saved project containing a self-contained model copy.
        </p>
      </div>
    );
  }

  return (
    <div
      className={cn(
        "flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto bg-fm-app p-fm-3",
        className,
      )}
      data-model-id={activeManifest.model_id}
      data-slot="analytical-study-workspace"
    >
      {/* Top toolbar: works in empty workspace without session/run */}
      <div className="flex flex-wrap items-center justify-between gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel px-fm-3 py-fm-2">
        <div className="flex flex-wrap items-center gap-fm-2">
          {boundModelInstance ? (
            <div className="flex items-center gap-fm-1.5" data-slot="bound-analytical-model-header">
              <span className="text-sm font-medium text-fm-primary">
                {boundModelInstance.label}
              </span>
              <Badge
                variant={
                  boundModelInstance.status === "ready"
                    ? "success"
                    : boundModelInstance.status === "stale"
                      ? "warning"
                      : boundModelInstance.status === "failed"
                        ? "danger"
                        : "secondary"
                }
              >
                {boundModelInstance.status === "ready"
                  ? "Ready"
                  : boundModelInstance.status === "stale"
                    ? "Stale"
                    : boundModelInstance.status === "running"
                      ? "Running"
                      : boundModelInstance.status === "failed"
                        ? "Failed"
                        : "Draft"}
              </Badge>
            </div>
          ) : null}
          <Select
            disabled={Boolean(boundModelInstance)}
            onValueChange={selectModel}
            value={activeManifest.model_id}
          >
            <SelectTrigger aria-label="Select analytical model" className="w-64" density="compact">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {availableManifests.map((m) => (
                <SelectItem key={m.model_id} value={m.model_id}>
                  {m.title} ({m.model_id})
                </SelectItem>
              ))}
            </SelectContent>
          </Select>

          <SegmentedControl<AnalyticalExecutionMode>
            aria-label="Analytical execution mode"
            className="w-56"
            columns={3}
            onValueChange={setMode}
            options={[
              {
                value: "evaluate",
                label: "Evaluate",
                disabled: !activeManifest.capabilities.evaluate,
              },
              {
                value: "fit",
                label: "Fit",
                disabled: !activeManifest.capabilities.fit,
              },
              {
                value: "validate",
                label: "Validate",
                disabled: !activeManifest.capabilities.validate,
              },
            ]}
            value={mode}
          />
        </div>

        <div className="flex flex-wrap items-center gap-fm-1.5">
          <Button onClick={handleSaveProjectCopy} size="sm" variant="secondary">
            <Save size={12} data-icon="inline-start" aria-hidden="true" />
            Save to Project
          </Button>
          {mode === "evaluate" ? (
            <Button
              disabled={running || !compositionCheck.valid || paramErrors.length > 0 || !executionClient}
              disabledReason={
                !compositionCheck.valid
                  ? compositionCheck.errors[0]
                  : paramErrors[0]?.message
              }
              onClick={() => void handleEvaluate()}
              size="sm"
              variant="primary"
            >
              <Play size={12} data-icon="inline-start" aria-hidden="true" />
              {running ? "Evaluating…" : "Evaluate"}
            </Button>
          ) : mode === "fit" ? (
            <Button
              disabled={running || !compositionCheck.valid || !executionClient}
              onClick={() => void handleFit()}
              size="sm"
              variant="primary"
            >
              <Sparkles size={12} data-icon="inline-start" aria-hidden="true" />
              {running ? "Fitting…" : "Run Fit"}
            </Button>
          ) : (
            <Button
              disabled={running || !compositionCheck.valid || !executionClient}
              onClick={() => void handleValidate()}
              size="sm"
              variant="primary"
            >
              <CheckCircle2 size={12} data-icon="inline-start" aria-hidden="true" />
              {running ? "Validating…" : "Validate"}
            </Button>
          )}
        </div>
      </div>

      {savedBanner ? (
        <div className="rounded-fm-input border border-fm-success/40 bg-fm-success/10 px-fm-2.5 py-fm-1.5 text-xs text-fm-success">
          {savedBanner}
        </div>
      ) : null}

      {errorMsg || !compositionCheck.valid ? (
        <div
          className="flex items-start gap-2 rounded-fm-input border border-fm-danger/40 bg-fm-danger/10 px-fm-2.5 py-fm-1.5 text-xs text-fm-danger"
          role="alert"
        >
          <AlertTriangle size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
          <span>{errorMsg ?? compositionCheck.errors.join(" ")}</span>
        </div>
      ) : null}

      {/* Manifest-driven Formulation, Effects, Quantity, Sampling & SI Parameters */}
      <div className="grid gap-fm-3 lg:grid-cols-2">
        <section
          aria-label="Model configuration"
          className="flex flex-col gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-3"
        >
          <div className="flex items-center gap-1.5 text-xs font-medium text-fm-primary">
            <Sliders size={13} aria-hidden="true" />
            <span>Formulation, Effects &amp; Output Quantity</span>
          </div>

          <div className="grid gap-fm-2 sm:grid-cols-2">
            <div className="flex flex-col gap-1">
              <span className="text-[11px] text-fm-secondary">Formulation</span>
              <Select
                onValueChange={(formulationId) =>
                  updateDraft({ ...effectiveDraft, formulationId })
                }
                value={effectiveDraft.formulationId}
              >
                <SelectTrigger aria-label="Formulation" density="compact">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {activeManifest.formulations.map((form) => (
                    <SelectItem key={form.id} value={form.id}>
                      {form.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            <div className="flex flex-col gap-1">
              <span className="text-[11px] text-fm-secondary">Output quantity</span>
              <Select
                onValueChange={(qty) => {
                  const nextQty = qty as AnalyticalQuantityKind;
                  updateDraft({
                    ...effectiveDraft,
                    quantity: nextQty,
                    sampling: buildDefaultSamplingForQuantity(activeManifest, nextQty),
                  });
                }}
                value={effectiveDraft.quantity}
              >
                <SelectTrigger aria-label="Output quantity" density="compact">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {activeManifest.outputs.map((out) => (
                    <SelectItem key={out.kind} value={out.kind}>
                      {out.label} [{out.y_unit_si}]
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          </div>

          {/* Physical Effects switches */}
          {(activeManifest.extensions ?? []).length > 0 ? (
            <div className="flex flex-col gap-1">
              <span className="text-[11px] text-fm-secondary">Physical effects</span>
              <div className="flex flex-col gap-1">
                {(activeManifest.extensions ?? []).map((ext) => {
                  const checked = effectiveDraft.enabledEffects.includes(ext.id);
                  return (
                    <div
                      className="flex items-center justify-between gap-2 rounded-fm-input border border-fm-border-subtle bg-fm-field px-2 py-1 text-xs"
                      key={ext.id}
                    >
                      <div className="flex flex-col">
                        <span className="text-fm-primary">{ext.label}</span>
                        <span className="text-[10px] text-fm-muted">{ext.description}</span>
                      </div>
                      <Switch
                        aria-label={`Toggle ${ext.label}`}
                        checked={checked}
                        onCheckedChange={(nextChecked) => {
                          const set = new Set(effectiveDraft.enabledEffects);
                          if (nextChecked) set.add(ext.id);
                          else set.delete(ext.id);
                          updateDraft({
                            ...effectiveDraft,
                            enabledEffects: Array.from(set),
                          });
                        }}
                      />
                    </div>
                  );
                })}
              </div>
            </div>
          ) : null}

          {/* Sampling axes (generated strictly from quantity dimensionality!) */}
          {activeQuantityDescriptor && activeQuantityDescriptor.dimensionality >= 1 ? (
            <div className="flex flex-col gap-1.5 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-2">
              <span className="text-[11px] font-medium text-fm-primary">
                Axis X: {activeQuantityDescriptor.x_label} [{activeQuantityDescriptor.x_unit_si}]
              </span>
              <div className="grid grid-cols-3 gap-fm-1.5">
                <NumericDraftInput
                  aria-label="Axis X min"
                  onCommit={(min) => {
                    if (min === null) return;
                    const ax = effectiveDraft.sampling.axis_x ?? { min: 0, max: 1, samples: 81 };
                    updateDraft({
                      ...effectiveDraft,
                      sampling: { ...effectiveDraft.sampling, axis_x: { ...ax, min } },
                    });
                  }}
                  value={effectiveDraft.sampling.axis_x?.min ?? 0}
                />
                <NumericDraftInput
                  aria-label="Axis X max"
                  onCommit={(max) => {
                    if (max === null) return;
                    const ax = effectiveDraft.sampling.axis_x ?? { min: 0, max: 1, samples: 81 };
                    updateDraft({
                      ...effectiveDraft,
                      sampling: { ...effectiveDraft.sampling, axis_x: { ...ax, max } },
                    });
                  }}
                  value={effectiveDraft.sampling.axis_x?.max ?? 1}
                />
                <NumericDraftInput
                  aria-label="Axis X samples"
                  integer
                  max={4096}
                  min={2}
                  onCommit={(samples) => {
                    if (samples === null) return;
                    const ax = effectiveDraft.sampling.axis_x ?? { min: 0, max: 1, samples: 81 };
                    updateDraft({
                      ...effectiveDraft,
                      sampling: { ...effectiveDraft.sampling, axis_x: { ...ax, samples } },
                    });
                  }}
                  value={effectiveDraft.sampling.axis_x?.samples ?? 81}
                />
              </div>
            </div>
          ) : null}

          {activeQuantityDescriptor && activeQuantityDescriptor.dimensionality >= 2 ? (
            <div className="flex flex-col gap-1.5 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-2">
              <span className="text-[11px] font-medium text-fm-primary">
                Axis Y: {activeQuantityDescriptor.y_label} [{activeQuantityDescriptor.y_unit_si}]
              </span>
              <div className="grid grid-cols-3 gap-fm-1.5">
                <NumericDraftInput
                  aria-label="Axis Y min"
                  onCommit={(min) => {
                    if (min === null) return;
                    const ay = effectiveDraft.sampling.axis_y ?? { min: -1, max: 1, samples: 41 };
                    updateDraft({
                      ...effectiveDraft,
                      sampling: { ...effectiveDraft.sampling, axis_y: { ...ay, min } },
                    });
                  }}
                  value={effectiveDraft.sampling.axis_y?.min ?? -1}
                />
                <NumericDraftInput
                  aria-label="Axis Y max"
                  onCommit={(max) => {
                    if (max === null) return;
                    const ay = effectiveDraft.sampling.axis_y ?? { min: -1, max: 1, samples: 41 };
                    updateDraft({
                      ...effectiveDraft,
                      sampling: { ...effectiveDraft.sampling, axis_y: { ...ay, max } },
                    });
                  }}
                  value={effectiveDraft.sampling.axis_y?.max ?? 1}
                />
                <NumericDraftInput
                  aria-label="Axis Y samples"
                  integer
                  max={256}
                  min={2}
                  onCommit={(samples) => {
                    if (samples === null) return;
                    const ay = effectiveDraft.sampling.axis_y ?? { min: -1, max: 1, samples: 41 };
                    updateDraft({
                      ...effectiveDraft,
                      sampling: { ...effectiveDraft.sampling, axis_y: { ...ay, samples } },
                    });
                  }}
                  value={effectiveDraft.sampling.axis_y?.samples ?? 41}
                />
              </div>
            </div>
          ) : null}
        </section>

        {/* SI Parameters Editor (+ Fit free/fixed toggles in Fit mode) */}
        <section
          aria-label="SI parameters"
          className="flex min-w-0 flex-col gap-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-3"
        >
          <span className="text-xs font-medium text-fm-primary">
            Physical Parameters (SI)
          </span>
          <div className="flex max-h-80 flex-col gap-2 overflow-y-auto pr-1">
            {groupedParams.map(({ group, parameters }) => (
              <div className="flex flex-col gap-1.5" key={group}>
                <span className="text-[10px] font-medium uppercase tracking-wide text-fm-muted">
                  {group}
                </span>
                {parameters.map((param) => {
                  const val = effectiveDraft.parametersSi[param.id] ?? param.default_value_si;
                  const fitSpec = effectiveDraft.fitParameterModes[param.id] ?? {
                    mode: "fixed",
                    value: val,
                  };
                  const paramErr = paramErrors.find((e) => e.parameterId === param.id);
                  return (
                    <div
                      className="flex min-w-0 flex-col gap-1.5 rounded-fm-input border border-fm-border-subtle bg-fm-field p-2"
                      key={param.id}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="min-w-0 truncate text-xs leading-normal text-fm-primary">
                          <em className="mr-1 font-serif">{param.symbol}</em>
                          {param.label}{" "}
                          <span className="text-[10px] text-fm-muted">[{param.si_unit}]</span>
                        </span>
                        {mode === "fit" && param.fittable ? (
                          <div className="flex items-center gap-1 text-[10px] text-fm-secondary">
                            <span>Free</span>
                            <Switch
                              aria-label={`Fit ${param.label}`}
                              checked={fitSpec.mode === "fit"}
                              onCheckedChange={(free) =>
                                updateDraft({
                                  ...effectiveDraft,
                                  fitParameterModes: {
                                    ...effectiveDraft.fitParameterModes,
                                    [param.id]: free
                                      ? {
                                          mode: "fit",
                                          initial: val,
                                          ...(param.min_si != null ? { lowerBound: param.min_si } : {}),
                                          ...(param.max_si != null ? { upperBound: param.max_si } : {}),
                                        }
                                      : { mode: "fixed", value: val },
                                  },
                                })
                              }
                            />
                          </div>
                        ) : null}
                      </div>
                      <NumericDraftInput
                        aria-label={`${param.label} (${param.si_unit})`}
                        onCommit={(nextVal) => {
                          if (nextVal === null) return;
                          updateDraft({
                            ...effectiveDraft,
                            parametersSi: {
                              ...effectiveDraft.parametersSi,
                              [param.id]: nextVal,
                            },
                          });
                        }}
                        value={val}
                      />
                      {paramErr ? (
                        <span className="text-[10px] text-fm-danger">{paramErr.message}</span>
                      ) : null}
                    </div>
                  );
                })}
              </div>
            ))}
          </div>
        </section>
      </div>

      {/* Fit / Validate Data Mapping Panel */}
      {mode === "fit" || mode === "validate" ? (
        <section
          aria-label="Data mapping for Fit and Validate"
          className="flex flex-col gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-3"
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-xs font-medium text-fm-primary">
              {mode === "fit" ? "Fit Data & Column/Unit Mapping" : "Simulation Data for Validation"}
            </span>
            <SegmentedControl<"csv" | "json">
              aria-label="Tabular input format"
              className="w-36"
              columns={2}
              onValueChange={setTableFormat}
              options={[
                { value: "csv", label: "CSV" },
                { value: "json", label: "JSON" },
              ]}
              value={tableFormat}
            />
          </div>
          <Textarea
            aria-label="Observed or simulation data table"
            onChange={(e) => setRawTableText(e.target.value)}
            rows={4}
            value={rawTableText}
          />
          <div className="grid gap-fm-2 sm:grid-cols-4">
            <div className="flex flex-col gap-0.5">
              <span className="text-[10px] text-fm-muted">X column</span>
              <Select onValueChange={setXColumn} value={effectiveXColumn}>
                <SelectTrigger aria-label="X column" density="compact">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {parsedTable.columns.map((c) => (
                    <SelectItem key={c.name} value={c.name}>
                      {c.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            <div className="flex flex-col gap-0.5">
              <span className="text-[10px] text-fm-muted">X unit</span>
              <Select onValueChange={setXUnitKey} value={effectiveXUnitKey}>
                <SelectTrigger aria-label="X unit" density="compact">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {xUnitOptions.map((u) => (
                    <SelectItem key={u.key} value={u.key}>
                      {u.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            <div className="flex flex-col gap-0.5">
              <span className="text-[10px] text-fm-muted">Y column</span>
              <Select onValueChange={setYColumn} value={effectiveYColumn}>
                <SelectTrigger aria-label="Y column" density="compact">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {parsedTable.columns.map((c) => (
                    <SelectItem key={c.name} value={c.name}>
                      {c.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            <div className="flex flex-col gap-0.5">
              <span className="text-[10px] text-fm-muted">Y unit</span>
              <Select onValueChange={setYUnitKey} value={effectiveYUnitKey}>
                <SelectTrigger aria-label="Y unit" density="compact">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {yUnitOptions.map((u) => (
                    <SelectItem key={u.key} value={u.key}>
                      {u.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          </div>

          {mode === "fit" ? (
            <div className="flex items-center justify-between gap-2 text-xs">
              <span className="text-fm-secondary">Weighting</span>
              <SegmentedControl<AnalyticalFitWeightingMode>
                aria-label="Fit residual weighting"
                className="w-56"
                columns={2}
                onValueChange={setFitWeighting}
                options={[
                  { value: "uniform", label: "Uniform" },
                  { value: "inverse_y_squared", label: "Relative (1/y²)" },
                ]}
                value={fitWeighting}
              />
            </div>
          ) : (
            <div className="flex items-center justify-between gap-2 text-xs">
              <span className="text-fm-secondary">Relative tolerance</span>
              <NumericDraftInput
                aria-label="Relative validation tolerance"
                className="w-32"
                max={1}
                min={1e-6}
                onCommit={(v) => {
                  if (v !== null) setValidateRelTol(v);
                }}
                value={validateRelTol}
              />
            </div>
          )}
        </section>
      ) : null}

      {/* Evaluated Output Renderer — purely quantity-kind driven (0 publication-name branches!) */}
      {evalResult ? (
        <section
          aria-label="Evaluated analytical output"
          className="flex flex-col gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-3"
          data-payload-kind={evalResult.payload.kind}
          data-slot="analytical-evaluate-output"
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-xs font-medium text-fm-primary">
                Evaluated Output · {evalResult.quantity}
              </span>
              <Badge variant="success">
                {formatValidationStatusLabel(
                  evalResult.provenance.implementation_validation_status,
                )}
              </Badge>
              <Badge
                variant={
                  evalResult.provenance.applicability_status === "compatible"
                    ? "success"
                    : evalResult.provenance.applicability_status === "incompatible"
                      ? "danger"
                      : "secondary"
                }
              >
                Applicability:{" "}
                {formatApplicabilityStatusLabel(evalResult.provenance.applicability_status)}
              </Badge>
            </div>
            {evalResult.payload.kind === "surface2_d" ? (
              <SegmentedControl<"2d-map" | "3d-surface">
                aria-label="2D or 3D surface view"
                className="w-48"
                columns={2}
                onValueChange={setSurfaceViewMode}
                options={[
                  { value: "2d-map", label: "2D Map" },
                  { value: "3d-surface", label: "3D Surface" },
                ]}
                value={surfaceViewMode}
              />
            ) : null}
          </div>

          {evalResult.payload.kind === "scalar" ? (
            <div className="flex flex-wrap items-baseline justify-between gap-2 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-3">
              <span className="text-xs text-fm-secondary">{evalResult.payload.label}</span>
              <span className="font-fm-mono text-lg font-semibold text-fm-primary">
                {evalResult.payload.unit_si === "Hz"
                  ? `${(evalResult.payload.value_si * 1e-9).toFixed(4)} GHz`
                  : `${evalResult.payload.value_si.toExponential(4)} ${evalResult.payload.unit_si}`}
              </span>
            </div>
          ) : null}

          {evalResult.payload.kind === "curve1_d" && curve1DOptionBuilder ? (
            <div className="h-[320px] w-full">
              <ScientificEChart
                ariaLabel={`${activeManifest.title} 1D curve ${evalResult.quantity}`}
                optionBuilder={curve1DOptionBuilder}
              />
            </div>
          ) : null}

          {evalResult.payload.kind === "surface2_d" && evalResult.payload.grids[0] ? (
            surfaceViewMode === "2d-map" && surface2DMapOptionBuilder ? (
              <div className="h-[340px] w-full">
                <ScientificEChart
                  ariaLabel={`${activeManifest.title} 2D map ${evalResult.quantity}`}
                  optionBuilder={surface2DMapOptionBuilder}
                />
              </div>
            ) : (
              <AnalyticalSurface3DCanvas
                grid={evalResult.payload.grids[0]}
                xLabel={evalResult.payload.x_label}
                xUnitSi={evalResult.payload.x_unit_si}
                yLabel={evalResult.payload.y_label}
                yUnitSi={evalResult.payload.y_unit_si}
                zLabel={evalResult.payload.z_label}
                zUnitSi={evalResult.payload.z_unit_si}
              />
            )
          ) : null}
        </section>
      ) : null}

      {/* Fit Diagnostics Panel (NEVER auto-overwrites model parameters!) */}
      {fitResult ? (
        <section
          aria-label="Fit diagnostics"
          className="flex flex-col gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-3"
          data-slot="analytical-fit-diagnostics"
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-1.5">
              <span className="text-xs font-medium text-fm-primary">Fit Diagnostics</span>
              <Badge variant={fitResult.converged ? "success" : "warning"}>
                {fitResult.converged ? "Converged" : "Max iterations reached"}
              </Badge>
              <Badge variant="secondary">R² = {fitResult.r_squared.toFixed(5)}</Badge>
              <Badge variant="secondary">RMSE = {fitResult.rmse_si.toExponential(3)}</Badge>
            </div>
            <Button
              onClick={() =>
                updateDraft({
                  ...effectiveDraft,
                  parametersSi: {
                    ...effectiveDraft.parametersSi,
                    ...fitResult.fitted_parameters_si,
                  },
                })
              }
              size="sm"
              variant="primary"
            >
              Apply Fitted Parameters to Model
            </Button>
          </div>
          <div className="grid gap-1 text-xs sm:grid-cols-2">
            {Object.entries(fitResult.fitted_parameters_si).map(([paramId, fittedVal]) => {
              const unc = fitResult.parameter_uncertainties_si[paramId] ?? 0;
              return (
                <div
                  className="flex items-center justify-between rounded-fm-input border border-fm-border-subtle bg-fm-field px-2 py-1 font-fm-mono text-[11px]"
                  key={paramId}
                >
                  <span className="text-fm-secondary">{paramId}</span>
                  <span className="text-fm-primary">
                    {fittedVal.toExponential(4)} ± {unc.toExponential(2)}
                  </span>
                </div>
              );
            })}
          </div>
        </section>
      ) : null}

      {/* Validation Result Panel (explicitly separates Validation vs Applicability) */}
      {validateResult ? (
        <section
          aria-label="Validation report"
          className="flex flex-col gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-3"
          data-slot="analytical-validate-report"
        >
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="text-xs font-medium text-fm-primary">
              Quantitative Validation ({validateResult.sample_count} samples)
            </span>
            <Badge variant={validateResult.within_tolerance ? "success" : "danger"}>
              {validateResult.within_tolerance ? "Within tolerance" : "Exceeds tolerance"}
            </Badge>
            <Badge variant="secondary">
              Max rel. err = {(validateResult.max_relative_error * 100).toFixed(2)}%
            </Badge>
            <Badge
              variant={
                validateResult.applicability.status === "compatible"
                  ? "success"
                  : validateResult.applicability.status === "incompatible"
                    ? "danger"
                    : "warning"
              }
            >
              Applicability: {formatApplicabilityStatusLabel(validateResult.applicability.status)}
            </Badge>
          </div>
          {(validateResult.applicability?.reasons ?? []).length > 0 ? (
            <ul className="list-disc pl-4 text-xs text-fm-secondary">
              {(validateResult.applicability?.reasons ?? []).map((r, idx) => (
                <li key={idx}>{r}</li>
              ))}
            </ul>
          ) : null}
        </section>
      ) : null}

      {/* 7-Tab Manifest-Driven Model Card */}
      <AnalyticalModelCard
        draft={effectiveDraft}
        evaluateResult={evalResult}
        manifest={activeManifest}
        onApplyPreset={(presetId) =>
          updateDraft(applyPresetToAnalyticalStudyDraft(activeManifest, presetId, effectiveDraft))
        }
        validateResult={validateResult}
      />
    </div>
  );
}

export function AnalyticalStudyLeftPanel(): JSX.Element {
  return (
    <div className="p-fm-3 text-xs text-fm-secondary">
      Analytical Models and standalone Analytical Studies are organized in Analyze Tree.
    </div>
  );
}
