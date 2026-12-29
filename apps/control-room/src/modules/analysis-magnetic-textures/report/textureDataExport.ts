import type { TextureEventWireV2 } from "@/kernel/api/apiTypes";

import type { MagneticTextureTrackPoint, MagneticTextureTrackSeries } from "../magneticTexturesTypes";

export type TexturePlotKind = "trajectory" | "charge" | "radius" | "speed";
export type TextureExportTheme = "publication_light" | "presentation_dark";

export const TEXTURE_PLOT_OPTIONS: readonly {id: TexturePlotKind; label: string}[] = [
  {id:"trajectory", label:"Unwrapped trajectory"},
  {id:"charge", label:"Topological charge vs time"},
  {id:"radius", label:"Core radius vs time"},
  {id:"speed", label:"Speed vs time"},
];

export function selectTextureExportData(
  tracks: readonly MagneticTextureTrackSeries[], events: readonly TextureEventWireV2[], ids: readonly string[],
) {
  const selected = new Set(ids);
  return {
    tracks:tracks.filter(track => selected.has(track.trackId)),
    events:events.filter(event => [...event.before_ids, ...event.after_ids].some(id => selected.has(id))),
  };
}

function xml(value: string): string {
  return value.replace(/[&<>"']/g, char => ({
    "&":"&amp;", "<":"&lt;", ">":"&gt;", '"':"&quot;", "'":"&apos;",
  })[char] ?? char);
}

function coordinates(point: MagneticTextureTrackPoint, kind: TexturePlotKind): readonly [number, number] | null {
  const {timeS, unwrappedXM, unwrappedYM, qLocal, radiusM, vxMS, vyMS} = point;
  let x: number | null;
  let y: number | null;
  if (kind === "trajectory") {
    x = unwrappedXM == null ? null : unwrappedXM * 1e9;
    y = unwrappedYM == null ? null : unwrappedYM * 1e9;
  } else {
    x = timeS * 1e12;
    y = kind === "charge" ? qLocal : kind === "radius" ? (radiusM == null ? null : radiusM * 1e9)
      : vxMS == null || vyMS == null ? null : Math.hypot(vxMS, vyMS);
  }
  return x != null && y != null && Number.isFinite(x) && Number.isFinite(y) ? [x,y] : null;
}

function tick(value: number): string {
  if (Math.abs(value) < 1e-12) return "0";
  return Number(value.toPrecision(4)).toString();
}

/** Render the same measured series for both vector SVG and raster PNG exports. */
export function buildTextureVectorPlot(
  tracks: readonly MagneticTextureTrackSeries[], kind: TexturePlotKind, theme: TextureExportTheme,
): {svg: string | null; reason: string | null; omittedPoints: number} {
  const count = tracks.reduce((n, track) => n + track.points.length, 0);
  if (tracks.length > 100 || count > 20_000) {
    return {svg:null,reason:"Select at most 100 tracks and 20,000 samples for a vector plot. CSV and JSON retain all selected data.",omittedPoints:0};
  }
  let xmin = Infinity, xmax = -Infinity, ymin = Infinity, ymax = -Infinity, omittedPoints = 0;
  const series = tracks.map(track => {
    const runs: Array<Array<readonly [number, number]>> = [];
    let run: Array<readonly [number, number]> | null = null;
    let segment: string | null = null;
    for (const point of track.points) {
      const xy = coordinates(point, kind);
      if (!xy) { omittedPoints++; run = null; segment = null; continue; }
      if (!run || segment !== point.segmentId) {
        run = []; runs.push(run); segment = point.segmentId;
      }
      run.push(xy);
      xmin = Math.min(xmin,xy[0]); xmax = Math.max(xmax,xy[0]);
      ymin = Math.min(ymin,xy[1]); ymax = Math.max(ymax,xy[1]);
    }
    return {id:track.trackId,runs};
  }).filter(series => series.runs.length > 0);
  if (!series.length) return {svg:null,reason:"No finite measurements are available for this plot and selection.",omittedPoints};
  const pad = (min: number, max: number): readonly [number, number] => {
    const delta = max === min ? Math.max(Math.abs(min) * 0.05, 0.5) : (max - min) * 0.04;
    return [min - delta, max + delta];
  };
  [xmin,xmax] = pad(xmin,xmax); [ymin,ymax] = pad(ymin,ymax);
  if (kind === "trajectory") {
    const aspect = (865 - 95) / (460 - 60);
    const xSpan = xmax - xmin, ySpan = ymax - ymin;
    if (xSpan < ySpan * aspect) {
      const extra = (ySpan * aspect - xSpan) / 2;
      xmin -= extra; xmax += extra;
    } else {
      const extra = (xSpan / aspect - ySpan) / 2;
      ymin -= extra; ymax += extra;
    }
  }
  const dark = theme === "presentation_dark";
  const bg = dark ? "#171b24" : "#ffffff", fg = dark ? "#f3f5fa" : "#19212b";
  const grid = dark ? "#384253" : "#dce2e9";
  const colors = dark ? ["#75bbff","#ffad73","#70d9aa","#e3a8ff","#ffe082"] :
    ["#1764aa","#b54a16","#16805c","#7938a5","#946300"];
  const left = 95, right = 865, top = 60, bottom = 460;
  const px = (x: number) => left + (x - xmin) / (xmax - xmin) * (right - left);
  const py = (y: number) => bottom - (y - ymin) / (ymax - ymin) * (bottom - top);
  const f = (v: number) => v.toFixed(2);
  const title = TEXTURE_PLOT_OPTIONS.find(option => option.id === kind)!.label;
  const xLabel = kind === "trajectory" ? "u (nm)" : "Time (ps)";
  const yLabel = kind === "trajectory" ? "v (nm)" : kind === "charge" ? "Q (1)" : kind === "radius" ? "Radius (nm)" : "Speed (m/s)";
  const parts = [
    `<svg xmlns="http://www.w3.org/2000/svg" width="900" height="560" viewBox="0 0 900 560" role="img" aria-label="${xml(title)}">`,
    `<title>${xml(title)}</title><rect width="900" height="560" fill="${bg}"/>`,
    `<g font-family="sans-serif" fill="${fg}" font-size="13"><text x="450" y="32" text-anchor="middle" font-size="19">${xml(title)}</text>`,
  ];
  for (let i=0; i<=5; i++) {
    const x = xmin + (xmax-xmin)*i/5, y = ymin + (ymax-ymin)*i/5;
    parts.push(`<path d="M ${f(px(x))} ${top} V ${bottom} M ${left} ${f(py(y))} H ${right}" fill="none" stroke="${grid}"/>`,
      `<text x="${f(px(x))}" y="482" text-anchor="middle">${tick(x)}</text>`,
      `<text x="84" y="${f(py(y)+4)}" text-anchor="end">${tick(y)}</text>`);
  }
  parts.push(`<path d="M ${left} ${top} V ${bottom} H ${right}" fill="none" stroke="${fg}"/>`,
    `<text x="480" y="512" text-anchor="middle">${xLabel}</text><text transform="translate(22 260) rotate(-90)" text-anchor="middle">${yLabel}</text>`);
  const seriesColor = (index: number) => index < colors.length ? colors[index]! :
    `hsl(${Math.round((index * 137.508) % 360)}, 70%, ${dark ? 72 : 36}%)`;
  series.forEach((s, i) => {
    const color = seriesColor(i);
    parts.push(`<g stroke="${color}" fill="${color}" stroke-width="2"><title>${xml(s.id)}</title>`);
    for (const run of s.runs) {
      if (run.length === 1) {
        parts.push(`<circle cx="${f(px(run[0]![0]))}" cy="${f(py(run[0]![1]))}" r="3"/>`);
      } else {
        const d = run.map(([x,y], j) => `${j ? "L" : "M"} ${f(px(x))} ${f(py(y))}`).join(" ");
        parts.push(`<path d="${d}" fill="none" stroke-linejoin="round"/>`);
        if (run.every(([x,y]) => x === run[0]![0] && y === run[0]![1])) {
          parts.push(`<circle cx="${f(px(run[0]![0]))}" cy="${f(py(run[0]![1]))}" r="3"/>`);
        }
      }
    }
    parts.push("</g>");
  });
  const legend = series.slice(0, 5).map((s, i) => ({label:s.id.length > 16 ? s.id.slice(0, 15) + "…" : s.id,color:seriesColor(i)}));
  legend.forEach(({label,color},i) => {
    const x = 95 + i*155;
    parts.push(`<rect x="${x}" y="532" width="10" height="10" fill="${color}"/><text x="${x+15}" y="541" font-size="11">${xml(label)}</text>`);
  });
  if (series.length > legend.length) parts.push(`<text x="860" y="555" text-anchor="end" font-size="10">+${series.length-legend.length} tracks</text>`);
  parts.push("</g></svg>");
  return {svg:parts.join(""),reason:null,omittedPoints};
}

export async function rasterizeTexturePlot(svg: string): Promise<Blob> {
  const url = URL.createObjectURL(new Blob([svg], {type:"image/svg+xml;charset=utf-8"}));
  try {
    const image = new Image();
    await new Promise<void>((resolve, reject) => {
      image.onload = () => resolve();
      image.onerror = () => reject(new Error("The SVG plot could not be decoded."));
      image.src = url;
    });
    const canvas = document.createElement("canvas");
    canvas.width = 900; canvas.height = 560;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("PNG rendering is unavailable.");
    context.drawImage(image, 0, 0, canvas.width, canvas.height);
    return await new Promise<Blob>((resolve, reject) => canvas.toBlob(
      blob => blob ? resolve(blob) : reject(new Error("PNG encoding failed.")), "image/png",
    ));
  } finally { URL.revokeObjectURL(url); }
}
