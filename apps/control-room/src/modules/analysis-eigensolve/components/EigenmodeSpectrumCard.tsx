"use client";

import type { EChartsOption } from "echarts";
import { useCallback, useContext, useMemo, useState, type JSX } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import { analysisContextStore } from "@/kernel/analysis";
import {
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import {
  formatModeWavevectorBadge,
  formatSignedWavevectorScalar,
} from "@/shared/domain/analysis/eigenWavevector";
import { Badge } from "@/shared/ui/Badge";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import {
  buildModeVectorCacheKey,
  type BoundedModeLruLoader,
} from "../bulkModeLoader";
import {
  buildEigenDispersionChartData,
  buildQualitativeFmrEnvelope,
  formatEigenNumber,
  getReportedModeEtaCoverage,
  getReportedModeEtaForPlot,
  selectEigenModeIntoContext,
  type EigenModeEntry,
  type EigenModeLinewidthProvenance,
  type ResolvedEigensolveBundle,
} from "../eigensolveModel";
import { eigensolveModuleStore } from "../eigensolveStore";
import { blochOrderKey, buildBdmmPlotPoints, buildFemBdmmPlotPoints, type BdmmWeight, type BdmmZones } from "../bdmmDispersion";

export interface EigenmodeSpectrumCardProps {
  readonly bundle: ResolvedEigensolveBundle;
  readonly loader?: BoundedModeLruLoader;
  readonly ownerScopeKey?: string | null;
  readonly onSelectMode?: (mode: EigenModeEntry) => void;
}

type SpectrumChartView = "spectrum" | "components" | "ladder" | "dispersion" | "fourier_k" | "bdmm" | "fem_bdmm";

function formatSci(val: number | null | undefined): string {
  if (val == null || !Number.isFinite(val)) return "—";
  if (val === 0) return "0";
  return Math.abs(val) < 1e-3 || Math.abs(val) >= 1e4 ? val.toExponential(1) : val.toFixed(3);
}

function linewidthProvenanceLabel(source: EigenModeLinewidthProvenance | undefined): string {
  switch (source) {
    case "solver_reported":
      return "solver-reported";
    case "complex_eigenfrequency":
      return "from Im(f)";
    case "effective_damping":
      return "from effective damping";
    case "gilbert_estimate":
      return "Gilbert-model estimate";
    default:
      return "unavailable";
  }
}

/**
 * Interactive Eigenmode Spectrum & Dispersion card for `analysis.eigensolve`.
 *
 * Explicitly labels whether the eigensolve computed a uniform `k = 0 (Γ · FMR)`
 * spectrum, Bloch dispersion `f(k)`, a fixed non-zero `k` point, or a finite
 * non-periodic spectrum. Clicking any peak/mode selects it into the 2D/3D
 * spatial viewer immediately.
 */
export function EigenmodeSpectrumCard({
  bundle,
  ownerScopeKey = null,
  onSelectMode,
}: EigenmodeSpectrumCardProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const analysisContext = kernel?.analysisContext ?? analysisContextStore;
  const { spectrumContext, modes, selectedMode } = bundle;

  const effectiveOwnerScopeKey =
    ownerScopeKey ??
    (bundle.cacheScope.sourceId ||
    bundle.cacheScope.apiBaseUrl ||
    bundle.cacheScope.sessionId ||
    bundle.cacheScope.sessionScopeKey ||
    kernelApi
      ? buildModeVectorCacheKey(bundle.cacheScope.sourceId ?? "__workspace__", {
          apiBaseUrl: bundle.cacheScope.apiBaseUrl ?? kernelApi?.getBaseUrl() ?? null,
          sessionId: bundle.cacheScope.sessionId ?? kernelApi?.getActiveSessionId() ?? null,
          sessionScopeKey:
            bundle.cacheScope.sessionScopeKey ?? kernelApi?.getSessionScopeKey() ?? null,
          sourceId: bundle.cacheScope.sourceId ?? null,
          runId: bundle.cacheScope.runId ?? null,
          folderPath: bundle.cacheScope.folderPath ?? null,
          projectId: bundle.cacheScope.projectId ?? null,
        })
      : null);

  const isDispersion = spectrumContext.kind === "dispersion";
  const isFmrSpectrum = spectrumContext.kind === "k0_fmr" || spectrumContext.kind === "finite_fmr";
  const hasFourierK = !isDispersion && spectrumContext.hasFourierProjection;
  const etaCoverage = useMemo(() => getReportedModeEtaCoverage(modes), [modes]);
  const hasEta = etaCoverage.reported > 0;
  const hasComp = spectrumContext.hasComponentParticipation;
  const hasBdmm = useMemo(() => modes.some((mode) => Boolean(mode.bdmmHarmonics?.length)), [modes]);
  const hasFemBdmm = useMemo(() => modes.some((mode) => Boolean(mode.femBdmmHarmonics?.length)), [modes]);

  const [userView, setUserView] = useState<SpectrumChartView | null>(null);
  const [bdmmWeight, setBdmmWeight] = useState<BdmmWeight>("coherent");
  const [bdmmZones, setBdmmZones] = useState<BdmmZones>("three");
  const [femBdmmOrder, setFemBdmmOrder] = useState("0,0,0");
  const bdmmData = useMemo(
    () =>
      hasBdmm
        ? buildBdmmPlotPoints(modes, bdmmWeight, 20000, bdmmZones)
        : { points: [], total: 0, axisLabel: "kₓ (rad/μm)" as const },
    [hasBdmm, modes, bdmmWeight, bdmmZones],
  );
  const femBdmmData = useMemo(() => {
    if (!hasFemBdmm) return { orders: [], points: [], total: 0 };
    const data = buildFemBdmmPlotPoints(modes, femBdmmOrder);
    return data.orders.some((order) => blochOrderKey(order) === femBdmmOrder)
      ? data : buildFemBdmmPlotPoints(modes, "0,0,0");
  }, [hasFemBdmm, modes, femBdmmOrder]);
  const displayedFemBdmmOrder = femBdmmData.orders.some((order) => blochOrderKey(order) === femBdmmOrder)
    ? femBdmmOrder : "0,0,0";

  const effectiveView: SpectrumChartView = useMemo(() => {
    if (hasFemBdmm) return userView === "spectrum" || userView === "dispersion" ? userView : "fem_bdmm";
    if (hasBdmm) return userView === "spectrum" || userView === "dispersion" ? userView : "bdmm";
    if (isDispersion) {
      if (userView === "spectrum" || userView === "dispersion") return userView;
      return "dispersion";
    }
    if (userView === "fourier_k" && hasFourierK) return "fourier_k";
    if (userView === "ladder") return "ladder";
    if (userView === "components" && hasComp) return "components";
    if (userView === "spectrum") return "spectrum";
    if (hasFourierK) return "fourier_k";
    return hasEta ? "spectrum" : hasComp ? "components" : "spectrum";
  }, [hasBdmm, hasFemBdmm, hasComp, hasEta, hasFourierK, isDispersion, userView]);

  const viewOptions = useMemo<{ label: string; value: SpectrumChartView }[]>(() => {
    if (hasFemBdmm) return [
      { label: "Bloch projection", value: "fem_bdmm" },
      { label: "Dispersion f(k)", value: "dispersion" },
      { label: "Spectrum", value: "spectrum" },
    ];
    if (hasBdmm) return [
      { label: "Unfolded BDMM", value: "bdmm" },
      { label: "Dispersion f(k)", value: "dispersion" },
      { label: "Spectrum", value: "spectrum" },
    ];
    if (isDispersion) {
      return [
        { label: "Dispersion f(k)", value: "dispersion" },
        { label: "Spectrum", value: "spectrum" },
      ];
    }
    const base: { label: string; value: SpectrumChartView }[] = [];
    if (hasFourierK) {
      base.push({ label: "FT f(k*)", value: "fourier_k" });
    }
    if (hasEta && hasComp) {
      base.push(
      { label: "Reported η", value: "spectrum" },
        { label: "Components", value: "components" },
        { label: "Ladder", value: "ladder" },
      );
      return base;
    }
    if (hasComp) {
      base.push(
        { label: "Spectrum", value: "components" },
        { label: "Ladder", value: "ladder" },
      );
      return base;
    }
    base.push(
      { label: "Spectrum", value: "spectrum" },
      { label: "Ladder", value: "ladder" },
    );
    return base;
  }, [hasBdmm, hasFemBdmm, hasComp, hasEta, hasFourierK, isDispersion]);

  const freqOrderedModes = useMemo(
    () =>
      [...modes].sort(
        (a, b) => a.frequencyGHz - b.frequencyGHz || a.modeIndex - b.modeIndex,
      ),
    [modes],
  );

  const fourierOrderedModes = useMemo(
    () =>
      freqOrderedModes.filter(
        (m) => m.fourierPeak != null && Number.isFinite(m.fourierPeak.peakKRadPerUm),
      ),
    [freqOrderedModes],
  );

  const modalEnvelope = useMemo(
    () => (isFmrSpectrum ? buildQualitativeFmrEnvelope(freqOrderedModes) : null),
    [freqOrderedModes, isFmrSpectrum],
  );

  const selectMode = useCallback(
    (mode: EigenModeEntry | undefined) => {
      if (!mode) return;
      if (onSelectMode) {
        onSelectMode(mode);
      } else {
        eigensolveModuleStore.setSelectedModeForOwner(effectiveOwnerScopeKey, mode.id);
        selectEigenModeIntoContext(mode, analysisContext);
      }
    },
    [analysisContext, effectiveOwnerScopeKey, onSelectMode],
  );

  const dispersionChartData = useMemo(
    () => buildEigenDispersionChartData(modes, spectrumContext.kPoints),
    [modes, spectrumContext.kPoints],
  );
  const dispersionIndexMap = useMemo(
    () => dispersionChartData.branches.map((branch) => branch.points.map((point) => point.mode)),
    [dispersionChartData],
  );

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => {
      const selectedId = selectedMode?.id ?? null;

      if (freqOrderedModes.length === 0) {
        return {
          animation: false,
          backgroundColor: "transparent",
        };
      }

      if (effectiveView === "fem_bdmm") {
        return {
          animation: false,
          backgroundColor: "transparent",
          grid: { left: 54, right: 18, top: 20, bottom: 42 },
          tooltip: {
            trigger: "item",
            backgroundColor: palette.tooltipBackground,
            borderColor: palette.borderControl,
            textStyle: { color: palette.textPrimary },
            formatter: (raw: unknown) => {
              const p = raw as { dataIndex?: number };
              const point = p.dataIndex == null ? undefined : femBdmmData.points[p.dataIndex];
              if (!point) return "";
              const formatK = (v: readonly number[]) => v.map((n) => (n * 1e-6).toFixed(3)).join(", ");
              return `Order (${blochOrderKey(point.harmonic.orders)})<br/>s = ${point.pathRadPerUm.toFixed(3)} rad/μm` +
                `<br/>q = (${point.q ? formatK(point.q) : "unavailable"}) rad/μm` +
                `<br/>q + G = (${formatK(point.harmonic.kRadPerM)}) rad/μm` +
                `<br/>f = ${point.frequencyGHz.toFixed(3)} GHz<br/>x/y/z = ${point.harmonic.weights.map((v) => v.toPrecision(3)).join(" / ")}`;
            },
          },
          xAxis: {
            type: "value", name: "Path distance s (rad/μm)", nameLocation: "middle", nameGap: 25,
            axisLabel: { color: palette.textMuted },
            axisLine: { lineStyle: { color: palette.borderControl } },
            splitLine: { lineStyle: { color: palette.borderSubtle, type: "dashed" } },
          },
          yAxis: {
            type: "value", name: "f (GHz)", nameLocation: "middle", nameGap: 36,
            axisLabel: { color: palette.textMuted },
            splitLine: { lineStyle: { color: palette.borderSubtle, type: "dashed" } },
          },
          series: [{
            name: "Bloch projection", type: "scatter", symbolSize: 6,
            data: femBdmmData.points.map((point) => ({
              value: [point.pathRadPerUm, point.frequencyGHz], itemStyle: { color: point.color },
              symbolSize: point.modeId === selectedId ? 10 : 6,
            })),
          }],
        };
      }

      if (effectiveView === "bdmm") {
        return {
          animation: false,
          backgroundColor: "transparent",
          grid: { left: 54, right: 18, top: 20, bottom: 42 },
          tooltip: {
            trigger: "item",
            backgroundColor: palette.tooltipBackground,
            borderColor: palette.borderControl,
            textStyle: { color: palette.textPrimary },
            formatter: (raw: unknown) => {
              const p = raw as { dataIndex?: number };
              const point = p.dataIndex == null ? undefined : bdmmData.points[p.dataIndex];
              if (!point) return "";
              return `${point.bandIndex !== undefined ? `Band ${point.bandIndex} · ` : ""}Order ${point.order}<br/>kₓ = ${point.kRadPerUm.toFixed(3)}, kᵧ = ${point.kyRadPerUm.toFixed(3)} rad/μm<br/>f = ${point.frequencyGHz.toFixed(3)} GHz<br/>x/y/z = ${point.xyz.map((v) => v.toPrecision(3)).join(" / ")}`;
            },
          },
          xAxis: {
            type: "value", name: bdmmData.axisLabel, nameLocation: "middle", nameGap: 25,
            axisLabel: { color: palette.textMuted },
            axisLine: { lineStyle: { color: palette.borderControl } },
            splitLine: { lineStyle: { color: palette.borderSubtle, type: "dashed" } },
          },
          yAxis: {
            type: "value", name: "f (GHz)", nameLocation: "middle", nameGap: 36,
            axisLabel: { color: palette.textMuted },
            splitLine: { lineStyle: { color: palette.borderSubtle, type: "dashed" } },
          },
          series: [{
            name: "Fourier harmonics", type: "scatter", symbolSize: 6,
            data: bdmmData.points.map((point) => ({
              value: [point.kRadPerUm, point.frequencyGHz], itemStyle: { color: point.color },
              symbolSize: point.modeId === selectedId ? 10 : 6,
            })),
          }],
        };
      }

      if (effectiveView === "fourier_k" && fourierOrderedModes.length > 0) {
        const axisLabel = spectrumContext.fourierAxisLabel ?? "k_x";
        let minK = Number.POSITIVE_INFINITY;
        let maxK = Number.NEGATIVE_INFINITY;
        for (const m of fourierOrderedModes) {
          const pk = m.fourierPeak!.peakKRadPerUm;
          if (pk < minK) minK = pk;
          if (pk > maxK) maxK = pk;
        }
        const kSpan = Math.max(2, maxK - minK);
        const kPad = Math.max(1, kSpan * 0.08);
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
              const p = raw as { dataIndex?: number };
              const m =
                typeof p?.dataIndex === "number" ? fourierOrderedModes[p.dataIndex] : undefined;
              if (!m || !m.fourierPeak) return "";
              const pk = m.fourierPeak;
              const lines = [
                `<strong>${m.label}</strong>`,
                `f = ${formatEigenNumber(m.frequencyGHz, 3, "GHz")}`,
                `FT ${pk.axisLabel}* = ${formatSignedWavevectorScalar(pk.peakKRadPerUm, 2)} rad/μm (k = 0 mode)`,
              ];
              if (pk.isStandingMirrorPair && pk.secondaryPeakKRadPerUm != null) {
                lines.push(
                  `Mirror peak: ${formatSignedWavevectorScalar(pk.secondaryPeakKRadPerUm, 2)} rad/μm (standing pair)`,
                );
              }
              if (Number.isFinite(m.eta)) {
                lines.push(`Reported modal η<sub>ν</sub> = ${formatEigenNumber(m.eta, 3)}`);
              }
              return lines.join("<br/>");
            },
          },
          grid: { left: 54, right: 18, top: 20, bottom: 38 },
          xAxis: {
            type: "value",
            min: Math.floor(minK - kPad),
            max: Math.ceil(maxK + kPad),
            name: `FT peak ${axisLabel}* (rad/μm)`,
            nameLocation: "middle",
            nameGap: 24,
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
            nameGap: 36,
            nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
            axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
            splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
          },
          series: [
            {
              name: "FT mode peaks",
              type: "scatter",
              z: 6,
              markLine: {
                silent: true,
                symbol: "none",
                lineStyle: { color: palette.borderControl, type: "dashed", width: 1 },
                label: { show: false },
                data: [{ xAxis: 0 }],
              },
              data: fourierOrderedModes.map((m) => {
                const isSel = m.id === selectedId;
                return {
                  value: [m.fourierPeak!.peakKRadPerUm, m.frequencyGHz],
                  symbolSize: isSel ? 12 : 7,
                  itemStyle: {
                    color: isSel ? palette.danger : palette.accent,
                    borderColor: palette.panelBackground,
                    borderWidth: isSel ? 2 : 1,
                  },
                };
              }),
            },
          ],
        };
      }

      if (effectiveView === "dispersion") {
        const kPoints = spectrumContext.kPoints;
        const xLabels = kPoints.map((pt) => pt.label);
        const series = dispersionChartData.branches.map((branch, bIdx) => {
          const color = palette.series[bIdx % palette.series.length] ?? palette.accent;
          return {
            name: `Branch ${branch.branchId}`,
            type: "line" as const,
            symbol: "circle",
            symbolSize: (value: unknown) => {
              const rec = value as { modeId?: string } | null;
              return rec?.modeId === selectedId ? 10 : 6;
            },
            lineStyle: { width: 1.5, color },
            itemStyle: { color },
            data: branch.points.map(({ x, mode: m }) => ({
              value: [x, m.frequencyGHz],
              modeId: m.id,
              modeLabel: m.label,
            })),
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
              const m = modes.find((entry) => entry.id === p?.data?.modeId);
              if (!m) return "";
              const kTxt =
                m.sampleLabel ??
                (m.kVectorRadPerM
                  ? `[${m.kVectorRadPerM.map((v) => (v * 1e-6).toFixed(2)).join(", ")}] rad/μm`
                  : "—");
              const pathText =
                dispersionChartData.usesPhysicalPath && m.pathS != null && Number.isFinite(m.pathS)
                  ? `<br/>s = ${(m.pathS * 1e-6).toFixed(3)} rad/μm`
                  : "";
              return `<strong>${m.label}</strong><br/>f = ${formatEigenNumber(m.frequencyGHz, 3, "GHz")}<br/>k = ${kTxt}${pathText}`;
            },
          },
          grid: { left: 54, right: 18, top: 20, bottom: 38 },
          xAxis: {
            type: dispersionChartData.usesPhysicalPath ? "value" : "category",
            ...(!dispersionChartData.usesPhysicalPath ? { data: xLabels } : {}),
            name: dispersionChartData.usesPhysicalPath ? "Path s (rad/μm)" : "Wavevector k",
            nameLocation: "middle",
            nameGap: 24,
            nameTextStyle: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
            axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
            axisLine: { lineStyle: { color: palette.borderControl } },
          },
          yAxis: {
            type: "value",
            name: "f (GHz)",
            nameLocation: "middle",
            nameGap: 36,
            nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
            axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
            splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
          },
          series,
        };
      }

      if (effectiveView === "ladder") {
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
              const p = raw as { dataIndex?: number };
              const m = typeof p?.dataIndex === "number" ? freqOrderedModes[p.dataIndex] : undefined;
              if (!m) return "";
              const lines = [
                `<strong>${m.label}</strong>`,
                `f = ${formatEigenNumber(m.frequencyGHz, 3, "GHz")}`,
              ];
              const kTxt = formatModeWavevectorBadge({
                kVectorRadPerM: m.kVectorRadPerM,
                sampleLabel: m.sampleLabel,
                fourierPeak: m.fourierPeak,
                isMultiK: isDispersion,
                compact: false,
                includeK0Context: true,
              });
              if (kTxt) lines.push(`k: ${kTxt}`);
              if (Number.isFinite(m.eta)) lines.push(`Reported modal η = ${formatEigenNumber(m.eta, 3)}`);
              if (m.componentParticipation) {
                lines.push(
                  `|δm|²: x ${(m.componentParticipation.x * 100).toFixed(0)}% · y ${(m.componentParticipation.y * 100).toFixed(0)}% · z ${(m.componentParticipation.z * 100).toFixed(0)}%`,
                );
              }
              if (m.residualRelativeL2 != null) {
                lines.push(`Residual: ${formatSci(m.residualRelativeL2)}`);
              }
              return lines.join("<br/>");
            },
          },
          grid: { left: 54, right: 18, top: 20, bottom: 38 },
          xAxis: {
            type: "value",
            min: 1,
            max: Math.max(2, freqOrderedModes.length),
            minInterval: 1,
            name: "Mode index ν",
            nameLocation: "middle",
            nameGap: 24,
            nameTextStyle: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
            axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
            axisLine: { lineStyle: { color: palette.borderControl } },
            splitLine: { show: false },
          },
          yAxis: {
            type: "value",
            scale: true,
            name: "f (GHz)",
            nameLocation: "middle",
            nameGap: 36,
            nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
            axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
            splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
          },
          series: [
            {
              name: "Eigenfrequencies",
              type: "line",
              step: false,
              symbol: "circle",
              lineStyle: { width: 1.5, color: palette.accent },
              data: freqOrderedModes.map((m, idx) => {
                const isSel = m.id === selectedId;
                return {
                  value: [idx + 1, m.frequencyGHz],
                  symbolSize: isSel ? 11 : 6,
                  itemStyle: {
                    color: isSel ? palette.danger : palette.accent,
                    borderColor: palette.panelBackground,
                    borderWidth: isSel ? 2 : 1,
                  },
                };
              }),
            },
          ],
        };
      }

      // Compute clean half-GHz bounds so endpoint ticks never overlap
      let minF = Number.POSITIVE_INFINITY;
      let maxF = Number.NEGATIVE_INFINITY;
      for (const m of freqOrderedModes) {
        if (m.frequencyGHz < minF) minF = m.frequencyGHz;
        if (m.frequencyGHz > maxF) maxF = m.frequencyGHz;
      }
      const xMin = Math.max(0, Math.floor((minF - 0.35) * 2) / 2);
      const xMax = Math.ceil((maxF + 0.35) * 2) / 2;

      const selectedMarkLine = selectedMode
        ? {
            silent: true,
            symbol: "none",
            lineStyle: { color: palette.danger, type: "dashed" as const, width: 1.5 },
            label: {
              position: "insideEndTop" as const,
              distance: 4,
              formatter: `${formatEigenNumber(selectedMode.frequencyGHz, 2)} GHz`,
              color: palette.danger,
              fontSize: 10,
              fontFamily: palette.monoFontFamily,
            },
            data: [{ xAxis: selectedMode.frequencyGHz }],
          }
        : undefined;

      if (effectiveView === "components" && hasComp) {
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
              const p = raw as { dataIndex?: number };
              const m = typeof p?.dataIndex === "number" ? freqOrderedModes[p.dataIndex] : undefined;
              if (!m) return "";
              const cp = m.componentParticipation;
              const kTxt =
                formatModeWavevectorBadge({
                  kVectorRadPerM: m.kVectorRadPerM,
                  sampleLabel: m.sampleLabel,
                  fourierPeak: m.fourierPeak,
                  isMultiK: isDispersion,
                  compact: false,
                  includeK0Context: false,
                }) ??
                m.sampleLabel ??
                "k = 0";
              const lines = [
                `<strong>${m.label}</strong> (${kTxt})`,
                `f = ${formatEigenNumber(m.frequencyGHz, 3, "GHz")}`,
              ];
              if (cp) {
                lines.push(
                  `|δm<sub>y</sub>|² = ${(cp.y * 100).toFixed(1)}% · |δm<sub>z</sub>|² = ${(cp.z * 100).toFixed(1)}% · |δm<sub>x</sub>|² = ${(cp.x * 100).toFixed(1)}%`,
                );
              }
              if (Number.isFinite(m.eta)) {
                lines.push(`Reported modal η<sub>ν</sub> = ${formatEigenNumber(m.eta, 3)}`);
              }
              if (m.residualRelativeL2 != null) {
                lines.push(`Residual: ${formatSci(m.residualRelativeL2)}`);
              }
              return lines.join("<br/>");
            },
          },
          legend: {
            top: 2,
            right: 12,
            itemWidth: 8,
            itemHeight: 8,
            icon: "roundRect",
            textStyle: { color: palette.textSecondary, fontFamily: palette.fontFamily, fontSize: 11 },
          },
          grid: { left: 54, right: 18, top: 34, bottom: 38 },
          xAxis: {
            type: "value",
            min: xMin,
            max: xMax,
            name: "f (GHz)",
            nameLocation: "middle",
            nameGap: 24,
            nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
            axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
            axisLine: { lineStyle: { color: palette.borderControl } },
            splitLine: { show: false },
          },
          yAxis: {
            type: "value",
            min: 0,
            max: 1.05,
            name: "Component share |δm|²",
            nameLocation: "middle",
            nameGap: 36,
            nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
            axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
            splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
          },
          series: [
            {
              name: "|δmy|²",
              type: "bar",
              barWidth: 5,
              barGap: "-100%",
              itemStyle: { color: palette.axisY, opacity: 0.85 },
              data: freqOrderedModes.map((m) => [m.frequencyGHz, m.componentParticipation?.y ?? 0]),
              markLine: selectedMarkLine,
            },
            {
              name: "|δmz|²",
              type: "bar",
              barWidth: 5,
              barGap: "-100%",
              itemStyle: { color: palette.axisZ, opacity: 0.85 },
              data: freqOrderedModes.map((m) => [m.frequencyGHz, m.componentParticipation?.z ?? 0]),
            },
            {
              name: "|δmx|²",
              type: "bar",
              barWidth: 5,
              barGap: "-100%",
              itemStyle: { color: palette.axisX, opacity: 0.85 },
              data: freqOrderedModes.map((m) => [m.frequencyGHz, m.componentParticipation?.x ?? 0]),
            },
            {
              name: "Eigenmodes",
              type: "scatter",
              z: 6,
              data: freqOrderedModes.map((m) => {
                const cp = m.componentParticipation;
                const peak = cp ? Math.max(cp.x, cp.y, cp.z) : 1;
                const isSel = m.id === selectedId;
                return {
                  value: [m.frequencyGHz, peak],
                  symbolSize: isSel ? 11 : 6,
                  itemStyle: {
                    color: isSel ? palette.danger : palette.accent,
                    borderColor: palette.panelBackground,
                    borderWidth: isSel ? 2 : 1,
                  },
                };
              }),
            },
          ],
        };
      }

      const series: EChartsOption["series"] = [];
      if (modalEnvelope) {
        series.push({
          name: "Illustrative modal envelope",
          type: "line",
          smooth: true,
          showSymbol: false,
          lineStyle: { width: 2, color: palette.accent },
          areaStyle: { color: palette.accent, opacity: 0.14 },
          data: modalEnvelope.freqsGHz.map((f, i) => [f, modalEnvelope.relativeAmplitude[i] ?? 0]),
          z: 2,
        });
      }

      series.push({
        name: hasEta ? "Reported modal weight η" : "Eigenmode lines",
        type: "bar",
        barWidth: 4,
        data: freqOrderedModes.map((m) => {
          const yVal = hasEta ? getReportedModeEtaForPlot(m.eta) : 1;
          const isSel = m.id === selectedId;
          return {
            value: [m.frequencyGHz, yVal],
            itemStyle: {
              color: isSel ? palette.danger : palette.series[4] ?? palette.accent,
              opacity: isSel ? 1 : 0.9,
            },
          };
        }),
        markLine: selectedMarkLine,
        z: 4,
      });

      series.push({
        name: "Modes",
        type: "scatter",
        z: 6,
        data: freqOrderedModes.map((m) => {
          const yVal = hasEta ? getReportedModeEtaForPlot(m.eta) : 1;
          const isSel = m.id === selectedId;
          return {
            value: [m.frequencyGHz, yVal],
            symbolSize: isSel ? 11 : 6,
            itemStyle: {
              color: isSel ? palette.danger : palette.accent,
              borderColor: palette.panelBackground,
              borderWidth: isSel ? 2 : 1,
            },
          };
        }),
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
            const p = raw as { seriesName?: string; dataIndex?: number };
            if (p?.seriesName === "Illustrative modal envelope") return "";
            const m = typeof p?.dataIndex === "number" ? freqOrderedModes[p.dataIndex] : undefined;
            if (!m) return "";
            const kTxt =
              formatModeWavevectorBadge({
                kVectorRadPerM: m.kVectorRadPerM,
                sampleLabel: m.sampleLabel,
                fourierPeak: m.fourierPeak,
                isMultiK: isDispersion,
                compact: false,
                includeK0Context: false,
              }) ??
              m.sampleLabel ??
              "k = 0";
            const lines = [
              `<strong>${m.label}</strong> (${kTxt})`,
              `f = ${formatEigenNumber(m.frequencyGHz, 3, "GHz")}`,
            ];
            if (Number.isFinite(m.eta)) {
              lines.push(`Reported modal η<sub>ν</sub> = ${formatEigenNumber(m.eta, 3)}`);
            }
            if (Number.isFinite(m.linewidthFwhmGHz)) {
              lines.push(
                `Modal FWHM = ${formatEigenNumber(m.linewidthFwhmGHz, 3, "GHz")} (${linewidthProvenanceLabel(m.linewidthProvenance)})`,
              );
            }
            if (Number.isFinite(m.veffRatio)) {
              lines.push(`V<sub>eff</sub>/V = ${formatEigenNumber(m.veffRatio, 3)}`);
            }
            if (m.residualRelativeL2 != null) {
              lines.push(`Residual: ${formatSci(m.residualRelativeL2)}`);
            }
            return lines.join("<br/>");
          },
        },
        legend: {
          top: 2,
          right: 12,
          itemWidth: 8,
          itemHeight: 8,
          icon: "roundRect",
          textStyle: { color: palette.textSecondary, fontFamily: palette.fontFamily, fontSize: 11 },
        },
        grid: { left: 54, right: 18, top: 34, bottom: 38 },
        xAxis: {
          type: "value",
          min: xMin,
          max: xMax,
          name: "f (GHz)",
          nameLocation: "middle",
          nameGap: 24,
          nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
          axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
          axisLine: { lineStyle: { color: palette.borderControl } },
          splitLine: { show: false },
        },
        yAxis: {
          type: "value",
          min: 0,
          max: hasEta ? undefined : 1.15,
          name: hasEta ? "Reported modal weight η" : "Mode line",
          nameLocation: "middle",
          nameGap: 38,
          nameTextStyle: { color: palette.textMuted, fontFamily: palette.symbolFontFamily, fontStyle: "italic" },
          axisLabel: { color: palette.textMuted, fontFamily: palette.fontFamily, fontSize: 11 },
          splitLine: { show: true, lineStyle: { color: palette.borderSubtle, type: "dashed" } },
        },
        series,
      };
    },
    [
      dispersionChartData,
      bdmmData,
      femBdmmData,
      effectiveView,
      fourierOrderedModes,
      freqOrderedModes,
      hasComp,
      hasEta,
      isDispersion,
      modalEnvelope,
      modes,
      selectedMode,
      spectrumContext.fourierAxisLabel,
      spectrumContext.kPoints,
    ],
  );

  const handlePointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      if (effectiveView === "fem_bdmm") {
        const modeId = femBdmmData.points[params.dataIndex]?.modeId;
        selectMode(modes.find((mode) => mode.id === modeId));
        return;
      }
      if (effectiveView === "bdmm") {
        const modeId = bdmmData.points[params.dataIndex]?.modeId;
        selectMode(modes.find((mode) => mode.id === modeId));
        return;
      }
      if (effectiveView === "dispersion") {
        const branch = dispersionIndexMap[params.seriesIndex];
        const mode = branch?.[params.dataIndex];
        selectMode(mode);
        return;
      }
      if (effectiveView === "fourier_k") {
        selectMode(fourierOrderedModes[params.dataIndex]);
        return;
      }
      if (effectiveView === "spectrum" && modalEnvelope && params.seriesIndex === 0) {
        return;
      }
      selectMode(freqOrderedModes[params.dataIndex]);
    },
    [bdmmData, dispersionIndexMap, effectiveView, femBdmmData, fourierOrderedModes, freqOrderedModes, modalEnvelope, modes, selectMode],
  );

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label={spectrumContext.title}
      data-slot="eigenmode-spectrum-card"
      data-eigen-context={spectrumContext.kind}
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header className="fm-analysis-plots__header" style={{ flexWrap: "wrap", gap: "var(--fm-space-2)" }}>
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0, flexWrap: "wrap" }}>
          <h3>{spectrumContext.title}</h3>
          <Badge variant={spectrumContext.kind === "k0_fmr" || spectrumContext.kind === "dispersion" ? "accent" : "secondary"}>
            {spectrumContext.shortBadge}
          </Badge>
          {spectrumContext.subtitle ? (
            <span style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)", fontVariantNumeric: "tabular-nums" }}>
              {spectrumContext.subtitle}
            </span>
          ) : null}
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
          <SegmentedControl<SpectrumChartView>
            aria-label="Eigenmode spectrum chart view"
            options={viewOptions}
            value={effectiveView}
            onValueChange={(next) => setUserView(next)}
          />
        </div>
      </header>

      {effectiveView === "fem_bdmm" ? (
        <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: "var(--fm-space-2)", padding: "var(--fm-space-2) var(--fm-space-3)", color: "var(--fm-text-muted)", fontSize: "var(--fm-font-size-xs)" }}>
          <Select value={displayedFemBdmmOrder} onValueChange={setFemBdmmOrder}>
            <SelectTrigger aria-label="Reciprocal order" style={{ width: "auto" }}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {femBdmmData.orders.map((order) => {
                const key = blochOrderKey(order);
                return <SelectItem key={key} value={key}>Order ({order.join(", ")})</SelectItem>;
              })}
            </SelectContent>
          </Select>
          <span>RGB = x/y/z components · opacity indicates relative weight</span>
          {femBdmmData.total > femBdmmData.points.length ? <span>Showing {femBdmmData.points.length} of {femBdmmData.total} points</span> : null}
        </div>
      ) : null}

      {effectiveView === "bdmm" ? (
        <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: "var(--fm-space-2)", padding: "var(--fm-space-2) var(--fm-space-3)", color: "var(--fm-text-muted)", fontSize: "var(--fm-font-size-xs)" }}>
          <SegmentedControl<BdmmWeight>
            aria-label="BDMM thickness weight"
            options={[{ label: "Coherent", value: "coherent" }, { label: "Incoherent", value: "incoherent" }]}
            value={bdmmWeight}
            onValueChange={setBdmmWeight}
          />
          <SegmentedControl<BdmmZones>
            aria-label="BDMM reciprocal zones"
            options={[{ label: "3 zones", value: "three" }, { label: "All zones", value: "all" }]}
            value={bdmmZones}
            onValueChange={setBdmmZones}
          />
          <span>RGB = x/y/z components · opacity indicates relative weight</span>
          {bdmmData.total > bdmmData.points.length ? <span>Showing {bdmmData.points.length} of {bdmmData.total} points</span> : null}
        </div>
      ) : null}

      <div style={{ padding: "var(--fm-space-2) var(--fm-space-3) var(--fm-space-3)", minInlineSize: 0 }}>
        <ScientificEChart
          ariaLabel={spectrumContext.title}
          emptyMessage={
            freqOrderedModes.length === 0
              ? "No eigenmodes loaded for the active source."
              : undefined
          }
          height={effectiveView === "bdmm" || effectiveView === "fem_bdmm" ? 310 : 230}
          onPointSelect={handlePointSelect}
          optionBuilder={optionBuilder}
        />

        {isFmrSpectrum ? (
          <div
            role="note"
            style={{
              marginTop: "var(--fm-space-2)",
              fontSize: "var(--fm-font-size-xs)",
              color: "var(--fm-text-muted)",
            }}
          >
            {hasEta
              ? `Source-reported η coverage: ${etaCoverage.reported}/${etaCoverage.total} modes. Missing values are omitted, not treated as zero. A reported η alone does not establish an RF drive or detection normalization, so the curve is illustrative and is not χ″ or absorbed power.`
              : "No source-reported η is available. The UI does not infer it from eigenvectors because RF polarization, magnetic-domain mask, and detection normalization are not represented here."}
            {hasEta && !modalEnvelope
              ? " The illustrative envelope is unavailable until every mode has a reported η and each contributing mode has a positive linewidth with provenance."
              : ""}
          </div>
        ) : null}

        {selectedMode ? (() => {
          const selectedKText = formatModeWavevectorBadge({
            kVectorRadPerM: selectedMode.kVectorRadPerM,
            sampleLabel: selectedMode.sampleLabel,
            fourierPeak: selectedMode.fourierPeak,
            isMultiK: isDispersion,
            compact: false,
            includeK0Context: true,
          });
          return (
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                flexWrap: "wrap",
                gap: "var(--fm-space-2)",
                marginTop: "var(--fm-space-2)",
                paddingTop: "var(--fm-space-2)",
                borderTop: "1px solid var(--fm-border-subtle)",
                fontSize: "var(--fm-font-size-xs)",
                color: "var(--fm-text-secondary)",
                fontVariantNumeric: "tabular-nums",
              }}
            >
              <span>
                Selected: <strong style={{ color: "var(--fm-text-primary)" }}>{selectedMode.label}</strong> ·{" "}
                {formatEigenNumber(selectedMode.frequencyGHz, 3, "GHz")}
                {selectedKText
                  ? ` · ${selectedKText}`
                  : selectedMode.sampleLabel
                    ? ` · ${selectedMode.sampleLabel}`
                    : ""}
                {Number.isFinite(selectedMode.eta)
                  ? ` · η = ${formatEigenNumber(selectedMode.eta, 3)}`
                  : ""}
                {selectedMode.componentParticipation
                  ? ` · |δmy|² ${(selectedMode.componentParticipation.y * 100).toFixed(0)}% / |δmz|² ${(selectedMode.componentParticipation.z * 100).toFixed(0)}% / |δmx|² ${(selectedMode.componentParticipation.x * 100).toFixed(0)}%`
                  : ""}
                {selectedMode.residualRelativeL2 != null
                  ? ` · res ${formatSci(selectedMode.residualRelativeL2)}`
                  : ""}
              </span>
              <span style={{ color: "var(--fm-text-muted)" }}>
                {hasBdmm ? "Select a point to inspect its mode metadata. Spatial profiles are available in Python."
                  : "Click any spectral line to inspect its 3D/2D eigenmode"}
              </span>
            </div>
          );
        })() : null}
      </div>
    </section>
  );
}
