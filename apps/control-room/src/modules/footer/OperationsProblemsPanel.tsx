"use client";

import {
  AlertOctagon,
  AlertTriangle,
  ArrowUpRight,
  Check,
  ChevronRight,
  CircleCheckBig,
  Copy,
  Info,
  RotateCcw,
} from "lucide-react";
import { useContext, useEffect, useMemo, useRef, useState } from "react";

import type { StageExecutionResource } from "@/kernel/api/apiTypes";
import {
  useSessionErrors,
  type SessionErrorEntry,
} from "@/kernel/diagnostics/sessionErrorStore";
import { KernelContext } from "@/kernel/KernelContext";
import {
  useGeometryDiagnosticsResource,
  useMeshBuildCurrent,
  useMeshBuildLatestSuccessful,
} from "@/kernel/resources/geometryLifecycleResources";
import {
  useCommandQueueResource,
  useStageExecutionResource,
} from "@/kernel/resources/studyRuntimeResources";
import { useSimulationPreparation } from "@/kernel/resources/useSimulationPreparation";
import { copyTextToClipboard } from "@/shared/browser/copyTextToClipboard";
import { Button } from "@/shared/ui/Button";

import {
  buildProblemsProjection,
  filterProblemRows,
  serializeProblemRow,
  serializeProblemsReport,
  type ProblemProjectionRow,
  type ProblemSeverityFilter,
  type ProblemSourceFilter,
  type ProblemsProjectionModel,
  type ProblemTargetAction,
} from "./operationsProblemsModel";

export interface ProblemsPanelCounts {
  readonly errorCount: number;
  readonly warningCount: number;
}

export function ProblemsPanel({
  onCountsChange,
  sessionErrors: propSessionErrors,
  stageExecution: propStageExecution,
}: {
  onCountsChange?: (counts: ProblemsPanelCounts) => void;
  sessionErrors?: readonly SessionErrorEntry[];
  stageExecution?: StageExecutionResource | null;
} = {}) {
  const kernel = useContext(KernelContext);
  const commandQueue = useCommandQueueResource();
  const geometryDiagnostics = useGeometryDiagnosticsResource();
  const latestSuccessfulMesh = useMeshBuildLatestSuccessful();
  const meshBuild = useMeshBuildCurrent();
  const preparation = useSimulationPreparation();
  const storeSessionErrors = useSessionErrors();
  const ownStageExecution = useStageExecutionResource({
    enabled: propStageExecution === undefined,
  });

  const effectiveSessionErrors = propSessionErrors ?? storeSessionErrors.entries;
  const effectiveStageExecution =
    propStageExecution !== undefined ? propStageExecution : ownStageExecution.data;

  const model = useMemo(
    () =>
      buildProblemsProjection({
        commandQueue: commandQueue.data,
        geometryDiagnostics: geometryDiagnostics.data,
        latestSuccessfulMesh: latestSuccessfulMesh.data,
        meshBuild: meshBuild.data,
        preparation: preparation.data,
        resources: [
          resourceState("Commands", commandQueue),
          resourceState("Geometry diagnostics", geometryDiagnostics),
          resourceState("Latest successful mesh", latestSuccessfulMesh),
          resourceState("Mesh builds", meshBuild),
          resourceState("Preparation", preparation),
        ],
        sessionErrors: effectiveSessionErrors,
        stageExecution: effectiveStageExecution,
      }),
    [
      commandQueue,
      effectiveSessionErrors,
      effectiveStageExecution,
      geometryDiagnostics,
      latestSuccessfulMesh,
      meshBuild,
      preparation,
    ],
  );

  useEffect(() => {
    onCountsChange?.({
      errorCount: model.errorCount,
      warningCount: model.warningCount,
    });
  }, [model.errorCount, model.warningCount, onCountsChange]);

  const handleNavigate = kernel
    ? (action: ProblemTargetAction) => {
        if (action.kind === "focus-object") {
          kernel.bus.emit("workspace:selection-changed", {
            selectionId: action.objectId,
            source: "footer",
          });
          kernel.bus.emit("explorer:tab-requested", {
            source: "footer",
            tab: "model",
          });
          return;
        }
        if (action.kind === "open-operations") {
          kernel.bus.emit("footer:tab-requested", {
            reason: action.reason,
            tab: "operations",
          });
          return;
        }
        kernel.bus.emit("footer:tab-requested", {
          reason: action.reason,
          tab: "logs",
        });
      }
    : undefined;

  return <ProblemsPanelView model={model} onNavigate={handleNavigate} />;
}

function resourceState(
  label: string,
  resource: { error: Error | null; status: string },
) {
  return { error: resource.error, label, status: resource.status };
}

function severityTone(
  severity: ProblemProjectionRow["severity"],
): "danger" | "info" | "warning" {
  if (severity === "error") return "danger";
  if (severity === "warning") return "warning";
  return "info";
}

function severityLabel(severity: ProblemProjectionRow["severity"]): string {
  if (severity === "error") return "Error";
  if (severity === "warning") return "Warning";
  return "Info";
}

function SeverityIcon({ severity }: { severity: ProblemProjectionRow["severity"] }) {
  if (severity === "error") {
    return <AlertOctagon size={12} aria-hidden="true" />;
  }
  if (severity === "warning") {
    return <AlertTriangle size={12} aria-hidden="true" />;
  }
  return <Info size={12} aria-hidden="true" />;
}

export function ProblemsPanelView({
  initialExpandedIds,
  model,
  onNavigate,
}: {
  initialExpandedIds?: readonly string[];
  model: ProblemsProjectionModel;
  onNavigate?: (action: ProblemTargetAction) => void;
}) {
  const [severityFilter, setSeverityFilter] =
    useState<ProblemSeverityFilter>("all");
  const [sourceFilter, setSourceFilter] =
    useState<ProblemSourceFilter>("all");
  const [query, setQuery] = useState("");
  const [expanded, setExpanded] = useState<Record<string, boolean>>(() =>
    Object.fromEntries((initialExpandedIds ?? []).map((id) => [id, true])),
  );
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [announcement, setAnnouncement] = useState("");
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
    };
  }, []);

  const availableSources = useMemo(() => {
    const seen = new Set<ProblemProjectionRow["source"]>();
    for (const row of model.rows) seen.add(row.source);
    return [...seen];
  }, [model.rows]);

  const effectiveSourceFilter: ProblemSourceFilter =
    sourceFilter !== "all" && !availableSources.includes(sourceFilter)
      ? "all"
      : sourceFilter;

  const visibleRows = useMemo(
    () =>
      filterProblemRows(model.rows, {
        query,
        severity: severityFilter,
        source: effectiveSourceFilter,
      }),
    [effectiveSourceFilter, model.rows, query, severityFilter],
  );

  const hasActiveFilter =
    severityFilter !== "all" ||
    effectiveSourceFilter !== "all" ||
    query.trim().length > 0;

  const announceCopy = (key: string, message: string) => {
    setCopiedId(key);
    setAnnouncement(message);
    if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    timerRef.current = window.setTimeout(() => {
      setCopiedId(null);
      setAnnouncement("");
    }, 2200);
  };

  const handleCopyReport = async () => {
    try {
      await copyTextToClipboard(serializeProblemsReport(visibleRows, model.gaps));
      announceCopy("all", `Copied ${visibleRows.length} problem entries.`);
    } catch {
      announceCopy("failed", "Could not copy problem report.");
    }
  };

  const handleCopyRow = async (row: ProblemProjectionRow) => {
    try {
      await copyTextToClipboard(serializeProblemRow(row));
      announceCopy(row.id, `Copied problem ${row.code}.`);
    } catch {
      announceCopy("failed", `Could not copy problem ${row.code}.`);
    }
  };

  const resetFilters = () => {
    setSeverityFilter("all");
    setSourceFilter("all");
    setQuery("");
  };

  return (
    <div
      className="fm-footer-pane fm-problems"
      data-footer-panel="problems"
      data-empty={model.rows.length === 0 ? "true" : "false"}
    >
      <div
        role="toolbar"
        aria-label="Problems filters and actions"
        className="fm-footer-toolbar fm-problems__toolbar"
      >
        <div
          role="group"
          aria-label="Filter by severity"
          className="fm-footer-toolbar__group"
        >
          <button
            type="button"
            className="fm-footer-chip fm-problems__chip"
            aria-pressed={severityFilter === "all"}
            onClick={() => setSeverityFilter("all")}
          >
            <span>All</span>
            <span className="fm-problems__chip-count">{model.rows.length}</span>
          </button>

          <button
            type="button"
            className="fm-footer-chip fm-problems__chip"
            data-tone="danger"
            aria-pressed={severityFilter === "error"}
            onClick={() => setSeverityFilter("error")}
          >
            <AlertOctagon size={12} aria-hidden="true" />
            <span>Errors</span>
            <span className="fm-problems__chip-count">{model.errorCount}</span>
          </button>

          <button
            type="button"
            className="fm-footer-chip fm-problems__chip"
            data-tone="warning"
            aria-pressed={severityFilter === "warning"}
            onClick={() => setSeverityFilter("warning")}
          >
            <AlertTriangle size={12} aria-hidden="true" />
            <span>Warnings</span>
            <span className="fm-problems__chip-count">{model.warningCount}</span>
          </button>

          {model.infoCount > 0 || severityFilter === "info" ? (
            <button
              type="button"
              className="fm-footer-chip fm-problems__chip"
              data-tone="info"
              aria-pressed={severityFilter === "info"}
              onClick={() => setSeverityFilter("info")}
            >
              <Info size={12} aria-hidden="true" />
              <span>Info</span>
              <span className="fm-problems__chip-count">{model.infoCount}</span>
            </button>
          ) : null}
        </div>

        {availableSources.length > 1 ? (
          <select
            aria-label="Filter by source"
            className="fm-problems__select"
            value={effectiveSourceFilter}
            onChange={(event) =>
              setSourceFilter(event.currentTarget.value as ProblemSourceFilter)
            }
          >
            <option value="all">All sources</option>
            {availableSources.map((source) => (
              <option key={source} value={source}>
                {source}
              </option>
            ))}
          </select>
        ) : null}

        <input
          type="search"
          aria-label="Search problems"
          className="fm-footer-search fm-problems__search"
          placeholder="Search code, message, detail…"
          value={query}
          onChange={(event) => setQuery(event.currentTarget.value)}
        />

        <div className="fm-problems__toolbar-end">
          {hasActiveFilter ? (
            <span className="fm-problems__visible-count">
              {visibleRows.length}/{model.rows.length} shown
            </span>
          ) : null}

          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="fm-problems__copy-report"
            disabled={visibleRows.length === 0 && model.gaps.length === 0}
            onClick={() => void handleCopyReport()}
          >
            {copiedId === "all" ? (
              <Check size={12} aria-hidden="true" />
            ) : (
              <Copy size={12} aria-hidden="true" />
            )}
            <span>Copy report</span>
          </Button>
        </div>
      </div>

      <ProjectionGaps gaps={model.gaps} />

      <div className="fm-problems__body">
        {model.rows.length === 0 ? (
          <div className="fm-footer-empty-strip fm-problems__healthy" role="status">
            <CircleCheckBig size={16} aria-hidden="true" className="fm-problems__healthy-icon" />
            <div className="fm-problems__healthy-copy">
              <span className="fm-problems__healthy-title">No published problems.</span>
              <span className="fm-problems__healthy-meta">
                Geometry, mesh, preparation, and command checks are clear.
              </span>
            </div>
          </div>
        ) : visibleRows.length === 0 ? (
          <div className="fm-footer-empty-strip fm-problems__filtered-empty" role="status">
            <span>No problems match the current filter.</span>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              onClick={resetFilters}
            >
              <RotateCcw size={12} aria-hidden="true" />
              <span>Reset filters</span>
            </Button>
          </div>
        ) : (
          <section
            className="fm-footer-card fm-problems__card"
            data-category="problems"
            aria-label="Problems"
          >
            <div
              className="fm-footer-scroll fm-problems__scroll"
              tabIndex={0}
              role="region"
              aria-label="Problems list"
            >
              <ul className="fm-problems__list">
                {visibleRows.map((row) => (
                  <ProblemListItem
                    key={row.id}
                    copied={copiedId === row.id}
                    expanded={Boolean(expanded[row.id])}
                    row={row}
                    onCopy={() => void handleCopyRow(row)}
                    onNavigate={onNavigate}
                    onToggle={() =>
                      setExpanded((current) => ({
                        ...current,
                        [row.id]: !current[row.id],
                      }))
                    }
                  />
                ))}
              </ul>
            </div>
          </section>
        )}
      </div>

      <span className="fm-footer-live-region" role="status" aria-live="polite">
        {announcement}
      </span>
    </div>
  );
}

function ProblemListItem({
  copied,
  expanded,
  onCopy,
  onNavigate,
  onToggle,
  row,
}: {
  copied: boolean;
  expanded: boolean;
  onCopy: () => void;
  onNavigate?: (action: ProblemTargetAction) => void;
  onToggle: () => void;
  row: ProblemProjectionRow;
}) {
  const detailId = `fm-problem-detail-${row.id.replace(/[^a-zA-Z0-9_-]/g, "_")}`;
  const tone = severityTone(row.severity);

  return (
    <li
      className="fm-problems__item"
      data-problem-id={row.id}
      data-severity={row.severity}
      data-expanded={expanded ? "true" : "false"}
    >
      <div className="fm-problems__row">
        <button
          type="button"
          className="fm-problems__toggle"
          aria-expanded={expanded}
          aria-controls={detailId}
          aria-label={`${expanded ? "Collapse" : "Expand"} details for ${row.code}`}
          onClick={onToggle}
        >
          <ChevronRight size={13} aria-hidden="true" />
        </button>

        <span className="fm-footer-badge fm-problems__severity" data-tone={tone}>
          <SeverityIcon severity={row.severity} />
          <span>{severityLabel(row.severity)}</span>
        </span>

        <span className="fm-problems__source">{row.source}</span>

        <code className="fm-problems__code" title={row.code}>
          {row.code}
        </code>

        <button
          type="button"
          className="fm-problems__message"
          aria-expanded={expanded}
          aria-controls={detailId}
          title={row.message}
          onClick={onToggle}
        >
          {row.message}
        </button>

        <span className="fm-problems__revision" title={`Revision ${row.revision}`}>
          {row.revision === "live" || row.revision.startsWith("×")
            ? row.revision
            : `rev ${row.revision}`}
        </span>

        <div className="fm-problems__row-actions">
          {row.targetAction && onNavigate ? (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="fm-problems__jump"
              onClick={() => onNavigate(row.targetAction!)}
            >
              <span>{row.targetAction.label}</span>
              <ArrowUpRight size={11} aria-hidden="true" />
            </Button>
          ) : null}

          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="fm-problems__copy-btn"
            aria-label={`Copy error report for ${row.code}`}
            title="Copy error report"
            onClick={onCopy}
          >
            {copied ? (
              <Check size={12} aria-hidden="true" />
            ) : (
              <Copy size={12} aria-hidden="true" />
            )}
          </Button>
        </div>
      </div>

      {expanded ? (
        <div className="fm-problems__detail" id={detailId}>
          <p className="fm-problems__detail-message">{row.message}</p>
          <p className="fm-problems__detail-context">{row.detail}</p>
          <dl className="fm-problems__meta-grid">
            <div>
              <dt>Source</dt>
              <dd>{row.source}</dd>
            </div>
            <div>
              <dt>Code</dt>
              <dd>{row.code}</dd>
            </div>
            <div>
              <dt>Revision</dt>
              <dd>{row.revision}</dd>
            </div>
            {row.objectId ? (
              <div>
                <dt>Object</dt>
                <dd>{row.objectId}</dd>
              </div>
            ) : null}
            {row.geometryPath ? (
              <div>
                <dt>Geometry path</dt>
                <dd>{row.geometryPath}</dd>
              </div>
            ) : null}
            {row.stageId ? (
              <div>
                <dt>Stage</dt>
                <dd>{row.stageId}</dd>
              </div>
            ) : null}
            {row.commandId ? (
              <div>
                <dt>Command</dt>
                <dd>{row.commandKind ? `${row.commandKind} (${row.commandId})` : row.commandId}</dd>
              </div>
            ) : null}
            {row.correlationId ? (
              <div>
                <dt>Correlation</dt>
                <dd>{row.correlationId}</dd>
              </div>
            ) : null}
            {row.blocks && row.blocks.length > 0 ? (
              <div>
                <dt>Blocks</dt>
                <dd>{row.blocks.join(", ")}</dd>
              </div>
            ) : null}
          </dl>
          <div className="fm-problems__detail-actions">
            <Button
              type="button"
              size="sm"
              variant="secondary"
              onClick={onCopy}
            >
              {copied ? (
                <Check size={12} aria-hidden="true" />
              ) : (
                <Copy size={12} aria-hidden="true" />
              )}
              <span>{copied ? "Copied" : "Copy error report"}</span>
            </Button>
            {row.targetAction && onNavigate ? (
              <Button
                type="button"
                size="sm"
                variant="ghost"
                onClick={() => onNavigate(row.targetAction!)}
              >
                <span>{row.targetAction.label}</span>
                <ArrowUpRight size={12} aria-hidden="true" />
              </Button>
            ) : null}
            {onNavigate && row.source !== "Geometry" && row.targetAction?.kind !== "open-logs" ? (
              <Button
                type="button"
                size="sm"
                variant="ghost"
                onClick={() =>
                  onNavigate({
                    kind: "open-logs",
                    label: "Open Logs",
                    reason: row.commandId ?? row.code,
                  })
                }
              >
                <span>Open Logs</span>
                <ArrowUpRight size={12} aria-hidden="true" />
              </Button>
            ) : null}
          </div>
        </div>
      ) : null}
    </li>
  );
}

function ProjectionGaps({ gaps }: { gaps: readonly string[] }) {
  if (gaps.length === 0) return null;
  return (
    <div className="fm-problems__gaps" role="status">
      <AlertTriangle size={13} aria-hidden="true" />
      <span>Projection incomplete: {gaps.join(" · ")}</span>
    </div>
  );
}
