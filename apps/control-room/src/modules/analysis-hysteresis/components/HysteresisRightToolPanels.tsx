"use client";

import { useCallback, useContext, useMemo, useState, useSyncExternalStore } from "react";
import {
  Check,
  Code2,
  Copy,
  Download,
  Eye,
  EyeOff,
  GitCompare,
  Layers,
  Magnet,
  ShieldCheck,
  Trash2,
} from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import { HysteresisSupervisorInspector } from "@/modules/inspector/panels/stages/hysteresis/HysteresisSupervisorInspector";

import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
  type ActiveResultFieldPlane,
  type ActiveResultFieldRef,
  type AnalyzeModulePanelProps,
  type AnalyzeRightToolPanelDescriptor,
  type AnalyzeSplitMode,
} from "@/kernel/analysis";
import type { ModeScalarRepresentation } from "@/shared/domain/analysis/modeDiagnostics";
import { HYSTERESIS_Y_AXIS_OPTIONS, type YAxisKey } from "@/shared/domain/study/HysteresisChart";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";

import {
  buildCompareMetricsDeltas,
  computeExtendedHysteresisPhysics,
  exportHysteresisPointsCsv,
  formatFieldWithUnit,
  formatMomentValue,
  generateHysteresisPythonScript,
  resolveHysteresisTargetFromSource,
  resolvePreferredStageIdForSource,
  selectHysteresisPointIntoContext,
  type HysteresisFieldUnit,
  type HysteresisMarkerVisibility,
  type HysteresisViewMode,
  type HysteresisViewStore,
} from "../hysteresisAnalysisModel";
import { useActiveHysteresisViewStore } from "./useActiveHysteresisViewStore";

const MARKER_TOGGLES: readonly {
  readonly key: keyof HysteresisMarkerVisibility;
  readonly label: string;
}[] = [
  { key: "coercivity", label: "Coercivity (Hc±)" },
  { key: "remanence", label: "Remanence (Mr±)" },
  { key: "saturation", label: "Saturation (Hsat)" },
  { key: "switching", label: "Switching candidates" },
  { key: "reversals", label: "Reversal fields" },
  { key: "adaptive", label: "Adaptive refinement" },
  { key: "supervisor", label: "Supervisor events" },
];

function useHysteresisViewSettings(viewStore: HysteresisViewStore) {
  return useSyncExternalStore(
    useCallback((cb) => viewStore.subscribe(cb), [viewStore]),
    useCallback(() => viewStore.get(), [viewStore]),
    useCallback(() => viewStore.get(), [viewStore]),
  );
}

function useHysteresisStageData(viewStore: HysteresisViewStore) {
  return useSyncExternalStore(
    useCallback((cb) => viewStore.subscribe(cb), [viewStore]),
    useCallback(() => viewStore.getStageData(), [viewStore]),
    useCallback(() => viewStore.getStageData(), [viewStore]),
  );
}

function useHysteresisOverlays(viewStore: HysteresisViewStore) {
  return useSyncExternalStore(
    useCallback((cb) => viewStore.subscribe(cb), [viewStore]),
    useCallback(() => viewStore.getOverlays(), [viewStore]),
    useCallback(() => viewStore.getOverlays(), [viewStore]),
  );
}

function LoopAndBranchesToolPanel(_props: AnalyzeModulePanelProps) {
  const viewStore = useActiveHysteresisViewStore();
  const settings = useHysteresisViewSettings(viewStore);
  const stageData = useHysteresisStageData(viewStore);

  return (
    <section
      aria-label="Loop and branches controls"
      className="grid min-w-0 content-start gap-3 overflow-y-auto overscroll-contain p-3 [scrollbar-gutter:stable]"
    >
      <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
        Loop &amp; Branches
      </h3>

      <div className="grid min-w-0 gap-2 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5">
        <label className="grid gap-1 text-fm-xs">
          <span className="text-[var(--fm-text-muted)]">Branch Display</span>
          <Select
            value={settings.viewMode}
            onValueChange={(value) =>
              viewStore.patch({ viewMode: value as HysteresisViewMode })
            }
          >
            <SelectTrigger aria-label="Branch display mode" density="compact">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="full">Full Loop</SelectItem>
              <SelectItem value="virgin">Virgin Curve</SelectItem>
              <SelectItem value="forward">Forward Branch</SelectItem>
              <SelectItem value="return">Return Branch</SelectItem>
              <SelectItem value="minor">Minor Loops</SelectItem>
              <SelectItem value="oop-ip-overlay">OOP / IP Overlay</SelectItem>
              <SelectItem value="rgb-overlay">RGB Components</SelectItem>
            </SelectContent>
          </Select>
        </label>

        <label className="grid gap-1 text-fm-xs">
          <span className="text-[var(--fm-text-muted)]">Y-Axis Magnetization</span>
          <Select
            value={settings.yAxisKey}
            onValueChange={(value) =>
              viewStore.patch({ yAxisKey: value as YAxisKey })
            }
          >
            <SelectTrigger aria-label="Y-axis magnetization" density="compact">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {HYSTERESIS_Y_AXIS_OPTIONS.map((option) => (
                <SelectItem key={option.key} value={option.key}>
                  {option.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </label>

        <div className="grid gap-1 text-fm-xs">
          <span className="text-[var(--fm-text-muted)]">Field Units</span>
          <SegmentedControl<HysteresisFieldUnit>
            aria-label="Hysteresis field unit"
            columns={2}
            options={[
              { value: "mT", label: "mT (μ₀H)" },
              { value: "kA/m", label: "kA/m (H)" },
            ]}
            value={settings.fieldUnit}
            onValueChange={(unit) => viewStore.patch({ fieldUnit: unit })}
          />
        </div>
      </div>

      <div className="grid min-w-0 gap-2 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5">
        <span className="text-fm-xs font-medium text-[var(--fm-text-secondary)]">
          Metric Markers
        </span>
        {MARKER_TOGGLES.map((item) => (
          <div
            key={item.key}
            className="flex items-center justify-between gap-2 text-fm-xs"
          >
            <span className="text-[var(--fm-text-secondary)]">{item.label}</span>
            <Switch
              aria-label={item.label}
              checked={settings.markerVisibility[item.key]}
              onCheckedChange={() => viewStore.toggleMarker(item.key)}
            />
          </div>
        ))}
      </div>

      {stageData && stageData.minorLoops.length > 0 ? (
        <div className="grid min-w-0 gap-1.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5">
          <div className="flex items-center justify-between gap-2">
            <span className="text-fm-xs font-medium text-[var(--fm-text-secondary)]">
              Minor Loops
            </span>
            <Badge variant="secondary">{stageData.minorLoops.length}</Badge>
          </div>
          {stageData.minorLoops.map((loop) => (
            <div
              key={loop.loop_id}
              className="grid gap-0.5 border-t border-[var(--fm-border-subtle)] pt-1.5 text-[11px] tabular-nums"
            >
              <span className="font-medium text-[var(--fm-text-primary)]">{loop.loop_id}</span>
              <span className="text-[var(--fm-text-muted)]">
                Reversal: {formatFieldWithUnit(loop.reversal_field_mT, settings.fieldUnit, 1)} →{" "}
                {formatFieldWithUnit(loop.return_field_mT, settings.fieldUnit, 1)}
              </span>
              {loop.recoil_susceptibility != null ? (
                <span className="text-[var(--fm-text-muted)]">
                  Recoil χ: {formatMomentValue(loop.recoil_susceptibility, 4)}
                </span>
              ) : null}
            </div>
          ))}
        </div>
      ) : null}
    </section>
  );
}

function FieldStateToolPanel(_props: AnalyzeModulePanelProps) {
  const analysisContext = useAnalysisContextStore();
  const viewStore = useActiveHysteresisViewStore();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const splitMode = useAnalysisContextSelector((s) => s.splitMode);
  const activeResultFieldRef = useAnalysisContextSelector((s) => s.activeResultFieldRef);
  const settings = useHysteresisViewSettings(viewStore);
  const stageData = useHysteresisStageData(viewStore);

  const syncFieldSettings = useCallback(
    (patch: Partial<typeof settings>) => {
      viewStore.patch(patch);
      const nextSettings = viewStore.get();
      analysisContext.patchSpatialVisualization({
        ...(patch.fieldPlane !== undefined ? { plane: patch.fieldPlane } : {}),
        ...(patch.sliceFraction !== undefined ? { sliceFraction: patch.sliceFraction } : {}),
        ...(patch.showArrows !== undefined ? { showArrows: patch.showArrows } : {}),
        ...(patch.showNodes !== undefined ? { showContours: patch.showNodes } : {}),
        ...(patch.fieldComponent === "x" ||
        patch.fieldComponent === "y" ||
        patch.fieldComponent === "z"
          ? { component: patch.fieldComponent }
          : {}),
      });
      if (!activeSource || !stageData) return;
      const selectedPoint =
        stageData.points.find((p) => p.point_id === nextSettings.activePointId) ??
        stageData.points[0] ??
        null;
      if (!selectedPoint) return;
      selectHysteresisPointIntoContext({
        point: selectedPoint,
        source: activeSource,
        stageId: stageData.stageId,
        settings: nextSettings,
        revision: stageData.revision,
        store: analysisContext,
        viewStore,
      });
    },
    [activeSource, analysisContext, stageData, viewStore],
  );

  return (
    <section
      aria-label="Field state 2D and 3D controls"
      className="grid min-w-0 content-start gap-3 overflow-y-auto overscroll-contain p-3 [scrollbar-gutter:stable]"
    >
      <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
        Field State 2D / 3D
      </h3>

      <div className="grid min-w-0 gap-1.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5 text-fm-xs">
        <span className="text-[var(--fm-text-muted)]">Active Spatial Snapshot</span>
        <span className="truncate font-mono text-[11px] font-medium text-[var(--fm-text-primary)]">
          {activeResultFieldRef?.label ?? "Click any field point H_i on the loop"}
        </span>
        <SegmentedControl<AnalyzeSplitMode>
          aria-label="Analyze spatial split mode"
          columns={3}
          options={[
            { value: "solo", label: "Solo" },
            { value: "split-2d", label: "+ 2D" },
            { value: "split-3d", label: "+ 3D" },
          ]}
          value={splitMode === "compare-ab" ? "split-2d" : splitMode}
          onValueChange={(next) => {
            analysisContext.setViewSurface("charts");
            analysisContext.setSplitMode(next);
          }}
        />
      </div>

      <div className="grid min-w-0 gap-2.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5 text-fm-xs">
        <label className="grid gap-1">
          <span className="text-[var(--fm-text-muted)]">Representation</span>
          <Select
            value={settings.fieldRepresentation}
            onValueChange={(value) =>
              syncFieldSettings({ fieldRepresentation: value as ModeScalarRepresentation })
            }
          >
            <SelectTrigger aria-label="Spatial representation" density="compact">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="phasor">Magnetization (m)</SelectItem>
              <SelectItem value="amplitude">Magnitude |m|</SelectItem>
              <SelectItem value="phase">In-plane Angle φ</SelectItem>
              <SelectItem value="chirality">Chirality s₃</SelectItem>
            </SelectContent>
          </Select>
        </label>

        <label className="grid gap-1">
          <span className="text-[var(--fm-text-muted)]">Component</span>
          <Select
            value={settings.fieldComponent}
            onValueChange={(value) =>
              syncFieldSettings({
                fieldComponent: value as NonNullable<ActiveResultFieldRef["component"]>,
              })
            }
          >
            <SelectTrigger aria-label="Spatial component" density="compact">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="x">m_x</SelectItem>
              <SelectItem value="y">m_y</SelectItem>
              <SelectItem value="z">m_z</SelectItem>
              <SelectItem value="dominant">Dominant</SelectItem>
            </SelectContent>
          </Select>
        </label>

        <div className="grid gap-1">
          <span className="text-[var(--fm-text-muted)]">Slice Plane</span>
          <SegmentedControl<ActiveResultFieldPlane>
            aria-label="Slice plane"
            columns={3}
            options={[
              { value: "xy", label: "XY" },
              { value: "xz", label: "XZ" },
              { value: "yz", label: "YZ" },
            ]}
            value={settings.fieldPlane}
            onValueChange={(plane) => syncFieldSettings({ fieldPlane: plane })}
          />
        </div>

        <div className="grid gap-1">
          <div className="flex items-center justify-between text-[11px] tabular-nums">
            <span className="text-[var(--fm-text-muted)]">Slice Position</span>
            <span className="font-mono text-[var(--fm-text-primary)]">
              {Math.round(settings.sliceFraction * 100)}%
            </span>
          </div>
          <Slider
            aria-label="Slice fraction"
            max={100}
            min={0}
            step={5}
            value={[Math.round(settings.sliceFraction * 100)]}
            onValueChange={(vals) =>
              syncFieldSettings({ sliceFraction: (vals[0] ?? 50) / 100 })
            }
          />
        </div>

        <div className="flex items-center justify-between gap-2">
          <span className="text-[var(--fm-text-secondary)]">Vector Arrows</span>
          <Switch
            aria-label="Show vector arrows"
            checked={settings.showArrows}
            onCheckedChange={(checked) => syncFieldSettings({ showArrows: checked })}
          />
        </div>

        <div className="flex items-center justify-between gap-2">
          <span className="text-[var(--fm-text-secondary)]">Domain Wall Nodes</span>
          <Switch
            aria-label="Show domain wall nodes"
            checked={settings.showNodes}
            onCheckedChange={(checked) => syncFieldSettings({ showNodes: checked })}
          />
        </div>
      </div>
    </section>
  );
}

function CompareRunsToolPanel(_props: AnalyzeModulePanelProps) {
  const analysisContext = useAnalysisContextStore();
  const viewStore = useActiveHysteresisViewStore();
  const pinnedCompareSources = useAnalysisContextSelector((s) => s.pinnedCompareSources);
  const settings = useHysteresisViewSettings(viewStore);
  const stageData = useHysteresisStageData(viewStore);
  const overlays = useHysteresisOverlays(viewStore);

  const rows = useMemo(
    () =>
      buildCompareMetricsDeltas(
        stageData?.metrics ?? null,
        stageData?.points ?? [],
        overlays,
        settings.hiddenCompareIds,
        settings.fieldUnit,
      ),
    [overlays, settings.fieldUnit, settings.hiddenCompareIds, stageData?.metrics, stageData?.points],
  );

  return (
    <section
      aria-label="Compare hysteresis runs"
      className="grid min-w-0 content-start gap-3 overflow-y-auto overscroll-contain p-3 [scrollbar-gutter:stable]"
    >
      <header className="flex items-center justify-between gap-2">
        <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
          Compare Runs
        </h3>
        <Badge variant="secondary">{pinnedCompareSources.length} pinned</Badge>
      </header>

      {rows.length === 0 ? (
        <p className="m-0 text-fm-xs text-[var(--fm-text-muted)]">
          Pin saved runs via [+ Compare] in Runs &amp; Sweeps to overlay hysteresis loops and inspect ΔHc and ΔMr.
        </p>
      ) : (
        <ul className="m-0 grid min-w-0 list-none gap-2 p-0">
          {rows.map((row) => (
            <li
              key={row.sourceId}
              className="grid min-w-0 gap-1.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5 text-fm-xs"
            >
              <div className="flex min-w-0 items-center justify-between gap-1.5">
                <span className="min-w-0 truncate font-medium text-[var(--fm-text-primary)]">
                  {row.label}
                </span>
                <div className="flex shrink-0 items-center gap-1">
                  <Button
                    aria-label={row.visible ? `Hide ${row.label}` : `Show ${row.label}`}
                    aria-pressed={row.visible}
                    size="sm"
                    variant="ghost"
                    onClick={() => viewStore.toggleCompareVisibility(row.sourceId)}
                  >
                    {row.visible ? (
                      <Eye aria-hidden="true" className="h-3.5 w-3.5" />
                    ) : (
                      <EyeOff aria-hidden="true" className="h-3.5 w-3.5" />
                    )}
                  </Button>
                  <Button
                    aria-label={`Unpin ${row.label}`}
                    size="sm"
                    variant="ghost"
                    onClick={() => analysisContext.unpinCompareSource(row.sourceId)}
                  >
                    <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                  </Button>
                </div>
              </div>

              {row.error ? (
                <span className="text-[11px] text-[var(--fm-warning-text)]">
                  Hysteresis unavailable: {row.error}
                </span>
              ) : (
                <dl className="m-0 grid grid-cols-2 gap-1 font-mono text-[11px] tabular-nums">
                  <div>
                    <dt className="text-[var(--fm-text-muted)]">Hc+</dt>
                    <dd className="m-0 text-[var(--fm-text-primary)]">{row.hcPlusDisplay}</dd>
                  </div>
                  <div>
                    <dt className="text-[var(--fm-text-muted)]">ΔHc+</dt>
                    <dd className="m-0 text-[var(--fm-text-secondary)]">{row.hcDeltaDisplay}</dd>
                  </div>
                  <div>
                    <dt className="text-[var(--fm-text-muted)]">Mr+</dt>
                    <dd className="m-0 text-[var(--fm-text-primary)]">{row.mrPlusDisplay}</dd>
                  </div>
                  <div>
                    <dt className="text-[var(--fm-text-muted)]">ΔMr+</dt>
                    <dd className="m-0 text-[var(--fm-text-secondary)]">{row.mrDeltaDisplay}</dd>
                  </div>
                </dl>
              )}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

function ExportAndPythonToolPanel(_props: AnalyzeModulePanelProps) {
  const viewStore = useActiveHysteresisViewStore();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const focus = useAnalysisContextSelector((s) => s.focus);
  const settings = useHysteresisViewSettings(viewStore);
  const stageData = useHysteresisStageData(viewStore);
  const [copied, setCopied] = useState<"csv" | "json" | "python" | null>(null);

  const preferredStageId = useMemo(
    () => resolvePreferredStageIdForSource(settings, activeSource),
    [activeSource, settings],
  );

  const target = useMemo(
    () => resolveHysteresisTargetFromSource(activeSource, focus, preferredStageId),
    [activeSource, focus, preferredStageId],
  );

  const pythonScript = useMemo(
    () => generateHysteresisPythonScript(target, settings.fieldUnit, settings.viewMode),
    [settings.fieldUnit, settings.viewMode, target],
  );

  const copyText = useCallback(async (text: string, kind: "csv" | "json" | "python") => {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
    }
    setCopied(kind);
    setTimeout(() => setCopied((cur) => (cur === kind ? null : cur)), 1800);
  }, []);

  const downloadCsv = useCallback(() => {
    if (!stageData || typeof document === "undefined" || typeof URL === "undefined") return;
    const csv = exportHysteresisPointsCsv(stageData.points, settings.fieldUnit, {
      runId: stageData.runId,
      stageId: stageData.stageId,
      revision: stageData.revision,
      yAxisKey: settings.yAxisKey,
      metrics: stageData.metrics,
    });
    const blob = new Blob([csv], { type: "text/csv" });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = `${stageData.runId}-${stageData.stageId}-hysteresis.csv`;
    anchor.click();
    URL.revokeObjectURL(url);
  }, [settings.fieldUnit, settings.yAxisKey, stageData]);

  return (
    <section
      aria-label="Export hysteresis data and Python script"
      className="grid min-w-0 content-start gap-3 overflow-y-auto overscroll-contain p-3 [scrollbar-gutter:stable]"
    >
      <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
        Export &amp; Python
      </h3>

      <div
        className="grid gap-1.5"
        style={{ gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 104px), 1fr))" }}
      >
        <Button
          disabled={!stageData || stageData.points.length === 0}
          size="sm"
          variant="secondary"
          onClick={() => {
            if (!stageData) return;
            void copyText(
              exportHysteresisPointsCsv(stageData.points, settings.fieldUnit, {
                runId: stageData.runId,
                stageId: stageData.stageId,
                revision: stageData.revision,
                yAxisKey: settings.yAxisKey,
                metrics: stageData.metrics,
              }),
              "csv",
            );
          }}
        >
          {copied === "csv" ? (
            <Check aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
          ) : (
            <Copy aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
          )}
          Copy CSV
        </Button>
        <Button
          disabled={!stageData || stageData.points.length === 0}
          size="sm"
          variant="secondary"
          onClick={downloadCsv}
        >
          <Download aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
          Download CSV
        </Button>
      </div>

      <Button
        disabled={!stageData}
        size="sm"
        variant="secondary"
        onClick={() => {
          if (!stageData) return;
          const extended = computeExtendedHysteresisPhysics(
            stageData.metrics,
            stageData.points,
          );
          const payload = {
            provenance: {
              run_id: stageData.runId,
              stage_id: stageData.stageId,
              revision: stageData.revision,
              field_unit: settings.fieldUnit,
              y_axis_key: settings.yAxisKey,
              magnetization_normalization: "unit_normalized_m_over_Ms",
            },
            server_metrics: stageData.metrics,
            extended_physics: extended,
          };
          void copyText(JSON.stringify(payload, null, 2), "json");
        }}
      >
        {copied === "json" ? (
          <Check aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
        ) : (
          <Copy aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
        )}
        Copy Metrics JSON
      </Button>

      <div className="grid min-w-0 gap-1.5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-fm-xs font-medium text-[var(--fm-text-secondary)]">
            Python Script
          </span>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => void copyText(pythonScript, "python")}
          >
            {copied === "python" ? (
              <Check aria-hidden="true" className="mr-1 h-3 w-3" />
            ) : (
              <Copy aria-hidden="true" className="mr-1 h-3 w-3" />
            )}
            Copy Python
          </Button>
        </div>
        <pre className="m-0 max-h-48 overflow-auto rounded border border-[var(--fm-border-default)] bg-[var(--fm-field-bg)] p-2 font-mono text-[11px] text-[var(--fm-text-secondary)]">
          {pythonScript}
        </pre>
      </div>
    </section>
  );
}

function SupervisorToolPanel(_props: AnalyzeModulePanelProps) {
  const kernel = useContext(KernelContext);
  const analysisContext = useAnalysisContextStore();
  const viewStore = useActiveHysteresisViewStore();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const settings = useHysteresisViewSettings(viewStore);
  const stageData = useHysteresisStageData(viewStore);

  const handleSelectFieldMt = useCallback(
    (fieldMt: number) => {
      if (!stageData || !activeSource || stageData.points.length === 0) return;
      let nearest = stageData.points[0]!;
      let bestDist = Math.abs(nearest.field_value_mT - fieldMt);
      for (const pt of stageData.points) {
        const dist = Math.abs(pt.field_value_mT - fieldMt);
        if (dist < bestDist) {
          bestDist = dist;
          nearest = pt;
        }
      }
      selectHysteresisPointIntoContext({
        point: nearest,
        source: activeSource,
        stageId: stageData.stageId,
        settings,
        revision: stageData.revision,
        store: analysisContext,
        viewStore,
      });
    },
    [activeSource, analysisContext, settings, stageData, viewStore],
  );

  return (
    <section
      aria-label="Hysteresis supervisor log"
      className="grid min-w-0 content-start gap-3 overflow-y-auto overscroll-contain p-3 [scrollbar-gutter:stable]"
    >
      <HysteresisSupervisorInspector
        analysisContext={analysisContext}
        kernel={kernel}
        stageId={stageData?.stageId ?? "hysteresis"}
        supervisorLog={stageData?.supervisorLog ?? null}
        useLiveResource={false}
        onSelectFieldMt={handleSelectFieldMt}
      />
    </section>
  );
}

export const HYSTERESIS_RIGHT_TOOL_PANELS: readonly AnalyzeRightToolPanelDescriptor[] = [
  {
    id: "loop-branches",
    label: "Loop & Branches",
    icon: Magnet,
    Component: LoopAndBranchesToolPanel,
  },
  {
    id: "supervisor",
    label: "Supervisor",
    icon: ShieldCheck,
    Component: SupervisorToolPanel,
  },
  {
    id: "field-state",
    label: "Field State 2D/3D",
    icon: Layers,
    Component: FieldStateToolPanel,
  },
  {
    id: "compare-runs",
    label: "Compare Runs",
    icon: GitCompare,
    Component: CompareRunsToolPanel,
  },
  {
    id: "export-python",
    label: "Export & Python",
    icon: Code2,
    Component: ExportAndPythonToolPanel,
  },
];
