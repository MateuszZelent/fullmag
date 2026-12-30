"use client";

import type { EChartsOption } from "echarts";
import {
  Activity,
  AlertTriangle,
  AudioWaveform,
  Code2,
  Cpu,
  Layers,
  Play,
  RotateCcw,
  Sparkles,
  Square,
} from "lucide-react";
import {
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
  type JSX,
} from "react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useAnalyzeWorkspaceSelector,
  useAnalyzeWorkspaceStore,
  useDerivedDatasetRegistry,
  type DerivedDataset,
} from "@/kernel/analysis";
import type {
  AnalysisInstance,
  AnalyticalModelInstance,
  AnalyticalQuantityKind,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import {
  AnalysisTargetScopeSection,
  AnalyticalModelsReferenceSection,
} from "@/shared/analysis";
import {
  ScientificEChart,
  type ResolvedChartThemePalette,
} from "@/shared/charts/ScientificEChart";
import type {
  AnalyticalModelManifestDto,
  EvaluateResultDto,
} from "@/shared/domain/analysis/analyticalStudyModel";
import {
  createCopiedReferenceBinding,
  createLinkedReferenceBinding,
  createPinnedReferenceBinding,
} from "@/shared/domain/analysis/comparisonModel";
import {
  buildDefaultFftViews,
  buildFftSpatialModeView,
  buildFftSpectrumPipelineSpec,
  buildFftSpectrumPythonScript,
  computeFftDisplaySeries,
  extractFftSpatialField,
  extractStableFftPeaks,
  FftSpectrumController,
  normalizeFftDraftParams,
  resolveSourcePathForFft,
  type FftDisplayQuantity,
  type FftSpectrumInstanceState,
} from "@/shared/domain/analysis/fftSpectrumModel";
import {
  formatAnalysisTelemetryProvenance,
  formatSimulationProvenanceSummary,
  formatTargetScopeSummary,
  formatWeightRuleLabel,
  isFemNodalCatalog,
  validateTargetScope,
  type TrajectoryPostprocessResultWithTarget,
  type TrajectoryTargetCatalogWire,
} from "@/shared/domain/analysis/targetScopeModel";
import {
  createTrajectoryPostprocessingClient,
  type ControlRoomApiTargetLike,
  type TrajectoryBaseline,
  type TrajectoryComponent,
  type TrajectoryComputeDevice,
  type TrajectoryDetrend,
  type TrajectoryFftMethod,
  type TrajectoryPostprocessingClient,
  type TrajectoryWindow,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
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
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/shared/ui/Tabs";
import { cn } from "@/shared/utils/className";

import { FftSpatialModeView, type FftSpatialPayload } from "./FftSpatialModeView";
import { FFT_SPECTRUM_ACCEPTED_REFERENCE_QUANTITIES } from "./fftMetadata";

const DEFAULT_INSTANCE_ID = "fft-instance-default";

/**
 * Formats linear and log-scale FFT axis ticks in concise scientific notation
 * (e.g. `1e-20`, `1e-10`, `0.01`, `1`, `1e6`) instead of 20-digit decimals.
 */
export function formatFftAxisTick(value: number): string {
  if (!Number.isFinite(value)) return "";
  if (value === 0) return "0";
  const abs = Math.abs(value);
  if (abs >= 1e-2 && abs < 1e4) {
    return Number(value.toPrecision(3)).toString();
  }
  const exp = Math.floor(Math.log10(abs));
  const mantissa = value / Math.pow(10, exp);
  const roundedMantissa = Math.round(mantissa);
  if (Math.abs(mantissa - roundedMantissa) < 1e-6 && Math.abs(roundedMantissa) < 10) {
    return `${roundedMantissa}e${exp}`;
  }
  return value.toExponential(1).replace("e+", "e");
}

interface FftSpectrumChartMarker {
  readonly label: string;
  readonly freqGHz: number;
  readonly stale?: boolean;
}

function buildFftSpectrumEChartsOption(params: {
  readonly palette: ResolvedChartThemePalette;
  readonly series: ReturnType<typeof computeFftDisplaySeries>;
  readonly yScale: "linear" | "log";
  readonly instanceLabel: string;
  readonly markers: readonly FftSpectrumChartMarker[];
}): EChartsOption {
  const { palette, series, yScale, instanceLabel, markers } = params;
  const points: [number, number][] = [];
  const n = series.frequenciesGHz.length;
  for (let i = 0; i < n; i += 1) {
    points.push([series.frequenciesGHz[i]!, series.values[i]!]);
  }
  const markLineData = markers.map((m) => ({
    xAxis: m.freqGHz,
    name: `${m.label}${m.stale ? " (Stale)" : ""}: ${m.freqGHz.toFixed(2)} GHz`,
    lineStyle: {
      color: m.stale ? palette.danger : palette.warning,
      type: "dashed" as const,
      width: 1.6,
    },
    label: {
      show: true,
      position: "end" as const,
      formatter: `${m.freqGHz.toFixed(2)} GHz`,
      color: m.stale ? palette.warning : palette.textPrimary,
      fontSize: 10,
      distance: 6,
    },
  }));

  return {
    animation: false,
    grid: { left: 28, right: 20, top: 34, bottom: 30, containLabel: true },
    tooltip: {
      trigger: "axis",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderSubtle,
      textStyle: { color: palette.textPrimary, fontSize: 11 },
    },
    xAxis: {
      type: "value",
      name: "Frequency f (GHz)",
      nameLocation: "middle",
      nameGap: 26,
      nameTextStyle: { color: palette.textSecondary, fontSize: 11 },
      axisLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textMuted, fontSize: 10 },
    },
    yAxis: {
      type: yScale === "log" ? "log" : "value",
      name: `${series.yLabel} [${series.yUnit}]`,
      nameLocation: "middle",
      nameGap: 52,
      nameTextStyle: { color: palette.textSecondary, fontSize: 11 },
      axisLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: {
        color: palette.textMuted,
        fontSize: 10,
        formatter: (value: number) => formatFftAxisTick(value),
      },
      splitLine: { lineStyle: { color: palette.borderSubtle, opacity: 0.4 } },
    },
    series: [
      {
        name: instanceLabel,
        type: "line",
        showSymbol: false,
        data: points,
        lineStyle: { color: palette.series[4] ?? palette.accent, width: 1.6 },
        ...(markLineData.length > 0
          ? { markLine: { silent: true, symbol: "none", data: markLineData } }
          : {}),
      },
    ],
  };
}

let fallbackController: FftSpectrumController | null = null;

function getFallbackFftController(
  api: ControlRoomApiTargetLike | null | undefined,
  derivedRegistry?: ReturnType<typeof useDerivedDatasetRegistry>,
): FftSpectrumController {
  if (!fallbackController) {
    fallbackController = new FftSpectrumController({
      client: createTrajectoryPostprocessingClient({
        ...(api ? { api } : {}),
        sessionless: true,
        fallbackToLocal: false,
      }),
      derivedRegistry,
    });
  }
  return fallbackController;
}

export function useFftInstanceSnapshot(
  controller: FftSpectrumController,
  instanceId: string,
): FftSpectrumInstanceState | undefined {
  return useSyncExternalStore(
    useCallback((cb) => controller.subscribe(cb), [controller]),
    useCallback(() => controller.getInstance(instanceId), [controller, instanceId]),
    useCallback(() => controller.getInstance(instanceId), [controller, instanceId]),
  );
}

export interface FftSpectrumInspectorPanelProps {
  readonly instanceId?: string;
  readonly controller?: FftSpectrumController;
  readonly catalogManifests?: readonly AnalyticalModelManifestDto[];
  readonly projectModels?: readonly AnalyticalModelInstance[];
  readonly evaluatedResultsByModelId?: Readonly<Record<string, EvaluateResultDto | undefined>>;
  readonly className?: string;
}

export function FftSpectrumInspectorPanel({
  instanceId = DEFAULT_INSTANCE_ID,
  controller: explicitController,
  catalogManifests = [],
  projectModels = [],
  evaluatedResultsByModelId,
  className,
}: FftSpectrumInspectorPanelProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const derivedRegistry = useDerivedDatasetRegistry();
  const controller =
    explicitController ?? getFallbackFftController(kernel?.api ?? undefined, derivedRegistry);

  const instance = useFftInstanceSnapshot(controller, instanceId);
  const [copyFeedback, setCopyFeedback] = useState<string | null>(null);

  useEffect(() => {
    if (!controller.getInstance(instanceId)) {
      controller.ensureInstance({ instanceId });
    }
  }, [controller, instanceId]);

  if (!instance) {
    return (
      <div className="p-fm-3 text-xs text-fm-muted">
        Initializing FFT Spectrum instance…
      </div>
    );
  }

  const isRunning = instance.status === "running";
  const handleCopyPython = async (): Promise<void> => {
    const script = buildFftSpectrumPythonScript(instance);
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(script);
      }
      setCopyFeedback("Copied Python script");
    } catch {
      setCopyFeedback("Python script ready");
    }
  };

  return (
    <div
      className={cn("flex flex-col gap-fm-2.5 p-fm-2", className)}
      data-instance-id={instanceId}
      data-slot="fft-spectrum-inspector"
    >
      {/* Target Scope Section */}
      <AnalysisTargetScopeSection
        analysisTelemetry={instance.result?.compute_telemetry}
        axisOrder={instance.inspectMeta?.axis_order}
        catalog={instance.inspectMeta?.target_catalog}
        disabled={isRunning}
        onChange={(scope) => controller.setTargetScope(instanceId, scope)}
        operation="temporal_fft"
        resolvedTarget={instance.result?.resolved_target}
        simulationProvenance={
          instance.result?.simulation_provenance ??
          instance.inspectMeta?.simulation_provenance
        }
        value={instance.targetScope}
      />

      {/* Quantity & Component */}
      <section
        aria-label="Quantity and component"
        className="flex flex-col gap-fm-1.5 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-2"
      >
        <span className="text-xs font-medium text-fm-primary">
          Quantity &amp; Component
        </span>
        <Select
          disabled={isRunning}
          onValueChange={(val) =>
            controller.patchDraftParams(instanceId, {
              component: val as TrajectoryComponent,
            })
          }
          value={instance.draftParams.component}
        >
          <SelectTrigger aria-label="Magnetization component" density="compact">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="mz">m_z (out-of-plane)</SelectItem>
            <SelectItem value="mx">m_x</SelectItem>
            <SelectItem value="my">m_y</SelectItem>
            <SelectItem value="transverse">Transverse (m ⊥ m₀)</SelectItem>
            <SelectItem value="all">All components (mx, my, mz)</SelectItem>
          </SelectContent>
        </Select>

        <SegmentedControl<TrajectoryFftMethod>
          aria-label="Spatial averaging method"
          columns={2}
          disabled={isRunning}
          onValueChange={(fftMethod) =>
            controller.patchDraftParams(instanceId, { fftMethod })
          }
          options={[
            { value: "coherent_mean", label: "Coherent ⟨m⟩" },
            { value: "incoherent_power", label: "Incoherent ⟨|m̃|²⟩" },
          ]}
          value={instance.draftParams.fftMethod}
        />
      </section>

      {/* Time Window & FFT Method */}
      <section
        aria-label="Time window and FFT method"
        className="flex flex-col gap-fm-1.5 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-2"
      >
        <span className="text-xs font-medium text-fm-primary">
          Time Window &amp; Method
        </span>
        <div className="grid grid-cols-2 gap-fm-1.5">
          <div className="flex flex-col gap-0.5">
            <span className="text-[10px] text-fm-muted">t₀ (s)</span>
            <NumericDraftInput
              allowEmpty
              aria-label="Start time in seconds"
              disabled={isRunning}
              onCommit={(val) =>
                controller.patchDraftParams(instanceId, { tStartS: val })
              }
              placeholder="Auto"
              value={instance.draftParams.tStartS}
            />
          </div>
          <div className="flex flex-col gap-0.5">
            <span className="text-[10px] text-fm-muted">t₁ (s)</span>
            <NumericDraftInput
              allowEmpty
              aria-label="End time in seconds"
              disabled={isRunning}
              onCommit={(val) =>
                controller.patchDraftParams(instanceId, { tEndS: val })
              }
              placeholder="Auto"
              value={instance.draftParams.tEndS}
            />
          </div>
        </div>

        <div className="grid grid-cols-2 gap-fm-1.5">
          <div className="flex flex-col gap-0.5">
            <span className="text-[10px] text-fm-muted">Baseline</span>
            <Select
              disabled={isRunning}
              onValueChange={(val) =>
                controller.patchDraftParams(instanceId, {
                  baseline: val as TrajectoryBaseline,
                })
              }
              value={instance.draftParams.baseline}
            >
              <SelectTrigger aria-label="Baseline removal" density="compact">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="initial">Subtract m(0)</SelectItem>
                <SelectItem value="mean">Subtract temporal mean</SelectItem>
                <SelectItem value="initial_and_mean">m(0) + temporal mean</SelectItem>
                <SelectItem value="raw">Raw (no subtraction)</SelectItem>
              </SelectContent>
            </Select>
          </div>
          <div className="flex flex-col gap-0.5">
            <span className="text-[10px] text-fm-muted">Detrend</span>
            <Select
              disabled={isRunning}
              onValueChange={(val) =>
                controller.patchDraftParams(instanceId, {
                  detrend: val as TrajectoryDetrend,
                })
              }
              value={instance.draftParams.detrend}
            >
              <SelectTrigger aria-label="Detrend mode" density="compact">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="none">None</SelectItem>
                <SelectItem value="mean">Mean</SelectItem>
                <SelectItem value="linear">Linear</SelectItem>
              </SelectContent>
            </Select>
          </div>
        </div>

        <div className="grid grid-cols-2 gap-fm-1.5">
          <div className="flex flex-col gap-0.5">
            <span className="text-[10px] text-fm-muted">Window</span>
            <Select
              disabled={isRunning}
              onValueChange={(val) =>
                controller.patchDraftParams(instanceId, {
                  window: val as TrajectoryWindow,
                })
              }
              value={instance.draftParams.window}
            >
              <SelectTrigger aria-label="Taper window" density="compact">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="hann">Hann</SelectItem>
                <SelectItem value="hamming">Hamming</SelectItem>
                <SelectItem value="blackman_harris">Blackman–Harris</SelectItem>
                <SelectItem value="kaiser">Kaiser</SelectItem>
                <SelectItem value="tukey">Tukey</SelectItem>
                <SelectItem value="flattop">Flat-top</SelectItem>
                <SelectItem value="rect">Rectangular</SelectItem>
              </SelectContent>
            </Select>
          </div>
          <div className="flex flex-col gap-0.5">
            <span className="text-[10px] text-fm-muted">Zero-pad</span>
            <SegmentedControl<`${1 | 2 | 4 | 8}`>
              aria-label="Zero-pad factor"
              columns={4}
              disabled={isRunning}
              onValueChange={(val) =>
                controller.patchDraftParams(instanceId, {
                  zeroPadFactor: Number(val) as 1 | 2 | 4 | 8,
                })
              }
              options={[
                { value: "1", label: "1×" },
                { value: "2", label: "2×" },
                { value: "4", label: "4×" },
                { value: "8", label: "8×" },
              ]}
              value={`${instance.draftParams.zeroPadFactor}`}
            />
          </div>
        </div>

        <div className="flex items-center justify-between text-[11px] text-fm-secondary">
          <span>Zero DC (0 Hz) bin</span>
          <Switch
            aria-label="Zero DC frequency bin"
            checked={instance.draftParams.removeDcBin}
            disabled={isRunning}
            onCheckedChange={(removeDcBin) =>
              controller.patchDraftParams(instanceId, { removeDcBin })
            }
          />
        </div>

        <div className="flex flex-col gap-0.5">
          <span className="text-[10px] text-fm-muted">Analysis compute device</span>
          <SegmentedControl<TrajectoryComputeDevice>
            aria-label="Analysis compute device"
            columns={3}
            disabled={isRunning}
            onValueChange={(computeDevice) =>
              controller.patchDraftParams(instanceId, { computeDevice })
            }
            options={[
              { value: "auto", label: "Auto" },
              { value: "gpu", label: "GPU" },
              { value: "cpu", label: "CPU" },
            ]}
            value={instance.draftParams.computeDevice}
          />
        </div>
      </section>

      {/* Analytical Models Reference Section (f0_scalar marker only — zero auto overlays) */}
      <AnalyticalModelsReferenceSection
        acceptedReferenceQuantities={FFT_SPECTRUM_ACCEPTED_REFERENCE_QUANTITIES}
        catalogManifests={catalogManifests}
        evaluatedResultsByModelId={evaluatedResultsByModelId}
        onCopyModel={(model, quantityKind) => {
          const binding = createCopiedReferenceBinding({
            referenceId: `ref:copy:${model.modelInstanceId}:${Date.now()}`,
            modelInstance: model,
            quantityKind,
          });
          controller.setAnalyticalRefs(instanceId, [
            ...instance.analyticalRefs,
            binding,
          ]);
        }}
        onLinkModel={(model, quantityKind) => {
          const binding = createLinkedReferenceBinding({
            referenceId: `ref:link:${model.modelInstanceId}:${Date.now()}`,
            modelInstance: model,
            quantityKind,
          });
          controller.setAnalyticalRefs(instanceId, [
            ...instance.analyticalRefs,
            binding,
          ]);
        }}
        onPinResult={(model, _quantityKind: AnalyticalQuantityKind, evalResult) => {
          const { binding } = createPinnedReferenceBinding({
            referenceId: `ref:pin:${model.modelInstanceId}:${Date.now()}`,
            label: model.label,
            evaluateResult: evalResult,
          });
          if (binding) {
            controller.setAnalyticalRefs(instanceId, [
              ...instance.analyticalRefs,
              binding,
            ]);
          }
        }}
        onPresentationChange={(refId, patch) =>
          controller.updateReferencePresentation(instanceId, refId, patch)
        }
        onRemoveReference={(refId) =>
          controller.setAnalyticalRefs(
            instanceId,
            instance.analyticalRefs.filter((r) => r.referenceId !== refId),
          )
        }
        projectModels={projectModels}
        references={instance.analyticalRefs}
      />

      {/* Explicit Compute / Cancel / Revert / Copy Python footer */}
      <div className="flex flex-wrap items-center gap-fm-1.5 border-t border-fm-border-subtle pt-fm-2">
        {isRunning ? (
          <Button
            onClick={() => controller.cancelCompute(instanceId)}
            size="sm"
            variant="danger"
          >
            <Square size={12} data-icon="inline-start" aria-hidden="true" />
            Cancel
          </Button>
        ) : (
          <Button
            disabled={!instance.sourcePath.trim()}
            disabledReason={
              !instance.sourcePath.trim()
                ? "Select a trajectory source before running FFT Spectrum."
                : undefined
            }
            onClick={() => void controller.computeInstance(instanceId)}
            size="sm"
            variant="primary"
          >
            <Play size={12} data-icon="inline-start" aria-hidden="true" />
            Compute
          </Button>
        )}
        <Button
          disabled={isRunning || !instance.committedSnapshot}
          onClick={() => controller.revertToCommitted(instanceId)}
          size="sm"
          variant="secondary"
        >
          <RotateCcw size={12} data-icon="inline-start" aria-hidden="true" />
          Revert
        </Button>
        <Button
          onClick={() => void handleCopyPython()}
          size="sm"
          variant="ghost"
        >
          <Code2 size={12} data-icon="inline-start" aria-hidden="true" />
          Copy Python
        </Button>
        {copyFeedback ? (
          <span className="text-[11px] text-fm-success">{copyFeedback}</span>
        ) : null}
      </div>
    </div>
  );
}

export interface FftSpectrumCenterWorkspaceProps {
  readonly instanceId?: string;
  readonly controller?: FftSpectrumController;
  readonly className?: string;
}

/**
 * Stage 1D `FFT Spectrum` Center Workspace.
 *
 * Strict View vs Compute separation (Spec 36 §1 & §5):
 * - Mounting, opening, switching `Spectrum` / `Peaks` tabs, or clicking a peak
 *   performs **0** backend compute calls.
 * - Clicking a peak without a cached spatial mode shows an explicit
 *   `＋ Extract Spatial Mode (Compute)` button triggering **exactly 1** extraction.
 */
export function FftSpectrumCenterWorkspace({
  instanceId = DEFAULT_INSTANCE_ID,
  controller: explicitController,
  className,
}: FftSpectrumCenterWorkspaceProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const derivedRegistry = useDerivedDatasetRegistry();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const controller =
    explicitController ?? getFallbackFftController(kernel?.api ?? undefined, derivedRegistry);

  const instance = useFftInstanceSnapshot(controller, instanceId);

  useEffect(() => {
    if (!controller.getInstance(instanceId)) {
      controller.ensureInstance({
        instanceId,
        source: activeSource,
      });
    }
  }, [activeSource, controller, instanceId]);

  const instanceResult = instance?.result ?? null;
  const displayQuantity = instance?.presentation.displayQuantity ?? "psd";
  const yScale = instance?.presentation.yScale ?? "log";
  const instanceLabel = instance?.label ?? "FFT Spectrum";

  const series = useMemo(
    () => computeFftDisplaySeries(instanceResult, displayQuantity, yScale),
    [displayQuantity, instanceResult, yScale],
  );

  // Extract visible f0_scalar markers from attached analytical references (NEVER fabricating amplitude!)
  const f0MarkersGHz = useMemo(() => {
    if (!instance) return [];
    const markers: { readonly label: string; readonly freqGHz: number }[] = [];
    for (const ref of instance.analyticalRefs) {
      if (!ref.presentation.visible || ref.quantityKind !== "f0_scalar") continue;
      const evalData = ref.pinnedSnapshot?.evaluatedData as
        | { readonly value_si?: number }
        | undefined;
      if (evalData && typeof evalData.value_si === "number" && Number.isFinite(evalData.value_si)) {
        markers.push({
          label: ref.label,
          freqGHz: evalData.value_si * 1e-9,
        });
      }
    }
    return markers;
  }, [instance]);

  const spectrumOptionBuilder = useMemo(
    () =>
      (palette: ResolvedChartThemePalette): EChartsOption =>
        buildFftSpectrumEChartsOption({
          palette,
          series,
          yScale,
          instanceLabel,
          markers: f0MarkersGHz,
        }),
    [f0MarkersGHz, instanceLabel, series, yScale],
  );

  if (!instance) {
    return (
      <div className="flex h-full items-center justify-center p-fm-4 text-xs text-fm-muted">
        Select or add an FFT Spectrum instance.
      </div>
    );
  }

  const selectedPeak =
    instance.peaks.find((p) => p.sampleId === instance.selectedPeakSampleId) ?? null;
  const cachedModeForSelectedPeak = selectedPeak
    ? instance.cachedModesBySampleId[selectedPeak.sampleId] ?? null
    : null;
  const hasCachedModeForCurrentRev =
    cachedModeForSelectedPeak != null &&
    cachedModeForSelectedPeak.resultRevision === instance.resultRevision;

  const modeView = instance.views.find((v) =>
    v.kind === "spatial-mode" && v.viewId === instance.activeViewId &&
    v.outputRevision === String(instance.resultRevision),
  );
  const mode = modeView?.sampleId ? instance.cachedModesBySampleId[modeView.sampleId] : undefined;

  const simProvText = formatSimulationProvenanceSummary(
    instance.result?.simulation_provenance ?? instance.inspectMeta?.simulation_provenance,
  );
  const analysisProvText = formatAnalysisTelemetryProvenance(
    instance.result?.compute_telemetry,
  );

  return (
    <div
      className={cn(
        "flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto bg-fm-app p-fm-3",
        className,
      )}
      data-instance-id={instanceId}
      data-slot="fft-spectrum-center-workspace"
    >
      {/* Header strip: identity, status, target summary, provenance */}
      <div className="flex flex-wrap items-center justify-between gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel px-fm-3 py-fm-2">
        <div className="flex min-w-0 flex-col gap-0.5">
          <div className="flex flex-wrap items-center gap-fm-1.5">
            <AudioWaveform size={15} className="text-fm-accent" aria-hidden="true" />
            <h2 className="text-sm font-medium text-fm-primary">{instance.label}</h2>
            <Badge
              variant={
                instance.status === "ready"
                  ? "success"
                  : instance.status === "stale"
                    ? "warning"
                    : instance.status === "failed"
                      ? "danger"
                      : "secondary"
              }
            >
              {instance.status === "ready"
                ? "Ready"
                : instance.status === "stale"
                  ? "Stale"
                  : instance.status === "running"
                    ? "Running"
                    : instance.status === "failed"
                      ? "Failed"
                      : "Draft"}
            </Badge>
            {series.isUncalibrated && instance.result ? (
              <Badge variant="secondary">Uncalibrated FFT (not χ(f))</Badge>
            ) : null}
          </div>
          <span className="text-[11px] text-fm-secondary">
            Target: {formatTargetScopeSummary(instance.targetScope, instance.inspectMeta?.target_catalog)}
            {instance.result?.resolved_target
              ? ` · ${instance.result.resolved_target.active_sample_count.toLocaleString()} / ${instance.result.resolved_target.total_sample_count.toLocaleString()} active cells/nodes (${formatWeightRuleLabel(instance.result.resolved_target.weighting_rule)})`
              : ""}
          </span>
        </div>

        <div className="flex flex-wrap items-center gap-fm-1.5">
          {instance.status === "running" ? (
            <Button
              onClick={() => controller.cancelCompute(instanceId)}
              size="sm"
              variant="danger"
            >
              <Square size={12} data-icon="inline-start" aria-hidden="true" />
              Cancel
            </Button>
          ) : (
            <Button
              disabled={!instance.sourcePath.trim()}
              onClick={() => void controller.computeInstance(instanceId)}
              size="sm"
              variant="primary"
            >
              <Play size={12} data-icon="inline-start" aria-hidden="true" />
              Compute
            </Button>
          )}
        </div>
      </div>

      {/* Explicit simulation vs analysis execution provenance bar */}
      {simProvText || analysisProvText ? (
        <div className="flex flex-wrap items-center gap-fm-3 rounded-fm-input border border-fm-border-subtle bg-fm-field px-fm-2.5 py-fm-1.5 text-[11px]">
          {simProvText ? (
            <span className="flex items-center gap-1 text-fm-secondary">
              <Layers size={12} aria-hidden="true" />
              Simulation: <strong className="font-fm-mono text-fm-primary">{simProvText}</strong>
            </span>
          ) : null}
          {analysisProvText ? (
            <span className="flex items-center gap-1 text-fm-secondary">
              <Cpu size={12} aria-hidden="true" />
              Analysis: <strong className="font-fm-mono text-fm-primary">{analysisProvText}</strong>
            </span>
          ) : null}
        </div>
      ) : null}

      {/* Stale / Error notices */}
      {instance.staleReason && instance.status === "stale" ? (
        <div className="flex items-center gap-2 rounded-fm-input border border-fm-warning/40 bg-fm-warning/10 px-fm-2.5 py-fm-1.5 text-xs text-fm-warning">
          <AlertTriangle size={14} aria-hidden="true" />
          <span>{instance.staleReason}</span>
        </div>
      ) : null}

      {instance.lastError ? (
        <div
          className="flex items-center gap-2 rounded-fm-input border border-fm-danger/40 bg-fm-danger/10 px-fm-2.5 py-fm-1.5 text-xs text-fm-danger"
          role="alert"
        >
          <AlertTriangle size={14} aria-hidden="true" />
          <span>{instance.lastError}</span>
        </div>
      ) : null}

      {/* Draft empty state (ZERO auto-compute!) */}
      {!instance.result ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-fm-2 rounded-fm-card border border-dashed border-fm-border-subtle bg-fm-panel p-fm-6 text-center">
          <Activity size={24} className="text-fm-muted" aria-hidden="true" />
          <p className="text-sm font-medium text-fm-primary">
            Ready to compute FFT Spectrum
          </p>
          <p className="max-w-md text-xs text-fm-secondary">
            Configure Target scope, time window, and FFT parameters in the Inspector, then
            click Compute. Opening or switching views never runs computations automatically.
          </p>
          <Button
            disabled={!instance.sourcePath.trim() || instance.status === "running"}
            onClick={() => void controller.computeInstance(instanceId)}
            size="sm"
            variant="primary"
          >
            <Play size={12} data-icon="inline-start" aria-hidden="true" />
            Compute FFT Spectrum
          </Button>
        </div>
      ) : (
        <Tabs
          onValueChange={(viewId) => controller.selectView(instanceId, viewId)}
          value={instance.activeViewId}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <TabsList presentation="segmented">
              <TabsTrigger value="spectrum">Spectrum</TabsTrigger>
              <TabsTrigger value="peaks">
                Peaks ({instance.peaks.length})
              </TabsTrigger>
              {modeView && <TabsTrigger value={modeView.viewId}>{modeView.label}</TabsTrigger>}
            </TabsList>

            <div className={cn("flex flex-wrap items-center gap-fm-1.5", modeView && "hidden")}>
              <SegmentedControl<FftDisplayQuantity>
                aria-label="Spectrum display quantity"
                className="w-56"
                columns={3}
                onValueChange={(displayQuantity) =>
                  controller.updatePresentation(instanceId, { displayQuantity })
                }
                options={[
                  { value: "psd", label: "PSD" },
                  { value: "amplitude", label: "|m̃|" },
                  { value: "power", label: "Power" },
                ]}
                value={instance.presentation.displayQuantity}
              />
              <SegmentedControl<"linear" | "log">
                aria-label="Y axis scale"
                className="w-32"
                columns={2}
                onValueChange={(yScale) =>
                  controller.updatePresentation(instanceId, { yScale })
                }
                options={[
                  { value: "log", label: "Log" },
                  { value: "linear", label: "Linear" },
                ]}
                value={instance.presentation.yScale ?? "log"}
              />
            </div>
          </div>

          <TabsContent className="mt-fm-2" value="spectrum">
            <div className="h-[340px] w-full rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-2">
              <ScientificEChart
                ariaLabel={`${instance.label} spectrum chart`}
                optionBuilder={spectrumOptionBuilder}
              />
            </div>
          </TabsContent>

          <TabsContent className="mt-fm-2 flex flex-col gap-fm-2" value="peaks">
            <div className="overflow-x-auto rounded-fm-card border border-fm-border-subtle bg-fm-panel">
              <table className="w-full border-collapse text-left text-xs">
                <thead>
                  <tr className="border-b border-fm-border-subtle text-[11px] text-fm-secondary">
                    <th className="px-fm-2.5 py-fm-1.5 font-medium">Frequency (GHz)</th>
                    <th className="px-fm-2.5 py-fm-1.5 font-medium">Power</th>
                    <th className="px-fm-2.5 py-fm-1.5 font-medium">FWHM (GHz)</th>
                    <th className="px-fm-2.5 py-fm-1.5 font-medium">Q factor</th>
                    <th className="px-fm-2.5 py-fm-1.5 font-medium">Spatial mode</th>
                  </tr>
                </thead>
                <tbody>
                  {instance.peaks.map((peak) => {
                    const isSelected = peak.sampleId === instance.selectedPeakSampleId;
                    const cachedMode = instance.cachedModesBySampleId[peak.sampleId];
                    const hasCached =
                      cachedMode != null &&
                      cachedMode.resultRevision === instance.resultRevision;
                    return (
                      <tr
                        className={cn(
                          "cursor-pointer border-b border-fm-border-subtle/50 transition-colors last:border-b-0",
                          isSelected
                            ? "bg-fm-raised-selection text-fm-primary"
                            : "hover:bg-fm-field",
                        )}
                        data-peak-sample-id={peak.sampleId}
                        key={peak.sampleId}
                        onClick={() => controller.selectPeak(instanceId, peak.sampleId)}
                      >
                        <td className="px-fm-2.5 py-fm-1.5 font-fm-mono">
                          {(peak.frequencyHz * 1e-9).toFixed(3)}
                        </td>
                        <td className="px-fm-2.5 py-fm-1.5 font-fm-mono">
                          {peak.power.toExponential(2)}
                        </td>
                        <td className="px-fm-2.5 py-fm-1.5 font-fm-mono">
                          {peak.fwhmHz != null ? (peak.fwhmHz * 1e-9).toFixed(3) : "—"}
                        </td>
                        <td className="px-fm-2.5 py-fm-1.5 font-fm-mono">
                          {peak.qFactor != null ? peak.qFactor.toFixed(1) : "—"}
                        </td>
                        <td className="px-fm-2.5 py-fm-1.5">
                          <Badge variant={hasCached ? "success" : "secondary"}>
                            {hasCached ? "Cached" : "Not extracted"}
                          </Badge>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>

            {/* Selected peak explicit Spatial Mode extraction CTA (ZERO auto-extract on click!) */}
            {selectedPeak ? (
              <div
                className="flex flex-wrap items-center justify-between gap-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel px-fm-3 py-fm-2"
                data-slot="fft-peak-mode-panel"
              >
                <div className="flex flex-col gap-0.5">
                  <span className="text-xs font-medium text-fm-primary">
                    Selected peak: {(selectedPeak.frequencyHz * 1e-9).toFixed(3)} GHz
                  </span>
                  <span className="font-fm-mono text-[11px] text-fm-muted">
                    ID: {selectedPeak.sampleId}
                  </span>
                </div>

                {hasCachedModeForCurrentRev ? (
                  <div className="flex items-center gap-fm-1.5">
                    <Badge variant="success">
                      Mode field ready (rev {instance.resultRevision})
                    </Badge>
                    <Button
                      onClick={() =>
                        controller.selectView(instanceId, `mode:${selectedPeak.sampleId}`)
                      }
                      size="sm"
                      variant="secondary"
                    >
                      Open cached Mode · {(selectedPeak.frequencyHz * 1e-9).toFixed(2)} GHz
                    </Button>
                  </div>
                ) : (
                  <Button
                    disabled={instance.extractingPeakSampleId != null || instance.status !== "ready" || !!instance.result.synthetic_fallback}
                    onClick={() =>
                      void controller.extractSpatialModeForPeak(
                        instanceId,
                        selectedPeak.sampleId,
                      )
                    }
                    size="sm"
                    variant="primary"
                  >
                    <Sparkles size={12} data-icon="inline-start" aria-hidden="true" />
                    {instance.extractingPeakSampleId === selectedPeak.sampleId
                      ? "Extracting Spatial Mode…"
                      : "＋ Extract Spatial Mode (Compute)"}
                  </Button>
                )}
              </div>
            ) : null}

            {instance.modeExtractionError ? (
              <div className="rounded-fm-input border border-fm-danger/40 bg-fm-danger/10 px-fm-2.5 py-fm-1.5 text-xs text-fm-danger" role="alert">
                {instance.modeExtractionError}
              </div>
            ) : null}
          </TabsContent>
          {modeView && (
            <TabsContent value={modeView.viewId} className="mt-fm-2">
              <FftSpatialModeView
                view={modeView}
                sourceId={instance.source?.id ?? instance.instanceId}
                payload={mode?.femMode ?? mode?.modeVolume3D ?? mode?.modeSlice2D}
              />
            </TabsContent>
          )}
        </Tabs>
      )}
    </div>
  );
}

export function FftSpectrumLeftPanel(): JSX.Element {
  return (
    <div className="p-fm-3 text-xs text-fm-secondary">
      FFT Spectrum instances are managed directly in Analyze Tree.
    </div>
  );
}

export interface WorkspaceBoundFftSpectrumCenterProps {
  readonly instanceId?: string;
  readonly client?: TrajectoryPostprocessingClient;
  readonly className?: string;
}

/**
 * Live Analyze Studio FFT Spectrum workspace bound directly to
 * `kernel.analyzeWorkspace` (`AnalyzeWorkspaceStore`), `kernel.derivedDatasets`
 * (`DerivedDatasetRegistry`), and `ControlRoomApi` (`runTrajectoryPipeline`).
 *
 * - Keeps every `instanceId` (e.g. `FFT · Full` vs `FFT · Free Layer`) strictly isolated.
 * - Switching `Spectrum` / `Peaks` tabs or clicking peaks executes **0** compute calls.
 * - Clicking `Compute` or `＋ Extract Spatial Mode (Compute)` executes **exactly 1** backend call.
 * - Renders live `Link` / `Copy` / `Pin` `f0_scalar` markers and reflects `Stale` status immediately.
 */
export function WorkspaceBoundFftSpectrumCenter({
  instanceId,
  client: injectedClient,
  className,
}: WorkspaceBoundFftSpectrumCenterProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const workspace = useAnalyzeWorkspaceStore(kernel?.analyzeWorkspace);
  const derivedRegistry = useDerivedDatasetRegistry(kernel?.derivedDatasets);
  const analysisContext = useAnalysisContextStore(kernel?.analysisContext);
  const workspaceState = useAnalyzeWorkspaceSelector((s) => s, { store: workspace });

  const registryRevision = useSyncExternalStore(
    useCallback((cb) => derivedRegistry.subscribe(cb), [derivedRegistry]),
    useCallback(() => derivedRegistry.getRevision(), [derivedRegistry]),
    () => 0,
  );

  const resolvedId =
    instanceId ??
    (workspaceState.selection.kind === "analysis-instance"
      ? workspaceState.selection.instanceId
      : undefined);

  const workspaceInstance: AnalysisInstance | null = useMemo(
    () =>
      resolvedId
        ? (workspaceState.instances.find((item) => item.instanceId === resolvedId) ?? null)
        : null,
    [resolvedId, workspaceState.instances],
  );

  const [selectedPeakSampleId, setSelectedPeakSampleId] = useState<string | null>(null);
  const [displayQuantity, setDisplayQuantity] = useState<FftDisplayQuantity>("psd");
  const [extractingPeakId, setExtractingPeakId] = useState<string | null>(null);
  const [modeExtractError, setModeExtractError] = useState<string | null>(null);
  const [localError, setLocalError] = useState<string | null>(null);
  const [abortController, setAbortController] = useState<AbortController | null>(null);
  const instanceSourceId = workspaceInstance?.sourceId ?? null;
  const instanceDraftParams = workspaceInstance?.draftParams ?? null;

  const source = useMemo(
    () =>
      instanceSourceId
        ? (workspaceState.sources.find((s) => s.id === instanceSourceId) ?? null)
        : null,
    [instanceSourceId, workspaceState.sources],
  );

  const sourceInspection = instanceSourceId
    ? (workspaceState.sourceInspections[instanceSourceId] ?? null)
    : null;

  const targetCatalog: TrajectoryTargetCatalogWire | null =
    sourceInspection?.targetCatalog ??
    sourceInspection?.trajectoryInspect?.target_catalog ??
    null;

  const inspectedTrajectoryPath = sourceInspection?.trajectoryPath ?? null;

  const sourcePath = useMemo(
    () => resolveSourcePathForFft(source, instanceDraftParams, inspectedTrajectoryPath),
    [inspectedTrajectoryPath, instanceDraftParams, source],
  );

  const draftParams = useMemo(
    () => normalizeFftDraftParams(instanceDraftParams),
    [instanceDraftParams],
  );

  // Resolve only the committed parent and its own children. Another FFT can share a cache key.
  const sourceRevision = instanceSourceId
    ? workspaceState.sourceRevisions[instanceSourceId] ?? workspaceInstance?.sourceRevision ?? null
    : null;
  const snapshot = workspaceInstance?.committedSnapshot;
  const sourceChanged = !snapshot || snapshot.sourceId !== instanceSourceId ||
    snapshot.sourceRevision !== sourceRevision || snapshot.resultRevision !== workspaceInstance?.resultRevision ||
    snapshot.resultDatasetId !== workspaceInstance?.resultDatasetId;
  const spectrum = useMemo(() => {
    if (!workspaceInstance?.resultDatasetId || !registryRevision) return null;
    const dataset = derivedRegistry.get(workspaceInstance.resultDatasetId);
    return dataset?.producerInstanceId === workspaceInstance.instanceId &&
      dataset.outputId === "spectrum" && dataset.outputRevision === workspaceInstance.resultRevision &&
      dataset.recipe.kind === "single-trajectory" ? dataset : null;
  }, [derivedRegistry, registryRevision, workspaceInstance]);

  const result = spectrum
    ? derivedRegistry.getPayload<TrajectoryPostprocessResultWithTarget>(spectrum.payloadLeaseId) ?? null
    : null;
  const modeDatasets = useMemo(() => {
    const cached = new Map<string, DerivedDataset>();
    if (!workspaceInstance || !spectrum || sourceChanged || !registryRevision) return cached;
    for (const view of workspaceInstance.views) {
      if (view.kind !== "spatial-mode" || !view.sampleId || !view.datasetId ||
          view.outputRevision !== String(workspaceInstance.resultRevision)) continue;
      const child = derivedRegistry.get(view.datasetId);
      if (child?.datasetKind === "fft_spatial_mode" && child.producerInstanceId === workspaceInstance.instanceId &&
          child.outputId === view.viewId && child.outputRevision === workspaceInstance.resultRevision &&
          child.parentSourceId === spectrum.parentSourceId && !child.isSynthetic && child.hasSpatialModeSlice &&
          child.recipe.spec.focus_frequency_hz === view.frequencyHz &&
          child.parentInputs?.some((ref) => ref.kind === "instance_output" &&
            ref.id === spectrum.id && ref.revision === view.outputRevision) &&
          derivedRegistry.hasPayload(child.payloadLeaseId)) {
        cached.set(view.sampleId, child);
      }
    }
    return cached;
  }, [derivedRegistry, registryRevision, sourceChanged, spectrum, workspaceInstance]);

  useEffect(() => {
    const selection = workspaceState.selection;
    if (selection.kind !== "analysis-instance" || selection.instanceId !== workspaceInstance?.instanceId) return;
    const field = analysisContext.get().activeResultFieldRef;
    if (field?.id.startsWith("trajectory-mode-slice:fft:") &&
        !Array.from(modeDatasets.values()).some((dataset) => dataset.id === field.datasetId)) {
      analysisContext.setActiveResultFieldRef(null);
    }
  }, [analysisContext, modeDatasets, workspaceInstance, workspaceState.selection]);

  const peaks = useMemo(() => extractStableFftPeaks(result), [result]);
  const effectiveSelectedPeakId =
    selectedPeakSampleId && peaks.some((p) => p.sampleId === selectedPeakSampleId)
      ? selectedPeakSampleId
      : (peaks[0]?.sampleId ?? null);

  const yScale = workspaceInstance?.presentation.yScale ?? "log";
  const instanceLabel = workspaceInstance?.label ?? "FFT Spectrum";

  const series = useMemo(
    () => computeFftDisplaySeries(result, displayQuantity, yScale),
    [displayQuantity, result, yScale],
  );

  // Resolve live `f0_scalar` markers across `link`, `copy`, and `pin` references (NEVER faking amplitude!)
  const f0Markers = useMemo(() => {
    if (!workspaceInstance || !registryRevision) return [];
    const markers: {
      readonly referenceId: string;
      readonly label: string;
      readonly freqGHz: number;
      readonly stale: boolean;
      readonly bindingMode: string;
    }[] = [];

    for (const ref of workspaceInstance.analyticalRefs) {
      if (!ref.presentation.visible || ref.quantityKind !== "f0_scalar") continue;
      let freqHz: number | null = null;
      let isStale = ref.status === "stale";

      if (ref.bindingMode === "pin") {
        const evalData = ref.pinnedSnapshot?.evaluatedData as
          | { readonly value_si?: number }
          | undefined;
        if (evalData && typeof evalData.value_si === "number" && Number.isFinite(evalData.value_si)) {
          freqHz = evalData.value_si;
        }
        isStale = false;
      } else if (ref.bindingMode === "link" && ref.targetModelInstanceId) {
        const model = workspaceState.analyticalModels.find(
          (m) => m.modelInstanceId === ref.targetModelInstanceId,
        );
        if (model?.status === "stale") isStale = true;
        const evalPayload = model?.resultDatasetId
          ? derivedRegistry.getPayloadForDataset<EvaluateResultDto>(model.resultDatasetId)
          : ref.evaluatedDatasetId
            ? derivedRegistry.getPayloadForDataset<EvaluateResultDto>(ref.evaluatedDatasetId)
            : undefined;
        if (evalPayload?.payload.kind === "scalar" && Number.isFinite(evalPayload.payload.value_si)) {
          freqHz = evalPayload.payload.value_si;
        }
      } else if (ref.bindingMode === "copy" && ref.evaluatedDatasetId) {
        const evalPayload = derivedRegistry.getPayloadForDataset<EvaluateResultDto>(
          ref.evaluatedDatasetId,
        );
        if (evalPayload?.payload.kind === "scalar" && Number.isFinite(evalPayload.payload.value_si)) {
          freqHz = evalPayload.payload.value_si;
        }
      }

      if (freqHz !== null) {
        markers.push({
          referenceId: ref.referenceId,
          label: ref.label,
          freqGHz: freqHz / 1e9,
          stale: isStale,
          bindingMode: ref.bindingMode,
        });
      }
    }
    return markers;
  }, [derivedRegistry, registryRevision, workspaceInstance, workspaceState.analyticalModels]);

  const spectrumOptionBuilder = useMemo(
    () =>
      (palette: ResolvedChartThemePalette): EChartsOption =>
        buildFftSpectrumEChartsOption({
          palette,
          series,
          yScale,
          instanceLabel,
          markers: f0Markers,
        }),
    [f0Markers, instanceLabel, series, yScale],
  );

  // If no matching workspace instance is present (e.g. legacy standalone mount), delegate cleanly
  if (!workspaceInstance) {
    return (
      <FftSpectrumCenterWorkspace className={className} instanceId={resolvedId} />
    );
  }

  const createClient = () =>
    injectedClient ??
    createTrajectoryPostprocessingClient({
      ...(kernel?.api ? { api: kernel.api } : {}),
      sessionless: source?.kind !== "active-study",
      fallbackToLocal: false,
    });

  const handleCompute = async (): Promise<void> => {
    setLocalError(null);
    if ((instanceDraftParams?.window ?? instanceDraftParams?.windowFunction) === "blackman") {
      setLocalError("The previous Blackman window is unsupported. Choose a supported window in the Inspector before computing.");
      return;
    }
    if (!sourcePath.trim()) {
      workspace.markInstanceFailed(workspaceInstance.instanceId, {
        error: "Select a trajectory source before running FFT Spectrum.",
      });
      return;
    }

    const validation = validateTargetScope(
      workspaceInstance.targetScope,
      targetCatalog,
      "temporal_fft",
      sourceInspection?.isFemNodalTrajectory ? "fem_nodal" : undefined,
    );
    if (!validation.valid) {
      const msg = validation.issues[0]?.message ?? "Invalid target scope.";
      setLocalError(msg);
      workspace.markInstanceFailed(workspaceInstance.instanceId, { error: msg });
      return;
    }

    if (abortController && !abortController.signal.aborted) {
      abortController.abort("Superseded by new Compute");
    }
    const ctrl = new AbortController();
    setAbortController(ctrl);

    const attemptId = `fft:${workspaceInstance.instanceId}:${Date.now()}`;
    if (instanceSourceId && sourceRevision && sourceRevision !== workspaceInstance.sourceRevision) {
      workspace.changeInstanceSource(workspaceInstance.instanceId, instanceSourceId, sourceRevision);
    }
    workspace.beginInstanceCompute(workspaceInstance.instanceId, {
      attemptId,
      operation: "temporal_fft",
    });

    const inspectMeta =
      sourceInspection?.trajectoryInspect ??
      (targetCatalog
        ? ({
            target_catalog: targetCatalog,
            axis_order: sourceInspection?.isFemNodalTrajectory ? "fem_nodal" : undefined,
          } as Parameters<typeof buildFftSpectrumPipelineSpec>[0]["inspectMeta"])
        : null);

    const spec = buildFftSpectrumPipelineSpec({
      sourcePath,
      draftParams,
      targetScope: workspaceInstance.targetScope,
      inspectMeta,
      focusFrequencyHz: null,
    });

    try {
      const client = createClient();
      const computed = (await client.runTrajectoryPipeline(spec, {
        signal: ctrl.signal,
      })) as TrajectoryPostprocessResultWithTarget;

      const current = workspace.get().instances.find((i) => i.instanceId === workspaceInstance.instanceId);
      if (ctrl.signal.aborted || current?.activeAttempt?.attemptId !== attemptId) return;

      const nextRevision = workspaceInstance.resultRevision + 1;
      const derivedId = `derived:${workspaceInstance.instanceId}:${computed.cache_key}:r${nextRevision}`;
      derivedRegistry.register({
        id: derivedId,
        payloadLeaseId: `lease:${derivedId}`,
        cacheKey: computed.cache_key,
        label: `${workspaceInstance.label} (${formatTargetScopeSummary(workspaceInstance.targetScope, targetCatalog)})`,
        parentSourceId: workspaceInstance.sourceId ?? `standalone-file:${sourcePath}`,
        parentSourceKind: source?.kind ?? "standalone-file",
        producerInstanceId: workspaceInstance.instanceId,
        outputId: "spectrum",
        outputRevision: nextRevision,
        datasetKind: "fmr_spectrum",
        compatibleModules: ["analysis.fft-spectrum", "analysis.comparison", "analysis.resonance"],
        recipe: { kind: "single-trajectory", spec },
        hasSpatialModeSlice: Boolean(computed.mode_slice_2d),
        persistedArtifactPath: computed.persisted_artifact_path,
        isSynthetic: Boolean(computed.synthetic_fallback),
        payload: computed,
      });

      const views = buildDefaultFftViews(nextRevision, derivedId, {});
      workspace.markInstanceComputed(workspaceInstance.instanceId, {
        attemptId,
        resultDatasetId: derivedId,
        views,
        activeViewId: workspaceInstance.activeViewId === "peaks" ? "peaks" : "spectrum",
      });
      const selection = workspace.get().selection;
      if (selection.kind === "analysis-instance" && selection.instanceId === current.instanceId &&
          selection.viewId?.startsWith("mode:")) {
        workspace.selectInstanceView(current.instanceId, "spectrum");
      }
      setModeExtractError(null);
    } catch (error) {
      if (ctrl.signal.aborted) return;
      const msg = error instanceof Error ? error.message : String(error);
      setLocalError(msg);
      workspace.markInstanceFailed(workspaceInstance.instanceId, {
        attemptId,
        error: msg,
      });
    } finally {
      setAbortController((prev) => (prev === ctrl ? null : prev));
    }
  };

  const handleCancel = (): void => {
    if (abortController && !abortController.signal.aborted) {
      abortController.abort("Cancelled by user");
    }
    setAbortController(null);
    workspace.cancelInstanceCompute(
      workspaceInstance.instanceId,
      workspaceInstance.activeAttempt?.attemptId,
    );
  };

  const extractionDisabledReason = result?.synthetic_fallback || spectrum?.isSynthetic
    ? "Spatial extraction requires a measured or simulated trajectory."
    : sourceChanged || !snapshot || workspaceInstance.status !== "ready"
      ? "Compute the current FFT Spectrum before extracting a spatial mode."
      : undefined;

  const handleExtractSpatialMode = async (peakSampleId: string): Promise<void> => {
    const peak = peaks.find((p) => p.sampleId === peakSampleId);
    if (!result || !peak || !spectrum || !snapshot || extractingPeakId || extractionDisabledReason) return;
    if (modeDatasets.has(peakSampleId)) {
      workspace.selectInstanceView(workspaceInstance.instanceId, `mode:${peakSampleId}`);
      return;
    }

    // Reuse the exact input path, target and sampling of the committed FFT, never the latest draft.
    const spec = {
      ...spectrum.recipe.spec,
      focus_frequency_hz: peak.frequencyHz,
      focus_frequencies_hz: [],
      extract_mode_3d: normalizeFftDraftParams(snapshot.params).extractMode3d,
    };
    const { instanceId: producerId, resultRevision } = workspaceInstance;
    const generation = workspace.getResetGeneration();
    const { selection, documentOwnerKey } = workspace.get();
    const isCurrent = () => {
      const current = workspace.get();
      const producer = current.instances.find((item) => item.instanceId === producerId);
      return generation === workspace.getResetGeneration() && current.documentOwnerKey === documentOwnerKey &&
        producer?.status === "ready" && producer.resultRevision === resultRevision &&
        producer.resultDatasetId === spectrum.id && producer.sourceId === snapshot.sourceId &&
        (!producer.sourceId || (current.sourceRevisions[producer.sourceId] ?? producer.sourceRevision) === sourceRevision) &&
        derivedRegistry.get(spectrum.id) === spectrum;
    };
    setExtractingPeakId(peakSampleId);
    setModeExtractError(null);
    try {
      const isFemNodal = Boolean(result.fem_nodal) ||
        isFemNodalCatalog(targetCatalog, sourceInspection?.isFemNodalTrajectory ? "fem_nodal" : undefined);
      const mode = await extractFftSpatialField(createClient(), spec, peak, resultRevision, isFemNodal);
      if (!isCurrent()) return;

      const id = `${spectrum.id}:mode:${peakSampleId}`;
      const view = buildFftSpatialModeView(mode, id);
      const child = derivedRegistry.register({
        id,
        ownerKey: spectrum.ownerKey,
        payloadLeaseId: `lease:${id}`,
        cacheKey: `${spectrum.cacheKey}:mode:${peakSampleId}`,
        label: `${workspaceInstance.label} · ${view.label}`,
        parentSourceId: spectrum.parentSourceId,
        parentSourceKind: spectrum.parentSourceKind,
        parentInputs: [{
          kind: "instance_output", id: spectrum.id, outputId: "spectrum", revision: String(resultRevision),
        }],
        producerInstanceId: producerId,
        outputId: view.viewId,
        outputRevision: resultRevision,
        datasetKind: "fft_spatial_mode",
        compatibleModules: ["analysis.fft-spectrum"],
        recipe: { kind: "single-trajectory", spec },
        hasSpatialModeSlice: true,
        payload: mode.femMode ?? mode.modeVolume3D ?? mode.modeSlice2D,
      });
      if (!derivedRegistry.hasPayload(child.payloadLeaseId)) {
        derivedRegistry.remove(id);
        throw new Error("The spatial field does not fit in the results cache. Reduce the target region and retry.");
      }
      if (!workspace.publishInstanceResultView(producerId, spectrum.id, view, workspace.get().selection === selection)) {
        derivedRegistry.remove(id);
      }
    } catch (error) {
      if (isCurrent()) setModeExtractError(error instanceof Error ? error.message : String(error));
    } finally {
      setExtractingPeakId(null);
    }
  };

  const selectedPeak = peaks.find((p) => p.sampleId === effectiveSelectedPeakId) ?? null;
  const hasCachedModeForCurrentRev = selectedPeak != null && modeDatasets.has(selectedPeak.sampleId);
  const modeView = workspaceInstance.views.find((v) =>
    v.kind === "spatial-mode" && v.viewId === workspaceInstance.activeViewId,
  );
  const modeDataset = modeView?.sampleId ? modeDatasets.get(modeView.sampleId) : null;
  const missingField = modeView != null && !modeDataset;

  const simProvText = formatSimulationProvenanceSummary(
    result?.simulation_provenance ??
      sourceInspection?.simulationProvenance ??
      sourceInspection?.trajectoryInspect?.simulation_provenance,
  );
  const analysisProvText = formatAnalysisTelemetryProvenance(result?.compute_telemetry);
  const activeTabValue = modeView?.viewId ?? (workspaceInstance.activeViewId === "peaks" ? "peaks" : "spectrum");

  return (
    <div
      className={cn(
        "flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto bg-fm-app p-fm-3",
        className,
      )}
      data-instance-id={workspaceInstance.instanceId}
      data-slot="fft-spectrum-center-workspace"
    >
      {/* Header strip */}
      <div className="flex flex-wrap items-center justify-between gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel px-fm-3 py-fm-2">
        <div className="flex min-w-0 flex-col gap-0.5">
          <div className="flex flex-wrap items-center gap-fm-1.5">
            <AudioWaveform size={15} className="text-fm-accent" aria-hidden="true" />
            <h2 className="text-sm font-medium text-fm-primary">
              {workspaceInstance.label}
            </h2>
            <Badge
              variant={
                missingField ? "warning" : workspaceInstance.status === "ready"
                  ? "success"
                  : workspaceInstance.status === "stale"
                    ? "warning"
                    : workspaceInstance.status === "failed"
                      ? "danger"
                      : "secondary"
              }
            >
              {missingField ? "Field unavailable" : workspaceInstance.status === "ready"
                ? "Ready"
                : workspaceInstance.status === "stale"
                  ? "Stale"
                  : workspaceInstance.status === "running"
                    ? "Running"
                    : workspaceInstance.status === "failed"
                      ? "Failed"
                      : "Draft"}
            </Badge>
            {series.isUncalibrated && result ? (
              <Badge variant="secondary">Uncalibrated FFT (not χ(f))</Badge>
            ) : null}
          </div>
          <span className="text-[11px] text-fm-secondary">
            Target: {formatTargetScopeSummary(workspaceInstance.targetScope, targetCatalog)}
            {result?.resolved_target
              ? ` · ${result.resolved_target.active_sample_count.toLocaleString()} / ${result.resolved_target.total_sample_count.toLocaleString()} active cells/nodes (${formatWeightRuleLabel(result.resolved_target.weighting_rule)})`
              : ""}
          </span>
        </div>

        <div className="flex flex-wrap items-center gap-fm-1.5">
          {workspaceInstance.status === "running" ? (
            <Button onClick={handleCancel} size="sm" variant="danger">
              <Square size={12} data-icon="inline-start" aria-hidden="true" />
              Cancel
            </Button>
          ) : (
            <Button
              disabled={!sourcePath.trim()}
              disabledReason={
                !sourcePath.trim()
                  ? "Select a trajectory data source before Compute."
                  : undefined
              }
              onClick={() => void handleCompute()}
              size="sm"
              variant="primary"
            >
              <Play size={12} data-icon="inline-start" aria-hidden="true" />
              Compute
            </Button>
          )}
        </div>
      </div>

      {/* Live linked/copied/pinned f0_scalar marker badges */}
      {f0Markers.length > 0 ? (
        <div className="flex flex-wrap items-center gap-1.5" data-slot="fft-analytical-markers">
          {f0Markers.map((m) => (
            <Badge key={m.referenceId} variant={m.stale ? "warning" : "accent"}>
              {m.label} ({m.bindingMode}): {m.freqGHz.toFixed(3)} GHz
              {m.stale ? " · Stale" : ""}
            </Badge>
          ))}
        </div>
      ) : null}

      {simProvText || analysisProvText ? (
        <div className="flex flex-wrap items-center gap-fm-3 rounded-fm-input border border-fm-border-subtle bg-fm-field px-fm-2.5 py-fm-1.5 text-[11px]">
          {simProvText ? (
            <span className="flex items-center gap-1 text-fm-secondary">
              <Layers size={12} aria-hidden="true" />
              Simulation: <strong className="font-fm-mono text-fm-primary">{simProvText}</strong>
            </span>
          ) : null}
          {analysisProvText ? (
            <span className="flex items-center gap-1 text-fm-secondary">
              <Cpu size={12} aria-hidden="true" />
              Analysis: <strong className="font-fm-mono text-fm-primary">{analysisProvText}</strong>
            </span>
          ) : null}
        </div>
      ) : null}

      {workspaceInstance.staleReason && workspaceInstance.status === "stale" ? (
        <div className="flex items-center gap-2 rounded-fm-input border border-fm-warning/40 bg-fm-warning/10 px-fm-2.5 py-fm-1.5 text-xs text-fm-warning">
          <AlertTriangle size={14} aria-hidden="true" />
          <span>{workspaceInstance.staleReason}</span>
        </div>
      ) : null}

      {localError || workspaceInstance.lastError ? (
        <div
          className="flex items-center gap-2 rounded-fm-input border border-fm-danger/40 bg-fm-danger/10 px-fm-2.5 py-fm-1.5 text-xs text-fm-danger"
          role="alert"
        >
          <AlertTriangle size={14} aria-hidden="true" />
          <span>{localError ?? workspaceInstance.lastError}</span>
        </div>
      ) : null}

      {!result && !modeView ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-fm-2 rounded-fm-card border border-dashed border-fm-border-subtle bg-fm-panel p-fm-6 text-center">
          <Activity size={24} className="text-fm-muted" aria-hidden="true" />
          <p className="text-sm font-medium text-fm-primary">
            Ready to compute {workspaceInstance.label}
          </p>
          <p className="max-w-md text-xs text-fm-secondary">
            Configure Target scope, time window, and FFT parameters in the Inspector, then
            click Compute. Opening or switching views never runs computations automatically.
          </p>
          <Button
            disabled={!sourcePath.trim() || workspaceInstance.status === "running"}
            onClick={() => void handleCompute()}
            size="sm"
            variant="primary"
          >
            <Play size={12} data-icon="inline-start" aria-hidden="true" />
            Compute FFT Spectrum
          </Button>
        </div>
      ) : (
        <Tabs
          onValueChange={(viewId) => {
            if (modeView?.sampleId && viewId === "peaks") setSelectedPeakSampleId(modeView.sampleId);
            workspace.selectInstanceView(workspaceInstance.instanceId, viewId);
          }}
          value={activeTabValue}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <TabsList presentation="segmented">
              <TabsTrigger value="spectrum">Spectrum</TabsTrigger>
              <TabsTrigger value="peaks">Peaks ({peaks.length})</TabsTrigger>
              {modeView && <TabsTrigger value={modeView.viewId}>{modeView.label}</TabsTrigger>}
            </TabsList>

            <div className={cn("flex flex-wrap items-center gap-fm-1.5", modeView && "hidden")}>
              <SegmentedControl<FftDisplayQuantity>
                aria-label="Spectrum display quantity"
                className="w-56"
                columns={3}
                onValueChange={setDisplayQuantity}
                options={[
                  { value: "psd", label: "PSD" },
                  { value: "amplitude", label: "|m̃|" },
                  { value: "power", label: "Power" },
                ]}
                value={displayQuantity}
              />
              <SegmentedControl<"linear" | "log">
                aria-label="Y axis scale"
                className="w-32"
                columns={2}
                onValueChange={(nextScale) =>
                  workspace.updateInstancePresentation(workspaceInstance.instanceId, {
                    yScale: nextScale,
                  })
                }
                options={[
                  { value: "log", label: "Log" },
                  { value: "linear", label: "Linear" },
                ]}
                value={yScale}
              />
            </div>
          </div>

          <TabsContent className="mt-fm-2" value="spectrum">
            <div className="h-[340px] w-full rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-2">
              <ScientificEChart
                ariaLabel={`${workspaceInstance.label} spectrum chart`}
                optionBuilder={spectrumOptionBuilder}
              />
            </div>
          </TabsContent>

          <TabsContent className="mt-fm-2 flex flex-col gap-fm-2" value="peaks">
            <div className="overflow-x-auto rounded-fm-card border border-fm-border-subtle bg-fm-panel">
              <table className="w-full border-collapse text-left text-xs">
                <thead>
                  <tr className="border-b border-fm-border-subtle text-[11px] text-fm-secondary">
                    <th className="px-fm-2.5 py-fm-1.5 font-medium">Frequency (GHz)</th>
                    <th className="px-fm-2.5 py-fm-1.5 font-medium">Power</th>
                    <th className="px-fm-2.5 py-fm-1.5 font-medium">FWHM (GHz)</th>
                    <th className="px-fm-2.5 py-fm-1.5 font-medium">Q factor</th>
                    <th className="px-fm-2.5 py-fm-1.5 font-medium">Spatial mode</th>
                  </tr>
                </thead>
                <tbody>
                  {peaks.map((peak) => {
                    const isSelected = peak.sampleId === effectiveSelectedPeakId;
                    const hasCached = modeDatasets.has(peak.sampleId);
                    return (
                      <tr
                        className={cn(
                          "cursor-pointer border-b border-fm-border-subtle/50 transition-colors last:border-b-0",
                          isSelected
                            ? "bg-fm-raised-selection text-fm-primary"
                            : "hover:bg-fm-field",
                        )}
                        data-peak-sample-id={peak.sampleId}
                        key={peak.sampleId}
                        onClick={() => setSelectedPeakSampleId(peak.sampleId)}
                      >
                        <td className="px-fm-2.5 py-fm-1.5 font-fm-mono">
                          {(peak.frequencyHz / 1e9).toFixed(3)}
                        </td>
                        <td className="px-fm-2.5 py-fm-1.5 font-fm-mono">
                          {peak.power.toExponential(2)}
                        </td>
                        <td className="px-fm-2.5 py-fm-1.5 font-fm-mono">
                          {peak.fwhmHz != null ? (peak.fwhmHz / 1e9).toFixed(3) : "—"}
                        </td>
                        <td className="px-fm-2.5 py-fm-1.5 font-fm-mono">
                          {peak.qFactor != null ? peak.qFactor.toFixed(1) : "—"}
                        </td>
                        <td className="px-fm-2.5 py-fm-1.5">
                          <Badge variant={hasCached ? "success" : "secondary"}>
                            {hasCached ? "Cached" : "Not extracted"}
                          </Badge>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>

            {selectedPeak ? (
              <div
                className="flex flex-wrap items-center justify-between gap-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel px-fm-3 py-fm-2"
                data-slot="fft-peak-mode-panel"
              >
                <div className="flex flex-col gap-0.5">
                  <span className="text-xs font-medium text-fm-primary">
                    Selected peak: {(selectedPeak.frequencyHz / 1e9).toFixed(3)} GHz
                  </span>
                  <span className="font-fm-mono text-[11px] text-fm-muted">
                    ID: {selectedPeak.sampleId}
                  </span>
                </div>

                {hasCachedModeForCurrentRev ? (
                  <div className="flex items-center gap-fm-1.5">
                    <Badge variant="success">
                      Mode field ready (rev {workspaceInstance.resultRevision})
                    </Badge>
                    <Button
                      onClick={() =>
                        workspace.selectInstanceView(
                          workspaceInstance.instanceId,
                          `mode:${selectedPeak.sampleId}`,
                        )
                      }
                      size="sm"
                      variant="secondary"
                    >
                      Open cached Mode · {(selectedPeak.frequencyHz / 1e9).toFixed(2)} GHz
                    </Button>
                  </div>
                ) : (
                  <Button
                    disabled={extractingPeakId !== null || !!extractionDisabledReason}
                    disabledReason={extractionDisabledReason}
                    onClick={() => void handleExtractSpatialMode(selectedPeak.sampleId)}
                    size="sm"
                    variant="primary"
                  >
                    <Sparkles size={12} data-icon="inline-start" aria-hidden="true" />
                    {extractingPeakId === selectedPeak.sampleId
                      ? "Extracting Spatial Mode…"
                      : "＋ Extract Spatial Mode (Compute)"}
                  </Button>
                )}
              </div>
            ) : null}

            {modeExtractError ? (
              <div
                className="rounded-fm-input border border-fm-danger/40 bg-fm-danger/10 px-fm-2.5 py-fm-1.5 text-xs text-fm-danger"
                role="alert"
              >
                {modeExtractError}
              </div>
            ) : null}
          </TabsContent>
          {modeView && (
            <TabsContent value={modeView.viewId} className="mt-fm-2">
              <FftSpatialModeView
                view={modeView}
                sourceId={modeDataset?.parentSourceId ?? workspaceInstance.sourceId ?? workspaceInstance.instanceId}
                payload={modeDataset ? derivedRegistry.getPayload<FftSpatialPayload>(modeDataset.payloadLeaseId) : null}
                leaseId={modeDataset?.payloadLeaseId}
              />
            </TabsContent>
          )}
        </Tabs>
      )}
    </div>
  );
}
