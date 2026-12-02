"use client";

import { useCallback, type JSX } from "react";
import type { EChartsOption } from "echarts";

import {
  ScientificEChart,
  type ResolvedChartThemePalette,
} from "@/shared/charts/ScientificEChart";
import { Badge } from "@/shared/ui/Badge";
import {
  formatResonanceNumber,
  type ResolvedResonanceBundle,
} from "../resonanceModel";

export interface GilbertLinewidthCardProps {
  readonly bundle: ResolvedResonanceBundle;
}

/**
 * Gilbert linewidth Delta f(f) card with:
 * - Linear Gilbert alpha + inhomogeneous broadening Delta f_0 regression
 * - Two-Magnon Scattering (TMS) nonlinear curve & residual RMS readout
 * - Decision 2B explicit ANALYTIC MODEL linewidth guide from known material params
 */
export function GilbertLinewidthCard({ bundle }: GilbertLinewidthCardProps): JSX.Element {
  const fit = bundle.gilbertFit;

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => {
      const accentMauve = palette.series[4] ?? palette.accent;
      const tealTone = palette.series[1] ?? palette.live;
      const peachTone = palette.series[3] ?? palette.warning;
      const warningTone = palette.warning;

      const series: NonNullable<EChartsOption["series"]> = [];

      if (bundle.analyticOverlayVisible && bundle.analyticGilbertFreqsGHz.length >= 2) {
        series.push({
          name: "Gilbert Guide [ANALYTIC MODEL]",
          type: "line",
          showSymbol: false,
          data: bundle.analyticGilbertFreqsGHz.map((f, i) => [
            f,
            bundle.analyticGilbertFwhmGHz[i] ?? 0,
          ]),
          lineStyle: { color: warningTone, width: 1.7, type: "dashed" },
          itemStyle: { color: warningTone },
        });
      }

      if (bundle.gilbertPoints.length > 0) {
        series.push({
          name: "Measured Δf(f)",
          type: "scatter",
          symbolSize: 7,
          data: bundle.gilbertPoints.map((pt) => [pt.freqGHz, pt.fwhmGHz]),
          itemStyle: { color: accentMauve },
        });
      }

      if (fit && bundle.gilbertPoints.length >= 2) {
        series.push({
          name: "Gilbert Linear Fit",
          type: "line",
          showSymbol: false,
          data: bundle.gilbertPoints.map((pt, i) => [
            pt.freqGHz,
            fit.linearCurveGHz[i] ?? pt.fwhmGHz,
          ]),
          lineStyle: { color: tealTone, width: 1.8 },
          itemStyle: { color: tealTone },
        });

        if (fit.tmsAmplitudeGHz > 1e-4) {
          series.push({
            name: "Gilbert + TMS Fit",
            type: "line",
            showSymbol: false,
            data: bundle.gilbertPoints.map((pt, i) => [
              pt.freqGHz,
              fit.tmsCurveGHz[i] ?? pt.fwhmGHz,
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
          left: 8,
          itemWidth: 8,
          itemHeight: 8,
          icon: "roundRect",
          textStyle: { color: palette.textSecondary, fontFamily: palette.fontFamily, fontSize: 11 },
        },
        grid: { left: 54, right: 18, top: 34, bottom: 38 },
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
          name: "Δf FWHM (GHz)",
          nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
          axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
          axisLine: { show: true, lineStyle: { color: palette.borderControl } },
          splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
        },
        series,
      };
    },
    [bundle.analyticGilbertFreqsGHz, bundle.analyticGilbertFwhmGHz, bundle.analyticOverlayVisible, bundle.gilbertPoints, fit],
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
              Δf(f) &amp; TMS
            </span>
          </h3>
          <Badge variant={fit ? "accent" : "warning"}>
            {fit ? "GILBERT + TMS FIT" : "ANALYTIC MODEL"}
          </Badge>
        </div>
      </header>

      <div className="fm-analysis-plots__chart-frame" style={{ minHeight: 220 }}>
        <ScientificEChart
          ariaLabel="Gilbert damping linewidth versus resonance frequency chart"
          height={220}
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
              <em style={{ fontFamily: "var(--fm-font-symbol)" }}>α</em> ={" "}
              {formatResonanceNumber(fit.alpha, 5)}
            </span>
            <span>
              Δ<em style={{ fontFamily: "var(--fm-font-symbol)" }}>f</em>₀ ={" "}
              {formatResonanceNumber(fit.df0GHz, 3, "GHz")}
            </span>
            <span>
              TMS Amp = {formatResonanceNumber(fit.tmsAmplitudeGHz, 3, "GHz")} (RMS{" "}
              {formatResonanceNumber(fit.tmsRmsGHz, 4, "GHz")})
            </span>
          </>
        ) : (
          <span>
            <strong>ANALYTIC MODEL</strong> guide active — load a field sweep or multi-mode spectrum to extract α &amp; TMS.
          </span>
        )}
      </footer>
    </section>
  );
}
