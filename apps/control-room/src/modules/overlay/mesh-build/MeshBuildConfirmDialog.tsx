import {
  AlertTriangle,
  Box,
  CheckCircle2,
  ChevronRight,
  Grid3x3,
  Info,
  Layers,
  Loader2,
  Play,
  RefreshCw,
  Ruler,
} from "lucide-react";

import type { MeshBuildSnapshotRow } from "@/shared/domain/mesh/meshBuildSnapshots";
import type { MeshPolicyDiffRow } from "@/shared/domain/mesh/meshPolicyDiff";
import { Button } from "@/shared/ui/Button";

import type {
  MeshBuildHeroCard,
  MeshBuildHeroIcon,
  MeshBuildLiveProgress,
  MeshBuildTechnicalDetail,
} from "./meshBuildDialogPresentation";
import { MeshBuildParameterDiff } from "./MeshBuildParameterDiff";

export interface MeshBuildSummaryRow {
  label: string;
  value: string;
}

function renderHeroIcon(icon: MeshBuildHeroIcon) {
  switch (icon) {
    case "scope":
      return <Box aria-hidden="true" size={13} />;
    case "sizing":
      return <Ruler aria-hidden="true" size={13} />;
    case "topology":
      return <Grid3x3 aria-hidden="true" size={13} />;
    case "current":
      return <Layers aria-hidden="true" size={13} />;
  }
}

function compactTargetName(targetLabel: string): string {
  if (/shared[- ]domain/i.test(targetLabel)) return "Shared domain";
  return targetLabel;
}

function findSummaryValue(
  rows: readonly MeshBuildSummaryRow[] | undefined,
  labelPattern: RegExp,
): string | null {
  const found = rows?.find((row) => labelPattern.test(row.label));
  return found?.value ?? null;
}

function formatNumericDelta(currentStr: string, nextStr: string): string | null {
  const parseNum = (s: string) => {
    const cleaned = s.replace(/,/g, "").trim();
    if (!cleaned || cleaned === "—") return NaN;
    return Number(cleaned);
  };
  const a = parseNum(currentStr);
  const b = parseNum(nextStr);
  if (!Number.isFinite(a) || !Number.isFinite(b) || a === b) return null;
  const delta = b - a;
  const sign = delta > 0 ? "+" : "";
  if (Number.isInteger(a) && Number.isInteger(b)) {
    return `${sign}${delta.toLocaleString("en-US")}`;
  }
  return `${sign}${Number(delta.toFixed(4))}`;
}

export interface MeshBuildConfirmFooterProps {
  isRebuild?: boolean;
  mode?: "pre-build" | "submitting" | "waiting" | "post-build" | "error";
  ready?: boolean;
  stale?: boolean;
  onApplyBuild: () => void;
  onCancel: () => void;
  onOpenMeshJobs: () => void;
  onRefresh?: () => void;
  onResumeObservation?: () => void;
}

export function MeshBuildConfirmFooter({
  isRebuild = false,
  mode,
  onApplyBuild,
  onCancel,
  onOpenMeshJobs,
  onRefresh,
  onResumeObservation,
  ready = true,
  stale = false,
}: MeshBuildConfirmFooterProps) {
  const phase = mode ?? "pre-build";
  const buildButtonLabel =
    phase === "submitting"
      ? "Building…"
      : isRebuild
        ? "Rebuild Mesh"
        : "Accept & Build";

  return (
    <>
      <div className="fm-mesh-build-confirm__footer-group">
        <Button size="sm" type="button" variant="ghost" onClick={onCancel}>
          {phase === "pre-build" ? "Cancel" : "Close"}
        </Button>
        {stale && phase === "pre-build" ? (
          <Button size="sm" type="button" variant="secondary" onClick={onRefresh}>
            Refresh preflight
          </Button>
        ) : null}
        {phase === "waiting" ? (
          <Button
            size="sm"
            type="button"
            variant="secondary"
            onClick={onResumeObservation}
          >
            Resume observation
          </Button>
        ) : null}
      </div>
      <div className="fm-mesh-build-confirm__footer-group">
        <Button
          size="sm"
          type="button"
          variant="secondary"
          onClick={onOpenMeshJobs}
        >
          Open Mesh Jobs
        </Button>
        {phase !== "pre-build" && phase !== "submitting" ? null : (
          <Button
            disabled={phase === "submitting" || !ready}
            size="sm"
            type="button"
            variant="primary"
            onClick={onApplyBuild}
          >
            {phase === "submitting" ? (
              <Loader2
                aria-hidden="true"
                className="animate-spin"
                size={13}
              />
            ) : isRebuild ? (
              <RefreshCw aria-hidden="true" size={12} />
            ) : (
              <Play aria-hidden="true" size={12} />
            )}
            <span>{buildButtonLabel}</span>
          </Button>
        )}
      </div>
    </>
  );
}

export function MeshBuildConfirmDialogContent({
  commandId,
  currentElementCount,
  currentSummary,
  diffRows,
  errorMessage,
  globalHmaxLabel,
  heroCards,
  hideFooter = false,
  isRebuild = false,
  liveProgress,
  mode,
  newSummary,
  objectsCount,
  onApplyBuild,
  onCancel,
  onConfigureAirbox,
  onOpenMeshJobs,
  onRefresh,
  onResumeObservation,
  postBuildRows,
  preflightBlockReason,
  ready = true,
  regionReasonSummary,
  rendered = false,
  sceneRevision,
  stale = false,
  targetLabel,
  technicalDetails,
}: {
  commandId: string | null;
  commandStatus: string;
  currentElementCount?: number | null;
  currentSummary: readonly MeshBuildSummaryRow[];
  diffRows: readonly MeshPolicyDiffRow[];
  errorMessage?: string | null;
  globalHmaxLabel?: string | null;
  heroCards?: readonly MeshBuildHeroCard[];
  hideFooter?: boolean;
  isRebuild?: boolean;
  liveProgress?: MeshBuildLiveProgress | null;
  mode?: "pre-build" | "submitting" | "waiting" | "post-build" | "error";
  newSummary?: readonly MeshBuildSummaryRow[];
  objectsCount?: number | null;
  onApplyBuild: () => void;
  onCancel: () => void;
  onConfigureAirbox?: () => void;
  onOpenMeshJobs: () => void;
  onRefresh?: () => void;
  onResumeObservation?: () => void;
  postBuildRows?: readonly MeshBuildSnapshotRow[];
  preflightBlockReason?: string | null;
  ready?: boolean;
  regionReasonSummary?: string | null;
  rendered?: boolean;
  sceneRevision?: number | null;
  stale?: boolean;
  targetLabel: string;
  technicalDetails?: readonly MeshBuildTechnicalDetail[];
}) {
  const phase = mode ?? "pre-build";
  const requestsExactLayeredPrism = diffRows.some(
    (row) =>
      (row.path.endsWith("topology") && row.draftValue === "prismatic") ||
      (row.path.endsWith("mesh_strategy") && row.draftValue === "swept_prism"),
  );

  // Fallback hero cards when mounted standalone in unit tests without precomputed heroCards
  const resolvedHeroCards: readonly MeshBuildHeroCard[] =
    heroCards && heroCards.length > 0
      ? heroCards
      : [
          {
            icon: "scope",
            id: "scope",
            label: "Scope",
            subline:
              objectsCount != null
                ? `${objectsCount} ${objectsCount === 1 ? "object" : "objects"}`
                : "Target domain",
            tone: "accent",
            value: compactTargetName(targetLabel),
          },
          {
            icon: "sizing",
            id: "sizing",
            label: "Effective Sizing",
            subline: "Policy sizing",
            value: globalHmaxLabel ?? "Auto",
          },
          {
            icon: "topology",
            id: "topology",
            label: "Topology & Optimizer",
            subline: "FEM tetrahedral",
            value: "P1 Tet4 · Free tet",
          },
          {
            icon: "current",
            id: "current",
            label: "Current Mesh",
            subline:
              sceneRevision != null ? `Scene rev ${sceneRevision}` : "Baseline",
            tone: isRebuild ? "default" : "muted",
            value:
              findSummaryValue(currentSummary, /^mesh$/i) ??
              (isRebuild ? "Active mesh" : "First build"),
          },
        ];

  const resolvedTechnicalDetails: readonly MeshBuildTechnicalDetail[] =
    technicalDetails && technicalDetails.length > 0
      ? technicalDetails
      : [
          ...(commandId ? [{ label: "Command", value: commandId }] : []),
          { label: "Target", value: targetLabel },
          ...currentSummary
            .filter((row) => row.value && row.value.toLowerCase() !== "unknown")
            .map((row) => ({ label: row.label, value: row.value })),
          ...(newSummary ?? [])
            .filter(
              (row) =>
                row.label.toLowerCase() !== "command" &&
                row.label.toLowerCase() !== "expected result" &&
                row.value.toLowerCase() !== "unknown",
            )
            .map((row) => ({ label: row.label, value: row.value })),
        ];

  const rebuildDescription =
    currentElementCount != null && currentElementCount > 0
      ? `Rebuilding replaces the current ${currentElementCount.toLocaleString("en-US")}-element mesh and clears cached solver field results.`
      : "Rebuilding replaces the current mesh and clears cached solver field results.";

  return (
    <div className="fm-mesh-build-confirm">
      {/* Top 4-card Hero KPI Summary Grid */}
      <div
        aria-label="Mesh build overview"
        className="fm-mesh-build-confirm__hero-grid"
      >
        {resolvedHeroCards.map((card) => (
          <div
            className="fm-mesh-build-confirm__hero-card"
            data-tone={card.tone ?? "default"}
            key={card.id}
          >
            <div className="fm-mesh-build-confirm__hero-head">
              <span className="fm-mesh-build-confirm__hero-icon">
                {renderHeroIcon(card.icon)}
              </span>
              <span className="fm-mesh-build-confirm__hero-label">
                {card.label}
              </span>
            </div>
            <span
              className="fm-mesh-build-confirm__hero-value"
              title={card.value}
            >
              {card.value}
            </span>
            {card.subline ? (
              <span
                className="fm-mesh-build-confirm__hero-subline"
                title={card.subline}
              >
                {card.subline}
              </span>
            ) : null}
          </div>
        ))}
      </div>

      {/* Contextual Callout Strip */}
      {preflightBlockReason && phase === "pre-build" ? (
        <section
          aria-label="Required Airbox configuration"
          className="fm-mesh-build-confirm__callout fm-mesh-build-confirm__callout--danger"
          role="alert"
        >
          <AlertTriangle
            aria-hidden="true"
            className="mt-0.5 shrink-0 text-[var(--fm-danger-text)]"
            size={15}
          />
          <div className="min-w-0 space-y-1.5">
            <h3 className="m-0 text-xs font-semibold text-[var(--fm-danger-text)]">
              Airbox setup required
            </h3>
            <p className="m-0 text-xs text-[var(--fm-text-secondary)]">
              {preflightBlockReason}
            </p>
            {onConfigureAirbox ? (
              <Button
                size="sm"
                type="button"
                variant="secondary"
                onClick={onConfigureAirbox}
              >
                Configure Airbox
              </Button>
            ) : null}
          </div>
        </section>
      ) : null}

      {(phase === "error" || phase === "waiting") && errorMessage ? (
        <section
          aria-label="Mesh build error"
          className="fm-mesh-build-confirm__callout fm-mesh-build-confirm__callout--danger"
          role={phase === "error" ? "alert" : "status"}
        >
          <AlertTriangle
            aria-hidden="true"
            className="mt-0.5 shrink-0 text-[var(--fm-danger-text)]"
            size={15}
          />
          <div className="min-w-0 space-y-0.5">
            <h3 className="m-0 text-xs font-semibold text-[var(--fm-danger-text)]">
              {phase === "error" ? "Build failed" : "Build observation paused"}
            </h3>
            <p className="m-0 text-xs text-[var(--fm-text-secondary)]">
              {errorMessage}
            </p>
          </div>
        </section>
      ) : null}

      {isRebuild && phase === "pre-build" && !preflightBlockReason ? (
        <section
          aria-label="Rebuild impact notice"
          className="fm-mesh-build-confirm__callout fm-mesh-build-confirm__callout--warning"
        >
          <RefreshCw
            aria-hidden="true"
            className="mt-0.5 shrink-0 text-[var(--fm-warning-text,var(--fm-warning))]"
            size={14}
          />
          <div className="min-w-0 space-y-0.5">
            <p className="m-0 text-xs text-[var(--fm-text-secondary)]">
              {rebuildDescription}
              {regionReasonSummary ? ` ${regionReasonSummary}.` : ""}
            </p>
          </div>
        </section>
      ) : regionReasonSummary && phase === "pre-build" ? (
        <section
          aria-label="Region policy changes"
          className="fm-mesh-build-confirm__callout fm-mesh-build-confirm__callout--info"
        >
          <Info
            aria-hidden="true"
            className="mt-0.5 shrink-0 text-[var(--fm-accent-text)]"
            size={14}
          />
          <p className="m-0 text-xs text-[var(--fm-text-secondary)]">
            {regionReasonSummary}.
          </p>
        </section>
      ) : null}

      {requestsExactLayeredPrism && phase !== "post-build" ? (
        <section
          aria-label="Exact layered prism requirements"
          className="fm-mesh-build-confirm__callout fm-mesh-build-confirm__callout--info"
        >
          <Info
            aria-hidden="true"
            className="mt-0.5 shrink-0 text-[var(--fm-accent-text)]"
            size={15}
          />
          <div className="min-w-0 space-y-0.5">
            <h3 className="m-0 text-xs font-semibold text-[var(--fm-text-primary)]">
              Strict no-fallback
            </h3>
            <p className="m-0 text-xs text-[var(--fm-text-secondary)]">
              The build must realize the requested prism, pyramid, and
              tetrahedra families exactly; unsupported lanes reject before
              execution. A one-layer result still requires layer-convergence
              evidence before scientific qualification.
            </p>
          </div>
        </section>
      ) : null}

      {!ready && phase === "pre-build" && !preflightBlockReason ? (
        <div className="fm-mesh-build-confirm__callout fm-mesh-build-confirm__callout--muted">
          <Loader2
            aria-hidden="true"
            className="shrink-0 animate-spin text-[var(--fm-accent-text)]"
            size={13}
          />
          <span className="text-xs text-[var(--fm-text-muted)]">
            {stale
              ? "The model changed after this confirmation was prepared. Refresh preflight to continue."
              : "Loading the target policy and current mesh baseline…"}
          </span>
        </div>
      ) : null}

      {/* Live Build Progress Strip when submitting */}
      {phase === "submitting" ? (
        <section
          aria-label="Live mesh build progress"
          className="fm-mesh-build-confirm__live-progress"
        >
          <div className="fm-mesh-build-confirm__live-head">
            <div className="flex min-w-0 items-center gap-2">
              <Loader2
                aria-hidden="true"
                className="shrink-0 animate-spin text-[var(--fm-accent-text)]"
                size={14}
              />
              <span className="truncate text-xs font-semibold text-[var(--fm-text-primary)]">
                {liveProgress?.activePhaseLabel ?? "Building mesh…"}
              </span>
            </div>
            {liveProgress && liveProgress.totalCount > 0 ? (
              <span className="shrink-0 font-mono text-xs tabular-nums text-[var(--fm-text-muted)]">
                Step{" "}
                {Math.min(
                  liveProgress.completedCount + 1,
                  liveProgress.totalCount,
                )}{" "}
                of {liveProgress.totalCount}
              </span>
            ) : null}
          </div>
          <div
            aria-valuemax={100}
            aria-valuemin={0}
            aria-valuenow={liveProgress?.percent ?? undefined}
            className="fm-mesh-build-confirm__progress-track"
            role="progressbar"
          >
            <div
              className={
                liveProgress?.percent != null
                  ? "fm-mesh-build-confirm__progress-fill"
                  : "fm-mesh-build-confirm__progress-fill fm-mesh-build-confirm__progress-fill--indeterminate"
              }
              style={
                liveProgress?.percent != null
                  ? { width: `${Math.max(4, liveProgress.percent)}%` }
                  : undefined
              }
            />
          </div>
          <p className="m-0 text-xs text-[var(--fm-text-muted)]">
            {liveProgress?.detail ??
              "Generating FEM topology. You can close this dialog or open Mesh Jobs to monitor in the background."}
          </p>
        </section>
      ) : null}

      {/* Post-Build Comparison */}
      {phase === "post-build" ? (
        <div className="flex flex-col gap-3">
          <div className="fm-mesh-build-confirm__callout fm-mesh-build-confirm__callout--success">
            <CheckCircle2
              aria-hidden="true"
              className="mt-0.5 shrink-0 text-[var(--fm-success-text)]"
              size={15}
            />
            <p className="m-0 text-xs text-[var(--fm-text-secondary)]">
              {rendered
                ? "New mesh revision published and rendered in the 3D viewport."
                : "New mesh revision published. Viewport synchronization is in progress."}
            </p>
          </div>
          <MeshBuildPostBuildSummary rows={postBuildRows ?? []} />
        </div>
      ) : null}

      {/* Parameter Changes (4-column semantic table) */}
      {phase !== "submitting" && phase !== "post-build" ? (
        <MeshBuildParameterDiff rows={diffRows} />
      ) : null}

      {/* Progressive Disclosure: Collapsed Technical Details */}
      {resolvedTechnicalDetails.length > 0 ? (
        <details className="fm-mesh-build-confirm__tech">
          <summary className="fm-mesh-build-confirm__tech-summary">
            <ChevronRight
              aria-hidden="true"
              className="fm-mesh-build-confirm__tech-chevron"
              size={13}
            />
            <span>Technical details</span>
          </summary>
          <dl className="fm-mesh-build-confirm__tech-list">
            {resolvedTechnicalDetails.map((item) => (
              <div
                className="fm-mesh-build-confirm__tech-row"
                key={item.label}
              >
                <dt>{item.label}</dt>
                <dd>{item.value}</dd>
              </div>
            ))}
          </dl>
        </details>
      ) : null}

      {/* Inline footer fallback when rendered standalone outside DialogFooter */}
      {!hideFooter ? (
        <div className="mt-1 flex flex-wrap items-center justify-between gap-2 border-t border-[var(--fm-border-subtle)] pt-3.5">
          <MeshBuildConfirmFooter
            isRebuild={isRebuild}
            mode={mode}
            ready={ready}
            stale={stale}
            onApplyBuild={onApplyBuild}
            onCancel={onCancel}
            onOpenMeshJobs={onOpenMeshJobs}
            onRefresh={onRefresh}
            onResumeObservation={onResumeObservation}
          />
        </div>
      ) : null}
    </div>
  );
}

function MeshBuildPostBuildSummary({
  rows,
}: {
  rows: readonly MeshBuildSnapshotRow[];
}) {
  const visibleRows = rows.filter(
    (row) =>
      (row.currentValue !== "—" && row.currentValue !== "unknown") ||
      (row.nextValue !== "—" && row.nextValue !== "unknown"),
  );

  return (
    <section
      aria-label="Mesh build result summary"
      className="fm-mesh-build-confirm__section"
    >
      <h3 className="fm-mesh-build-confirm__section-title">
        Build Result Summary
      </h3>
      {visibleRows.length === 0 ? (
        <p className="fm-mesh-build-confirm__empty">
          Mesh resources were published. Detailed metrics are not available.
        </p>
      ) : (
        <div
          aria-label="Mesh build comparison table"
          className="fm-mesh-build-confirm__diff-wrap"
          role="region"
          tabIndex={0}
        >
          <table className="fm-mesh-build-confirm__diff-table fm-mesh-build-confirm__diff-table--summary">
            <thead>
              <tr>
                <th scope="col">Metric</th>
                <th scope="col">Before</th>
                <th scope="col">After</th>
                <th scope="col">Delta</th>
              </tr>
            </thead>
            <tbody>
              {visibleRows.map((row) => {
                const currentClean =
                  row.currentValue === "unknown" ? "—" : row.currentValue;
                const nextClean =
                  row.nextValue === "unknown" ? "—" : row.nextValue;
                const hasChanged = currentClean !== nextClean;
                const delta = formatNumericDelta(currentClean, nextClean);
                return (
                  <tr
                    data-state={hasChanged ? "changed" : "unchanged"}
                    key={row.id}
                  >
                    <td className="fm-mesh-build-confirm__td-param">
                      {row.label}
                    </td>
                    <td className="fm-mesh-build-confirm__val-current">
                      {currentClean}
                    </td>
                    <td
                      className={
                        hasChanged
                          ? "fm-mesh-build-confirm__val-next"
                          : "fm-mesh-build-confirm__val-current"
                      }
                    >
                      {nextClean}
                    </td>
                    <td className="fm-mesh-build-confirm__td-delta">
                      {delta ?? (hasChanged ? "Updated" : "—")}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
