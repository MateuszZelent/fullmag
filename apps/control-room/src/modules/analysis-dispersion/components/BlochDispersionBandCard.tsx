"use client";

import type { EChartsOption } from "echarts";
import { Box, Columns2, ExternalLink, Layers, X } from "lucide-react";
import { useCallback, useMemo, type JSX } from "react";

import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
} from "@/kernel/analysis";
import {
  evalDispersionFreqGHz,
  type DispersionRegime,
} from "@/shared/domain/analysis/magnonicsPhysics";
import {
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import {
  groupBlochDispersionBands,
  type NativeBlochDispersionPayload,
  type BlochDispersionModePoint,
} from "@/shared/domain/analysis/blochDispersionLoader";
import { escapeHtml } from "@/shared/analysis-charts/scientificChartFormatting";
import { formatBlochWavevector } from "@/shared/domain/analysis/eigenWavevector";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  formatScientificNumber,
  projectLabXYToDispersionReference,
  resolveWaveguideConfinement,
  type DispersionMaterialConfig,
} from "../dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "../dispersionStore";
import {
  jumpToBlochModeVisualization,
  syncBlochModeFieldSelection,
} from "../fourierColormap";

export interface BlochDispersionBandCardProps {
  readonly payload: NativeBlochDispersionPayload;
  readonly material?: DispersionMaterialConfig;
  readonly physicsRegime?: DispersionRegime;
  /** A derived dataset resolves its own field rather than using a native run. */
  readonly fieldSelection?: {
    readonly selected: BlochDispersionModePoint | null;
    readonly open: (mode: BlochDispersionModePoint) => void;
  };
}

/**
 * Interactive simulated Bloch/Floquet dispersion band diagram `f(k)` rendered from
 * multi-`k` (`KPath`) eigenmode datasets. Clicking any `(k, f)` branch point selects
 * that exact propagating Bloch eigenmode and provides direct `+2D`, `+3D`, `Pin B`,
 * and `Eigensolve` jump controls carrying `(sampleIndex, modeIndex, kVectorRadPerM)`.
 */
export function BlochDispersionBandCard({
  payload,
  material,
  physicsRegime = "dipolar_saddle",
  fieldSelection,
}: BlochDispersionBandCardProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const showOverlay = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const nativeSelection = useDispersionSelector((s) => s.selectedBlochMode);
  const selectedBlochMode = fieldSelection ? fieldSelection.selected : nativeSelection;
  const singleSample = payload.samples.length === 1;
  const isFdm = payload.modes[0]?.discretization === "fdm";

  const branches = useMemo(() => groupBlochDispersionBands(payload.modes), [payload.modes]);

  const activeMode = useMemo(() => {
    if (!selectedBlochMode) return null;
    return payload.modes.find((m) => m.id === selectedBlochMode.id) ?? null;
  }, [payload.modes, selectedBlochMode]);

  const analyticReferencePoints = useMemo(() => {
    if (!showOverlay || !material || material.referenceAzimuthDeg == null) return [];
    if (payload.samples.some((s) => Math.abs(s.kVectorRadPerM[2]) > 1e-3)) return [];
    const azimuth = material.referenceAzimuthDeg;
    const first = payload.samples[0];
    const last = payload.samples[payload.samples.length - 1];
    let isLongitudinalBv = false;
    if (first && last) {
      const dx = last.kVectorRadPerM[0] - first.kVectorRadPerM[0];
      const dy = last.kVectorRadPerM[1] - first.kVectorRadPerM[1];
      const dNorm = Math.hypot(dx, dy);
      if (dNorm > 0) {
        const [uPar] = projectLabXYToDispersionReference(dx / dNorm, dy / dNorm, azimuth);
        isLongitudinalBv = Math.abs(uPar) >= 0.98;
      }
    }
    const wg = resolveWaveguideConfinement(material, isLongitudinalBv ? "bv" : "de");
    const activeMat = wg.effectiveMaterial;
    const kPerp0 = wg.kPerpFundamentalRadPerUm;

    const pts: [number, number][] = [];
    for (const sample of payload.samples) {
      const [kx, ky] = sample.kVectorRadPerM;
      const [kPar, kPerp] = projectLabXYToDispersionReference(kx * 1e-6, ky * 1e-6, azimuth);
      const effKPar = isLongitudinalBv ? kPar : Math.hypot(kPar, kPerp0);
      const effKPerp = isLongitudinalBv ? Math.hypot(kPerp, kPerp0) : kPerp;
      const f = evalDispersionFreqGHz(
        effKPar,
        effKPerp,
        activeMat,
        activeMat.subbandIndex,
        physicsRegime,
      );
      if (Number.isFinite(f)) {
        pts.push([sample.kCoordRadPerUm, f]);
      }
    }
    return pts;
  }, [material, payload.samples, physicsRegime, showOverlay]);

  const waypointMarks = useMemo(() => {
    if (isFdm && !singleSample) {
      return payload.samples.filter((s) => s.label).map((s) => ({ xAxis: s.kCoordRadPerUm, name: s.label }));
    }
    if (payload.isCollinear) return [];
    const marks: { readonly xAxis: number; readonly name: string }[] = [];
    for (let i = 0; i < payload.samples.length; i++) {
      const s = payload.samples[i]!;
      const isEndpoint = i === 0 || i === payload.samples.length - 1;
      const isShortSymmetryLabel = s.label.trim().length > 0 && s.label.trim().length <= 6;
      let isCorner = false;
      if (i > 0 && i + 1 < payload.samples.length) {
        const prev = payload.samples[i - 1]!.kVectorRadPerM;
        const cur = s.kVectorRadPerM;
        const next = payload.samples[i + 1]!.kVectorRadPerM;
        const d1 = [cur[0] - prev[0], cur[1] - prev[1], cur[2] - prev[2]] as const;
        const d2 = [next[0] - cur[0], next[1] - cur[1], next[2] - cur[2]] as const;
        const n1 = Math.hypot(...d1);
        const n2 = Math.hypot(...d2);
        if (n1 > 0 && n2 > 0) {
          const cos = (d1[0] * d2[0] + d1[1] * d2[1] + d1[2] * d2[2]) / (n1 * n2);
          isCorner = cos < 0.999;
        }
      }
      if (isEndpoint || isCorner || isShortSymmetryLabel) {
        marks.push({ xAxis: s.kCoordRadPerUm, name: s.label });
      }
    }
    return marks;
  }, [isFdm, payload.isCollinear, payload.samples, singleSample]);

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => {
      const selectedId = activeMode?.id ?? null;

      const series: NonNullable<EChartsOption["series"]> = branches.map(({ label, modes, tracked }, idx) => {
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
          ...(idx === 0 && waypointMarks.length > 0
            ? {
                markLine: {
                  silent: true,
                  symbol: ["none", "none"],
                  lineStyle: { color: palette.borderSubtle, type: "dashed", width: 1 },
                  label: {
                    show: true,
                    position: "end",
                    color: palette.textSecondary,
                    fontFamily: palette.fontFamily,
                    fontSize: 10,
                    formatter: (p: { name?: string }) => p.name ?? "",
                  },
                  data: waypointMarks.map((w) => ({ xAxis: w.xAxis, name: w.name })),
                },
              }
            : {}),
          data: points.map((m) => {
            if (!m) return null;
            const isSel = m.id === selectedId;
            return {
              value: [singleSample ? m.modeIndex + 1 : m.kCoordRadPerUm, m.frequencyGHz],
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

      if (analyticReferencePoints.length >= 2) {
        (series as unknown[]).push({
          name: "Analytical model",
          type: "line",
          symbol: "none",
          silent: true,
          lineStyle: {
            width: 1.75,
            type: "dashed",
            color: palette.accent,
          },
          data: analyticReferencePoints,
        });
      }

      const legendCount = branches.length + (analyticReferencePoints.length >= 2 ? 1 : 0);
      const showLegend = !fieldSelection && legendCount > 1 && legendCount <= 8;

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
          showLegend
            ? {
                top: 2,
                right: 12,
                itemWidth: 8,
                itemHeight: 8,
                textStyle: { color: palette.textSecondary, fontFamily: palette.fontFamily, fontSize: 11 },
              }
            : undefined,
        grid: {
          left: 56,
          right: 20,
          top: (showLegend ? 34 : 12) + (waypointMarks.length > 0 ? 19 : 6),
          bottom: 42,
        },
        xAxis: {
          type: "value",
          scale: true,
          name: payload.axisLabel,
          ...(singleSample ? { minInterval: 1, min: 0, max: payload.modes.length + 1 } : {}),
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
    [activeMode?.id, analyticReferencePoints, branches, fieldSelection, payload, singleSample, waypointMarks],
  );

  const handlePointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      const branch = branches[params.seriesIndex];
      const sampleIndex = payload.samples[params.dataIndex]?.sampleIndex;
      const mode = branch?.tracked
        ? branch.modes.find((point) => point.sampleIndex === sampleIndex)
        : branch?.modes[params.dataIndex];
      if (!mode) return;
      if (fieldSelection) {
        fieldSelection.open(mode);
        return;
      }
      dispersionModuleStore.setSelectedBlochMode(mode);
      syncBlochModeFieldSelection(mode, analysisContext);
    },
    [analysisContext, branches, fieldSelection, payload.samples],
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
          <h3>{singleSample ? "Eigenfrequencies at Γ" : "Dispersion Relation f(k)"}</h3>
          <Badge variant="accent">{isFdm ? "FDM Bloch" : "SIMULATED FEM BLOCH"}</Badge>
          <Badge variant="secondary">{payload.modes.length} modes</Badge>
          <Badge variant="secondary">
            {isFdm
              ? payload.samples.filter((sample) => sample.label).map((sample) => sample.label).join(" – ")
              : `Bloch / Floquet KPath — ${payload.samples.length} k-points`}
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

      {activeMode && !fieldSelection ? (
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
        {fieldSelection ? (
          <>
            <span>{singleSample ? "Γ · k = 0" : `${payload.branchCount} tracked branches · ${payload.samples.length} k-points`}</span>
            <span>Select a point to view its amplitude or phase.</span>
          </>
        ) : (
          <>
            <span>
              {payload.branchTracking === "tracked" ? "Tracked branches" : "Tracked branch IDs"}: <strong>{payload.branchCount}</strong>
              {payload.branchTracking && payload.branchTracking !== "tracked" ? " · untracked points are not connected" : ""} · {payload.axisLabel} ∈ [
              {formatScientificNumber(payload.kMinRadPerUm, 1)},{" "}
              {formatScientificNumber(payload.kMaxRadPerUm, 1)}] · f ∈ [
              {formatScientificNumber(payload.fMinGHz, 2)},{" "}
              {formatScientificNumber(payload.fMaxGHz, 2)}] GHz
            </span>
            <span>{payload.branchTracking === "tracked" ? "Click any (k, f) Bloch mode to inspect its propagating 2D/3D spatial profile" : "Click an isolated (k, f) point; no physical branch tracking is recorded"}</span>
          </>
        )}
      </footer>
    </section>
  );
}
