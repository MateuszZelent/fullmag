"use client";

import {
  AlertCircle,
  AlertTriangle,
  Clock,
  Info,
  Loader2,
  ShieldAlert,
  Sparkles,
} from "lucide-react";

import { Button } from "@/shared/ui/Button";
import { cn } from "@/shared/utils/className";

import {
  ANALYZE_PROVENANCE_METADATA,
  ANALYZE_STATE_METADATA,
  type AnalyzeProvenanceBadge,
  type AnalyzeStateKind,
} from "./analyzeStateModel";

export {
  ANALYZE_PROVENANCE_METADATA,
  ANALYZE_STATE_METADATA,
  formatAnalyzeStateNotice,
  type AnalyzeProvenanceBadge,
  type AnalyzeProvenanceMetadata,
  type AnalyzeStateKind,
  type AnalyzeStateMetadata,
  type FormattedAnalyzeStateNotice,
} from "./analyzeStateModel";

export interface AnalyzeProvenanceTagProps {
  readonly provenance: AnalyzeProvenanceBadge;
  readonly className?: string;
}

export function AnalyzeProvenanceTag({
  provenance,
  className,
}: AnalyzeProvenanceTagProps) {
  const meta = ANALYZE_PROVENANCE_METADATA[provenance];
  return (
    <span
      className={cn(
        "fm-analyze-provenance-badge",
        `fm-analyze-provenance-badge--${provenance}`,
        className,
      )}
      data-provenance={provenance}
      title={meta.description}
    >
      {provenance === "analytic-model" ? (
        <Sparkles aria-hidden="true" size={11} strokeWidth={2} />
      ) : null}
      <span>{meta.label}</span>
    </span>
  );
}

export interface AnalyzeStateNoticeProps {
  readonly state: AnalyzeStateKind;
  readonly title?: string;
  readonly message: string;
  readonly provenance?: AnalyzeProvenanceBadge | null;
  readonly detail?: string | null;
  readonly actionLabel?: string;
  readonly onAction?: () => void;
  readonly compact?: boolean;
  readonly className?: string;
}

function renderStateIcon(state: AnalyzeStateKind) {
  switch (state) {
    case "loading":
      return <Loader2 aria-hidden="true" size={15} strokeWidth={2} />;
    case "partial":
      return <Info aria-hidden="true" size={15} strokeWidth={2} />;
    case "stale":
      return <Clock aria-hidden="true" size={15} strokeWidth={2} />;
    case "missing":
      return <Info aria-hidden="true" size={15} strokeWidth={2} />;
    case "incompatible":
    case "unsupported":
      return <AlertTriangle aria-hidden="true" size={15} strokeWidth={2} />;
    case "error":
      return <ShieldAlert aria-hidden="true" size={15} strokeWidth={2} />;
    default:
      return <AlertCircle aria-hidden="true" size={15} strokeWidth={2} />;
  }
}

/**
 * Shared Spec 32 §7 status dictionary banner + Decision 2B provenance tag
 * (`ANALYTIC MODEL` / `APPROXIMATE (Client)` / `SIMULATED` / `DERIVED`).
 */
export function AnalyzeStateNotice({
  state,
  title,
  message,
  provenance = null,
  detail = null,
  actionLabel,
  onAction,
  compact = false,
  className,
}: AnalyzeStateNoticeProps) {
  const meta = ANALYZE_STATE_METADATA[state];
  const resolvedTitle = title ?? meta.defaultTitle;

  return (
    <div
      className={cn(
        "fm-analyze-notice",
        `fm-analyze-notice--${state}`,
        compact && "fm-analyze-notice--compact",
        className,
      )}
      data-analyze-state={state}
      role={meta.ariaRole}
    >
      <div className="fm-analyze-notice__header">
        <span className="fm-analyze-notice__icon">{renderStateIcon(state)}</span>
        <h4 className="fm-analyze-notice__title">{resolvedTitle}</h4>
        <span className="fm-analyze-notice__status-tag">{meta.statusTag}</span>
        {provenance ? <AnalyzeProvenanceTag provenance={provenance} /> : null}
      </div>

      <p className="fm-analyze-notice__message">{message}</p>

      {detail ? <p className="fm-analyze-notice__detail">{detail}</p> : null}

      {actionLabel && onAction ? (
        <div className="fm-analyze-notice__actions">
          <Button onClick={onAction} size="sm" type="button" variant="secondary">
            {actionLabel}
          </Button>
        </div>
      ) : null}
    </div>
  );
}
