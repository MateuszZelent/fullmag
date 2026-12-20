"use client";

import { Eye } from "lucide-react";
import { useId, useMemo, useRef, useState, type CSSProperties } from "react";

import type {
  StudyPipelineModalFieldRetentionPolicy,
  StudyPipelineSweepAxisSnapshot,
  StudyPipelineSweepCombinator,
  StudyPipelineSweepStatePolicy,
  SweepExpandedCaseRow,
} from "@/shared/domain/study/sweepLoopModel";
import {
  expandSweepCases,
  formatSweepAxisDisplayValue,
} from "@/shared/domain/study/sweepLoopModel";
import { Button } from "@/shared/ui/Button";
import { runScopedViewTransition } from "@/shared/utils/scopedViewTransition";

const LARGE_SWEEP_THRESHOLD = 64;
const PREVIEW_WINDOW_SIZE = 50;

export interface SweepCasePreviewTableProps {
  axes: readonly StudyPipelineSweepAxisSnapshot[];
  combinator: StudyPipelineSweepCombinator;
  statePolicy: StudyPipelineSweepStatePolicy;
  fieldRetention: StudyPipelineModalFieldRetentionPolicy;
  sweepLabel: string;
  onPreviewCaseIn3D?: (caseRow: SweepExpandedCaseRow) => void;
}

function cssStringLiteral(label: string): string {
  return JSON.stringify(label);
}

export function SweepCasePreviewTable({
  axes,
  combinator,
  statePolicy,
  fieldRetention,
  sweepLabel,
  onPreviewCaseIn3D,
}: SweepCasePreviewTableProps) {
  const captionId = useId();
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const [filterMode, setFilterMode] = useState<"all" | "retained_3d">("all");
  const [showAll, setShowAll] = useState(false);

  const allRows = useMemo(
    () => expandSweepCases(axes, combinator, statePolicy, fieldRetention),
    [axes, combinator, statePolicy, fieldRetention],
  );

  const retainedCount = useMemo(
    () => allRows.filter((row) => row.retain3DField).length,
    [allRows],
  );

  const filteredRows = useMemo(
    () =>
      filterMode === "retained_3d"
        ? allRows.filter((row) => row.retain3DField)
        : allRows,
    [allRows, filterMode],
  );

  const isTruncated =
    !showAll && filteredRows.length > LARGE_SWEEP_THRESHOLD;
  const visibleRows = isTruncated
    ? filteredRows.slice(0, PREVIEW_WINDOW_SIZE)
    : filteredRows;

  const columnHeaders = useMemo(() => {
    const axisHeaders = axes.map((axis) => {
      const unitLabel = (axis.display_unit ?? axis.si_unit).trim() || axis.si_unit;
      return {
        key: axis.name,
        label: `${axis.name} (${unitLabel})`,
        siTooltip: `SI unit: ${axis.si_unit} · target: ${axis.target_path}`,
      };
    });
    return {
      axisHeaders,
      trailingLabels: ["State", "3D Field", "Actions"] as const,
    };
  }, [axes]);

  const tableLabelVars = useMemo(() => {
    const vars: Record<string, string> = {};
    let colIdx = 2;
    for (const axisHeader of columnHeaders.axisHeaders) {
      vars[`--fm-col-label-${colIdx}`] = cssStringLiteral(axisHeader.label);
      colIdx += 1;
    }
    for (const label of columnHeaders.trailingLabels) {
      vars[`--fm-col-label-${colIdx}`] = cssStringLiteral(label);
      colIdx += 1;
    }
    return vars as CSSProperties;
  }, [columnHeaders]);

  const handleFilterChange = (next: "all" | "retained_3d") => {
    if (next === filterMode) return;
    runScopedViewTransition(wrapRef.current, () => {
      setFilterMode(next);
      setShowAll(false);
    });
  };

  const handleToggleShowAll = () => {
    runScopedViewTransition(wrapRef.current, () => {
      setShowAll((prev) => !prev);
    });
  };

  if (allRows.length === 0) {
    return (
      <div className="fm-study-stage-empty">
        No valid sweep cases to preview. Define at least one valid axis to generate the
        case schedule.
      </div>
    );
  }

  return (
    <div className="fm-sweep-table-shell">
      <div className="fm-sweep-table-toolbar">
        <span className="fm-sweep-table-toolbar__summary">
          {filteredRows.length} {filteredRows.length === 1 ? "case" : "cases"} in
          declared scan order
        </span>
        <div
          aria-label="Case table filter"
          className="fm-sweep-table-toolbar__filters"
          role="group"
        >
          <Button
            aria-pressed={filterMode === "all"}
            size="sm"
            type="button"
            variant={filterMode === "all" ? "secondary" : "ghost"}
            onClick={() => handleFilterChange("all")}
          >
            All ({allRows.length})
          </Button>
          <Button
            aria-pressed={filterMode === "retained_3d"}
            size="sm"
            type="button"
            variant={filterMode === "retained_3d" ? "secondary" : "ghost"}
            onClick={() => handleFilterChange("retained_3d")}
          >
            3D retained ({retainedCount})
          </Button>
        </div>
      </div>

      <div
        ref={wrapRef}
        aria-labelledby={captionId}
        className="fm-sweep-table-wrap"
        role="region"
        tabIndex={0}
      >
        <table className="fm-sweep-table" style={tableLabelVars}>
          <caption className="fm-sweep-table__caption" id={captionId}>
            {sweepLabel || "Parametric sweep"} case schedule ({filteredRows.length}{" "}
            {filteredRows.length === 1 ? "case" : "cases"})
          </caption>
          <thead>
            <tr>
              <th scope="col">Case</th>
              {columnHeaders.axisHeaders.map((header) => (
                <th key={header.key} scope="col" title={header.siTooltip}>
                  {header.label}
                </th>
              ))}
              <th scope="col">State</th>
              <th scope="col">3D Field</th>
              <th scope="col">Actions</th>
            </tr>
          </thead>
          <tbody>
            {visibleRows.map((row) => (
              <tr key={row.caseId}>
                <th scope="row" title={row.caseId}>
                  #{row.caseIndex}
                </th>
                {axes.map((axis) => {
                  const valSi = row.axisValuesSi[axis.name] ?? 0;
                  const formatted = formatSweepAxisDisplayValue(
                    valSi,
                    axis.si_unit,
                    axis.display_unit,
                  );
                  return (
                    <td
                      key={axis.name}
                      className="fm-sweep-table__num"
                      title={`SI: ${formatted.siText}`}
                    >
                      {formatted.displayText}
                    </td>
                  );
                })}
                <td>{row.stateLabel}</td>
                <td>{row.retentionLabel}</td>
                <td className="fm-sweep-table__actions">
                  <Button
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => onPreviewCaseIn3D?.(row)}
                  >
                    <Eye data-icon="inline-start" size={12} />
                    Preview Case in 3D
                  </Button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      {filteredRows.length > LARGE_SWEEP_THRESHOLD ? (
        <div className="fm-sweep-table-footer">
          <span className="fm-sweep-table-footer__meta">
            Showing {visibleRows.length} of {filteredRows.length} cases
          </span>
          <Button
            size="sm"
            type="button"
            variant="ghost"
            onClick={handleToggleShowAll}
          >
            {showAll
              ? `Show first ${PREVIEW_WINDOW_SIZE}`
              : `Show all ${filteredRows.length} cases`}
          </Button>
        </div>
      ) : null}
    </div>
  );
}
