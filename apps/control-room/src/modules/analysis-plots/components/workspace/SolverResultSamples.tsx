"use client";

import { useMemo, useState, type ReactNode } from "react";

import type { SolverResultProductDescriptor, SolverResultStageNode } from "@/kernel/analysis";
import { InteractiveChartSurface } from "@/shared/analysis-charts/InteractiveChartSurface";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";
import { Button } from "@/shared/ui/Button";

export interface ResultViewProps {
  readonly product: SolverResultProductDescriptor;
  readonly stage: SolverResultStageNode;
}

export function ResultNotice({ product, reason }: Pick<ResultViewProps, "product"> & {
  reason?: string | null;
}) {
  return (
    <div
      className="fm-analyze-stage__status-box"
      data-solver-product-blocked={reason ? product.productId : undefined}
      role="status"
    >
      <div>
        <strong>{reason ? `${product.label} unavailable` : `Loading ${product.label}…`}</strong>
        {reason ? <p>{reason}</p> : null}
      </div>
    </div>
  );
}

export function ResultPanel({ product, stage, detail, children }: ResultViewProps & {
  detail: string;
  children: ReactNode;
}) {
  return (
    <section className="fm-analyze-stage__ready-panel" data-solver-product-ready={product.productId}>
      <div className="fm-analyze-stage__ready-summary">
        <strong>{product.label}</strong>
        <p>{detail}</p>
        {stage.statusReason ? <p>{stage.statusReason}</p> : null}
      </div>
      {children}
    </section>
  );
}

// Page through retained samples without copying a whole binary field into React.
export function ResultTable({ columns, count, label, row }: {
  columns: readonly string[];
  count: number;
  label: string;
  row: (index: number) => readonly (number | string)[];
}) {
  const size = 16;
  const [offset, setOffset] = useState(0);
  const start = offset < count ? offset : 0;
  const end = Math.min(start + size, count);
  return (
    <>
      {count > size ? (
        <div className="fm-analyze-stage__actions items-center text-xs">
          <Button size="sm" type="button" variant="secondary" disabled={!start} onClick={() => setOffset(start - size)}>Previous</Button>
          <span>{start + 1}–{end} of {count}</span>
          <Button size="sm" type="button" variant="secondary" disabled={end === count} onClick={() => setOffset(end)}>Next</Button>
        </div>
      ) : null}
      <div className="min-w-0 overflow-auto">
        <table aria-label={label} className="w-full whitespace-nowrap text-right text-xs tabular-nums">
          <thead>
            <tr>{columns.map((column, i) => <th className="px-2 py-1" key={i} scope="col">{column}</th>)}</tr>
          </thead>
          <tbody>
            {Array.from({ length: end - start }, (_, i) => (
              <tr key={start + i}>
                {row(start + i).map((value, j) => (
                  <td className="px-2 py-1" key={j} title={String(value)}>
                    {typeof value === "number" ? Number.isFinite(value) ? Number(value.toPrecision(8)) : "—" : value}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}

export function VectorTable({ vectors }: { vectors: ArrayLike<number> }) {
  return (
    <ResultTable
      columns={["Sample index", "mx", "my", "mz"]}
      count={vectors.length / 3}
      label="Magnetization samples"
      row={(i) => [i, vectors[3 * i]!, vectors[3 * i + 1]!, vectors[3 * i + 2]!]}
    />
  );
}

export function ScalarSamples({ stage, columns, rows, revision, coverage, offset = 0 }: Pick<ResultViewProps, "stage"> & {
  columns: readonly string[];
  rows: readonly (readonly number[])[];
  revision: string | null;
  coverage: string;
  offset?: number;
}) {
  const resourceKey = JSON.stringify([stage.nodeId, stage.artifactId, revision, offset]);
  const series = useMemo((): ChartSeries[] => {
    const time = columns.findIndex((column) => column === "time" || column === "time_s");
    if (time < 0 || rows.length < 2) return [];
    return ["mx", "my", "mz"].flatMap((column) => {
      const component = columns.indexOf(column);
      if (component < 0 || rows.some((row) => !Number.isFinite(row[time]) || !Number.isFinite(row[component]))) return [];
      return [{
        id: column, label: column, quantity: "m", unit: "1", xUnit: "s",
        status: "ready", selectable: false,
        points: rows.map((row, i) => ({ rowIndex: offset + i, x: row[time]!, y: row[component]! })),
        source: { kind: "data.table.rows", resourceKey, tableId: stage.nodeId },
      }];
    });
  }, [columns, offset, resourceKey, rows, stage.nodeId]);

  return (
    <>
      {series.length ? (
        <InteractiveChartSurface
          series={series}
          surface={{
            ariaLabel: `${stage.label} magnetization over time`,
            chartId: `solver-traces:${stage.nodeId}`,
            presentationCopy: { empty: "No samples", error: "Cannot draw time traces", loading: "Loading traces…" },
            provenance: {
              resourceKey, dataRevision: revision, decimation: coverage, query: "Time Traces",
              stageId: stage.stageId, runId: stage.runId, datasetId: stage.artifactId,
            },
          }}
          xAxisLabel="Time"
          y1Label="Magnetization"
        />
      ) : null}
      <ResultTable
        columns={columns.map((column) => column === "time" || column === "time_s" ? "Time (s)" : column)}
        count={rows.length}
        label="Recorded scalar samples"
        row={(i) => rows[i]!}
      />
    </>
  );
}
