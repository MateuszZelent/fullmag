"use client";

import {
  BookmarkPlus,
  Box,
  Code2,
  Copy,
  Download,
  Layers,
  Play,
  SlidersHorizontal,
  Square,
} from "lucide-react";
import { useState, type JSX } from "react";

import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
  type ActiveResultFieldPlane,
  type AnalyzeModulePanelProps,
  type AnalyzeRightToolPanelDescriptor,
  type AnalyzeSplitMode,
  type FolderBatchAggregationMode,
} from "@/kernel/analysis";
import type { ModeScalarRepresentation } from "@/shared/domain/analysis/modeDiagnostics";
import type {
  TrajectoryBaseline,
  TrajectoryComponent,
  TrajectoryOperation,
  TrajectoryWindow,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Separator } from "@/shared/ui/Separator";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";
import { cn } from "@/shared/utils/className";

import {
  POSTPROCESS_BASELINES,
  POSTPROCESS_COMPONENTS,
  POSTPROCESS_OPERATIONS,
  POSTPROCESS_RIGHT_TOOL_IDS,
  POSTPROCESS_WINDOWS,
  POSTPROCESS_ZERO_PADS,
} from "../postprocessMetadata";
import {
  formatFrequencyGHz,
  formatRoiBoxSummary,
  usePostprocessWorkspaceController,
  usePostprocessWorkspaceSelector,
} from "../postprocessWorkspaceStore";

/**
 * Right Tool Panel 1: `Pipeline & Window`
 * Fine-grained controls for time bounds `[t0, t1]`, component, baseline, window,
 * zero-padding, absorber crop, and explicit `roi_box` `[x0, x1, y0, y1]`.
 */
export function PipelineWindowToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const controller = usePostprocessWorkspaceController();
  const spec = usePostprocessWorkspaceSelector((s) => s.spec, controller);
  const inspectMeta = usePostprocessWorkspaceSelector((s) => s.inspectMeta, controller);

  const shape = inspectMeta?.arrays[0]?.shape;
  const maxX = shape && shape.length >= 2 ? shape[1]! : 64;
  const maxY = shape && shape.length >= 3 ? shape[2]! : 64;
  const roi = spec.roi_box ?? [0, maxX, 0, maxY];

  const updateRoiCoord = (index: 0 | 1 | 2 | 3, value: number) => {
    if (!Number.isFinite(value)) return;
    const next: [number, number, number, number] = [roi[0], roi[1], roi[2], roi[3]];
    next[index] = Math.max(0, Math.floor(value));
    controller.setRoiBox(next);
  };

  return (
    <div
      className="flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto p-fm-3 [overscroll-behavior:contain] [scrollbar-gutter:stable]"
      data-slot="postprocess-tool-pipeline-window"
    >
      <div className="flex items-center justify-between gap-fm-2">
        <h4 className="text-fm-xs font-semibold text-fm-primary">Pipeline &amp; Window</h4>
        <Badge variant="secondary">{spec.operation}</Badge>
      </div>

      <div className="flex flex-col gap-fm-1">
        <span className="text-fm-2xs font-medium text-fm-muted">Component</span>
        <SegmentedControl<TrajectoryComponent>
          aria-label="Pipeline component"
          columns={4}
          options={POSTPROCESS_COMPONENTS}
          value={spec.component}
          onValueChange={(component) => controller.updateSpec({ component })}
        />
      </div>

      <div className="flex flex-col gap-fm-1">
        <span className="text-fm-2xs font-medium text-fm-muted">Baseline</span>
        <SegmentedControl<TrajectoryBaseline>
          aria-label="Pipeline baseline"
          columns={3}
          options={POSTPROCESS_BASELINES}
          value={spec.baseline}
          onValueChange={(baseline) => controller.updateSpec({ baseline })}
        />
      </div>

      <div className="flex flex-col gap-fm-1">
        <span className="text-fm-2xs font-medium text-fm-muted">Window Taper</span>
        <SegmentedControl<TrajectoryWindow>
          aria-label="Pipeline window taper"
          columns={2}
          options={POSTPROCESS_WINDOWS.map((w) => ({
            value: w.value,
            label: w.shortLabel,
            accessibleLabel: w.label,
          }))}
          value={spec.window}
          onValueChange={(window) => controller.updateSpec({ window })}
        />
      </div>

      <div className="flex flex-col gap-fm-1">
        <span className="text-fm-2xs font-medium text-fm-muted">Zero-Pad Factor</span>
        <SegmentedControl<`${1 | 2 | 4}`>
          aria-label="Pipeline zero-pad factor"
          columns={3}
          options={POSTPROCESS_ZERO_PADS.map((z) => ({
            value: `${z.value}` as `${1 | 2 | 4}`,
            label: z.label,
          }))}
          value={`${spec.zero_pad_factor}` as `${1 | 2 | 4}`}
          onValueChange={(v) =>
            controller.updateSpec({ zero_pad_factor: Number(v) as 1 | 2 | 4 })
          }
        />
      </div>

      <Separator />

      <div className="flex flex-col gap-fm-2">
        <div className="flex items-center justify-between gap-fm-2">
          <span className="text-fm-xs font-medium text-fm-primary">
            Spatial ROI (<span className="font-fm-mono">roi_box</span>)
          </span>
          {spec.roi_box ? (
            <Button size="sm" variant="ghost" onClick={() => controller.clearRoiBox()}>
              Clear
            </Button>
          ) : null}
        </div>
        <span className="font-fm-mono text-fm-2xs tabular-nums text-fm-muted">
          {formatRoiBoxSummary(spec.roi_box)}
        </span>
        <div className="grid grid-cols-2 gap-fm-2">
          <label className="flex flex-col gap-0.5 text-fm-2xs text-fm-muted">
            <span>x₀ (cell)</span>
            <Input
              aria-label="ROI x0"
              className="font-fm-mono text-fm-xs tabular-nums"
              min={0}
              type="number"
              value={roi[0]}
              onChange={(e) => updateRoiCoord(0, Number(e.target.value))}
            />
          </label>
          <label className="flex flex-col gap-0.5 text-fm-2xs text-fm-muted">
            <span>x₁ (excl.)</span>
            <Input
              aria-label="ROI x1"
              className="font-fm-mono text-fm-xs tabular-nums"
              min={1}
              type="number"
              value={roi[1]}
              onChange={(e) => updateRoiCoord(1, Number(e.target.value))}
            />
          </label>
          <label className="flex flex-col gap-0.5 text-fm-2xs text-fm-muted">
            <span>y₀ (cell)</span>
            <Input
              aria-label="ROI y0"
              className="font-fm-mono text-fm-xs tabular-nums"
              min={0}
              type="number"
              value={roi[2]}
              onChange={(e) => updateRoiCoord(2, Number(e.target.value))}
            />
          </label>
          <label className="flex flex-col gap-0.5 text-fm-2xs text-fm-muted">
            <span>y₁ (excl.)</span>
            <Input
              aria-label="ROI y1"
              className="font-fm-mono text-fm-xs tabular-nums"
              min={1}
              type="number"
              value={roi[3]}
              onChange={(e) => updateRoiCoord(3, Number(e.target.value))}
            />
          </label>
        </div>

        <label className="flex items-center justify-between gap-fm-2 text-fm-xs text-fm-secondary">
          <span>Absorber ROI Crop</span>
          <Switch
            aria-label="Toggle absorber crop"
            checked={spec.roi_crop_absorber}
            onCheckedChange={(checked) =>
              controller.updateSpec({ roi_crop_absorber: checked })
            }
          />
        </label>
      </div>
    </div>
  );
}

/**
 * Right Tool Panel 2: `Transform & Batch`
 * Transform-specific options (`axis_angle_deg`, STFT window/hop) + Folder Batch
 * aggregation mode, concurrency, and quick Run/Cancel controls.
 */
export function TransformBatchToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const controller = usePostprocessWorkspaceController();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const spec = usePostprocessWorkspaceSelector((s) => s.spec, controller);
  const aggregationMode = usePostprocessWorkspaceSelector(
    (s) => s.batchAggregationMode,
    controller,
  );
  const concurrency = usePostprocessWorkspaceSelector(
    (s) => s.batchConcurrency,
    controller,
  );
  const batchRunning = usePostprocessWorkspaceSelector((s) => s.batchRunning, controller);

  return (
    <div
      className="flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto p-fm-3 [overscroll-behavior:contain] [scrollbar-gutter:stable]"
      data-slot="postprocess-tool-transform-batch"
    >
      <h4 className="text-fm-xs font-semibold text-fm-primary">Transform &amp; Batch</h4>

      <div className="flex flex-col gap-fm-1">
        <span className="text-fm-2xs font-medium text-fm-muted">Operation</span>
        <div className="flex flex-col gap-1" role="group" aria-label="Transform operation">
          {POSTPROCESS_OPERATIONS.map((op) => {
            const active = spec.operation === op.id;
            return (
              <button
                key={op.id}
                type="button"
                aria-pressed={active}
                className={cn(
                  "flex min-w-0 items-center justify-between gap-fm-2 rounded-fm-sm border px-fm-2 py-1.5 text-left text-fm-xs transition-colors",
                  active
                    ? "border-fm-analyze-accent bg-fm-raised text-fm-primary"
                    : "border-fm-subtle bg-fm-field text-fm-secondary hover:bg-fm-hover",
                )}
                onClick={() =>
                  controller.updateSpec({ operation: op.id as TrajectoryOperation })
                }
              >
                <span className="truncate font-medium">{op.label}</span>
                <span className="shrink-0 font-fm-symbol text-fm-2xs italic text-fm-muted">
                  {op.symbol}
                </span>
              </button>
            );
          })}
        </div>
      </div>

      {spec.operation === "dispersion_1d" ? (
        <label className="flex flex-col gap-fm-1 text-fm-2xs text-fm-muted">
          <span>Propagation Angle θ (°)</span>
          <Input
            aria-label="Dispersion axis angle in degrees"
            className="font-fm-mono text-fm-xs tabular-nums"
            type="number"
            value={spec.axis_angle_deg ?? 0}
            onChange={(e) => {
              const deg = Number(e.target.value);
              if (Number.isFinite(deg)) {
                controller.updateSpec({ axis_angle_deg: deg });
              }
            }}
          />
        </label>
      ) : null}

      {spec.operation === "stft" ? (
        <div className="grid grid-cols-2 gap-fm-2">
          <label className="flex flex-col gap-0.5 text-fm-2xs text-fm-muted">
            <span>STFT Window</span>
            <Input
              aria-label="STFT window samples"
              className="font-fm-mono text-fm-xs tabular-nums"
              min={8}
              type="number"
              value={spec.stft_window_samples ?? 64}
              onChange={(e) => {
                const n = Math.max(8, Math.floor(Number(e.target.value)));
                if (Number.isFinite(n)) {
                  controller.updateSpec({ stft_window_samples: n });
                }
              }}
            />
          </label>
          <label className="flex flex-col gap-0.5 text-fm-2xs text-fm-muted">
            <span>STFT Hop</span>
            <Input
              aria-label="STFT hop samples"
              className="font-fm-mono text-fm-xs tabular-nums"
              min={1}
              type="number"
              value={spec.stft_hop_samples ?? 16}
              onChange={(e) => {
                const n = Math.max(1, Math.floor(Number(e.target.value)));
                if (Number.isFinite(n)) {
                  controller.updateSpec({ stft_hop_samples: n });
                }
              }}
            />
          </label>
        </div>
      ) : null}

      <Separator />

      <div className="flex flex-col gap-fm-2">
        <span className="text-fm-xs font-semibold text-fm-primary">Folder Batch Options</span>

        <div className="flex flex-col gap-fm-1">
          <span className="text-fm-2xs text-fm-muted">Aggregation</span>
          <SegmentedControl<FolderBatchAggregationMode>
            aria-label="Folder batch aggregation"
            columns={2}
            options={[
              { value: "sweep-map", label: "Sweep Map" },
              { value: "curve-overlay", label: "Overlay" },
            ]}
            value={aggregationMode}
            onValueChange={(mode) => controller.setBatchAggregationMode(mode)}
          />
        </div>

        <div className="flex flex-col gap-fm-1">
          <span className="text-fm-2xs text-fm-muted">
            Concurrency ({concurrency} parallel requests)
          </span>
          <SegmentedControl<`${1 | 2 | 3 | 4}`>
            aria-label="Folder batch concurrency"
            columns={4}
            options={[
              { value: "1", label: "1" },
              { value: "2", label: "2" },
              { value: "3", label: "3" },
              { value: "4", label: "4" },
            ]}
            value={`${Math.min(4, Math.max(1, concurrency))}` as `${1 | 2 | 3 | 4}`}
            onValueChange={(v) => controller.setBatchConcurrency(Number(v))}
          />
        </div>

        <div className="flex items-center gap-fm-2">
          <Button
            size="sm"
            variant="primary"
            className="flex-1"
            disabled={batchRunning || activeSource?.kind !== "folder-batch"}
            disabledReason="Scan or open a folder-batch source first."
            onClick={() => void controller.runBatchRecipe()}
          >
            <Play size={12} aria-hidden="true" />
            <span>Run Batch</span>
          </Button>
          <Button
            size="sm"
            variant="danger"
            disabled={!batchRunning}
            disabledReason="No active batch run to cancel."
            onClick={() => controller.cancelBatchRecipe()}
          >
            <Square size={12} aria-hidden="true" />
            <span>Cancel</span>
          </Button>
        </div>
      </div>
    </div>
  );
}

/**
 * Right Tool Panel 3: `2D/3D Mode`
 * Controls `analysisContextStore.activeResultFieldRef` (mode representation,
 * nodal lines, arrows, slice plane/fraction, split layout, and FFT peak mode slice picker).
 */
export function Mode2D3DToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const controller = usePostprocessWorkspaceController();
  const analysisContext = useAnalysisContextStore();
  const activeField = useAnalysisContextSelector((s) => s.activeResultFieldRef);
  const splitMode = useAnalysisContextSelector((s) => s.splitMode);
  const lastResult = usePostprocessWorkspaceSelector(
    (s) => s.lastSingleResult,
    controller,
  );
  const selectedPeakIndex = usePostprocessWorkspaceSelector(
    (s) => s.selectedPeakIndex,
    controller,
  );

  const spatialViz = useAnalysisContextSelector((s) => s.spatialVisualization);
  const patchField = (patch: Partial<NonNullable<typeof activeField>>) => {
    if (!activeField) return;
    analysisContext.patchSpatialVisualization({
      ...(patch.plane !== undefined ? { plane: patch.plane } : {}),
      ...(patch.sliceFraction !== undefined ? { sliceFraction: patch.sliceFraction } : {}),
      ...(patch.showNodes !== undefined ? { showContours: patch.showNodes } : {}),
      ...(patch.showArrows !== undefined ? { showArrows: patch.showArrows } : {}),
    });
    analysisContext.setActiveResultFieldRef({
      ...activeField,
      ...patch,
    });
  };

  return (
    <div
      className="flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto p-fm-3 [overscroll-behavior:contain] [scrollbar-gutter:stable]"
      data-slot="postprocess-tool-mode-2d-3d"
    >
      <div className="flex items-center justify-between gap-fm-2">
        <h4 className="text-fm-xs font-semibold text-fm-primary">2D/3D Spatial Mode</h4>
        {activeField?.frequencyHz != null ? (
          <Badge variant="accent">{formatFrequencyGHz(activeField.frequencyHz)}</Badge>
        ) : null}
      </div>

      <div className="flex flex-col gap-fm-1">
        <span className="text-fm-2xs font-medium text-fm-muted">Analyze Split Pane</span>
        <SegmentedControl<AnalyzeSplitMode>
          aria-label="Spatial mode split layout"
          columns={4}
          options={[
            { value: "solo", label: "Solo" },
            { value: "split-2d", label: "+ 2D" },
            { value: "split-3d", label: "+ 3D" },
            { value: "compare-ab", label: "A/B" },
          ]}
          value={splitMode}
          onValueChange={(mode) => analysisContext.setSplitMode(mode)}
        />
      </div>

      {activeField ? (
        <>
          <div className="flex flex-col gap-fm-1">
            <span className="text-fm-2xs font-medium text-fm-muted">Representation</span>
            <SegmentedControl<ModeScalarRepresentation>
              aria-label="Mode scalar representation"
              columns={2}
              options={[
                { value: "amplitude", label: "|m̃| Amp" },
                { value: "phase", label: "φ Phase" },
                { value: "phasor", label: "Phasor" },
                { value: "chirality", label: "s₃ Chiral" },
              ]}
              value={activeField.representation}
              onValueChange={(representation) => patchField({ representation })}
            />
          </div>

          <div className="flex flex-col gap-fm-1">
            <span className="text-fm-2xs font-medium text-fm-muted">Slice Plane</span>
            <SegmentedControl<ActiveResultFieldPlane>
              aria-label="Spatial slice plane"
              columns={3}
              options={[
                { value: "xy", label: "XY" },
                { value: "xz", label: "XZ" },
                { value: "yz", label: "YZ" },
              ]}
              value={spatialViz.plane}
              onValueChange={(plane) => patchField({ plane })}
            />
          </div>

          <div className="flex flex-col gap-fm-1">
            <div className="flex items-center justify-between text-fm-2xs text-fm-muted">
              <span>Slice Fraction</span>
              <span className="font-fm-mono tabular-nums">
                {Math.round(spatialViz.sliceFraction * 100)}%
              </span>
            </div>
            <Slider
              aria-label="Slice plane fraction"
              max={1}
              min={0}
              step={0.05}
              value={[spatialViz.sliceFraction]}
              onValueChange={(vals) => {
                if (vals[0] !== undefined) patchField({ sliceFraction: vals[0] });
              }}
            />
          </div>

          <label className="flex items-center justify-between text-fm-xs text-fm-secondary">
            <span>Show Nodal Lines</span>
            <Switch
              aria-label="Show nodal lines"
              checked={spatialViz.showContours}
              onCheckedChange={(showNodes) => patchField({ showNodes })}
            />
          </label>

          <label className="flex items-center justify-between text-fm-xs text-fm-secondary">
            <span>Show Vector Arrows</span>
            <Switch
              aria-label="Show vector arrows"
              checked={spatialViz.showArrows}
              onCheckedChange={(showArrows) => patchField({ showArrows })}
            />
          </label>
        </>
      ) : (
        <p className="text-fm-xs text-fm-muted">
          Run Temporal FFT and click a spectral peak to project its{" "}
          <span className="font-fm-symbol italic">
            m̃(x, y, f<sub>0</sub>)
          </span>{" "}
          mode slice into Analyze 2D/3D.
        </p>
      )}

      {lastResult?.operation === "temporal_fft" && lastResult.peaks.length > 0 ? (
        <>
          <Separator />
          <div className="flex flex-col gap-fm-1">
            <span className="text-fm-2xs font-medium text-fm-muted">
              Extract Mode Slice at Peak
            </span>
            <div className="flex flex-col gap-1">
              {lastResult.peaks.map((pk, idx) => (
                <button
                  key={`${pk.frequency_hz}-${idx}`}
                  type="button"
                  aria-pressed={idx === selectedPeakIndex}
                  className={cn(
                    "flex items-center justify-between rounded-fm-sm border px-fm-2 py-1 font-fm-mono text-fm-xs tabular-nums transition-colors",
                    idx === selectedPeakIndex
                      ? "border-fm-analyze-accent bg-fm-raised text-fm-primary"
                      : "border-fm-subtle bg-fm-field text-fm-secondary hover:bg-fm-hover",
                  )}
                  onClick={() => void controller.selectTemporalFftPeak(idx)}
                >
                  <span>Peak #{idx + 1}</span>
                  <span>{formatFrequencyGHz(pk.frequency_hz)}</span>
                </button>
              ))}
            </div>
          </div>
        </>
      ) : null}
    </div>
  );
}

/**
 * Right Tool Panel 4: `Export & Python (zarr/h5py)`
 * Live reproducible Python script preview, clipboard copy, `.py` file download,
 * and `AnalysisPersistenceAdapter` recipe save.
 */
export function ExportPythonToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const controller = usePostprocessWorkspaceController();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const spec = usePostprocessWorkspaceSelector((s) => s.spec, controller);
  const inspectMeta = usePostprocessWorkspaceSelector((s) => s.inspectMeta, controller);
  const aggregationMode = usePostprocessWorkspaceSelector(
    (s) => s.batchAggregationMode,
    controller,
  );
  const copyStatus = usePostprocessWorkspaceSelector(
    (s) => s.copyStatusMessage,
    controller,
  );
  const savingRecipe = usePostprocessWorkspaceSelector((s) => s.savingRecipe, controller);

  const [scriptScope, setScriptScope] = useState<"single" | "batch">(
    activeSource?.kind === "folder-batch" ? "batch" : "single",
  );

  // Re-evaluate script whenever spec, inspectMeta, or batch aggregation changes
  const script =
    scriptScope === "batch"
      ? controller.getFolderBatchPythonScript()
      : controller.getSinglePythonScript();

  const handleCopy = async () => {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(script);
        controller.setCopyStatusMessage(
          scriptScope === "batch"
            ? "Copied Folder Batch Python script."
            : "Copied Single Trajectory Python (zarr/h5py) script.",
        );
        return;
      }
    } catch {
      // Clipboard unavailable
    }
    controller.setCopyStatusMessage("Clipboard access unavailable in this context.");
  };

  const handleDownloadPy = () => {
    if (typeof Blob === "undefined" || typeof URL === "undefined") return;
    const blob = new Blob([script], { type: "text/x-python;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download =
      scriptScope === "batch"
        ? `fullmag_batch_${aggregationMode}.py`
        : `fullmag_${spec.operation}_${inspectMeta?.format ?? "zarr"}.py`;
    link.click();
    URL.revokeObjectURL(url);
  };

  return (
    <div
      className="flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto p-fm-3 [overscroll-behavior:contain] [scrollbar-gutter:stable]"
      data-slot="postprocess-tool-export-python"
    >
      <h4 className="text-fm-xs font-semibold text-fm-primary">
        Export &amp; Python (zarr/h5py)
      </h4>

      <SegmentedControl<"single" | "batch">
        aria-label="Python export script scope"
        columns={2}
        options={[
          { value: "single", label: "Single File" },
          { value: "batch", label: "Folder Batch" },
        ]}
        value={scriptScope}
        onValueChange={setScriptScope}
      />

      <div className="flex flex-wrap items-center gap-fm-2">
        <Button size="sm" variant="primary" onClick={() => void handleCopy()}>
          <Copy size={12} aria-hidden="true" />
          <span>Copy Python</span>
        </Button>
        <Button size="sm" variant="secondary" onClick={handleDownloadPy}>
          <Download size={12} aria-hidden="true" />
          <span>Download .py</span>
        </Button>
        <Button
          size="sm"
          variant="secondary"
          disabled={savingRecipe}
          onClick={() =>
            void controller.saveCurrentRecipe({
              mode: scriptScope === "batch" ? "folder-batch" : "single-trajectory",
            })
          }
        >
          <BookmarkPlus size={12} aria-hidden="true" />
          <span>Save Recipe</span>
        </Button>
      </div>

      {copyStatus ? (
        <div
          role="status"
          className="rounded-fm-sm border border-fm-subtle bg-fm-field px-fm-2 py-1 text-fm-2xs text-fm-secondary"
        >
          {copyStatus}
        </div>
      ) : null}

      <pre
        aria-label="Reproducible Python postprocessing script"
        className="max-h-96 min-w-0 overflow-auto rounded-fm-field border border-fm-border bg-fm-field p-fm-2 font-fm-mono text-fm-2xs leading-relaxed text-fm-primary [overscroll-behavior:contain]"
      >
        <code>{script}</code>
      </pre>
    </div>
  );
}

export const POSTPROCESS_RIGHT_TOOL_PANELS: readonly AnalyzeRightToolPanelDescriptor[] = [
  {
    id: POSTPROCESS_RIGHT_TOOL_IDS.pipelineWindow,
    label: "Pipeline & Window",
    icon: SlidersHorizontal,
    Component: PipelineWindowToolPanel,
  },
  {
    id: POSTPROCESS_RIGHT_TOOL_IDS.transformBatch,
    label: "Transform & Batch",
    icon: Layers,
    Component: TransformBatchToolPanel,
  },
  {
    id: POSTPROCESS_RIGHT_TOOL_IDS.mode2d3d,
    label: "2D/3D Mode",
    icon: Box,
    Component: Mode2D3DToolPanel,
  },
  {
    id: POSTPROCESS_RIGHT_TOOL_IDS.exportPython,
    label: "Export & Python (zarr/h5py)",
    icon: Code2,
    Component: ExportPythonToolPanel,
  },
];
