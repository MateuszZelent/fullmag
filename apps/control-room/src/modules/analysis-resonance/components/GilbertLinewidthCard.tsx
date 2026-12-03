"use client";

import { useCallback, type JSX } from "react";
import type { EChartsOption } from "echarts";

import {
  ScientificEChart,
  type ResolvedChartThemePalette,
} from "@/shared/charts/ScientificEChart";
import { Badge } from "@/shared/ui/Badge";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  formatResonanceNumber,
  type GilbertLinewidthAxisMode,
  type ResolvedResonanceBundle,
} from "../resonanceModel";
import { resonanceModuleStore, useResonanceSelector } from "../resonanceStore";

export interface GilbertLinewidthCardProps {
  readonly bundle: ResolvedResonanceBundle;
}

const AXIS_OPTIONS: readonly { label: string; value: GilbertLinewidthAxisMode }[] = [
  { label: "Δf (GHz)", value: "freq_ghz" },
  { label: "μ₀ΔH (mT)", value: "field_mt" },
];

/**
 * Gilbert linewidth card supporting both:
 * - Frequency-swept Delta f_FWHM(f) = Delta f_0 + 2 * alpha * epsilon(H) * f + TMS(f)
 * - Field-swept mu_0 Delta H_FWHM(f) = mu_0 Delta H_0 + (2 * alpha / (gamma/2pi)) * f (strictly linear in f!)
 * - Arias–Mills Two-Magnon Scattering (TMS) nonlinear curve & residual RMS readout (vanishes for OOP)
 * - Decision 2B explicit ANALYTIC MODEL linewidth guide from known material params
 */
export function GilbertLinewidthCard({ bundle }: GilbertLinewidthCardProps): JSX.Element {
  const fit = bundle.gilbertFit;
  const linewidthAxis = useResonanceSelector((s) => s.linewidthAxis);
  const geometry = useResonanceSelector((s) => s.material.geometry);
  const isFieldMode = linewidthAxis === "field_mt";

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => {
      const accentMauve = palette.series[4] ?? palette.accent;
      const tealTone = palette.series[1] ?? palette.live;
      const peachTone = palette.series[3] ?? palette.warning;
      const warningTone = palette.warning;

      const series: NonNullable<EChartsOption["series"]> = [];
      const analyticY = isFieldMode
        ? bundle.analyticGilbertDeltaHmT
        : bundle.analyticGilbertFwhmGHz;

      if (bundle.analyticOverlayVisible && bundle.analyticGilbertFreqsGHz.length >= 2) {
        series.push({
          name: "Gilbert Guide [ANALYTIC MODEL]",
          type: "line",
          showSymbol: false,
          data: bundle.analyticGilbertFreqsGHz.map((f, i) => [
            f,
            analyticY[i] ?? 0,
          ]),
          lineStyle: { color: warningTone, width: 1.7, type: "dashed" },
          itemStyle: { color: warningTone },
        });
      }

      if (bundle.gilbertPoints.length > 0) {
        series.push({
          name: isFieldMode ? "Measured μ₀ΔH(f)" : "Measured Δf(f)",
          type: "scatter",
          symbolSize: 7,
          data: bundle.gilbertPoints.map((pt) => [
            pt.freqGHz,
            isFieldMode ? pt.deltaHmT : pt.fwhmGHz,
          ]),
          itemStyle: { color: accentMauve },
        });
      }

      if (fit && bundle.gilbertPoints.length >= 2) {
        const fitLinearY = isFieldMode ? bundle.gilbertFitLinearDeltaHmT : fit.linearCurveGHz;
        const fitTmsY = isFieldMode ? bundle.gilbertFitTmsDeltaHmT : fit.tmsCurveGHz;

        series.push({
          name: "Gilbert Linear Fit",
          type: "line",
          showSymbol: false,
          data: bundle.gilbertPoints.map((pt, i) => [
            pt.freqGHz,
            fitLinearY[i] ?? (isFieldMode ? pt.deltaHmT : pt.fwhmGHz),
          ]),
          lineStyle: { color: tealTone, width: 1.8 },
          itemStyle: { color: tealTone },
        });

        if (fit.tmsActive && geometry !== "oop") {
          series.push({
            name: "Gilbert + Arias–Mills TMS",
            type: "line",
            showSymbol: false,
            data: bundle.gilbertPoints.map((pt, i) => [
              pt.freqGHz,
              fitTmsY[i] ?? (isFieldMode ? pt.deltaHmT : pt.fwhmGHz),
            ]),
            lineStyle: { color: peachTone, width: 1.6, type: "dotted" },
            itemStyle: { color: peachTone },
          });
        }
      }

      return {
        animation: false,
        backgroundColor: "transparent",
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
        grid: { left: 56, right: 18, top: 46, bottom: 38 },
        xAxis: {
          type: "value",
          name: "f_r (GHz)",
          nameLocation: "middle",
          nameGap: 22,
          nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
          axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
          axisLine: { lineStyle: { color: palette.borderControl } },
          splitLine: { show: false },
        },
        yAxis: {
          type: "value",
          name: isFieldMode ? "μ₀ΔH FWHM (mT)" : "Δf FWHM (GHz)",
          nameGap: 14,
          nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
          axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
          axisLine: { show: true, lineStyle: { color: palette.borderControl } },
          splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
        },
        series,
      };
    },
    [
      bundle.analyticGilbertDeltaHmT,
      bundle.analyticGilbertFreqsGHz,
      bundle.analyticGilbertFwhmGHz,
      bundle.analyticOverlayVisible,
      bundle.gilbertFitLinearDeltaHmT,
      bundle.gilbertFitTmsDeltaHmT,
      bundle.gilbertPoints,
      fit,
      geometry,
      isFieldMode,
    ],
  );

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="Gilbert Linewidth and Two-Magnon Scattering"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header className="fm-analysis-plots__header">
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0 }}>
          <h3>
            Gilbert Linewidth{" "}
            <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic" }}>
              {isFieldMode ? "μ₀ΔH(f)" : "Δf(f)"} &amp; TMS
            </span>
          </h3>
          <Badge variant={fit ? "accent" : "warning"}>
            {fit ? "GILBERT + TMS FIT" : "ANALYTIC MODEL"}
          </Badge>
        </div>

        <SegmentedControl
          aria-label="Gilbert linewidth ordinate units"
          options={AXIS_OPTIONS}
          value={linewidthAxis}
          onValueChange={(next) => resonanceModuleStore.patchState({ linewidthAxis: next })}
        />
      </header>

      <div className="fm-analysis-plots__chart-frame fm-analysis-plots__chart-frame--fit">
        <ScientificEChart
          ariaLabel="Gilbert damping linewidth versus resonance frequency chart"
          height={240}
          optionBuilder={optionBuilder}
        />
      </div>

      <footer
        className="fm-analysis-plots__physical-context"
        style={{ fontVariantNumeric: "tabular-nums" }}
      >
        {fit ? (
          <>
            <span>
              Linear: <em style={{ fontFamily: "var(--fm-font-symbol)" }}>α</em> ={" "}
              {formatResonanceNumber(fit.alpha, 5)}, Δ
              <em style={{ fontFamily: "var(--fm-font-symbol)" }}>f</em>₀ ={" "}
              {formatResonanceNumber(fit.df0GHz, 3, "GHz")} (RMS{" "}
              {formatResonanceNumber(fit.tmsRmsGHz, 4, "GHz")})
            </span>
            <span>
              <em style={{ fontFamily: "var(--fm-font-symbol)" }}>ε</em> ={" "}
              {formatResonanceNumber(fit.ellipticity, 2)}
            </span>
            <span>
              {geometry === "oop"
                ? "TMS = 0 (suppressed in OOP)"
                : fit.tmsActive
                  ? `Gilbert+TMS: α = ${formatResonanceNumber(fit.tmsAlpha, 5)}, Δf₀ = ${formatResonanceNumber(fit.tmsDf0GHz, 3, "GHz")}, Γ_TMS = ${formatResonanceNumber(fit.tmsAmplitudeGHz, 3, "GHz")} (RMS ${formatResonanceNumber(fit.tmsFitRmsGHz, 4, "GHz")})`
                  : "TMS = 0 GHz (linear Gilbert sufficient)"}
            </span>
          </>
        ) : (
          <span>
            <strong>ANALYTIC MODEL</strong> guide active (ℰ(H₀) ={" "}
            {formatResonanceNumber(bundle.activeEllipticity, 2)}, μ₀M<sub>eff</sub> ={" "}
            {formatResonanceNumber(bundle.effectiveMeffT * 1e3, 1, "mT")}) — load a field sweep to extract α &amp; TMS.
          </span>
        )}
      </footer>
    </section>
  );
}
