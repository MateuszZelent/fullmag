"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import type { DecodedFmrMap } from "@/kernel/api/codecs/fmrMapCodec";

const MU0 = 4 * Math.PI * 1e-7;
const fieldMt = (value: number) => value * MU0 * 1000;
const format = (value: number) => Number.isFinite(value) ? value.toPrecision(4) : "—";

interface PowerRange { min: number; max: number }

function slicePath(
  values: number[], mask: number[], coordinates: number[],
  xMin: number, xMax: number, power: PowerRange,
): string {
  if (!Number.isFinite(power.min) || !Number.isFinite(power.max)) return "";
  let path = "";
  let connected = false;
  const stride = Math.max(1, Math.ceil(values.length / 1500));
  for (let i = 0; i < values.length; i++) {
    if (mask[i] !== 1) { connected = false; continue; }
    if (i % stride !== 0 && i < values.length - 1) continue;
    const x = xMax > xMin ? 74 + 350 * (coordinates[i] - xMin) / (xMax - xMin) : 249;
    const y = power.max > power.min
      ? 85 - 72 * (values[i] - power.min) / (power.max - power.min) : 49;
    path += `${connected ? "L" : "M"}${x.toFixed(2)},${y.toFixed(2)}${connected ? "" : "h0.01"} `;
    connected = true;
  }
  return path;
}

function SliceChart({ label, xLabel, coordinates, values, mask, power }: {
  label: string; xLabel: string; coordinates: number[];
  values: number[]; mask: number[]; power: PowerRange;
}) {
  let xMin = Infinity;
  let xMax = -Infinity;
  for (const x of coordinates) {
    xMin = Math.min(xMin, x);
    xMax = Math.max(xMax, x);
  }
  const hasPower = Number.isFinite(power.min) && Number.isFinite(power.max);
  return (
    <figure style={{ margin: "8px 0" }}>
      <figcaption>{label} · Power density (W/m³) · {xLabel}</figcaption>
      <svg viewBox="0 0 440 108" role="img" aria-label={`${label}: power density in W/m³ versus ${xLabel}`}
        style={{ width: "100%", height: "auto", display: "block" }}>
        <path d="M74 13 V85 H424" fill="none" stroke="currentColor" opacity=".45" />
        {hasPower && <>
          <text x="69" y={power.max === power.min ? 53 : 17} textAnchor="end" fontSize="11" fill="currentColor">{format(power.max)}</text>
          {power.max !== power.min &&
            <text x="69" y="89" textAnchor="end" fontSize="11" fill="currentColor">{format(power.min)}</text>}
        </>}
        {xMax > xMin ? <>
          <text x="74" y="101" textAnchor="start" fontSize="11" fill="currentColor">{format(xMin)}</text>
          <text x="424" y="101" textAnchor="end" fontSize="11" fill="currentColor">{format(xMax)}</text>
        </> : <text x="249" y="101" textAnchor="middle" fontSize="11" fill="currentColor">{format(xMin)}</text>}
        <path d={slicePath(values, mask, coordinates, xMin, xMax, power)} fill="none"
          stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
      </svg>
    </figure>
  );
}

export function FmrMapView({ map }: { map: DecodedFmrMap }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const rows = map.fieldApm.length;
  const cols = map.frequencyHz.length;
  const [selected, setSelected] = useState({ row: 0, col: 0 });
  const row = Math.min(selected.row, rows - 1);
  const col = Math.min(selected.col, cols - 1);
  const range = useMemo(() => {
    let min = Infinity;
    let max = -Infinity;
    for (let i = 0; i < map.mask.length; i++) {
      if (map.mask[i] !== 1) continue;
      min = Math.min(min, map.powerDensity[i]);
      max = Math.max(max, map.powerDensity[i]);
    }
    return { min, max };
  }, [map]);

  useEffect(() => {
    const element = canvas.current;
    const ctx = element?.getContext("2d");
    if (!element || !ctx) return;
    const width = Math.min(cols, 1024);
    const height = Math.min(rows, 512);
    element.width = width;
    element.height = height;
    const image = ctx.createImageData(width, height);
    const span = range.max - range.min;
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        const r = Math.min(rows - 1, Math.floor((height - 1 - y) * rows / height));
        const c = Math.min(cols - 1, Math.floor(x * cols / width));
        const index = r * cols + c;
        const p = 4 * (y * width + x);
        const t = span > 0 ? Math.max(0, Math.min(1, (map.powerDensity[index] - range.min) / span)) : 0.5;
        const rgb = map.mask[index] === 0 ? [40, 45, 54]
          : map.mask[index] === 2 ? [226, 145, 44]
          : [Math.round(35 + 215 * t), Math.round(78 + 150 * t), Math.round(150 - 110 * t)];
        image.data.set([...rgb, 255], p);
      }
    }
    ctx.putImageData(image, 0, 0);
  }, [map, rows, cols, range]);

  const horizontal = Array.from(map.powerDensity.subarray(row * cols, (row + 1) * cols));
  const horizontalMask = Array.from(map.mask.subarray(row * cols, (row + 1) * cols));
  const vertical = Array.from({ length: rows }, (_, r) => map.powerDensity[r * cols + col]);
  const verticalMask = Array.from({ length: rows }, (_, r) => map.mask[r * cols + col]);
  const index = row * cols + col;
  const first = Math.min(row, rows - 2);
  const stepT = first >= 0 ? MU0 * (map.fieldApm[first + 1] - map.fieldApm[first]) : 0;
  const slope = stepT !== 0 && verticalMask[first] === 1 && verticalMask[first + 1] === 1
    ? (vertical[first + 1] - vertical[first]) / stepT : NaN;
  const sampleState = map.mask[index] === 1 ? "verified" : map.mask[index] === 2 ? "unconverged" : "missing";
  return (
    <section aria-label="FMR field frequency map">
      <strong>FMR power density</strong>
      <p>Frequency {format(map.frequencyHz[col] / 1e9)} GHz · μ₀H {format(fieldMt(map.fieldApm[row]))} mT</p>
      <div style={{ position: "relative" }}>
        <canvas
          ref={canvas}
          aria-label="FMR map. Use the field and frequency sliders to select a sample."
          onPointerDown={(event) => {
            const rect = event.currentTarget.getBoundingClientRect();
            if (!rect.width || !rect.height) return;
            const x = Math.max(0, Math.min(0.999999, (event.clientX - rect.left) / rect.width));
            const y = Math.max(0, Math.min(0.999999, (event.clientY - rect.top) / rect.height));
            setSelected({ col: Math.floor(x * cols), row: rows - 1 - Math.floor(y * rows) });
          }}
          style={{ display: "block", width: "100%", height: 180, imageRendering: "pixelated", cursor: "crosshair" }}
        />
        <span aria-hidden="true" style={{
          position: "absolute", pointerEvents: "none", width: 9, height: 9,
          border: "2px solid white", borderRadius: "50%", transform: "translate(-50%, -50%)",
          left: `${100 * (col + 0.5) / cols}%`, top: `${100 * (rows - row - 0.5) / rows}%`,
        }} />
      </div>
      <p>In sample order · Frequency {format(map.frequencyHz[0] / 1e9)}–{format(map.frequencyHz[cols - 1] / 1e9)} GHz · μ₀H {format(fieldMt(map.fieldApm[0]))}–{format(fieldMt(map.fieldApm[rows - 1]))} mT</p>
      <p>Blue–yellow {format(range.min)}–{format(range.max)} W/m³ · grey missing · orange unconverged</p>
      <label>Field sample
        <input type="range" min={0} max={rows - 1} value={row}
          onChange={event => setSelected({ row: Number(event.target.value), col })} />
      </label>
      <label>Frequency sample
        <input type="range" min={0} max={cols - 1} value={col}
          onChange={event => setSelected({ row, col: Number(event.target.value) })} />
      </label>
      <p role="status">{sampleState} · {map.mask[index] === 1 ? format(map.powerDensity[index]) + " W/m³" : "no verified sample"}</p>
      <SliceChart label="Frequency cut at selected field" xLabel="Frequency (GHz)"
        coordinates={Array.from(map.frequencyHz, hz => hz / 1e9)}
        values={horizontal} mask={horizontalMask} power={range} />
      <SliceChart label="Field cut at selected frequency" xLabel="μ₀H (mT)"
        coordinates={Array.from(map.fieldApm, fieldMt)}
        values={vertical} mask={verticalMask} power={range} />
      {rows > 1 && <p>Δp/Δ(μ₀H) · visits {first + 1}–{first + 2} · {format(slope)} W/(m³·T)</p>}
    </section>
  );
}
