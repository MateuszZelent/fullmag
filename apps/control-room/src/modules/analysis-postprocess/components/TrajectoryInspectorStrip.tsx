"use client";

import { AlertTriangle, CheckCircle2, Database, RefreshCw } from "lucide-react";
import type { JSX } from "react";

import { useAnalysisContextSelector } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { cn } from "@/shared/utils/className";

import { formatTrajectoryFormatChip } from "../postprocessMetadata";
import {
  basenameOfPath,
  formatByteSize,
  formatDtPs,
  formatFrequencyGHz,
  formatKMaxRadPerUm,
  formatShapeTuple,
  isActiveSimulationPartialSource,
  usePostprocessWorkspaceController,
  usePostprocessWorkspaceSelector,
  type PostprocessWorkspaceController,
} from "../postprocessWorkspaceStore";

export interface TrajectoryInspectorStripProps {
  readonly controller?: PostprocessWorkspaceController;
  readonly className?: string;
}

/**
 * Metadata-first (< 50 ms) header strip summarizing the active `.zarr` / `.h5`
 * trajectory: format chip, `Partial (running)` active-write badge, uniform
 * sampling indicator, tensor shape, Δt, f_Nyq, k_max, and chunked byte footprint.
 */
export function TrajectoryInspectorStrip({
  controller: explicitController,
  className,
}: TrajectoryInspectorStripProps): JSX.Element {
  const controller = usePostprocessWorkspaceController(explicitController);
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const selectedPath = usePostprocessWorkspaceSelector(
    (s) => s.selectedTrajectoryPath,
    controller,
  );
  const inspectMeta = usePostprocessWorkspaceSelector((s) => s.inspectMeta, controller);
  const inspectLoading = usePostprocessWorkspaceSelector(
    (s) => s.inspectLoading,
    controller,
  );
  const inspectError = usePostprocessWorkspaceSelector((s) => s.inspectError, controller);
  const inspectElapsedMs = usePostprocessWorkspaceSelector(
    (s) => s.inspectElapsedMs,
    controller,
  );

  const isPartialRunning = isActiveSimulationPartialSource(activeSource);
  const selectedArrayInfo = inspectMeta?.arrays.find(
    (arr) => arr.name === inspectMeta.selected_array,
  ) ?? inspectMeta?.arrays[0];

  const handleRefresh = () => {
    const pathToInspect = selectedPath ?? inspectMeta?.path;
    if (pathToInspect) {
      void controller.inspectTrajectoryPath(pathToInspect, inspectMeta?.selected_array);
    }
  };

  const handleArrayChange = (nextArray: string) => {
    const pathToInspect = selectedPath ?? inspectMeta?.path;
    if (pathToInspect) {
      void controller.inspectTrajectoryPath(pathToInspect, nextArray);
    }
  };

  const latencyLabel =
    inspectElapsedMs != null
      ? inspectElapsedMs < 50
        ? `< 50 ms (${inspectElapsedMs.toFixed(0)} ms)`
        : `${inspectElapsedMs.toFixed(0)} ms`
      : null;

  return (
    <section
      aria-label="Trajectory metadata summary"
      className={cn(
        "min-w-0 rounded-fm-section border border-fm-border bg-fm-panel p-fm-3 shadow-none",
        className,
      )}
      data-slot="trajectory-inspector-strip"
    >
      <div role="status" className={inspectMeta?.time_sampling_method === "assumed_1ps" ? "mb-fm-2 text-sm" : undefined}>
        {inspectMeta?.time_sampling_method === "assumed_1ps"
          ? "Physical sampling time is unavailable. The displayed frequency scale assumes 1 ps per frame."
          : null}
      </div>
      <div className="flex flex-wrap items-center justify-between gap-fm-2 min-w-0">
        <div className="flex min-w-0 flex-wrap items-center gap-fm-2">
          <Database size={14} className="shrink-0 text-fm-analyze-accent-text" aria-hidden="true" />
          <span className="truncate font-fm-mono text-fm-sm font-semibold text-fm-primary">
            {inspectMeta
              ? basenameOfPath(inspectMeta.path)
              : selectedPath
                ? basenameOfPath(selectedPath)
                : "No trajectory selected"}
          </span>

          {inspectMeta ? (
            <Badge variant="accent" data-slot="trajectory-format-chip">
              {formatTrajectoryFormatChip(inspectMeta.format)}
            </Badge>
          ) : null}

          {isPartialRunning ? (
            <Badge variant="warning" data-slot="trajectory-partial-badge">
              Partial (running)
            </Badge>
          ) : null}

          {inspectMeta ? (
            inspectMeta.uniform_sampling ? (
              <Badge variant="success" data-slot="trajectory-sampling-badge">
                <CheckCircle2 size={11} className="mr-1 inline" aria-hidden="true" />
                Uniform{" "}
                <span className="font-fm-symbol italic">Δt</span>
              </Badge>
            ) : (
              <Badge variant="warning" data-slot="trajectory-sampling-badge">
                <AlertTriangle size={11} className="mr-1 inline" aria-hidden="true" />
                Non-uniform{" "}
                <span className="font-fm-symbol italic">Δt</span>
              </Badge>
            )
          ) : null}

          {latencyLabel ? (
            <span className="font-fm-mono text-fm-2xs tabular-nums text-fm-muted">
              {latencyLabel}
            </span>
          ) : null}
        </div>

        <div className="flex items-center gap-fm-2 shrink-0">
          {inspectMeta && inspectMeta.arrays.length > 1 ? (
            <div className="w-36 min-w-0">
              <Select
                value={inspectMeta.selected_array}
                onValueChange={handleArrayChange}
              >
                <SelectTrigger aria-label="Trajectory array" density="compact">
                  <SelectValue placeholder="Array" />
                </SelectTrigger>
                <SelectContent>
                  {inspectMeta.arrays.map((arr) => (
                    <SelectItem key={arr.name} value={arr.name}>
                      {arr.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          ) : null}

          <Button
            size="sm"
            variant="secondary"
            disabled={inspectLoading || (!selectedPath && !inspectMeta?.path)}
            disabledReason="Select a trajectory file to inspect metadata."
            onClick={handleRefresh}
          >
            <RefreshCw
              size={13}
              className={cn(inspectLoading && "animate-spin")}
              aria-hidden="true"
            />
            <span>{inspectLoading ? "Inspecting…" : "Inspect"}</span>
          </Button>
        </div>
      </div>

      {inspectError ? (
        <div
          role="alert"
          className="mt-fm-2 rounded-fm-sm border border-fm-danger bg-fm-field px-fm-2 py-fm-1 text-fm-xs text-fm-danger-text"
        >
          {inspectError}
        </div>
      ) : null}

      {inspectMeta ? (
        <dl
          className="mt-fm-2 grid gap-x-fm-4 gap-y-fm-1 border-t border-fm-subtle pt-fm-2"
          data-slot="trajectory-metadata-grid"
          style={{
            gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 96px), 1fr))",
          }}
        >
          <div className="min-w-0">
            <dt className="text-fm-2xs text-fm-muted">Shape</dt>
            <dd className="truncate font-fm-mono text-fm-xs tabular-nums text-fm-primary">
              {formatShapeTuple(selectedArrayInfo?.shape)}
            </dd>
          </div>

          <div className="min-w-0">
            <dt className="text-fm-2xs text-fm-muted">
              <span className="font-fm-symbol italic">Δt</span>
            </dt>
            <dd className="truncate font-fm-mono text-fm-xs tabular-nums text-fm-primary">
              {formatDtPs(inspectMeta.dt_s)}
            </dd>
          </div>

          <div className="min-w-0">
            <dt className="text-fm-2xs text-fm-muted">
              <span className="font-fm-symbol italic">f</span>
              <sub>Nyq</sub>
            </dt>
            <dd className="truncate font-fm-mono text-fm-xs tabular-nums text-fm-primary">
              {formatFrequencyGHz(inspectMeta.nyquist_hz)}
            </dd>
          </div>

          <div className="min-w-0">
            <dt className="text-fm-2xs text-fm-muted">
              <span className="font-fm-symbol italic">k</span>
              <sub>max</sub>
            </dt>
            <dd className="truncate font-fm-mono text-fm-xs tabular-nums text-fm-primary">
              {formatKMaxRadPerUm(inspectMeta.k_max_rad_per_m)}
            </dd>
          </div>

          <div className="min-w-0">
            <dt className="text-fm-2xs text-fm-muted">Chunks</dt>
            <dd className="truncate font-fm-mono text-fm-xs tabular-nums text-fm-primary">
              {formatShapeTuple(selectedArrayInfo?.chunks)}
            </dd>
          </div>

          <div className="min-w-0">
            <dt className="text-fm-2xs text-fm-muted">Chunked Size</dt>
            <dd className="truncate font-fm-mono text-fm-xs tabular-nums text-fm-primary">
              {formatByteSize(selectedArrayInfo?.size_bytes)}
              {selectedArrayInfo?.dtype ? ` · ${selectedArrayInfo.dtype}` : ""}
            </dd>
          </div>
        </dl>
      ) : (
        <p className="mt-fm-2 text-fm-xs text-fm-muted">
          Choose a trajectory from the left drawer or enter a path to inspect chunk layout,{" "}
          <span className="font-fm-symbol italic">Δt</span>,{" "}
          <span className="font-fm-symbol italic">f</span>
          <sub>Nyq</sub>, and{" "}
          <span className="font-fm-symbol italic">k</span>
          <sub>max</sub> without loading array chunks into memory.
        </p>
      )}
    </section>
  );
}
