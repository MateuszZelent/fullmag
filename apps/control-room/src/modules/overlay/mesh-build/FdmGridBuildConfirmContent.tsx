import { AlertTriangle, CheckCircle2, Grid3X3, Loader2 } from "lucide-react";

import { Button } from "@/shared/ui/Button";
import type { FdmGridExtentMismatch } from "../MeshBuildDialog.model";

export interface FdmGridBuildConfirmContentProps {
  commandId: string | null;
  commandStatus: string;
  errorMessage?: string | null;
  gridExtentMismatch?: FdmGridExtentMismatch | null;
  onConfigurePhysics?: () => void;
  onEditGridSizing?: () => void;
  physicsBlockReason?: string | null;
  geometryBounds?: {
    max: [number, number, number];
    min: [number, number, number];
  } | null;
  gridMemoryMB?: number | null;
  gridShape?: [number, number, number] | null;
  gridSpacing?: [number, number, number] | null;
  hideFooter?: boolean;
  membershipRevision?: number | null;
  mode?: "pre-build" | "submitting" | "waiting" | "post-build" | "error";
  objectsCount: number;
  onApplyBuild: () => void;
  onCancel: () => void;
  onOpenMeshOverview?: () => void;
  ready?: boolean;
  rendered?: boolean;
  sceneRevision?: number | null;
  stale?: boolean;
  totalCells?: number | null;
}

export function FdmGridBuildConfirmFooter({
  mode,
  onApplyBuild,
  onCancel,
  onOpenMeshOverview,
  ready = true,
}: {
  mode?: "pre-build" | "submitting" | "waiting" | "post-build" | "error";
  onApplyBuild: () => void;
  onCancel: () => void;
  onOpenMeshOverview?: () => void;
  ready?: boolean;
}) {
  const phase = mode ?? "pre-build";
  const buildButtonLabel =
    phase === "submitting"
      ? "Rebuilding grid…"
      : "Build Grid & Materialize Masks";

  return (
    <>
      <Button size="sm" type="button" variant="ghost" onClick={onCancel}>
        {phase === "pre-build" ? "Cancel" : "Close"}
      </Button>
      <div className="fm-mesh-build-confirm__footer-group">
        {onOpenMeshOverview ? (
          <Button
            size="sm"
            type="button"
            variant="secondary"
            onClick={onOpenMeshOverview}
          >
            Mesh Overview
          </Button>
        ) : null}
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
            ) : (
              <Grid3X3 aria-hidden="true" size={13} />
            )}
            <span>{buildButtonLabel}</span>
          </Button>
        )}
      </div>
    </>
  );
}

export function conciseFdmGridBuildError(message: string): { message: string; action: string } {
  if (/scene_incomplete_physics|IncompletePhysicsError|interaction or material anisotropy/i.test(message)) {
    return {
      message: "The model has no enabled interaction or material anisotropy.",
      action: "Enable Exchange or Demag in Physics/Study, or configure material anisotropy, then rebuild the FDM grid.",
    };
  }
  if (/FDM requires at least .*default_cell|FDM requires default_cell|cell-count sizing needs/i.test(message)) {
    return {
      message: "The requested FDM cell count could not be converted to a cell size.",
      action: "Choose Cell size Δ or review Cell count N and the magnetic object bounds, then build the grid again.",
    };
  }
  const exception = message
    .split("\n")
    .map((line) => line.trim())
    .reverse()
    .find((line) => /^(ValueError|GeometryMeshBuildError|RuntimeError|TypeError):/.test(line));
  const summary = (exception ?? message.split("\n").find((line) => line.trim())?.trim() ?? "FDM grid build failed.")
    .replace(/^(ValueError|GeometryMeshBuildError|RuntimeError|TypeError):\s*/, "");
  return {
    message: summary.length > 240 ? `${summary.slice(0, 237)}…` : summary,
    action: "Review the FDM grid settings and retry the build.",
  };
}

function formatLengthM(value: number): string {
  if (Math.abs(value) < 1e-6) return `${formatCompactNumber(value * 1e9, 2)} nm`;
  if (Math.abs(value) < 1e-3) return `${formatCompactNumber(value * 1e6, 2)} µm`;
  if (Math.abs(value) < 1) return `${formatCompactNumber(value * 1e3, 2)} mm`;
  return `${formatCompactNumber(value, 3)} m`;
}

function resolveLengthUnit(values: readonly number[]): {
  scale: number;
  unit: string;
} {
  const maxAbs = values.reduce((acc, v) => Math.max(acc, Math.abs(v)), 0);
  if (maxAbs > 0 && maxAbs < 1e-6) return { scale: 1e9, unit: "nm" };
  if (maxAbs >= 1e-6 && maxAbs < 1e-3) return { scale: 1e6, unit: "µm" };
  if (maxAbs >= 1e-3 && maxAbs < 1) return { scale: 1e3, unit: "mm" };
  return { scale: 1, unit: "m" };
}

function formatCompactNumber(value: number, maxDecimals = 2): string {
  if (Math.abs(value) < 1e-12) return "0";
  return Number(value.toFixed(maxDecimals)).toString();
}

function formatBounds(
  bounds:
    | { min: [number, number, number]; max: [number, number, number] }
    | null
    | undefined,
): string {
  if (!bounds) return "Derived from scene bounding box";
  const all = [...bounds.min, ...bounds.max];
  const { scale, unit } = resolveLengthUnit(all);
  const minStr = bounds.min
    .map((v) => formatCompactNumber(v * scale, 2))
    .join(", ");
  const maxStr = bounds.max
    .map((v) => formatCompactNumber(v * scale, 2))
    .join(", ");
  return `[${minStr}] → [${maxStr}] ${unit}`;
}

function formatShape(
  shape: [number, number, number] | null | undefined,
): string {
  if (!shape) return "Pending";
  return `${shape[0]} × ${shape[1]} × ${shape[2]}`;
}

function formatCellSize(
  spacing: [number, number, number] | null | undefined,
): string {
  if (!spacing) return "Pending";
  const { scale, unit } = resolveLengthUnit(spacing);
  const parts = spacing.map((v) => formatCompactNumber(v * scale, 2));
  return `${parts.join(" × ")} ${unit}`;
}

export function FdmGridBuildConfirmContent({
  commandId,
  errorMessage,
  gridExtentMismatch = null,
  onConfigurePhysics,
  onEditGridSizing,
  physicsBlockReason = null,
  geometryBounds,
  gridMemoryMB,
  gridShape,
  gridSpacing,
  hideFooter = false,
  membershipRevision,
  mode,
  objectsCount,
  onApplyBuild,
  onCancel,
  onOpenMeshOverview,
  ready = true,
  rendered = false,
  sceneRevision,
  stale = false,
  totalCells,
}: FdmGridBuildConfirmContentProps) {
  const phase = mode ?? "pre-build";
  const errorSummary = errorMessage ? conciseFdmGridBuildError(errorMessage) : null;
  const preflightReady = ready && gridExtentMismatch === null && physicsBlockReason === null;

  const kpis = [
    { label: "Grid", value: formatShape(gridShape) },
    {
      label: "Total cells",
      value:
        totalCells != null ? totalCells.toLocaleString("en-US") : "Pending",
    },
    { label: "Cell size", value: formatCellSize(gridSpacing) },
    {
      label: "Mask memory",
      value: gridMemoryMB != null ? `${gridMemoryMB.toFixed(2)} MB` : "Pending",
    },
  ] as const;

  return (
    <div
      className="flex min-w-0 flex-col gap-3.5"
      data-fdm-grid-build-phase={phase}
    >
      {/* Top 4-tile KPI summary strip */}
      <div
        aria-label="FDM grid resolution & dimensions"
        className="grid grid-cols-2 gap-2 sm:grid-cols-4"
      >
        {kpis.map((kpi) => (
          <div
            key={kpi.label}
            className="flex min-w-0 flex-col gap-1 rounded-[var(--fm-radius-field)] border border-[var(--fm-border-subtle)] bg-[var(--fm-section-bg)] px-3 py-2.5"
          >
            <span className="truncate text-[var(--fm-font-size-2xs)] font-semibold uppercase tracking-wider text-[var(--fm-text-muted)]">
              {kpi.label}
            </span>
            <span className="truncate font-mono text-sm font-semibold tabular-nums text-[var(--fm-text-primary)]">
              {kpi.value}
            </span>
          </div>
        ))}
      </div>

      {/* Status banners (error / post-build / preflight loading or stale) */}
      {(phase === "error" || phase === "waiting") && errorMessage ? (
        <section
          aria-label="Grid build error"
          className="flex items-start gap-2.5 rounded-md border border-[var(--fm-danger)] bg-[color-mix(in_srgb,var(--fm-danger)_10%,var(--fm-bg-panel))] px-3.5 py-2.5"
        >
          <AlertTriangle
            aria-hidden="true"
            className="mt-0.5 shrink-0 text-[var(--fm-danger-text)]"
            size={15}
          />
          <div className="min-w-0 space-y-0.5">
            <h3 className="m-0 text-xs font-semibold text-[var(--fm-danger-text)]">
              {phase === "error" ? "Build Error" : "Observation paused"}
            </h3>
            <p className="m-0 text-xs text-[var(--fm-text-secondary)]">
              {errorSummary?.message}
            </p>
            <p className="m-0 text-xs text-[var(--fm-text-secondary)]">
              {errorSummary?.action}
            </p>
          </div>
        </section>
      ) : null}

      {phase === "post-build" ? (
        <section
          aria-label="Grid build completed"
          className="flex items-start gap-2.5 rounded-md border border-[color-mix(in_srgb,var(--fm-success)_45%,var(--fm-border-subtle))] bg-[color-mix(in_srgb,var(--fm-success)_10%,var(--fm-bg-panel))] px-3.5 py-2.5"
        >
          <CheckCircle2
            aria-hidden="true"
            className="mt-0.5 shrink-0 text-[var(--fm-success-text)]"
            size={15}
          />
          <div className="min-w-0 space-y-0.5">
            <h3 className="m-0 text-xs font-semibold text-[var(--fm-success-text)]">
              Grid &amp; Masks Materialized
            </h3>
            <p className="m-0 text-xs text-[var(--fm-text-secondary)]">
              {rendered
                ? "Published grid dimensions and membership masks rendered in the viewport."
                : "New grid revision published. Viewport update complete."}
            </p>
          </div>
        </section>
      ) : null}

      {gridExtentMismatch && phase === "pre-build" ? (
        <section
          aria-label="FDM cell size conflict"
          className="flex items-start gap-2.5 rounded-md border border-[var(--fm-danger)] bg-[color-mix(in_srgb,var(--fm-danger)_10%,var(--fm-bg-panel))] px-3.5 py-2.5"
          role="alert"
        >
          <AlertTriangle
            aria-hidden="true"
            className="mt-0.5 shrink-0 text-[var(--fm-danger-text)]"
            size={15}
          />
          <div className="min-w-0 space-y-0.5">
            <h3 className="m-0 text-xs font-semibold text-[var(--fm-danger-text)]">
              Cell size does not match the geometry extent
            </h3>
            <p className="m-0 text-xs text-[var(--fm-text-secondary)]">
              {gridExtentMismatch.axis} extent {formatLengthM(gridExtentMismatch.extentM)} with {formatLengthM(gridExtentMismatch.cellSizeM)} cells gives {gridExtentMismatch.cellCount} cells spanning {formatLengthM(gridExtentMismatch.realizedExtentM)}. Choose a cell size that divides this extent.
            </p>
            {onEditGridSizing ? (
              <Button size="sm" type="button" variant="secondary" onClick={onEditGridSizing}>
                Edit cell size
              </Button>
            ) : null}
          </div>
        </section>
      ) : null}

      {physicsBlockReason && phase === "pre-build" ? (
        <section
          aria-label="FDM physics requirement"
          className="flex items-start gap-2.5 rounded-md border border-[var(--fm-danger)] bg-[color-mix(in_srgb,var(--fm-danger)_10%,var(--fm-bg-panel))] px-3.5 py-2.5"
          role="alert"
        >
          <AlertTriangle
            aria-hidden="true"
            className="mt-0.5 shrink-0 text-[var(--fm-danger-text)]"
            size={15}
          />
          <div className="min-w-0 space-y-1">
            <h3 className="m-0 text-xs font-semibold text-[var(--fm-danger-text)]">
              Physics interactions required
            </h3>
            <p className="m-0 text-xs text-[var(--fm-text-secondary)]">
              {physicsBlockReason}
            </p>
            {onConfigurePhysics ? (
              <Button size="sm" type="button" variant="secondary" onClick={onConfigurePhysics}>
                Configure Physics
              </Button>
            ) : null}
          </div>
        </section>
      ) : null}

      {!preflightReady && phase === "pre-build" && !gridExtentMismatch && !physicsBlockReason ? (
        <div className="flex items-center gap-2 rounded-md border border-[var(--fm-border-subtle)] bg-[var(--fm-bg-panel)] px-3.5 py-2 text-xs text-[var(--fm-text-muted)]">
          <Loader2
            aria-hidden="true"
            className="shrink-0 animate-spin text-[var(--fm-accent-text)]"
            size={13}
          />
          <span>
            {stale
              ? "The model changed after this confirmation was prepared. Review an updated preflight."
              : "Loading current scene geometry baseline…"}
          </span>
        </div>
      ) : null}

      {/* Aligned Specification List */}
      <section
        aria-label="Source scene geometry"
        className="overflow-hidden rounded-[var(--fm-radius-field)] border border-[var(--fm-border-subtle)] bg-[var(--fm-section-bg)]"
      >
        <div className="border-b border-[var(--fm-border-subtle)] bg-[color-mix(in_oklab,var(--fm-raised-bg)_58%,transparent)] px-3.5 py-2">
          <h3 className="m-0 text-xs font-semibold text-[var(--fm-text-primary)]">
            FDM Structured Grid &amp; Mask Refresh
          </h3>
        </div>
        <dl className="m-0 divide-y divide-[var(--fm-border-subtle)]">
          <div className="flex items-center justify-between gap-4 px-3.5 py-2">
            <dt className="shrink-0 text-xs text-[var(--fm-text-muted)]">
              Target
            </dt>
            <dd className="m-0 text-right font-mono text-xs tabular-nums text-[var(--fm-text-primary)]">
              Committed scene geometry &amp; magnetic support
            </dd>
          </div>
          <div className="flex items-center justify-between gap-4 px-3.5 py-2">
            <dt className="shrink-0 text-xs text-[var(--fm-text-muted)]">
              Authored objects
            </dt>
            <dd className="m-0 text-right font-mono text-xs tabular-nums text-[var(--fm-text-primary)]">
              {objectsCount} {objectsCount === 1 ? "object" : "objects"}
            </dd>
          </div>
          <div className="flex items-center justify-between gap-4 px-3.5 py-2">
            <dt className="shrink-0 text-xs text-[var(--fm-text-muted)]">
              Geometry extents
            </dt>
            <dd className="m-0 text-right font-mono text-xs tabular-nums text-[var(--fm-text-primary)]">
              {formatBounds(geometryBounds)}
            </dd>
          </div>
          {membershipRevision != null ? (
            <div className="flex items-center justify-between gap-4 px-3.5 py-2">
              <dt className="shrink-0 text-xs text-[var(--fm-text-muted)]">
                Current mask revision
              </dt>
              <dd className="m-0 text-right font-mono text-xs tabular-nums text-[var(--fm-text-primary)]">
                Revision {membershipRevision}
              </dd>
            </div>
          ) : null}
        </dl>
      </section>

      {/* Compact subtle command metadata line */}
      <p className="m-0 px-0.5 font-mono text-xs tabular-nums text-[var(--fm-text-muted)]">
        {commandId ?? "grid.build-fdm"} ·{" "}
        {sceneRevision != null ? `Revision ${sceneRevision}` : "Scene baseline"}
      </p>

      {/* Inline footer fallback when rendered standalone outside DialogFooter */}
      {!hideFooter ? (
        <div className="mt-1 flex flex-wrap items-center justify-between gap-2 border-t border-[var(--fm-border-subtle)] pt-3.5">
          <FdmGridBuildConfirmFooter
            mode={mode}
            ready={preflightReady}
            onApplyBuild={onApplyBuild}
            onCancel={onCancel}
            onOpenMeshOverview={onOpenMeshOverview}
          />
        </div>
      ) : null}
    </div>
  );
}
