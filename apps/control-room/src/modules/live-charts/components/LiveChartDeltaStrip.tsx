"use client";

import { useMemo } from "react";
import { Sparkles } from "lucide-react";

import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";
import { convertFieldOrFluxValue } from "@/shared/domain/analysis/chartUnits";
import { Button } from "@/shared/ui/Button";
import { Slider } from "@/shared/ui/Slider";

import {
  canonicalLiveChartColumnKey,
  formatLiveScientificNumber,
} from "../liveChartsPresentation";
import { liveChartsUiStore, useLiveChartsUiSelector } from "../liveChartsUiStore";

export interface LiveChartDeltaStripProps {
  series: readonly ChartSeries[];
  xAxisId: string;
  xUnit: string;
  xExtent: readonly [number, number] | null;
  energyDisplayUnit?: string | null;
  torqueDisplayUnit?: string | null;
  onSendWindowToFft?: (fromSI: number, toSI: number) => void;
}

function sampleSeriesAtX(series: ChartSeries | undefined, targetX: number): number | null {
  if (!series || series.points.length === 0) return null;
  let lo = 0;
  let hi = series.points.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (series.points[mid]!.x < targetX) lo = mid + 1;
    else hi = mid;
  }
  const candidate = series.points[lo]!;
  if (lo > 0) {
    const prev = series.points[lo - 1]!;
    return Math.abs(prev.x - targetX) <= Math.abs(candidate.x - targetX)
      ? prev.y
      : candidate.y;
  }
  return candidate.y;
}

function formatSignedDelta(value: number | null, unit: string, preferredUnit?: string | null): string {
  if (value === null || !Number.isFinite(value)) return "—";
  const prefix = value > 0 ? "+" : "";
  return `${prefix}${formatLiveScientificNumber(value, unit, preferredUnit)}`;
}

/**
 * Synchronized A/B Delta Cursor Readout Strip.
 * Displays t_A, t_B, Δt, 1/Δt, Δ⟨m_z⟩, ΔE_tot, Δτ_max + accessible A/B cursor scrubbers
 * and one-click handoff of [t_A, t_B] to Temporal FFT Analysis.
 */
export function LiveChartDeltaStrip({
  energyDisplayUnit,
  onSendWindowToFft,
  series,
  torqueDisplayUnit,
  xAxisId,
  xExtent,
  xUnit,
}: LiveChartDeltaStripProps) {
  const deltaEnabled = useLiveChartsUiSelector((state) => state.deltaEnabled);
  const cursorAFrac = useLiveChartsUiSelector((state) => state.cursorAFrac);
  const cursorBFrac = useLiveChartsUiSelector((state) => state.cursorBFrac);

  const readout = useMemo(() => {
    if (!deltaEnabled || !xExtent) return null;
    const [xMin, xMax] = xExtent;
    const span = xMax - xMin;
    if (!Number.isFinite(span) || span <= 0) return null;
    const xA = xMin + cursorAFrac * span;
    const xB = xMin + cursorBFrac * span;
    const dx = Math.abs(xB - xA);
    const isTime = xAxisId === "t" || xAxisId === "time" || xUnit === "s";
    const freqHz = isTime && dx > 0 ? 1 / dx : null;

    const findByKey = (keys: readonly string[]) =>
      series.find((item) => keys.includes(canonicalLiveChartColumnKey(item)));

    const mzSeries = findByKey(["mz"]);
    const etotSeries = findByKey(["e_total", "total"]);
    const tauSeries = findByKey(["max_torque_apm", "max_torque", "max_torque_t"]);

    const mzA = sampleSeriesAtX(mzSeries, xA);
    const mzB = sampleSeriesAtX(mzSeries, xB);
    const eA = sampleSeriesAtX(etotSeries, xA);
    const eB = sampleSeriesAtX(etotSeries, xB);
    const tauA = sampleSeriesAtX(tauSeries, xA);
    const tauB = sampleSeriesAtX(tauSeries, xB);

    const rawDTau = tauA !== null && tauB !== null ? tauB - tauA : null;
    const rawTauUnit = tauSeries?.unit ?? "A/m";
    const wantsFlux = torqueDisplayUnit === "mT" || torqueDisplayUnit === "T";
    const convertTorqueToFlux =
      wantsFlux &&
      rawDTau !== null &&
      (rawTauUnit === "A/m" || rawTauUnit === "kA/m" || rawTauUnit === "mA/m");

    return {
      dE: eA !== null && eB !== null ? eB - eA : null,
      dMz: mzA !== null && mzB !== null ? mzB - mzA : null,
      dTau: convertTorqueToFlux
        ? convertFieldOrFluxValue(rawDTau, rawTauUnit, "T")
        : rawDTau,
      dx,
      energyUnit: etotSeries?.unit ?? "J",
      freqHz,
      isTime,
      tauUnit: convertTorqueToFlux ? "T" : rawTauUnit,
      xA,
      xB,
    };
  }, [cursorAFrac, cursorBFrac, deltaEnabled, series, torqueDisplayUnit, xAxisId, xExtent, xUnit]);

  if (!deltaEnabled || !readout) return null;

  const coordUnit = readout.isTime ? xUnit || "s" : "1";
  const formatCoord = (val: number) =>
    readout.isTime
      ? formatLiveScientificNumber(val, coordUnit)
      : Math.round(val).toLocaleString();

  return (
    <div
      aria-label="A/B cursor delta measurements"
      className="fm-lc-delta-strip tabular-nums"
      role="region"
    >
      <span className="fm-lc-delta-strip__title">Cursors A ↔ B</span>

      <span className="fm-lc-delta-kv">
        <span className="fm-lc-delta-kv__k">
          <span className="fm-live-charts__sym">{readout.isTime ? "t" : "x"}</span>
          <sub>A</sub>
        </span>
        <strong>{formatCoord(readout.xA)}</strong>
      </span>

      <span className="fm-lc-delta-kv">
        <span className="fm-lc-delta-kv__k">
          <span className="fm-live-charts__sym">{readout.isTime ? "t" : "x"}</span>
          <sub>B</sub>
        </span>
        <strong>{formatCoord(readout.xB)}</strong>
      </span>

      <span className="fm-lc-delta-kv">
        <span className="fm-lc-delta-kv__k">
          <span className="fm-live-charts__sym">Δ{readout.isTime ? "t" : "x"}</span>
        </span>
        <strong>{formatCoord(readout.dx)}</strong>
      </span>

      {readout.freqHz !== null ? (
        <span className="fm-lc-delta-kv">
          <span className="fm-lc-delta-kv__k">
            1/<span className="fm-live-charts__sym">Δt</span>
          </span>
          <strong>{formatLiveScientificNumber(readout.freqHz, "Hz")}</strong>
        </span>
      ) : null}

      <span aria-hidden="true" className="fm-lc-delta-strip__sep">|</span>

      {readout.dMz !== null ? (
        <span className="fm-lc-delta-kv">
          <span className="fm-lc-delta-kv__k">
            <span className="fm-live-charts__sym">
              Δ⟨m<sub>z</sub>⟩
            </span>
          </span>
          <strong>{formatSignedDelta(readout.dMz, "1")}</strong>
        </span>
      ) : null}

      {readout.dE !== null ? (
        <span className="fm-lc-delta-kv">
          <span className="fm-lc-delta-kv__k">
            <span className="fm-live-charts__sym">
              ΔE<sub>tot</sub>
            </span>
          </span>
          <strong>
            {formatSignedDelta(readout.dE, readout.energyUnit, energyDisplayUnit)}
          </strong>
        </span>
      ) : null}

      {readout.dTau !== null ? (
        <span className="fm-lc-delta-kv">
          <span className="fm-lc-delta-kv__k">
            <span className="fm-live-charts__sym">
              Δτ<sub>max</sub>
            </span>
          </span>
          <strong>
            {formatSignedDelta(readout.dTau, readout.tauUnit, torqueDisplayUnit)}
          </strong>
        </span>
      ) : null}

      <div className="fm-lc-delta-strip__controls">
        <div className="fm-lc-delta-slider" title="Position Cursor A">
          <span>A</span>
          <Slider
            aria-label="Cursor A position"
            className="fm-lc-delta-slider__control"
            max={1000}
            min={0}
            step={1}
            value={[Math.round(cursorAFrac * 1000)]}
            valueText={() => formatCoord(readout.xA)}
            onValueChange={([next]) => {
              if (typeof next === "number") {
                liveChartsUiStore.setDeltaCursors(next / 1000, cursorBFrac);
              }
            }}
          />
        </div>
        <div className="fm-lc-delta-slider" title="Position Cursor B">
          <span>B</span>
          <Slider
            aria-label="Cursor B position"
            className="fm-lc-delta-slider__control"
            max={1000}
            min={0}
            step={1}
            value={[Math.round(cursorBFrac * 1000)]}
            valueText={() => formatCoord(readout.xB)}
            onValueChange={([next]) => {
              if (typeof next === "number") {
                liveChartsUiStore.setDeltaCursors(cursorAFrac, next / 1000);
              }
            }}
          />
        </div>
        {onSendWindowToFft ? (
          <Button
            size="sm"
            title="Send cursor interval [t_A, t_B] to Temporal FFT Analysis"
            type="button"
            variant="ghost"
            disabled={xUnit !== "s" || (xAxisId !== "t" && xAxisId !== "time") || readout.xA >= readout.xB}
            onClick={() => onSendWindowToFft(readout.xA, readout.xB)}
          >
            <Sparkles aria-hidden="true" data-icon="inline-start" size={12} />
            <span>FFT</span>
          </Button>
        ) : null}
      </div>
    </div>
  );
}
