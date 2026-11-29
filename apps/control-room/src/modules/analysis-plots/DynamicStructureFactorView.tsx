"use client";

import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent as ReactMouseEvent,
} from "react";

import type { DynamicStructureFactorResource } from "@/kernel/api/apiTypes";
import { ChartSection } from "@/shared/analysis-charts/ChartSection";
import { resolveChartTokens } from "@/shared/analysis-charts/fullmagChartTokens";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";

import { EChartsSurface } from "./components/EChartsSurface";
import {
  dynamicStructureFactorCells,
  dynamicStructureFactorFrequencyCut,
  dynamicStructureFactorPointSelection,
  dynamicStructureFactorWavevectorCut,
  type DynamicStructureFactorPointSelection,
  type StructureFactorCell,
} from "./dynamicStructureFactorModel";

function parseColorChannels(color: string, fallback: readonly [number, number, number]): [number, number, number] {
  const trimmed = color.trim();
  if (trimmed.startsWith("rgb")) {
    const parts = trimmed.match(/\d+/g);
    if (parts && parts.length >= 3) {
      return [Number(parts[0]), Number(parts[1]), Number(parts[2])];
    }
  }
  if (trimmed.startsWith("#")) {
    const hex = trimmed.slice(1);
    if (hex.length === 6) {
      return [
        parseInt(hex.slice(0, 2), 16),
        parseInt(hex.slice(2, 4), 16),
        parseInt(hex.slice(4, 6), 16),
      ];
    }
  }
  return [fallback[0], fallback[1], fallback[2]];
}

function interpolateHeatmapRgb(
  t: number,
  stops: readonly (readonly [number, number, number])[],
): string {
  const clamped = Math.max(0, Math.min(1, t));
  const scaled = clamped * (stops.length - 1);
  const idx = Math.min(stops.length - 2, Math.floor(scaled));
  const local = scaled - idx;
  const a = stops[idx]!;
  const b = stops[idx + 1]!;
  const r = Math.round(a[0] + (b[0] - a[0]) * local);
  const g = Math.round(a[1] + (b[1] - a[1]) * local);
  const bl = Math.round(a[2] + (b[2] - a[2]) * local);
  return `rgb(${r}, ${g}, ${bl})`;
}

export function DynamicStructureFactorView({
  resource,
  status,
  onPointSelect,
}: {
  resource: DynamicStructureFactorResource | null;
  status: string;
  onPointSelect?: (selection: DynamicStructureFactorPointSelection) => void;
}) {
  const [scale, setScale] = useState<"linear" | "log">("log");
  const [spectrum, setSpectrum] = useState<"response" | "source">("response");
  const cells = useMemo(() => dynamicStructureFactorCells(resource, spectrum), [resource, spectrum]);
  const [wavevectorIndex, setWavevectorIndex] = useState(0);
  const [frequencyIndex, setFrequencyIndex] = useState(1);
  const heatmapColumns = useMemo(() => {
    const uniqueCols = new Set<number>();
    for (const cell of cells) uniqueCols.add(cell.wavevectorIndex);
    return uniqueCols.size;
  }, [cells]);
  const heatmapRows = useMemo(
    () => (heatmapColumns > 0 ? Math.ceil(cells.length / heatmapColumns) : 0),
    [cells.length, heatmapColumns],
  );
  const boundedWavevectorIndex = Math.min(wavevectorIndex, Math.max(0, (resource?.wavevector_count ?? 1) - 1));
  const boundedFrequencyIndex = Math.min(frequencyIndex, Math.max(0, (resource?.frequency_count ?? 1) - 1));

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [activeCellIndex, setActiveCellIndex] = useState<number | null>(null);
  const [hoveredCellIndex, setHoveredCellIndex] = useState<number | null>(null);
  const [themeTick, setThemeTick] = useState(0);

  const firstSelectableIndex = useMemo(() => {
    if (!onPointSelect) return -1;
    for (let i = 0; i < cells.length; i += 1) {
      const cell = cells[i]!;
      if (dynamicStructureFactorPointSelection(resource, cell.frequencyIndex, cell.wavevectorIndex, spectrum)) {
        return i;
      }
    }
    return -1;
  }, [cells, onPointSelect, resource, spectrum]);

  const resolvedActiveIndex =
    activeCellIndex !== null && activeCellIndex >= 0 && activeCellIndex < cells.length
      ? activeCellIndex
      : firstSelectableIndex >= 0
        ? firstSelectableIndex
        : cells.length > 0
          ? 0
          : -1;

  const activeCell: StructureFactorCell | null =
    resolvedActiveIndex >= 0 ? (cells[resolvedActiveIndex] ?? null) : null;
  const activeSelection = useMemo(
    () =>
      activeCell
        ? dynamicStructureFactorPointSelection(
            resource,
            activeCell.frequencyIndex,
            activeCell.wavevectorIndex,
            spectrum,
          )
        : null,
    [activeCell, resource, spectrum],
  );
  const activeSelectable = Boolean(activeSelection && onPointSelect);
  const inspectedCell: StructureFactorCell | null =
    (hoveredCellIndex !== null ? cells[hoveredCellIndex] : null) ?? activeCell;

  const paintHeatmap = useCallback(() => {
    const canvas = canvasRef.current;
    const host = hostRef.current;
    if (!canvas || !host || heatmapColumns <= 0 || heatmapRows <= 0) return;
    const ctx = canvas.getContext?.("2d");
    if (!ctx) return;

    const rect = host.getBoundingClientRect();
    const cssWidth = Math.max(120, Math.round(rect.width || 480));
    const cssHeight = Math.max(160, Math.round(rect.height || 260));
    const dpr = Math.min(2, typeof window !== "undefined" ? (window.devicePixelRatio || 1) : 1);
    const pixelWidth = Math.round(cssWidth * dpr);
    const pixelHeight = Math.round(cssHeight * dpr);
    if (canvas.width !== pixelWidth || canvas.height !== pixelHeight) {
      canvas.width = pixelWidth;
      canvas.height = pixelHeight;
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const tokens = resolveChartTokens(canvas);
    const stops: readonly (readonly [number, number, number])[] = [
      parseColorChannels(tokens.bgField, [17, 17, 27]),
      parseColorChannels(tokens.chartColors.blue, [137, 180, 250]),
      parseColorChannels(tokens.chartColors.teal, [148, 226, 213]),
      parseColorChannels(tokens.chartColors.yellow, [249, 226, 175]),
    ];

    ctx.fillStyle = tokens.bgField;
    ctx.fillRect(0, 0, cssWidth, cssHeight);

    const cellW = cssWidth / heatmapColumns;
    const cellH = cssHeight / heatmapRows;
    for (let i = 0; i < cells.length; i += 1) {
      const cell = cells[i]!;
      const row = Math.floor(i / heatmapColumns);
      const col = i % heatmapColumns;
      const intensity = scale === "log" ? cell.logNormalizedPower : cell.normalizedPower;
      ctx.fillStyle = interpolateHeatmapRgb(intensity, stops);
      ctx.fillRect(
        Math.floor(col * cellW),
        Math.floor(row * cellH),
        Math.ceil(cellW) + 0.5,
        Math.ceil(cellH) + 0.5,
      );
    }

    const highlightIndex = hoveredCellIndex ?? (resolvedActiveIndex >= 0 ? resolvedActiveIndex : null);
    if (highlightIndex !== null && highlightIndex >= 0 && highlightIndex < cells.length) {
      const row = Math.floor(highlightIndex / heatmapColumns);
      const col = highlightIndex % heatmapColumns;
      ctx.strokeStyle = tokens.textPrimary;
      ctx.lineWidth = 1.5;
      ctx.strokeRect(
        col * cellW + 0.75,
        row * cellH + 0.75,
        Math.max(2, cellW - 1.5),
        Math.max(2, cellH - 1.5),
      );
    }
  }, [cells, heatmapColumns, heatmapRows, hoveredCellIndex, resolvedActiveIndex, scale]);

  useEffect(() => {
    paintHeatmap();
  }, [paintHeatmap, themeTick]);

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    let frame = 0;
    const resizeObserver =
      typeof ResizeObserver === "function"
        ? new ResizeObserver(() => {
            cancelAnimationFrame(frame);
            frame = requestAnimationFrame(() => paintHeatmap());
          })
        : null;
    resizeObserver?.observe(host);

    const htmlElement = host.ownerDocument?.documentElement;
    const themeObserver =
      htmlElement && typeof MutationObserver === "function"
        ? new MutationObserver(() => setThemeTick((tick) => tick + 1))
        : null;
    if (htmlElement && themeObserver) {
      themeObserver.observe(htmlElement, {
        attributeFilter: ["data-theme"],
        attributes: true,
      });
    }

    return () => {
      cancelAnimationFrame(frame);
      resizeObserver?.disconnect();
      themeObserver?.disconnect();
    };
  }, [paintHeatmap]);

  const cellIndexFromPointer = (event: ReactMouseEvent<HTMLDivElement>): number | null => {
    const host = hostRef.current;
    if (!host || heatmapColumns <= 0 || heatmapRows <= 0 || cells.length === 0) return null;
    const rect = host.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return resolvedActiveIndex >= 0 ? resolvedActiveIndex : null;
    const col = Math.max(0, Math.min(heatmapColumns - 1, Math.floor(((event.clientX - rect.left) / rect.width) * heatmapColumns)));
    const row = Math.max(0, Math.min(heatmapRows - 1, Math.floor(((event.clientY - rect.top) / rect.height) * heatmapRows)));
    const idx = row * heatmapColumns + col;
    return idx >= 0 && idx < cells.length ? idx : null;
  };

  const activateCellAt = (index: number) => {
    const cell = cells[index];
    if (!cell || !onPointSelect) return;
    const selection = dynamicStructureFactorPointSelection(
      resource,
      cell.frequencyIndex,
      cell.wavevectorIndex,
      spectrum,
    );
    if (selection) onPointSelect(selection);
  };

  const handleHeatmapKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (cells.length === 0 || resolvedActiveIndex < 0) return;
    const step =
      event.key === "ArrowRight"
        ? 1
        : event.key === "ArrowLeft"
          ? -1
          : event.key === "ArrowDown"
            ? Math.max(1, heatmapColumns)
            : event.key === "ArrowUp"
              ? -Math.max(1, heatmapColumns)
              : 0;
    if (step !== 0) {
      event.preventDefault();
      const nextIndex = resolvedActiveIndex + step;
      if (nextIndex >= 0 && nextIndex < cells.length) {
        setActiveCellIndex(nextIndex);
      }
      return;
    }
    if ((event.key === "Enter" || event.key === " ") && activeSelectable && activeSelection) {
      event.preventDefault();
      onPointSelect?.(activeSelection);
    }
  };

  const kRange = formatHeatmapAxisRange(resource?.k_rad_per_m, resource?.wavevector_unit ?? "rad/m");
  const fRange = formatHeatmapAxisRange(resource?.frequency_hz, resource?.frequency_unit ?? "Hz");
  const spectrumLabel = spectrum === "source" ? "Source H(k,f)" : "Response S(k,f)";
  const activeCellKey = activeCell ? `${activeCell.frequencyIndex}:${activeCell.wavevectorIndex}` : undefined;
  const activeAriaLabel = activeCell
    ? activeSelectable
      ? `Select ${spectrumLabel} point ${activeCell.frequencyIndex}:${activeCell.wavevectorIndex} (${cells.length} sampled S(k,f) cells)`
      : `Unavailable ${spectrumLabel} point ${activeCell.frequencyIndex}:${activeCell.wavevectorIndex}`
    : `${cells.length} sampled S(k,f) cells`;

  return (
    <ChartSection
      className="fm-analysis-plots__panel--dsf"
      status={{
        primary: status === "ready" ? "Ready" : status,
        revision: resource?.schema_version ?? null,
        pointSummary: cells.length > 0 ? `${cells.length} cells` : undefined,
      }}
      title="Dynamic structure factor S(k,f)"
      subtitle="k [rad/m] · f [Hz] · Canvas2D heatmap"
    >
      <div role="group" className="fm-analysis-plots__status" aria-label="Dynamic structure factor controls">
        <label>Scale <Select value={scale} onValueChange={(value) => setScale(value as "linear" | "log")}><SelectTrigger aria-label="Scale"><SelectValue /></SelectTrigger><SelectContent><SelectItem value="log">Log</SelectItem><SelectItem value="linear">Linear</SelectItem></SelectContent></Select></label>
        <label>Spectrum <Select value={spectrum} onValueChange={(value) => setSpectrum(value as "response" | "source")}><SelectTrigger aria-label="Spectrum"><SelectValue /></SelectTrigger><SelectContent><SelectItem value="response">S(k,f)</SelectItem><SelectItem value="source">H(k,f)</SelectItem></SelectContent></Select></label>
        <label>k cut <Select value={String(boundedWavevectorIndex)} onValueChange={(value) => setWavevectorIndex(Number(value))}><SelectTrigger aria-label="Wavevector cut"><SelectValue /></SelectTrigger><SelectContent>{resource?.k_rad_per_m.map((value, index) => <SelectItem key={`wavevector:${value}`} value={String(index)}>{value.toExponential(3)} rad/m</SelectItem>)}</SelectContent></Select></label>
        <label>f cut <Select value={String(boundedFrequencyIndex)} onValueChange={(value) => setFrequencyIndex(Number(value))}><SelectTrigger aria-label="Frequency cut"><SelectValue /></SelectTrigger><SelectContent>{resource?.frequency_hz.map((value, index) => <SelectItem key={`frequency:${value}`} value={String(index)}>{value.toExponential(3)} Hz</SelectItem>)}</SelectContent></Select></label>
      </div>
      {resource?.bounded ? (
        <p className="fm-analysis-plots__sampling-warning" role="status">
          Showing a decimated projection; this is not the full JSON payload.
        </p>
      ) : null}
      <p className="fm-analysis-plots__heatmap-axes">
        Columns: wavevector k {kRange} · Rows: frequency f {fRange} · Intensity: {scale === "log" ? "log-normalized" : "linear-normalized"} {spectrum === "source" ? "|H|²" : "S"}
      </p>
      <div
        aria-disabled={!activeSelectable || undefined}
        aria-label={activeAriaLabel}
        className="fm-analysis-plots__heatmap"
        data-active-cell-key={activeCellKey}
        data-cols={heatmapColumns}
        data-result-item-id={activeSelection?.itemId}
        data-rows={heatmapRows}
        onClick={(event) => {
          const index = cellIndexFromPointer(event);
          if (index === null) return;
          setActiveCellIndex(index);
          activateCellAt(index);
        }}
        onKeyDown={handleHeatmapKeyDown}
        onMouseLeave={() => setHoveredCellIndex(null)}
        onMouseMove={(event) => {
          const index = cellIndexFromPointer(event);
          setHoveredCellIndex(index);
        }}
        ref={hostRef}
        role="grid"
        tabIndex={cells.length > 0 ? 0 : -1}
      >
        <canvas
          aria-hidden="true"
          className="fm-analysis-plots__heatmap-canvas"
          ref={canvasRef}
        />
      </div>
      {inspectedCell ? (
        <div className="fm-analysis-plots__heatmap-readout" role="status">
          <span>k = {inspectedCell.kRadPerM.toExponential(3)} rad/m</span>
          <span>f = {inspectedCell.frequencyHz.toExponential(3)} Hz</span>
          <span>
            {spectrum === "source" ? "|H|²" : "S"} = {inspectedCell.power.toExponential(3)}
          </span>
        </div>
      ) : null}
      <div className="fm-analysis-plots__subchart">
        <header className="fm-analysis-plots__subchart-header"><h4>Frequency line cut</h4><span>k={resource?.k_rad_per_m[boundedWavevectorIndex]?.toExponential(4) ?? "-"} rad/m</span></header>
        <EChartsSurface dataStatus={status} onPointSelect={(point) => {
          const selection = dynamicStructureFactorPointSelection(resource, point.point.rowIndex, boundedWavevectorIndex, spectrum);
          if (selection) onPointSelect?.(selection);
        }} series={dynamicStructureFactorFrequencyCut(resource, boundedWavevectorIndex, spectrum)} xAxisLabel={`frequency [${resource?.frequency_unit ?? "Hz"}]`} />
      </div>
      <div className="fm-analysis-plots__subchart">
        <header className="fm-analysis-plots__subchart-header"><h4>Wavevector line cut</h4><span>f={resource?.frequency_hz[boundedFrequencyIndex]?.toExponential(4) ?? "-"} Hz</span></header>
        <EChartsSurface dataStatus={status} onPointSelect={(point) => {
          const selection = dynamicStructureFactorPointSelection(resource, boundedFrequencyIndex, point.point.rowIndex, spectrum);
          if (selection) onPointSelect?.(selection);
        }} series={dynamicStructureFactorWavevectorCut(resource, boundedFrequencyIndex, spectrum)} xAxisLabel={`wavevector [${resource?.wavevector_unit ?? "rad/m"}]`} />
      </div>
    </ChartSection>
  );
}

function formatHeatmapAxisRange(values: readonly number[] | undefined, unit: string): string {
  if (!values || values.length === 0) return "-";
  let min = Infinity;
  let max = -Infinity;
  for (const value of values) {
    if (!Number.isFinite(value)) continue;
    if (value < min) min = value;
    if (value > max) max = value;
  }
  if (!Number.isFinite(min)) return "-";
  return `${min.toExponential(3)} – ${max.toExponential(3)} ${unit}`;
}
