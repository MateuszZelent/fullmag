"use client";

import {
  BookmarkPlus,
  Box,
  Code2,
  Copy,
  Download,
  FolderOpen,
  Layers,
  Play,
  SlidersHorizontal,
  Square,
} from "lucide-react";
import { useEffect, useState, type JSX } from "react";

import { useOptionalKernel } from "@/kernel/KernelContext";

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
  TrajectoryComputeDevice,
  TrajectoryDetrend,
  TrajectoryFftMethod,
  TrajectoryFoldAgg,
  TrajectoryOperation,
  TrajectoryOrthAvgMode,
  TrajectoryWindow,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Separator } from "@/shared/ui/Separator";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";
import { cn } from "@/shared/utils/className";

import {
  POSTPROCESS_BASELINES,
  POSTPROCESS_COMPONENTS,
  POSTPROCESS_COMPUTE_DEVICES,
  POSTPROCESS_DETRENDS,
  POSTPROCESS_FFT_METHODS,
  POSTPROCESS_OPERATIONS,
  POSTPROCESS_ORTH_AVG_MODES,
  POSTPROCESS_RIGHT_TOOL_IDS,
  POSTPROCESS_WINDOWS,
  POSTPROCESS_ZERO_PADS,
} from "../postprocessMetadata";
import {
  formatByteSize,
  formatDtPs,
  formatFrequencyGHz,
  formatKMaxRadPerUm,
  formatRoiBoxSummary,
  usePostprocessWorkspaceController,
  usePostprocessWorkspaceSelector,
} from "../postprocessWorkspaceStore";

/**
 * Right Tool Panel 1: `Pipeline & Window`
 * Fine-grained controls for time bounds `[t0, t1]`, component, baseline, window,
 * zero-padding, absorber crop, and explicit `roi_box` `[x0, x1, y0, y1]`.
 */
function ReferenceM0PathRow({
  value,
  onChange,
}: {
  readonly value: string;
  readonly onChange: (nextPath: string | null) => void;
}) {
  const kernel = useOptionalKernel();
  const canBrowse = Boolean(
    kernel?.hasServerFileBrowserHost?.() && kernel?.requestServerFileBrowser,
  );
  return (
    <div className="flex items-center gap-fm-1.5">
      <Input
        aria-label="Reference m0 relaxation snapshot path"
        className="min-w-0 flex-1 font-fm-mono text-fm-2xs"
        placeholder="Path to relaxed m0 .zarr / .h5"
        value={value}
        onChange={(e) => onChange(e.target.value.trim() || null)}
      />
      {canBrowse && kernel?.requestServerFileBrowser ? (
        <Button
          aria-label="Browse server for reference m0 snapshot"
          onClick={() => {
            void kernel
              .requestServerFileBrowser?.({
                allowCreateFolder: false,
                allowUpload: true,
                confirmLabel: "Select",
                extensions: [".zarr", ".zarr.zip", ".h5", ".hdf5", ".ovf"],
                initialPath: value.trim() || null,
                mode: "open-file",
                title: "Select Reference m0 Snapshot",
              })
              .then((selection) => {
                if (selection) onChange(selection.path);
              });
          }}
          size="sm"
          type="button"
          variant="secondary"
        >
          <FolderOpen aria-hidden="true" className="h-3.5 w-3.5" />
          Browse…
        </Button>
      ) : null}
    </div>
  );
}

export function PipelineWindowToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const controller = usePostprocessWorkspaceController();
  const spec = usePostprocessWorkspaceSelector((s) => s.spec, controller);
  const inspectMeta = usePostprocessWorkspaceSelector((s) => s.inspectMeta, controller);
  const deviceInfo = usePostprocessWorkspaceSelector((s) => s.deviceInfo, controller);
  const lastResult = usePostprocessWorkspaceSelector((s) => s.lastSingleResult, controller);

  useEffect(() => {
    if (!deviceInfo) {
      void controller.refreshDeviceInfo();
    }
  }, [controller, deviceInfo]);

  const femNodal = inspectMeta?.axis_order === "fem_nodal";
  const selectedArrayInfo = inspectMeta?.arrays.find(
    (a) => a.name === inspectMeta.selected_array,
  ) ?? inspectMeta?.arrays[0];
  const maxX =
    inspectMeta?.grid_shape?.[0] ??
    (selectedArrayInfo && selectedArrayInfo.shape.length >= 2 ? selectedArrayInfo.shape[1]! : 64);
  const maxY =
    inspectMeta?.grid_shape?.[1] ??
    (selectedArrayInfo && selectedArrayInfo.shape.length >= 3 ? selectedArrayInfo.shape[2]! : 64);
  const maxZ = inspectMeta?.grid_shape?.[2] ?? 1;
  const maxFrames =
    inspectMeta?.total_frames ?? selectedArrayInfo?.shape[0] ?? 0;
  const roi = spec.roi_box ?? [0, maxX, 0, maxY];
  const zRange = spec.z_range ?? [0, maxZ];
  const strides = spec.strides ?? [1, 1, 1, 1];
  const downsample = spec.downsample_shape ?? null;

  const roiNx = Math.max(1, roi[1] - roi[0]);
  const roiNy = Math.max(1, roi[3] - roi[2]);
  const roiNz = Math.max(1, zRange[1] - zRange[0]);
  const dtRaw = inspectMeta?.dt_s ?? 0;
  const ntFromTime =
    spec.frame_start == null &&
    spec.frame_end == null &&
    dtRaw > 0 &&
    (spec.t_start_s != null || spec.t_end_s != null)
      ? Math.max(
          1,
          Math.min(
            maxFrames || 1,
            Math.floor(
              ((spec.t_end_s ?? (maxFrames > 0 ? (maxFrames - 1) * dtRaw : 0)) -
                (spec.t_start_s ?? 0)) /
                dtRaw,
            ) + 1,
          ),
        )
      : null;
  const ntWindow = Math.max(
    1,
    ntFromTime ?? (spec.frame_end ?? (maxFrames || 1)) - (spec.frame_start ?? 0),
  );
  const effNt = Math.max(1, Math.ceil(ntWindow / Math.max(1, strides[0])));
  const effNz = downsample
    ? Math.min(downsample[0], Math.ceil(roiNz / Math.max(1, strides[1])))
    : Math.max(1, Math.ceil(roiNz / Math.max(1, strides[1])));
  const effNy = downsample
    ? Math.min(downsample[1], Math.ceil(roiNy / Math.max(1, strides[2])))
    : Math.max(1, Math.ceil(roiNy / Math.max(1, strides[2])));
  const effNx = downsample
    ? Math.min(downsample[2], Math.ceil(roiNx / Math.max(1, strides[3])))
    : Math.max(1, Math.ceil(roiNx / Math.max(1, strides[3])));
  const dtEff = dtRaw * Math.max(1, strides[0]);
  const nyqEffHz = dtEff > 0 ? 0.5 / dtEff : null;
  const dxEff =
    (inspectMeta?.cell_size_m?.[0] ?? 0) *
    (downsample
      ? Math.max(1, strides[3]) * (Math.ceil(roiNx / Math.max(1, strides[3])) / Math.max(1, effNx))
      : Math.max(1, strides[3]));
  const kMaxEff = !femNodal && dxEff > 0 ? Math.PI / dxEff : null;
  const estWorkingBytes = effNt * effNz * effNy * effNx * 3 * 8;

  const activeDevice = inspectMeta?.device_info ?? deviceInfo;
  const telemetry = lastResult?.compute_telemetry ?? null;

  const updateRoiCoord = (index: 0 | 1 | 2 | 3, value: number | null) => {
    if (value === null || !Number.isFinite(value)) return;
    const next: [number, number, number, number] = [roi[0], roi[1], roi[2], roi[3]];
    next[index] = Math.max(0, Math.floor(value));
    controller.setRoiBox(next);
  };

  const updateStride = (index: 0 | 1 | 2 | 3, value: number | null) => {
    if (value === null || !Number.isFinite(value)) return;
    const next: [number, number, number, number] = [
      strides[0],
      strides[1],
      strides[2],
      strides[3],
    ];
    next[index] = Math.max(1, Math.floor(value));
    const isIdentity = next.every((v) => v === 1);
    controller.updateSpec({ strides: isIdentity ? null : next });
  };

  const updateDownsample = (index: 0 | 1 | 2, value: number | null) => {
    const fullTarget: [number, number, number] = [roiNz, roiNy, roiNx];
    const base: [number, number, number] = downsample
      ? [downsample[0], downsample[1], downsample[2]]
      : [roiNz, roiNy, roiNx];
    if (value === null || !Number.isFinite(value) || value <= 0) {
      base[index] = fullTarget[index]!;
    } else {
      base[index] = Math.max(1, Math.floor(value));
    }
    const isIdentity =
      base[0] >= roiNz && base[1] >= roiNy && base[2] >= roiNx;
    controller.updateSpec({ downsample_shape: isIdentity ? null : base });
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

      {/* Quick Speed / Downsampling Presets */}
      {!femNodal && (
        <div className="flex flex-col gap-fm-1">
          <span className="text-fm-2xs font-medium text-fm-muted">Resolution Preset</span>
          <div className="grid grid-cols-3 gap-1">
            <Button
              size="sm"
              variant={!spec.strides && !spec.downsample_shape ? "primary" : "secondary"}
              onClick={() => controller.applyQuickSpeedPreset("full")}
            >
              Full Res
            </Button>
            <Button
              size="sm"
              variant={spec.downsample_shape ? "primary" : "secondary"}
              onClick={() => controller.applyQuickSpeedPreset("draft_50")}
            >
              Draft 50×50
            </Button>
            <Button
              size="sm"
              variant={spec.strides && !spec.downsample_shape ? "primary" : "secondary"}
              onClick={() => controller.applyQuickSpeedPreset("stride_2")}
            >
              Stride ::2
            </Button>
          </div>
        </div>
      )}

      <div className="flex flex-col gap-fm-1">
        <span className="text-fm-2xs font-medium text-fm-muted">Component</span>
        <select
          aria-label="Pipeline component"
          className="h-fm-control-sm w-full rounded-fm-control border border-fm-control-border bg-fm-field px-fm-2 text-fm-xs text-fm-primary outline-none focus-visible:ring-2 focus-visible:ring-fm-accent"
          value={spec.component}
          onChange={(e) =>
            controller.updateSpec({ component: e.target.value as TrajectoryComponent })
          }
        >
          {POSTPROCESS_COMPONENTS.map((c) => (
            <option key={c.value} value={c.value}>
              {c.label}
            </option>
          ))}
        </select>
      </div>

      <div className="flex flex-col gap-fm-1">
        <span className="text-fm-2xs font-medium text-fm-muted">FFT Spatial Method</span>
        <SegmentedControl<TrajectoryFftMethod>
          aria-label="FFT spatial averaging method"
          columns={2}
          options={POSTPROCESS_FFT_METHODS.map((m) => ({
            value: m.value,
            label: m.label,
            accessibleLabel: m.description,
          }))}
          value={spec.fft_method ?? "coherent_mean"}
          onValueChange={(fft_method) => controller.updateSpec({ fft_method })}
        />
      </div>

      <div className="flex flex-col gap-fm-1">
        <span className="text-fm-2xs font-medium text-fm-muted">Static Baseline (m − m₀)</span>
        <select
          aria-label="Pipeline baseline"
          className="h-fm-control-sm w-full rounded-fm-control border border-fm-control-border bg-fm-field px-fm-2 text-fm-xs text-fm-primary outline-none focus-visible:ring-2 focus-visible:ring-fm-accent"
          value={spec.baseline}
          onChange={(e) =>
            controller.updateSpec({ baseline: e.target.value as TrajectoryBaseline })
          }
        >
          {POSTPROCESS_BASELINES.map((b) => (
            <option key={b.value} value={b.value}>
              {b.label}
            </option>
          ))}
        </select>
        {spec.baseline === "reference_m0" ? (
          <ReferenceM0PathRow
            value={spec.reference_m0_path ?? ""}
            onChange={(nextPath) =>
              controller.updateSpec({
                reference_m0_path: nextPath,
              })
            }
          />
        ) : null}
      </div>

      <div className="flex flex-col gap-fm-1">
        <span className="text-fm-2xs font-medium text-fm-muted">Detrend</span>
        <SegmentedControl<TrajectoryDetrend>
          aria-label="Temporal detrend mode"
          columns={3}
          options={POSTPROCESS_DETRENDS}
          value={spec.detrend ?? "none"}
          onValueChange={(detrend) => controller.updateSpec({ detrend })}
        />
      </div>

      <div className="flex flex-col gap-fm-1">
        <span className="text-fm-2xs font-medium text-fm-muted">Window Taper</span>
        <select
          aria-label="Pipeline window taper"
          className="h-fm-control-sm w-full rounded-fm-control border border-fm-control-border bg-fm-field px-fm-2 text-fm-xs text-fm-primary outline-none focus-visible:ring-2 focus-visible:ring-fm-accent"
          value={spec.window}
          onChange={(e) =>
            controller.updateSpec({
              window: e.target.value as TrajectoryWindow,
              window_param: null,
            })
          }
        >
          {POSTPROCESS_WINDOWS.map((w) => (
            <option key={w.value} value={w.value}>
              {w.label}
            </option>
          ))}
        </select>
        {spec.window === "kaiser" || spec.window === "tukey" ? (
          <label className="flex items-center justify-between gap-fm-2 text-fm-2xs text-fm-muted">
            <span>{spec.window === "kaiser" ? "Kaiser β" : "Tukey α (0..1)"}</span>
            <NumericDraftInput
              aria-label="Window shape parameter"
              className="w-20 font-fm-mono text-fm-xs tabular-nums"
              min={0}
              max={spec.window === "tukey" ? 1 : undefined}
              value={spec.window_param ?? (spec.window === "kaiser" ? 6.0 : 0.5)}
              onCommit={(v) => {
                if (v !== null) controller.updateSpec({ window_param: v });
              }}
            />
          </label>
        ) : null}
      </div>

      <div className="flex flex-col gap-fm-1">
        <span
          className="text-fm-2xs font-medium text-fm-muted"
          title="Zero-padding interpolates frequency bins smoothly without improving Rayleigh resolution Δf = 1/T."
        >
          Zero-Pad Factor
        </span>
        <SegmentedControl<`${1 | 2 | 4 | 8}`>
          aria-label="Pipeline zero-pad factor"
          columns={4}
          options={POSTPROCESS_ZERO_PADS.map((z) => ({
            value: `${z.value}` as `${1 | 2 | 4 | 8}`,
            label: z.label,
          }))}
          value={`${spec.zero_pad_factor}` as `${1 | 2 | 4 | 8}`}
          onValueChange={(v) =>
            controller.updateSpec({ zero_pad_factor: Number(v) as 1 | 2 | 4 | 8 })
          }
        />
      </div>

      <label className="flex items-center justify-between gap-fm-2 text-fm-xs text-fm-secondary">
        <span>Remove 0 Hz (DC Bin)</span>
        <Switch
          aria-label="Remove 0 Hz DC bin"
          checked={Boolean(spec.remove_dc_bin)}
          onCheckedChange={(checked) => controller.updateSpec({ remove_dc_bin: checked })}
        />
      </label>

      <label className="flex items-center justify-between gap-fm-2 text-fm-xs text-fm-secondary">
        <span>ALS Background Removal</span>
        <Switch
          aria-label="Toggle ALS baseline subtraction"
          checked={Boolean(spec.apply_als_baseline)}
          onCheckedChange={(checked) => controller.updateSpec({ apply_als_baseline: checked })}
        />
      </label>

      {spec.apply_als_baseline ? (
        <div className="grid grid-cols-2 gap-fm-2">
          <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
            <span>ALS λ (smooth)</span>
            <NumericDraftInput
              aria-label="ALS smoothness lambda"
              className="font-fm-mono text-fm-xs tabular-nums"
              min={1}
              value={spec.als_lambda ?? 1e4}
              onCommit={(v) => {
                if (v !== null) controller.updateSpec({ als_lambda: v });
              }}
            />
          </label>
          <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
            <span>ALS p (asym)</span>
            <NumericDraftInput
              aria-label="ALS asymmetry parameter p"
              className="font-fm-mono text-fm-xs tabular-nums"
              min={1e-4}
              max={0.5}
              value={spec.als_p ?? 0.01}
              onCommit={(v) => {
                if (v !== null) controller.updateSpec({ als_p: v });
              }}
            />
          </label>
        </div>
      ) : null}

      <div className="grid grid-cols-2 gap-fm-2">
        <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
          <span>f_min (GHz)</span>
          <NumericDraftInput
            aria-label="Minimum frequency GHz"
            className="font-fm-mono text-fm-xs tabular-nums"
            allowEmpty
            min={0}
            placeholder="0"
            value={spec.f_min_hz != null ? spec.f_min_hz * 1e-9 : null}
            onCommit={(v) =>
              controller.updateSpec({
                f_min_hz: v === null ? null : Math.max(0, v) * 1e9,
              })
            }
          />
        </label>
        <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
          <span>f_max (GHz)</span>
          <NumericDraftInput
            aria-label="Maximum frequency GHz"
            className="font-fm-mono text-fm-xs tabular-nums"
            allowEmpty
            min={0}
            placeholder="Nyquist"
            value={spec.f_max_hz != null ? spec.f_max_hz * 1e-9 : null}
            onCommit={(v) =>
              controller.updateSpec({
                f_max_hz: v === null || v <= 0 ? null : v * 1e9,
              })
            }
          />
        </label>
      </div>

      <Separator />

      {/* Spatial ROI, Z-Layer, Frame Range, Striding & Block-Mean Downsampling */}
      <div className="flex flex-col gap-fm-2">
        <div className="flex items-center justify-between gap-fm-2">
          <span className="text-fm-xs font-medium text-fm-primary">
            {femNodal ? "Frame range" : <>Spatial ROI &amp; Slice (<span className="font-fm-mono">{maxX}×{maxY}×{maxZ}</span>)</>}
          </span>
          {spec.roi_box || spec.z_range || spec.frame_start != null || spec.frame_end != null ? (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                controller.clearRoiBox();
                controller.updateSpec({ z_range: null, frame_start: null, frame_end: null });
              }}
            >
              Reset
            </Button>
          ) : null}
        </div>
        {!femNodal && (
          <div className="grid grid-cols-2 gap-fm-2">
          <span className="font-fm-mono text-fm-2xs tabular-nums text-fm-muted">
            {formatRoiBoxSummary(spec.roi_box)} · z: [{zRange[0]}, {zRange[1]})
          </span>
            <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
              <span>x₀ (cell)</span>
              <NumericDraftInput
                aria-label="ROI x0"
                className="font-fm-mono text-fm-xs tabular-nums"
                integer
                min={0}
                max={Math.max(0, maxX - 1)}
                value={roi[0]}
                onCommit={(v) => updateRoiCoord(0, v)}
              />
            </label>
            <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
              <span>x₁ (excl.)</span>
              <NumericDraftInput
                aria-label="ROI x1"
                className="font-fm-mono text-fm-xs tabular-nums"
                integer
                min={1}
                max={maxX}
                value={roi[1]}
                onCommit={(v) => updateRoiCoord(1, v)}
              />
            </label>
            <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
              <span>y₀ (cell)</span>
              <NumericDraftInput
                aria-label="ROI y0"
                className="font-fm-mono text-fm-xs tabular-nums"
                integer
                min={0}
                max={Math.max(0, maxY - 1)}
                value={roi[2]}
                onCommit={(v) => updateRoiCoord(2, v)}
              />
            </label>
            <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
              <span>y₁ (excl.)</span>
              <NumericDraftInput
                aria-label="ROI y1"
                className="font-fm-mono text-fm-xs tabular-nums"
                integer
                min={1}
                max={maxY}
                value={roi[3]}
                onCommit={(v) => updateRoiCoord(3, v)}
              />
            </label>
            {maxZ > 1 ? (
              <>
                <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
                  <span>z₀ (layer)</span>
                  <NumericDraftInput
                    aria-label="ROI z0"
                    className="font-fm-mono text-fm-xs tabular-nums"
                    integer
                    min={0}
                    max={maxZ - 1}
                    value={zRange[0]}
                    onCommit={(v) => {
                      if (v !== null) {
                        controller.updateSpec({ z_range: [v, Math.max(v + 1, zRange[1])] });
                      }
                    }}
                  />
                </label>
                <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
                  <span>z₁ (excl.)</span>
                  <NumericDraftInput
                    aria-label="ROI z1"
                    className="font-fm-mono text-fm-xs tabular-nums"
                    integer
                    min={1}
                    max={maxZ}
                    value={zRange[1]}
                    onCommit={(v) => {
                      if (v !== null) {
                        controller.updateSpec({
                          z_range: [zRange[0], Math.max(zRange[0] + 1, v)],
                        });
                      }
                    }}
                  />
                </label>
              </>
            ) : null}
          </div>
        )}
        <div className="grid grid-cols-2 gap-fm-2">
          <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
            <span>Frame Start</span>
            <NumericDraftInput
              aria-label="Frame start index"
              className="font-fm-mono text-fm-xs tabular-nums"
              allowEmpty
              integer
              min={0}
              placeholder="0"
              value={spec.frame_start ?? null}
              onCommit={(v) => controller.updateSpec({ frame_start: v })}
            />
          </label>
          <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
            <span>Frame End</span>
            <NumericDraftInput
              aria-label="Frame end index"
              className="font-fm-mono text-fm-xs tabular-nums"
              allowEmpty
              integer
              min={2}
              placeholder={maxFrames > 0 ? String(maxFrames) : "End"}
              value={spec.frame_end ?? null}
              onCommit={(v) => controller.updateSpec({ frame_end: v })}
            />
          </label>
        </div>

        <div className="flex flex-col gap-fm-1">
          <span className="text-fm-2xs font-medium text-fm-muted">
            Strides [<span className="font-fm-mono">::t, ::z, ::y, ::x</span>]
          </span>
          <div className="grid grid-cols-2 gap-fm-2">
            {(["t", "z", "y", "x"] as const).slice(0, femNodal ? 1 : 4).map((axis, idx) => (
              <label key={axis} className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
                <span className="font-fm-mono">::{axis}</span>
                <NumericDraftInput
                  aria-label={`Stride ${axis}`}
                  className="font-fm-mono text-fm-xs tabular-nums"
                  integer
                  min={1}
                  value={strides[idx]}
                  onCommit={(v) => updateStride(idx as 0 | 1 | 2 | 3, v)}
                />
              </label>
            ))}
          </div>
        </div>

        {!femNodal && (
          <div className="flex flex-col gap-fm-1">
            <div className="flex items-center justify-between gap-fm-2">
              <span className="text-fm-2xs font-medium text-fm-muted">
                Block-Mean Downsample [x, y, z]
              </span>
              {downsample ? (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => controller.updateSpec({ downsample_shape: null })}
                >
                  Off
                </Button>
              ) : null}
            </div>
            <div className="grid grid-cols-3 gap-1">
              <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
                <span>N_x</span>
                <NumericDraftInput
                  aria-label="Downsample target Nx"
                  className="font-fm-mono text-fm-xs tabular-nums"
                  allowEmpty
                  integer
                  min={1}
                  placeholder={String(roiNx)}
                  value={downsample ? downsample[2] : null}
                  onCommit={(v) => updateDownsample(2, v)}
                />
              </label>
              <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
                <span>N_y</span>
                <NumericDraftInput
                  aria-label="Downsample target Ny"
                  className="font-fm-mono text-fm-xs tabular-nums"
                  allowEmpty
                  integer
                  min={1}
                  placeholder={String(roiNy)}
                  value={downsample ? downsample[1] : null}
                  onCommit={(v) => updateDownsample(1, v)}
                />
              </label>
              <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
                <span>N_z</span>
                <NumericDraftInput
                  aria-label="Downsample target Nz"
                  className="font-fm-mono text-fm-xs tabular-nums"
                  allowEmpty
                  integer
                  min={1}
                  placeholder={String(roiNz)}
                  value={downsample ? downsample[0] : null}
                  onCommit={(v) => updateDownsample(0, v)}
                />
              </label>
            </div>
          </div>
        )}
        <div className="rounded-fm-sm border border-fm-subtle bg-fm-field px-fm-2 py-1.5 font-fm-mono text-fm-2xs tabular-nums text-fm-muted">
          <div>
            Eff: {effNt}×{effNx}×{effNy}×{effNz} · {formatByteSize(estWorkingBytes)}
          </div>
          {dtEff > 0 ? (
            <div>
              Δt {formatDtPs(dtEff)} · f_Nyq {formatFrequencyGHz(nyqEffHz)}
              {kMaxEff ? ` · k_max ${formatKMaxRadPerUm(kMaxEff)}` : ""}
            </div>
          ) : null}
        </div>

        {!femNodal && (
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
        )}
      </div>

      <Separator />

      {/* Compute Device Policy & GPU/VRAM Telemetry */}
      <div className="flex flex-col gap-fm-2" data-slot="postprocess-compute-device">
        <div className="flex items-center justify-between gap-fm-2">
          <span className="text-fm-xs font-medium text-fm-primary">Compute Device</span>
          {activeDevice ? (
            <Badge variant={activeDevice.has_cuda ? "accent" : "secondary"}>
              {activeDevice.has_cuda ? "CUDA Ready" : "CPU Only"}
            </Badge>
          ) : null}
        </div>
        <SegmentedControl<TrajectoryComputeDevice>
          aria-label="Compute execution device"
          columns={3}
          options={POSTPROCESS_COMPUTE_DEVICES.map((d) => ({
            value: d.value,
            label: d.value === "auto" ? "Auto" : d.value === "gpu" ? "GPU" : "CPU",
            accessibleLabel: d.label,
          }))}
          value={spec.compute_device ?? "auto"}
          onValueChange={(compute_device) => controller.updateSpec({ compute_device })}
        />
        {(spec.compute_device ?? "auto") !== "cpu" ? (
          <label className="flex items-center justify-between gap-fm-2 text-fm-2xs text-fm-muted">
            <span>VRAM Cap (MiB)</span>
            <NumericDraftInput
              aria-label="GPU VRAM budget cap in MiB"
              className="w-24 font-fm-mono text-fm-xs tabular-nums"
              allowEmpty
              integer
              min={64}
              placeholder="Auto (80%)"
              value={spec.vram_budget_mb ?? null}
              onCommit={(v) => controller.updateSpec({ vram_budget_mb: v })}
            />
          </label>
        ) : null}
        {activeDevice ? (
          <div className="font-fm-mono text-fm-2xs tabular-nums text-fm-muted">
            {activeDevice.device_name}
            {activeDevice.has_cuda && activeDevice.total_vram_bytes > 0
              ? ` · Free ${formatByteSize(activeDevice.free_vram_bytes)} / ${formatByteSize(activeDevice.total_vram_bytes)}`
              : ""}
          </div>
        ) : null}
        {telemetry ? (
          <div className="flex flex-wrap items-center gap-1 rounded-fm-sm border border-fm-subtle bg-fm-field px-fm-2 py-1 font-fm-mono text-fm-2xs text-fm-secondary">
            <Badge variant={telemetry.executed_mode.startsWith("gpu") ? "accent" : "secondary"}>
              {telemetry.backend_label}
            </Badge>
            <span>{telemetry.elapsed_ms.toFixed(1)} ms</span>
            {telemetry.tile_count > 1 ? <span>· {telemetry.tile_count} tiles</span> : null}
            {telemetry.fallback_reason ? (
              <span className="text-fm-muted">({telemetry.fallback_reason})</span>
            ) : null}
          </div>
        ) : null}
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
  const femNodal = usePostprocessWorkspaceSelector((s) => s.inspectMeta?.axis_order === "fem_nodal", controller);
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
          {POSTPROCESS_OPERATIONS.filter((op) => !femNodal || op.id === "temporal_fft" || op.id === "stft").map((op) => {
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

      {spec.operation === "dispersion_1d" || spec.operation === "dispersion_3d" ? (
        <div className="flex flex-col gap-fm-2" data-slot="postprocess-dispersion-options">
          {spec.operation === "dispersion_1d" ? (
            <label className="flex flex-col gap-fm-1 text-fm-2xs text-fm-muted">
              <span>Propagation Angle θ (°)</span>
              <NumericDraftInput
                aria-label="Dispersion axis angle in degrees"
                className="font-fm-mono text-fm-xs tabular-nums"
                value={spec.axis_angle_deg ?? 0}
                onCommit={(deg) => {
                  if (deg !== null) controller.updateSpec({ axis_angle_deg: deg });
                }}
              />
            </label>
          ) : null}

          <div className="flex flex-col gap-fm-1">
            <span className="text-fm-2xs text-fm-muted">Spatial Window</span>
            <select
              aria-label="Dispersion spatial window"
              className="h-fm-control-sm w-full rounded-fm-control border border-fm-control-border bg-fm-field px-fm-2 text-fm-xs text-fm-primary outline-none focus-visible:ring-2 focus-visible:ring-fm-accent"
              value={spec.space_window ?? "rect"}
              onChange={(e) =>
                controller.updateSpec({
                  space_window: e.target.value as TrajectoryWindow,
                  space_window_param: null,
                })
              }
            >
              {POSTPROCESS_WINDOWS.map((w) => (
                <option key={w.value} value={w.value}>
                  {w.label}
                </option>
              ))}
            </select>
            {spec.space_window === "kaiser" || spec.space_window === "tukey" ? (
              <label className="flex items-center justify-between gap-fm-2 text-fm-2xs text-fm-muted">
                <span>
                  {spec.space_window === "kaiser" ? "Spatial Kaiser β" : "Spatial Tukey α (0..1)"}
                </span>
                <NumericDraftInput
                  aria-label="Spatial window shape parameter"
                  className="w-20 font-fm-mono text-fm-xs tabular-nums"
                  min={0}
                  max={spec.space_window === "tukey" ? 1 : undefined}
                  value={spec.space_window_param ?? (spec.space_window === "kaiser" ? 6.0 : 0.5)}
                  onCommit={(v) => {
                    if (v !== null) controller.updateSpec({ space_window_param: v });
                  }}
                />
              </label>
            ) : null}
          </div>

          <div className="flex flex-col gap-fm-1">
            <span className="text-fm-2xs text-fm-muted">k Zero-Pad</span>
            <SegmentedControl<`${1 | 2 | 4}`>
              aria-label="Spatial k zero-pad factor"
              columns={3}
              options={[
                { value: "1", label: "1×" },
                { value: "2", label: "2×" },
                { value: "4", label: "4×" },
              ]}
              value={`${spec.k_zero_pad_factor ?? 1}` as `${1 | 2 | 4}`}
              onValueChange={(v) =>
                controller.updateSpec({ k_zero_pad_factor: Number(v) as 1 | 2 | 4 })
              }
            />
          </div>

          <div className="flex flex-col gap-fm-1">
            <span className="text-fm-2xs text-fm-muted">Orthogonal Reduction</span>
            <SegmentedControl<TrajectoryOrthAvgMode>
              aria-label="Orthogonal axis averaging mode"
              columns={2}
              options={POSTPROCESS_ORTH_AVG_MODES}
              value={spec.orth_avg_mode ?? "coherent_magnetization"}
              onValueChange={(orth_avg_mode) => controller.updateSpec({ orth_avg_mode })}
            />
          </div>

          {spec.operation === "dispersion_1d" ? (
            <div className="flex flex-col gap-fm-1.5">
              <label className="flex flex-col gap-0.5 text-fm-2xs text-fm-muted">
                <span>BZ Fold Period a (nm)</span>
                <NumericDraftInput
                  aria-label="Brillouin zone lattice period in nm"
                  className="font-fm-mono text-fm-xs tabular-nums"
                  allowEmpty
                  min={0}
                  placeholder="Off"
                  value={spec.fold_period_m != null ? spec.fold_period_m * 1e9 : null}
                  onCommit={(nm) =>
                    controller.updateSpec({
                      fold_period_m: nm === null || nm <= 0 ? null : nm * 1e-9,
                    })
                  }
                />
              </label>
              {spec.fold_period_m != null && spec.fold_period_m > 0 ? (
                <div className="flex flex-col gap-1">
                  <span className="text-fm-2xs text-fm-muted">BZ Fold Aggregation</span>
                  <SegmentedControl<TrajectoryFoldAgg>
                    aria-label="Brillouin zone fold aggregation"
                    columns={2}
                    options={[
                      { value: "sum", label: "Sum" },
                      { value: "max", label: "Max" },
                    ]}
                    value={spec.fold_agg ?? "sum"}
                    onValueChange={(fold_agg) => controller.updateSpec({ fold_agg })}
                  />
                </div>
              ) : null}
            </div>
          ) : null}
        </div>
      ) : null}

      {spec.operation === "stft" ? (
        <div className="grid grid-cols-2 gap-fm-2">
          <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
            <span>STFT Window</span>
            <NumericDraftInput
              aria-label="STFT window samples"
              className="font-fm-mono text-fm-xs tabular-nums"
              integer
              min={8}
              value={spec.stft_window_samples ?? 64}
              onCommit={(n) => {
                if (n !== null) controller.updateSpec({ stft_window_samples: n });
              }}
            />
          </label>
          <label className="flex min-w-0 flex-col gap-0.5 text-fm-2xs text-fm-muted">
            <span>STFT Hop</span>
            <NumericDraftInput
              aria-label="STFT hop samples"
              className="font-fm-mono text-fm-xs tabular-nums"
              integer
              min={1}
              value={spec.stft_hop_samples ?? 16}
              onCommit={(n) => {
                if (n !== null) controller.updateSpec({ stft_hop_samples: n });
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

  const [customFreqGHz, setCustomFreqGHz] = useState<string>("");
  const spec = usePostprocessWorkspaceSelector((s) => s.spec, controller);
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
          Run Temporal FFT and click a spectral peak (or enter any frequency below) to project its{" "}
          <span className="font-fm-symbol italic">
            m̃(r, f<sub>0</sub>)
          </span>{" "}
          mode into Analyze 2D/3D.
        </p>
      )}

      <Separator />
      <div className="flex flex-col gap-fm-2" data-slot="postprocess-arbitrary-mode-extractor">
        <span className="text-fm-2xs font-medium text-fm-muted">
          Extract Mode at Arbitrary f₀ (GHz)
        </span>
        <div className="flex items-center gap-1">
          <Input
            aria-label="Arbitrary mode extraction frequency GHz"
            className="flex-1 font-fm-mono text-fm-xs tabular-nums"
            inputMode="decimal"
            placeholder={
              spec.focus_frequency_hz != null
                ? (spec.focus_frequency_hz * 1e-9).toFixed(2)
                : "e.g. 9.80"
            }
            type="text"
            value={customFreqGHz}
            onChange={(e) => setCustomFreqGHz(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                const trimmed = customFreqGHz.trim();
                const fGHz = trimmed !== "" ? Number(trimmed) : Number.NaN;
                if (Number.isFinite(fGHz) && fGHz > 0) {
                  void controller.extractModeAtFrequency(fGHz * 1e9, {
                    extract3D: Boolean(spec.extract_mode_3d),
                  });
                }
              }
            }}
          />
          <Button
            size="sm"
            variant="secondary"
            disabled={
              customFreqGHz.trim() === "" ||
              !Number.isFinite(Number(customFreqGHz)) ||
              Number(customFreqGHz) <= 0
            }
            disabledReason="Enter a positive frequency in GHz."
            onClick={() => {
              const trimmed = customFreqGHz.trim();
              if (trimmed === "") return;
              const fGHz = Number(trimmed);
              if (Number.isFinite(fGHz) && fGHz > 0) {
                void controller.extractModeAtFrequency(fGHz * 1e9, {
                  extract3D: Boolean(spec.extract_mode_3d),
                });
              }
            }}
          >
            Extract
          </Button>
        </div>
        <label className="flex items-center justify-between text-fm-xs text-fm-secondary">
          <span>Extract Full 3D Vector Volume</span>
          <Switch
            aria-label="Extract full 3D complex vector mode volume"
            checked={Boolean(spec.extract_mode_3d)}
            onCheckedChange={(checked) => controller.updateSpec({ extract_mode_3d: checked })}
          />
        </label>
      </div>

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

  const defaultScriptScope: "single" | "batch" =
    activeSource?.kind === "folder-batch" ? "batch" : "single";
  const [scriptScopeOverride, setScriptScopeOverride] = useState<{
    sourceKind: string | undefined;
    scope: "single" | "batch";
  } | null>(null);
  const scriptScope: "single" | "batch" =
    scriptScopeOverride && scriptScopeOverride.sourceKind === activeSource?.kind
      ? scriptScopeOverride.scope
      : defaultScriptScope;
  const setScriptScope = (scope: "single" | "batch") =>
    setScriptScopeOverride({ sourceKind: activeSource?.kind, scope });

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
