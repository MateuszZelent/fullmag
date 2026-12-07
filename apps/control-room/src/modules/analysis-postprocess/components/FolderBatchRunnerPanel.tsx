"use client";

import type { EChartsOption } from "echarts";
import {
  Activity,
  AlertTriangle,
  BookmarkPlus,
  Code2,
  FolderSearch,
  Layers,
  Play,
  Square,
  Waves,
} from "lucide-react";
import { useContext, useMemo, type JSX } from "react";

import {
  useAnalysisContextSelector,
  type FolderBatchAggregationMode,
} from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import {
  ScientificEChart,
  type ResolvedChartThemePalette,
} from "@/shared/charts/ScientificEChart";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { Progress } from "@/shared/ui/Progress";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Switch } from "@/shared/ui/Switch";
import { cn } from "@/shared/utils/className";

import {
  basenameOfPath,
  formatFrequencyGHz,
  formatScientificNumber,
  usePostprocessWorkspaceController,
  usePostprocessWorkspaceSelector,
  type PostprocessWorkspaceController,
} from "../postprocessWorkspaceStore";

export interface FolderBatchRunnerPanelProps {
  readonly controller?: PostprocessWorkspaceController;
  readonly className?: string;
}

async function copyText(text: string): Promise<boolean> {
  try {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // No clipboard available
  }
  return false;
}

/**
 * Whole-folder batch postprocessing runner (`folder-batch` sources + folder
 * scan launcher via `scanTrajectoryFolder`):
 * - Editable detected sweep parameter (`name`, `unit`, per-file values)
 * - Aggregation toggle: `Sweep Map P(param, f)` vs `Multi-Run Curve Overlay`
 * - Bounded-concurrency execution (`runFolderBatchRecipe`) with live progress
 *   (`completed / total`, `cachedHits`), `Cancel` (`AbortController`), per-file
 *   partial failure reporting without losing valid rows
 * - `"Save Recipe"` (`createAnalysisPersistenceAdapter`),
 *   `"Copy Folder Python Script"` (`generateFolderBatchPythonScript`),
 *   and 1-click `"Open in FMR"` / `"Open in Dispersion"`.
 */
export function FolderBatchRunnerPanel({
  controller: explicitController,
  className,
}: FolderBatchRunnerPanelProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const controller = usePostprocessWorkspaceController(explicitController);
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const folderScanPathInput = usePostprocessWorkspaceSelector(
    (s) => s.folderScanPathInput,
    controller,
  );
  const folderScanRecursive = usePostprocessWorkspaceSelector(
    (s) => s.folderScanRecursive,
    controller,
  );
  const folderScanning = usePostprocessWorkspaceSelector(
    (s) => s.folderScanning,
    controller,
  );
  const folderScanError = usePostprocessWorkspaceSelector(
    (s) => s.folderScanError,
    controller,
  );
  const folderScanResult = usePostprocessWorkspaceSelector(
    (s) => s.folderScanResult,
    controller,
  );
  const aggregationMode = usePostprocessWorkspaceSelector(
    (s) => s.batchAggregationMode,
    controller,
  );
  const sweepParamName = usePostprocessWorkspaceSelector(
    (s) => s.batchSweepParamName,
    controller,
  );
  const sweepParamUnit = usePostprocessWorkspaceSelector(
    (s) => s.batchSweepParamUnit,
    controller,
  );
  const memberValues = usePostprocessWorkspaceSelector(
    (s) => s.batchMemberValues,
    controller,
  );
  const batchRunning = usePostprocessWorkspaceSelector((s) => s.batchRunning, controller);
  const batchProgress = usePostprocessWorkspaceSelector(
    (s) => s.batchProgress,
    controller,
  );
  const batchError = usePostprocessWorkspaceSelector((s) => s.batchError, controller);
  const lastBatchResult = usePostprocessWorkspaceSelector(
    (s) => s.lastBatchResult,
    controller,
  );
  const savingRecipe = usePostprocessWorkspaceSelector((s) => s.savingRecipe, controller);
  const recipeStatusMessage = usePostprocessWorkspaceSelector(
    (s) => s.recipeStatusMessage,
    controller,
  );

  const folderSource = activeSource?.kind === "folder-batch" ? activeSource : null;
  const memberPaths = folderSource?.memberPaths ?? [];
  const processedCount =
    (batchProgress?.completed ?? 0) + (batchProgress?.failed ?? 0);
  const totalCount = batchProgress?.total ?? memberPaths.length;
  const progressPct =
    totalCount > 0 ? Math.min(100, Math.round((processedCount / totalCount) * 100)) : 0;

  const batchChartOptionBuilder = useMemo(
    () =>
      (palette: ResolvedChartThemePalette): EChartsOption => {
        if (!lastBatchResult) return { animation: false };
        const mauve = palette.series[4] ?? palette.accent;
        const blue = palette.series[0] ?? palette.accent;
        const teal = palette.series[1] ?? palette.live;
        const yellow = palette.series[6] ?? palette.warning;

        if (aggregationMode === "sweep-map" && lastBatchResult.sweepMap) {
          const map = lastBatchResult.sweepMap;
          const [nRows, nCols] = map.shape;
          const colStep = nCols > 96 ? Math.ceil(nCols / 96) : 1;
          const outCols = Math.max(1, Math.ceil(nCols / colStep));
          const xLabels: string[] = [];
          for (let c = 0; c < outCols; c++) {
            const srcC = Math.min(nCols - 1, c * colStep);
            xLabels.push(formatScientificNumber((map.frequenciesHz[srcC] ?? 0) * 1e-9, 1));
          }
          const yLabels = map.paramValues.map((val) => String(val));
          const data: [number, number, number][] = [];
          let minVal = Number.POSITIVE_INFINITY;
          let maxVal = Number.NEGATIVE_INFINITY;
          for (let r = 0; r < nRows; r++) {
            for (let c = 0; c < outCols; c++) {
              const srcC = Math.min(nCols - 1, c * colStep);
              const raw = map.values[r * nCols + srcC] ?? 0;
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
            animation: false,
            grid: { left: 64, right: 20, top: 20, bottom: 32 },
            tooltip: {
              position: "top",
              backgroundColor: palette.tooltipBackground,
              borderColor: palette.borderSubtle,
              textStyle: { color: palette.textPrimary, fontSize: 11 },
            },
            xAxis: {
              type: "category",
              name: "f (GHz)",
              nameLocation: "middle",
              nameGap: 20,
              data: xLabels,
              splitLine: { show: false },
              axisLabel: { color: palette.textMuted, fontSize: 10 },
            },
            yAxis: {
              type: "category",
              name: map.sweepParamUnit
                ? `${map.sweepParamName} (${map.sweepParamUnit})`
                : map.sweepParamName,
              data: yLabels,
              splitLine: { show: false },
              axisLabel: { color: palette.textMuted, fontSize: 10 },
            },
            visualMap: {
              min: minVal,
              max: maxVal,
              show: false,
              inRange: {
                color: [palette.fieldBackground, blue, teal, mauve, yellow],
              },
            },
            series: [
              {
                name: `P(${map.sweepParamName}, f)`,
                type: "heatmap",
                data,
              },
            ],
          };
        }

        if (lastBatchResult.overlayBundle) {
          const series = lastBatchResult.overlayBundle.series.map((item, idx) => {
            const pts: [number, number][] = [];
            const n = Math.min(item.frequenciesHz.length, item.psd.length);
            for (let i = 0; i < n; i++) {
              pts.push([item.frequenciesHz[i]! * 1e-9, item.psd[i]!]);
            }
            return {
              name: item.label,
              type: "line" as const,
              showSymbol: false,
              data: pts,
              lineStyle: {
                width: 1.5,
                color: palette.series[idx % palette.series.length] ?? mauve,
              },
            };
          });

          return {
            animation: false,
            grid: { left: 54, right: 20, top: 44, bottom: 32 },
            legend: {
              top: 4,
              right: 12,
              type: "scroll",
              itemWidth: 8,
              itemHeight: 8,
              icon: "roundRect",
              textStyle: { color: palette.textSecondary, fontSize: 10 },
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
            yAxis: {
              type: "value",
              name: "PSD (arb.)",
              splitLine: {
                show: true,
                lineStyle: { type: "dashed", color: palette.borderSubtle },
              },
              axisLabel: { color: palette.textMuted, fontSize: 10 },
            },
            series,
          };
        }

        return { animation: false };
      },
    [aggregationMode, lastBatchResult],
  );

  const handleCopyBatchPython = async () => {
    const script = controller.getFolderBatchPythonScript(folderSource);
    const copied = await copyText(script);
    controller.setCopyStatusMessage(
      copied
        ? "Copied Folder Batch Python script to clipboard."
        : "Folder Batch Python script ready in Export & Python panel.",
    );
  };

  const handleOpenBatchIn = (target: "analysis.resonance" | "analysis.dispersion") => {
    void controller.openInTargetModule(target, {
      derivedDatasetId: lastBatchResult?.derivedDataset.id,
      useBatchResult: true,
      openAnalyzeDeps: kernel?.layout ? { layout: kernel.layout } : undefined,
    });
  };

  return (
    <section
      aria-label="Folder batch recipe runner"
      className={cn(
        "flex min-w-0 flex-col gap-fm-3 rounded-fm-section border border-fm-border bg-fm-panel p-fm-3 shadow-none",
        className,
      )}
      data-slot="folder-batch-runner-panel"
    >
      <div className="flex flex-wrap items-center justify-between gap-fm-2 min-w-0">
        <div className="flex items-center gap-fm-2 min-w-0">
          <Layers size={14} className="shrink-0 text-fm-analyze-accent-text" aria-hidden="true" />
          <h3 className="truncate text-fm-sm font-semibold text-fm-primary">
            Folder Batch Recipe Runner
          </h3>
          {folderSource ? (
            <Badge variant="accent">
              {memberPaths.length} {memberPaths.length === 1 ? "file" : "files"}
            </Badge>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center gap-fm-2">
          <Button
            size="sm"
            variant="secondary"
            disabled={savingRecipe || !folderSource}
            disabledReason="Scan or open a trajectory folder first."
            onClick={() => void controller.saveCurrentRecipe({ mode: "folder-batch" })}
          >
            <BookmarkPlus size={13} aria-hidden="true" />
            <span>Save Recipe</span>
          </Button>
          <Button
            size="sm"
            variant="secondary"
            onClick={() => void handleCopyBatchPython()}
          >
            <Code2 size={13} aria-hidden="true" />
            <span>Copy Folder Python Script</span>
          </Button>
        </div>
      </div>

      {/* Folder Scan Launcher */}
      <div className="flex flex-wrap items-center gap-fm-2 rounded-fm-field border border-fm-subtle bg-fm-app p-fm-2">
        <Input
          aria-label="Trajectory folder path"
          className="min-w-0 flex-1 font-fm-mono text-fm-xs"
          placeholder="/path/to/sweep-folder"
          value={folderScanPathInput}
          onChange={(e) => controller.setFolderScanPathInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !folderScanning && folderScanPathInput.trim().length > 0) {
              void controller.scanFolder();
            }
          }}
        />
        <label className="flex items-center gap-fm-1 text-fm-2xs text-fm-muted">
          <Switch
            aria-label="Scan subfolders recursively"
            checked={folderScanRecursive}
            onCheckedChange={(checked) => controller.setFolderScanRecursive(checked)}
          />
          <span>Recursive</span>
        </label>
        <Button
          size="sm"
          variant="secondary"
          disabled={folderScanning || folderScanPathInput.trim().length === 0}
          disabledReason="Enter an absolute host folder path to scan."
          onClick={() => void controller.scanFolder()}
        >
          <FolderSearch size={13} aria-hidden="true" />
          <span>{folderScanning ? "Scanning…" : "Scan Folder"}</span>
        </Button>
      </div>

      {folderScanError ? (
        <div
          role="alert"
          className="rounded-fm-sm border border-fm-danger bg-fm-field px-fm-2 py-fm-1 text-fm-xs text-fm-danger-text"
        >
          {folderScanError}
        </div>
      ) : null}

      {folderScanResult && folderScanResult.warnings.length > 0 ? (
        <div className="rounded-fm-sm border border-fm-warning bg-fm-field px-fm-2 py-fm-1 text-fm-2xs text-fm-warning-text">
          {folderScanResult.warnings.join(" · ")}
        </div>
      ) : null}

      {/* Editable Sweep Parameter & Aggregation Controls */}
      {folderSource ? (
        <>
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 168px), 1fr))",
              gap: "var(--fm-space-3)",
              minInlineSize: 0,
            }}
          >
            <label className="flex min-w-0 flex-col gap-fm-1">
              <span className="text-fm-2xs font-medium text-fm-muted">
                Sweep Parameter Name
              </span>
              <Input
                aria-label="Sweep parameter name"
                className="font-fm-mono text-fm-xs"
                value={sweepParamName}
                onChange={(e) =>
                  controller.updateBatchSweepParameter({ name: e.target.value })
                }
              />
            </label>

            <label className="flex min-w-0 flex-col gap-fm-1">
              <span className="text-fm-2xs font-medium text-fm-muted">Unit</span>
              <Input
                aria-label="Sweep parameter unit"
                className="font-fm-mono text-fm-xs"
                value={sweepParamUnit}
                onChange={(e) =>
                  controller.updateBatchSweepParameter({ unit: e.target.value })
                }
              />
            </label>

            <div className="flex min-w-0 flex-col gap-fm-1">
              <span className="text-fm-2xs font-medium text-fm-muted">
                Aggregation Mode
              </span>
              <SegmentedControl<FolderBatchAggregationMode>
                aria-label="Batch aggregation mode"
                columns={2}
                options={[
                  {
                    value: "sweep-map",
                    label: `Sweep Map P(${sweepParamName || "p"}, f)`,
                  },
                  {
                    value: "curve-overlay",
                    label: "Multi-Run Curve Overlay",
                  },
                ]}
                value={aggregationMode}
                onValueChange={(mode) => controller.setBatchAggregationMode(mode)}
              />
            </div>
          </div>

          {/* Per-file editable sweep values */}
          <div className="max-h-44 overflow-x-auto overflow-y-auto rounded-fm-field border border-fm-subtle bg-fm-app [overscroll-behavior:contain] [scrollbar-gutter:stable]">
            <table className="w-full min-w-[320px] border-collapse text-left text-fm-xs">
              <thead className="sticky top-0 z-10 bg-fm-app">
                <tr className="border-b border-fm-subtle text-fm-2xs text-fm-muted">
                  <th className="px-fm-2 py-fm-1 font-medium">#</th>
                  <th className="px-fm-2 py-fm-1 font-medium">Trajectory Member</th>
                  <th className="px-fm-2 py-fm-1 font-medium">
                    {sweepParamName || "param"}
                    {sweepParamUnit ? ` (${sweepParamUnit})` : ""}
                  </th>
                </tr>
              </thead>
              <tbody>
                {memberPaths.map((memberPath, idx) => (
                  <tr
                    key={memberPath}
                    className="border-b border-fm-subtle last:border-b-0 hover:bg-fm-hover"
                  >
                    <td className="px-fm-2 py-fm-1 font-fm-mono text-fm-2xs tabular-nums text-fm-muted">
                      {idx + 1}
                    </td>
                    <td className="max-w-xs truncate px-fm-2 py-fm-1 font-fm-mono text-fm-xs text-fm-primary">
                      <button
                        type="button"
                        className="truncate text-left hover:underline"
                        onClick={() => void controller.inspectTrajectoryPath(memberPath)}
                      >
                        {basenameOfPath(memberPath)}
                      </button>
                    </td>
                    <td className="w-32 px-fm-2 py-fm-1">
                      <Input
                        aria-label={`Sweep value for ${basenameOfPath(memberPath)}`}
                        className="h-7 font-fm-mono text-fm-xs tabular-nums"
                        value={memberValues[idx] ?? ""}
                        onChange={(e) =>
                          controller.updateBatchMemberValue(idx, e.target.value)
                        }
                      />
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>

          {/* Run / Cancel / Chaining Actions */}
          <div className="flex flex-wrap items-center justify-between gap-fm-2">
            <div className="flex flex-wrap items-center gap-fm-2">
              <Button
                size="sm"
                variant="primary"
                disabled={batchRunning || memberPaths.length === 0}
                disabledReason="No trajectory members discovered in this folder."
                onClick={() => void controller.runBatchRecipe()}
              >
                <Play size={13} aria-hidden="true" />
                <span>{batchRunning ? "Running Batch…" : "Run Batch Recipe"}</span>
              </Button>

              <Button
                size="sm"
                variant="danger"
                disabled={!batchRunning}
                disabledReason="No batch recipe is currently executing."
                onClick={() => controller.cancelBatchRecipe()}
              >
                <Square size={12} aria-hidden="true" />
                <span>Cancel</span>
              </Button>
            </div>

            <div className="flex flex-wrap items-center gap-fm-2">
              <Button
                size="sm"
                variant="secondary"
                disabled={!lastBatchResult}
                disabledReason="Run the batch recipe to publish a DerivedDataset for FMR."
                onClick={() => handleOpenBatchIn("analysis.resonance")}
              >
                <Activity size={13} aria-hidden="true" />
                <span>Open in FMR</span>
              </Button>
              <Button
                size="sm"
                variant="secondary"
                disabled={!lastBatchResult}
                disabledReason="Run the batch recipe to publish a DerivedDataset for Dispersion."
                onClick={() => handleOpenBatchIn("analysis.dispersion")}
              >
                <Waves size={13} aria-hidden="true" />
                <span>Open in Dispersion</span>
              </Button>
            </div>
          </div>

          {/* Live Progress Bar */}
          {batchProgress ? (
            <div
              className="flex flex-col gap-fm-1 rounded-fm-field border border-fm-subtle bg-fm-app p-fm-2"
              data-slot="batch-progress-panel"
            >
              <div className="flex flex-wrap items-center justify-between gap-fm-2 text-fm-xs tabular-nums">
                <span className="font-medium text-fm-primary">
                  {batchProgress.completed} / {batchProgress.total} completed
                  {batchProgress.failed > 0 ? ` · ${batchProgress.failed} failed` : ""}
                </span>
                <div className="flex flex-wrap items-center gap-fm-2">
                  <Badge variant="success">
                    {batchProgress.cachedHits} cached
                  </Badge>
                  {batchProgress.cancelled ? (
                    <Badge variant="warning">Cancelled</Badge>
                  ) : null}
                </div>
              </div>
              <Progress aria-label="Folder batch completion progress" value={progressPct} />
              {batchProgress.activePaths.length > 0 ? (
                <span className="truncate font-fm-mono text-fm-2xs text-fm-muted">
                  Active: {batchProgress.activePaths.map(basenameOfPath).join(", ")}
                </span>
              ) : null}
            </div>
          ) : null}

          {/* Per-file Partial Failure Report (without losing valid rows) */}
          {lastBatchResult && lastBatchResult.failures.length > 0 ? (
            <div
              role="alert"
              className="flex flex-col gap-fm-1 rounded-fm-field border border-fm-danger bg-fm-app p-fm-2"
              data-slot="batch-partial-failures"
            >
              <div className="flex items-center gap-fm-1 text-fm-xs font-semibold text-fm-danger-text">
                <AlertTriangle size={13} aria-hidden="true" />
                <span>
                  Partial Failure Report ({lastBatchResult.failures.length} failed,{" "}
                  {lastBatchResult.completedRows.length} valid rows retained)
                </span>
              </div>
              <ul className="m-0 list-disc space-y-0.5 pl-fm-4 text-fm-2xs text-fm-secondary">
                {lastBatchResult.failures.map((failure) => (
                  <li key={failure.path} className="font-fm-mono">
                    <strong>{failure.name}</strong>
                    {failure.paramValue != null
                      ? ` (${sweepParamName}=${failure.paramValue})`
                      : ""}
                    : {failure.error}
                  </li>
                ))}
              </ul>
            </div>
          ) : null}

          {batchError ? (
            <div
              role="alert"
              className="rounded-fm-sm border border-fm-danger bg-fm-field px-fm-2 py-fm-1 text-fm-xs text-fm-danger-text"
            >
              {batchError}
            </div>
          ) : null}

          {recipeStatusMessage ? (
            <div
              role="status"
              className="rounded-fm-sm border border-fm-subtle bg-fm-field px-fm-2 py-fm-1 text-fm-2xs text-fm-secondary"
            >
              {recipeStatusMessage}
            </div>
          ) : null}

          {/* Batch Result Preview */}
          {lastBatchResult && lastBatchResult.completedRows.length > 0 ? (
            <div
              className="flex flex-col gap-fm-2 rounded-fm-field border border-fm-border bg-fm-app p-fm-2 shadow-none"
              data-slot="batch-result-card"
            >
              <div className="flex flex-wrap items-center justify-between gap-fm-2 text-fm-xs">
                <span className="font-semibold text-fm-primary">
                  {aggregationMode === "sweep-map"
                    ? `Sweep Map P(${sweepParamName}, f)`
                    : `Multi-Run Overlay (${lastBatchResult.completedRows.length} runs)`}
                </span>
                <span className="font-fm-mono text-fm-2xs tabular-nums text-fm-muted">
                  {lastBatchResult.derivedDataset.id}
                  {lastBatchResult.sweepMap?.peakFrequenciesHz[0] != null
                    ? ` · peak₀ ${formatFrequencyGHz(lastBatchResult.sweepMap.peakFrequenciesHz[0])}`
                    : ""}
                </span>
              </div>
              <ScientificEChart
                ariaLabel="Folder batch postprocessing result visualization"
                height={240}
                optionBuilder={batchChartOptionBuilder}
              />
            </div>
          ) : null}
        </>
      ) : (
        <p className="text-fm-xs text-fm-muted">
          Scan a directory containing <span className="font-fm-mono">.zarr</span> or{" "}
          <span className="font-fm-mono">.h5</span> sweep trajectories (or open a{" "}
          <span className="font-fm-mono">folder-batch</span> from Runs &amp; Sweeps) to
          assemble a 2D{" "}
          <span className="font-fm-symbol italic">P(param, f)</span> sweep map or
          multi-run curve overlay with SHA-256 caching.
        </p>
      )}
    </section>
  );
}
