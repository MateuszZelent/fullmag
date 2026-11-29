"use client";

import {
  AlertOctagon,
  AlertTriangle,
  ArrowDownToLine,
  Bug,
  Check,
  Copy,
  Info,
  Pause,
  RotateCcw,
} from "lucide-react";
import { type Ref, useEffect, useMemo, useRef, useState } from "react";

import { copyTextToClipboard } from "@/shared/browser/copyTextToClipboard";
import { Button } from "@/shared/ui/Button";

import type { MeshJobsLogRow } from "./meshJobsModel";
import {
  countMeshBuildLogLevels,
  filterMeshBuildLogRows,
  isLogScrolledToBottom,
  serializeMeshBuildLogRows,
  type MeshBuildLogConsoleFilters,
  type MeshBuildLogLevelCounts,
} from "./MeshBuildLogConsole.model";

type MeshBuildLogCopyStatus = "copied" | "failed" | "idle";

function meshBuildLogRowBaseKey(entry: MeshJobsLogRow): string {
  return [
    entry.time,
    entry.level,
    entry.source ?? "",
    entry.phaseId ?? "",
    entry.commandId ?? "",
    entry.message,
  ].join(":");
}

function normalizeLogLevel(level: string): "debug" | "error" | "info" | "warn" {
  const token = level.trim().toLowerCase();
  if (token === "error") return "error";
  if (token === "warn" || token === "warning") return "warn";
  if (token === "debug") return "debug";
  return "info";
}

function LogLevelIcon({ level }: { level: "debug" | "error" | "info" | "warn" }) {
  switch (level) {
    case "error":
      return <AlertOctagon size={11} aria-hidden="true" />;
    case "warn":
      return <AlertTriangle size={11} aria-hidden="true" />;
    case "debug":
      return <Bug size={11} aria-hidden="true" />;
    default:
      return <Info size={11} aria-hidden="true" />;
  }
}

const DEFAULT_FILTERS: MeshBuildLogConsoleFilters = {
  level: "all",
  query: "",
  source: "all",
};

export function MeshBuildLogConsole({ rows }: { rows: MeshJobsLogRow[] }) {
  const [filters, setFilters] =
    useState<MeshBuildLogConsoleFilters>(DEFAULT_FILTERS);
  const [copyStatus, setCopyStatus] = useState<MeshBuildLogCopyStatus>("idle");
  const [autoScrollPaused, setAutoScrollPaused] = useState(false);
  const logRef = useRef<HTMLDivElement | null>(null);
  const copyTimerRef = useRef<number | null>(null);

  const levelCounts = useMemo(() => countMeshBuildLogLevels(rows), [rows]);
  const visibleRows = useMemo(
    () => filterMeshBuildLogRows(rows, filters),
    [filters, rows],
  );

  useEffect(() => {
    const logElement = logRef.current;
    if (!logElement || autoScrollPaused) return;
    logElement.scrollTop = logElement.scrollHeight;
  }, [autoScrollPaused, visibleRows]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const copyVisibleRows = async () => {
    const text = serializeMeshBuildLogRows(visibleRows);
    try {
      await copyTextToClipboard(text);
      setCopyStatus("copied");
    } catch {
      setCopyStatus("failed");
    }
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = window.setTimeout(() => setCopyStatus("idle"), 2000);
  };

  const toggleAutoScroll = () => {
    setAutoScrollPaused((paused) => {
      const nextPaused = !paused;
      if (!nextPaused && logRef.current) {
        logRef.current.scrollTop = logRef.current.scrollHeight;
      }
      return nextPaused;
    });
  };

  return (
    <MeshBuildLogConsoleView
      autoScrollPaused={autoScrollPaused}
      copyStatus={copyStatus}
      filters={filters}
      levelCounts={levelCounts}
      logRef={logRef}
      rows={visibleRows}
      totalRows={rows.length}
      onCopy={() => void copyVisibleRows()}
      onFiltersChange={setFilters}
      onLogScroll={(element) =>
        setAutoScrollPaused(!isLogScrolledToBottom(element))
      }
      onToggleAutoScroll={toggleAutoScroll}
    />
  );
}

export function MeshBuildLogConsoleView({
  autoScrollPaused = false,
  copyStatus,
  filters,
  levelCounts,
  logRef,
  rows,
  totalRows,
  onCopy,
  onFiltersChange,
  onLogScroll,
  onToggleAutoScroll,
}: {
  autoScrollPaused?: boolean;
  copyStatus: MeshBuildLogCopyStatus;
  filters: MeshBuildLogConsoleFilters;
  levelCounts?: MeshBuildLogLevelCounts;
  logRef?: Ref<HTMLDivElement>;
  rows: MeshJobsLogRow[];
  totalRows: number;
  onCopy: () => void;
  onFiltersChange: (filters: MeshBuildLogConsoleFilters) => void;
  onLogScroll?: (element: HTMLDivElement) => void;
  onToggleAutoScroll?: () => void;
}) {
  const hasActiveFilter =
    filters.source !== "all" ||
    filters.level !== "all" ||
    filters.query.trim().length > 0;

  const rowKeyCounts = new Map<string, number>();
  const keyedRows = rows.map((entry) => {
    const base = meshBuildLogRowBaseKey(entry);
    const seen = rowKeyCounts.get(base) ?? 0;
    rowKeyCounts.set(base, seen + 1);
    return {
      entry,
      key: seen === 0 ? base : `${base}#${seen}`,
    };
  });

  return (
    <div className="fm-mesh-build-log-console">
      <div
        role="group"
        className="fm-footer-toolbar fm-mesh-log__toolbar"
        aria-label="Mesh build log filters"
      >
        <label className="fm-mesh-log__field">
          <span className="fm-visually-hidden">Source</span>
          <select
            aria-label="Source"
            className="fm-mesh-log__select"
            value={filters.source}
            onChange={(event) =>
              onFiltersChange({
                ...filters,
                source: event.currentTarget.value as MeshBuildLogConsoleFilters["source"],
              })
            }
          >
            <option value="all">All sources</option>
            <option value="mesh">Mesh</option>
            <option value="gmsh">Gmsh</option>
          </select>
        </label>

        <label className="fm-mesh-log__field">
          <span className="fm-visually-hidden">Level</span>
          <select
            aria-label="Level"
            className="fm-mesh-log__select"
            value={filters.level}
            onChange={(event) =>
              onFiltersChange({
                ...filters,
                level: event.currentTarget.value as MeshBuildLogConsoleFilters["level"],
              })
            }
          >
            <option value="all">
              All levels{levelCounts ? ` (${levelCounts.all})` : ""}
            </option>
            <option value="error">
              Error{levelCounts && levelCounts.error > 0 ? ` (${levelCounts.error})` : ""}
            </option>
            <option value="warn">
              Warn{levelCounts && levelCounts.warn > 0 ? ` (${levelCounts.warn})` : ""}
            </option>
            <option value="info">
              Info{levelCounts && levelCounts.info > 0 ? ` (${levelCounts.info})` : ""}
            </option>
            <option value="debug">
              Debug{levelCounts && levelCounts.debug > 0 ? ` (${levelCounts.debug})` : ""}
            </option>
          </select>
        </label>

        <label className="fm-mesh-log__search-wrap">
          <span className="fm-visually-hidden">Search mesh build log</span>
          <input
            aria-label="Search mesh build log"
            className="fm-footer-search fm-mesh-log__search"
            placeholder="Filter logs…"
            type="search"
            value={filters.query}
            onChange={(event) =>
              onFiltersChange({ ...filters, query: event.currentTarget.value })
            }
          />
        </label>

        <div className="fm-mesh-log__actions">
          <button
            type="button"
            className="fm-footer-chip fm-mesh-log__follow"
            aria-pressed={!autoScrollPaused}
            title={autoScrollPaused ? "Resume auto-scroll to newest log entries" : "Pause auto-scroll"}
            onClick={onToggleAutoScroll}
          >
            {autoScrollPaused ? (
              <Pause size={12} aria-hidden="true" />
            ) : (
              <ArrowDownToLine size={12} aria-hidden="true" />
            )}
            <span>{autoScrollPaused ? "Paused" : "Follow"}</span>
          </button>

          <Button
            size="sm"
            type="button"
            variant="ghost"
            className="fm-mesh-log__copy"
            disabled={rows.length === 0}
            onClick={onCopy}
          >
            {copyStatus === "copied" ? (
              <Check size={12} aria-hidden="true" />
            ) : (
              <Copy size={12} aria-hidden="true" />
            )}
            <span>Copy visible log</span>
          </Button>
        </div>

        <span className="fm-mesh-log__meta" role="status" aria-live="polite">
          {rows.length}/{totalRows} visible
          {autoScrollPaused ? " · auto-scroll paused" : ""}
          {copyStatus === "copied" ? " · copied" : ""}
          {copyStatus === "failed" ? " · copy failed" : ""}
        </span>
      </div>

      {rows.length > 0 ? (
        <div
          ref={logRef}
          tabIndex={0}
          role="region"
          aria-label="Mesh build log entries"
          className="fm-footer-scroll fm-mesh-log__scroll"
          onScroll={(event) => onLogScroll?.(event.currentTarget)}
        >
          <table aria-label="Mesh build log entries" className="fm-mesh-log__table">
            <thead>
              <tr>
                <th scope="col" className="fm-mesh-log__col-time">Time</th>
                <th scope="col" className="fm-mesh-log__col-level">Level</th>
                <th scope="col" className="fm-mesh-log__col-source">Source</th>
                <th scope="col">Message</th>
              </tr>
            </thead>
            <tbody>
              {keyedRows.map(({ entry, key }) => {
                const level = normalizeLogLevel(entry.level);
                return (
                  <tr
                    className="fm-mesh-log__row"
                    data-level={level}
                    key={key}
                  >
                    <td className="fm-mesh-log__col-time">
                      <time>{entry.time}</time>
                    </td>
                    <td className="fm-mesh-log__col-level" data-level={entry.level}>
                      <span className="fm-mesh-log__level-pill" data-level={level}>
                        <LogLevelIcon level={level} />
                        <span>{entry.level}</span>
                      </span>
                    </td>
                    <td className="fm-mesh-log__col-source">
                      {[entry.source, entry.phaseId].filter(Boolean).join(" / ") || "-"}
                    </td>
                    <td className="fm-mesh-log__message">{entry.message}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      ) : (
        <div className="fm-footer-empty-strip fm-mesh-log__empty" role="status">
          <span>
            {totalRows > 0 && hasActiveFilter
              ? "No mesh build log entries match the current filter."
              : "No mesh build log entries."}
          </span>
          {totalRows > 0 && hasActiveFilter ? (
            <Button
              size="sm"
              type="button"
              variant="ghost"
              onClick={() => onFiltersChange(DEFAULT_FILTERS)}
            >
              <RotateCcw size={12} aria-hidden="true" />
              <span>Reset filters</span>
            </Button>
          ) : null}
        </div>
      )}
    </div>
  );
}
