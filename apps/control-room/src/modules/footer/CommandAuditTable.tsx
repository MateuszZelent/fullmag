"use client";

import {
  AlertCircle,
  Check,
  CheckCircle2,
  ChevronRight,
  Clock,
  Copy,
  ExternalLink,
  RotateCcw,
  Slash,
  Trash2,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type { CommandDiagnosticEntry } from "@/kernel/commands/CommandDiagnosticsController";
import { useCommandDetailResource } from "@/kernel/resources/studyRuntimeResources";
import { copyTextToClipboard } from "@/shared/browser/copyTextToClipboard";
import { CommandDetailDialog } from "@/shared/runtime/CommandDetailDialog";
import { Button } from "@/shared/ui/Button";

import {
  formatTransportTimestamp,
  formatTransportTimestampSignature,
} from "./footerModel";

export type CommandAuditStatusFilter = "all" | "errors" | "pending";

export interface CommandAuditTableProps {
  entries: CommandDiagnosticEntry[];
  onClear?: () => void;
  onResetFilters?: () => void;
  searchQuery?: string;
}

const ERROR_STATUSES = new Set<CommandDiagnosticEntry["status"]>([
  "disabled",
  "failed",
  "missing",
]);

const PENDING_STATUSES = new Set<CommandDiagnosticEntry["status"]>([
  "pending",
  "submitted",
]);

export function CommandAuditTable({
  entries,
  onClear,
  onResetFilters,
  searchQuery = "",
}: CommandAuditTableProps) {
  const [statusFilter, setStatusFilter] =
    useState<CommandAuditStatusFilter>("all");
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [announcement, setAnnouncement] = useState("");
  const [selectedCommandId, setSelectedCommandId] = useState<string | null>(
    null,
  );
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const counts = useMemo(() => {
    let errors = 0;
    let pending = 0;
    for (const entry of entries) {
      if (ERROR_STATUSES.has(entry.status)) errors += 1;
      else if (PENDING_STATUSES.has(entry.status)) pending += 1;
    }
    return { all: entries.length, errors, pending };
  }, [entries]);

  const normalizedQuery = searchQuery.trim().toLowerCase();

  const visibleEntries = useMemo(() => {
    return entries.filter((entry) => {
      if (statusFilter === "errors" && !ERROR_STATUSES.has(entry.status)) {
        return false;
      }
      if (statusFilter === "pending" && !PENDING_STATUSES.has(entry.status)) {
        return false;
      }
      if (normalizedQuery) {
        const haystack = [
          entry.commandId,
          entry.source,
          entry.sourceDetail ?? "",
          entry.status,
          entry.disabledReason ?? "",
          entry.message ?? "",
          entry.backendCommandId ?? "",
        ]
          .join(" ")
          .toLowerCase();
        if (!haystack.includes(normalizedQuery)) {
          return false;
        }
      }
      return true;
    });
  }, [entries, normalizedQuery, statusFilter]);

  const handleCopyEntry = useCallback(async (entry: CommandDiagnosticEntry) => {
    try {
      await copyTextToClipboard(serializeCommandEntry(entry));
      setCopiedId(entry.id);
      setAnnouncement(`Copied command ${entry.commandId} to clipboard.`);
    } catch {
      setAnnouncement(`Failed to copy command ${entry.commandId}.`);
    }
    if (copyTimerRef.current !== null) {
      clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = setTimeout(() => {
      setCopiedId(null);
      copyTimerRef.current = null;
    }, 1800);
  }, []);

  const handleResetFilters = useCallback(() => {
    setStatusFilter("all");
    onResetFilters?.();
    setAnnouncement("Reset command audit filters.");
  }, [onResetFilters]);

  if (entries.length === 0) {
    return null;
  }

  return (
    <>
      <details
        className="fm-footer-command-audit"
        open
        aria-label="Command audit"
      >
        <summary className="fm-footer-command-audit__summary">
          <ChevronRight
            size={13}
            className="fm-footer-command-audit__chevron"
            aria-hidden="true"
          />
          <span className="fm-footer-command-audit__title">
            Recent commands
          </span>
          <span className="fm-footer-command-audit__count">
            {visibleEntries.length} of {entries.length}
          </span>
          {counts.errors > 0 ? (
            <span
              className="fm-footer-command-audit__pill"
              data-tone="danger"
              aria-label={`${counts.errors} command errors`}
            >
              <AlertCircle size={11} aria-hidden="true" />
              {counts.errors}
            </span>
          ) : null}
          {counts.pending > 0 ? (
            <span
              className="fm-footer-command-audit__pill"
              data-tone="accent"
              aria-label={`${counts.pending} pending commands`}
            >
              <Clock size={11} aria-hidden="true" />
              {counts.pending}
            </span>
          ) : null}
        </summary>

        <div
          className="fm-footer-command-audit__toolbar"
          role="toolbar"
          aria-label="Command audit filters"
        >
          <div
            className="fm-footer-command-audit__filter-group"
            role="group"
            aria-label="Command status filter"
          >
            <button
              type="button"
              className="fm-footer-command-audit__chip"
              aria-pressed={statusFilter === "all"}
              onClick={() => setStatusFilter("all")}
            >
              <span>All</span>
              <span className="fm-footer-command-audit__chip-count">
                {counts.all}
              </span>
            </button>
            <button
              type="button"
              className="fm-footer-command-audit__chip"
              data-tone="danger"
              aria-pressed={statusFilter === "errors"}
              onClick={() => setStatusFilter("errors")}
            >
              <AlertCircle size={11} aria-hidden="true" />
              <span>Errors</span>
              <span className="fm-footer-command-audit__chip-count">
                {counts.errors}
              </span>
            </button>
            <button
              type="button"
              className="fm-footer-command-audit__chip"
              data-tone="accent"
              aria-pressed={statusFilter === "pending"}
              onClick={() => setStatusFilter("pending")}
            >
              <Clock size={11} aria-hidden="true" />
              <span>Pending</span>
              <span className="fm-footer-command-audit__chip-count">
                {counts.pending}
              </span>
            </button>
          </div>

          <div className="fm-footer-command-audit__toolbar-actions">
            {statusFilter !== "all" ? (
              <Button
                type="button"
                size="sm"
                variant="ghost"
                className="fm-footer-command-audit__action-btn"
                aria-label="Reset command filters"
                onClick={handleResetFilters}
              >
                <RotateCcw size={12} aria-hidden="true" />
                Reset
              </Button>
            ) : null}
            {onClear ? (
              <Button
                type="button"
                size="sm"
                variant="ghost"
                className="fm-footer-command-audit__action-btn"
                aria-label="Clear command audit"
                onClick={onClear}
              >
                <Trash2 size={12} aria-hidden="true" />
                Clear
              </Button>
            ) : null}
          </div>
        </div>

        {visibleEntries.length === 0 ? (
          <div className="fm-footer-command-audit__empty" role="status">
            <span>No commands match the active filter.</span>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              onClick={handleResetFilters}
            >
              <RotateCcw size={12} aria-hidden="true" />
              Reset filters
            </Button>
          </div>
        ) : (
          <div
            className="fm-footer-command-audit__table"
            role="region"
            aria-label="Recent command audit"
            tabIndex={0}
          >
            <table aria-label="Recent command audit">
              <thead>
                <tr className="fm-footer-command-audit__row fm-footer-command-audit__row--header">
                  <th scope="col" className="fm-footer-command-audit__col-time">
                    Time
                  </th>
                  <th
                    scope="col"
                    className="fm-footer-command-audit__col-command"
                  >
                    Command
                  </th>
                  <th
                    scope="col"
                    className="fm-footer-command-audit__col-source"
                  >
                    Source
                  </th>
                  <th
                    scope="col"
                    className="fm-footer-command-audit__col-status"
                  >
                    Status
                  </th>
                  <th
                    scope="col"
                    className="fm-footer-command-audit__col-detail"
                  >
                    Detail
                  </th>
                  <th
                    scope="col"
                    className="fm-footer-command-audit__col-actions"
                  >
                    <span className="fm-visually-hidden">Actions</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {visibleEntries.map((entry) => {
                  const detailText =
                    entry.disabledReason ?? entry.message ?? "—";
                  const sourceText = formatCommandSource(entry);
                  const isCopied = copiedId === entry.id;
                  const isSelected =
                    entry.backendCommandId != null &&
                    selectedCommandId === entry.backendCommandId;

                  return (
                    <tr
                      className="fm-footer-command-audit__row"
                      data-selected={isSelected ? "true" : undefined}
                      key={entry.id}
                    >
                      <td className="fm-footer-command-audit__col-time">
                        <time
                          dateTime={formatTransportTimestampSignature(
                            entry.timestampMs,
                          )}
                          title={formatTransportTimestampSignature(
                            entry.timestampMs,
                          )}
                        >
                          {formatTransportTimestamp(entry.timestampMs)}
                        </time>
                      </td>
                      <td className="fm-footer-command-audit__col-command">
                        {entry.backendCommandId ? (
                          <button
                            type="button"
                            className="fm-footer-command-audit__command-btn"
                            aria-label={`Inspect command ${entry.commandId}`}
                            title={entry.commandId}
                            onClick={() =>
                              setSelectedCommandId(
                                entry.backendCommandId ?? null,
                              )
                            }
                          >
                            <span className="fm-footer-command-audit__cell-text">
                              {entry.commandId}
                            </span>
                            <ExternalLink
                              size={11}
                              className="fm-footer-command-audit__inspect-icon"
                              aria-hidden="true"
                            />
                          </button>
                        ) : (
                          <span
                            className="fm-footer-command-audit__cell-text fm-footer-command-audit__command-name"
                            tabIndex={0}
                            title={entry.commandId}
                          >
                            {entry.commandId}
                          </span>
                        )}
                      </td>
                      <td className="fm-footer-command-audit__col-source">
                        <span
                          className="fm-footer-command-audit__cell-text"
                          tabIndex={0}
                          title={sourceText}
                        >
                          {sourceText}
                        </span>
                      </td>
                      <td className="fm-footer-command-audit__col-status">
                        <CommandStatusBadge status={entry.status} />
                      </td>
                      <td className="fm-footer-command-audit__col-detail">
                        <span
                          className="fm-footer-command-audit__detail-text"
                          tabIndex={0}
                          title={detailText}
                        >
                          {detailText}
                        </span>
                      </td>
                      <td className="fm-footer-command-audit__col-actions">
                        <button
                          type="button"
                          className="fm-footer-command-audit__icon-btn"
                          aria-label={`Copy command ${entry.commandId}`}
                          title={`Copy ${entry.commandId} JSON`}
                          onClick={() => void handleCopyEntry(entry)}
                        >
                          {isCopied ? (
                            <Check size={12} aria-hidden="true" />
                          ) : (
                            <Copy size={12} aria-hidden="true" />
                          )}
                        </button>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}

        <span
          className="fm-visually-hidden"
          role="status"
          aria-live="polite"
        >
          {announcement}
        </span>
      </details>

      {selectedCommandId !== null ? (
        <CommandAuditDetailModal
          commandId={selectedCommandId}
          onOpenChange={(open) => {
            if (!open) setSelectedCommandId(null);
          }}
        />
      ) : null}
    </>
  );
}

function CommandAuditDetailModal({
  commandId,
  onOpenChange,
}: {
  commandId: string;
  onOpenChange: (open: boolean) => void;
}) {
  const detail = useCommandDetailResource(commandId);
  return (
    <CommandDetailDialog
      commandId={commandId}
      detail={detail}
      onOpenChange={onOpenChange}
    />
  );
}

function CommandStatusBadge({
  status,
}: {
  status: CommandDiagnosticEntry["status"];
}) {
  const tone = resolveCommandStatusTone(status);
  const Icon =
    tone === "success"
      ? CheckCircle2
      : tone === "danger"
        ? AlertCircle
        : tone === "accent"
          ? Clock
          : Slash;

  return (
    <span
      className="fm-footer-command-audit__status"
      data-status={status}
      data-tone={tone}
    >
      <Icon size={11} aria-hidden="true" />
      <span>{status}</span>
    </span>
  );
}

function resolveCommandStatusTone(
  status: CommandDiagnosticEntry["status"],
): "accent" | "danger" | "neutral" | "success" {
  if (status === "completed") return "success";
  if (ERROR_STATUSES.has(status)) return "danger";
  if (PENDING_STATUSES.has(status)) return "accent";
  return "neutral";
}

function formatCommandSource(entry: CommandDiagnosticEntry): string {
  return entry.sourceDetail
    ? `${entry.source}:${entry.sourceDetail}`
    : entry.source;
}

function serializeCommandEntry(entry: CommandDiagnosticEntry): string {
  return JSON.stringify(
    {
      backendCommandId: entry.backendCommandId ?? null,
      commandId: entry.commandId,
      disabledReason: entry.disabledReason,
      id: entry.id,
      invocationId: entry.invocationId ?? null,
      message: entry.message,
      source: entry.source,
      sourceDetail: entry.sourceDetail,
      status: entry.status,
      timestamp: formatTransportTimestampSignature(entry.timestampMs),
      timestampMs: entry.timestampMs,
    },
    null,
    2,
  );
}
