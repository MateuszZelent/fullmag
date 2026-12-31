"use client";

import { ChevronLeft, ChevronRight, Eye } from "lucide-react";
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
  formatDisplayUnitUiLabel,
  formatSweepAxisDisplayValue,
  normalizeWireDisplayUnit,
} from "@/shared/domain/study/sweepLoopModel";
import { Button } from "@/shared/ui/Button";
import { runScopedViewTransition } from "@/shared/utils/scopedViewTransition";

export const LARGE_SWEEP_THRESHOLD = 64;
export const SWEEP_TABLE_PAGE_SIZE = 50;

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

function cellLabelStyle(label: string): CSSProperties {
  return { "--fm-cell-label": cssStringLiteral(label) } as CSSProperties;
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
  const [pageIndex, setPageIndex] = useState(0);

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

  const pageCount = Math.max(
    1,
    Math.ceil(filteredRows.length / SWEEP_TABLE_PAGE_SIZE),
  );
  const safePageIndex = Math.min(pageIndex, pageCount - 1);
  const pageStart = safePageIndex * SWEEP_TABLE_PAGE_SIZE;
  const pageEnd = Math.min(filteredRows.length, pageStart + SWEEP_TABLE_PAGE_SIZE);
  const visibleRows = filteredRows.slice(pageStart, pageEnd);
  const isLargeSweep = allRows.length > LARGE_SWEEP_THRESHOLD;

  const axisHeaders = useMemo(
    () =>
      axes.map((axis) => {
        const wireUnit =
          normalizeWireDisplayUnit(axis.display_unit ?? axis.si_unit) || axis.si_unit;
        const unitLabel = formatDisplayUnitUiLabel(wireUnit);
        return {
          key: axis.name,
          label: `${axis.name} (${unitLabel})`,
          siTooltip: `SI unit: ${axis.si_unit} · target: ${axis.target_path}`,
        };
      }),
    [axes],
  );

  const handleFilterChange = (next: "all" | "retained_3d") => {
    if (next === filterMode) return;
    const apply = () => {
      setFilterMode(next);
      setPageIndex(0);
    };
    if (isLargeSweep) {
      apply();
      return;
    }
    runScopedViewTransition(wrapRef.current, apply);
  };

  const handlePageChange = (nextPage: number) => {
    const clamped = Math.max(0, Math.min(pageCount - 1, nextPage));
    if (clamped === safePageIndex) return;
    const apply = () => {
      setPageIndex(clamped);
    };
    if (isLargeSweep) {
      apply();
      return;
    }
    runScopedViewTransition(wrapRef.current, apply);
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
        <table
          className="fm-sweep-table"
          data-large-sweep={isLargeSweep ? "true" : undefined}
        >
          <caption className="fm-sweep-table__caption" id={captionId}>
            {sweepLabel || "Parametric sweep"} case schedule ({filteredRows.length}{" "}
            {filteredRows.length === 1 ? "case" : "cases"})
          </caption>
          <thead>
            <tr>
              <th scope="col">Case</th>
              {axisHeaders.map((header) => (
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
                {axes.map((axis, axisIdx) => {
                  const valSi = row.axisValuesSi[axis.name] ?? 0;
                  const formatted = formatSweepAxisDisplayValue(
                    valSi,
                    axis.si_unit,
                    axis.display_unit,
                  );
                  const headerLabel =
                    axisHeaders[axisIdx]?.label ?? `${axis.name} (${formatted.unitLabel})`;
                  return (
                    <td
                      key={axis.name}
                      className="fm-sweep-table__num"
                      style={cellLabelStyle(headerLabel)}
                      title={`SI: ${formatted.siText}`}
                    >
                      {formatted.displayText}
                    </td>
                  );
                })}
                <td style={cellLabelStyle("State")}>{row.stateLabel}</td>
                <td style={cellLabelStyle("3D Field")}>{row.retentionLabel}</td>
                <td
                  className="fm-sweep-table__actions"
                  style={cellLabelStyle("Actions")}
                >
                  <Button
                    size="sm"
                    type="button"
                    variant="secondary"
                    disabled={!onPreviewCaseIn3D}
                    disabledReason={onPreviewCaseIn3D ? undefined : "3D case preview is unavailable in this Inspector."}
                    onClick={() => onPreviewCaseIn3D?.(row)}
                  >
                    <Eye aria-hidden="true" data-icon="inline-start" size={12} />
                    Preview Case in 3D
                  </Button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      {filteredRows.length > SWEEP_TABLE_PAGE_SIZE ? (
        <div className="fm-sweep-table-footer">
          <span className="fm-sweep-table-footer__meta">
            Showing {pageStart + 1}–{pageEnd} of {filteredRows.length} cases (page{" "}
            {safePageIndex + 1} / {pageCount})
          </span>
          <div className="fm-sweep-table-toolbar__filters">
            <Button
              disabled={safePageIndex <= 0}
              size="sm"
              type="button"
              variant="ghost"
              onClick={() => handlePageChange(safePageIndex - 1)}
            >
              <ChevronLeft aria-hidden="true" data-icon="inline-start" size={12} />
              Previous
            </Button>
            <Button
              disabled={safePageIndex >= pageCount - 1}
              size="sm"
              type="button"
              variant="ghost"
              onClick={() => handlePageChange(safePageIndex + 1)}
            >
              Next
              <ChevronRight aria-hidden="true" data-icon="inline-end" size={12} />
            </Button>
          </div>
        </div>
      ) : null}
    </div>
  );
}
