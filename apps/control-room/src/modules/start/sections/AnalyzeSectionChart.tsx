"use client";

import type { EChartsOption, LineSeriesOption } from "echarts";
import { Activity, Download, Table2 } from "lucide-react";
import { useCallback, useMemo, useState, type ReactNode } from "react";

import type { TableColumnMeta, TableRowsResource } from "@/kernel/api/apiTypes";
import { detectAxisScale, formatAxisName, scaledAxisLabelFormatter } from "@/shared/analysis-charts/scientificChartFormatting";
import { ScientificEChart, type ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";
import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, DialogTrigger,
} from "@/shared/ui/Dialog";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";

import type { ApiWorkspaceItem } from "../model/workspaceApiTypes";
import {
  choosePreviewColumns, compatibleColumn, nearestSample, previewCsv, previewSamples, quantityLabel, type PreviewTrace,
} from "./AnalyzeSection.model";
import { useAnalyzePreview } from "./AnalyzeSection.usePreview";

interface Trace extends PreviewTrace {
  readonly total: number;
}

const numeric = (value: number | null): string => value === null ? "—" : String(Number(value.toPrecision(6)));

function SampleTable({ traces, column }: { readonly traces: readonly Trace[]; readonly column: TableColumnMeta }) {
  const [failed, setFailed] = useState(false);
  const title = formatAxisName(quantityLabel(column), column.unit);
  function download() {
    try {
      const csv = previewCsv(column, traces);
      const url = URL.createObjectURL(new Blob([csv], { type: "text/csv;charset=utf-8" }));
      try {
        const link = document.createElement("a");
        link.href = url;
        link.download = "fullmag-preview.csv";
        link.click();
      } finally {
        URL.revokeObjectURL(url);
      }
    } catch {
      setFailed(true);
    }
  }
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button size="sm" type="button" variant="ghost">
          <Table2 aria-hidden="true" data-icon="inline-start" size={15} />Data table
        </Button>
      </DialogTrigger>
      <DialogContent className="fm-data-dialog">
        <DialogHeader>
          <DialogTitle>Preview samples</DialogTitle>
          <DialogDescription>Each series uses its recorded times. CSV values use the table’s original units and precision.</DialogDescription>
        </DialogHeader>
        <div className="fm-dialog__body">
          {traces.map(({ item, points, total }, index) => (
            <div className="fm-data-series" key={item.id}>
              <h3>{index + 1}. {item.name} · {points.length} of {total.toLocaleString("en-US")} samples</h3>
              <div aria-label={"Samples from " + item.name} className="fm-data-table fm-data-values" role="region" tabIndex={0}>
                <table>
                  <thead><tr><th scope="col">Time (ns)</th><th scope="col">{title}</th></tr></thead>
                  <tbody>{points.map(([time, value], position) => (
                    <tr key={position}><th scope="row">{time}</th><td>{value ?? "—"}</td></tr>
                  ))}</tbody>
                </table>
              </div>
            </div>
          ))}
          {failed ? <p role="alert">This browser could not download the preview.</p> : null}
        </div>
        <DialogFooter>
          <DialogClose asChild><Button type="button" variant="ghost">Close</Button></DialogClose>
          <Button onClick={download} type="button" variant="primary">
            <Download aria-hidden="true" data-icon="inline-start" size={15} />Export CSV
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

interface PlotProps {
  readonly column: TableColumnMeta;
  readonly traces: readonly Trace[];
}

function TracePlot({ traces, column }: PlotProps) {
  const [position, setPosition] = useState(0);
  const primary = traces[0]!;
  const index = Math.min(primary.points.length - 1, position);
  const sampleTime = primary.points[index]![0];
  const scale = useMemo(() => (
    column.unit === "J" ? detectAxisScale(traces.flatMap((trace) => trace.points.map(([, value]) => value ?? 0)))
      : { factor: 1, prefix: "" }
  ), [column.unit, traces]);
  const unit = scale.prefix + column.unit;
  const title = formatAxisName(quantityLabel(column), unit);
  const reading = (value: number | null) => value === null ? "—" :
    numeric(value / scale.factor) + (unit && unit !== "1" ? " " + unit : "");
  const options = useCallback((palette: ResolvedChartThemePalette): EChartsOption => {
    const axisLabel = {
      color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 11, hideOverlap: true,
      formatter: scaledAxisLabelFormatter({ factor: 1, prefix: "" }),
    };
    const splitLine = { show: true, lineStyle: { color: palette.borderSubtle } };
    const colors = [palette.accent, palette.series[1] ?? palette.success];
    return {
      animation: false,
      tooltip: {
        trigger: "item", renderMode: "richText", confine: true,
        backgroundColor: palette.tooltipBackground, borderColor: palette.borderControl,
        textStyle: { color: palette.textPrimary, fontFamily: palette.fontFamily },
        formatter: (entry) => {
          if (Array.isArray(entry) || !Array.isArray(entry.value)) return "";
          const [time, value] = entry.value;
          return typeof time === "number" && typeof value === "number"
            ? numeric(time) + " ns · " + title + " = " + numeric(value) : "";
        },
      },
      grid: { top: 12, right: 12, left: 4, bottom: 32, containLabel: true },
      xAxis: {
        type: "value", name: "Time (ns)", nameLocation: "middle", nameGap: 25, splitNumber: 5, scale: true,
        nameTextStyle: { color: palette.textSecondary, fontSize: 12 }, axisLabel, splitLine,
        axisLine: { show: false, onZero: false }, axisTick: { show: false },
      },
      yAxis: { type: "value", axisLabel, splitNumber: 4, scale: true, splitLine },
      series: traces.map(({ item, points }, order): LineSeriesOption => {
        const sample = points[order ? nearestSample(points, sampleTime) : index]!;
        const marker: [number, number] | null = sample[1] === null ? null : [sample[0], sample[1] / scale.factor];
        return {
          id: item.id,
          name: item.name,
          type: "line",
          data: points.map(([t, v]) => [t, v === null ? "-" : v / scale.factor]),
          showSymbol: true,
          symbolSize: points.length > 65 ? 2 : 5,
          symbol: "circle",
          emphasis: { scale: 2 },
          lineStyle: { color: colors[order], width: 2, type: order ? "dashed" : "solid" },
          itemStyle: { color: colors[order] },
          areaStyle: order ? undefined : { color: colors[order], opacity: 0.07 },
          markLine: order ? undefined : {
            silent: true, symbol: "none", label: { show: false }, data: [{ xAxis: sampleTime }],
            lineStyle: { color: palette.borderControl, type: "dashed" },
          },
          markPoint: marker === null ? undefined : {
            silent: true, symbol: order ? "rect" : "circle", symbolSize: 10, label: { show: false },
            data: [{ name: item.name, coord: marker }],
            itemStyle: { color: colors[order], borderWidth: 2, borderColor: palette.panelBackground },
          },
        };
      }),
    };
  }, [index, sampleTime, scale.factor, title, traces]);

  return (
    <>
      <figure className="fm-data-figure">
        <figcaption className="fm-data-row fm-data-spread">
          <span>{title}</span>
          <span><Activity aria-hidden="true" size={14} />{primary.points.length} of {primary.total.toLocaleString("en-US")} samples</span>
        </figcaption>
        <ScientificEChart
          ariaLabel={title + " against time in nanoseconds. " + traces.map(({ item }) => item.name).join(" compared with ") + ". Open Data table for values."}
          className="fm-data-plot"
          height="clamp(195px, 26dvh, 295px)"
          onPointSelect={({ dataIndex, seriesIndex }) => {
            const point = traces[seriesIndex]?.points[dataIndex];
            if (point) setPosition(seriesIndex ? nearestSample(primary.points, point[0]) : dataIndex);
          }}
          optionBuilder={options}
        />
      </figure>
      <div className="fm-data-readings">
        {traces.map(({ item, points }, order) => {
          const [time, value] = points[order ? nearestSample(points, sampleTime) : index]!;
          return (
            <div key={item.id}>
              <span>{item.name}</span>
              <strong>{reading(value)}</strong>
              {order ? <span>at {numeric(time)} ns</span> : null}
            </div>
          );
        })}
      </div>
      <div className="fm-data-cursor">
        <span>Sample {index + 1} / {primary.points.length}</span>
        {primary.points.length > 1 ? (
          <Slider
            aria-label="Preview sample"
            max={primary.points.length - 1}
            min={0}
            onValueChange={(values) => setPosition(values[0] ?? 0)}
            step={1}
            value={[index]}
            valueText={() => numeric(sampleTime) + " ns, " + reading(primary.points[index]![1])}
          />
        ) : null}
        <output>{numeric(sampleTime)} ns</output>
      </div>
    </>
  );
}

interface LivePreviewProps {
  readonly item: ApiWorkspaceItem;
  readonly compare?: ApiWorkspaceItem;
  readonly fallback: ReactNode;
  readonly actions: (tableButton?: ReactNode) => ReactNode;
}

export function AnalyzeLivePreview({ item, compare, fallback, actions }: LivePreviewProps) {
  const main = useAnalyzePreview(item);
  const other = useAnalyzePreview(compare);
  const [selection, setSelection] = useState("");
  const table = main.data?.table;
  const second = other.data?.table;
  const quantities = useMemo(() => table ? choosePreviewColumns(table.columns).slice(1) : [], [table]);
  const column = quantities.find((candidate) => candidate.column_id === selection) ?? quantities[0];
  const traces = useMemo(() => {
    if (!column || !table) return [];
    function extract(source: ApiWorkspaceItem, data: TableRowsResource, metric: TableColumnMeta): Trace[] {
      if (!data.columns.some((candidate) => compatibleColumn(metric, candidate))) return [];
      const points = previewSamples(data, metric.column_id);
      return points.some(([, value]) => value !== null) ? [{ item: source, tableId: data.table_id, points, total: data.total_rows }] : [];
    }
    const primary = extract(item, table, column);
    return compare && second && primary.length ? [...primary, ...extract(compare, second, column)] : primary;
  }, [column, compare, item, second, table]);

  return (
    <>
      <div className="fm-data-row fm-data-spread">
        <h2>Result preview</h2>
        {quantities.length > 1 && column ? (
          <SegmentedControl
            aria-label="Plot quantity"
            onValueChange={setSelection}
            options={quantities.map((value) => ({ label: quantityLabel(value), value: value.column_id }))}
            value={column.column_id}
          />
        ) : null}
      </div>
      {main.status === "loading" && !main.data ? <p role="status">Reading saved tables…</p> :
        column && traces.length ? <TracePlot column={column} traces={traces} /> : fallback}
      {main.error || main.refreshError || main.status === "stale" ? (
        <div className="fm-data-row fm-data-note" role="status">
          <span>{main.data ? "This preview may be stale. " : ""}{main.error?.message ?? main.refreshError?.message ?? "Refreshing the saved table…"}</span>
          <Button onClick={main.refetch} size="sm" type="button">Refresh</Button>
        </div>
      ) : null}
      {compare && (other.error || other.refreshError || other.status === "stale") ? (
        <div className="fm-data-row fm-data-note" role="status">
          <span>{compare.name} · {other.error?.message ?? other.refreshError?.message ?? "Comparison data may be stale."}</span>
          <Button onClick={other.refetch} size="sm" type="button">Refresh comparison</Button>
        </div>
      ) : compare && traces.length === 1 ? (
        <p role="status">
          {other.status === "loading" ? "Reading comparison…" :
            "No matching time series for " + compare.name + ". Check the units, quantity and averaging scope."}
        </p>
      ) : null}
      {actions(column && traces.length ? <SampleTable column={column} traces={traces} /> : undefined)}
    </>
  );
}
