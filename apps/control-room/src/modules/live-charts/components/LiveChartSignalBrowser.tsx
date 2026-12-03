"use client";

import { useContext, useMemo, useState } from "react";
import { Activity, ExternalLink, Flag, RotateCcw, Search } from "lucide-react";

import type { StageExecutionResource, TableColumnMeta } from "@/kernel/api/apiTypes";
import { KernelContext } from "@/kernel/KernelContext";
import { createCommandContext } from "@/kernel/commands/commandContext";
import {
  useStageExecutionResource,
  useTableColumnsResource,
} from "@/kernel/resources/studyRuntimeResources";
import { useLiveChartPreferencesHydration } from "@/kernel/workspace/useLiveChartPreferencesHydration";
import { useLiveChartsWorkspaceSelector } from "@/kernel/workspace/useLiveChartsWorkspace";
import { Button } from "@/shared/ui/Button";
import { Checkbox } from "@/shared/ui/Checkbox";
import { Input } from "@/shared/ui/Input";
import { cn } from "@/shared/utils/className";

import {
  buildStageTimelineItems,
  isLiveChartServerXAxisId,
  liveChartDefaultSeriesForPreset,
  tableHasEnergyColumns,
  type LiveChartPresetId,
} from "../liveChartsModel";
import {
  classifyLiveChartSeriesPane,
  liveChartPhysicsSymbol,
  liveChartSeriesGroup,
  resolveLiveChartSeriesColor,
} from "../liveChartsPresentation";
import { resolveLiveChartSelectedSeriesIds } from "../liveChartsSelection";
import {
  liveChartsUiStore,
  useLiveChartsPublishedSnapshot,
  useLiveChartsUiSelector,
  type LiveChartSignalBrowserItem,
  type LiveChartStageTimelineItem,
} from "../liveChartsUiStore";

export interface LiveChartSignalBrowserProps {
  className?: string;
  /** Optional callback invoked when the user clicks Open to focus the Live Charts surface. */
  onOpenLiveCharts?: () => void;
}

const SIGNAL_GROUPS: readonly LiveChartSignalBrowserItem["group"][] = [
  "Magnetization",
  "Energies",
  "Convergence & Solver",
  "Other",
];

function SignalSymbol({ columnKey, fallback }: { columnKey: string; fallback: string }) {
  const sym = liveChartPhysicsSymbol(columnKey);
  if (sym.plain === fallback && !sym.sub && !sym.prefix && !sym.suffix) {
    return <span>{fallback}</span>;
  }
  return (
    <span className="fm-live-charts__sym" title={fallback}>
      {sym.prefix ?? ""}
      {sym.base}
      {sym.sub ? <sub>{sym.sub}</sub> : null}
      {sym.suffix ?? ""}
    </span>
  );
}

/**
 * LiveChartSignalBrowser — Signal & Stage Browser designed for the left Explorer rail
 * (`Live charts` tab). Synchronizes directly with LiveChartsModule when mounted and
 * falls back to published table columns + preferences when Live Charts is closed.
 */
export function LiveChartSignalBrowser(props: LiveChartSignalBrowserProps) {
  const kernel = useContext(KernelContext);
  const published = useLiveChartsPublishedSnapshot();
  if (!published.mounted && kernel !== null) {
    return <StandaloneLiveChartSignalBrowser {...props} />;
  }
  return (
    <LiveChartSignalBrowserContent
      {...props}
      fallbackColumns={null}
      fallbackStageExecution={null}
    />
  );
}

function StandaloneLiveChartSignalBrowser(props: LiveChartSignalBrowserProps) {
  const columnsResource = useTableColumnsResource("default", { enabled: true });
  const stageExecutionResource = useStageExecutionResource({ enabled: true });
  return (
    <LiveChartSignalBrowserContent
      {...props}
      fallbackColumns={columnsResource.data}
      fallbackStageExecution={stageExecutionResource.data}
    />
  );
}

function LiveChartSignalBrowserContent({
  className,
  fallbackColumns,
  fallbackStageExecution,
  onOpenLiveCharts,
}: LiveChartSignalBrowserProps & {
  fallbackColumns: readonly TableColumnMeta[] | null;
  fallbackStageExecution: StageExecutionResource | null;
}) {
  const kernel = useContext(KernelContext);
  const [search, setSearch] = useState("");
  const published = useLiveChartsPublishedSnapshot();
  const stageFilterId = useLiveChartsUiSelector((state) => state.stageFilterId);
  const hoveredSeriesId = useLiveChartsUiSelector((state) => state.hoveredSeriesId);
  const panes = useLiveChartsUiSelector((state) => state.panes);
  const workspaceDescriptorId = useLiveChartsWorkspaceSelector(
    (state) => state.selectedDescriptorId,
  );
  const descriptorId = (
    published.mounted
      ? published.descriptorId
      : (workspaceDescriptorId ?? "magnetization")
  ) as LiveChartPresetId;

  const preferences = useLiveChartPreferencesHydration(descriptorId);

  const fallbackItems = useMemo<readonly LiveChartSignalBrowserItem[]>(() => {
    if (published.mounted) return published.items;
    const cols = fallbackColumns ?? [];
    const xAxisId = preferences.descriptor?.xAxisId ?? "t";
    const yCols = cols.filter((col) => !isLiveChartServerXAxisId(col.column_id));
    return yCols.map((col, idx) => {
      const id = `data.table:default:${xAxisId}:${col.column_id}`;
      const paneKey = classifyLiveChartSeriesPane({
        columnId: col.column_id,
        id,
        quantity: col.quantity_id ?? col.column_id,
        unit: col.unit,
      });
      const color = resolveLiveChartSeriesColor(
        { columnId: col.column_id, id, quantity: col.quantity_id ?? col.column_id },
        idx,
      );
      return {
        colorIndex: color.colorIndex,
        colorName: color.colorName,
        columnKey: col.column_id.toLowerCase(),
        group: liveChartSeriesGroup(paneKey),
        id,
        label: col.label || col.column_id,
        latestValue: "—",
        paneKey,
        unit: col.unit === "1" ? "1" : col.unit,
      };
    });
  }, [fallbackColumns, preferences.descriptor?.xAxisId, published.items, published.mounted]);

  const items = published.mounted ? published.items : fallbackItems;
  const selectedSeriesIds = useMemo(() => {
    if (published.mounted) return published.selectedSeriesIds;
    const hasEnergy = tableHasEnergyColumns(fallbackColumns);
    const defaults = liveChartDefaultSeriesForPreset(descriptorId, hasEnergy);
    return resolveLiveChartSelectedSeriesIds(
      preferences.descriptor?.selectedSeriesIds ?? defaults,
      items.map((item) => ({ id: item.id, quantity: item.columnKey })),
      defaults,
    );
  }, [
    descriptorId,
    fallbackColumns,
    items,
    preferences.descriptor?.selectedSeriesIds,
    published.mounted,
    published.selectedSeriesIds,
  ]);

  const stages = useMemo<readonly LiveChartStageTimelineItem[]>(() => {
    if (published.mounted) return published.stages;
    return buildStageTimelineItems(
      fallbackStageExecution,
      preferences.descriptor?.xAxisId ?? "t",
      null,
    );
  }, [
    fallbackStageExecution,
    preferences.descriptor?.xAxisId,
    published.mounted,
    published.stages,
  ]);

  const selectedSet = useMemo(() => new Set(selectedSeriesIds), [selectedSeriesIds]);
  const query = search.trim().toLocaleLowerCase();
  const filtered = useMemo(() => {
    if (!query) return items;
    return items.filter((item) =>
      `${item.label} ${item.columnKey} ${item.unit} ${item.group} ${item.id}`
        .toLocaleLowerCase()
        .includes(query),
    );
  }, [items, query]);

  const groupedItems = useMemo(() => {
    return SIGNAL_GROUPS.map((group) => ({
      group,
      entries: filtered.filter((item) => item.group === group),
    })).filter((section) => section.entries.length > 0);
  }, [filtered]);

  const selectedCount = useMemo(
    () => items.filter((item) => selectedSet.has(item.id)).length,
    [items, selectedSet],
  );

  const commitSeriesIds = (nextIds: string[]) => {
    if (published.mounted && published.onSeriesChange) {
      published.onSeriesChange(nextIds);
      return;
    }
    preferences.setDescriptorSelectedSeriesIds(descriptorId, nextIds);
  };

  const handleToggleSeries = (item: LiveChartSignalBrowserItem, solo: boolean) => {
    if (solo) {
      const next =
        selectedSet.size === 1 && selectedSet.has(item.id)
          ? items.map((entry) => entry.id)
          : [item.id];
      commitSeriesIds(next);
      return;
    }
    const next = selectedSet.has(item.id)
      ? selectedSeriesIds.filter((id) => id !== item.id)
      : [...selectedSeriesIds, item.id];
    commitSeriesIds(next);
  };

  const handleReset = () => {
    if (published.mounted && published.onResetSeries) {
      published.onResetSeries();
      return;
    }
    const hasEnergy = tableHasEnergyColumns(fallbackColumns);
    const defaults = liveChartDefaultSeriesForPreset(descriptorId, hasEnergy);
    const resolved = resolveLiveChartSelectedSeriesIds(
      defaults,
      items.map((item) => ({ id: item.id, quantity: item.columnKey })),
      defaults,
    );
    commitSeriesIds(resolved);
  };

  const handleStageClick = (stage: LiveChartStageTimelineItem | null) => {
    if (!stage || stageFilterId === stage.id) {
      liveChartsUiStore.setStageFilterId("all");
      published.onResetStageRange?.();
      return;
    }
    liveChartsUiStore.setStageFilterId(stage.id);
    if (
      stage.xStart !== null &&
      stage.xEnd !== null &&
      Number.isFinite(stage.xStart) &&
      Number.isFinite(stage.xEnd) &&
      stage.xEnd > stage.xStart
    ) {
      liveChartsUiStore.setXDomain([stage.xStart, stage.xEnd]);
      published.onSelectStageRange?.(stage.xStart, stage.xEnd);
    }
  };

  const handleOpenLiveCharts = () => {
    if (onOpenLiveCharts) {
      onOpenLiveCharts();
      return;
    }
    if (!kernel) return;
    void kernel.commands.execute(
      "live-charts.open",
      createCommandContext("explorer", kernel, {
        sourceDetail: "live-chart-signal-browser",
      }),
    );
  };

  return (
    <aside
      aria-label="Live chart signals and stages"
      className={cn("fm-lc-browser", className)}
      data-slot="live-chart-signal-browser"
    >
      <div className="fm-lc-browser__header">
        <div className="fm-lc-browser__title">
          <Activity aria-hidden="true" size={14} />
          <span>Signals</span>
          <span className="fm-lc-browser__count tabular-nums">
            {selectedCount}/{items.length}
          </span>
        </div>
        <Button
          aria-label="Open Live Charts surface"
          size="sm"
          title="Focus Live Charts viewport"
          type="button"
          variant="ghost"
          onClick={handleOpenLiveCharts}
        >
          <ExternalLink aria-hidden="true" data-icon="inline-start" size={12} />
          <span>Open</span>
        </Button>
      </div>

      <div className="fm-lc-browser__search">
        <Search aria-hidden="true" className="fm-lc-browser__search-icon" size={13} />
        <Input
          aria-label="Search signals"
          placeholder="Filter signals…"
          type="search"
          value={search}
          onChange={(event) => setSearch(event.target.value)}
        />
      </div>

      <div className="fm-lc-browser__bulk" role="group" aria-label="Signal bulk actions">
        <span className="fm-lc-browser__bulk-label">Latest sample</span>
        <div className="fm-lc-browser__bulk-buttons">
          <Button
            disabled={items.length === 0 || selectedCount === items.length}
            size="sm"
            type="button"
            variant="ghost"
            onClick={() => commitSeriesIds(items.map((item) => item.id))}
          >
            All
          </Button>
          <Button
            disabled={items.length === 0}
            size="sm"
            title="Reset signals to preset defaults"
            type="button"
            variant="ghost"
            onClick={handleReset}
          >
            <RotateCcw aria-hidden="true" size={11} />
            <span>Reset</span>
          </Button>
        </div>
      </div>

      {stages.length > 0 ? (
        <div className="fm-lc-browser__stages" role="group" aria-label="Study stage filter">
          <div className="fm-lc-browser__group-head">
            <span>
              <Flag aria-hidden="true" size={11} /> Stages
            </span>
            <span>{stages.length}</span>
          </div>
          <div className="fm-lc-browser__stage-list">
            <button
              aria-pressed={stageFilterId === "all"}
              className="fm-lc-stage-chip"
              type="button"
              onClick={() => handleStageClick(null)}
            >
              All stages
            </button>
            {stages.map((stage) => (
              <button
                key={stage.id}
                aria-pressed={stageFilterId === stage.id}
                className="fm-lc-stage-chip"
                type="button"
                onClick={() => handleStageClick(stage)}
              >
                <span
                  aria-hidden="true"
                  className={`fm-lc-stage-pip fm-lc-stage-pip--${stage.accentHue}`}
                />
                <span className="fm-lc-stage-chip__label">{stage.label}</span>
              </button>
            ))}
          </div>
        </div>
      ) : null}

      <div className="fm-lc-browser__list">
        {groupedItems.length === 0 ? (
          <p className="fm-lc-browser__empty" role="status">
            {items.length > 0
              ? "No matching signals"
              : "Signals appear when scalar samples arrive."}
          </p>
        ) : (
          groupedItems.map(({ entries, group }) => (
            <div className="fm-lc-browser__group" key={group}>
              <div className="fm-lc-browser__group-head">
                <span>{group}</span>
                <span className="tabular-nums">{entries.length}</span>
              </div>
              {entries.map((item) => {
                const checked = selectedSet.has(item.id);
                const paneCfg =
                  item.paneKey !== "other" ? panes[item.paneKey] : null;
                const onY2 =
                  Boolean(paneCfg?.twinY) &&
                  (paneCfg?.rightSeriesIds.includes(item.columnKey) ||
                    paneCfg?.rightSeriesIds.includes(item.id));
                return (
                  <div
                    key={item.id}
                    className="fm-lc-sig-row"
                    data-checked={checked ? "true" : "false"}
                    data-hovered={hoveredSeriesId === item.id ? "true" : undefined}
                    onMouseEnter={() => liveChartsUiStore.setHoveredSeriesId(item.id)}
                    onMouseLeave={() => liveChartsUiStore.setHoveredSeriesId(null)}
                  >
                    <Checkbox
                      aria-label={`Show ${item.label}`}
                      checked={checked}
                      onChange={() => handleToggleSeries(item, false)}
                    />
                    <span
                      aria-hidden="true"
                      className={`fm-lc-swatch fm-lc-swatch--${item.colorName}`}
                    />
                    <button
                      aria-pressed={checked}
                      className="fm-lc-sig-row__btn"
                      title={`${item.label}${item.unit && item.unit !== "1" ? ` [${item.unit}]` : ""} — Click to toggle, Shift+click to solo`}
                      type="button"
                      onClick={(event) => handleToggleSeries(item, event.shiftKey)}
                    >
                      <span className="fm-lc-sig-row__name">
                        <SignalSymbol columnKey={item.columnKey} fallback={item.label} />
                        {paneCfg?.twinY && checked ? (
                          <span
                            className="fm-lc-axis-badge"
                            data-axis={onY2 ? "R" : "L"}
                          >
                            {onY2 ? "Y2" : "Y1"}
                          </span>
                        ) : null}
                      </span>
                      <span className="fm-lc-sig-row__val tabular-nums">
                        {item.latestValue}
                        {item.unit && item.unit !== "1" && item.latestValue !== "—"
                          ? `\u2009${item.unit}`
                          : ""}
                      </span>
                    </button>
                  </div>
                );
              })}
            </div>
          ))
        )}
      </div>
    </aside>
  );
}
