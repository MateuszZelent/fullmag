"use client";

import type { SceneResource } from "@/kernel/api/apiTypes";
import { Button } from "@/shared/ui/Button";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";

import { SamplingDiagnostics } from "../../../panels/stages/SamplingDiagnostics";
import { SamplingPlanCard } from "../../../panels/study/ConnectedInspectorSpec";
import type { RunWorkflowDisplayInfo } from "./stageShared";

export function RunStageSamplingAuthoring({
  activeNodeCount,
  durationS,
  effectiveSamplePeriodS,
  onAddFieldAutosave,
  onDurationChange,
  onEditTableClock,
  resolvedWorkflow,
}: {
  activeNodeCount?: number;
  durationS: number;
  effectiveSamplePeriodS: number | null;
  onAddFieldAutosave?: () => void;
  onDurationChange: (seconds: number) => void;
  onEditTableClock?: () => void;
  resolvedWorkflow: RunWorkflowDisplayInfo;
}) {
  const currentN =
    effectiveSamplePeriodS && effectiveSamplePeriodS > 0 && durationS > 0
      ? Math.max(1, Math.round(durationS / effectiveSamplePeriodS))
      : null;
  const currentDfGHz =
    durationS > 0 ? 1 / (durationS * 1e9) : null;
  return (
    <div className="grid gap-2">
      <SamplingPlanCard
        activeNodeCount={activeNodeCount}
        durationS={durationS}
        fieldEveryS={resolvedWorkflow.fieldEveryS}
        nyquistClockLabel={resolvedWorkflow.coupledClockLabel}
        nyquistPeriodS={effectiveSamplePeriodS}
        onAddFieldAutosave={onAddFieldAutosave}
        onEditTableClock={onEditTableClock}
        sincCutoffHz={resolvedWorkflow.sincCutoffHz}
        tableColumnCount={resolvedWorkflow.tableColumnCount}
        tablePeriodS={resolvedWorkflow.tablePeriodS}
        tableSourceStageId={resolvedWorkflow.tableSourceStageId}
      />
      <div
        className="grid gap-2 rounded border border-fm-subtle bg-fm-app p-2"
        data-slot="run-stage-spectral-authoring"
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="grid gap-0.5">
            <span className="text-fm-2xs font-medium text-fm-secondary">
              Spectral Target Authoring (couples to Duration t_end)
            </span>
            <span className="text-fm-2xs text-fm-muted">
              {resolvedWorkflow.coupledClockLabel
                ? `Coupled clock: ${resolvedWorkflow.coupledClockLabel}`
                : "Coupled clock: none active (set a Table or Field Autosave clock first)"}
            </span>
          </div>
          {effectiveSamplePeriodS ? (
            <div className="flex flex-wrap items-center gap-1">
              {[512, 1024, 2048, 4096].map((nPreset) => (
                <Button
                  key={nPreset}
                  size="sm"
                  type="button"
                  variant={currentN === nPreset ? "primary" : "ghost"}
                  onClick={() =>
                    onDurationChange(nPreset * effectiveSamplePeriodS)
                  }
                >
                  {`N=${nPreset}`}
                </Button>
              ))}
            </div>
          ) : null}
        </div>
        <div className="grid grid-cols-2 gap-2">
          <label className="grid gap-1 text-fm-2xs text-fm-muted">
            <span>Target samples N</span>
            <NumericDraftInput
              aria-label="Target sample count N"
              className="font-fm-mono text-fm-xs tabular-nums"
              disabled={!effectiveSamplePeriodS}
              integer
              min={4}
              value={currentN}
              onCommit={(n) => {
                if (
                  effectiveSamplePeriodS &&
                  n !== null &&
                  Number.isFinite(n) &&
                  n >= 4
                ) {
                  onDurationChange(n * effectiveSamplePeriodS);
                }
              }}
            />
          </label>
          <label className="grid gap-1 text-fm-2xs text-fm-muted">
            <span>Target Δf (GHz)</span>
            <NumericDraftInput
              aria-label="Target frequency resolution delta f in GHz"
              className="font-fm-mono text-fm-xs tabular-nums"
              formatValue={(v) => Number(v.toFixed(4)).toString()}
              min={1e-6}
              value={
                currentDfGHz != null && Number.isFinite(currentDfGHz)
                  ? currentDfGHz
                  : null
              }
              onCommit={(dfGHz) => {
                if (dfGHz !== null && Number.isFinite(dfGHz) && dfGHz > 0) {
                  onDurationChange(1 / (dfGHz * 1e9));
                }
              }}
            />
          </label>
        </div>
      </div>
      <SamplingDiagnostics
        durationS={durationS}
        sampling={resolvedWorkflow.effectiveSampling}
      />
    </div>
  );
}

export function resolveSceneActiveNodeCount(scene: SceneResource | null): number | undefined {
  if (!scene || typeof scene !== "object") return undefined;
  const raw = scene as Record<string, unknown>;
  const tryGrid = (candidate: unknown): number | undefined => {
    if (!candidate || typeof candidate !== "object") return undefined;
    const rec = candidate as Record<string, unknown>;
    for (const key of ["grid_cells", "cells", "size_cells", "dimensions"]) {
      const arr = rec[key];
      if (Array.isArray(arr) && arr.length >= 3) {
        const a = Number(arr[0]);
        const b = Number(arr[1]);
        const c = Number(arr[2]);
        if (Number.isFinite(a) && Number.isFinite(b) && Number.isFinite(c) && a > 0 && b > 0 && c > 0) {
          return Math.round(a * b * c);
        }
      }
    }
    const nx = Number(rec.nx);
    const ny = Number(rec.ny);
    const nz = Number(rec.nz ?? 1);
    if (Number.isFinite(nx) && Number.isFinite(ny) && Number.isFinite(nz) && nx > 0 && ny > 0 && nz > 0) {
      return Math.round(nx * ny * nz);
    }
    for (const key of ["active_node_count", "node_count", "cell_count"]) {
      const n = Number(rec[key]);
      if (Number.isFinite(n) && n > 0) return Math.round(n);
    }
    return undefined;
  };
  return (
    tryGrid(raw.mesh) ??
    tryGrid(raw.grid) ??
    tryGrid((raw.study as Record<string, unknown> | undefined)?.mesh) ??
    tryGrid((raw.study as Record<string, unknown> | undefined)?.grid)
  );
}
