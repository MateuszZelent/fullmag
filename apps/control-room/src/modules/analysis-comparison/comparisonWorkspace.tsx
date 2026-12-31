"use client";

import type { EChartsOption } from "echarts";
import {
  AlertTriangle,
  Code2,
  Eye,
  EyeOff,
  FileSpreadsheet,
  GitCompareArrows,
  Play,
  Plus,
  ShieldAlert,
  Trash2,
} from "lucide-react";
import { useCallback, useContext, useMemo, useState, useSyncExternalStore, type JSX } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  useAnalyzeWorkspaceSelector,
  useAnalyzeWorkspaceStore,
  useDerivedDatasetRegistry,
} from "@/kernel/analysis";
import type {
  AnalysisInputBinding,
  AnalysisInstance,
  AnalyticalModelInstance,
  AnalyticalReferenceBindingMode,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import {
  ScientificEChart,
  type ResolvedChartThemePalette,
} from "@/shared/charts/ScientificEChart";
import type { EvaluateResultDto } from "@/shared/domain/analysis/analyticalStudyModel";
import {
  buildComparisonEntriesFromWorkspaceInstance,
  computeExplicitComparisonDifference,
  createCopiedReferenceBinding,
  createLinkedReferenceBinding,
  createPinnedReferenceBinding,
  DEFAULT_COMPARISON_ALIGNMENT_RULE,
  evaluateComparisonCompatibility,
  generateComparisonPythonScript,
  importComparisonTableSeries,
  type ComparisonAlignmentRule,
  type ComparisonCurve1DPayload,
  type ComparisonDifferenceFailure,
  type ComparisonDifferenceResult,
  type ComparisonNormalizationKind,
  type ComparisonPhysicalAxis,
  type ComparisonScalarMarkerPayload,
  type ComparisonSeriesEntry,
} from "@/shared/domain/analysis/comparisonModel";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { Textarea } from "@/shared/ui/Textarea";
import { cn } from "@/shared/utils/className";

export interface ComparisonWorkspaceProps {
  /** Initial or controlled explicit comparison series inputs. */
  readonly entries?: readonly ComparisonSeriesEntry[];
  readonly onEntriesChange?: (next: readonly ComparisonSeriesEntry[]) => void;
  readonly onImportEntry?: (entry: ComparisonSeriesEntry) => void;
  readonly onToggleEntryVisibility?: (entryId: string, nextVisible: boolean) => void;
  readonly onRemoveEntry?: (entryId: string) => void;
  readonly availableProducerInstances?: readonly AnalysisInstance[];
  readonly availableAnalyticalModels?: readonly AnalyticalModelInstance[];
  readonly onAddProducerInput?: (producer: AnalysisInstance) => void;
  readonly onAttachAnalyticalModel?: (
    model: AnalyticalModelInstance,
    bindingMode: AnalyticalReferenceBindingMode,
  ) => void;
  readonly title?: string;
  readonly className?: string;
}

const AXIS_LABELS: Readonly<Record<ComparisonPhysicalAxis, { readonly label: string; readonly defaultSiUnit: string }>> = {
  frequency_hz: { label: "Frequency f", defaultSiUnit: "Hz" },
  magnetic_field_t: { label: "Magnetic field B", defaultSiUnit: "T" },
  wavevector_rad_per_m: { label: "Wavevector k", defaultSiUnit: "rad/m" },
  time_s: { label: "Time t", defaultSiUnit: "s" },
  position_m: { label: "Position x", defaultSiUnit: "m" },
  custom: { label: "Custom quantity", defaultSiUnit: "1" },
};

/**
 * Stage 1E/1F `Comparison` Center Workspace.
 *
 * - Requires >= 2 explicit inputs (analysis outputs, analytical models, simulation data,
 *   or schema-validated CSV/JSON imports with explicit quantity, SI unit, and normalization).
 * - Blocks incompatible axes (e.g. `f(k)` on FFT frequency axis), unit mismatches,
 *   unspecified normalization, synthetic fallbacks, evicted cache, and missing files.
 * - Renders `f0_scalar` strictly as a vertical frequency marker (NEVER fakes amplitude).
 * - Explicit numerical difference requires matching axes, units, normalization, and gap policy.
 */
export function ComparisonWorkspace({
  entries: controlledEntries,
  onEntriesChange,
  onImportEntry,
  onToggleEntryVisibility,
  onRemoveEntry,
  availableProducerInstances,
  availableAnalyticalModels,
  onAddProducerInput,
  onAttachAnalyticalModel,
  title = "Comparison",
  className,
}: ComparisonWorkspaceProps): JSX.Element {
  const [localEntries, setLocalEntries] = useState<readonly ComparisonSeriesEntry[]>(
    () => controlledEntries ?? [],
  );
  const [selectedProducerId, setSelectedProducerId] = useState<string>("");
  const [selectedModelId, setSelectedModelId] = useState<string>("");
  const entries = controlledEntries ?? localEntries;

  const commitEntries = (next: readonly ComparisonSeriesEntry[]): void => {
    setLocalEntries(next);
    onEntriesChange?.(next);
  };

  const [alignmentRule, setAlignmentRule] = useState<ComparisonAlignmentRule>(
    DEFAULT_COMPARISON_ALIGNMENT_RULE,
  );
  const [differenceOutcome, setDifferenceOutcome] = useState<
    ComparisonDifferenceResult | ComparisonDifferenceFailure | null
  >(null);
  const [copiedPython, setCopiedPython] = useState(false);

  // Schema-validated CSV/JSON import form state
  const [showImportForm, setShowImportForm] = useState(false);
  const [importLabel, setImportLabel] = useState("Reference CSV");
  const [importFormat, setImportFormat] = useState<"csv" | "json">("csv");
  const [importRawText, setImportRawText] = useState("");
  const [importXCol, setImportXCol] = useState("x");
  const [importYCol, setImportYCol] = useState("y");
  const [importXAxis, setImportXAxis] = useState<ComparisonPhysicalAxis>("magnetic_field_t");
  const [importYAxis, setImportYAxis] = useState<ComparisonPhysicalAxis>("frequency_hz");
  const [importXScale, setImportXScale] = useState<number>(1);
  const [importYScale, setImportYScale] = useState<number>(1);
  const [importNormalization, setImportNormalization] =
    useState<ComparisonNormalizationKind>("absolute_si");
  const [importErrors, setImportErrors] = useState<readonly string[]>([]);

  const compatibility = useMemo(
    () => evaluateComparisonCompatibility(entries),
    [entries],
  );

  const visibleCurves = useMemo(
    () =>
      compatibility.curveEntries.filter((e) => e.presentation.visible),
    [compatibility.curveEntries],
  );
  const visibleMarkers = useMemo(
    () =>
      compatibility.markerEntries.filter((e) => e.presentation.visible),
    [compatibility.markerEntries],
  );

  const overlayOptionBuilder = useMemo(() => {
    if (!compatibility.canPlotOverlay || visibleCurves.length === 0) return null;
    const refPayload = visibleCurves[0]!.payload as ComparisonCurve1DPayload;

    return (palette: ResolvedChartThemePalette): EChartsOption => {
      const markerLines = visibleMarkers.map((entry) => {
        const mp = entry.payload as ComparisonScalarMarkerPayload;
        const onXAxis = mp.axis === refPayload.xAxis && mp.unitSi === refPayload.xUnitSi;
        return {
          ...(onXAxis ? { xAxis: mp.valueSi } : { yAxis: mp.valueSi }),
          name: `${entry.label}: ${mp.unitSi === "Hz" ? `${(mp.valueSi * 1e-9).toFixed(3)} GHz` : `${mp.valueSi} ${mp.unitSi}`}`,
          lineStyle: { color: palette.warning, type: "dashed" as const, width: 1.6 },
        };
      });

      return {
        animation: false,
        grid: { left: 70, right: 24, top: 30, bottom: 38 },
        tooltip: {
          trigger: "axis",
          backgroundColor: palette.tooltipBackground,
          borderColor: palette.borderSubtle,
          textStyle: { color: palette.textPrimary, fontSize: 11 },
        },
        legend: {
          top: 2,
          textStyle: { color: palette.textSecondary, fontSize: 11 },
        },
        xAxis: {
          type: "value",
          name: `${refPayload.xLabel} [${refPayload.xUnitSi}]`,
          nameLocation: "middle",
          nameGap: 24,
          axisLine: { lineStyle: { color: palette.borderSubtle } },
          axisLabel: { color: palette.textMuted, fontSize: 10 },
        },
        yAxis: {
          type: "value",
          name: `${refPayload.yLabel} [${refPayload.yUnitSi}]`,
          axisLine: { lineStyle: { color: palette.borderSubtle } },
          axisLabel: { color: palette.textMuted, fontSize: 10 },
          splitLine: { lineStyle: { color: palette.borderSubtle, opacity: 0.4 } },
        },
        series: visibleCurves.map((entry, idx) => {
          const payload = entry.payload as ComparisonCurve1DPayload;
          return {
            name: entry.label,
            type: "line",
            showSymbol: payload.xSi.length <= 40,
            data: payload.xSi.map((x, i) => [x, payload.ySi[i] ?? 0]),
            lineStyle: {
              color: palette.series[idx % palette.series.length] ?? palette.accent,
              type: entry.presentation.lineStyle ?? "solid",
              width: 1.7,
            },
            ...(idx === 0 && markerLines.length > 0
              ? { markLine: { silent: true, symbol: "none", data: markerLines } }
              : {}),
          };
        }),
      };
    };
  }, [compatibility.canPlotOverlay, visibleCurves, visibleMarkers]);

  const handleComputeDifference = (): void => {
    if (compatibility.curveEntries.length < 2) return;
    const outcome = computeExplicitComparisonDifference(
      compatibility.curveEntries[0]!,
      compatibility.curveEntries[1]!,
      alignmentRule,
    );
    setDifferenceOutcome(outcome);
  };

  const handleImportSubmit = (): void => {
    const xMeta = AXIS_LABELS[importXAxis];
    const yMeta = AXIS_LABELS[importYAxis];
    const { entry, errors } = importComparisonTableSeries(
      importRawText,
      {
        label: importLabel.trim() || "Imported Reference",
        fileName: `${importLabel.trim() || "reference"}.${importFormat}`,
        format: importFormat,
        xColumn: importXCol.trim(),
        yColumn: importYCol.trim(),
        xAxis: importXAxis,
        yAxis: importYAxis,
        xLabel: xMeta.label,
        xUnitSi: xMeta.defaultSiUnit,
        xUnitToSiFactor: importXScale,
        yLabel: yMeta.label,
        yUnitSi: yMeta.defaultSiUnit,
        yUnitToSiFactor: importYScale,
        normalization: importNormalization,
      },
      `import:${Date.now()}`,
    );
    if (!entry || errors.length > 0) {
      setImportErrors(errors);
      return;
    }
    setImportErrors([]);
    if (onImportEntry) {
      onImportEntry(entry);
    } else {
      commitEntries([...entries, entry]);
    }
    setShowImportForm(false);
    setImportRawText("");
  };

  const handleCopyPython = async (): Promise<void> => {
    const script = generateComparisonPythonScript(entries, alignmentRule);
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(script);
      }
      setCopiedPython(true);
    } catch {
      setCopiedPython(false);
    }
  };

  return (
    <div
      className={cn(
        "flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto bg-fm-app p-fm-3",
        className,
      )}
      data-slot="comparison-workspace"
    >
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel px-fm-3 py-fm-2">
        <div className="flex flex-wrap items-center gap-fm-1.5">
          <GitCompareArrows size={15} className="text-fm-accent" aria-hidden="true" />
          <h2 className="text-sm font-medium text-fm-primary">{title}</h2>
          <Badge variant="secondary">{entries.length} input(s)</Badge>
          <Badge variant={compatibility.canPlotOverlay ? "success" : "danger"}>
            {compatibility.canPlotOverlay ? "Compatible" : "Blocked"}
          </Badge>
        </div>

        <div className="flex flex-wrap items-center gap-fm-1.5">
          <Button
            onClick={() => setShowImportForm((v) => !v)}
            size="sm"
            variant="secondary"
          >
            <FileSpreadsheet size={12} data-icon="inline-start" aria-hidden="true" />
            Import CSV / JSON
          </Button>
          <Button onClick={() => void handleCopyPython()} size="sm" variant="ghost">
            <Code2 size={12} data-icon="inline-start" aria-hidden="true" />
            {copiedPython ? "Copied Python" : "Copy Python"}
          </Button>
        </div>
      </div>

      {/* Compatibility Blockers (fail-closed, explicit reasons) */}
      {compatibility.blockers.length > 0 ? (
        <div
          className="flex flex-col gap-1.5 rounded-fm-card border border-fm-danger/40 bg-fm-danger/10 p-fm-2.5 text-xs text-fm-danger"
          data-slot="comparison-blockers"
          role="alert"
        >
          {compatibility.blockers.map((blocker, idx) => (
            <div className="flex items-start gap-2" key={`${blocker.code}:${idx}`}>
              <ShieldAlert size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
              <div>
                <span className="font-fm-mono text-[10px] uppercase">[{blocker.code}]</span>{" "}
                <span>{blocker.message}</span>
              </div>
            </div>
          ))}
        </div>
      ) : null}

      {/* Non-blocking warnings (e.g. Approximation / Outside validity range) */}
      {compatibility.warnings.length > 0 ? (
        <div className="flex flex-col gap-1 rounded-fm-input border border-fm-warning/40 bg-fm-warning/10 p-fm-2 text-xs text-fm-warning">
          {compatibility.warnings.map((w, idx) => (
            <div className="flex items-start gap-1.5" key={idx}>
              <AlertTriangle size={13} className="mt-0.5 shrink-0" aria-hidden="true" />
              <span>{w}</span>
            </div>
          ))}
        </div>
      ) : null}

      {/* Explicit Schema-Validated CSV / JSON Import Form */}
      {showImportForm ? (
        <section
          aria-label="Import CSV or JSON reference"
          className="flex flex-col gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-3"
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-xs font-medium text-fm-primary">
              Schema-Validated Reference Import (Explicit Quantity &amp; SI Units)
            </span>
            <SegmentedControl<"csv" | "json">
              aria-label="Import file format"
              className="w-36"
              columns={2}
              onValueChange={setImportFormat}
              options={[
                { value: "csv", label: "CSV" },
                { value: "json", label: "JSON" },
              ]}
              value={importFormat}
            />
          </div>
          <div className="grid gap-fm-2 sm:grid-cols-3">
            <Input
              aria-label="Reference label"
              onChange={(e) => setImportLabel(e.target.value)}
              placeholder="Reference label"
              value={importLabel}
            />
            <Input
              aria-label="Import X column name"
              onChange={(e) => setImportXCol(e.target.value)}
              placeholder="X column"
              value={importXCol}
            />
            <Input
              aria-label="Import Y column name"
              onChange={(e) => setImportYCol(e.target.value)}
              placeholder="Y column"
              value={importYCol}
            />
          </div>
          <div className="grid gap-fm-2 sm:grid-cols-5">
            <Select
              onValueChange={(v) => setImportXAxis(v as ComparisonPhysicalAxis)}
              value={importXAxis}
            >
              <SelectTrigger aria-label="X physical quantity" density="compact">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {Object.entries(AXIS_LABELS).map(([k, meta]) => (
                  <SelectItem key={k} value={k}>
                    X: {meta.label} [{meta.defaultSiUnit}]
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <NumericDraftInput
              aria-label="X unit to SI scale factor"
              onCommit={(v) => {
                if (v !== null && v > 0) setImportXScale(v);
              }}
              value={importXScale}
            />
            <Select
              onValueChange={(v) => setImportYAxis(v as ComparisonPhysicalAxis)}
              value={importYAxis}
            >
              <SelectTrigger aria-label="Y physical quantity" density="compact">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {Object.entries(AXIS_LABELS).map(([k, meta]) => (
                  <SelectItem key={k} value={k}>
                    Y: {meta.label} [{meta.defaultSiUnit}]
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <NumericDraftInput
              aria-label="Y unit to SI scale factor"
              onCommit={(v) => {
                if (v !== null && v > 0) setImportYScale(v);
              }}
              value={importYScale}
            />
            <Select
              onValueChange={(v) =>
                setImportNormalization(v as ComparisonNormalizationKind)
              }
              value={importNormalization}
            >
              <SelectTrigger aria-label="Import normalization" density="compact">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="absolute_si">Absolute SI</SelectItem>
                <SelectItem value="psd_one_sided">One-sided PSD</SelectItem>
                <SelectItem value="peak_normalized_unit">Peak normalized (1.0)</SelectItem>
                <SelectItem value="l2_normalized">L2 normalized</SelectItem>
                <SelectItem value="unspecified">Unspecified (blocks compare)</SelectItem>
              </SelectContent>
            </Select>
          </div>
          <Textarea
            aria-label="Reference CSV or JSON content"
            onChange={(e) => setImportRawText(e.target.value)}
            placeholder="Paste CSV or JSON rows…"
            rows={4}
            value={importRawText}
          />
          {importErrors.length > 0 ? (
            <div className="text-xs text-fm-danger">{importErrors.join(" ")}</div>
          ) : null}
          <div className="flex justify-end gap-fm-1.5">
            <Button onClick={() => setShowImportForm(false)} size="sm" variant="ghost">
              Cancel
            </Button>
            <Button onClick={handleImportSubmit} size="sm" variant="primary">
              <Plus size={12} data-icon="inline-start" aria-hidden="true" />
              Add Imported Series
            </Button>
          </div>
        </section>
      ) : null}

      {/* Workspace input pickers when bound to AnalyzeWorkspaceStore */}
      {(availableProducerInstances?.length || availableAnalyticalModels?.length) ? (
        <section
          aria-label="Add workspace inputs to comparison"
          className="flex flex-wrap items-center gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel px-fm-3 py-fm-2 text-xs"
        >
          {availableProducerInstances && availableProducerInstances.length > 0 && onAddProducerInput ? (
            <div className="flex items-center gap-fm-1.5">
              <Select onValueChange={setSelectedProducerId} value={selectedProducerId}>
                <SelectTrigger aria-label="Select analysis output to compare" className="w-52" density="compact">
                  <SelectValue placeholder="Add analysis output…" />
                </SelectTrigger>
                <SelectContent>
                  {availableProducerInstances.map((inst) => (
                    <SelectItem key={inst.instanceId} value={inst.instanceId}>
                      {inst.label} ({inst.status})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <Button
                disabled={!selectedProducerId}
                onClick={() => {
                  const found = availableProducerInstances.find(
                    (i) => i.instanceId === selectedProducerId,
                  );
                  if (found) {
                    onAddProducerInput(found);
                    setSelectedProducerId("");
                  }
                }}
                size="sm"
                variant="secondary"
              >
                <Plus size={12} data-icon="inline-start" aria-hidden="true" />
                Add output
              </Button>
            </div>
          ) : null}

          {availableAnalyticalModels && availableAnalyticalModels.length > 0 && onAttachAnalyticalModel ? (
            <div className="flex flex-wrap items-center gap-fm-1.5">
              <Select onValueChange={setSelectedModelId} value={selectedModelId}>
                <SelectTrigger aria-label="Select analytical model to compare" className="w-52" density="compact">
                  <SelectValue placeholder="Add analytical model…" />
                </SelectTrigger>
                <SelectContent>
                  {availableAnalyticalModels.map((model) => (
                    <SelectItem key={model.modelInstanceId} value={model.modelInstanceId}>
                      {model.label} ({model.status})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <Button
                disabled={!selectedModelId}
                onClick={() => {
                  const found = availableAnalyticalModels.find(
                    (m) => m.modelInstanceId === selectedModelId,
                  );
                  if (found) onAttachAnalyticalModel(found, "link");
                }}
                size="sm"
                variant="secondary"
              >
                Link
              </Button>
              <Button
                disabled={!selectedModelId}
                onClick={() => {
                  const found = availableAnalyticalModels.find(
                    (m) => m.modelInstanceId === selectedModelId,
                  );
                  if (found) onAttachAnalyticalModel(found, "copy");
                }}
                size="sm"
                variant="ghost"
              >
                Copy
              </Button>
              <Button
                disabled={!selectedModelId}
                onClick={() => {
                  const found = availableAnalyticalModels.find(
                    (m) => m.modelInstanceId === selectedModelId,
                  );
                  if (found) onAttachAnalyticalModel(found, "pin");
                }}
                size="sm"
                variant="ghost"
              >
                Pin
              </Button>
            </div>
          ) : null}
        </section>
      ) : null}

      {/* Series List with Provenance, Binding Mode (`Link`/`Copy`/`Pin`), and Availability */}
      <section
        aria-label="Comparison series"
        className="flex flex-col gap-fm-1.5 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-2.5"
      >
        <span className="text-xs font-medium text-fm-primary">
          Explicit Inputs ({entries.length})
        </span>
        {entries.length === 0 ? (
          <p className="text-xs text-fm-muted">
            Add at least 2 explicit inputs (analysis outputs, analytical models, simulation
            results, or schema-validated CSV/JSON imports).
          </p>
        ) : (
          <div className="flex flex-col gap-1.5">
            {entries.map((entry) => (
              <div
                className="flex flex-wrap items-center justify-between gap-2 rounded-fm-input border border-fm-border-subtle bg-fm-field px-fm-2 py-fm-1.5 text-xs"
                data-entry-id={entry.entryId}
                key={entry.entryId}
              >
                <div className="flex min-w-0 flex-col gap-0.5">
                  <div className="flex flex-wrap items-center gap-1">
                    <span className="font-medium text-fm-primary">{entry.label}</span>
                    <Badge variant="secondary">{entry.sourceKind}</Badge>
                    {entry.bindingMode ? (
                      <Badge variant="accent">
                        {entry.bindingMode === "link"
                          ? "Link"
                          : entry.bindingMode === "copy"
                            ? "Copy"
                            : "Pin"}
                      </Badge>
                    ) : null}
                    {entry.payload?.kind === "scalar_marker" ? (
                      <Badge variant="secondary">Frequency marker (no amplitude)</Badge>
                    ) : null}
                    {entry.isSynthetic || entry.syntheticFallback ? (
                      <Badge variant="danger">Synthetic preview (blocked)</Badge>
                    ) : null}
                    {entry.status === "stale" ? (
                      <Badge variant="warning">Stale</Badge>
                    ) : entry.availability.state !== "ready" ? (
                      <Badge variant="danger">Missing data</Badge>
                    ) : (
                      <Badge variant="success">Ready</Badge>
                    )}
                  </div>
                  <span className="text-[11px] text-fm-secondary">
                    {entry.provenanceLabel}
                  </span>
                  {entry.staleReason ? (
                    <span className="text-[10px] text-fm-warning">{entry.staleReason}</span>
                  ) : null}
                </div>
                <div className="flex items-center gap-1">
                  <Button
                    aria-label={
                      entry.presentation.visible
                        ? `Hide ${entry.label}`
                        : `Show ${entry.label}`
                    }
                    onClick={() => {
                      const nextVisible = !entry.presentation.visible;
                      if (onToggleEntryVisibility) {
                        onToggleEntryVisibility(entry.entryId, nextVisible);
                      } else {
                        commitEntries(
                          entries.map((item) =>
                            item.entryId === entry.entryId
                              ? {
                                  ...item,
                                  presentation: {
                                    ...item.presentation,
                                    visible: nextVisible,
                                  },
                                }
                              : item,
                          ),
                        );
                      }
                    }}
                    size="icon"
                    variant="ghost"
                  >
                    {entry.presentation.visible ? (
                      <Eye size={13} aria-hidden="true" />
                    ) : (
                      <EyeOff size={13} aria-hidden="true" />
                    )}
                  </Button>
                  <Button
                    aria-label={`Remove ${entry.label}`}
                    onClick={() => {
                      if (onRemoveEntry) {
                        onRemoveEntry(entry.entryId);
                      } else {
                        commitEntries(entries.filter((item) => item.entryId !== entry.entryId));
                      }
                    }}
                    size="icon"
                    variant="ghost"
                  >
                    <Trash2 size={13} aria-hidden="true" />
                  </Button>
                </div>
              </div>
            ))}
          </div>
        )}
      </section>

      {/* Comparison Plot */}
      {compatibility.canPlotOverlay && overlayOptionBuilder ? (
        <div
          className="h-[340px] w-full rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-2"
          data-slot="comparison-chart"
        >
          <ScientificEChart
            ariaLabel={`${title} overlay chart`}
            optionBuilder={overlayOptionBuilder}
          />
        </div>
      ) : null}

      {/* Explicit Numerical Difference / Alignment / Gap Rule */}
      <section
        aria-label="Explicit difference and alignment"
        className="flex flex-col gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-3"
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="text-xs font-medium text-fm-primary">
            Explicit Numerical Difference &amp; Alignment
          </span>
          <Button
            disabled={!compatibility.canComputeDifference}
            disabledReason={
              !compatibility.canComputeDifference
                ? compatibility.blockers[0]?.message ??
                  "Requires at least 2 compatible 1D curves with matching axes, units, and normalization."
                : undefined
            }
            onClick={handleComputeDifference}
            size="sm"
            variant="primary"
          >
            <Play size={12} data-icon="inline-start" aria-hidden="true" />
            Compute Difference
          </Button>
        </div>

        <div className="grid gap-fm-2 sm:grid-cols-3">
          <div className="flex flex-col gap-0.5">
            <span className="text-[10px] text-fm-muted">Domain alignment</span>
            <Select
              onValueChange={(mode) =>
                setAlignmentRule((prev) => ({
                  ...prev,
                  mode: mode as ComparisonAlignmentRule["mode"],
                }))
              }
              value={alignmentRule.mode}
            >
              <SelectTrigger aria-label="Domain alignment rule" density="compact">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="common_overlap">Common overlap</SelectItem>
                <SelectItem value="reference_grid">Reference series grid</SelectItem>
                <SelectItem value="explicit_range">Explicit range</SelectItem>
              </SelectContent>
            </Select>
          </div>
          <div className="flex flex-col gap-0.5">
            <span className="text-[10px] text-fm-muted">Interpolation</span>
            <Select
              onValueChange={(interpolation) =>
                setAlignmentRule((prev) => ({
                  ...prev,
                  interpolation: interpolation as ComparisonAlignmentRule["interpolation"],
                }))
              }
              value={alignmentRule.interpolation}
            >
              <SelectTrigger aria-label="Interpolation method" density="compact">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="linear">Linear interpolation</SelectItem>
                <SelectItem value="nearest_exact">Exact/nearest points only</SelectItem>
              </SelectContent>
            </Select>
          </div>
          <div className="flex flex-col gap-0.5">
            <span className="text-[10px] text-fm-muted">Gap policy</span>
            <Select
              onValueChange={(gapPolicy) =>
                setAlignmentRule((prev) => ({
                  ...prev,
                  gapPolicy: gapPolicy as ComparisonAlignmentRule["gapPolicy"],
                }))
              }
              value={alignmentRule.gapPolicy}
            >
              <SelectTrigger aria-label="Gap handling policy" density="compact">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="break_on_gap">Skip gaps</SelectItem>
                <SelectItem value="fail_on_gap">Fail on gap</SelectItem>
              </SelectContent>
            </Select>
          </div>
        </div>

        {differenceOutcome ? (
          differenceOutcome.ok ? (
            <div
              className="flex flex-wrap items-center gap-fm-2 rounded-fm-input border border-fm-success/40 bg-fm-success/10 px-fm-2.5 py-fm-1.5 text-xs text-fm-primary"
              data-slot="comparison-difference-result"
            >
              <Badge variant="success">{differenceOutcome.sampleCount} aligned points</Badge>
              <span className="font-fm-mono">
                RMSE: {differenceOutcome.rmseSi.toExponential(3)} {differenceOutcome.yUnitSi}
              </span>
              <span className="font-fm-mono">
                Max |Δ|: {differenceOutcome.maxAbsErrorSi.toExponential(3)}{" "}
                {differenceOutcome.yUnitSi}
              </span>
              <span className="font-fm-mono">
                Mean rel: {(differenceOutcome.meanRelativeError * 100).toFixed(2)}%
              </span>
              {differenceOutcome.skippedGapCount > 0 ? (
                <Badge variant="warning">
                  {differenceOutcome.skippedGapCount} gap point(s) skipped
                </Badge>
              ) : null}
            </div>
          ) : (
            <div
              className="rounded-fm-input border border-fm-danger/40 bg-fm-danger/10 px-fm-2.5 py-fm-1.5 text-xs text-fm-danger"
              role="alert"
            >
              {differenceOutcome.reason}
            </div>
          )
        ) : null}
      </section>
    </div>
  );
}

export function ComparisonLeftPanel(): JSX.Element {
  return (
    <div className="p-fm-3 text-xs text-fm-secondary">
      Comparison instances and input bindings are managed in Analyze Tree.
    </div>
  );
}

export interface WorkspaceBoundComparisonWorkspaceProps {
  readonly instanceId?: string;
  readonly className?: string;
}

/**
 * Live Analyze Studio Comparison workspace bound directly to `kernel.analyzeWorkspace`
 * and `kernel.derivedDatasets` (`inputBindings` + `analyticalRefs` + persisted imports).
 */
export function WorkspaceBoundComparisonWorkspace({
  instanceId,
  className,
}: WorkspaceBoundComparisonWorkspaceProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const workspace = useAnalyzeWorkspaceStore(kernel?.analyzeWorkspace);
  const derivedRegistry = useDerivedDatasetRegistry(kernel?.derivedDatasets);
  const workspaceState = useAnalyzeWorkspaceSelector((s) => s, { store: workspace });

  const registrySignature = useSyncExternalStore(
    useCallback((cb) => derivedRegistry.subscribe(cb), [derivedRegistry]),
    useCallback(() => {
      const stats = derivedRegistry.cacheStats();
      const all = derivedRegistry.listAll();
      let sig = `${all.length}:${stats.entryCount}:${stats.usedBytes}`;
      for (let i = 0; i < all.length; i += 1) {
        const d = all[i]!;
        sig += `|${d.id}@${d.outputRevision ?? 1}:${d.cacheKey}`;
      }
      return sig;
    }, [derivedRegistry]),
    useCallback(() => "0:0:0", []),
  );

  const resolvedId =
    instanceId ??
    (workspaceState.selection.kind === "analysis-instance"
      ? workspaceState.selection.instanceId
      : undefined);

  const workspaceInstance = useMemo(
    () =>
      resolvedId
        ? (workspaceState.instances.find((item) => item.instanceId === resolvedId) ?? null)
        : null,
    [resolvedId, workspaceState.instances],
  );

  const entries = useMemo(() => {
    if (!workspaceInstance || registrySignature.length === 0) return [];
    return buildComparisonEntriesFromWorkspaceInstance(
      workspaceInstance,
      workspaceState,
      derivedRegistry,
    );
  }, [derivedRegistry, registrySignature, workspaceInstance, workspaceState]);

  const workspaceInstanceId = workspaceInstance?.instanceId ?? null;
  const availableProducerInstances = useMemo(
    () =>
      workspaceState.instances.filter(
        (item) => item.instanceId !== workspaceInstanceId,
      ),
    [workspaceInstanceId, workspaceState.instances],
  );

  if (!workspaceInstance) {
    return <ComparisonWorkspace className={className} />;
  }

  const handleAddProducerInput = (producer: AnalysisInstance): void => {
    const alreadyBound = workspaceInstance.inputBindings.some(
      (b) => b.kind === "instance_output" && b.instanceId === producer.instanceId,
    );
    if (alreadyBound) return;
    const nextBinding: AnalysisInputBinding = {
      kind: "instance_output",
      instanceId: producer.instanceId,
      outputId: "spectrum",
      outputRevision: String(producer.resultRevision),
      role: "series",
      label: producer.label,
    };
    workspace.updateInstanceDraft(workspaceInstance.instanceId, {
      inputBindings: [...workspaceInstance.inputBindings, nextBinding],
    });
  };

  const handleAttachAnalyticalModel = (
    model: AnalyticalModelInstance,
    bindingMode: AnalyticalReferenceBindingMode,
  ): void => {
    const evalPayload = model.resultDatasetId
      ? derivedRegistry.getPayloadForDataset<EvaluateResultDto>(model.resultDatasetId)
      : undefined;
    const quantityKind = evalPayload?.quantity ?? "f0_scalar";
    const refId = `cmp-${bindingMode}-${model.modelInstanceId}-${Date.now()}`;

    if (bindingMode === "link") {
      workspace.attachAnalyticalReference(
        workspaceInstance.instanceId,
        createLinkedReferenceBinding({
          referenceId: refId,
          modelInstance: model,
          quantityKind,
          evaluatedDatasetId: model.resultDatasetId,
        }),
      );
    } else if (bindingMode === "copy") {
      const copied = createCopiedReferenceBinding({
        referenceId: refId,
        modelInstance: model,
        quantityKind,
      });
      workspace.attachAnalyticalReference(workspaceInstance.instanceId, {
        ...copied,
        evaluatedDatasetId: model.resultDatasetId,
      });
    } else if (bindingMode === "pin" && evalPayload) {
      const { binding } = createPinnedReferenceBinding({
        referenceId: refId,
        label: model.label,
        evaluateResult: evalPayload,
      });
      if (binding) {
        workspace.attachAnalyticalReference(workspaceInstance.instanceId, binding);
      }
    }
  };

  const handleImportEntry = (entry: ComparisonSeriesEntry): void => {
    const existing = Array.isArray(workspaceInstance.draftParams.importedComparisonEntries)
      ? (workspaceInstance.draftParams.importedComparisonEntries as readonly ComparisonSeriesEntry[])
      : [];
    workspace.patchInstanceDraftParams(workspaceInstance.instanceId, {
      importedComparisonEntries: [...existing, entry],
    });
  };

  const handleToggleEntryVisibility = (entryId: string, nextVisible: boolean): void => {
    if (entryId.startsWith("ref:")) {
      workspace.updateReferencePresentation(
        workspaceInstance.instanceId,
        entryId.slice(4),
        { visible: nextVisible },
      );
      return;
    }
    const currentHidden = new Set<string>(
      Array.isArray(workspaceInstance.draftParams.hiddenEntryIds)
        ? (workspaceInstance.draftParams.hiddenEntryIds as unknown[]).filter(
            (id): id is string => typeof id === "string",
          )
        : [],
    );
    if (nextVisible) currentHidden.delete(entryId);
    else currentHidden.add(entryId);
    workspace.patchInstanceDraftParams(workspaceInstance.instanceId, {
      hiddenEntryIds: Array.from(currentHidden),
    });
  };

  const handleRemoveEntry = (entryId: string): void => {
    if (entryId.startsWith("ref:")) {
      workspace.detachAnalyticalReference(
        workspaceInstance.instanceId,
        entryId.slice(4),
      );
      return;
    }
    if (entryId.startsWith("binding:inst:")) {
      const rest = entryId.slice("binding:inst:".length);
      const sepIdx = rest.lastIndexOf(":");
      const targetInstanceId = sepIdx > 0 ? rest.slice(0, sepIdx) : rest;
      workspace.updateInstanceDraft(workspaceInstance.instanceId, {
        inputBindings: workspaceInstance.inputBindings.filter(
          (b) => !(b.kind === "instance_output" && b.instanceId === targetInstanceId),
        ),
      });
      return;
    }
    if (entryId.startsWith("binding:model:")) {
      const targetModelId = entryId.slice("binding:model:".length);
      workspace.updateInstanceDraft(workspaceInstance.instanceId, {
        inputBindings: workspaceInstance.inputBindings.filter(
          (b) => !(b.kind === "analytical_model" && b.modelInstanceId === targetModelId),
        ),
      });
      return;
    }
    const existing = Array.isArray(workspaceInstance.draftParams.importedComparisonEntries)
      ? (workspaceInstance.draftParams.importedComparisonEntries as readonly ComparisonSeriesEntry[])
      : [];
    workspace.patchInstanceDraftParams(workspaceInstance.instanceId, {
      importedComparisonEntries: existing.filter((e) => e.entryId !== entryId),
    });
  };

  return (
    <ComparisonWorkspace
      availableAnalyticalModels={workspaceState.analyticalModels}
      availableProducerInstances={availableProducerInstances}
      className={className}
      entries={entries}
      onAddProducerInput={handleAddProducerInput}
      onAttachAnalyticalModel={handleAttachAnalyticalModel}
      onImportEntry={handleImportEntry}
      onRemoveEntry={handleRemoveEntry}
      onToggleEntryVisibility={handleToggleEntryVisibility}
      title={workspaceInstance.label}
    />
  );
}
