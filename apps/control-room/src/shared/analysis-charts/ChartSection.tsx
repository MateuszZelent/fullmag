"use client";

import type { ReactNode } from "react";

import {
  scientificTrustLabel,
  type ChartScientificTrust,
} from "./chartScientificTrust";
import {
  chartPresentationStatusDisplay,
  type ChartDataPresentationState,
} from "./chartPresentationState";
import type { ChartSeriesSourceIdentity } from "@/shared/domain/analysis/chartSeries";

export type { ChartScientificTrust } from "./chartScientificTrust";

export interface ChartSectionStatus {
  /** Primary status text (e.g. "Live", "Paused", "Loading…", "Error") */
  primary: string;
  /** Whether this status is an error/alert condition */
  isAlert?: boolean;
  /** Scientific qualification carried by the analysis resource. */
  trust?: ChartScientificTrust;
  /** Revision or cursor position */
  revision?: string | number | null;
  /** Newer revision requested during a background refresh. */
  requestedRevision?: string | number | null;
  /** Non-blocking explanation for a retained stale payload. */
  detail?: string;
  /** Visible/total point count */
  pointSummary?: string;
  /** Resource presentation state, independent from scientific trust. */
  presentation?: ChartDataPresentationState;
  /** Typed artifact and resolved-execution identity shown beside chart status. */
  sourceIdentity?: ChartSeriesSourceIdentity;
}

interface ChartSectionProps {
  /** Section heading */
  title: string;
  /** Optional subtitle (source, run, stage) */
  subtitle?: string;
  /** Status descriptor */
  status?: ChartSectionStatus;
  /** Toolbar actions rendered in the header row */
  toolbar?: ReactNode;
  /** Legend row rendered below the header */
  legend?: ReactNode;
  /** Main chart content */
  children: ReactNode;
  /** Footer row (range/cursor/export) */
  footer?: ReactNode;
  /** Additional CSS class */
  className?: string;
}

/**
 * ChartSection — shared scientific chart container.
 *
 * Layout:
 *   ┌─ header: title + status + toolbar ─────────────────────┐
 *   │  legend row                                             │
 *   │  chart area (fills remaining height)                    │
 *   └─ footer: cursor / zoom / export ───────────────────────┘
 *
 * Rules:
 * - Resource state and scientific qualification are independent values.
 * - Revision, point count and scientific trust are secondary metadata.
 * - No raw hex; all colours from --fm-* tokens via CSS classes
 */
export function ChartSection({
  title,
  subtitle,
  status,
  toolbar,
  legend,
  children,
  footer,
  className,
}: ChartSectionProps) {
  const displayedStatus = presentationStatus(status);
  const sourceIdentityParts = status?.sourceIdentity
    ? formatKnownSourceIdentity(status.sourceIdentity)
    : [];
  const normalizedPrimary = displayedStatus?.primary.toLowerCase() ?? "";
  const statusClass = displayedStatus?.isAlert
    ? "fm-chart-section__status--error"
    : normalizedPrimary === "degraded"
      ? "fm-chart-section__status--degraded"
      : normalizedPrimary === "stale"
        ? "fm-chart-section__status--stale"
        : "fm-chart-section__status--ok";

  return (
    <section
      aria-label={title}
      className={[
        "fm-chart-section",
        className,
      ]
        .filter(Boolean)
        .join(" ")}
    >
      <div className="fm-chart-section__header">
        <div className="fm-chart-section__title-group">
          <h3 className="fm-chart-section__title">{title}</h3>
          {subtitle ? (
            <span className="fm-chart-section__subtitle">{subtitle}</span>
          ) : null}
        </div>
        {displayedStatus ? (
          <div className="fm-chart-section__status-group">
            <span
              aria-live={displayedStatus.isAlert ? "assertive" : "polite"}
              className={`fm-chart-section__status ${statusClass}`}
              role={displayedStatus.isAlert ? "alert" : "status"}
            >
              {displayedStatus.primary}
            </span>
            {status?.trust ? (
              <span className="fm-chart-section__trust">
                Scientific trust: {scientificTrustLabel(status.trust)}
              </span>
            ) : null}
            {status?.pointSummary ? (
              <span className="fm-chart-section__point-count">
                {status.pointSummary}
              </span>
            ) : null}
            {displayedStatus.revision != null ? (
              <span className="fm-chart-section__revision">
                rev {displayedStatus.revision}
              </span>
            ) : null}
            {displayedStatus.requestedRevision != null ? (
              <span className="fm-chart-section__revision">
                → {displayedStatus.requestedRevision}
              </span>
            ) : null}
            {displayedStatus.detail ? (
              <span className="fm-chart-section__status-detail">
                {displayedStatus.detail}
              </span>
            ) : null}
            {sourceIdentityParts.length > 0 ? (
              <span className="fm-chart-section__source-identity">
                {sourceIdentityParts.join(" · ")}
              </span>
            ) : null}
          </div>
        ) : null}
        {toolbar ? (
          <div className="fm-chart-section__toolbar">{toolbar}</div>
        ) : null}
      </div>
      {legend ? (
        <div className="fm-chart-section__legend">{legend}</div>
      ) : null}
      <div className="fm-chart-section__body">{children}</div>
      {footer ? (
        <div className="fm-chart-section__footer">{footer}</div>
      ) : null}
    </section>
  );
}

function presentationStatus(status: ChartSectionStatus | undefined) {
  const presentation = status?.presentation;
  if (!presentation) return status;
  return { ...status, ...chartPresentationStatusDisplay(presentation) };
}

function isKnownMetadataValue(value: string | null | undefined): value is string {
  if (!value) return false;
  const trimmed = value.trim();
  return trimmed.length > 0 && trimmed.toLowerCase() !== "unknown";
}

function formatKnownSourceIdentity(identity: ChartSeriesSourceIdentity): string[] {
  const entries: Array<[string, string | null | undefined]> = [
    ["Artifact", identity.artifactPath],
    ["Schema", identity.schemaVersion],
    ["Digest", identity.contentDigest],
    ["Run", identity.runId],
    ["Stage", identity.stageId],
    ["Backend", identity.backend],
    ["Device", identity.device],
    ["Precision", identity.precision],
    ["Qualification", identity.qualification],
    ["Provenance", identity.provenance],
  ];
  const parts: string[] = [];
  for (const [label, value] of entries) {
    if (isKnownMetadataValue(value)) {
      parts.push(`${label}: ${value.trim()}`);
    }
  }
  return parts;
}
