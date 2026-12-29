"use client";

import type { EChartsOption } from "echarts";
import {
  Activity,
  BookmarkPlus,
  Code2,
  Crosshair,
  Play,
  Sparkles,
  Waves,
  X,
} from "lucide-react";
import { useContext, useMemo, useState, type JSX } from "react";

import { useAnalysisContextSelector } from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import {
  minMaxFinite,
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import type {
  TrajectoryBaseline,
  TrajectoryComponent,
  TrajectoryFftMethod,
  TrajectoryOperation,
  TrajectoryWindow,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";
import { cn } from "@/shared/utils/className";

import {
  POSTPROCESS_BASELINES,
  POSTPROCESS_COMPONENTS,
  POSTPROCESS_FFT_METHODS,
  POSTPROCESS_OPERATIONS,
  POSTPROCESS_WINDOWS,
  POSTPROCESS_ZERO_PADS,
} from "../postprocessMetadata";
import {
  formatFrequencyGHz,
  formatRoiBoxSummary,
  formatScientificNumber,
  formatTimeNs,
  usePostprocessWorkspaceController,
  usePostprocessWorkspaceSelector,
  type PostprocessWorkspaceController,
} from "../postprocessWorkspaceStore";

export interface PipelineBuilderCardProps {
  readonly controller?: PostprocessWorkspaceController;
  readonly className?: string;
}

const MAX_HEATMAP_CELLS = 4096;

function buildDownsampledHeatmapData(
  values: readonly number[],
  rows: number,
  cols: number,
): {
  readonly data: [number, number, number][];
  readonly rowStep: number;
  readonly colStep: number;
  readonly outRows: number;
  readonly outCols: number;
  readonly minVal: number;
  readonly maxVal: number;
} {
  if (rows <= 0 || cols <= 0 || values.length === 0) {
    return {
      data: [],
      rowStep: 1,
      colStep: 1,
      outRows: 0,
      outCols: 0,
      minVal: 0,
      maxVal: 1,
    };
  }
  const total = rows * cols;
  const stride = total > MAX_HEATMAP_CELLS ? Math.ceil(Math.sqrt(total / MAX_HEATMAP_CELLS)) : 1;
  const outRows = Math.max(1, Math.ceil(rows / stride));
  const outCols = Math.max(1, Math.ceil(cols / stride));
  const data: [number, number, number][] = [];
  let minVal = Number.POSITIVE_INFINITY;
  let maxVal = Number.NEGATIVE_INFINITY;

  for (let r = 0; r < outRows; r++) {
    const srcR = Math.min(rows - 1, r * stride);
    for (let c = 0; c < outCols; c++) {
      const srcC = Math.min(cols - 1, c * stride);
      const raw = values[srcR * cols + srcC] ?? 0;
      const v = Number.isFinite(raw) ? raw : 0;
      if (v < minVal) minVal = v;
      if (v > maxVal) maxVal = v;
      data.push([c, r, v]);
    }
  }
  if (!Number.isFinite(minVal) || !Number.isFinite(maxVal)) {
    minVal = 0;
    maxVal = 1;
  } else if (maxVal <= minVal) {
    maxVal = minVal + 1e-12;
  }

  return {
    data,
    rowStep: stride,
    colStep: stride,
    outRows,
    outCols,
    minVal,
    maxVal,
  };
}

async function copyTextToClipboard(text: string): Promise<boolean> {
  try {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fallback below
  }
  return false;
}

/**
 * Interactive single-trajectory pipeline builder:
 * - `[t₀, t₁]` windowing over live `⟨m_z(t)⟩` preview
 * - baseline (`initial | mean | raw`), absorber ROI crop + live `roi_box` indicator synced with Space → Plot
 * - taper window (`hann | blackman_harris | kaiser | rect`), zero-pad (`1× | 2× | 4×`)
 * - 5 transform buttons (`temporal_fft`, `dispersion_1d`, `dispersion_3d`, `stft`, `core_tracking`)
 * - `"Run Pipeline → Add to Results"`, clickable temporal FFT peaks loading `TrajectoryModeSlice2D`,
 *   1-click `"Open in Dispersion"` / `"Open in FMR"`, and `"Copy Python (zarr/h5py)"`.
 */
export function PipelineBuilderCard({
  controller: explicitController,
  className,
}: PipelineBuilderCardProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const controller = usePostprocessWorkspaceController(explicitController);
  const contextRoiBox = useAnalysisContextSelector((s) => s.focus?.roiBox ?? null);
  const inspectMeta = usePostprocessWorkspaceSelector((s) => s.inspectMeta, controller);
  const femNodal = inspectMeta?.axis_order === "fem_nodal";
  const spec = usePostprocessWorkspaceSelector((s) => s.spec, controller);
  const runningSingle = usePostprocessWorkspaceSelector(
    (s) => s.runningSingle,
    controller,
  );
  const runSingleError = usePostprocessWorkspaceSelector(
    (s) => s.runSingleError,
    controller,
  );
  const lastResult = usePostprocessWorkspaceSelector(
    (s) => s.lastSingleResult,
    controller,
  );
  const lastDerivedId = usePostprocessWorkspaceSelector(
    (s) => s.lastSingleDerivedDatasetId,
    controller,
  );
  const selectedPeakIndex = usePostprocessWorkspaceSelector(
    (s) => s.selectedPeakIndex,
    controller,
  );
  const copyStatusMessage = usePostprocessWorkspaceSelector(
    (s) => s.copyStatusMessage,
    controller,
  );
  const recipeStatusMessage = usePostprocessWorkspaceSelector(
    (s) => s.recipeStatusMessage,
    controller,
  );
  const savingRecipe = usePostprocessWorkspaceSelector((s) => s.savingRecipe, controller);
  const [bzViewMode, setBzViewMode] = useState<"full" | "folded">("full");

  const effectiveRoiBox = spec.roi_box ?? contextRoiBox ?? null;

  const timeBounds = useMemo(() => {
    const times = inspectMeta?.time_s_preview ?? [];
    if (times.length < 2) {
      return { minS: 0, maxS: 1e-9, stepS: 1e-12, hasPreview: false };
    }
    const extrema = minMaxFinite(times);
    const minS = extrema?.min ?? 0;
    const maxS = extrema && extrema.max > minS ? extrema.max : minS + 1e-9;
    const stepS = Math.max(1e-15, (maxS - minS) / Math.max(10, times.length - 1));
    return { minS, maxS, stepS, hasPreview: true };
  }, [inspectMeta]);

  const activeTStart = spec.t_start_s ?? timeBounds.minS;
  const activeTEnd = spec.t_end_s ?? timeBounds.maxS;

  const previewOptionBuilder = useMemo(
    () =>
      (palette: ResolvedChartThemePalette): EChartsOption => {
        const times = inspectMeta?.time_s_preview ?? [];
        const meanM = inspectMeta?.mean_m_preview;
        const trace =
          spec.component === "mx"
            ? meanM?.[0] ?? []
            : spec.component === "my"
              ? meanM?.[1] ?? []
              : meanM?.[2] ?? [];
        const points: [number, number][] = [];
        const n = Math.min(times.length, trace.length);
        for (let i = 0; i < n; i++) {
          points.push([times[i]! * 1e9, trace[i]!]);
        }
        const mauve = palette.series[4] ?? palette.accent;
        const blue = palette.series[0] ?? palette.accent;
        const t0Ns = activeTStart * 1e9;
        const t1Ns = activeTEnd * 1e9;

        return {
          animation: false,
          grid: { left: 48, right: 16, top: 18, bottom: 28 },
          tooltip: {
            trigger: "axis",
            backgroundColor: palette.tooltipBackground,
            borderColor: palette.borderSubtle,
            textStyle: { color: palette.textPrimary, fontSize: 11 },
          },
          xAxis: {
            type: "value",
            name: "t (ns)",
            nameLocation: "middle",
            nameGap: 18,
            splitLine: { show: false },
            axisLine: { lineStyle: { color: palette.borderSubtle } },
            axisLabel: { color: palette.textMuted, fontSize: 10 },
          },
          yAxis: {
            type: "value",
            name:
              spec.component === "mx"
                ? "⟨m_x⟩"
                : spec.component === "my"
                  ? "⟨m_y⟩"
                  : "⟨m_z⟩",
            splitLine: {
              show: true,
              lineStyle: { type: "dashed", color: palette.borderSubtle },
            },
            axisLabel: { color: palette.textMuted, fontSize: 10 },
          },
          series: [
            {
              name: "Preview",
              type: "line",
              showSymbol: false,
              data: points,
              lineStyle: { width: 1.5, color: blue },
              markArea: {
                silent: true,
                itemStyle: { color: mauve, opacity: 0.14 },
                data: [[{ xAxis: t0Ns }, { xAxis: t1Ns }]],
              },
            },
          ],
        };
      },
    [activeTEnd, activeTStart, inspectMeta, spec.component],
  );

  const resultOptionBuilder = useMemo(
    () =>
      (palette: ResolvedChartThemePalette): EChartsOption => {
        if (!lastResult) {
          return { animation: false };
        }
        const mauve = palette.series[4] ?? palette.accent;
        const teal = palette.series[1] ?? palette.live;
        const peach = palette.series[3] ?? palette.warning;
        const blue = palette.series[0] ?? palette.accent;
        const yellow = palette.series[6] ?? palette.warning;

        if (lastResult.operation === "temporal_fft") {
          const n = Math.min(lastResult.frequencies_hz.length, lastResult.psd.length);
          const psdPts: [number, number][] = [];
          const chiImPts: [number, number][] = [];
          for (let i = 0; i < n; i++) {
            const fGHz = lastResult.frequencies_hz[i]! * 1e-9;
            psdPts.push([fGHz, lastResult.psd[i]!]);
            if (i < lastResult.chi_imag.length) {
              chiImPts.push([fGHz, Math.abs(lastResult.chi_imag[i]!)]);
            }
          }
          const peakMarkPoints = lastResult.peaks.map((pk, idx) => ({
            name: `Peak ${idx + 1}`,
            coord: [pk.frequency_hz * 1e-9, pk.power],
            value: `${formatScientificNumber(pk.frequency_hz * 1e-9, 2)} GHz`,
            itemStyle: { color: idx === selectedPeakIndex ? peach : mauve },
          }));

          return {
            animation: false,
            grid: { left: 56, right: 56, top: 44, bottom: 32 },
            legend: {
              top: 4,
              right: 12,
              type: "scroll",
              itemWidth: 8,
              itemHeight: 8,
              icon: "roundRect",
              textStyle: { color: palette.textSecondary, fontSize: 11 },
            },
            tooltip: {
              trigger: "axis",
              backgroundColor: palette.tooltipBackground,
              borderColor: palette.borderSubtle,
              textStyle: { color: palette.textPrimary, fontSize: 11 },
            },
            xAxis: {
              type: "value",
              name: "f (GHz)",
              nameLocation: "middle",
              nameGap: 20,
              splitLine: { show: false },
              axisLabel: { color: palette.textMuted, fontSize: 10 },
            },
            yAxis: [
              {
                type: "value",
                name: lastResult.psd_unit ? `PSD (${lastResult.psd_unit})` : "PSD (1/Hz)",
                splitLine: {
                  show: true,
                  lineStyle: { type: "dashed", color: palette.borderSubtle },
                },
                axisLabel: { color: palette.textMuted, fontSize: 10 },
              },
              {
                type: "value",
                name: "|Im m̃(f)|",
                splitLine: { show: false },
                axisLabel: { color: teal, fontSize: 10 },
              },
            ],
            series: [
              {
                name: "PSD (1/Hz)",
                type: "line",
                yAxisIndex: 0,
                showSymbol: false,
                data: psdPts,
                lineStyle: { width: 1.75, color: mauve },
                markPoint: {
                  symbol: "circle",
                  symbolSize: 8,
                  label: {
                    show: true,
                    position: "top",
                    color: palette.textPrimary,
                    fontSize: 10,
                  },
                  data: peakMarkPoints,
                },
              },
              {
                name: "|Im m̃(f)| (uncalibrated)",
                type: "line",
                yAxisIndex: 1,
                showSymbol: false,
                data: chiImPts,
                lineStyle: { width: 1.25, color: teal, type: "dashed" },
              },
            ],
          };
        }

        if (lastResult.operation === "core_tracking" && lastResult.core_trajectory) {
          const core = lastResult.core_trajectory;
          const n = Math.min(core.t_s.length, core.topological_charge.length);
          const qPts: [number, number][] = [];
          for (let i = 0; i < n; i++) {
            qPts.push([core.t_s[i]! * 1e9, core.topological_charge[i]!]);
          }
          return {
            animation: false,
            grid: { left: 52, right: 18, top: 24, bottom: 32 },
            tooltip: {
              trigger: "axis",
              backgroundColor: palette.tooltipBackground,
              borderColor: palette.borderSubtle,
              textStyle: { color: palette.textPrimary, fontSize: 11 },
            },
            xAxis: {
              type: "value",
              name: "t (ns)",
              nameLocation: "middle",
              nameGap: 20,
              splitLine: { show: false },
              axisLabel: { color: palette.textMuted, fontSize: 10 },
            },
            yAxis: {
              type: "value",
              name: "Q(t)",
              splitLine: {
                show: true,
                lineStyle: { type: "dashed", color: palette.borderSubtle },
              },
              axisLabel: { color: palette.textMuted, fontSize: 10 },
            },
            series: [
              {
                name: "Topological charge Q(t)",
                type: "line",
                showSymbol: false,
                data: qPts,
                lineStyle: { width: 1.75, color: mauve },
              },
            ],
          };
        }

        const useFolded =
          lastResult.operation === "dispersion_1d" &&
          bzViewMode === "folded" &&
          Boolean(lastResult.folded_heatmap_2d && lastResult.folded_k_axis_rad_per_m?.length);
        const activeHeatmap = useFolded ? lastResult.folded_heatmap_2d : lastResult.heatmap_2d;
        const activeKAxis = useFolded
          ? (lastResult.folded_k_axis_rad_per_m ?? lastResult.k_axis_rad_per_m)
          : lastResult.k_axis_rad_per_m;

        if (activeHeatmap) {
          const [rows, cols] = activeHeatmap.shape;
          const ds = buildDownsampledHeatmapData(activeHeatmap.values, rows, cols);
          const xLabels: string[] = [];
          const yLabels: string[] = [];
          let plotData = ds.data;

          if (lastResult.operation === "dispersion_3d") {
            for (let r = 0; r < ds.outRows; r++) {
              const srcR = Math.min(rows - 1, r * ds.rowStep);
              const kxRadUm = (lastResult.k_axis_rad_per_m[srcR] ?? srcR) * 1e-6;
              xLabels.push(formatScientificNumber(kxRadUm, 1));
            }
            for (let c = 0; c < ds.outCols; c++) {
              const srcC = Math.min(cols - 1, c * ds.colStep);
              const kyRadUm = (lastResult.k2_axis_rad_per_m[srcC] ?? srcC) * 1e-6;
              yLabels.push(formatScientificNumber(kyRadUm, 1));
            }
            plotData = ds.data.map(([c, r, v]) => [r, c, v]);
          } else {
            for (let c = 0; c < ds.outCols; c++) {
              const srcC = Math.min(cols - 1, c * ds.colStep);
              if (lastResult.operation === "stft") {
                const tNs = (lastResult.stft_times_s[srcC] ?? srcC) * 1e9;
                xLabels.push(formatScientificNumber(tNs, 2));
              } else {
                const kRadUm = (activeKAxis[srcC] ?? srcC) * 1e-6;
                xLabels.push(formatScientificNumber(kRadUm, 1));
              }
            }
            for (let r = 0; r < ds.outRows; r++) {
              const srcR = Math.min(rows - 1, r * ds.rowStep);
              const fGHz = (lastResult.frequencies_hz[srcR] ?? srcR) * 1e-9;
              yLabels.push(formatScientificNumber(fGHz, 1));
            }
          }
          const xName =
            lastResult.operation === "stft"
              ? "t (ns)"
              : lastResult.operation === "dispersion_3d"
                ? "k_x (rad/µm)"
                : useFolded
                  ? "k (1st BZ, rad/µm)"
                  : "k (rad/µm)";
          const yName =
            lastResult.operation === "dispersion_3d" ? "k_y (rad/µm)" : "f (GHz)";

          return {
            animation: false,
            grid: { left: 52, right: 20, top: 20, bottom: 32 },
            tooltip: {
              position: "top",
              backgroundColor: palette.tooltipBackground,
              borderColor: palette.borderSubtle,
              textStyle: { color: palette.textPrimary, fontSize: 11 },
            },
            xAxis: {
              type: "category",
              name: xName,
              nameLocation: "middle",
              nameGap: 20,
              data: xLabels,
              splitLine: { show: false },
              axisLabel: { color: palette.textMuted, fontSize: 10 },
            },
            yAxis: {
              type: "category",
              name: yName,
              data: yLabels,
              splitLine: { show: false },
              axisLabel: { color: palette.textMuted, fontSize: 10 },
            },
            visualMap: {
              min: ds.minVal,
              max: ds.maxVal,
              show: false,
              inRange: {
                color: [palette.fieldBackground, blue, teal, mauve, yellow],
              },
            },
            series: [
              {
                name: lastResult.operation,
                type: "heatmap",
                data: plotData,
              },
            ],
          };
        }

        return { animation: false };
      },
    [bzViewMode, lastResult, selectedPeakIndex],
  );

  const handleCopyPython = async () => {
    const script = controller.getSinglePythonScript();
    const copied = await copyTextToClipboard(script);
    controller.setCopyStatusMessage(
      copied
        ? "Copied Python (zarr/h5py) script to clipboard."
        : "Python script ready in Export & Python panel.",
    );
  };

  const handleOpenInModule = (target: "analysis.dispersion" | "analysis.resonance") => {
    void controller.openInTargetModule(target, {
      derivedDatasetId: lastDerivedId,
      openAnalyzeDeps: kernel?.layout ? { layout: kernel.layout } : undefined,
    });
  };

  const handleSpectrumPointSelect = (params: ScientificEChartPointSelectParams) => {
    if (!lastResult || lastResult.operation !== "temporal_fft") return;
    const freqFromValue =
      Array.isArray(params.value) && typeof params.value[0] === "number"
        ? params.value[0] * 1e9
        : lastResult.frequencies_hz[params.dataIndex];
    if (typeof freqFromValue === "number" && Number.isFinite(freqFromValue) && freqFromValue > 0) {
      void controller.extractModeAtFrequency(freqFromValue, { fromSpectrum: true });
    }
  };

  const telemetry = lastResult?.compute_telemetry ?? null;
  const effectiveGridLabel = lastResult?.effective_grid_shape
    ? `${lastResult.effective_grid_shape[0]}×${lastResult.effective_grid_shape[1]}×${lastResult.effective_grid_shape[2]}`
    : null;

  const canOpenDispersion =
    lastResult != null &&
    (lastResult.operation === "dispersion_1d" ||
      lastResult.operation === "dispersion_3d");
  const canOpenFmr = lastResult != null && lastResult.operation === "temporal_fft";

  return (
    <section
      aria-label="Trajectory postprocessing pipeline builder"
      className={cn(
        "flex min-w-0 flex-col gap-fm-3 rounded-fm-section border border-fm-border bg-fm-panel p-fm-3 shadow-none",
        className,
      )}
      data-slot="pipeline-builder-card"
    >
      <div className="flex flex-wrap items-center justify-between gap-fm-2 min-w-0">
        <div className="flex items-center gap-fm-2 min-w-0">
          <Sparkles size={14} className="shrink-0 text-fm-analyze-accent-text" aria-hidden="true" />
          <h3 className="truncate text-fm-sm font-semibold text-fm-primary">
            Time-Domain Pipeline Builder
          </h3>
          {lastResult?.cached ? (
            <Badge variant="success" data-slot="pipeline-cache-badge">
              SHA-256 Cache Hit
            </Badge>
          ) : null}
          {telemetry ? (
            <Badge
              variant={telemetry.backend_label.startsWith("cuda") ? "accent" : "secondary"}
              data-slot="pipeline-compute-badge"
            >
              {telemetry.backend_label}
              {telemetry.elapsed_ms != null ? ` · ${telemetry.elapsed_ms.toFixed(1)} ms` : ""}
              {telemetry.tile_count > 1 ? ` · ${telemetry.tile_count} tiles` : ""}
            </Badge>
          ) : null}
          {effectiveGridLabel ? (
            <Badge variant="secondary" data-slot="pipeline-effective-grid-badge">
              Grid {effectiveGridLabel}
              {lastResult?.effective_nt != null ? ` · N=${lastResult.effective_nt}` : ""}
            </Badge>
          ) : null}
          {lastResult?.synthetic_fallback ? (
            <Badge variant="warning" data-slot="pipeline-synthetic-badge">
              SYNTHETIC FALLBACK
            </Badge>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center gap-fm-2">
          <Button
            size="sm"
            variant="secondary"
            disabled={savingRecipe || !spec.path}
            disabledReason="Inspect a trajectory before saving a recipe."
            onClick={() => void controller.saveCurrentRecipe({ mode: "single-trajectory" })}
          >
            <BookmarkPlus size={13} aria-hidden="true" />
            <span>Save Recipe</span>
          </Button>
          <Button size="sm" variant="secondary" onClick={() => void handleCopyPython()}>
            <Code2 size={13} aria-hidden="true" />
            <span>Copy Python (zarr/h5py)</span>
          </Button>
        </div>
      </div>

      {/* Interactive [t0, t1] windowing over <m_z(t)> preview */}
      <div className="flex min-w-0 flex-col gap-fm-2 rounded-fm-field border border-fm-subtle bg-fm-app p-fm-2">
        <div className="flex flex-wrap items-center justify-between gap-fm-2">
          <span className="text-fm-xs font-medium text-fm-secondary">
            Time Window{" "}
            <span className="font-fm-symbol italic">
              [t<sub>0</sub>, t<sub>1</sub>]
            </span>{" "}
            over{" "}
            <span className="font-fm-symbol italic">⟨m(t)⟩</span> Preview
          </span>
          <span className="font-fm-mono text-fm-2xs tabular-nums text-fm-muted">
            {formatTimeNs(activeTStart)} → {formatTimeNs(activeTEnd)}
          </span>
        </div>

        <ScientificEChart
          ariaLabel="Trajectory mean magnetization time trace preview"
          emptyMessage={
            timeBounds.hasPreview ? undefined : "Inspect a trajectory to preview ⟨m_z(t)⟩."
          }
          height={156}
          optionBuilder={previewOptionBuilder}
        />

        <div className="flex min-w-0 flex-col gap-fm-2">
          <Slider
            aria-label="Time window range [t0, t1]"
            disabled={!timeBounds.hasPreview}
            max={timeBounds.maxS}
            min={timeBounds.minS}
            step={timeBounds.stepS}
            value={[activeTStart, activeTEnd]}
            valueText={(val) => formatTimeNs(val)}
            onValueChange={(vals) => {
              if (vals.length >= 2) {
                const start = Math.min(vals[0]!, vals[1]!);
                const end = Math.max(vals[0]!, vals[1]!);
                controller.updateSpec({ t_start_s: start, t_end_s: end });
              }
            }}
          />

          <div className="flex min-w-0 flex-wrap items-center gap-x-fm-3 gap-y-fm-1.5">
            <label className="flex min-w-0 items-center gap-fm-1 text-fm-2xs text-fm-muted">
              <span className="font-fm-symbol italic">
                t<sub>0</sub>
              </span>
              <NumericDraftInput
                aria-label="Start time t0 in nanoseconds"
                className="w-20 min-w-0 font-fm-mono text-fm-xs tabular-nums"
                formatValue={(v) => String(Number(v.toFixed(4)))}
                value={Number.isFinite(activeTStart) ? activeTStart * 1e9 : 0}
                onCommit={(ns) => {
                  if (ns !== null) {
                    controller.updateSpec({ t_start_s: ns * 1e-9 });
                  }
                }}
              />
              <span>ns</span>
            </label>

            <label className="flex min-w-0 items-center gap-fm-1 text-fm-2xs text-fm-muted">
              <span className="font-fm-symbol italic">
                t<sub>1</sub>
              </span>
              <NumericDraftInput
                aria-label="End time t1 in nanoseconds"
                className="w-20 min-w-0 font-fm-mono text-fm-xs tabular-nums"
                formatValue={(v) => String(Number(v.toFixed(4)))}
                value={Number.isFinite(activeTEnd) ? activeTEnd * 1e9 : 0}
                onCommit={(ns) => {
                  if (ns !== null) {
                    controller.updateSpec({ t_end_s: ns * 1e-9 });
                  }
                }}
              />
              <span>ns</span>
            </label>
          </div>
        </div>
      </div>

      {/* Quick Speed Presets, FFT Method & DC Removal Strip */}
      <div
        className="flex flex-wrap items-center justify-between gap-fm-2 rounded-fm-field border border-fm-subtle bg-fm-app px-fm-3 py-fm-2"
        data-slot="quick-speed-strip"
      >
        {!femNodal && (
          <div className="flex flex-wrap items-center gap-fm-1.5">
            <span className="text-fm-2xs font-medium text-fm-muted">Draft / Stride:</span>
            <Button
              size="sm"
              variant={!spec.downsample_shape && !spec.strides ? "primary" : "secondary"}
              onClick={() => controller.applyQuickSpeedPreset("full")}
            >
              Full Res
            </Button>
            <Button
              size="sm"
              variant={spec.downsample_shape ? "primary" : "secondary"}
              onClick={() => controller.applyQuickSpeedPreset("draft_50")}
            >
              Draft 50×50
            </Button>
            <Button
              size="sm"
              variant={
                spec.strides && !spec.downsample_shape
                  ? "primary"
                  : "secondary"
              }
              onClick={() => controller.applyQuickSpeedPreset("stride_2")}
            >
              Stride ::2
            </Button>
          </div>
        )}

        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-fm-2">
          <div className="min-w-0 flex-1" style={{ minInlineSize: "min(100%, 210px)" }}>
            <SegmentedControl<TrajectoryFftMethod>
              aria-label="FFT aggregation method"
              options={POSTPROCESS_FFT_METHODS.map((m) => ({
                value: m.value,
                label: m.label,
                accessibleLabel: m.description,
              }))}
              value={spec.fft_method ?? "coherent_mean"}
              onValueChange={(fft_method) => controller.updateSpec({ fft_method })}
            />
          </div>

          <label className="flex items-center gap-fm-1.5 text-fm-xs text-fm-secondary">
            <Switch
              aria-label="Remove 0 Hz DC bin"
              checked={spec.remove_dc_bin ?? false}
              onCheckedChange={(checked) =>
                controller.updateSpec({ remove_dc_bin: checked })
              }
            />
            <span>Remove 0 Hz</span>
          </label>
        </div>
      </div>

      {/* Signal Conditioning Controls */}
      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 168px), 1fr))",
          gap: "var(--fm-space-3)",
          minInlineSize: 0,
        }}
      >
        <div className="flex min-w-0 flex-col gap-fm-1">
          <span className="text-fm-2xs font-medium text-fm-muted">Component</span>
          <select
            aria-label="Magnetization component"
            className="h-fm-control-sm w-full rounded-fm-control border border-fm-control-border bg-fm-field px-fm-2 text-fm-xs text-fm-primary outline-none focus-visible:ring-2 focus-visible:ring-fm-accent"
            value={spec.component}
            onChange={(e) =>
              controller.updateSpec({ component: e.target.value as TrajectoryComponent })
            }
          >
            {POSTPROCESS_COMPONENTS.map((c) => (
              <option key={c.value} value={c.value}>
                {c.label}
              </option>
            ))}
          </select>
        </div>

        <div className="flex min-w-0 flex-col gap-fm-1">
          <span className="text-fm-2xs font-medium text-fm-muted">Baseline</span>
          <select
            aria-label="Baseline subtraction"
            className="h-fm-control-sm w-full rounded-fm-control border border-fm-control-border bg-fm-field px-fm-2 text-fm-xs text-fm-primary outline-none focus-visible:ring-2 focus-visible:ring-fm-accent"
            value={spec.baseline}
            onChange={(e) =>
              controller.updateSpec({ baseline: e.target.value as TrajectoryBaseline })
            }
          >
            {POSTPROCESS_BASELINES.map((b) => (
              <option key={b.value} value={b.value}>
                {b.label}
              </option>
            ))}
          </select>
        </div>

        <div className="flex min-w-0 flex-col gap-fm-1">
          <span className="text-fm-2xs font-medium text-fm-muted">Taper Window</span>
          <select
            aria-label="Spectral taper window"
            className="h-fm-control-sm w-full rounded-fm-control border border-fm-control-border bg-fm-field px-fm-2 text-fm-xs text-fm-primary outline-none focus-visible:ring-2 focus-visible:ring-fm-accent"
            value={spec.window}
            onChange={(e) =>
              controller.updateSpec({
                window: e.target.value as TrajectoryWindow,
                window_param: null,
              })
            }
          >
            {POSTPROCESS_WINDOWS.map((w) => (
              <option key={w.value} value={w.value}>
                {w.label}
              </option>
            ))}
          </select>
        </div>

        <div className="flex min-w-0 flex-col gap-fm-1">
          <span
            className="text-fm-2xs font-medium text-fm-muted"
            title="Zero-padding interpolates frequency bins smoothly without improving Rayleigh resolution Δf = 1/T."
          >
            Zero-Pad
          </span>
          <SegmentedControl<`${1 | 2 | 4 | 8}`>
            aria-label="FFT zero-pad factor"
            options={POSTPROCESS_ZERO_PADS.map((p) => ({
              value: `${p.value}` as `${1 | 2 | 4 | 8}`,
              label: p.label,
            }))}
            value={`${spec.zero_pad_factor}` as `${1 | 2 | 4 | 8}`}
            onValueChange={(val) =>
              controller.updateSpec({
                zero_pad_factor: Number(val) as 1 | 2 | 4 | 8,
              })
            }
          />
        </div>
      </div>

      {/* Absorber ROI Crop & Space -> Plot roi_box Sync */}
      {!femNodal && (
        <div
          className="flex flex-wrap items-center justify-between gap-fm-2 rounded-fm-field border border-fm-subtle bg-fm-app px-fm-3 py-fm-2"
          data-slot="roi-crop-strip"
        >
          <div className="flex flex-wrap items-center gap-fm-3">
            <label className="flex items-center gap-fm-2 text-fm-xs text-fm-secondary">
              <Switch
                aria-label="Crop absorbing boundary cells"
                checked={spec.roi_crop_absorber}
                onCheckedChange={(checked) =>
                  controller.updateSpec({ roi_crop_absorber: checked })
                }
              />
              <span>Absorber ROI Crop</span>
            </label>

            {spec.roi_crop_absorber ? (
              <label className="flex items-center gap-fm-1 text-fm-2xs text-fm-muted">
                <span>Margin</span>
                <NumericDraftInput
                  aria-label="Absorber margin cells"
                  className="w-16 font-fm-mono text-fm-xs tabular-nums"
                  integer
                  min={0}
                  value={spec.absorber_margin_cells ?? 6}
                  onCommit={(cells) => {
                    if (cells !== null) {
                      controller.updateSpec({ absorber_margin_cells: cells });
                    }
                  }}
                />
                <span>cells</span>
              </label>
            ) : null}
          </div>

          <div className="flex flex-wrap items-center gap-fm-2" data-slot="roi-box-indicator">
            <Crosshair size={13} className="text-fm-analyze-accent-text" aria-hidden="true" />
            <Badge variant={effectiveRoiBox ? "accent" : "secondary"}>
              Space → Plot ROI: {formatRoiBoxSummary(effectiveRoiBox)}
            </Badge>
            {effectiveRoiBox ? (
              <Button
                size="sm"
                variant="ghost"
                aria-label="Clear spatial ROI box"
                onClick={() => controller.clearRoiBox()}
              >
                <X size={12} aria-hidden="true" />
                <span>Clear ROI</span>
              </Button>
            ) : null}
          </div>
        </div>
      )}

      {/* 5 Transform Buttons */}
      <div className="flex min-w-0 flex-col gap-fm-1">
        <span className="text-fm-2xs font-medium text-fm-muted">Transform Operation</span>
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 108px), 1fr))",
            gap: "var(--fm-space-2)",
            minInlineSize: 0,
          }}
          role="group"
          aria-label="Trajectory transform operation"
        >
          {POSTPROCESS_OPERATIONS.filter((op) => !femNodal || op.id === "temporal_fft" || op.id === "stft").map((op) => {
            const active = spec.operation === op.id;
            return (
              <button
                key={op.id}
                type="button"
                aria-pressed={active}
                data-operation={op.id}
                className={cn(
                  "flex min-w-0 flex-col items-start gap-0.5 rounded-fm-control border px-fm-2 py-fm-2 text-left transition-colors",
                  active
                    ? "border-fm-analyze-accent bg-fm-raised text-fm-primary"
                    : "border-fm-border bg-fm-field text-fm-secondary hover:bg-fm-hover hover:text-fm-primary",
                )}
                onClick={() =>
                  controller.updateSpec({ operation: op.id as TrajectoryOperation })
                }
              >
                <span className="truncate text-fm-xs font-semibold">{op.shortLabel}</span>
                <span className="truncate font-fm-symbol text-fm-2xs italic text-fm-muted">
                  {op.symbol}
                </span>
              </button>
            );
          })}
        </div>
      </div>

      {/* Primary Execution & Downstream Chaining Bar */}
      <div className="flex flex-wrap items-center justify-between gap-fm-2 border-t border-fm-subtle pt-fm-2">
        <div className="flex flex-wrap items-center gap-fm-2">
          <Button
            size="sm"
            variant="primary"
            disabled={runningSingle || !spec.path}
            disabledReason="Select a trajectory file first."
            onClick={() => void controller.runSinglePipeline()}
          >
            <Play size={13} aria-hidden="true" />
            <span>
              {runningSingle ? "Running Pipeline…" : "Run Pipeline → Add to Results"}
            </span>
          </Button>

          <Button
            size="sm"
            variant="secondary"
            disabled={!canOpenDispersion}
            disabledReason="Run 2D S(k, f) or 3D S(k_x, k_y, f) to open in Dispersion."
            onClick={() => handleOpenInModule("analysis.dispersion")}
          >
            <Waves size={13} aria-hidden="true" />
            <span>Open in Dispersion</span>
          </Button>

          <Button
            size="sm"
            variant="secondary"
            disabled={!canOpenFmr}
            disabledReason="Run Temporal FFT to open spectrum in FMR & Resonance."
            onClick={() => handleOpenInModule("analysis.resonance")}
          >
            <Activity size={13} aria-hidden="true" />
            <span>Open in FMR</span>
          </Button>
        </div>

        <label className="flex items-center gap-fm-2 text-fm-2xs text-fm-muted">
          <Switch
            aria-label="Persist pipeline recipe to results"
            checked={spec.persist_to_results}
            onCheckedChange={(checked) =>
              controller.updateSpec({ persist_to_results: checked })
            }
          />
          <span>Persist recipe</span>
        </label>
      </div>

      {copyStatusMessage || recipeStatusMessage ? (
        <div
          role="status"
          aria-live="polite"
          className="rounded-fm-sm border border-fm-subtle bg-fm-field px-fm-2 py-fm-1 text-fm-2xs text-fm-secondary"
        >
          {copyStatusMessage ?? recipeStatusMessage}
        </div>
      ) : null}

      {runSingleError ? (
        <div
          role="alert"
          className="rounded-fm-sm border border-fm-danger bg-fm-field px-fm-2 py-fm-1 text-fm-xs text-fm-danger-text"
        >
          {runSingleError}
        </div>
      ) : null}

      {/* Result Chart + Clickable Temporal FFT Peaks */}
      {lastResult ? (
        <div
          className="flex min-w-0 flex-col gap-fm-2 rounded-fm-field border border-fm-border bg-fm-app p-fm-2 shadow-none"
          data-slot="pipeline-result-card"
        >
          <div className="flex flex-wrap items-center justify-between gap-fm-2">
            <span className="text-fm-xs font-semibold text-fm-primary">
              Result · {lastResult.operation}
            </span>
            <div className="flex flex-wrap items-center gap-fm-2">
              {lastResult.operation === "dispersion_1d" &&
              lastResult.folded_heatmap_2d &&
              lastResult.folded_k_axis_rad_per_m?.length ? (
                <div className="w-36">
                  <SegmentedControl<"full" | "folded">
                    aria-label="Brillouin zone display"
                    columns={2}
                    options={[
                      { value: "full", label: "Full BZ" },
                      { value: "folded", label: "1st BZ" },
                    ]}
                    value={bzViewMode}
                    onValueChange={setBzViewMode}
                  />
                </div>
              ) : null}
              <span className="font-fm-mono text-fm-2xs tabular-nums text-fm-muted">
                key: {lastResult.cache_key.slice(0, 12)}
                {lastDerivedId ? ` · registered` : ""}
              </span>
            </div>
          </div>

          {lastResult.synthetic_fallback ? (
            <div
              role="alert"
              className="rounded-fm-sm border border-fm-warning bg-fm-field px-fm-2 py-fm-1 text-fm-xs text-fm-warning-text"
            >
              Backend trajectory service unavailable — displaying a local synthetic preview rather than real file data.
            </div>
          ) : null}

          <ScientificEChart
            ariaLabel={`Postprocess result chart for ${lastResult.operation}`}
            height={240}
            optionBuilder={resultOptionBuilder}
            onPointSelect={
              lastResult.operation === "temporal_fft" ? handleSpectrumPointSelect : undefined
            }
          />

          {lastResult.operation === "temporal_fft" && lastResult.peaks.length > 0 ? (
            <div className="flex flex-col gap-fm-1" data-slot="temporal-fft-peaks">
              <span className="text-fm-2xs font-medium text-fm-muted">
                Detected spectral peaks (select a peak to view its spatial mode)
              </span>
              <div className="flex flex-wrap gap-fm-1">
                {lastResult.peaks.map((peak, idx) => {
                  const selected = idx === selectedPeakIndex;
                  return (
                    <button
                      key={`${peak.frequency_hz}-${idx}`}
                      type="button"
                      aria-pressed={selected}
                      className={cn(
                        "inline-flex items-center gap-fm-1 rounded-fm-pill border px-fm-2 py-0.5 font-fm-mono text-fm-2xs tabular-nums transition-colors",
                        selected
                          ? "border-fm-analyze-accent bg-fm-raised text-fm-primary"
                          : "border-fm-border bg-fm-field text-fm-secondary hover:bg-fm-hover",
                      )}
                      onClick={() => void controller.selectTemporalFftPeak(idx)}
                    >
                      <span>#{idx + 1}</span>
                      <span>{formatFrequencyGHz(peak.frequency_hz)}</span>
                      {peak.q_factor != null && Number.isFinite(peak.q_factor) ? (
                        <span className="text-fm-muted">
                          Q={formatScientificNumber(peak.q_factor, 0)}
                        </span>
                      ) : null}
                    </button>
                  );
                })}
              </div>
            </div>
          ) : null}

          {lastResult.operation === "core_tracking" &&
          lastResult.core_trajectory?.gyrotropic_frequency_hz != null ? (
            <div className="text-fm-xs tabular-nums text-fm-secondary">
              Dominant gyrotropic orbit frequency:{" "}
              <strong className="font-fm-mono text-fm-primary">
                {formatFrequencyGHz(lastResult.core_trajectory.gyrotropic_frequency_hz)}
              </strong>
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
