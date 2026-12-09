"use client";

import { AlertTriangle, LoaderCircle } from "lucide-react";
import { useRef, useState } from "react";

import type { components } from "@/kernel/api/generated/openapi-v2-types";
import { AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle } from "@/shared/ui/AlertDialog";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";

export type LimitApprovalResource =
  components["schemas"]["LimitApprovalResource"];
export type LimitWarning = LimitApprovalResource["warnings"][number];
export type LimitApprovalDecision = "continue_once" | "raise_and_continue" | "cancel";

export interface LimitApprovalDialogProps {
  approval: LimitApprovalResource;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onDecision: (decision: LimitApprovalDecision) => Promise<void>;
}

const GIB = 1024 ** 3;
const MIB = 1024 ** 2;
const MODE_LABELS: Record<string, string> = {
  allow_with_warning: "Allow with warning",
  warn_and_ask: "Ask before continuing",
  hard_block: "Hard block",
};

function displayNumber(value: number, precision: number): string {
  return new Intl.NumberFormat(undefined, {
    maximumFractionDigits: precision,
    minimumFractionDigits: 0,
  }).format(value);
}

function warningValue(
  value: number | null,
  unit: string,
  warning: LimitWarning,
  nullLabel = "Not reported",
): string {
  if (value === null) return nullLabel;
  if (unit === "bytes") {
    const isGpuMemory = /gpu|vram|device[_-]?memory/i.test(`${warning.limit_id} ${warning.label}`);
    if (value < 1024) return `${displayNumber(value, 0)} B`;
    if (value < MIB) return `${displayNumber(value / 1024, 1)} KiB`;
    if (value < GIB || isGpuMemory) return `${displayNumber(value / MIB, 1)} MiB`;
    return `${displayNumber(value / GIB, 3)} GiB`;
  }
  if (unit === "seconds") return `${displayNumber(value, 2)} s`;
  if (unit === "percent") return `${displayNumber(value, 1)}%`;
  return `${displayNumber(value, 0)} ${unit}`;
}

function decisionError(error: unknown): string {
  if (error instanceof Error && error.message.trim()) return error.message;
  return "The decision could not be saved. The operation is still waiting for your choice.";
}

function WarningRow({ warning }: { warning: LimitWarning }) {
  const unit = String(warning.unit);
  return (
    <article className="min-w-0 border-t border-[var(--fm-border-subtle)] px-3 py-3 first:border-t-0 sm:px-4">
      <h3 className="m-0 text-sm font-medium">{warning.label}</h3>
      <Badge className="mt-1" variant={warning.enforcement_mode === "hard_block" ? "danger" : "warning"}>
        {MODE_LABELS[String(warning.enforcement_mode)] ?? String(warning.enforcement_mode).replaceAll("_", " ")}
      </Badge>
      <dl className="mb-0 mt-3 grid grid-cols-2 gap-x-4 gap-y-3 sm:grid-cols-4">
        <div className="min-w-0">
          <dt className="text-xs text-[var(--fm-text-muted)]">Required</dt>
          <dd className="mb-0 mt-1 break-words text-sm font-medium tabular-nums">
            {warningValue(warning.required_value, unit, warning)}
          </dd>
        </div>
        <div className="min-w-0">
          <dt className="text-xs text-[var(--fm-text-muted)]">Current threshold</dt>
          <dd className="mb-0 mt-1 break-words text-sm font-medium tabular-nums">
            {warningValue(warning.threshold_value, unit, warning, "No soft limit")}
          </dd>
        </div>
        <div className="min-w-0">
          <dt className="text-xs text-[var(--fm-text-muted)]">Available</dt>
          <dd className="mb-0 mt-1 break-words text-sm font-medium tabular-nums">
            {warningValue(warning.available_value, unit, warning)}
          </dd>
        </div>
        <div className="min-w-0">
          <dt className="text-xs text-[var(--fm-text-muted)]">Recommended setting</dt>
          <dd className="mb-0 mt-1 break-words text-sm font-medium tabular-nums">
            {warningValue(warning.setting_value, unit, warning, "No recommendation")}
          </dd>
        </div>
      </dl>
    </article>
  );
}

export function LimitApprovalDialog(props: LimitApprovalDialogProps) {
  const { approval, open } = props;
  return <LimitApprovalDialogContent key={`${approval.id}:${approval.revision}:${open}`} {...props} />;
}

function LimitApprovalDialogContent({
  approval,
  open,
  onOpenChange,
  onDecision,
}: LimitApprovalDialogProps) {
  const [pendingDecision, setPendingDecision] = useState<LimitApprovalDecision | null>(null);
  const [error, setError] = useState<string | null>(null);
  const decisionInFlight = useRef(false);
  const awaitingDecision = approval.status === "awaiting_limit_confirmation";
  const isPublication = approval.phase === "publication";
  const blocksContinuation = !isPublication && approval.warnings.some(
    (warning) => warning.enforcement_mode === "hard_block",
  );
  const lowersThreshold = approval.warnings.some(
    (warning) => warning.setting_value !== null && warning.setting_value < warning.threshold_value,
  );
  const hasMissingRecommendation = approval.warnings.some(
    (warning) => warning.setting_value === null,
  );

  const decide = async (decision: LimitApprovalDecision) => {
    if (!awaitingDecision || decisionInFlight.current) return;
    decisionInFlight.current = true;
    setPendingDecision(decision);
    setError(null);
    try {
      await onDecision(decision);
      onOpenChange(false);
    } catch (reason) {
      decisionInFlight.current = false;
      setPendingDecision(null);
      setError(decisionError(reason));
    }
  };

  return (
    <AlertDialog open={open} onOpenChange={onOpenChange}>
      <AlertDialogContent className="w-[min(44rem,calc(100vw-2rem))] max-h-[min(86vh,48rem)] overflow-y-auto p-0">
        <AlertDialogHeader className="border-b border-[var(--fm-border-subtle)] px-4 py-4 sm:px-5">
          <div className="flex items-start gap-3">
            <span className="mt-0.5 flex size-8 shrink-0 items-center justify-center rounded-full bg-[color-mix(in_srgb,var(--fm-warning)_15%,var(--fm-bg-panel))] text-[var(--fm-warning-text)]">
              <AlertTriangle aria-hidden="true" size={16} />
            </span>
            <div className="min-w-0">
              <AlertDialogTitle>
                {isPublication
                  ? "Review the publication budget"
                  : awaitingDecision ? "Continue with this operation?" : "Resource limit warning"}
              </AlertDialogTitle>
              <AlertDialogDescription>
                {isPublication
                  ? "The solved results are available. You can acknowledge the warning or update the workspace threshold."
                  : awaitingDecision
                    ? "This operation exceeds a workspace threshold. Continue once applies only to this operation."
                    : "This operation exceeded a workspace threshold."}
              </AlertDialogDescription>
            </div>
          </div>
        </AlertDialogHeader>

        <div className="space-y-3 px-4 py-4 sm:px-5">
          {approval.warnings.length > 0 ? (
            <div aria-label="Limit warnings" className="overflow-hidden rounded-[var(--fm-radius-section)] border border-[var(--fm-border-subtle)] bg-[var(--fm-glass)]">
              {approval.warnings.map((warning, index) => (
                <WarningRow key={`${warning.limit_id}-${index}`} warning={warning} />
              ))}
            </div>
          ) : (
            <p className="m-0 rounded-md border border-[var(--fm-border-subtle)] px-3 py-2 text-sm text-[var(--fm-text-secondary)]">
              No limit details were returned. Refresh the operation to review current values.
            </p>
          )}

          {!awaitingDecision ? (
            <p className="m-0 text-sm text-[var(--fm-text-secondary)]" role="status">
              This operation is no longer waiting for a limit decision.
            </p>
          ) : null}
          {error ? (
            <p className="m-0 rounded-md border border-[var(--fm-danger)] px-3 py-2 text-sm text-[var(--fm-danger-text)]" role="alert">
              {error}
            </p>
          ) : null}
        </div>

        {awaitingDecision ? (
          <AlertDialogFooter className="flex-col-reverse border-t border-[var(--fm-border-subtle)] px-4 py-3 sm:flex-row sm:justify-end sm:px-5">
            <Button
              disabled={pendingDecision !== null}
              onClick={() => void decide("cancel")}
              size="sm"
              type="button"
              variant="ghost"
            >
              {isPublication ? "Dismiss warning" : "Cancel request"}
            </Button>
            <Button
              disabled={pendingDecision !== null || hasMissingRecommendation}
              disabledReason={hasMissingRecommendation ? "No recommended threshold is available for this warning." : undefined}
              onClick={() => void decide("raise_and_continue")}
              size="sm"
              type="button"
              variant="secondary"
            >
              {pendingDecision === "raise_and_continue" ? (
                <><LoaderCircle aria-hidden="true" className="animate-spin" size={14} /> Saving…</>
              ) : isPublication ? "Update limit" : lowersThreshold ? "Adjust limits & continue" : "Raise limit & continue"}
            </Button>
            <Button
              disabled={pendingDecision !== null || blocksContinuation}
              disabledReason={blocksContinuation ? "A hard limit cannot be bypassed for this operation." : undefined}
              onClick={() => void decide("continue_once")}
              size="sm"
              type="button"
              variant="primary"
            >
              {pendingDecision === "continue_once" ? (
                <><LoaderCircle aria-hidden="true" className="animate-spin" size={14} /> Saving…</>
              ) : isPublication ? "Acknowledge for this run" : "Continue once"}
            </Button>
          </AlertDialogFooter>
        ) : null}
      </AlertDialogContent>
    </AlertDialog>
  );
}
