"use client";

import { memo, useMemo, useState } from "react";

import type { KernelApi } from "@/kernel/types";
import {
  ANALYSIS_SUBVIEWS,
  type AnalysisSubview,
  type AnalysisSurface,
} from "@/kernel/workspace/analysisViewPreferences";
import type { AnalysisChartCursorPoint } from "@/shared/domain/analysis/chartCursorPoint";
import type { ChartTableWindow } from "@/shared/domain/analysis/chartDataPlan";
import { descriptorForSurface } from "@/shared/domain/analysis/analysisSurfaceDescriptor";
import type { FmrModalDrivenComparisonModel } from "@/shared/domain/analysis/frequencyDomainChartModels";
import { HysteresisChart } from "@/shared/domain/study/HysteresisChart";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";

import type { AbsorptionSpectrum } from "../absorptionSpectrumModel";
import { ANALYSIS_COMPARISON_UNAVAILABLE_REASON } from "../analysisComparison";
import { resultProjectionSelectionFromLegacyPoint } from "../AnalysisPlotsView.model";
import { formatXAxisLabel, tableRowsLike, tableWindowTableId } from "../analysisWorkbenchModel";
import { buildScalarChartSeries, type ChartSeries, type ChartValueRange } from "../chartTableModel";
import type { DynamicStructureFactorPointSelection } from "../dynamicStructureFactorModel";
import { DynamicStructureFactorView } from "../DynamicStructureFactorView";
import type { AnalysisFrequencyPresentationState } from "../hooks/useAnalysisFrequencyData";
import {
  legacyDsfPointSelectionRef,
  legacyGammaFeatureSelectionRef,
  legacyTimeDomainSelectionPatch,
} from "../legacyTimeDomainSelection";
import type { SpinWaveGammaFeatureSelection } from "../spinWaveGammaModel";
import { SpinWaveGammaView } from "../SpinWaveGammaView";
import { useAnalysisPlotsController } from "../useAnalysisPlotsController";
import { useAnalysisResultProjectionController } from "../useAnalysisResultProjectionController";
import { AbsorptionSpectrumSurface } from "./AbsorptionSpectrumSurface";
import { AnalysisFrequencySurface } from "./AnalysisFrequencySurface";
import {
  AnalysisResultProjectionSurface,
  type AnalysisResultProjectionSurfaceProps,
} from "./AnalysisResultProjectionSurface";
import { AnalysisSurfaceHeader } from "./AnalysisSurfaceHeader";
import { AnalysisTableSurface } from "./AnalysisTableSurface";

interface LiveSessionAnalysisViewProps {
  readonly activeSubview?: AnalysisSubview;
  readonly activeSurface: AnalysisSurface;
  readonly frequencyDomainCalculationMode?: string;
  readonly frequencyDomainComparisonModel?: FmrModalDrivenComparisonModel;
  readonly descriptorId?: string | null;
  readonly comparisonUnavailableReason?: string | null;
  readonly displayUnits?: Readonly<Record<string, string>>;
  readonly datasetRefs?: readonly string[];
  readonly dynamicStructureFactor?: Parameters<typeof DynamicStructureFactorView>[0]["resource"];
  readonly dynamicStructureFactorStatus?: string;
  readonly frequencyDomainSeries?: readonly ChartSeries[];
  readonly frequencyDomainStatus?: string;
  readonly frequencyDomainTitle?: string;
  readonly frequencyDomainUnavailableReason?: string | null;
  readonly frequencyDomainProvenance?: string | null;
  readonly frequencyDomainPresentation?: AnalysisFrequencyPresentationState;
  readonly kernel: KernelApi;
  readonly onDatasetRefChange?: (datasetRef: string | null) => void;
  readonly onDisplayUnitsChange?: (patch: Record<string, string>) => void;
  readonly onPointSelect?: (point: AnalysisChartCursorPoint) => void;
  readonly onRangeChange?: (range: ChartValueRange) => void;
  readonly onSelectedSeriesIdsChange?: (seriesIds: string[]) => void;
  readonly onSubviewChange?: (subview: AnalysisSubview) => void;
  readonly range?: ChartValueRange | null;
  readonly resultProjection?: AnalysisResultProjectionSurfaceProps;
  readonly selectedDatasetRef?: string | null;
  readonly selectedPoint?: AnalysisChartCursorPoint | null;
  readonly selectedSeriesIds?: readonly string[];
  readonly selectedStageId?: string | null;
  readonly surfaceProvenance?: Partial<Record<AnalysisSurface, string>>;
  readonly subviews?: readonly AnalysisSubview[];
  readonly spinWaveGamma?: Parameters<typeof SpinWaveGammaView>[0]["resource"];
  readonly spinWaveGammaStatus?: string;
  readonly table?: ChartTableWindow | null;
  readonly tableStatus?: string;
  readonly tableUnsupportedReason?: string | null;
  readonly sourceChartId?: string | null;
  readonly xAxisId?: string | null;
}

const EMPTY_DISPLAY_UNITS: Readonly<Record<string, string>> = Object.freeze({});
const EMPTY_STRING_LIST: readonly string[] = Object.freeze([]);
const EMPTY_CHART_SERIES: readonly ChartSeries[] = Object.freeze([]);
const EMPTY_SURFACE_PROVENANCE: Partial<Record<AnalysisSurface, string>> = Object.freeze({});

function ignorePointSelection(): void {}
function ignoreRangeSelection(): void {}
function ignoreSeriesSelection(): void {}
function ignoreDisplayUnitsChange(): void {}
function ignoreDatasetRefChange(): void {}
function ignoreSubviewChange(): void {}

function resolveActiveSubview(
  surface: AnalysisSurface,
  requested: AnalysisSubview | undefined,
  subviews: readonly AnalysisSubview[],
): AnalysisSubview {
  const canonicalSubviews = ANALYSIS_SUBVIEWS[surface] as readonly AnalysisSubview[];
  const allowedSubviews = subviews.length > 0 ? subviews : canonicalSubviews;
  return requested && canonicalSubviews.includes(requested) && allowedSubviews.includes(requested)
    ? requested
    : (allowedSubviews[0] ?? canonicalSubviews[0]);
}

const LiveSessionAnalysisView = memo(function LiveSessionAnalysisView(
  props: LiveSessionAnalysisViewProps,
) {
  const {
    activeSubview: requestedActiveSubview,
    activeSurface,
    datasetRefs = EMPTY_STRING_LIST,
    descriptorId = null,
    displayUnits = EMPTY_DISPLAY_UNITS,
    dynamicStructureFactor = null,
    dynamicStructureFactorStatus = "idle",
    frequencyDomainCalculationMode,
    frequencyDomainComparisonModel,
    frequencyDomainProvenance = null,
    frequencyDomainSeries = EMPTY_CHART_SERIES,
    frequencyDomainStatus = "idle",
    frequencyDomainTitle = "Frequency domain",
    frequencyDomainUnavailableReason = null,
    kernel,
    onDatasetRefChange = ignoreDatasetRefChange,
    onSubviewChange = ignoreSubviewChange,
    range = null,
    resultProjection,
    selectedDatasetRef = null,
    selectedPoint = null,
    selectedSeriesIds = EMPTY_STRING_LIST,
    selectedStageId = null,
    spinWaveGamma = null,
    spinWaveGammaStatus = "idle",
    surfaceProvenance = EMPTY_SURFACE_PROVENANCE,
    table = null,
    tableStatus = "idle",
    tableUnsupportedReason = null,
    xAxisId: selectedXAxisId = null,
  } = props;
  const [absorptionSpectrum, setAbsorptionSpectrum] = useState<AbsorptionSpectrum | null>(null);
  const onPointSelect = props.onPointSelect ?? ignorePointSelection;
  const onDisplayUnitsChange = props.onDisplayUnitsChange ?? ignoreDisplayUnitsChange;
  const onRangeChange = props.onRangeChange ?? ignoreRangeSelection;
  const onSelectedSeriesIdsChange = props.onSelectedSeriesIdsChange ?? ignoreSeriesSelection;
  const surface = activeSurface;
  const surfaceDescriptor = descriptorForSurface(surface);

  const chartSeries = useMemo(() => {
    const rows = tableRowsLike(table);
    return rows && table
      ? buildScalarChartSeries(rows, {
          dataRevision: table.revision,
          status: tableStatus === "error" ? "error" : "ready",
          tableId: tableWindowTableId(table),
          xAxisId: table.columns[0]?.column_id ?? "x",
          yAxisIds: table.columns.slice(1).map((column) => column.column_id),
        })
      : [];
  }, [table, tableStatus]);

  const xAxisId = selectedXAxisId ?? table?.columns[0]?.column_id ?? "x";
  const tableProvenance =
    surface === "dynamics" && selectedDatasetRef
      ? `${selectedDatasetRef}${table?.revision == null ? "" : ` · revision ${table.revision}`}`
      : null;
  const provenance =
    tableProvenance ??
    (surface === "resonance-fmr" || surface === "dispersion" ? frequencyDomainProvenance : null) ??
    surfaceProvenance[surface] ??
    null;
  const chartId =
    props.sourceChartId ?? (selectedDatasetRef ? `${surface}:${selectedDatasetRef}` : undefined);
  const datasetPrompt = !selectedDatasetRef ? (
    <div className="fm-analysis-plots__empty" role="status">
      Select a dataset or artifact
    </div>
  ) : null;

  const canonicalSubviews = ANALYSIS_SUBVIEWS[surface] as readonly AnalysisSubview[];
  const customSubviews = props.subviews ?? canonicalSubviews;
  const canonicalSubviewSet = useMemo(() => new Set(canonicalSubviews), [canonicalSubviews]);
  const legalSubviews = customSubviews.filter((subview) => canonicalSubviewSet.has(subview));
  const subviews = legalSubviews.length > 0 ? legalSubviews : canonicalSubviews;
  const activeSubview = resolveActiveSubview(surface, requestedActiveSubview, subviews);
  const isDynamicStructureFactorSubview = activeSubview === "dynamics.s-k-f";
  const isFrequencySubview =
    activeSubview === "dispersion.modal" ||
    activeSubview === "dispersion.driven-map" ||
    activeSubview === "dispersion.branches" ||
    activeSubview === "resonance.eigenmodes" ||
    activeSubview === "resonance.frequency-response" ||
    activeSubview === "resonance.modal-driven";
  const isHysteresisSubview =
    activeSubview === "hysteresis.loop" || activeSubview === "hysteresis.branches";

  const onGammaFeatureSelect = resultProjection
    ? resultProjection.productKind === "time_domain_spectrum"
      ? (selection: SpinWaveGammaFeatureSelection) =>
          resultProjection.onPointSelect(resultProjectionSelectionFromLegacyPoint(selection))
      : undefined
    : spinWaveGamma
      ? (selection: SpinWaveGammaFeatureSelection) => {
          const ref = legacyGammaFeatureSelectionRef(selection, spinWaveGamma.schema_version);
          if (!ref) return;
          kernel.selection.set(
            legacyTimeDomainSelectionPatch(ref, "Legacy spectral feature"),
            "analysis-plots",
          );
        }
      : undefined;

  const onDsfPointSelect = resultProjection
    ? resultProjection.productKind === "dynamic_structure_factor"
      ? (selection: DynamicStructureFactorPointSelection) =>
          resultProjection.onPointSelect(resultProjectionSelectionFromLegacyPoint(selection))
      : undefined
    : dynamicStructureFactor
      ? (selection: DynamicStructureFactorPointSelection) => {
          const ref = legacyDsfPointSelectionRef(selection, dynamicStructureFactor.schema_version);
          if (!ref) return;
          kernel.selection.set(
            legacyTimeDomainSelectionPatch(ref, "Legacy DSF point"),
            "analysis-plots",
          );
        }
      : undefined;

  const surfaceHeader = (
    <AnalysisSurfaceHeader
      active={surface}
      activeSubview={activeSubview}
      onSubviewChange={onSubviewChange}
      subviews={subviews}
    />
  );

  if (activeSubview === "resonance.absorption") {
    return (
      <div className="fm-analysis-plots">
        {surfaceHeader}
        <AbsorptionSpectrumSurface onImport={setAbsorptionSpectrum} spectrum={absorptionSpectrum} />
      </div>
    );
  }

  return (
    <div className="fm-analysis-plots">
      {surfaceHeader}
      {resultProjection ? <AnalysisResultProjectionSurface {...resultProjection} /> : null}
      <section
        className="fm-analysis-plots__panel fm-analysis-plots__panel--primary"
        data-analysis-surface={surfaceDescriptor.surface}
      >
        <header className="fm-analysis-plots__header">
          <div>
            <h3>{surfaceDescriptor.title}</h3>
            {provenance ? <span>Dataset provenance: {provenance}</span> : null}
          </div>
          {surface !== "comparison" ? (
            <Select
              value={selectedDatasetRef ?? ""}
              onValueChange={(value) => onDatasetRefChange(value || null)}
            >
              <SelectTrigger aria-label="Analysis dataset">
                <SelectValue placeholder="Select a dataset" />
              </SelectTrigger>
              <SelectContent>
                {datasetRefs.map((ref) => (
                  <SelectItem key={ref} value={ref}>
                    {ref}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          ) : null}
        </header>
        {activeSubview === "dynamics.time-traces"
          ? selectedDatasetRef
            ? (
                <AnalysisTableSurface
                  chartId={chartId}
                  chartSeries={chartSeries}
                  descriptorId={descriptorId ?? undefined}
                  displayUnits={displayUnits}
                  kernel={kernel}
                  onDisplayUnitsChange={onDisplayUnitsChange}
                  onPointSelect={onPointSelect}
                  onRangeChange={onRangeChange}
                  onSelectedSeriesIdsChange={onSelectedSeriesIdsChange}
                  range={range}
                  selectedPoint={selectedPoint}
                  selectedSeriesIds={selectedSeriesIds}
                  status={tableUnsupportedReason ? "unsupported" : tableStatus}
                  table={table}
                  unsupportedReason={tableUnsupportedReason}
                  xAxisId={xAxisId}
                  xAxisLabel={formatXAxisLabel(chartSeries, xAxisId)}
                />
              )
            : datasetPrompt
          : null}
        {activeSubview === "dynamics.temporal-fft" ? (
          <SpinWaveGammaView
            onFeatureSelect={onGammaFeatureSelect}
            resource={spinWaveGamma}
            status={spinWaveGammaStatus}
          />
        ) : null}
        {isDynamicStructureFactorSubview ? (
          <DynamicStructureFactorView
            onPointSelect={onDsfPointSelect}
            resource={dynamicStructureFactor}
            status={dynamicStructureFactorStatus}
          />
        ) : null}
        {isFrequencySubview ? (
          <AnalysisFrequencySurface
            calculationMode={frequencyDomainCalculationMode}
            chartId={chartId}
            comparisonModel={
              activeSubview === "resonance.modal-driven" ? frequencyDomainComparisonModel : undefined
            }
            descriptorId={descriptorId ?? undefined}
            displayUnits={displayUnits}
            kernel={kernel}
            onDisplayUnitsChange={onDisplayUnitsChange}
            onPointSelect={onPointSelect}
            onRangeChange={onRangeChange}
            onSelectedSeriesIdsChange={onSelectedSeriesIdsChange}
            presentation={props.frequencyDomainPresentation}
            range={range}
            selectedPoint={selectedPoint}
            selectedSeriesIds={selectedSeriesIds}
            series={frequencyDomainSeries}
            status={frequencyDomainStatus}
            title={frequencyDomainTitle}
            unavailableReason={frequencyDomainUnavailableReason}
          />
        ) : null}
        {isHysteresisSubview ? (
          selectedStageId ? (
            <HysteresisChart kernel={kernel} stageId={selectedStageId} />
          ) : (
            <div className="fm-analysis-plots__empty" role="status">
              Select a hysteresis stage
            </div>
          )
        ) : null}
        {activeSubview === "comparison.sources" ? (
          <div className="fm-analysis-plots__comparison fm-analysis-plots__empty" role="status">
            <strong>Comparison unavailable</strong>
            <span>{props.comparisonUnavailableReason ?? ANALYSIS_COMPARISON_UNAVAILABLE_REASON}</span>
          </div>
        ) : null}
      </section>
    </div>
  );
});

/**
 * Live-session scientific plots workbench backed by `/v2/sessions/current/data/tables`
 * and `/v2/sessions/current/analysis/frequency-domain/*`, hosted inside `AnalyzeStudioHost`
 * when viewing an active simulation session without an explicit external Analyze source.
 */
export const LiveSessionAnalysisWorkbench = memo(function LiveSessionAnalysisWorkbench({
  kernel,
}: {
  readonly kernel: KernelApi;
}) {
  const controller = useAnalysisPlotsController(kernel);
  const resultProjection = useAnalysisResultProjectionController(kernel);
  return (
    <LiveSessionAnalysisView
      {...controller}
      kernel={kernel}
      onDatasetRefChange={controller.setSelectedDatasetRef}
      resultProjection={resultProjection}
    />
  );
});
