"use client";

import {
  Activity,
  AlertCircle,
  AlertTriangle,
  ArrowDownToLine,
  ArrowDownWideNarrow,
  ArrowUpFromLine,
  ArrowUpNarrowWide,
  ArrowUpToLine,
  Check,
  CheckCircle2,
  ChevronsUpDown,
  Copy,
  Info,
  Maximize2,
  Pause,
  RotateCcw,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";

import type { CommandDetailResource } from "@/kernel/api/apiTypes";
import type { RequestDiagnosticEntry } from "@/kernel/api/RequestDiagnosticsController";
import { useCommandDetailResource } from "@/kernel/resources/studyRuntimeResources";
import type { ResourceResult } from "@/kernel/resources/resourceTypes";
import { copyTextToClipboard } from "@/shared/browser/copyTextToClipboard";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";

import {
  buildTransportMessagePreview,
  buildTransportTrafficSummary,
  formatTransportByteSize,
  formatTransportDuration,
  formatTransportRate,
  formatTransportTimestamp,
  formatTransportTimestampSignature,
  formatTransportWindow,
  type FooterLogSort,
  type FooterLogSortKey,
  isTransportErrorEntry,
  resolveTransportCorrelation,
  serializeTransportEntry,
  sortTransportEntries,
  summarizeTransportPath,
} from "./footerModel";

export interface TransportLogTableProps {
  entries: RequestDiagnosticEntry[];
  hasActiveFilters?: boolean;
  onResetFilters?: () => void;
  paused?: boolean;
  searchQuery?: string;
  totalCount?: number;
}

export function TransportLogTable({
  entries,
  hasActiveFilters = false,
  onResetFilters,
  paused = false,
  searchQuery = "",
  totalCount,
}: TransportLogTableProps) {
  const [selectedEntry, setSelectedEntry] =
    useState<RequestDiagnosticEntry | null>(null);
  const [sort, setSort] = useState<FooterLogSort>({
    direction: "desc",
    key: "time",
  });
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [announcement, setAnnouncement] = useState("");
  const [isScrolledAway, setIsScrolledAway] = useState(false);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const parentRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const sortedEntries = useMemo(
    () => sortTransportEntries(entries, sort),
    [entries, sort],
  );
  const trafficSummary = useMemo(
    () => buildTransportTrafficSummary(entries),
    [entries],
  );
  const errorCount = useMemo(
    () => entries.filter(isTransportErrorEntry).length,
    [entries],
  );

  // TanStack Virtual intentionally returns imperative callbacks; React Compiler
  // must leave this hook boundary unmemoized.
  // eslint-disable-next-line react-hooks/incompatible-library
  const rowVirtualizer = useVirtualizer({
    count: sortedEntries.length,
    estimateSize: () => 28,
    getScrollElement: () => parentRef.current,
    initialRect: { height: 220, width: 840 },
    overscan: 8,
  });

  const handleCopyEntry = useCallback(async (entry: RequestDiagnosticEntry) => {
    try {
      await copyTextToClipboard(serializeTransportEntry(entry));
      setCopiedId(entry.id);
      setAnnouncement(
        `Copied ${buildTransportMessagePreview(entry)} to clipboard.`,
      );
    } catch {
      setAnnouncement("Failed to copy transport log entry.");
    }
    if (copyTimerRef.current !== null) {
      clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = setTimeout(() => {
      setCopiedId(null);
      copyTimerRef.current = null;
    }, 1800);
  }, []);

  const handleJumpToLatest = useCallback(() => {
    const el = parentRef.current;
    if (el) {
      el.scrollTop = 0;
    }
    setIsScrolledAway(false);
    setAnnouncement("Jumped to latest transport events.");
  }, []);

  const handleScroll = useCallback(() => {
    const el = parentRef.current;
    if (!el) return;
    setIsScrolledAway(el.scrollTop > 40);
  }, []);

  const isFilteredEmpty =
    entries.length === 0 && (hasActiveFilters || searchQuery.trim().length > 0);

  return (
    <>
      {entries.length === 0 ? (
        <div className="fm-footer__empty fm-footer-log__empty" role="status">
          <Activity size={14} aria-hidden="true" />
          <span className="fm-footer-log__empty-text">
            {isFilteredEmpty
              ? "No transport events match the active filters."
              : "No transport events captured yet."}
          </span>
          {isFilteredEmpty && onResetFilters ? (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              onClick={onResetFilters}
            >
              <RotateCcw size={12} aria-hidden="true" />
              Reset filters
            </Button>
          ) : null}
        </div>
      ) : (
        <>
          <div
            role="group"
            className="fm-footer-traffic"
            aria-label="Transport traffic summary"
          >
            <div className="fm-footer-traffic__metric">
              <span>Window</span>
              <strong>{formatTransportWindow(trafficSummary.windowMs)}</strong>
            </div>
            <div className="fm-footer-traffic__metric">
              <span>Events</span>
              <strong>
                {typeof totalCount === "number" && totalCount > entries.length
                  ? `${entries.length}/${totalCount}`
                  : trafficSummary.totalCount}
              </strong>
            </div>
            <div className="fm-footer-traffic__metric fm-footer-traffic__metric--secondary">
              <span>Rate</span>
              <strong>
                {formatTransportRate(trafficSummary.estimatedEventsPerMinute)}
              </strong>
            </div>
            <div className="fm-footer-traffic__metric fm-footer-traffic__metric--secondary">
              <span>TX / RX</span>
              <strong>
                {trafficSummary.txCount} / {trafficSummary.rxCount}
              </strong>
            </div>
            <div className="fm-footer-traffic__metric fm-footer-traffic__metric--tertiary">
              <span>HTTP / WS / Perf</span>
              <strong>
                {trafficSummary.httpCount} / {trafficSummary.websocketCount} /{" "}
                {trafficSummary.performanceCount}
              </strong>
            </div>
            <div className="fm-footer-traffic__metric">
              <span>Payload</span>
              <strong>{formatTransportByteSize(trafficSummary.byteLength)}</strong>
            </div>

            {errorCount > 0 ? (
              <div className="fm-footer-traffic__pill" data-tone="danger">
                <AlertCircle size={12} aria-hidden="true" />
                <span>{errorCount} err</span>
              </div>
            ) : null}

            {paused ? (
              <div className="fm-footer-traffic__pill" data-tone="warning">
                <Pause size={11} aria-hidden="true" />
                <span>Paused</span>
              </div>
            ) : null}

            {trafficSummary.topEndpoints.length > 0 ? (
              <ol
                className="fm-footer-traffic__top"
                aria-label="Top transport targets"
              >
                {trafficSummary.topEndpoints.slice(0, 2).map((endpoint) => (
                  <li key={endpoint.label}>
                    <span tabIndex={0} title={endpoint.label}>
                      {endpoint.label}
                    </span>
                    <strong>
                      {endpoint.count}x ·{" "}
                      {formatTransportByteSize(endpoint.byteLength)}
                    </strong>
                  </li>
                ))}
              </ol>
            ) : null}

            {isScrolledAway ? (
              <Button
                type="button"
                size="sm"
                variant="ghost"
                className="fm-footer-traffic__latest"
                aria-label="Jump to latest transport event"
                onClick={handleJumpToLatest}
              >
                <ArrowUpToLine size={12} aria-hidden="true" />
                Latest
              </Button>
            ) : null}
          </div>

          <div
            className="fm-footer-log"
            ref={parentRef}
            role="table"
            aria-label="Transport logs"
            tabIndex={0}
            onScroll={handleScroll}
          >
            <div
              className="fm-footer-log__row fm-footer-log__row--header"
              role="row"
            >
              <SortableHeader
                label="Time"
                sort={sort}
                sortKey="time"
                onSort={setSort}
              />
              <span role="columnheader" className="fm-footer-log__col-message">
                Message
              </span>
              <SortableHeader
                label="Dir"
                sort={sort}
                sortKey="direction"
                onSort={setSort}
              />
              <SortableHeader
                className="fm-footer-log__col-channel"
                label="Channel"
                sort={sort}
                sortKey="channel"
                onSort={setSort}
              />
              <SortableHeader
                label="Status"
                sort={sort}
                sortKey="status"
                onSort={setSort}
              />
              <SortableHeader
                className="fm-footer-log__col-size"
                label="Size"
                sort={sort}
                sortKey="size"
                onSort={setSort}
              />
              <SortableHeader
                label="Latency"
                sort={sort}
                sortKey="latency"
                onSort={setSort}
              />
              <span role="columnheader" className="fm-footer-log__col-copy">
                <span className="fm-visually-hidden">Copy</span>
              </span>
            </div>

            <div
              className="fm-footer-log__virtual-body"
              style={{
                height: `${Math.max(rowVirtualizer.getTotalSize(), sortedEntries.length * 28)}px`,
                position: "relative",
                width: "100%",
              }}
            >
              {(rowVirtualizer.getVirtualItems().length > 0
                ? rowVirtualizer.getVirtualItems().map((item) => ({
                    index: item.index,
                    measure: true,
                    start: item.start,
                  }))
                : sortedEntries.slice(0, 20).map((_, index) => ({
                    index,
                    measure: false,
                    start: index * 28,
                  }))
              ).map((virtualRow) => {
                const entry = sortedEntries[virtualRow.index];
                if (!entry) return null;
                const statusTone = resolveTransportStatusTone(entry);
                const isSelected = selectedEntry?.id === entry.id;
                const isCopied = copiedId === entry.id;
                const preview = buildTransportMessagePreview(entry);

                return (
                  <div
                    className="fm-footer-log__row"
                    role="row"
                    key={entry.id}
                    data-index={virtualRow.index}
                    data-selected={isSelected ? "true" : undefined}
                    data-tone={statusTone}
                    ref={
                      virtualRow.measure
                        ? rowVirtualizer.measureElement
                        : undefined
                    }
                    style={{
                      left: 0,
                      position: "absolute",
                      top: 0,
                      transform: `translateY(${virtualRow.start}px)`,
                      width: "100%",
                    }}
                  >
                    <time
                      role="cell"
                      className="fm-footer-log__time"
                      dateTime={formatTransportTimestampSignature(
                        entry.timestampMs,
                      )}
                      title={formatTransportTimestampSignature(
                        entry.timestampMs,
                      )}
                    >
                      {formatTransportTimestamp(entry.timestampMs)}
                    </time>
                    <span role="cell" className="fm-footer-log__message-cell">
                      <button
                        type="button"
                        className="fm-footer-log__message"
                        onClick={() => setSelectedEntry(entry)}
                        aria-label={`Inspect ${preview}`}
                        title={summarizeTransportPath(entry)}
                      >
                        <span className="fm-footer-log__message-text">
                          {preview}
                        </span>
                        <Maximize2
                          size={11}
                          className="fm-footer-log__inspect-icon"
                          aria-hidden="true"
                        />
                      </button>
                    </span>
                    <span role="cell">
                      <DirectionBadge entry={entry} />
                    </span>
                    <span role="cell" className="fm-footer-log__col-channel">
                      <span
                        className="fm-footer-log__channel"
                        data-channel={entry.channel}
                      >
                        {formatChannelLabel(entry.channel)}
                      </span>
                    </span>
                    <span role="cell">
                      <TransportStatusBadge entry={entry} tone={statusTone} />
                    </span>
                    <span
                      role="cell"
                      className="fm-footer-log__col-size fm-footer-log__numeric"
                    >
                      {formatTransportByteSize(entry.byteLength)}
                    </span>
                    <span role="cell" className="fm-footer-log__numeric">
                      {formatTransportDuration(entry.durationMs)}
                    </span>
                    <span role="cell" className="fm-footer-log__col-copy">
                      <button
                        type="button"
                        className="fm-footer-log__copy-btn"
                        aria-label={`Copy ${preview}`}
                        title="Copy entry JSON"
                        onClick={() => void handleCopyEntry(entry)}
                      >
                        {isCopied ? (
                          <Check size={12} aria-hidden="true" />
                        ) : (
                          <Copy size={12} aria-hidden="true" />
                        )}
                      </button>
                    </span>
                  </div>
                );
              })}
            </div>
          </div>
        </>
      )}

      <span className="fm-footer-live-region" role="status" aria-live="polite">
        {announcement}
      </span>

      <TransportLogDetailsDialog
        entry={selectedEntry}
        onOpenChange={(open) => {
          if (!open) {
            setSelectedEntry(null);
          }
        }}
      />
    </>
  );
}

function SortableHeader({
  className,
  label,
  onSort,
  sort,
  sortKey,
}: {
  className?: string;
  label: string;
  onSort: (sort: FooterLogSort) => void;
  sort: FooterLogSort;
  sortKey: FooterLogSortKey;
}) {
  const active = sort.key === sortKey;
  const Icon = active
    ? sort.direction === "asc"
      ? ArrowUpNarrowWide
      : ArrowDownWideNarrow
    : ChevronsUpDown;

  return (
    <span
      role="columnheader"
      className={className}
      aria-sort={
        active ? (sort.direction === "asc" ? "ascending" : "descending") : "none"
      }
    >
      <button
        type="button"
        className="fm-footer-log__sort"
        data-active={active}
        onClick={() =>
          onSort({
            direction: active && sort.direction === "asc" ? "desc" : "asc",
            key: sortKey,
          })
        }
      >
        <span>{label}</span>
        <Icon size={11} aria-hidden="true" />
      </button>
    </span>
  );
}

function DirectionBadge({ entry }: { entry: RequestDiagnosticEntry }) {
  const Icon = entry.direction === "rx" ? ArrowDownToLine : ArrowUpFromLine;

  return (
    <span className="fm-footer-log__direction" data-direction={entry.direction}>
      <Icon size={11} aria-hidden="true" />
      {entry.direction.toUpperCase()}
    </span>
  );
}

function TransportStatusBadge({
  entry,
  tone,
}: {
  entry: RequestDiagnosticEntry;
  tone: TransportStatusTone;
}) {
  const Icon =
    tone === "danger"
      ? AlertCircle
      : tone === "warning"
        ? AlertTriangle
        : tone === "success"
          ? CheckCircle2
          : Info;

  return (
    <span className="fm-footer-log__status" data-tone={tone}>
      <Icon size={11} aria-hidden="true" />
      <span>{formatStatus(entry)}</span>
    </span>
  );
}

type TransportStatusTone =
  | "accent"
  | "danger"
  | "info"
  | "neutral"
  | "success"
  | "warning";

function resolveTransportStatusTone(
  entry: RequestDiagnosticEntry,
): TransportStatusTone {
  if (entry.outcome === "network-error" || entry.outcome === "error") {
    return "danger";
  }
  if (entry.outcome === "aborted") {
    return "warning";
  }
  if (typeof entry.status === "number") {
    if (entry.status >= 500 || entry.status === 0) return "danger";
    if (entry.status >= 400) return "warning";
    if (entry.status >= 300) return "info";
    if (entry.status >= 200) return "success";
  }
  if (entry.outcome === "sent") return "accent";
  if (entry.outcome === "ok") return "success";
  return "neutral";
}

function formatChannelLabel(
  channel: RequestDiagnosticEntry["channel"],
): string {
  if (channel === "websocket") return "WS";
  if (channel === "performance") return "PERF";
  return "HTTP";
}

function TransportLogDetailsDialog({
  entry,
  onOpenChange,
}: {
  entry: RequestDiagnosticEntry | null;
  onOpenChange: (open: boolean) => void;
}) {
  return (
    <Dialog open={entry !== null} onOpenChange={onOpenChange}>
      {entry ? (
        <TransportLogDetailsDialogContent
          entry={entry}
          onClose={() => onOpenChange(false)}
        />
      ) : null}
    </Dialog>
  );
}

function TransportLogDetailsDialogContent({
  entry,
  onClose,
}: {
  entry: RequestDiagnosticEntry;
  onClose: () => void;
}) {
  const correlation = resolveTransportCorrelation(entry);
  const commandDetail = useCommandDetailResource(correlation.commandId);
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) {
        clearTimeout(timerRef.current);
      }
    };
  }, []);

  const rawPayload = useMemo(() => serializeTransportEntry(entry), [entry]);

  const handleCopyPayload = useCallback(async () => {
    try {
      await copyTextToClipboard(rawPayload);
      setCopied(true);
      if (timerRef.current !== null) clearTimeout(timerRef.current);
      timerRef.current = setTimeout(() => {
        setCopied(false);
        timerRef.current = null;
      }, 1800);
    } catch {
      setCopied(false);
    }
  }, [rawPayload]);

  return (
    <DialogContent
      className="fm-footer-log-dialog"
      aria-describedby="fm-transport-log-dialog-description"
    >
      <DialogHeader>
        <DialogTitle>{buildTransportMessagePreview(entry)}</DialogTitle>
        <DialogDescription id="fm-transport-log-dialog-description">
          {formatTransportTimestampSignature(entry.timestampMs)}
        </DialogDescription>
      </DialogHeader>
      <div className="fm-dialog__body">
        <dl className="fm-dialog__details">
          <DetailRow label="Request ID" value={entry.requestId} />
          <DetailRow label="Resource" value={correlation.resourceKey} />
          <DetailRow label="Command ID" value={correlation.commandId ?? "—"} />
          <DetailRow label="Stage ID" value={correlation.stageId ?? "—"} />
          <DetailRow label="Channel" value={entry.channel.toUpperCase()} />
          <DetailRow label="Direction" value={entry.direction.toUpperCase()} />
          <DetailRow label="Method" value={entry.method} />
          <DetailRow label="Target" value={summarizeTransportPath(entry)} />
          <DetailRow label="Status" value={formatStatus(entry)} />
          <DetailRow
            label="Payload"
            value={formatTransportByteSize(entry.byteLength)}
          />
          <DetailRow
            label="Latency"
            value={formatTransportDuration(entry.durationMs)}
          />
          <DetailRow label="Content Type" value={entry.contentType ?? "—"} />
          <DetailRow label="Detail" value={entry.detail ?? "—"} />
        </dl>
        <pre className="fm-footer-log-dialog__raw">{rawPayload}</pre>
        <CommandCorrelationPanel
          commandId={correlation.commandId}
          detail={commandDetail}
        />
      </div>
      <DialogFooter>
        <Button
          type="button"
          variant="secondary"
          onClick={() => void handleCopyPayload()}
        >
          {copied ? (
            <Check size={14} aria-hidden="true" />
          ) : (
            <Copy size={14} aria-hidden="true" />
          )}
          {copied ? "Copied JSON" : "Copy JSON"}
        </Button>
        <Button type="button" variant="secondary" onClick={onClose}>
          Close
        </Button>
      </DialogFooter>
    </DialogContent>
  );
}

export function CommandCorrelationPanel({
  commandId,
  detail,
}: {
  commandId: string | null;
  detail: ResourceResult<CommandDetailResource | null>;
}) {
  const command = detail.data;
  if (!commandId) return null;

  if (detail.status === "loading") {
    return (
      <p className="fm-dialog__description">
        Loading correlated command detail.
      </p>
    );
  }

  if (detail.error) {
    return <pre className="fm-dialog__error">{String(detail.error)}</pre>;
  }

  if (!command) {
    return (
      <p className="fm-dialog__description">
        Correlated command detail unavailable.
      </p>
    );
  }

  return (
    <dl className="fm-dialog__details" aria-label="Correlated command detail">
      <DetailRow label="Command status" value={command.status} />
      <DetailRow label="Command kind" value={command.kind} />
      <DetailRow label="Command seq" value={String(command.seq)} />
      <DetailRow label="Command run" value={command.run_id ?? "—"} />
      <DetailRow
        label="Requested execution"
        value={formatExecutionReadback(command.requested_execution)}
      />
      <DetailRow
        label="Resolved execution"
        value={formatExecutionReadback(command.resolved_execution)}
      />
      <DetailRow
        label="Command reason"
        value={
          command.reason && command.reason.trim().toLowerCase() !== "unspecified"
            ? command.reason
            : "—"
        }
      />
      <DetailRow label="Completion" value={command.completion_status ?? "—"} />
      <DetailRow
        label="Accepted"
        value={formatCommandTimestamp(command.accepted_at_unix_ms)}
      />
      <DetailRow
        label="Started"
        value={formatCommandTimestamp(command.started_at_unix_ms)}
      />
      <DetailRow
        label="Terminal"
        value={formatCommandTimestamp(command.terminal_at_unix_ms)}
      />
      <DetailRow label="Stage ID" value={command.stage_id ?? "—"} />
      <DetailRow
        label="Stage index"
        value={command.stage_index == null ? "—" : String(command.stage_index)}
      />
      <DetailRow
        label="Resource invalidations"
        value={formatResourceInvalidations(command.resource_invalidations)}
      />
      <DetailRow
        label="Diagnostics"
        value={formatDiagnosticReferences(command.diagnostics)}
      />
      <DetailRow label="Checkpoint" value={command.checkpoint_ref ?? "—"} />
      <DetailRow label="Loaded state" value={command.loaded_state_ref ?? "—"} />
      <DetailRow
        label="Resume from"
        value={command.resume_from_checkpoint_ref ?? "—"}
      />
      <DetailRow
        label="State transition"
        value={command.state_transition ?? "—"}
      />
      <DetailRow label="Command error" value={command.error ?? "—"} />
    </dl>
  );
}

function formatCommandTimestamp(value: number | null | undefined): string {
  return typeof value === "number" && Number.isFinite(value)
    ? new Date(value).toISOString()
    : "—";
}

function formatExecutionReadback(
  value: CommandDetailResource["requested_execution"] | null | undefined,
): string {
  if (!value) return "—";
  const primary = [
    value.backend,
    value.device,
    value.precision,
    value.mode,
  ].filter(Boolean);
  const detail = [
    value.runtime_family ? `runtime=${value.runtime_family}` : null,
    value.engine_id ? `engine=${value.engine_id}` : null,
    value.worker ? `worker=${value.worker}` : null,
  ].filter(Boolean);
  const parts = [...primary, ...detail];
  return parts.length > 0 ? parts.join(" / ") : "—";
}

function formatResourceInvalidations(
  invalidations:
    | CommandDetailResource["resource_invalidations"]
    | null
    | undefined,
): string {
  if (!invalidations?.length) return "—";
  return invalidations
    .map(
      (entry) =>
        `${entry.resource_key}@${entry.revision} ${entry.state}: ${entry.reason}`,
    )
    .join("; ");
}

function formatDiagnosticReferences(
  diagnostics: CommandDetailResource["diagnostics"] | null | undefined,
): string {
  if (!diagnostics?.length) return "—";
  return diagnostics
    .map(
      (entry) =>
        `${entry.severity}: ${entry.resource_key}@${entry.revision} ${entry.message}`,
    )
    .join("; ");
}

function DetailRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="fm-dialog__details-row">
      <dt className="fm-dialog__details-label">{label}</dt>
      <dd className="fm-dialog__details-value">{value}</dd>
    </div>
  );
}

function formatStatus(entry: RequestDiagnosticEntry): string {
  if (entry.status !== null) {
    return `${entry.status} ${entry.outcome}`;
  }

  return entry.outcome;
}
