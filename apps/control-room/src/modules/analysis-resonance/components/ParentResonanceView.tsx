"use client";

import type { EChartsOption } from "echarts";
import { useCallback, useMemo, useState } from "react";

import type { ParentSpectrum } from "@/shared/analysis/useParentSpectrum";
import { formatTooltipValue } from "@/shared/analysis-charts/scientificChartFormatting";
import { ScientificEChart, type ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";
import { extractStableFftPeaks } from "@/shared/domain/analysis/fftSpectrumModel";
import { classifyFmrSpectrumOrigin } from "@/shared/domain/analysis/stage2SignalPipeline";
import { Button } from "@/shared/ui/Button";

import { evaluateFmrResonancePeakFit, type FmrPeakFitAssessment } from "../fmrResonanceInstanceModel";

function frequency(hz: number) {
  return formatTooltipValue(hz / 1e9, "GHz");
}

export function ParentResonanceView({ producer, result }: ParentSpectrum) {
  const { frequencies_hz: frequencies, psd } = result;
  const peaks = useMemo(() => extractStableFftPeaks(result)
    .filter((peak) => Number.isFinite(peak.frequencyHz) && peak.frequencyHz >= frequencies[0] &&
      peak.frequencyHz <= frequencies[frequencies.length - 1])
    .sort((a, b) => a.frequencyHz - b.frequencyHz), [frequencies, result]);
  const [sampleId, setSampleId] = useState<string | null>(null);
  const [fit, setFit] = useState<FmrPeakFitAssessment | null>(null);
  const selectedIndex = peaks.findIndex((peak) => peak.sampleId === sampleId);
  const selected = peaks[selectedIndex];
  const calibration = classifyFmrSpectrumOrigin({
    sourceKind: "temporal_fft",
    spectrumQuantity: result.spectrum_quantity,
    psdUnit: result.psd_unit,
  });

  const optionBuilder = useCallback((palette: ResolvedChartThemePalette): EChartsOption => ({
    animation: false,
    grid: { left: 28, right: 24, top: 36, bottom: 36, containLabel: true },
    tooltip: { trigger: "axis", backgroundColor: palette.tooltipBackground, textStyle: { color: palette.textPrimary } },
    xAxis: {
      type: "value", name: "Frequency (GHz)", nameLocation: "middle", nameGap: 26, scale: true,
      axisLabel: { color: palette.textMuted }, nameTextStyle: { color: palette.textSecondary },
    },
    yAxis: {
      type: "value", name: `PSD (${calibration.unitLabel})`,
      axisLabel: { color: palette.textMuted, formatter: (v: number) => formatTooltipValue(v, "") },
      nameTextStyle: { color: palette.textSecondary },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
    },
    series: [
      {
        type: "line", name: "PSD", showSymbol: false, silent: true, lineStyle: { color: palette.accent },
        data: frequencies.map((hz, index) => [hz / 1e9, psd[index]]),
      },
      {
        type: "scatter", name: "Peaks",
        data: peaks.map((peak) => ({
          value: [peak.frequencyHz / 1e9, psd[peak.binIndex]],
          symbolSize: peak.sampleId === sampleId ? 13 : 9,
          itemStyle: { color: peak.sampleId === sampleId ? palette.success : palette.warning },
        })),
      },
    ],
  }), [calibration.unitLabel, frequencies, peaks, psd, sampleId]);

  function selectPeak(index: number) {
    if (!peaks[index] || peaks[index].sampleId === sampleId) return;
    setSampleId(peaks[index].sampleId);
    setFit(null);
  }

  function fitPeak() {
    if (!selected) return;
    // Isolate this peak between the midpoints to the nearest published neighbors.
    const left = peaks[selectedIndex - 1];
    const right = peaks[selectedIndex + 1];
    setFit(evaluateFmrResonancePeakFit({
      origin: "parent-fft-output", frequenciesHz: frequencies, intensity: psd,
      spectrumQuantity: result.spectrum_quantity, psdUnit: result.psd_unit,
      parentInstanceId: producer.instanceId, outputRevision: String(producer.resultRevision),
    }, {
      model: "lorentzian",
      fMinHz: left ? (left.frequencyHz + selected.frequencyHz) / 2 : frequencies[0],
      fMaxHz: right ? (right.frequencyHz + selected.frequencyHz) / 2 : frequencies[frequencies.length - 1],
    }));
  }

  return (
    <div className="flex min-w-0 flex-col gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-3 text-xs text-fm-secondary">
      <h3 className="text-fm-primary">{calibration.quantityLabel}</h3>
      <ScientificEChart ariaLabel="FMR power spectrum and FFT peaks" height="clamp(240px, 34vh, 440px)"
        optionBuilder={optionBuilder}
        onPointSelect={({ seriesIndex, dataIndex }) => { if (seriesIndex === 1) selectPeak(dataIndex); }}
      />
      <div className="flex flex-wrap items-center gap-fm-2">
        {peaks.length === 0 ? "No peaks in the published FFT spectrum." : "Select a peak"}
        {peaks.map((peak, index) => (
          <Button type="button" size="sm" key={peak.sampleId}
            variant={peak.sampleId === sampleId ? "primary" : "secondary"}
            aria-pressed={peak.sampleId === sampleId} onClick={() => selectPeak(index)}>
            {frequency(peak.frequencyHz)}
          </Button>
        ))}
      </div>
      {selected && (
        <div className="flex flex-wrap items-center gap-fm-2">
          <output className="font-fm-mono text-fm-primary">
            Peak {frequency(selected.frequencyHz)}
            {selected.fwhmHz != null && ` · FWHM ${frequency(selected.fwhmHz)}`}
            {selected.qFactor != null && ` · Q ${formatTooltipValue(selected.qFactor, "")}`}
          </output>
          <Button type="button" size="sm" onClick={fitPeak}>Fit Lorentzian</Button>
        </div>
      )}
      {fit?.fit && fit.f0Hz !== null && fit.fwhmHz !== null && (
        <output className="font-fm-mono text-fm-primary">
          Fit {frequency(fit.f0Hz)} · FWHM {frequency(fit.fwhmHz)} · R² {fit.fit.rSquared.toFixed(3)}
        </output>
      )}
      {calibration.warning && <p>{calibration.warning}</p>}
      {fit?.fitQualityWarnings.map((warning) => warning !== calibration.warning &&
        <p key={warning} role="status">{warning}</p>)}
    </div>
  );
}
