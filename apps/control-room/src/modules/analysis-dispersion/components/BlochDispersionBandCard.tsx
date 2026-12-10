"use client";

import type { EChartsOption } from "echarts";
import { Box, Columns2, ExternalLink, Layers, X } from "lucide-react";
import { useCallback, useMemo, type JSX } from "react";

import { useAnalysisContextStore } from "@/kernel/analysis";
import {
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import {
  groupBlochDispersionBands,
  type NativeBlochDispersionPayload,
} from "@/shared/domain/analysis/blochDispersionLoader";
import { escapeHtml } from "@/shared/analysis-charts/scientificChartFormatting";
import { formatBlochWavevector } from "@/shared/domain/analysis/eigenWavevector";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { formatScientificNumber } from "../dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "../dispersionStore";
import {
  jumpToBlochModeVisualization,
  syncBlochModeFieldSelection,
} from "../fourierColormap";

export interface BlochDispersionBandCardProps {
  readonly payload: NativeBlochDispersionPayload;
}

/**
 * Interactive simulated Bloch/Floquet dispersion band diagram `f(k)` rendered from
 * multi-`k` (`KPath`) eigenmode datasets. Clicking any `(k, f)` branch point selects
 * that exact propagating Bloch eigenmode and provides direct `+2D`, `+3D`, `Pin B`,
 * and `Eigensolve` jump controls carrying `(sampleIndex, modeIndex, kVectorRadPerM)`.
 */
export function BlochDispersionBandCard({
  payload,
}: BlochDispersionBandCardProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const selectedBlochMode = useDispersionSelector((s) => s.selectedBlochMode);

  const branches = useMemo(() => groupBlochDispersionBands(payload.modes), [payload.modes]);

  const activeMode = useMemo(() => {
    if (!selectedBlochMode) return null;
    return payload.modes.find((m) => m.id === selectedBlochMode.id) ?? null;
  }, [payload.modes, selectedBlochMode]);

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => {
      const selectedId = activeMode?.id ?? null;
      const useCategoryAxis = !payload.isCollinear;
      const xLabels = payload.samples.map((s) => s.label);
      const samplePosByIndex = new Map<number, number>();
      payload.samples.forEach((s, idx) => samplePosByIndex.set(s.sampleIndex, idx));

      const series = branches.map(({ label, modes, tracked }, idx) => {
        const color = palette.series[idx % palette.series.length] ?? palette.accent;
        const pointAtSample = new Map(modes.map((mode) => [mode.sampleIndex, mode]));
        const points = tracked
          ? payload.samples.map((sample) => pointAtSample.get(sample.sampleIndex) ?? null)
          : modes;
        return {
          name: label,
          type: tracked ? "line" as const : "scatter" as const,
          symbol: "circle",
          connectNulls: false,
          lineStyle: { width: tracked ? 1.75 : 0, color },
          itemStyle: { color },
          data: points.map((m) => {
            if (!m) return null;
            const isSel = m.id === selectedId;
            const xVal = useCategoryAxis
              ? (samplePosByIndex.get(m.sampleIndex) ?? 0)
              : m.kCoordRadPerUm;
            return {
              value: [xVal, m.frequencyGHz],
              modeId: m.id,
              symbolSize: isSel ? 12 : 7,
              itemStyle: {
                color: isSel ? palette.danger : color,
                borderColor: palette.panelBackground,
                borderWidth: isSel ? 2 : 1,
              },
            };
          }),
        };
      });

      return {
        animation: false,
        backgroundColor: "transparent",
        tooltip: {
          trigger: "item",
          backgroundColor: palette.tooltipBackground,
          borderColor: palette.borderControl,
          borderWidth: 1,
          textStyle: { color: palette.textPrimary, fontFamily: palette.fontFamily, fontSize: 11 },
          formatter: (raw: unknown) => {
            const p = raw as { data?: { modeId?: string } };
            const m = payload.modes.find((entry) => entry.id === p?.data?.modeId);
            if (!m) return "";
            const kTxt = formatBlochWavevector(m.kVectorRadPerM, {
              sampleLabel: m.sampleLabel,
              compact: false,
            });
            return [
              `<strong>${escapeHtml(m.label)}</strong>`,
              `f = ${formatScientificNumber(m.frequencyGHz, 3, "GHz")}`,
              escapeHtml(kTxt),
              m.hasSpatialVector ? "Click to inspect 2D/3D Bloch mode" : "Spectrum only",
            ].join("<br/>");
          },
        },
        legend:
          branches.length > 1 && branches.length <= 8
            ? {
                top: 2,
                right: 12,
                itemWidth: 8,
                itemHeight: 8,
                textStyle: { color: palette.textSecondary, fontFamily: palette.fontFamily, fontSize: 11 },
              }
            : undefined,
        grid: { left: 56, right: 20, top: branches.length > 1 && branches.length <= 8 ? 34 : 20, bottom: 42 },
        xAxis: useCategoryAxis
          ? {
              type: "category",
              data: xLabels,
              name: "Bloch wavevector k",
              nameLocation: "middle",
              nameGap: 26,
              nameTextStyle: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
              axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
              axisLine: { lineStyle: { color: palette.borderControl } },
            }
          : {
              type: "value",
              scale: true,
              name: payload.axisLabel,
              nameLocation: "middle",
              nameGap: 26,
              nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
              axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
              axisLine: { lineStyle: { color: palette.borderControl } },
              splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
            },
        yAxis: {
          type: "value",
          scale: true,
          name: "f (GHz)",
          nameLocation: "middle",
          nameGap: 38,
          nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
          axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
          splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
        },
        series,
      };
    },
    [activeMode?.id, branches, payload],
  );

  const handlePointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      const branch = branches[params.seriesIndex];
      const sampleIndex = payload.samples[params.dataIndex]?.sampleIndex;
      const mode = branch?.tracked
        ? branch.modes.find((point) => point.sampleIndex === sampleIndex)
        : branch?.modes[params.dataIndex];
      if (!mode) return;
      dispersionModuleStore.setSelectedBlochMode(mode);
      syncBlochModeFieldSelection(mode, analysisContext);
    },
    [analysisContext, branches, payload.samples],
  );

  const activeKFull = activeMode
    ? formatBlochWavevector(activeMode.kVectorRadPerM, {
        sampleLabel: activeMode.sampleLabel,
        compact: false,
      })
    : null;

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="Simulated Bloch Dispersion f(k)"
      data-slot="bloch-dispersion-band-card"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header
        className="fm-analysis-plots__header"
        style={{ flexWrap: "wrap", gap: "var(--fm-space-2)" }}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: "var(--fm-space-2)",
            minInlineSize: 0,
            flexWrap: "wrap",
          }}
        >
          <h3>Dispersion Relation f(k)</h3>
          <Badge variant="accent">SIMULATED FEM BLOCH</Badge>
          <Badge variant="secondary">{payload.modes.length} modes</Badge>
          <Badge variant="secondary">
            Bloch / Floquet KPath — {payload.samples.length} k-points
          </Badge>
        </div>
      </header>

      <div style={{ padding: "var(--fm-space-2) var(--fm-space-3)", minInlineSize: 0 }}>
        <ScientificEChart
          ariaLabel="Simulated Bloch Dispersion f(k)"
          height={300}
          onPointSelect={handlePointSelect}
          optionBuilder={optionBuilder}
        />
      </div>

      {activeMode ? (
        <div
          data-slot="bloch-mode-action-bar"
          style={{
            display: "flex",
            flexWrap: "wrap",
            alignItems: "center",
            justifyContent: "space-between",
            gap: "var(--fm-space-2)",
            padding: "var(--fm-space-2) var(--fm-space-3)",
            borderTop: "1px solid var(--fm-border-subtle)",
            background: "var(--fm-bg-surface)",
            fontSize: "var(--fm-font-size-xs)",
            fontVariantNumeric: "tabular-nums",
          }}
        >
          <div
            style={{
              display: "flex",
              flexWrap: "wrap",
              alignItems: "center",
              gap: "var(--fm-space-2)",
              minInlineSize: 0,
            }}
          >
            <Badge variant="accent">{activeMode.label}</Badge>
            <strong>{formatScientificNumber(activeMode.frequencyGHz, 3, "GHz")}</strong>
            <span style={{ color: "var(--fm-text-secondary)" }}>{activeKFull}</span>
            {activeMode.hasSpatialVector ? (
              <Badge variant="success">3D Field Ready</Badge>
            ) : (
              <Badge variant="warning">Spectrum only</Badge>
            )}
          </div>

          <div
            style={{
              display: "flex",
              flexWrap: "wrap",
              alignItems: "center",
              gap: "var(--fm-space-1)",
            }}
          >
            <Button
              disabled={!activeMode.hasSpatialVector}
              onClick={() =>
                jumpToBlochModeVisualization(activeMode, "split-2d", analysisContext)
              }
              size="sm"
              title="Open selected Bloch mode in 2D split beside dispersion"
              variant="primary"
            >
              <Layers aria-hidden="true" size={12} />
              <span>+2D</span>
            </Button>
            <Button
              disabled={!activeMode.hasSpatialVector}
              onClick={() =>
                jumpToBlochModeVisualization(activeMode, "split-3d", analysisContext)
              }
              size="sm"
              title="Open selected Bloch mode in 3D split beside dispersion"
              variant="secondary"
            >
              <Box aria-hidden="true" size={12} />
              <span>+3D</span>
            </Button>
            <Button
              disabled={!activeMode.hasSpatialVector}
              onClick={() =>
                jumpToBlochModeVisualization(activeMode, "pin-b", analysisContext)
              }
              size="sm"
              title="Pin as Mode B for side-by-side A/B comparison"
              variant="secondary"
            >
              <Columns2 aria-hidden="true" size={12} />
              <span>Pin B</span>
            </Button>
            <Button
              onClick={() =>
                jumpToBlochModeVisualization(activeMode, "eigensolve", analysisContext)
              }
              size="sm"
              title="Jump to this Bloch mode in Eigensolve workbench"
              variant="ghost"
            >
              <ExternalLink aria-hidden="true" size={12} />
              <span>Eigensolve</span>
            </Button>
            <Button
              aria-label="Clear selected Bloch mode"
              onClick={() => dispersionModuleStore.setSelectedBlochMode(null)}
              size="sm"
              title="Clear selected Bloch mode"
              variant="ghost"
            >
              <X aria-hidden="true" size={12} />
            </Button>
          </div>
        </div>
      ) : null}

      <footer
        className="fm-analysis-plots__physical-context"
        style={{ fontVariantNumeric: "tabular-nums", justifyContent: "space-between" }}
      >
        <span>
          {payload.branchTracking === "tracked" ? "Tracked branches" : "Tracked branch IDs"}: <strong>{payload.branchCount}</strong>
          {payload.branchTracking && payload.branchTracking !== "tracked" ? " · untracked points are not connected" : ""} · {payload.axisLabel} ∈ [
          {formatScientificNumber(payload.kMinRadPerUm, 1)},{" "}
          {formatScientificNumber(payload.kMaxRadPerUm, 1)}] · f ∈ [
          {formatScientificNumber(payload.fMinGHz, 2)},{" "}
          {formatScientificNumber(payload.fMaxGHz, 2)}] GHz
        </span>
        <span>{payload.branchTracking === "tracked" ? "Click any (k, f) Bloch mode to inspect its propagating 2D/3D spatial profile" : "Click an isolated (k, f) point; no physical branch tracking is recorded"}</span>
      </footer>
    </section>
  );
}
