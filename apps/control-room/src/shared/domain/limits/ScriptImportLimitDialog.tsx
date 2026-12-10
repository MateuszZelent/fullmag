"use client";

import { AlertTriangle } from "lucide-react";

import type { ProjectFromScriptLimitGateResource } from "@/kernel/api/apiTypes";
import {
  importLimitRaiseChanges,
  type ScriptImportLimitDecision,
} from "@/kernel/persistence/ImportLimitConsent";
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

interface ScriptImportLimitDialogProps {
  challenge: ProjectFromScriptLimitGateResource | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onDecision: (decision: ScriptImportLimitDecision) => void;
  scopeLabel: string;
}

const sizeFormatter = new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 });

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 ** 2) return `${sizeFormatter.format(bytes / 1024)} KiB`;
  return `${sizeFormatter.format(bytes / 1024 ** 2)} MiB`;
}

export function ScriptImportLimitDialog({
  challenge,
  open,
  onOpenChange,
  onDecision,
  scopeLabel,
}: ScriptImportLimitDialogProps) {
  if (!challenge) return null;
  const hardBlocked = challenge.warnings.some(
    (warning) => warning.enforcement_mode === "hard_block",
  );
  const canContinueOnce =
    challenge.code.endsWith("_limit_confirmation_required") &&
    challenge.approval_id !== null &&
    !hardBlocked;
  const canRaise = importLimitRaiseChanges(challenge) !== null;
  type Warning = ProjectFromScriptLimitGateResource["warnings"][number];
  const largestByLimit = new Map<Warning["limit_id"], Warning>();
  for (const warning of challenge.warnings) {
    const largest = largestByLimit.get(warning.limit_id);
    if (!largest || warning.required_value > largest.required_value) {
      largestByLimit.set(warning.limit_id, warning);
    }
  }

  return (
    <AlertDialog open={open} onOpenChange={onOpenChange}>
      <AlertDialogContent className="w-[min(42rem,calc(100vw-2rem))] max-h-[min(82vh,42rem)] overflow-y-auto p-0">
        <AlertDialogHeader className="border-b border-[var(--fm-border-subtle)] px-4 py-4 sm:px-5">
          <div className="flex items-start gap-3">
            <span className="mt-0.5 flex size-8 shrink-0 items-center justify-center rounded-full bg-[color-mix(in_srgb,var(--fm-warning)_15%,var(--fm-bg-panel))] text-[var(--fm-warning-text)]">
              <AlertTriangle aria-hidden="true" size={16} />
            </span>
            <div className="min-w-0">
              <AlertDialogTitle>
                {hardBlocked ? (canRaise ? `Review the ${scopeLabel} budget` : `${scopeLabel} cannot continue`) : `Continue with this ${scopeLabel}?`}
              </AlertDialogTitle>
              <AlertDialogDescription>
                {hardBlocked
                  ? canRaise
                    ? `Increase the workspace threshold to continue with this ${scopeLabel}.`
                    : `The workspace threshold blocks this ${scopeLabel}.`
                  : `This ${scopeLabel} exceeds a workspace threshold. Review the measured sizes before choosing how to continue.`}
              </AlertDialogDescription>
            </div>
          </div>
        </AlertDialogHeader>

        <div className="space-y-3 px-4 py-4 sm:px-5">
          <div className="overflow-hidden rounded-[var(--fm-radius-section)] border border-[var(--fm-border-subtle)] bg-[var(--fm-glass)]">
            {Array.from(largestByLimit.values(), (warning) => (
              <article
                className="border-t border-[var(--fm-border-subtle)] px-3 py-3 first:border-t-0 sm:px-4"
                key={warning.limit_id}
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <h3 className="m-0 text-sm font-medium">{warning.label}</h3>
                  <Badge variant={warning.enforcement_mode === "hard_block" ? "danger" : "warning"}>
                    {warning.enforcement_mode.replaceAll("_", " ")}
                  </Badge>
                </div>
                <p className="mb-0 mt-1 text-xs text-[var(--fm-text-muted)]">
                  {formatBytes(warning.required_value)} required · {formatBytes(warning.threshold_value)} threshold
                </p>
              </article>
            ))}
          </div>
        </div>

        <AlertDialogFooter className="flex-col-reverse border-t border-[var(--fm-border-subtle)] px-4 py-3 sm:flex-row sm:justify-end sm:px-5">
          <Button onClick={() => onDecision("cancel")} size="sm" type="button" variant="ghost">
            Cancel {scopeLabel}
          </Button>
          {canRaise ? (
            <Button onClick={() => onDecision("raise_and_continue")} size="sm" type="button" variant="secondary">
              Raise limit &amp; continue
            </Button>
          ) : null}
          {canContinueOnce ? (
            <Button onClick={() => onDecision("continue_once")} size="sm" type="button" variant="primary">
              Continue once
            </Button>
          ) : null}
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
