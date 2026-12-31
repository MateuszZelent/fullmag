"use client";

import { useCallback, useContext, type JSX } from "react";
import type { EChartsOption } from "echarts";

import {
  openAnalyzeForSource,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type ActiveResultFieldRef,
} from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import {
  minMaxFinite,
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import type {
  ResonanceFitModel,
  VirtualAntennaPreset,
} from "@/shared/domain/analysis/spectroscopyFitting";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";
import {
  formatResonanceNumber,
  type ResolvedResonanceBundle,
} from "../resonanceModel";
import { resonanceModuleStore, useResonanceSelector } from "../resonanceStore";

export interface FmrSusceptibilityCardProps {
  readonly bundle: ResolvedResonanceBundle;
}

const ANTENNA_OPTIONS: readonly { label: string; value: VirtualAntennaPreset }[] = [
  { label: "Uniform", value: "uniform" },
  { label: "Microstrip", value: "microstrip" },
  { label: "CPW", value: "cpw" },
  { label: "μ-BLS", value: "ubls" },
];

const FIT_MODEL_OPTIONS: readonly { label: string; value: ResonanceFitModel }[] = [
  { label: "Lorentzian", value: "lorentzian" },
  { label: "Dyson", value: "dyson" },
  { label: "Fano", value: "fano" },
];

/**
 * Separated chi''(f) & chi'(f) + P_abs(f) + arg(chi(f)) FMR spectroscopy card:
 * - TetraX-style Virtual Antenna / mu-BLS re-weighting (Uniform | Microstrip | CPW | mu-BLS)
 * - Interactive A/B cursor fit window + inline non-modal Lorentzian/Dyson fit (f_r, Delta f, Q, phi + residuals)
 */
export function FmrSusceptibilityCard({ bundle }: FmrSusceptibilityCardProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const derivedRegistry = useDerivedDatasetRegistry();
  const kernel = useContext(KernelContext);
  const antennaPreset = useResonanceSelector((s) => s.antennaPreset);
  const fitModel = useResonanceSelector((s) => s.fitModel);
  const showChiImag = useResonanceSelector((s) => s.showChiImag);
  const showChiReal = useResonanceSelector((s) => s.showChiReal);
  const showPowerAbs = useResonanceSelector((s) => s.showPowerAbs);
  const showPhase = useResonanceSelector((s) => s.showPhase);
  const showFitOverlay = useResonanceSelector((s) => s.showFitOverlay);
  const showResiduals = useResonanceSelector((s) => s.showResiduals);

  const spec = bundle.spectrum;
  const fit = bundle.peakFit;
  const [cursorA, cursorB] = bundle.cursorWindowGHz;
  const fExtrema = minMaxFinite(spec.freqsGHz);
  const fMin = fExtrema?.min ?? 0;
  const fMax = Math.max(fMin + 0.5, fExtrema?.max ?? 20);

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => {
      const accentMauve = palette.series[4] ?? palette.accent;
      const blueTone = palette.series[0] ?? palette.accent;
      const tealTone = palette.series[1] ?? palette.live;
      const peachTone = palette.series[3] ?? palette.warning;
      const redTone = palette.series[5] ?? palette.danger;

      const series: NonNullable<EChartsOption["series"]> = [];
      const isCalibrated = spec.isCalibratedSusceptibility !== false;
      const hasPowerAxis = showPowerAbs;
      const powerAxisLabel =
        spec.powerAbsKind === "physical_w_per_m3"
          ? `P_abs (${spec.powerAbsUnit ?? "W/m³"})`
          : spec.powerAbsKind === "drive_projected_proxy"
            ? "P_abs proxy (arb.)"
            : "ωχ″ (rel. proxy)";

      if (showChiImag) {
        series.push({
          name: isCalibrated ? "χ″(f) Absorption" : "Im m̃(f) (uncalibrated)",
          type: "line",
          yAxisIndex: 0,
          showSymbol: false,
          data: spec.freqsGHz.map((f, i) => [f, spec.chiImag[i] ?? 0]),
          lineStyle: { color: accentMauve, width: 2 },
          itemStyle: { color: accentMauve },
          markArea: {
            silent: true,
            itemStyle: { color: accentMauve, opacity: 0.08 },
            data: [[{ xAxis: cursorA }, { xAxis: cursorB }]],
          },
        });
      }

      if (showChiReal) {
        series.push({
          name: isCalibrated ? "χ′(f) Dispersion" : "Re m̃(f) (uncalibrated)",
          type: "line",
          yAxisIndex: 0,
          showSymbol: false,
          data: spec.freqsGHz.map((f, i) => [f, spec.chiReal[i] ?? 0]),
          lineStyle: { color: blueTone, width: 1.5, type: "dashed" },
          itemStyle: { color: blueTone },
        });
      }

      if (showPowerAbs) {
        series.push({
          name:
            spec.powerAbsKind === "physical_w_per_m3"
              ? `P_abs(f) (${spec.powerAbsUnit ?? "W/m³"})`
              : spec.powerAbsKind === "drive_projected_proxy"
                ? "P_abs proxy (arb.)"
                : "ωχ″(f) (rel. proxy)",
          type: "line",
          yAxisIndex: 2,
          showSymbol: false,
          data: spec.freqsGHz.map((f, i) => [f, spec.powerAbs[i] ?? 0]),
          lineStyle: { color: peachTone, width: 1.5 },
          itemStyle: { color: peachTone },
        });
      }

      if (showPhase) {
        series.push({
          name: isCalibrated ? "arg χ(f) (rad)" : "arg m̃(f) (rad)",
          type: "line",
          yAxisIndex: 1,
          showSymbol: false,
          data: spec.freqsGHz.map((f, i) => [f, spec.phaseRad[i] ?? 0]),
          lineStyle: { color: tealTone, width: 1.2, type: "dotted" },
          itemStyle: { color: tealTone },
        });
      }

      if (showFitOverlay && fit.curve.length === spec.freqsGHz.length) {
        const fitLabel =
          fit.model === "dyson" ? "Dyson" : fit.model === "fano" ? "Fano" : "Lorentz";
        series.push({
          name: `${fitLabel} Fit`,
          type: "line",
          yAxisIndex: 0,
          showSymbol: false,
          data: spec.freqsGHz.map((f, i) => [f, fit.curve[i] ?? 0]),
          lineStyle: { color: redTone, width: 1.6, type: "dashed" },
          itemStyle: { color: redTone },
        });
      }

      if (showResiduals && fit.residuals.length === spec.freqsGHz.length) {
        series.push({
          name: "Fit Residual",
          type: "line",
          yAxisIndex: 0,
          showSymbol: false,
          data: spec.freqsGHz.map((f, i) => [f, fit.residuals[i] ?? 0]),
          lineStyle: { color: palette.textMuted, width: 1 },
          itemStyle: { color: palette.textMuted },
        });
      }

      // Multi-run folder overlay bundle comparison curves
      for (let sIdx = 0; sIdx < Math.min(4, bundle.overlaySeries.length); sIdx++) {
        const overlay = bundle.overlaySeries[sIdx]!;
        const color = palette.series[(sIdx + 2) % palette.series.length] ?? palette.accent;
        series.push({
          name: overlay.label,
          type: "line",
          yAxisIndex: 0,
          showSymbol: false,
          data: overlay.frequenciesHz.map((f, i) => [f * 1e-9, overlay.chiImag[i] ?? 0]),
          lineStyle: { color, width: 1.1, opacity: 0.7 },
          itemStyle: { color },
        });
      }

      const rightAxesCount = (showPhase ? 1 : 0) + (hasPowerAxis ? 1 : 0);

      return {
        animation: false,
        backgroundColor: "transparent",
        dataZoom: [
          {
            type: "inside",
            xAxisIndex: 0,
            filterMode: "none",
          },
        ],
        tooltip: {
          trigger: "axis",
          backgroundColor: palette.tooltipBackground,
          borderColor: palette.borderControl,
          borderWidth: 1,
          textStyle: { color: palette.textPrimary, fontFamily: palette.fontFamily, fontSize: 11 },
        },
        legend: {
          top: 4,
          right: 12,
          type: "scroll",
          itemWidth: 8,
          itemHeight: 8,
          icon: "roundRect",
          textStyle: { color: palette.textSecondary, fontFamily: palette.fontFamily, fontSize: 11 },
        },
        grid: { left: 56, right: rightAxesCount === 0 ? 18 : rightAxesCount === 1 ? 62 : 114, top: 46, bottom: 38 },
        xAxis: {
          type: "value",
          name: "f (GHz)",
          nameLocation: "middle",
          nameGap: 22,
          nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
          axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
          axisLine: { lineStyle: { color: palette.borderControl } },
          splitLine: { show: false },
        },
        yAxis: [
          {
            type: "value",
            name: spec.quantityLabel ?? (isCalibrated ? "χ′, χ″ (arb.)" : "m̃(f) (uncalibrated FFT, arb.)"),
            nameGap: 14,
            nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
            axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
            axisLine: { show: true, lineStyle: { color: palette.borderControl } },
            splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
          },
          {
            type: "value",
            show: showPhase,
            position: "right",
            name: isCalibrated ? "arg χ (rad)" : "arg m̃ (rad)",
            min: -Math.PI,
            max: Math.PI,
            nameTextStyle: { color: tealTone, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
            axisLabel: { color: tealTone, fontFamily: palette.fontFamily, fontSize: 11 },
            splitLine: { show: false },
          },
          {
            type: "value",
            show: hasPowerAxis,
            position: "right",
            offset: showPhase ? 52 : 0,
            name: powerAxisLabel,
            nameTextStyle: { color: peachTone, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
            axisLabel: { color: peachTone, fontFamily: palette.fontFamily, fontSize: 11 },
            splitLine: { show: false },
          },
        ],
        series,
      };
    },
    [bundle.overlaySeries, cursorA, cursorB, fit, showChiImag, showChiReal, showFitOverlay, showPhase, showPowerAbs, showResiduals, spec],
  );

  const handlePointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      const fGHz = spec.freqsGHz[params.dataIndex];
      if (fGHz !== undefined && Number.isFinite(fGHz)) {
        analysisContext.patchFocus({ frequencyHz: fGHz * 1e9 });
        resonanceModuleStore.patchState({ selectedFreqGHz: fGHz });
      }
    },
    [analysisContext, spec.freqsGHz],
  );

  const handleFocusModeAtPeak = useCallback(() => {
    if (!Number.isFinite(fit.fResHz) || fit.fResHz <= 0) return;
    const fResGHzTarget = fit.fResHz * 1e-9;
    analysisContext.patchFocus({ frequencyHz: fit.fResHz });
    resonanceModuleStore.patchState({ selectedFreqGHz: fResGHzTarget });

    const ctx = analysisContext.get();
    const activeSource = ctx.activeSource;

    // 1. Prefer a derived trajectory mode slice/volume if present on the active dataset.
    const activeDerived = bundle.activeDerivedDataset;
    if (activeDerived?.hasSpatialModeSlice && activeDerived.payloadLeaseId) {
      const payload = derivedRegistry.getPayload(activeDerived.payloadLeaseId);
      if (payload) {
        const ref: ActiveResultFieldRef = {
          id: `fmr-peak-derived:${activeDerived.id}:${Math.round(fResGHzTarget * 1000)}`,
          sourceId: activeSource?.id ?? activeDerived.parentSourceId,
          sourceKind: "trajectory-mode-slice",
          discretization: "fdm",
          label: `FMR Peak @ ${formatResonanceNumber(fResGHzTarget, 3, "GHz")}`,
          datasetId: activeDerived.id,
          payloadLeaseId: activeDerived.payloadLeaseId,
          frequencyHz: fit.fResHz,
          representation: "amplitude",
          showNodes: true,
          showArrows: false,
          plane: "xy",
          sliceFraction: 0.5,
        };
        analysisContext.setAnalyticOnlyNotice(false, null);
        analysisContext.setActiveResultFieldRef(ref);
        if (ctx.splitMode === "solo") {
          analysisContext.setSplitMode("split-2d");
        }
        return;
      }
    }

    // 2. Otherwise match the nearest simulated native eigenmode on the active run.
    const nativeState = resonanceModuleStore.get().nativeEigenModes;
    const nativeModes =
      activeSource && nativeState.sourceId === activeSource.id ? nativeState.modes : [];
    const toleranceGHz = Math.max(0.25, 2 * Math.max(0.05, fit.fwhmHz * 1e-9));
    let bestModeIdx = -1;
    let bestDeltaGHz = Number.POSITIVE_INFINITY;
    for (let i = 0; i < nativeModes.length; i += 1) {
      const mode = nativeModes[i]!;
      const delta = Math.abs(mode.frequencyGHz - fResGHzTarget);
      if (delta < bestDeltaGHz) {
        bestDeltaGHz = delta;
        bestModeIdx = i;
      }
    }

    if (
      bestModeIdx >= 0 &&
      bestDeltaGHz <= toleranceGHz &&
      activeSource &&
      (activeSource.kind === "saved-run" || activeSource.kind === "active-study")
    ) {
      const matched = nativeModes[bestModeIdx]!;
      const modeIdxNum =
        typeof matched.id === "number" && Number.isFinite(matched.id)
          ? Math.trunc(matched.id)
          : (() => {
              const m = /(\d+)$/.exec(String(matched.id ?? ""));
              return m ? Number(m[1]) : bestModeIdx;
            })();
      const paddedMode = String(Math.max(0, modeIdxNum)).padStart(4, "0");
      const ref: ActiveResultFieldRef = {
        id: `fmr-peak-eigen:${activeSource.id}:mode-${paddedMode}`,
        sourceId: activeSource.id,
        sourceKind: "eigen-mode",
        discretization: activeSource.discretization ?? "fem",
        label: matched.label ?? `Mode ${modeIdxNum} (${formatResonanceNumber(matched.frequencyGHz, 3, "GHz")})`,
        runId: activeSource.runId,
        ...(activeSource.kind === "saved-run" && activeSource.projectId
          ? { projectId: activeSource.projectId }
          : {}),
        ...(activeSource.kind === "saved-run" && activeSource.folderPath
          ? { folderPath: activeSource.folderPath }
          : {}),
        quantityId: `analysis:eigen:sample-0000:mode-${paddedMode}`,
        frequencyHz: matched.frequencyGHz * 1e9,
        representation: "amplitude",
        showNodes: true,
        showArrows: false,
        plane: "xy",
        sliceFraction: 0.5,
      };
      analysisContext.setAnalyticOnlyNotice(false, null);
      analysisContext.setActiveResultFieldRef(ref);
    } else {
      analysisContext.setActiveResultFieldRef(null);
      analysisContext.setAnalyticOnlyNotice(
        true,
        `No saved spatial mode field matches f_r = ${formatResonanceNumber(fResGHzTarget, 3, "GHz")}. Open Postprocess to extract a mode slice at this frequency or run an eigenmode solve.`,
      );
    }

    if (ctx.splitMode === "solo") {
      analysisContext.setSplitMode("split-2d");
    }
  }, [analysisContext, bundle.activeDerivedDataset, derivedRegistry, fit.fResHz, fit.fwhmHz]);

  const handleOpenPostprocessAtPeak = useCallback(() => {
    if (!Number.isFinite(fit.fResHz) || fit.fResHz <= 0) return;
    analysisContext.patchFocus({ frequencyHz: fit.fResHz });
    const activeSource = analysisContext.get().activeSource;
    if (activeSource) {
      void openAnalyzeForSource(
        {
          source: activeSource,
          moduleId: "analysis.fft-spectrum",
          focus: { frequencyHz: fit.fResHz },
        },
        kernel?.layout ? { layout: kernel.layout } : undefined,
      );
    }
  }, [analysisContext, fit.fResHz, kernel]);

  const fResGHz = fit.fResHz * 1e-9;
  const fwhmGHz = Math.max(0.05, fit.fwhmHz * 1e-9);
  const refineLowGHz = Math.max(0, fResGHz - 2 * fwhmGHz);
  const refineHighGHz = fResGHz + 2 * fwhmGHz;

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="FMR Complex Susceptibility Spectrum"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header className="fm-analysis-plots__header">
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0, flexWrap: "wrap" }}>
          <h3>
            {spec.isCalibratedSusceptibility === false ? "Magnetization Spectrum" : "Susceptibility"}{" "}
            <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic" }}>
              {spec.isCalibratedSusceptibility === false ? "m̃(f)" : "χ″(f), χ′(f)"}
            </span>
          </h3>
          <Badge variant={bundle.isAnalyticSpectrum ? "warning" : "accent"}>
            {bundle.spectrumBadge}
          </Badge>
          {spec.selectedChannelLabel && (
            <Badge variant="secondary">{spec.selectedChannelLabel}</Badge>
          )}
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
          <SegmentedControl
            aria-label="Virtual microwave antenna preset"
            options={ANTENNA_OPTIONS}
            value={antennaPreset}
            onValueChange={(next) => resonanceModuleStore.setAntennaPreset(next)}
          />
          <SegmentedControl
            aria-label="Peak fit lineshape model"
            options={FIT_MODEL_OPTIONS}
            value={fitModel}
            onValueChange={(next) => resonanceModuleStore.patchState({ fitModel: next })}
          />
        </div>
      </header>

      <div className="fm-analysis-plots__chart-frame fm-analysis-plots__chart-frame--fit">
        <ScientificEChart
          ariaLabel="Complex susceptibility chi imag and chi real spectrum with inline resonance fit"
          height={256}
          optionBuilder={optionBuilder}
          onPointSelect={handlePointSelect}
        />
      </div>

      {/* Inline non-modal A/B cursor controls + Lorentzian / Dyson fit summary */}
      <footer
        className="fm-analysis-plots__physical-context"
        style={{
          display: "grid",
          gap: "var(--fm-space-2)",
          fontVariantNumeric: "tabular-nums",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-3)", flexWrap: "wrap" }}>
          <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flex: "1 1 260px", minInlineSize: 0 }}>
            <span style={{ whiteSpace: "nowrap", flexShrink: 0 }}>A/B Window:</span>
            <Slider
              aria-label="Resonance fit cursor A and B window"
              min={fMin}
              max={fMax}
              step={Math.max(0.02, (fMax - fMin) / 180)}
              value={[cursorA, cursorB]}
              onValueChange={(vals) => {
                if (vals.length >= 2 && vals[0] !== undefined && vals[1] !== undefined) {
                  resonanceModuleStore.patchState({ cursorWindowGHz: [vals[0], vals[1]] });
                }
              }}
            />
            <span style={{ whiteSpace: "nowrap", flexShrink: 0 }}>
              [{formatResonanceNumber(cursorA, 2)}, {formatResonanceNumber(cursorB, 2)}] GHz
            </span>
          </div>

          <label style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
            <Switch
              checked={showResiduals}
              onCheckedChange={(v) => resonanceModuleStore.patchState({ showResiduals: v })}
              aria-label="Show fit residuals"
            />
            <span>Residuals</span>
          </label>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-3)", flexWrap: "wrap" }}>
          <span>
            <em style={{ fontFamily: "var(--fm-font-symbol)" }}>f</em>_r ={" "}
            {formatResonanceNumber(fit.fResHz * 1e-9, 3, "GHz")}
          </span>
          <span>
            Δ<em style={{ fontFamily: "var(--fm-font-symbol)" }}>f</em> ={" "}
            {formatResonanceNumber(fit.fwhmHz * 1e-9, 3, "GHz")}
          </span>
          <span>
            <em style={{ fontFamily: "var(--fm-font-symbol)" }}>Q</em> ={" "}
            {formatResonanceNumber(fit.qFactor, 1)}
          </span>
          {fit.model === "dyson" && (
            <span>
              <em style={{ fontFamily: "var(--fm-font-symbol)" }}>φ</em> ={" "}
              {formatResonanceNumber((fit.phaseRad * 180) / Math.PI, 1, "°")}
            </span>
          )}
          {fit.model === "fano" && (
            <span>
              <em style={{ fontFamily: "var(--fm-font-symbol)" }}>q</em> ={" "}
              {fit.fanoQ != null && Number.isFinite(fit.fanoQ)
                ? formatResonanceNumber(fit.fanoQ, 2)
                : "∞"}
            </span>
          )}
          <span>
            R² = {formatResonanceNumber(fit.rSquared, 4)}
          </span>
          <div style={{ display: "inline-flex", alignItems: "center", gap: "var(--fm-space-2)", marginLeft: "auto", flexWrap: "wrap" }}>
            <Button
              size="sm"
              variant="secondary"
              disabled={!Number.isFinite(fit.fResHz) || fit.fResHz <= 0}
              onClick={handleFocusModeAtPeak}
            >
              Focus Mode @ f_r
            </Button>
            <Button
              size="sm"
              variant="ghost"
              disabled={
                !Number.isFinite(fit.fResHz) ||
                fit.fResHz <= 0 ||
                analysisContext.get().activeSource == null
              }
              disabledReason="Load a trajectory or saved run source before extracting a mode in Postprocess."
              onClick={handleOpenPostprocessAtPeak}
            >
              Extract Mode in Postprocess
            </Button>
            {bundle.isCudssProvenance && Number.isFinite(fit.fResHz) && fit.fResHz > 0 ? (
              <Badge variant="secondary" data-slot="resonance-cudss-refine-band">
                cuDSS Band: [{formatResonanceNumber(refineLowGHz, 2)}, {formatResonanceNumber(refineHighGHz, 2)}] GHz
              </Badge>
            ) : null}
          </div>
        </div>
      </footer>
    </section>
  );
}
