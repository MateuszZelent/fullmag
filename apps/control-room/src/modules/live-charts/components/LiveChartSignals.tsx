"use client";

import { useMemo, useState } from "react";
import { Search, SlidersHorizontal } from "lucide-react";

import { ChartLegend } from "@/shared/analysis-charts/ChartLegend";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";

import { liveChartReadings } from "../liveChartsPresentation";

/**
 * Legacy standalone signal list component retained for compatibility.
 * The primary Control Room signal browser lives in `LiveChartSignalBrowser`
 * mounted in the left Explorer rail (`Live charts` tab).
 */
export function LiveChartSignals({
  onSeriesChange,
  selectedSeriesIds,
  series,
}: {
  series: readonly ChartSeries[];
  selectedSeriesIds: readonly string[];
  onSeriesChange: (ids: string[]) => void;
}) {
  const [search, setSearch] = useState("");
  const readings = useMemo(() => liveChartReadings(series), [series]);
  const query = search.trim().toLocaleLowerCase();
  const filtered = readings.filter((item) =>
    `${item.label} ${item.unit} ${item.id}`.toLocaleLowerCase().includes(query),
  );
  const selected = new Set(selectedSeriesIds);
  const selectedCount = readings.filter((item) => selected.has(item.id)).length;
  return (
    <aside className="fm-lc-browser" aria-label="Signal selection">
      <div className="fm-lc-browser__header">
        <div className="fm-lc-browser__title">
          <SlidersHorizontal size={14} aria-hidden="true" />
          <span>Signals</span>
        </div>
        <span className="fm-lc-browser__count tabular-nums">
          {selectedCount} / {readings.length}
        </span>
      </div>
      <div className="fm-lc-browser__search">
        <Search className="fm-lc-browser__search-icon" size={13} aria-hidden="true" />
        <Input
          aria-label="Search signals"
          placeholder="Find a signal…"
          type="search"
          value={search}
          onChange={(event) => setSearch(event.target.value)}
        />
      </div>
      <div className="fm-lc-browser__bulk">
        <span className="fm-lc-browser__bulk-label">Latest sample</span>
        <div className="fm-lc-browser__bulk-buttons">
          <Button
            size="sm"
            variant="ghost"
            disabled={readings.length === 0 || selectedCount === readings.length}
            onClick={() => onSeriesChange(readings.map((item) => item.id))}
          >
            All
          </Button>
          <Button
            size="sm"
            variant="ghost"
            disabled={selectedCount === 0}
            onClick={() => onSeriesChange([])}
          >
            None
          </Button>
        </div>
      </div>
      <div className="fm-lc-browser__list">
        <ChartLegend
          items={filtered}
          availableSeriesIds={readings.map((item) => item.id)}
          selectedSeriesIds={selectedSeriesIds}
          onSelectedSeriesIdsChange={onSeriesChange}
        />
        {filtered.length === 0 ? (
          <p className="fm-lc-browser__empty" role="status">
            {readings.length
              ? "No matching signals"
              : "Signals appear when samples arrive."}
          </p>
        ) : null}
      </div>
    </aside>
  );
}
