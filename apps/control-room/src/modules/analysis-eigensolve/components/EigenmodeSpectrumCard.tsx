"use client";

import type { EChartsOption } from "echarts";
import { useCallback, useContext, useEffect, useMemo, useRef, useState, type JSX } from "react";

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
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  buildModeVectorCacheKey,
  eigensolveBulkModeLoader,
  type BoundedModeLruLoader,
} from "../bulkModeLoader";
import {
  buildEigenDispersionChartData,
  buildBulkLoadRequestsFromModes,
  buildModalLorentzianEnvelope,
  formatEigenNumber,
  selectEigenModeIntoContext,
  type EigenModeEntry,
  type ResolvedEigensolveBundle,
} from "../eigensolveModel";
import {
  eigensolveModuleStore,
  resolveBulkLoadProgressForOwner,
  useEigensolveSelector,
} from "../eigensolveStore";

export interface EigenmodeSpectrumCardProps {
  readonly bundle: ResolvedEigensolveBundle;
  readonly loader?: BoundedModeLruLoader;
  readonly ownerScopeKey?: string | null;
  readonly onSelectMode?: (mode: EigenModeEntry) => void;
}

type SpectrumChartView = "spectrum" | "components" | "ladder" | "dispersion" | "fourier_k";

function formatSci(val: number | null | undefined): string {
  if (val == null || !Number.isFinite(val)) return "—";
  if (val === 0) return "0";
  return Math.abs(val) < 1e-3 || Math.abs(val) >= 1e4 ? val.toExponential(1) : val.toFixed(3);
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
  loader = eigensolveBulkModeLoader,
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

  const activeTransferRef = useRef<{
    readonly ownerScopeKey: string | null;
    readonly transferId: number;
  } | null>(null);

  const material = useEigensolveSelector((s) => s.material);
  const rawProgress = useEigensolveSelector((s) => s.bulkLoadProgress);
  const progress = resolveBulkLoadProgressForOwner(rawProgress, effectiveOwnerScopeKey);
  const maxModesCap = useEigensolveSelector((s) => s.maxModesCap);
  const maxBytesCap = useEigensolveSelector((s) => s.maxBytesCap);

  useEffect(() => {
    return () => {
      const active = activeTransferRef.current;
      if (active && active.ownerScopeKey === effectiveOwnerScopeKey) {
        eigensolveModuleStore.cancelBulkLoadTransfer(
          active.ownerScopeKey,
          active.transferId,
        );
        activeTransferRef.current = null;
      }
    };
  }, [effectiveOwnerScopeKey]);

  const isDispersion = spectrumContext.kind === "dispersion";
  const hasFourierK = !isDispersion && spectrumContext.hasFourierProjection;
  const hasEta = spectrumContext.hasEta;
  const hasComp = spectrumContext.hasComponentParticipation;
  const hasSpatialVectors = useMemo(
    () => modes.some((m) => m.hasSpatialVector || Boolean(m.inlineVector)),
    [modes],
  );

  const [userView, setUserView] = useState<SpectrumChartView | null>(null);

  const effectiveView: SpectrumChartView = useMemo(() => {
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
  }, [hasComp, hasEta, hasFourierK, isDispersion, userView]);

  const viewOptions = useMemo<{ label: string; value: SpectrumChartView }[]>(() => {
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
        { label: "FMR η", value: "spectrum" },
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
  }, [hasComp, hasEta, hasFourierK, isDispersion]);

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

  const lorentzian = useMemo(
    () => (hasEta ? buildModalLorentzianEnvelope(freqOrderedModes, material.alpha) : null),
    [freqOrderedModes, hasEta, material.alpha],
  );

  const handleComputeFmrWeights = useCallback(() => {
    const { transferId, controller } = eigensolveModuleStore.startBulkLoadTransfer(
      effectiveOwnerScopeKey,
    );
    activeTransferRef.current = {
      ownerScopeKey: effectiveOwnerScopeKey,
      transferId,
    };
    loader.configureCaps({
      maxModes: Math.max(maxModesCap, freqOrderedModes.length),
      maxBytes: maxBytesCap,
    });
    const requests = buildBulkLoadRequestsFromModes(freqOrderedModes, bundle.cacheScope);
    void loader
      .loadModes(requests, {
        ...(kernelApi
          ? {
              clientOptions: {
                api: kernelApi,
                ...(bundle.cacheScope.sessionScopeKey
                  ? { sessionScopeKey: bundle.cacheScope.sessionScopeKey }
                  : {}),
                sessionless: true,
              },
            }
          : {}),
        cacheScope: bundle.cacheScope,
        signal: controller.signal,
        onProgress: (p) => {
          eigensolveModuleStore.reportBulkLoadProgress(
            effectiveOwnerScopeKey,
            transferId,
            p,
          );
        },
      })
      .finally(() => {
        eigensolveModuleStore.finishBulkLoadTransfer(transferId);
        if (activeTransferRef.current?.transferId === transferId) {
          activeTransferRef.current = null;
        }
      });
  }, [
    bundle.cacheScope,
    effectiveOwnerScopeKey,
    freqOrderedModes,
    kernelApi,
    loader,
    maxBytesCap,
    maxModesCap,
  ]);

  const handleCancelLoad = useCallback(() => {
    eigensolveModuleStore.cancelBulkLoadTransfer(
      effectiveOwnerScopeKey,
      progress?.transferId ?? activeTransferRef.current?.transferId,
    );
  }, [effectiveOwnerScopeKey, progress?.transferId]);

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
                lines.push(`FMR η<sub>ν</sub> = ${formatEigenNumber(m.eta, 3)}`);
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
              if (Number.isFinite(m.eta)) lines.push(`FMR η = ${formatEigenNumber(m.eta, 3)}`);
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
                lines.push(`FMR η<sub>ν</sub> = ${formatEigenNumber(m.eta, 3)}`);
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
      if (lorentzian) {
        series.push({
          name: "Lorentzian χ″(f)",
          type: "line",
          smooth: true,
          showSymbol: false,
          lineStyle: { width: 2, color: palette.accent },
          areaStyle: { color: palette.accent, opacity: 0.14 },
          data: lorentzian.freqsGHz.map((f, i) => [f, lorentzian.chiImag[i] ?? 0]),
          z: 2,
        });
      }

      series.push({
        name: hasEta ? "FMR weight η" : "Eigenmode lines",
        type: "bar",
        barWidth: 4,
        data: freqOrderedModes.map((m) => {
          const yVal = hasEta ? (Number.isFinite(m.eta) ? m.eta : 0) : 1;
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
          const yVal = hasEta ? (Number.isFinite(m.eta) ? m.eta : 0) : 1;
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
            if (p?.seriesName === "Lorentzian χ″(f)") return "";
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
              lines.push(`FMR η<sub>ν</sub> = ${formatEigenNumber(m.eta, 3)}`);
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
          name: hasEta ? "FMR coupling η" : "Mode line",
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
      effectiveView,
      fourierOrderedModes,
      freqOrderedModes,
      hasComp,
      hasEta,
      isDispersion,
      lorentzian,
      modes,
      selectedMode,
      spectrumContext.fourierAxisLabel,
      spectrumContext.kPoints,
    ],
  );

  const handlePointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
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
      if (effectiveView === "spectrum" && lorentzian && params.seriesIndex === 0) {
        return;
      }
      selectMode(freqOrderedModes[params.dataIndex]);
    },
    [dispersionIndexMap, effectiveView, fourierOrderedModes, freqOrderedModes, lorentzian, selectMode],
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
          {!isDispersion && !hasEta && hasSpatialVectors ? (
            progress?.running ? (
              <Button size="sm" variant="danger" onClick={handleCancelLoad}>
                Cancel ({progress.loaded}/{progress.requestedWithinCap})
              </Button>
            ) : (
              <Button size="sm" variant="secondary" onClick={handleComputeFmrWeights}>
                Compute FMR η
              </Button>
            )
          ) : null}
          <SegmentedControl<SpectrumChartView>
            aria-label="Eigenmode spectrum chart view"
            options={viewOptions}
            value={effectiveView}
            onValueChange={(next) => setUserView(next)}
          />
        </div>
      </header>

      <div style={{ padding: "var(--fm-space-2) var(--fm-space-3) var(--fm-space-3)", minInlineSize: 0 }}>
        <ScientificEChart
          ariaLabel={spectrumContext.title}
          emptyMessage={
            freqOrderedModes.length === 0
              ? "No eigenmodes loaded for the active source."
              : undefined
          }
          height={230}
          onPointSelect={handlePointSelect}
          optionBuilder={optionBuilder}
        />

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
              {!hasEta && !isDispersion && hasSpatialVectors ? (
                <span style={{ color: "var(--fm-text-muted)" }}>
                  Click any mode to inspect 3D/2D field · Compute FMR η for uniform-RF absorption envelope
                </span>
              ) : (
                <span style={{ color: "var(--fm-text-muted)" }}>
                  Click any spectral line to inspect its 3D/2D eigenmode
                </span>
              )}
            </div>
          );
        })() : null}
      </div>
    </section>
  );
}
