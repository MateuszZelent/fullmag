"use client";

import { useCallback, useId, useMemo, useState, useSyncExternalStore } from "react";
import {
  ChevronLeft,
  ChevronRight,
  FolderOpen,
  Layers,
  LineChart,
  Pause,
  Play,
  Search,
  Sparkles,
} from "lucide-react";

import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalysisContextStore,
  type AnalyzeModulePanelProps,
  type SavedRunAnalysisSource,
  type StandaloneFileAnalysisSource,
} from "@/kernel/analysis";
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
import { cn } from "@/shared/utils/className";

import {
  classifyColumnGroup,
  COLUMN_GROUP_LABELS,
  createSyntheticDemoTimeTable,
  formatTimeSeconds,
  getTimeTablesViewStore,
  publishSpatialFrameToContext,
  resolvePresetColumns,
  type ColumnGroupId,
  type TimeTablesPresetId,
  type TimeTablesSpatialComponent,
  type TimeTablesViewStore,
} from "../timeTablesModel";

export interface TimeTablesLeftPanelProps extends AnalyzeModulePanelProps {
  readonly store?: AnalysisContextStore;
  readonly viewStore?: TimeTablesViewStore;
}

const QUICK_PRESETS: readonly { readonly id: TimeTablesPresetId; readonly label: string }[] = [
  { id: "m_t", label: "m(t)" },
  { id: "m_norm", label: "|m|(t)" },
  { id: "energies", label: "Energies" },
  { id: "dynamics", label: "Torque / dm/dt" },
];

const GROUP_ORDER: readonly ColumnGroupId[] = [
  "magnetization",
  "energy",
  "field",
  "solver",
  "other",
];

const SPATIAL_COMPONENTS: readonly {
  readonly id: TimeTablesSpatialComponent;
  readonly vizComponent: "x" | "y" | "z" | "magnitude";
  readonly label: string;
}[] = [
  { id: "x", vizComponent: "x", label: "x" },
  { id: "y", vizComponent: "y", label: "y" },
  { id: "z", vizComponent: "z", label: "z" },
  { id: "norm", vizComponent: "magnitude", label: "|v|" },
];

function inferStandaloneFormat(path: string): StandaloneFileAnalysisSource["format"] {
  const lower = path.toLowerCase();
  if (lower.endsWith(".h5") || lower.endsWith(".hdf5")) return "hdf5";
  if (lower.endsWith(".zarr.zip")) return "zarr_zip";
  return "zarr_v2";
}

function basenameOfPath(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, "");
  const idx = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  return idx >= 0 ? trimmed.slice(idx + 1) : trimmed || "Untitled";
}

export function TimeTablesLeftPanel({
  store: explicitStore,
  viewStore: explicitViewStore,
}: TimeTablesLeftPanelProps) {
  const store = useAnalysisContextStore(explicitStore);
  const derivedRegistry = useDerivedDatasetRegistry();
  const viewStore = explicitViewStore ?? getTimeTablesViewStore(store);
  const activeSource = useAnalysisContextSelector((s) => s.activeSource, { store });
  const availableSpatialQuantities = useAnalysisContextSelector(
    (s) => s.availableSpatialQuantities,
    { store },
  );
  const spatialViz = useAnalysisContextSelector((s) => s.spatialVisualization, { store });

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

  const [pathInput, setPathInput] = useState("");
  const [columnSearch, setColumnSearch] = useState("");
  const sliderId = useId();
  const pathInputId = useId();

  const activeTable = snapshot.activeTable;
  const trajectory = snapshot.trajectory;

  const groupedColumns = useMemo(() => {
    if (!activeTable) return [];
    const q = columnSearch.trim().toLowerCase();
    const groups = new Map<ColumnGroupId, typeof activeTable.columns[number][]>();
    for (const col of activeTable.columns) {
      if (col.column_id === settings.xColumnId) continue;
      if (q) {
        const hay = `${col.column_id} ${col.label} ${col.unit} ${col.dimension}`.toLowerCase();
        if (!hay.includes(q)) continue;
      }
      const g = classifyColumnGroup(col);
      const list = groups.get(g) ?? [];
      list.push(col);
      groups.set(g, list);
    }
    return GROUP_ORDER.filter((g) => (groups.get(g)?.length ?? 0) > 0).map((g) => ({
      id: g,
      label: COLUMN_GROUP_LABELS[g],
      columns: groups.get(g)!,
    }));
  }, [activeTable, columnSearch, settings.xColumnId]);

  const handleOpenPath = useCallback(() => {
    const trimmed = pathInput.trim();
    if (!trimmed) return;
    const lower = trimmed.toLowerCase();
    const label = basenameOfPath(trimmed);
    const isDirectFile =
      lower.endsWith(".zarr") ||
      lower.endsWith(".zarr.zip") ||
      lower.endsWith(".h5") ||
      lower.endsWith(".hdf5") ||
      lower.endsWith(".csv") ||
      lower.endsWith(".tsv") ||
      lower.endsWith(".txt") ||
      lower.endsWith(".json");

    if (isDirectFile) {
      const source: StandaloneFileAnalysisSource = {
        kind: "standalone-file",
        id: `standalone-file:${trimmed}`,
        path: trimmed,
        format: inferStandaloneFormat(trimmed),
        label,
      };
      store.setActiveSource(source);
    } else {
      const source: SavedRunAnalysisSource = {
        kind: "saved-run",
        id: `saved-run:${trimmed}`,
        runId: label,
        folderPath: trimmed,
        label,
      };
      store.setActiveSource(source);
    }
    setPathInput("");
  }, [pathInput, store]);

  const handleLoadDemo = useCallback(() => {
    const demo = createSyntheticDemoTimeTable();
    viewStore.setSnapshot({
      availableTables: [],
      activeTable: demo.table,
      overlays: [],
      trajectory: demo.trajectory,
      activeFrame: demo.initialFrame,
      spatialQuantities: demo.spatialQuantities,
    });
    store.setAvailableSpatialQuantities(demo.spatialQuantities);
    viewStore.patch({
      xColumnId: "t",
      yColumnIds: ["mx", "my", "mz"],
      activePreset: "m_t",
      activeFrameIndex: 0,
      playing: false,
    });
    publishSpatialFrameToContext({
      frame: demo.initialFrame,
      sourceId: demo.table.sourceId,
      component: settings.spatialComponent,
      plane: settings.spatialPlane,
      showArrows: settings.showSpatialArrows,
      quantity: demo.spatialQuantities[0] ?? null,
      store,
      registry: derivedRegistry,
    });
  }, [derivedRegistry, settings.showSpatialArrows, settings.spatialComponent, settings.spatialPlane, store, viewStore]);

  const handlePreset = useCallback(
    (preset: TimeTablesPresetId) => {
      if (!activeTable) return;
      const next = resolvePresetColumns(activeTable, preset);
      viewStore.patch({
        activePreset: preset,
        xColumnId: next.xColumnId,
        yColumnIds: next.yColumnIds,
      });
    },
    [activeTable, viewStore],
  );

  const handleToggleYColumn = useCallback(
    (columnId: string) => {
      const exists = settings.yColumnIds.includes(columnId);
      const next = exists
        ? settings.yColumnIds.filter((id) => id !== columnId)
        : [...settings.yColumnIds, columnId];
      if (next.length === 0) return;
      viewStore.patch({ yColumnIds: next, activePreset: "custom" });
    },
    [settings.yColumnIds, viewStore],
  );

  const currentFrameTimeS =
    trajectory?.timeS[settings.activeFrameIndex] ??
    snapshot.activeFrame?.time_s ??
    0;
  const activeSpatialQuantity =
    availableSpatialQuantities.find((q) => q.id === spatialViz.selectedQuantityId) ??
    availableSpatialQuantities[0] ??
    null;
  const isScalarQuantity = activeSpatialQuantity ? !activeSpatialQuantity.vector : false;

  return (
    <div
      aria-label="Time and Tables controls"
      className="grid h-full min-h-0 min-w-0 content-start gap-3 overflow-y-auto overflow-x-hidden overscroll-contain p-2.5 [scrollbar-gutter:stable]"
    >
      {/* Header & Source Quick Open */}
      <div className="grid min-w-0 gap-2">
        <div className="flex min-w-0 flex-wrap items-center justify-between gap-1.5">
          <div className="flex min-w-0 items-center gap-1.5">
            <LineChart
              aria-hidden="true"
              className="h-4 w-4 shrink-0 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]"
            />
            <h2 className="m-0 truncate text-fm-sm font-semibold text-[var(--fm-text-primary)]">
              Time &amp; Tables
            </h2>
          </div>
          {activeTable ? (
            <Badge variant="accent">
              {activeTable.totalRows.toLocaleString()} rows
            </Badge>
          ) : null}
        </div>

        <form
          className="grid min-w-0 gap-1.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2"
          onSubmit={(e) => {
            e.preventDefault();
            handleOpenPath();
          }}
        >
          <label
            className="text-[11px] font-medium text-[var(--fm-text-muted)]"
            htmlFor={pathInputId}
          >
            Run folder, table.csv, or .zarr
          </label>
          <Input
            aria-label="Simulation folder, table CSV, or trajectory path"
            className="h-7 w-full min-w-0 font-mono text-[11px]"
            id={pathInputId}
            placeholder="/path/to/run_dir or table.csv"
            value={pathInput}
            onChange={(e) => setPathInput(e.target.value)}
          />
          <div className="flex min-w-0 flex-wrap items-center gap-1">
            <Button
              disabled={pathInput.trim().length === 0}
              size="sm"
              type="submit"
              variant="secondary"
            >
              Load
            </Button>
            <Button
              size="sm"
              type="button"
              variant="ghost"
              onClick={() => store.setActiveModuleId("analysis.runs")}
            >
              <FolderOpen aria-hidden="true" className="mr-1 h-3 w-3" />
              Runs
            </Button>
            {!activeSource ? (
              <Button
                size="sm"
                type="button"
                variant="ghost"
                onClick={handleLoadDemo}
              >
                <Sparkles aria-hidden="true" className="mr-1 h-3 w-3" />
                Demo
              </Button>
            ) : null}
          </div>
        </form>
      </div>

      {/* Table Selector (when multiple tables exist in folder) */}
      {snapshot.availableTables.length > 1 ? (
        <div className="grid min-w-0 gap-1">
          <span className="text-[11px] font-medium text-[var(--fm-text-muted)]">
            Table Dataset
          </span>
          <Select
            value={settings.selectedTableId ?? snapshot.availableTables[0]?.table_id ?? "default"}
            onValueChange={(value) => viewStore.patch({ selectedTableId: value })}
          >
            <SelectTrigger aria-label="Select scalar table" density="compact">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {snapshot.availableTables.map((tbl) => (
                <SelectItem key={tbl.table_id} value={tbl.table_id}>
                  {tbl.table_id} ({tbl.total_rows} rows)
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      ) : null}

      {/* Quick Presets + X Axis + Y Columns */}
      {activeTable ? (
        <>
          <div className="grid min-w-0 gap-1.5">
            <span className="text-[11px] font-medium text-[var(--fm-text-muted)]">
              Quick Presets
            </span>
            <div className="flex min-w-0 flex-wrap gap-1" role="group" aria-label="Table plot presets">
              {QUICK_PRESETS.map((preset) => {
                const active = settings.activePreset === preset.id;
                return (
                  <button
                    key={preset.id}
                    aria-pressed={active}
                    className={cn(
                      "rounded border px-2 py-1 text-[11px] font-medium transition-colors focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-[var(--fm-analyze-accent)]",
                      active
                        ? "border-[var(--fm-analyze-accent)] bg-[var(--fm-analyze-accent-subtle,var(--fm-bg-elevated))] text-[var(--fm-analyze-accent-text,var(--fm-text-primary))]"
                        : "border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] text-[var(--fm-text-secondary)] hover:text-[var(--fm-text-primary)]",
                    )}
                    type="button"
                    onClick={() => handlePreset(preset.id)}
                  >
                    {preset.label}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="grid min-w-0 gap-1">
            <span className="text-[11px] font-medium text-[var(--fm-text-muted)]">
              X Axis Column
            </span>
            <Select
              value={settings.xColumnId}
              onValueChange={(value) => {
                const nextY = settings.yColumnIds.filter((id) => id !== value);
                viewStore.patch({
                  xColumnId: value,
                  yColumnIds:
                    nextY.length > 0
                      ? nextY
                      : activeTable.columns
                          .map((c) => c.column_id)
                          .filter((id) => id !== value)
                          .slice(0, 1),
                  activePreset: "custom",
                });
              }}
            >
              <SelectTrigger aria-label="X axis column" density="compact">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {activeTable.columns.map((col) => (
                  <SelectItem key={col.column_id} value={col.column_id}>
                    {col.label}
                    {col.unit && col.unit !== "1" ? ` (${col.unit})` : ""}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>

          <div className="grid min-w-0 content-start gap-1.5">
            <div className="flex min-w-0 items-center justify-between gap-2">
              <span className="text-[11px] font-medium text-[var(--fm-text-muted)]">
                Y Series ({settings.yColumnIds.length} active)
              </span>
            </div>
            <div className="relative min-w-0">
              <Search
                aria-hidden="true"
                className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--fm-text-muted)]"
              />
              <Input
                aria-label="Filter table columns"
                className="h-7 w-full min-w-0 pl-7 text-fm-xs"
                placeholder="Filter columns…"
                value={columnSearch}
                onChange={(e) => setColumnSearch(e.target.value)}
              />
            </div>

            <div className="grid max-h-[220px] min-w-0 gap-2 overflow-y-auto overscroll-contain rounded border border-[var(--fm-border-subtle)] bg-[var(--fm-bg-surface)] p-1.5">
              {groupedColumns.map((group) => (
                <div key={group.id} className="grid min-w-0 gap-0.5">
                  <div className="px-1 text-[10px] font-semibold uppercase tracking-wide text-[var(--fm-text-muted)]">
                    {group.label}
                  </div>
                  <div className="grid min-w-0 gap-0.5">
                    {group.columns.map((col) => {
                      const checked = settings.yColumnIds.includes(col.column_id);
                      return (
                        <label
                          key={col.column_id}
                          className={cn(
                            "flex min-w-0 cursor-pointer items-center justify-between gap-1.5 rounded px-1.5 py-1 text-fm-xs transition-colors",
                            checked
                              ? "bg-[var(--fm-bg-elevated)] text-[var(--fm-text-primary)]"
                              : "text-[var(--fm-text-secondary)] hover:bg-[var(--fm-bg-elevated)]",
                          )}
                        >
                          <span className="flex min-w-0 items-center gap-1.5">
                            <input
                              checked={checked}
                              className="h-3.5 w-3.5 shrink-0 accent-[var(--fm-analyze-accent)]"
                              type="checkbox"
                              onChange={() => handleToggleYColumn(col.column_id)}
                            />
                            <span className="truncate font-mono text-[11px]">{col.label}</span>
                          </span>
                          <span className="shrink-0 font-mono text-[10px] text-[var(--fm-text-muted)]">
                            {col.unit !== "1" ? col.unit : col.virtual ? "calc" : ""}
                          </span>
                        </label>
                      );
                    })}
                  </div>
                </div>
              ))}
            </div>
          </div>
        </>
      ) : (
        <p className="m-0 rounded border border-dashed border-[var(--fm-border-subtle)] p-2.5 text-fm-xs text-[var(--fm-text-muted)]">
          Open a simulation folder, <code className="font-mono">table.csv</code>, or{" "}
          <code className="font-mono">.zarr / .h5</code> trajectory to inspect magnetization vs time
          and table columns.
        </p>
      )}

      {/* Time-Frame Spatial Magnetization Player */}
      {trajectory ? (
        <section
          aria-label="Spatial magnetization frame playback"
          className="grid min-w-0 gap-2 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2"
        >
          <div className="flex min-w-0 flex-wrap items-center justify-between gap-1">
            <span className="flex min-w-0 items-center gap-1 text-[11px] font-semibold text-[var(--fm-text-primary)]">
              <Layers
                aria-hidden="true"
                className="h-3.5 w-3.5 shrink-0 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]"
              />
              <span className="truncate">
                {activeSpatialQuantity ? `${activeSpatialQuantity.id}(r, t)` : "Field m(r, t)"}
              </span>
            </span>
            <span className="shrink-0 font-mono text-[10px] tabular-nums text-[var(--fm-text-muted)]">
              {trajectory.gridShape[0]}×{trajectory.gridShape[1]}×{trajectory.gridShape[2]}
            </span>
          </div>

          {availableSpatialQuantities.length > 1 ? (
            <Select
              value={activeSpatialQuantity?.id ?? availableSpatialQuantities[0]!.id}
              onValueChange={(value) => {
                const nextQty = availableSpatialQuantities.find((q) => q.id === value);
                store.patchSpatialVisualization({
                  selectedQuantityId: value,
                  ...(nextQty && !nextQty.vector
                    ? { component: "magnitude", showArrows: false }
                    : {}),
                });
              }}
            >
              <SelectTrigger aria-label="Spatial field quantity" density="compact">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {availableSpatialQuantities.map((qty) => (
                  <SelectItem key={qty.id} value={qty.id}>
                    {qty.label}
                    {qty.unit && qty.unit !== "1" ? ` (${qty.unit})` : ""}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          ) : null}

          <div className="grid min-w-0 gap-1">
            <div className="flex min-w-0 flex-wrap items-center justify-between gap-1 text-[10px] tabular-nums text-[var(--fm-text-secondary)]">
              <label className="shrink-0" htmlFor={sliderId}>
                F{settings.activeFrameIndex + 1}/{trajectory.totalFrames}
              </label>
              <span className="truncate font-mono text-[var(--fm-text-primary)]">
                {formatTimeSeconds(currentFrameTimeS)}
              </span>
            </div>
            <input
              aria-valuetext={`Frame ${settings.activeFrameIndex + 1} of ${trajectory.totalFrames}, t = ${formatTimeSeconds(currentFrameTimeS)}`}
              className="h-6 w-full min-w-0 cursor-pointer accent-[var(--fm-analyze-accent)] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[var(--fm-analyze-accent)]"
              id={sliderId}
              max={Math.max(0, trajectory.totalFrames - 1)}
              min={0}
              step={1}
              type="range"
              value={settings.activeFrameIndex}
              onChange={(e) =>
                viewStore.patch({
                  activeFrameIndex: Number(e.target.value),
                  playing: false,
                })
              }
            />
          </div>

          <div className="grid min-w-0 grid-cols-3 gap-1">
            <Button
              aria-label="Previous frame"
              className="w-full justify-center px-1"
              size="sm"
              variant="secondary"
              onClick={() =>
                viewStore.patch({
                  activeFrameIndex: Math.max(0, settings.activeFrameIndex - 1),
                  playing: false,
                })
              }
            >
              <ChevronLeft aria-hidden="true" className="h-3.5 w-3.5" />
            </Button>
            <Button
              aria-label={settings.playing ? "Pause frame playback" : "Play frame playback"}
              className="w-full justify-center px-1"
              size="sm"
              variant={settings.playing ? "primary" : "secondary"}
              onClick={() => viewStore.patch({ playing: !settings.playing })}
            >
              {settings.playing ? (
                <Pause aria-hidden="true" className="h-3.5 w-3.5" />
              ) : (
                <Play aria-hidden="true" className="h-3.5 w-3.5" />
              )}
            </Button>
            <Button
              aria-label="Next frame"
              className="w-full justify-center px-1"
              size="sm"
              variant="secondary"
              onClick={() =>
                viewStore.patch({
                  activeFrameIndex: Math.min(
                    trajectory.totalFrames - 1,
                    settings.activeFrameIndex + 1,
                  ),
                  playing: false,
                })
              }
            >
              <ChevronRight aria-hidden="true" className="h-3.5 w-3.5" />
            </Button>
          </div>

          <div className="grid min-w-0 grid-cols-4 gap-1" role="group" aria-label="Spatial component">
            {SPATIAL_COMPONENTS.map((comp) => {
              const disabled = isScalarQuantity && comp.vizComponent !== "magnitude";
              const active = isScalarQuantity
                ? comp.vizComponent === "magnitude"
                : spatialViz.component === comp.vizComponent;
              return (
                <button
                  key={comp.id}
                  aria-pressed={active}
                  className={cn(
                    "min-w-0 rounded border px-1 py-0.5 text-center font-mono text-[10px] transition-colors",
                    disabled
                      ? "cursor-not-allowed border-[var(--fm-border-subtle)] opacity-45"
                      : active
                        ? "border-[var(--fm-analyze-accent)] bg-[var(--fm-bg-elevated)] text-[var(--fm-text-primary)]"
                        : "border-[var(--fm-border-default)] text-[var(--fm-text-secondary)]",
                  )}
                  disabled={disabled}
                  type="button"
                  onClick={() => {
                    viewStore.patch({ spatialComponent: comp.id });
                    store.patchSpatialVisualization({ component: comp.vizComponent });
                  }}
                >
                  {comp.label}
                </button>
              );
            })}
          </div>

          <div className="grid min-w-0 grid-cols-2 gap-1">
            <Button
              className="w-full justify-center px-1.5 text-[11px]"
              size="sm"
              variant="secondary"
              onClick={() => store.setSplitMode("split-2d")}
            >
              +2D
            </Button>
            <Button
              className="w-full justify-center px-1.5 text-[11px]"
              size="sm"
              variant="secondary"
              onClick={() => store.setSplitMode("split-3d")}
            >
              +3D
            </Button>
          </div>
        </section>
      ) : null}
    </div>
  );
}
