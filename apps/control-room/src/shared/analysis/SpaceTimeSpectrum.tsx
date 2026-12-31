"use client";

import type { EChartsOption } from "echarts";
import { memo, useCallback, useMemo, useState, type JSX } from "react";

import { formatTooltipValue } from "@/shared/analysis-charts/scientificChartFormatting";
import { ScientificEChart, type ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";

import { buildSpectrumMap, sliceFrequencyHz, type SpectrumMapSource, type SpectrumCell, type SpectrumView, type WavevectorBins } from "./spaceTimeSpectrumMap";

interface SpectrumProps {
  readonly output: SpectrumMapSource;
  readonly suspended?: boolean;
  readonly draftFrequencyHz?: number;
  readonly renderProfileAction?: (frequencyBin: number, bins?: WavevectorBins) => JSX.Element | null;
  readonly onPickMode?: (frequencyBin: number, bins: WavevectorBins) => void;
  readonly onSelectFrequencyHz?: (hz: number) => void;
}

function frequencyLabel(hz: number): string {
  return formatTooltipValue(hz / 1e9, "GHz");
}

function SlicePicker({ output, draftFrequencyHz, onSelectFrequencyHz }: SpectrumProps): JSX.Element | null {
  const bins = useMemo(
    () => output.result.frequencies_hz.filter((hz) => Number.isFinite(hz) && hz > 0),
    [output.result.frequencies_hz],
  );
  const draftHz = draftFrequencyHz && Number.isFinite(draftFrequencyHz) ? draftFrequencyHz : undefined;
  const initialIndex = () => Math.max(0, bins.indexOf(sliceFrequencyHz(output, draftHz) ?? 0));
  const [selection, setSelection] = useState(() => ({ draftHz, index: initialIndex() }));
  // Keep the thumb focused on keyboard commits and follow edits made in the Inspector.
  if (selection.draftHz !== draftHz) setSelection({ draftHz, index: initialIndex() });
  const { index } = selection;
  if (!onSelectFrequencyHz || bins.length < 2) return null;
  return (
    <div className="flex flex-wrap items-center gap-fm-3 text-xs text-fm-secondary">
      <span>Next slice</span>
      <Slider
        aria-label="Frequency for next Compute"
        className="min-w-32 flex-1"
        min={0}
        max={bins.length - 1}
        step={1}
        value={[index]}
        valueText={(i) => frequencyLabel(bins[i])}
        onValueChange={([i]) => setSelection({ draftHz, index: i })}
        onValueCommit={([i]) => onSelectFrequencyHz(bins[i])}
      />
      <span className="font-fm-mono text-fm-primary">{frequencyLabel(bins[index])}</span>
      <span>Press Compute to update the slice.</span>
    </div>
  );
}

const SpectrumChart = memo(function SpectrumChart({
  output, view, renderProfileAction, onPickMode, suspended,
}: SpectrumProps & { readonly view: SpectrumView }): JSX.Element | null {
  const map = useMemo(() => buildSpectrumMap(output, view), [output, view]);
  const [picking, setPicking] = useState(false);
  const [selected, setSelected] = useState<number | null>(null);
  const plane = output.outputKind === "dsf_3d";
  const temporal = output.outputKind === "stft";
  const ridge = view === "ridge";
  const unit = ridge ? "GHz" : output.result.psd_unit ?? "1/Hz";
  const focusHz = useMemo(() => sliceFrequencyHz(output), [output]);
  const focus = focusHz === null ? "Auto" : frequencyLabel(focusHz);
  const title = temporal ? "Spectrogram" : ridge ? "Peak frequency" : plane ? "Power slice" : "Power spectrum";

  const readout = useCallback((cell: SpectrumCell) => {
    if (temporal) {
      return `t = ${formatTooltipValue(cell.x, "ns")} · f = ${formatTooltipValue(cell.y, "GHz")} · P = ${formatTooltipValue(cell.value, unit)}`;
    }
    const k = formatTooltipValue(cell.x, "rad/µm");
    const value = formatTooltipValue(cell.value, unit);
    if (!plane) return `k = ${k} · f = ${formatTooltipValue(cell.y, "GHz")} · S = ${value}`;
    const wavevector = `kₓ = ${k} · kᵧ = ${formatTooltipValue(cell.y, "rad/µm")}`;
    if (ridge) return `${wavevector} · ${cell.value === 0 ? "No peak" : `Peak f = ${value}`}`;
    return `${wavevector} · f = ${focus} · S = ${value}`;
  }, [focus, plane, ridge, temporal, unit]);

  const optionBuilder = useCallback((palette: ResolvedChartThemePalette): EChartsOption => {
    if (!map) return {};
    const { xTicks, yTicks, cells, peakIndex } = map;
    const maximum = cells[peakIndex].value;
    const axis = (ticks: number[], name: string, nameGap: number) => ({
      type: "category" as const,
      name,
      nameLocation: "middle" as const,
      nameGap,
      nameTextStyle: { color: palette.textSecondary },
      data: ticks.map((_, i) => String(i)),
      axisLabel: {
        color: palette.textMuted,
        hideOverlap: true,
        formatter: (index: string) => formatTooltipValue(ticks[Number(index)], ""),
      },
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { show: false },
    });
    return {
      animation: false,
      grid: { left: 84, right: 22, top: 14, bottom: 86 },
      xAxis: axis(xTicks, temporal ? "t (ns)" : plane ? "kₓ (rad/µm)" : "k (rad/µm)", 26),
      yAxis: axis(yTicks, plane ? "kᵧ (rad/µm)" : "f (GHz)", 60),
      tooltip: {
        trigger: "item",
        confine: true,
        renderMode: "richText",
        backgroundColor: palette.tooltipBackground,
        borderColor: palette.borderSubtle,
        textStyle: { color: palette.textPrimary },
        formatter: (event) => {
          const index = (Array.isArray(event) ? event[0] : event)?.dataIndex;
          return index != null && cells[index] ? readout(cells[index]).split(" · ").join("\n") : "";
        },
      },
      visualMap: {
        type: "continuous",
        orient: "horizontal",
        left: "center",
        bottom: 0,
        dimension: 2,
        min: 0,
        max: maximum || 1,
        show: maximum > 0,
        text: [formatTooltipValue(maximum, unit), "0"],
        textStyle: { color: palette.textSecondary },
        itemWidth: 9,
        itemHeight: 108,
        inRange: { color: [palette.panelBackground, palette.accent, palette.info, palette.warning] },
      },
      dataZoom: [
        { type: "inside", xAxisIndex: 0, zoomOnMouseWheel: "ctrl" },
        { type: "inside", yAxisIndex: 0, zoomOnMouseWheel: "ctrl" },
      ],
      series: [{
        type: "heatmap",
        name: title,
        data: cells.map(({ value }, i) => [i % xTicks.length, Math.floor(i / xTicks.length), value]),
        selectedMode: "single",
        select: { itemStyle: { borderWidth: 2, borderColor: palette.textPrimary } },
        emphasis: { itemStyle: { borderWidth: 1, borderColor: palette.textPrimary } },
      }],
    };
  }, [map, plane, readout, temporal, title, unit]);

  // Dispose ECharts before hiding the host. A delayed tooltip must not address
  // a resized series with no data. Keep only the selected source bin in React.
  if (suspended) return null;
  if (!map) {
    return (
      <p role="status" className="text-sm text-fm-secondary">
        {temporal ? "The spectrogram is missing its time or frequency grid."
          : "No matching wavevector map is available. The frequency spectrum alone does not contain k values."}
      </p>
    );
  }
  const selectedIndex = selected ?? map.peakIndex;
  const sliceBin = focusHz && !ridge ? output.result.frequencies_hz.indexOf(focusHz) : -1;
  const binAt = (index: number) => plane ? sliceBin : map.sourceBins[index][1];
  const kAt = (index: number): WavevectorBins => plane ? map.sourceBins[index] : [map.sourceBins[index][0]];
  const frequencyBin = binAt(selectedIndex);
  const canPick = !temporal && view === "power" && (!plane || sliceBin >= 0);
  const positive = output.result.frequencies_hz[frequencyBin] > 0;
  return (
    <>
      {onPickMode && (
        <div className="flex flex-wrap items-center gap-fm-2 text-xs text-fm-secondary">
          {canPick ? (
            <>
              <Button size="sm" variant={picking ? "primary" : "secondary"}
                aria-pressed={picking} onClick={() => setPicking(!picking)}>Pick mode</Button>
              {picking ? "Click a point in the frequency band to configure its mode." : "Select a point to inspect it, or enable Pick mode to open mode settings."}
            </>
          ) : plane ? "Use a power slice at a known frequency to isolate a mode." :
            "Use Full range to select a single signed wavevector."}
        </div>
      )}
      <ScientificEChart
        ariaLabel={temporal ? "STFT power over time and frequency" : plane ? `${title} over kₓ and kᵧ` : "Power spectrum over k and frequency"}
        height="clamp(250px, 42vh, 500px)"
        optionBuilder={optionBuilder}
        onPointSelect={({ dataIndex }) => {
          if (!map.sourceBins[dataIndex]) return;
          setSelected(dataIndex);
          if (picking && canPick && output.result.frequencies_hz[binAt(dataIndex)] > 0) {
            onPickMode?.(binAt(dataIndex), kAt(dataIndex));
          }
        }}
      />
      <div className="flex flex-wrap items-center gap-fm-2 text-xs">
        <span className="text-fm-secondary">{selected === null ? "Maximum" : "Selected bin"}</span>
        <output className="font-fm-mono text-fm-primary">{readout(map.cells[selectedIndex])}</output>
        {!positive && canPick && onPickMode && <span className="text-fm-secondary">Choose a frequency above 0 Hz.</span>}
        {map.reduced && <span className="text-fm-muted">Showing the maximum in each block</span>}
      </div>
      {positive && renderProfileAction?.(frequencyBin, canPick ? kAt(selectedIndex) : undefined)}
    </>
  );
});

function SpectrumPanel({ output, draftFrequencyHz, onSelectFrequencyHz, renderProfileAction, onPickMode, suspended }: SpectrumProps): JSX.Element {
  const [view, setView] = useState<SpectrumView>("power");
  const plane = output.outputKind === "dsf_3d";
  const hasAlternative = output.outputKind === "stft" ? false : plane
    ? output.result.surface_3d_freq_hz?.values.length
    : output.result.folded_heatmap_2d && output.result.folded_k_axis_rad_per_m?.length;
  return (
    <div className="flex min-w-0 flex-col gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-3">
      {Boolean(hasAlternative) && (
        <SegmentedControl<SpectrumView>
          aria-label="Wavevector map"
          className="self-start"
          columns={2}
          value={view}
          onValueChange={setView}
          options={plane ? [
            { value: "power", label: "Power slice" },
            { value: "ridge", label: "Peak frequency" },
          ] : [
            { value: "power", label: "Full range" },
            { value: "folded", label: "First Brillouin zone" },
          ]}
        />
      )}
      <SpectrumChart key={view} output={output} view={view} suspended={suspended} onPickMode={onPickMode} renderProfileAction={renderProfileAction} />
      {plane && view === "power" && (
        <SlicePicker output={output} draftFrequencyHz={draftFrequencyHz} onSelectFrequencyHz={onSelectFrequencyHz} />
      )}
    </div>
  );
}

export function SpaceTimeSpectrum(props: SpectrumProps): JSX.Element {
  return <SpectrumPanel key={props.output.result.cache_key} {...props} />;
}
