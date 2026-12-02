"use client";

import { useCallback, type JSX } from "react";
import type { EChartsOption } from "echarts";

import { analysisContextStore } from "@/kernel/analysis";
import {
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import type { DispersionPathKind } from "@/shared/domain/analysis/magnonicsPhysics";
import { Badge } from "@/shared/ui/Badge";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";
import {
  formatScientificNumber,
  handleDispersionPointPick,
  type ResolvedDispersionBundle,
} from "../dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "../dispersionStore";

export interface Dispersion1DCutCardProps {
  readonly bundle: ResolvedDispersionBundle;
}

const PATH_OPTIONS: readonly { label: string; value: DispersionPathKind }[] = [
  { label: "DE ⊥ H", value: "de" },
  { label: "BV ∥ H", value: "bv" },
  { label: "θ_k", value: "angle" },
  { label: "Γ→X→M→Γ", value: "bz" },
];

/**
 * 1D Dispersion Cut f(k) + Twin |v_g(k)| (km/s) + S(k, f) simulated ridge/weight overlay.
 * Consumes `DerivedDataset` (`dsf_1d` / `dsf_3d` / `dispersion_2d_ifc`) from `derivedDatasetRegistry`
 * and guarantees smooth one-sided DE |v_g(k)| across k = 0 (no downward cusp dip).
 */
export function Dispersion1DCutCard({ bundle }: Dispersion1DCutCardProps): JSX.Element {
  const pathKind = useDispersionSelector((s) => s.pathKind);
  const angleDeg = useDispersionSelector((s) => s.angleDeg);
  const showPssw = useDispersionSelector((s) => s.showPssw);

  const path = bundle.path1D;

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => {
      const accentMauve = palette.series[4] ?? palette.accent;
      const tealTone = palette.series[1] ?? palette.live;
      const skyTone = palette.series[7] ?? palette.info;
      const peachTone = palette.series[3] ?? palette.warning;

      const fSeriesData = path.k.map((kVal, idx) => [kVal, path.fGHz[idx] ?? 0]);
      const vgSeriesData = path.k.map((kVal, idx) => [kVal, path.vgKmPerS[idx] ?? 0]);

      const series: NonNullable<EChartsOption["series"]> = [
        {
          name: bundle.isAnalyticModel ? "f(k) [ANALYTIC MODEL]" : "f(k) [Sim]",
          type: "line",
          yAxisIndex: 0,
          showSymbol: false,
          smooth: false,
          data: fSeriesData,
          lineStyle: { color: accentMauve, width: 2 },
          itemStyle: { color: accentMauve },
        },
        {
          name: "|v_g(k)| (km/s)",
          type: "line",
          yAxisIndex: 1,
          showSymbol: false,
          smooth: false,
          data: vgSeriesData,
          lineStyle: { color: tealTone, width: 1.5, type: "dashed" },
          itemStyle: { color: tealTone },
        },
      ];

      if (showPssw && path.psswFGHz) {
        series.push({
          name: "PSSW n=1",
          type: "line",
          yAxisIndex: 0,
          showSymbol: false,
          data: path.k.map((kVal, idx) => [kVal, path.psswFGHz?.[idx] ?? 0]),
          lineStyle: { color: skyTone, width: 1.4, type: "dotted" },
          itemStyle: { color: skyTone },
        });
      }

      if (bundle.simulated1DPoints.length > 0) {
        series.push({
          name: "S(k, f) Sim Ridge",
          type: "scatter",
          yAxisIndex: 0,
          symbolSize: 6,
          data: bundle.simulated1DPoints.map((pt) => [pt.kCoordRadPerUm, pt.freqGHz]),
          itemStyle: { color: peachTone },
        });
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
        grid: { left: 54, right: 56, top: 32, bottom: 38 },
        xAxis: {
          type: "value",
          name: pathKind === "bz" ? "Path s (rad/μm)" : "k (rad/μm)",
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
            name: "f (GHz)",
            nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
            axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
            axisLine: { show: true, lineStyle: { color: palette.borderControl } },
            splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
          },
          {
            type: "value",
            name: "|v_g| (km/s)",
            nameTextStyle: { color: tealTone, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
            axisLabel: { color: tealTone, fontFamily: palette.fontFamily, fontSize: 11 },
            axisLine: { show: true, lineStyle: { color: tealTone } },
            splitLine: { show: false },
          },
        ],
        series,
      };
    },
    [bundle.isAnalyticModel, bundle.simulated1DPoints, path, pathKind, showPssw],
  );

  const handlePointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      const idx = params.dataIndex;
      const kz = path.kzRadPerUm[idx];
      const ky = path.kyRadPerUm[idx];
      if (kz === undefined || ky === undefined) return;
      const picked = handleDispersionPointPick(kz, ky, bundle, analysisContextStore);
      dispersionModuleStore.setSelectedPoint(picked.selectedPoint);
    },
    [bundle, path],
  );

  // Compute peak |v_g| and L_dec via indexed loop (zero Math.max spread!)
  let maxVg = 0;
  let maxLdec = 0;
  for (let i = 0; i < path.vgKmPerS.length; i++) {
    const vg = path.vgKmPerS[i] ?? 0;
    const ld = path.lDecUm[i] ?? 0;
    if (vg > maxVg) maxVg = vg;
    if (ld > maxLdec) maxLdec = ld;
  }

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="1D Dispersion Cut and Group Velocity"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header className="fm-analysis-plots__header">
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0 }}>
          <h3>
            1D Cut{" "}
            <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic" }}>
              f(k) &amp; |v_g(k)|
            </span>
          </h3>
          {bundle.simulated1DHeatmap && (
            <Badge variant="accent">S(k, f): {bundle.simulated1DHeatmap.label}</Badge>
          )}
          {bundle.isAnalyticModel && <Badge variant="warning">ANALYTIC MODEL</Badge>}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
          <SegmentedControl
            aria-label="1D dispersion cut path"
            options={PATH_OPTIONS}
            value={pathKind}
            onValueChange={(next) => dispersionModuleStore.patchState({ pathKind: next })}
          />
          {pathKind === "angle" && (
            <div style={{ display: "inline-flex", alignItems: "center", gap: "var(--fm-space-2)", minWidth: 130 }}>
              <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic", fontSize: "var(--fm-font-size-xs)" }}>
                θ_k
              </span>
              <Slider
                aria-label="Propagation angle theta_k"
                min={0}
                max={90}
                step={1}
                value={[angleDeg]}
                onValueChange={(vals) => {
                  const v = vals[0];
                  if (v !== undefined) dispersionModuleStore.patchState({ angleDeg: v });
                }}
              />
              <span style={{ fontSize: "var(--fm-font-size-xs)", fontVariantNumeric: "tabular-nums" }}>
                {formatScientificNumber(angleDeg, 0, "°")}
              </span>
            </div>
          )}
        </div>
      </header>

      <div className="fm-analysis-plots__chart-frame" style={{ minHeight: 220 }}>
        <ScientificEChart
          ariaLabel="1D dispersion relation f(k) and group velocity |v_g(k)| chart"
          height={220}
          optionBuilder={optionBuilder}
          onPointSelect={handlePointSelect}
        />
      </div>

      <footer
        className="fm-analysis-plots__physical-context"
        style={{ fontVariantNumeric: "tabular-nums" }}
      >
        <span>
          Peak |<em style={{ fontFamily: "var(--fm-font-symbol)" }}>v</em>_g|:{" "}
          {formatScientificNumber(maxVg, 2, "km/s")}
        </span>
        <span>
          Max <em style={{ fontFamily: "var(--fm-font-symbol)" }}>L</em>_dec:{" "}
          {formatScientificNumber(maxLdec, 2, "μm")}
        </span>
        <span>
          Marks: {path.highSymmetryLabels.map((m) => m.label).join(" · ")}
        </span>
      </footer>
    </section>
  );
}
