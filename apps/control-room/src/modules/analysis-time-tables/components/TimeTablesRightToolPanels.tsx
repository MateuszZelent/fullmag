"use client";

import { useCallback, useId, useMemo, useSyncExternalStore } from "react";
import { BarChart3, Download, Layers, SlidersHorizontal } from "lucide-react";

import {
  ANALYZE_SPATIAL_INSPECTOR_TOOL_ID,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  type AnalysisContextStore,
  type AnalyzeModulePanelProps,
  type AnalyzeRightToolPanelDescriptor,
} from "@/kernel/analysis";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Switch } from "@/shared/ui/Switch";

import "../timeTables.css";

import {
  computeTableSeriesStats,
  exportPlottedTableCsv,
  formatScalarValue,
  formatTimeSeconds,
  getTimeTablesViewStore,
  type TimeTablesAxisLayout,
} from "../timeTablesModel";

function useTimeTablesStore(explicitStore?: AnalysisContextStore) {
  const store = useAnalysisContextStore(explicitStore);
  const viewStore = getTimeTablesViewStore(store);
  const settings = useSyncExternalStore(
    useCallback((cb) => viewStore.subscribe(cb), [viewStore]),
    useCallback(() => viewStore.get(), [viewStore]),
    useCallback(() => viewStore.get(), [viewStore]),
  );
  const snapshot = useSyncExternalStore(
    useCallback((cb) => viewStore.subscribe(cb), [viewStore]),
    useCallback(() => viewStore.getSnapshot(), [viewStore]),
    useCallback(() => viewStore.getSnapshot(), [viewStore]),
  );
  return { store, viewStore, settings, snapshot };
}

export interface TimeTablesRightToolPanelProps extends AnalyzeModulePanelProps {
  readonly store?: AnalysisContextStore;
}

function PlotOptionsToolPanel({ store: explicitStore }: TimeTablesRightToolPanelProps) {
  const { viewStore, settings, snapshot } = useTimeTablesStore(explicitStore);

  const handleExportCsv = useCallback(() => {
    const activeTable = snapshot.activeTable;
    if (!activeTable) return;
    const csv = exportPlottedTableCsv(activeTable, settings.xColumnId, settings.yColumnIds, {
      baselineSubtract: settings.baselineSubtract,
      showDerivative: settings.showDerivative,
    });
    if (!csv || typeof Blob === "undefined" || typeof URL === "undefined") return;
    const blob = new Blob([csv], { type: "text/csv;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `${activeTable.tableId}.csv`;
    link.click();
    URL.revokeObjectURL(url);
  }, [settings.baselineSubtract, settings.showDerivative, settings.xColumnId, settings.yColumnIds, snapshot.activeTable]);

  return (
    <section
      aria-label="Time and Tables plot options"
      className="grid min-w-0 content-start gap-3 overflow-y-auto overscroll-contain p-3 [scrollbar-gutter:stable]"
    >
      <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
        Plot &amp; Transform
      </h3>

      <div className="grid min-w-0 gap-2 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5">
        <span className="text-fm-xs font-medium text-[var(--fm-text-secondary)]">
          Multi-Unit Axis Layout
        </span>
        <SegmentedControl
          aria-label="Multi-unit axis layout"
          options={[
            { value: "single", label: "1Y" },
            { value: "dual-unit", label: "Twin" },
            { value: "split-panes", label: "Split" },
          ]}
          value={settings.axisLayout}
          onValueChange={(value) =>
            viewStore.patch({ axisLayout: value as TimeTablesAxisLayout })
          }
        />
      </div>

      <div className="grid gap-2.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5">
        <div className="flex items-center justify-between gap-2 text-fm-xs">
          <span className="text-[var(--fm-text-secondary)]">Baseline delta (y − y₀)</span>
          <Switch
            aria-label="Subtract initial baseline"
            checked={settings.baselineSubtract}
            onCheckedChange={(checked) => viewStore.patch({ baselineSubtract: checked })}
          />
        </div>
        <div className="flex items-center justify-between gap-2 text-fm-xs">
          <span className="text-[var(--fm-text-secondary)]">Numerical derivative (dy/dx)</span>
          <Switch
            aria-label="Show numerical derivative"
            checked={settings.showDerivative}
            onCheckedChange={(checked) => viewStore.patch({ showDerivative: checked })}
          />
        </div>
        <div className="flex items-center justify-between gap-2 text-fm-xs">
          <span className="text-[var(--fm-text-secondary)]">Logarithmic Y scale</span>
          <Switch
            aria-label="Logarithmic Y axis"
            checked={settings.logY}
            onCheckedChange={(checked) => viewStore.patch({ logY: checked })}
          />
        </div>
        <div className="flex items-center justify-between gap-2 text-fm-xs">
          <span className="text-[var(--fm-text-secondary)]">Show sample markers</span>
          <Switch
            aria-label="Show sample markers"
            checked={settings.showMarkers}
            onCheckedChange={(checked) => viewStore.patch({ showMarkers: checked })}
          />
        </div>
        <div className="flex items-center justify-between gap-2 text-fm-xs">
          <span className="text-[var(--fm-text-secondary)]">Overlay pinned runs</span>
          <Switch
            aria-label="Overlay pinned comparison runs"
            checked={settings.showCompareOverlays}
            onCheckedChange={(checked) => viewStore.patch({ showCompareOverlays: checked })}
          />
        </div>
      </div>

      <Button
        className="w-full justify-center"
        disabled={!snapshot.activeTable}
        size="sm"
        variant="secondary"
        onClick={handleExportCsv}
      >
        <Download aria-hidden="true" className="mr-1.5 h-3.5 w-3.5" />
        Export CSV
      </Button>
    </section>
  );
}

function SpatialFrameToolPanel({ store: explicitStore }: TimeTablesRightToolPanelProps) {
  const { store, viewStore, settings, snapshot } = useTimeTablesStore(explicitStore);
  const availableQuantities = useAnalysisContextSelector(
    (s) => s.availableSpatialQuantities,
    { store },
  );
  const selectedQuantityId = useAnalysisContextSelector(
    (s) => s.spatialVisualization.selectedQuantityId,
    { store },
  );
  const frame = snapshot.activeFrame;
  const trajectory = snapshot.trajectory;
  const activeQuantity =
    availableQuantities.find((q) => q.id === selectedQuantityId) ??
    availableQuantities[0] ??
    null;

  return (
    <section
      aria-label="Spatial magnetization frame inspector"
      className="grid min-w-0 content-start gap-3 overflow-y-auto overscroll-contain p-3 [scrollbar-gutter:stable]"
    >
      <div className="flex items-center justify-between gap-2">
        <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
          Spatial Frame
        </h3>
        {trajectory ? (
          <Badge variant="accent">
            {settings.activeFrameIndex + 1}/{trajectory.totalFrames}
          </Badge>
        ) : null}
      </div>

      {!trajectory ? (
        <p className="m-0 rounded border border-dashed border-[var(--fm-border-subtle)] p-2.5 text-fm-xs text-[var(--fm-text-muted)]">
          Load a <code className="font-mono">.zarr</code> / <code className="font-mono">.h5</code>{" "}
          trajectory or a simulation folder containing field snapshots to inspect{" "}
          <code className="font-mono">m(r, t)</code>, <code className="font-mono">b_ext</code>,
          or <code className="font-mono">e_dens</code> in live Analyze 2D / 3D.
        </p>
      ) : (
        <>
          <div className="grid gap-1.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5 text-fm-xs tabular-nums">
            <div className="flex justify-between">
              <span className="text-[var(--fm-text-muted)]">Time</span>
              <span className="font-mono text-[var(--fm-text-primary)]">
                {formatTimeSeconds(frame?.time_s ?? trajectory.timeS[settings.activeFrameIndex] ?? 0)}
              </span>
            </div>
            <div className="flex justify-between">
              <span className="text-[var(--fm-text-muted)]">Grid</span>
              <span className="font-mono text-[var(--fm-text-primary)]">
                {trajectory.gridShape.join(" × ")}
              </span>
            </div>
            {activeQuantity ? (
              <div className="flex justify-between gap-2">
                <span className="text-[var(--fm-text-muted)]">Quantity</span>
                <span className="truncate font-mono text-[var(--fm-text-primary)]">
                  {activeQuantity.label}
                  {activeQuantity.unit && activeQuantity.unit !== "1"
                    ? ` (${activeQuantity.unit})`
                    : ""}
                </span>
              </div>
            ) : null}
            {frame ? (
              <div className="flex justify-between">
                <span className="text-[var(--fm-text-muted)]">
                  {activeQuantity && !activeQuantity.vector ? "⟨val⟩" : "⟨v⟩"}
                </span>
                <span className="font-mono text-[var(--fm-text-primary)]">
                  {activeQuantity && !activeQuantity.vector
                    ? formatScalarValue(frame.mean_m[2])
                    : `(${frame.mean_m[0].toFixed(3)}, ${frame.mean_m[1].toFixed(3)}, ${frame.mean_m[2].toFixed(3)})`}
                </span>
              </div>
            ) : null}
          </div>

          <div className="grid gap-2 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5">
            <span className="text-fm-xs font-medium text-[var(--fm-text-secondary)]">
              Playback Speed (FPS)
            </span>
            <SegmentedControl
              aria-label="Playback frame rate"
              options={[
                { value: "2", label: "2" },
                { value: "8", label: "8" },
                { value: "15", label: "15" },
                { value: "24", label: "24" },
              ]}
              value={String(settings.playbackFps)}
              onValueChange={(value) => viewStore.patch({ playbackFps: Number(value) || 8 })}
            />
            <p className="m-0 text-[11px] leading-snug text-[var(--fm-text-muted)]">
              Field quantity, color maps, arrows, plane, quality, and 3D lighting are controlled
              directly in the shared 2D / 3D Visualization Inspector.
            </p>
          </div>

          <div className="flex flex-wrap gap-1.5">
            <Button
              size="sm"
              variant="primary"
              onClick={() => {
                store.setSplitMode("split-2d");
                store.setActiveRightToolId("analysis.time-tables", ANALYZE_SPATIAL_INSPECTOR_TOOL_ID);
                analyzeShellState.setRightAnalyzeToolActive(true);
              }}
            >
              Open Split +2D
            </Button>
            <Button
              size="sm"
              variant="secondary"
              onClick={() => {
                store.setSplitMode("split-3d");
                store.setActiveRightToolId("analysis.time-tables", ANALYZE_SPATIAL_INSPECTOR_TOOL_ID);
                analyzeShellState.setRightAnalyzeToolActive(true);
              }}
            >
              Open Split +3D
            </Button>
          </div>
        </>
      )}
    </section>
  );
}

function SeriesStatsToolPanel({ store: explicitStore }: TimeTablesRightToolPanelProps) {
  const { settings, snapshot } = useTimeTablesStore(explicitStore);
  const statsCaptionId = useId();

  const allStats = useMemo(() => {
    const tables = [
      ...(snapshot.activeTable ? [snapshot.activeTable] : []),
      ...(settings.showCompareOverlays ? snapshot.overlays.map((o) => o.table) : []),
    ];
    if (tables.length === 0) return [];
    return computeTableSeriesStats(tables, settings.xColumnId, settings.yColumnIds, {
      baselineSubtract: settings.baselineSubtract,
      showDerivative: settings.showDerivative,
    });
  }, [
    settings.baselineSubtract,
    settings.showCompareOverlays,
    settings.showDerivative,
    settings.xColumnId,
    settings.yColumnIds,
    snapshot.activeTable,
    snapshot.overlays,
  ]);

  return (
    <section
      aria-label="Series statistics"
      className="grid min-w-0 content-start gap-3 overflow-y-auto overscroll-contain p-3 [scrollbar-gutter:stable]"
    >
      <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
        Series Statistics
      </h3>

      {allStats.length === 0 ? (
        <p className="m-0 text-fm-xs text-[var(--fm-text-muted)]">
          Select one or more Y columns to inspect min, max, mean, RMS, and final values.
        </p>
      ) : (
        <div
          aria-labelledby={statsCaptionId}
          className="fm-tt-table-region fm-tt-stats-table rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-[var(--fm-analyze-accent)]"
          role="region"
          tabIndex={0}
        >
          <table className="text-left font-mono text-[11px] tabular-nums">
            <caption className="sr-only" id={statsCaptionId}>
              Summary statistics across plotted series
            </caption>
            <thead className="bg-[var(--fm-bg-elevated)] text-[var(--fm-text-muted)]">
              <tr>
                <th className="sticky left-0 z-20 border-b border-r border-[var(--fm-border-subtle)] bg-[var(--fm-bg-elevated)] px-2 py-1.5">
                  Series
                </th>
                <th className="border-b border-[var(--fm-border-subtle)] px-2 py-1.5">Min</th>
                <th className="border-b border-[var(--fm-border-subtle)] px-2 py-1.5">Max</th>
                <th className="border-b border-[var(--fm-border-subtle)] px-2 py-1.5">Mean</th>
                <th className="border-b border-[var(--fm-border-subtle)] px-2 py-1.5">Final</th>
              </tr>
            </thead>
            <tbody>
              {allStats.map((row) => (
                <tr key={`${row.sourceLabel}:${row.columnId}`}>
                  <th
                    className="max-w-[110px] truncate border-b border-r border-[var(--fm-border-muted)] px-2 py-1 font-medium text-[var(--fm-text-primary)]"
                    scope="row"
                    title={`${row.label} (${row.sourceLabel})`}
                  >
                    {row.label}
                  </th>
                  <td
                    className="border-b border-[var(--fm-border-muted)] px-2 py-1 text-[var(--fm-text-secondary)]"
                    data-col-label="Min"
                  >
                    {formatScalarValue(row.min)}
                  </td>
                  <td
                    className="border-b border-[var(--fm-border-muted)] px-2 py-1 text-[var(--fm-text-secondary)]"
                    data-col-label="Max"
                  >
                    {formatScalarValue(row.max)}
                  </td>
                  <td
                    className="border-b border-[var(--fm-border-muted)] px-2 py-1 text-[var(--fm-text-secondary)]"
                    data-col-label="Mean"
                  >
                    {formatScalarValue(row.mean)}
                  </td>
                  <td
                    className="border-b border-[var(--fm-border-muted)] px-2 py-1 text-[var(--fm-text-primary)]"
                    data-col-label="Final"
                  >
                    {formatScalarValue(row.final)}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}

export const TIME_TABLES_RIGHT_TOOL_PANELS: readonly AnalyzeRightToolPanelDescriptor[] = [
  {
    id: "plot-options",
    label: "Plot Options",
    icon: SlidersHorizontal,
    Component: PlotOptionsToolPanel,
  },
  {
    id: "spatial-frame",
    label: "Spatial Frame",
    icon: Layers,
    Component: SpatialFrameToolPanel,
  },
  {
    id: "series-stats",
    label: "Statistics",
    icon: BarChart3,
    Component: SeriesStatsToolPanel,
  },
];
