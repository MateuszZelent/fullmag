"use client";

import { AlertTriangle, GitBranch, Play, RotateCcw } from "lucide-react";

import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/shared/ui/AlertDialog";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";

export type NoDivergenceFenceChoice =
  | "apply_script_first"
  | "disjoint_span_rebase"
  | "discard_script_edits"
  | "cancel";

export interface NoDivergenceFenceEditedLine {
  readonly line: number;
  readonly summary: string;
}

export interface NoDivergenceFenceDialogProps {
  readonly open: boolean;
  readonly pendingActionLabel: string;
  readonly editedLineCount?: number;
  readonly editedLines?: readonly NoDivergenceFenceEditedLine[];
  readonly rebaseSafe: boolean;
  readonly rebaseDisabledReason?: string | null;
  readonly conflictSummary?: string | null;
  readonly busyChoice?: Exclude<NoDivergenceFenceChoice, "cancel"> | null;
  readonly errorMessage?: string | null;
  readonly onChoose: (choice: NoDivergenceFenceChoice) => void | Promise<void>;
}

const DEFAULT_REBASE_DISABLED_REASON =
  "Disjoint-Span Rebase is disabled because the pending UI edit overlaps or conflicts with your unapplied script lines.";

function NoDivergenceFenceDetails({
  effectiveLineCount,
  editedLines,
  rebaseSafe,
  conflictSummary,
  effectiveRebaseReason,
  errorMessage,
}: {
  readonly effectiveLineCount: number;
  readonly editedLines: readonly NoDivergenceFenceEditedLine[];
  readonly rebaseSafe: boolean;
  readonly conflictSummary?: string | null;
  readonly effectiveRebaseReason?: string;
  readonly errorMessage: string | null;
}) {
  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        gap: "var(--fm-space-2)",
        marginBlock: "var(--fm-space-2)",
      }}
    >
      {effectiveLineCount > 0 ? (
        <div
          data-slot="fence-edited-summary"
          style={{
            padding: "var(--fm-space-2)",
            borderRadius: "var(--fm-radius-sm)",
            border: "1px solid var(--fm-border-subtle)",
            background: "var(--fm-bg-surface)",
            fontSize: "var(--fm-font-size-xs)",
          }}
        >
          <div
            style={{
              fontWeight: "var(--fm-font-weight-semibold)",
              color: "var(--fm-text-primary)",
              marginBottom: editedLines.length > 0 ? "var(--fm-space-1)" : 0,
            }}
          >
            {effectiveLineCount === 1
              ? "1 edited script line pending apply"
              : `${effectiveLineCount} edited script lines pending apply`}
          </div>
          {editedLines.length > 0 ? (
            <ul
              style={{
                margin: 0,
                paddingLeft: "var(--fm-space-4)",
                fontFamily: "var(--fm-font-mono)",
                color: "var(--fm-text-secondary)",
                display: "flex",
                flexDirection: "column",
                gap: "2px",
              }}
            >
              {editedLines.map((entry) => (
                <li key={`line-${entry.line}-${entry.summary}`}>
                  <span>L{entry.line}: </span>
                  <span>{entry.summary}</span>
                </li>
              ))}
            </ul>
          ) : null}
        </div>
      ) : null}

      {!rebaseSafe ? (
        <div
          data-slot="fence-conflict-detail"
          role="status"
          style={{
            padding: "var(--fm-space-2)",
            borderRadius: "var(--fm-radius-sm)",
            border: "1px solid var(--fm-warning)",
            background: "var(--fm-bg-surface)",
            fontSize: "var(--fm-font-size-xs)",
            color: "var(--fm-text-primary)",
          }}
        >
          {conflictSummary?.trim() || effectiveRebaseReason}
        </div>
      ) : null}

      {errorMessage ? (
        <div
          data-slot="fence-error"
          role="alert"
          style={{
            padding: "var(--fm-space-2)",
            borderRadius: "var(--fm-radius-sm)",
            border: "1px solid var(--fm-danger)",
            background: "var(--fm-bg-surface)",
            fontSize: "var(--fm-font-size-xs)",
            color: "var(--fm-danger)",
          }}
        >
          {errorMessage}
        </div>
      ) : null}
    </div>
  );
}

/**
 * 3-option No-Divergence Fence dialog (ADR 0090).
 *
 * Shown whenever a Control Room UI/Inspector/Meshing mutation targets the live
 * scene while the Python script buffer has unapplied edits (`BUFFER_AHEAD`).
 * Guarantees that `Disjoint-Span Rebase` is enabled strictly when server CST
 * `rebase_check` proves `rebaseSafe === true`.
 */
export function NoDivergenceFenceDialog({
  open,
  pendingActionLabel,
  editedLineCount,
  editedLines = [],
  rebaseSafe,
  rebaseDisabledReason,
  conflictSummary,
  busyChoice = null,
  errorMessage = null,
  onChoose,
}: NoDivergenceFenceDialogProps) {
  const isBusy = busyChoice !== null;
  const effectiveLineCount = editedLineCount ?? editedLines.length;
  const effectiveRebaseReason = rebaseSafe
    ? undefined
    : (rebaseDisabledReason?.trim() || DEFAULT_REBASE_DISABLED_REASON);

  return (
    <AlertDialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen && !isBusy) {
          void onChoose("cancel");
        }
      }}
    >
      <AlertDialogContent
        aria-label="Resolve unapplied Python script edits"
        data-slot="no-divergence-fence-dialog"
      >
        <AlertDialogHeader>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: "var(--fm-space-2)",
            }}
          >
            <AlertDialogTitle>
              <AlertTriangle
                aria-hidden="true"
                size={16}
                style={{
                  display: "inline",
                  marginRight: "var(--fm-space-1-5)",
                  verticalAlign: "text-bottom",
                  color: "var(--fm-warning)",
                }}
              />
              Unapplied Python Script Edits
            </AlertDialogTitle>
            <Badge variant="warning">BUFFER_AHEAD</Badge>
          </div>
          <AlertDialogDescription>
            Applying <strong>{pendingActionLabel}</strong> while the Python script
            buffer has unapplied edits could cause the script and scene to diverge.
            Choose how to synchronize before continuing.
          </AlertDialogDescription>
        </AlertDialogHeader>

        <NoDivergenceFenceDetails
          conflictSummary={conflictSummary}
          editedLines={editedLines}
          effectiveLineCount={effectiveLineCount}
          effectiveRebaseReason={effectiveRebaseReason}
          errorMessage={errorMessage}
          rebaseSafe={rebaseSafe}
        />

        <AlertDialogFooter
          style={{
            display: "flex",
            flexWrap: "wrap",
            justifyContent: "flex-end",
            gap: "var(--fm-space-2)",
          }}
        >
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={isBusy}
            data-fence-choice="cancel"
            onClick={() => void onChoose("cancel")}
          >
            Cancel
          </Button>
          <Button
            type="button"
            variant="danger"
            size="sm"
            disabled={isBusy}
            data-fence-choice="discard_script_edits"
            onClick={() => void onChoose("discard_script_edits")}
          >
            <RotateCcw aria-hidden="true" size={14} />
            <span>
              {busyChoice === "discard_script_edits"
                ? "Discarding..."
                : "Discard Script Edits"}
            </span>
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={!rebaseSafe || isBusy}
            disabledReason={effectiveRebaseReason}
            data-fence-choice="disjoint_span_rebase"
            onClick={() => void onChoose("disjoint_span_rebase")}
          >
            <GitBranch aria-hidden="true" size={14} />
            <span>
              {busyChoice === "disjoint_span_rebase"
                ? "Rebasing..."
                : "Disjoint-Span Rebase"}
            </span>
          </Button>
          <Button
            type="button"
            variant="primary"
            size="sm"
            disabled={isBusy}
            data-fence-choice="apply_script_first"
            onClick={() => void onChoose("apply_script_first")}
          >
            <Play aria-hidden="true" size={14} />
            <span>
              {busyChoice === "apply_script_first"
                ? "Applying Script..."
                : "Apply Script First"}
            </span>
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
