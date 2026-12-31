"use client";

import type { JSX } from "react";
import { LineChart } from "lucide-react";

import type { AnalyzeModuleWorkspaceProps } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { EmptyState } from "@/shared/ui/EmptyState";

import type { TimeTracesComputedResult } from "../timeTracesModel";

export interface TimeTracesWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly result?: TimeTracesComputedResult | null;
}

export function TimeTracesWorkspace({ result }: TimeTracesWorkspaceProps): JSX.Element {
  if (!result || result.series.length === 0) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.time-traces">
        <EmptyState
          icon={<LineChart size={22} />}
          heading="Time Traces & Data Tables"
          description="Select a saved stage table or trajectory source and configure columns, time window, baseline, or detrend in the Inspector."
        />
      </div>
    );
  }

  return (
    <div
      className="fm-analysis-plots"
      data-module="analysis.time-traces"
      style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-3)" }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
        <Badge variant="accent">
          {result.stageId} · {result.tableId}
        </Badge>
        <Badge variant="secondary">Rev {result.revision}</Badge>
        <Badge variant={result.sampling.status === "uniform" ? "success" : "warning"}>
          {result.sampling.status === "uniform"
            ? `Uniform Δt = ${result.sampling.dtMedianS.toExponential(2)} s`
            : "Irregular time sampling"}
        </Badge>
        <Badge variant="default">
          {result.windowedRowCount} / {result.totalInputRows} rows
        </Badge>
      </div>

      {result.warnings.length > 0 && (
        <div
          role="status"
          style={{
            padding: "var(--fm-space-2) var(--fm-space-3)",
            border: "1px solid var(--fm-warning)",
            borderRadius: "var(--fm-radius-md)",
            background: "var(--fm-bg-surface)",
            color: "var(--fm-warning-text)",
            fontSize: "var(--fm-font-size-xs)",
          }}
        >
          {result.warnings.join(" ")}
        </div>
      )}

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 220px), 1fr))",
          gap: "var(--fm-space-2)",
        }}
      >
        {result.series.map((s) => (
          <div
            key={s.columnId}
            style={{
              padding: "var(--fm-space-3)",
              border: "1px solid var(--fm-border-subtle)",
              borderRadius: "var(--fm-radius-md)",
              background: "var(--fm-bg-surface)",
            }}
          >
            <div style={{ fontWeight: 600, fontSize: "var(--fm-font-size-sm)" }}>
              {s.label} ({s.unitSi})
            </div>
            <div style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-secondary)" }}>
              Min: {s.minSi.toExponential(3)} · Max: {s.maxSi.toExponential(3)} · RMS:{" "}
              {s.rmsSi.toExponential(3)}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}
