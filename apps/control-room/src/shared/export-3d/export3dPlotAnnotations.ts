/**
 * Pure Three.js + Canvas2D builder for publication-grade 3D scientific plot annotations
 * (bounding cage, back-wall gridlines, color-coded X/Y/Z axis rods with 3D arrowheads,
 * tick notches, double-sided forward-reading textured numeric tick & title plaques,
 * colorbar legend plate, and header metadata card) exported directly into GLB / glTF 2.0
 * so models dropped into PowerPoint (PPTX), Blender, or Windows 3D Viewer carry full
 * quantitative axes and units.
 *
 * Uses solid triangulated prism rods & cones (no fragile glTF LINES primitives) because
 * PowerPoint's native 3D renderer drops or hides WebGL-style 1px lines.
 */

import {
  BufferAttribute,
  BufferGeometry,
  CanvasTexture,
  Color,
  DoubleSide,
  Group,
  LinearSRGBColorSpace,
  Mesh,
  MeshBasicMaterial,
  MeshStandardMaterial,
  SRGBColorSpace,
  Vector3,
  type Material,
} from "three";

import { getScalarColorPaletteStops } from "@/shared/visualization/scalarColorPalette";

import { srgbToLinearRgb } from "./export3dColorEvaluator";
import {
  sanitizeGlTfNodeName,
  sanitizeJsonExtrasValue,
  transformPositionByCoordinateTransform,
  type Export3DAxisSpec,
  type Export3DCoordinateTransform,
  type Export3DMaterialStyle,
  type Export3DPlotAnnotations,
  type Export3DRgbTuple,
} from "./export3dTypes";

export interface BuiltPlotAnnotations3D {
  readonly group: Group;
  readonly disposables: readonly { dispose(): void }[];
  readonly materials: readonly Material[];
  readonly meshCount: number;
  readonly vertexCount: number;
  readonly triangleCount: number;
}

const UNICODE_MINUS = "\u2212";

const DEFAULT_X_AXIS_COLOR: Export3DRgbTuple = [0.92, 0.38, 0.45]; // coral / red (+X / k_z)
const DEFAULT_Y_AXIS_COLOR: Export3DRgbTuple = [0.22, 0.78, 0.56]; // emerald / teal (+Y / k_y)
const DEFAULT_Z_AXIS_COLOR: Export3DRgbTuple = [0.46, 0.62, 0.98]; // periwinkle / blue (+Z / f)

interface TriMeshBuilder {
  positions: number[];
  normals: number[];
  colors: number[];
  indices: number[];
}

function createTriBuilder(): TriMeshBuilder {
  return { positions: [], normals: [], colors: [], indices: [] };
}

function pushQuad(
  b: TriMeshBuilder,
  p0: Vector3,
  p1: Vector3,
  p2: Vector3,
  p3: Vector3,
  n: Vector3,
  linRgb: readonly [number, number, number],
): void {
  const base = b.positions.length / 3;
  const pts = [p0, p1, p2, p3];
  for (const p of pts) {
    b.positions.push(p.x, p.y, p.z);
    b.normals.push(n.x, n.y, n.z);
    b.colors.push(linRgb[0], linRgb[1], linRgb[2]);
  }
  b.indices.push(base, base + 1, base + 2, base, base + 2, base + 3);
}

function basisPerp(dir: Vector3): [Vector3, Vector3] {
  const ref = Math.abs(dir.z) < 0.9 ? new Vector3(0, 0, 1) : new Vector3(1, 0, 0);
  const u = new Vector3().crossVectors(dir, ref).normalize();
  const v = new Vector3().crossVectors(dir, u).normalize();
  return [u, v];
}

/** Appends a solid 4-sided 3D rectangular prism rod between `a` and `b` with half-width `radius`. */
function addSolidRod(
  b: TriMeshBuilder,
  a: Vector3,
  end: Vector3,
  radius: number,
  srgb: Export3DRgbTuple,
): void {
  const delta = new Vector3().subVectors(end, a);
  const len = delta.length();
  if (len <= 1e-9 || radius <= 0) return;
  const dir = delta.clone().divideScalar(len);
  const [u, v] = basisPerp(dir);
  const linRgb = srgbToLinearRgb(srgb);

  const offsets = [
    new Vector3().addScaledVector(u, radius).addScaledVector(v, radius),
    new Vector3().addScaledVector(u, -radius).addScaledVector(v, radius),
    new Vector3().addScaledVector(u, -radius).addScaledVector(v, -radius),
    new Vector3().addScaledVector(u, radius).addScaledVector(v, -radius),
  ];
  const aRing = offsets.map((o) => a.clone().add(o));
  const bRing = offsets.map((o) => end.clone().add(o));

  const sideNormals = [
    v.clone(),
    u.clone().negate(),
    v.clone().negate(),
    u.clone(),
  ];

  for (let i = 0; i < 4; i += 1) {
    const j = (i + 1) % 4;
    pushQuad(b, aRing[i]!, bRing[i]!, bRing[j]!, aRing[j]!, sideNormals[i]!, linRgb);
  }
  // End caps
  pushQuad(b, aRing[0]!, aRing[1]!, aRing[2]!, aRing[3]!, dir.clone().negate(), linRgb);
  pushQuad(b, bRing[3]!, bRing[2]!, bRing[1]!, bRing[0]!, dir, linRgb);
}

/** Appends a solid 8-segment 3D conical arrowhead starting at `base` pointing along `dir`. */
function addSolidCone(
  b: TriMeshBuilder,
  baseCenter: Vector3,
  dir: Vector3,
  radius: number,
  height: number,
  srgb: Export3DRgbTuple,
): void {
  const unitDir = dir.clone().normalize();
  const [u, v] = basisPerp(unitDir);
  const tip = baseCenter.clone().addScaledVector(unitDir, height);
  const linRgb = srgbToLinearRgb(srgb);
  const segs = 8;
  const ring: Vector3[] = [];
  for (let i = 0; i < segs; i += 1) {
    const theta = (i / segs) * Math.PI * 2;
    ring.push(
      baseCenter
        .clone()
        .addScaledVector(u, Math.cos(theta) * radius)
        .addScaledVector(v, Math.sin(theta) * radius),
    );
  }

  for (let i = 0; i < segs; i += 1) {
    const p0 = ring[i]!;
    const p1 = ring[(i + 1) % segs]!;
    const e1 = new Vector3().subVectors(p1, p0);
    const e2 = new Vector3().subVectors(tip, p0);
    const n = new Vector3().crossVectors(e1, e2).normalize();
    const baseIdx = b.positions.length / 3;
    for (const p of [p0, p1, tip]) {
      b.positions.push(p.x, p.y, p.z);
      b.normals.push(n.x, n.y, n.z);
      b.colors.push(linRgb[0], linRgb[1], linRgb[2]);
    }
    b.indices.push(baseIdx, baseIdx + 1, baseIdx + 2);
  }

  // Base cap
  const negDir = unitDir.clone().negate();
  const centerIdx = b.positions.length / 3;
  b.positions.push(baseCenter.x, baseCenter.y, baseCenter.z);
  b.normals.push(negDir.x, negDir.y, negDir.z);
  b.colors.push(linRgb[0], linRgb[1], linRgb[2]);
  for (let i = 0; i < segs; i += 1) {
    const p = ring[i]!;
    b.positions.push(p.x, p.y, p.z);
    b.normals.push(negDir.x, negDir.y, negDir.z);
    b.colors.push(linRgb[0], linRgb[1], linRgb[2]);
  }
  for (let i = 0; i < segs; i += 1) {
    const next = (i + 1) % segs;
    b.indices.push(centerIdx, centerIdx + 1 + next, centerIdx + 1 + i);
  }
}

function finalizeTriBuilderGeometry(b: TriMeshBuilder): BufferGeometry {
  const geom = new BufferGeometry();
  geom.setAttribute("position", new BufferAttribute(Float32Array.from(b.positions), 3));
  geom.setAttribute("normal", new BufferAttribute(Float32Array.from(b.normals), 3));
  geom.setAttribute("color", new BufferAttribute(Float32Array.from(b.colors), 3));
  geom.setIndex(new BufferAttribute(Uint32Array.from(b.indices), 1));
  return geom;
}

function computeNiceAxisTicks(min: number, max: number, targetCount = 5): number[] {
  if (!Number.isFinite(min) || !Number.isFinite(max) || max <= min) {
    return [min];
  }
  const range = max - min;
  const roughStep = range / Math.max(2, targetCount - 1);
  const mag = Math.pow(10, Math.floor(Math.log10(roughStep)));
  const norm = roughStep / mag;
  const niceNorm = norm <= 1.5 ? 1 : norm <= 3 ? 2 : norm <= 7 ? 5 : 10;
  const step = niceNorm * mag;
  const first = Math.ceil((min - step * 1e-6) / step) * step;
  const ticks: number[] = [];
  for (let v = first; v <= max + step * 1e-6 && ticks.length < 12; v += step) {
    ticks.push(Math.abs(v) < step * 1e-6 ? 0 : v);
  }
  return ticks.length >= 2 ? ticks : [min, 0.5 * (min + max), max];
}

function formatTickValue(value: number, decimals: number): string {
  if (!Number.isFinite(value)) return "";
  const cleaned = Math.abs(value) < Math.pow(10, -(decimals + 1)) ? 0 : value;
  return cleaned.toFixed(decimals).replace(/^-/, UNICODE_MINUS);
}

function inferTickDecimals(min: number, max: number, explicit?: number): number {
  if (explicit !== undefined) return Math.max(0, Math.min(4, Math.round(explicit)));
  const span = Math.abs(max - min);
  if (span >= 40) return 0;
  if (span >= 4) return 1;
  return 2;
}

/**
 * Builds a thin two-face 3D plaque (front face + back face with corrected horizontal UVs)
 * so textured labels & colorbars read left-to-right from BOTH sides when rotated 360° in PowerPoint!
 */
function createTwoSidedPlaqueGeometry(
  center: Vector3,
  right: Vector3,
  up: Vector3,
  width: number,
  height: number,
  halfThickness: number,
): BufferGeometry {
  const rUnit = right.clone().normalize();
  const uUnit = up.clone().normalize();
  const nUnit = new Vector3().crossVectors(rUnit, uUnit).normalize();
  const hw = width * 0.5;
  const hh = height * 0.5;

  const corner = (sx: number, sy: number, sn: number) =>
    center
      .clone()
      .addScaledVector(rUnit, sx * hw)
      .addScaledVector(uUnit, sy * hh)
      .addScaledVector(nUnit, sn * halfThickness);

  // Front face (+normal)
  const f0 = corner(-1, -1, 1);
  const f1 = corner(1, -1, 1);
  const f2 = corner(1, 1, 1);
  const f3 = corner(-1, 1, 1);

  // Back face (-normal, mirrored horizontally so text reads forward when viewed from behind!)
  const b0 = corner(1, -1, -1);
  const b1 = corner(-1, -1, -1);
  const b2 = corner(-1, 1, -1);
  const b3 = corner(1, 1, -1);

  const positions = new Float32Array([
    f0.x, f0.y, f0.z, f1.x, f1.y, f1.z, f2.x, f2.y, f2.z, f3.x, f3.y, f3.z,
    b0.x, b0.y, b0.z, b1.x, b1.y, b1.z, b2.x, b2.y, b2.z, b3.x, b3.y, b3.z,
  ]);
  const normals = new Float32Array([
    nUnit.x, nUnit.y, nUnit.z, nUnit.x, nUnit.y, nUnit.z, nUnit.x, nUnit.y, nUnit.z, nUnit.x, nUnit.y, nUnit.z,
    -nUnit.x, -nUnit.y, -nUnit.z, -nUnit.x, -nUnit.y, -nUnit.z, -nUnit.x, -nUnit.y, -nUnit.z, -nUnit.x, -nUnit.y, -nUnit.z,
  ]);
  const uvs = new Float32Array([
    0, 0, 1, 0, 1, 1, 0, 1,
    0, 0, 1, 0, 1, 1, 0, 1,
  ]);
  const indices = new Uint32Array([0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7]);

  const geom = new BufferGeometry();
  geom.setAttribute("position", new BufferAttribute(positions, 3));
  geom.setAttribute("normal", new BufferAttribute(normals, 3));
  geom.setAttribute("uv", new BufferAttribute(uvs, 2));
  geom.setIndex(new BufferAttribute(indices, 1));
  return geom;
}

function tryCreateCanvas(width: number, height: number): {
  canvas: HTMLCanvasElement;
  ctx: CanvasRenderingContext2D;
} | null {
  if (typeof document === "undefined") return null;
  try {
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext("2d");
    if (!ctx || typeof ctx.fillText !== "function") return null;
    return { canvas, ctx };
  } catch {
    return null;
  }
}

function renderTextPlaqueTexture(params: {
  readonly text: string;
  readonly subtitle?: string;
  readonly accentCss?: string;
  readonly fontSizePx: number;
  readonly bold?: boolean;
  readonly theme: "light" | "dark";
}): { readonly texture: CanvasTexture; readonly aspect: number } | null {
  const { text, subtitle, accentCss, fontSizePx, bold = false, theme } = params;
  const probe = tryCreateCanvas(32, 32);
  if (!probe) return null;

  const weight = bold ? "700" : "600";
  const fontFamily = "system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif";
  const primaryFont = `${weight} ${fontSizePx}px ${fontFamily}`;
  const subFontSize = Math.max(14, Math.round(fontSizePx * 0.68));
  const subFont = `500 ${subFontSize}px ${fontFamily}`;

  probe.ctx.font = primaryFont;
  const mainW = Math.max(24, Math.ceil(probe.ctx.measureText(text).width));
  let subW = 0;
  if (subtitle) {
    probe.ctx.font = subFont;
    subW = Math.ceil(probe.ctx.measureText(subtitle).width);
  }

  const padX = Math.round(fontSizePx * 0.55);
  const padY = Math.round(fontSizePx * 0.34);
  const w = Math.max(64, Math.min(1024, Math.max(mainW, subW) + padX * 2));
  const h = Math.max(
    40,
    Math.min(256, Math.round(fontSizePx * 1.25 + (subtitle ? subFontSize * 1.35 : 0) + padY * 2)),
  );

  const built = tryCreateCanvas(w, h);
  if (!built) return null;
  const { canvas, ctx } = built;

  const bg = theme === "light" ? "rgba(255, 255, 255, 0.94)" : "rgba(22, 24, 38, 0.92)";
  const border = accentCss ?? (theme === "light" ? "rgba(30, 41, 59, 0.28)" : "rgba(180, 190, 254, 0.36)");
  const ink = theme === "light" ? "rgb(15, 23, 42)" : "rgb(241, 245, 249)";
  const subInk = theme === "light" ? "rgb(71, 85, 105)" : "rgb(203, 213, 225)";

  ctx.clearRect(0, 0, w, h);
  const r = Math.min(14, h * 0.28);
  ctx.beginPath();
  ctx.moveTo(r, 2);
  ctx.lineTo(w - r, 2);
  ctx.quadraticCurveTo(w - 2, 2, w - 2, r);
  ctx.lineTo(w - 2, h - r);
  ctx.quadraticCurveTo(w - 2, h - 2, w - r, h - 2);
  ctx.lineTo(r, h - 2);
  ctx.quadraticCurveTo(2, h - 2, 2, h - r);
  ctx.lineTo(2, r);
  ctx.quadraticCurveTo(2, 2, r, 2);
  ctx.closePath();
  ctx.fillStyle = bg;
  ctx.fill();
  ctx.strokeStyle = border;
  ctx.lineWidth = 3;
  ctx.stroke();

  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  if (subtitle) {
    ctx.font = primaryFont;
    ctx.fillStyle = accentCss ?? ink;
    ctx.fillText(text, w * 0.5, padY + fontSizePx * 0.58);
    ctx.font = subFont;
    ctx.fillStyle = subInk;
    ctx.fillText(subtitle, w * 0.5, h - padY - subFontSize * 0.52);
  } else {
    ctx.font = primaryFont;
    ctx.fillStyle = accentCss ?? ink;
    ctx.fillText(text, w * 0.5, h * 0.52);
  }

  const texture = new CanvasTexture(canvas);
  texture.colorSpace = SRGBColorSpace;
  texture.needsUpdate = true;
  return { texture, aspect: w / h };
}

function renderColorbarPlaqueTexture(params: {
  readonly title: string;
  readonly min: number;
  readonly max: number;
  readonly unit: string;
  readonly palette: Export3DPlotAnnotations["colorbar"] extends infer C
    ? C extends { readonly palette: infer P }
      ? P
      : never
    : never;
  readonly decimals: number;
  readonly highlightValue?: number;
  readonly theme: "light" | "dark";
}): { readonly texture: CanvasTexture; readonly aspect: number } | null {
  const w = 220;
  const h = 440;
  const built = tryCreateCanvas(w, h);
  if (!built) return null;
  const { canvas, ctx } = built;
  const { title, min, max, unit, palette, decimals, highlightValue, theme } = params;

  const bg = theme === "light" ? "rgba(255, 255, 255, 0.95)" : "rgba(22, 24, 38, 0.92)";
  const border = theme === "light" ? "rgba(30, 41, 59, 0.25)" : "rgba(180, 190, 254, 0.34)";
  const ink = theme === "light" ? "rgb(15, 23, 42)" : "rgb(241, 245, 249)";
  const muted = theme === "light" ? "rgb(51, 65, 85)" : "rgb(203, 213, 225)";

  ctx.clearRect(0, 0, w, h);
  ctx.fillStyle = bg;
  ctx.strokeStyle = border;
  ctx.lineWidth = 3;
  ctx.fillRect(2, 2, w - 4, h - 4);
  ctx.strokeRect(2, 2, w - 4, h - 4);

  const fontFamily = "system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif";
  ctx.fillStyle = ink;
  ctx.font = `700 24px ${fontFamily}`;
  ctx.textAlign = "center";
  ctx.textBaseline = "top";
  ctx.fillText(title, w * 0.5, 16);

  const barX = 28;
  const barY = 58;
  const barW = 46;
  const barH = h - 84;
  const grad = ctx.createLinearGradient(0, barY + barH, 0, barY);
  const stops = getScalarColorPaletteStops(palette === "twilight" ? "viridis" : palette);
  stops.forEach((stop, idx) => {
    grad.addColorStop(
      idx / Math.max(1, stops.length - 1),
      `rgb(${Math.round(stop[0] * 255)}, ${Math.round(stop[1] * 255)}, ${Math.round(stop[2] * 255)})`,
    );
  });
  ctx.fillStyle = grad;
  ctx.fillRect(barX, barY, barW, barH);
  ctx.strokeStyle = border;
  ctx.lineWidth = 2;
  ctx.strokeRect(barX, barY, barW, barH);

  // Numeric ticks along right edge of colorbar
  const ticks = computeNiceAxisTicks(min, max, 5);
  const span = Math.max(1e-9, max - min);
  ctx.font = `600 20px ${fontFamily}`;
  ctx.textAlign = "left";
  ctx.textBaseline = "middle";
  for (const tv of ticks) {
    const frac = Math.max(0, Math.min(1, (tv - min) / span));
    const ty = barY + barH * (1 - frac);
    ctx.strokeStyle = muted;
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.moveTo(barX + barW, ty);
    ctx.lineTo(barX + barW + 8, ty);
    ctx.stroke();
    ctx.fillStyle = muted;
    ctx.fillText(`${formatTickValue(tv, decimals)} ${unit}`.trim(), barX + barW + 14, ty);
  }

  if (highlightValue != null && Number.isFinite(highlightValue) && highlightValue >= min && highlightValue <= max) {
    const frac = (highlightValue - min) / span;
    const hy = barY + barH * (1 - frac);
    ctx.strokeStyle = "rgb(168, 85, 247)";
    ctx.lineWidth = 4;
    ctx.beginPath();
    ctx.moveTo(barX - 8, hy);
    ctx.lineTo(barX + barW + 8, hy);
    ctx.stroke();
  }

  const texture = new CanvasTexture(canvas);
  texture.colorSpace = SRGBColorSpace;
  texture.needsUpdate = true;
  return { texture, aspect: w / h };
}

function srgbTupleToCss(rgb: Export3DRgbTuple, theme: "light" | "dark"): string {
  // Slightly darken bright accents on light cards for crisp publication contrast
  const factor = theme === "light" ? 0.78 : 1.0;
  return `rgb(${Math.round(rgb[0] * 255 * factor)}, ${Math.round(rgb[1] * 255 * factor)}, ${Math.round(rgb[2] * 255 * factor)})`;
}

function createAnnotationMaterial(
  style: Export3DMaterialStyle,
  vertexColors: boolean,
  opacity = 1,
  texture?: CanvasTexture | null,
  fallbackRgb: Export3DRgbTuple = [0.22, 0.26, 0.34],
): Material {
  const linear = srgbToLinearRgb(fallbackRgb);
  if (style === "pbr") {
    return new MeshStandardMaterial({
      color: texture || vertexColors ? new Color(1, 1, 1) : new Color().setRGB(linear[0], linear[1], linear[2], LinearSRGBColorSpace),
      map: texture ?? null,
      vertexColors,
      roughness: 0.6,
      metalness: 0.0,
      transparent: opacity < 1 || Boolean(texture),
      opacity,
      alphaTest: texture ? 0.04 : 0,
      side: DoubleSide,
    });
  }
  return new MeshBasicMaterial({
    color: texture || vertexColors ? new Color(1, 1, 1) : new Color().setRGB(linear[0], linear[1], linear[2], LinearSRGBColorSpace),
    map: texture ?? null,
    vertexColors,
    transparent: opacity < 1 || Boolean(texture),
    opacity,
    alphaTest: texture ? 0.04 : 0,
    side: DoubleSide,
  });
}

/**
 * Builds the complete Three.js `Group` containing solid 3D scientific bounding cage,
 * back-wall gridlines, color-coded X/Y/Z axis rods & arrowheads, tick notches,
 * two-sided textured numeric tick/axis labels, optional colorbar plate, and optional header card.
 */
export function buildExport3DPlotAnnotationsGroup(params: {
  readonly annotations: Export3DPlotAnnotations;
  readonly coordinateTransform: Export3DCoordinateTransform;
  readonly materialStyle: Export3DMaterialStyle;
  readonly usedNodeNames: Set<string>;
}): BuiltPlotAnnotations3D {
  const { annotations, coordinateTransform, materialStyle, usedNodeNames } = params;
  const theme = annotations.labelTheme ?? "light";
  const disposables: { dispose(): void }[] = [];
  const materials: Material[] = [];
  let meshCount = 0;
  let vertexCount = 0;
  let triangleCount = 0;

  const toScene = (x: number, y: number, z: number): Vector3 => {
    const [sx, sy, sz] = transformPositionByCoordinateTransform(x, y, z, coordinateTransform);
    return new Vector3(sx, sy, sz);
  };

  const bMin = toScene(annotations.boxMin[0], annotations.boxMin[1], annotations.boxMin[2]);
  const bMax = toScene(annotations.boxMax[0], annotations.boxMax[1], annotations.boxMax[2]);
  const minX = Math.min(bMin.x, bMax.x);
  const maxX = Math.max(bMin.x, bMax.x);
  const minY = Math.min(bMin.y, bMax.y);
  const maxY = Math.max(bMin.y, bMax.y);
  const minZ = Math.min(bMin.z, bMax.z);
  const maxZ = Math.max(bMin.z, bMax.z);

  const sx = Math.max(1e-4, maxX - minX);
  const sy = Math.max(1e-4, maxY - minY);
  const sz = Math.max(1e-4, maxZ - minZ);
  const diag = Math.hypot(sx, sy, sz);

  const axisRadius = Math.max(1e-4, diag * 0.0055);
  const cageRadius = Math.max(1e-4, diag * 0.0028);
  const gridRadius = Math.max(1e-4, diag * 0.0014);
  const tickLen = diag * 0.026;
  const arrowOverhang = diag * 0.055;
  const arrowHeight = diag * 0.042;
  const arrowRadius = axisRadius * 2.55;

  const xColor = annotations.xAxis.color ?? DEFAULT_X_AXIS_COLOR;
  const yColor = annotations.yAxis.color ?? DEFAULT_Y_AXIS_COLOR;
  const zColor = annotations.zAxis.color ?? DEFAULT_Z_AXIS_COLOR;
  const cageColor: Export3DRgbTuple = theme === "light" ? [0.32, 0.37, 0.46] : [0.58, 0.64, 0.78];
  const gridColor: Export3DRgbTuple = theme === "light" ? [0.62, 0.67, 0.75] : [0.36, 0.41, 0.54];

  const group = new Group();
  group.name = sanitizeGlTfNodeName("fullmag_plot_axes_hud", usedNodeNames, "plot_axes_hud");
  group.userData = {
    fullmag: sanitizeJsonExtrasValue({
      role: "plot_annotations_hud",
      x_axis: annotations.xAxis.label,
      y_axis: annotations.yAxis.label,
      z_axis: annotations.zAxis.label,
      x_range: annotations.xAxis.domainRange,
      y_range: annotations.yAxis.domainRange,
      z_range: annotations.zAxis.domainRange,
      header_title: annotations.headerTitle ?? null,
      header_subtitle: annotations.headerSubtitle ?? null,
    }),
  };

  // 1. Solid 3D Axes + Bounding Cage + Back-Wall Gridlines
  const axesBuilder = createTriBuilder();
  const gridBuilder = createTriBuilder();

  // Principal colored axes on front-left-bottom corner (minX, minY, minZ)
  const origin = new Vector3(minX, minY, minZ);
  const xEnd = new Vector3(maxX + arrowOverhang, minY, minZ);
  const yEnd = new Vector3(minX, maxY + arrowOverhang, minZ);
  const zEnd = new Vector3(minX, minY, maxZ + arrowOverhang);

  addSolidRod(axesBuilder, origin, xEnd, axisRadius, xColor);
  addSolidCone(axesBuilder, xEnd, new Vector3(1, 0, 0), arrowRadius, arrowHeight, xColor);

  addSolidRod(axesBuilder, origin, yEnd, axisRadius, yColor);
  addSolidCone(axesBuilder, yEnd, new Vector3(0, 1, 0), arrowRadius, arrowHeight, yColor);

  addSolidRod(axesBuilder, origin, zEnd, axisRadius, zColor);
  addSolidCone(axesBuilder, zEnd, new Vector3(0, 0, 1), arrowRadius, arrowHeight, zColor);

  // Remaining 9 bounding-box perimeter edges
  const corners = [
    new Vector3(minX, minY, minZ),
    new Vector3(maxX, minY, minZ),
    new Vector3(maxX, maxY, minZ),
    new Vector3(minX, maxY, minZ),
    new Vector3(minX, minY, maxZ),
    new Vector3(maxX, minY, maxZ),
    new Vector3(maxX, maxY, maxZ),
    new Vector3(minX, maxY, maxZ),
  ];
  const cageEdges: readonly [number, number][] = [
    [1, 2],
    [2, 3],
    [4, 5],
    [5, 6],
    [6, 7],
    [7, 4],
    [1, 5],
    [2, 6],
    [3, 7],
  ];
  for (const [i, j] of cageEdges) {
    addSolidRod(axesBuilder, corners[i]!, corners[j]!, cageRadius, cageColor);
  }

  // Helper to resolve axis ticks + tick placement
  const resolveTicks = (spec: Export3DAxisSpec): { values: number[]; decimals: number } => {
    const [dMin, dMax] = spec.domainRange;
    const values =
      spec.ticks && spec.ticks.length >= 2 ? [...spec.ticks] : computeNiceAxisTicks(dMin, dMax, 5);
    return { values, decimals: inferTickDecimals(dMin, dMax, spec.decimals) };
  };

  const xTicks = resolveTicks(annotations.xAxis);
  const yTicks = resolveTicks(annotations.yAxis);
  const zTicks = resolveTicks(annotations.zAxis);

  const fracOf = (v: number, range: readonly [number, number]) => {
    const span = range[1] - range[0];
    return Math.abs(span) > 1e-12 ? Math.max(0, Math.min(1, (v - range[0]) / span)) : 0;
  };

  // Floor & back-wall gridlines (back walls at x = minX and y = maxY, floor at z = minZ)
  for (const xv of xTicks.values) {
    const t = fracOf(xv, annotations.xAxis.domainRange);
    const px = minX + t * sx;
    // Tick notch outward along -Y
    addSolidRod(
      axesBuilder,
      new Vector3(px, minY, minZ),
      new Vector3(px, minY - tickLen, minZ),
      cageRadius * 1.15,
      xColor,
    );
    if (t > 0.02 && t < 0.98) {
      // Floor line across Y + back wall line up Z at y = maxY
      addSolidRod(gridBuilder, new Vector3(px, minY, minZ), new Vector3(px, maxY, minZ), gridRadius, gridColor);
      addSolidRod(gridBuilder, new Vector3(px, maxY, minZ), new Vector3(px, maxY, maxZ), gridRadius, gridColor);
    }
  }
  for (const yv of yTicks.values) {
    const t = fracOf(yv, annotations.yAxis.domainRange);
    const py = minY + t * sy;
    // Tick notch outward along -X (on the Y-axis edge) and +X (on front-right edge)
    addSolidRod(
      axesBuilder,
      new Vector3(minX, py, minZ),
      new Vector3(minX - tickLen, py, minZ),
      cageRadius * 1.15,
      yColor,
    );
    if (t > 0.02 && t < 0.98) {
      // Floor line across X + back wall line up Z at x = minX
      addSolidRod(gridBuilder, new Vector3(minX, py, minZ), new Vector3(maxX, py, minZ), gridRadius, gridColor);
      addSolidRod(gridBuilder, new Vector3(minX, py, minZ), new Vector3(minX, py, maxZ), gridRadius, gridColor);
    }
  }
  for (const zv of zTicks.values) {
    const t = fracOf(zv, annotations.zAxis.domainRange);
    const pz = minZ + t * sz;
    // Tick notch outward along -X/-Y diagonal
    addSolidRod(
      axesBuilder,
      new Vector3(minX, minY, pz),
      new Vector3(minX - tickLen * 0.72, minY - tickLen * 0.72, pz),
      cageRadius * 1.15,
      zColor,
    );
    if (t > 0.02 && t < 0.98) {
      // Horizontal lines across both back walls
      addSolidRod(gridBuilder, new Vector3(minX, minY, pz), new Vector3(minX, maxY, pz), gridRadius, gridColor);
      addSolidRod(gridBuilder, new Vector3(minX, maxY, pz), new Vector3(maxX, maxY, pz), gridRadius, gridColor);
    }
  }

  const addSolidGroupMesh = (b: TriMeshBuilder, name: string, opacity: number) => {
    if (b.indices.length === 0) return;
    const geom = finalizeTriBuilderGeometry(b);
    const mat = createAnnotationMaterial(materialStyle, true, opacity);
    disposables.push(geom, mat);
    materials.push(mat);
    const mesh = new Mesh(geom, mat);
    mesh.name = sanitizeGlTfNodeName(name, usedNodeNames, name);
    group.add(mesh);
    meshCount += 1;
    vertexCount += b.positions.length / 3;
    triangleCount += b.indices.length / 3;
  };

  addSolidGroupMesh(axesBuilder, "plot_axes_cage_rods", 1);
  addSolidGroupMesh(gridBuilder, "plot_backwall_grid", 0.55);

  // 2. Two-sided Textured 3D Label Plaques (numeric tick labels, axis titles, colorbar, header)
  const addLabelPlaque = (opts: {
    readonly name: string;
    readonly text: string;
    readonly subtitle?: string;
    readonly center: Vector3;
    readonly right: Vector3;
    readonly up: Vector3;
    readonly heightWorld: number;
    readonly fontSizePx: number;
    readonly bold?: boolean;
    readonly accentColor?: Export3DRgbTuple;
  }) => {
    const texResult = renderTextPlaqueTexture({
      text: opts.text,
      subtitle: opts.subtitle,
      accentCss: opts.accentColor ? srgbTupleToCss(opts.accentColor, theme) : undefined,
      fontSizePx: opts.fontSizePx,
      bold: opts.bold,
      theme,
    });
    const aspect = texResult?.aspect ?? Math.max(1.2, opts.text.length * 0.58);
    const widthWorld = opts.heightWorld * aspect;
    const geom = createTwoSidedPlaqueGeometry(
      opts.center,
      opts.right,
      opts.up,
      widthWorld,
      opts.heightWorld,
      Math.max(1e-4, diag * 0.0012),
    );
    const mat = createAnnotationMaterial(
      materialStyle,
      false,
      1,
      texResult?.texture ?? null,
      opts.accentColor ?? cageColor,
    );
    disposables.push(geom, mat);
    if (texResult?.texture) disposables.push(texResult.texture);
    materials.push(mat);
    const mesh = new Mesh(geom, mat);
    mesh.name = sanitizeGlTfNodeName(opts.name, usedNodeNames, "axis_label");
    mesh.userData = {
      fullmag: sanitizeJsonExtrasValue({
        role: "plot_label",
        text: opts.text,
        ...(opts.subtitle ? { subtitle: opts.subtitle } : {}),
      }),
    };
    group.add(mesh);
    meshCount += 1;
    vertexCount += 8;
    triangleCount += 4;
  };

  const tickLabelH = diag * 0.044;
  const axisTitleH = diag * 0.056;
  const zUp = new Vector3(0, 0, 1);

  // X-axis tick labels & title (along front bottom edge y = minY, standing upright in XZ plane)
  for (let i = 0; i < xTicks.values.length; i += 1) {
    const xv = xTicks.values[i]!;
    const px = minX + fracOf(xv, annotations.xAxis.domainRange) * sx;
    addLabelPlaque({
      name: `x_tick_${i}`,
      text: formatTickValue(xv, xTicks.decimals),
      center: new Vector3(px, minY - tickLen * 2.4, minZ),
      right: new Vector3(1, 0, 0),
      up: zUp,
      heightWorld: tickLabelH,
      fontSizePx: 26,
    });
  }
  addLabelPlaque({
    name: "x_axis_title",
    text: annotations.xAxis.label,
    center: new Vector3(0.5 * (minX + maxX), minY - tickLen * 5.2, minZ),
    right: new Vector3(1, 0, 0),
    up: zUp,
    heightWorld: axisTitleH,
    fontSizePx: 30,
    bold: true,
    accentColor: xColor,
  });

  // Y-axis tick labels & title (along left bottom edge x = minX, standing upright in YZ plane)
  for (let i = 0; i < yTicks.values.length; i += 1) {
    const yv = yTicks.values[i]!;
    const py = minY + fracOf(yv, annotations.yAxis.domainRange) * sy;
    addLabelPlaque({
      name: `y_tick_${i}`,
      text: formatTickValue(yv, yTicks.decimals),
      center: new Vector3(minX - tickLen * 2.4, py, minZ),
      right: new Vector3(0, -1, 0),
      up: zUp,
      heightWorld: tickLabelH,
      fontSizePx: 26,
    });
  }
  addLabelPlaque({
    name: "y_axis_title",
    text: annotations.yAxis.label,
    center: new Vector3(minX - tickLen * 5.2, 0.5 * (minY + maxY), minZ),
    right: new Vector3(0, -1, 0),
    up: zUp,
    heightWorld: axisTitleH,
    fontSizePx: 30,
    bold: true,
    accentColor: yColor,
  });

  // Z-axis (vertical frequency / z) tick labels & title along (minX, minY, z)
  const zLabelRight = new Vector3(1, -1, 0).normalize();
  for (let i = 0; i < zTicks.values.length; i += 1) {
    const zv = zTicks.values[i]!;
    const pz = minZ + fracOf(zv, annotations.zAxis.domainRange) * sz;
    addLabelPlaque({
      name: `z_tick_${i}`,
      text: formatTickValue(zv, zTicks.decimals),
      center: new Vector3(minX - tickLen * 2.4, minY - tickLen * 2.4, pz),
      right: zLabelRight,
      up: zUp,
      heightWorld: tickLabelH,
      fontSizePx: 26,
    });
  }
  addLabelPlaque({
    name: "z_axis_title",
    text: annotations.zAxis.label,
    center: new Vector3(minX, minY, maxZ + arrowOverhang + arrowHeight + axisTitleH * 0.9),
    right: zLabelRight,
    up: zUp,
    heightWorld: axisTitleH,
    fontSizePx: 30,
    bold: true,
    accentColor: zColor,
  });

  // 3. Optional 3D Colorbar Legend Plate beside the +X / back-right corner
  if (annotations.colorbar) {
    const cb = annotations.colorbar;
    const cbDecimals = inferTickDecimals(cb.min, cb.max, cb.decimals);
    const cbTex = renderColorbarPlaqueTexture({
      title: cb.title,
      min: cb.min,
      max: cb.max,
      unit: cb.unit,
      palette: cb.palette,
      decimals: cbDecimals,
      highlightValue: cb.highlightValue,
      theme,
    });
    const cbH = Math.max(sz * 0.95, diag * 0.42);
    const cbW = cbH * (cbTex?.aspect ?? 0.5);
    const cbCenter = new Vector3(
      maxX + Math.max(tickLen * 4.5, cbW * 0.72),
      0.5 * (minY + maxY),
      0.5 * (minZ + maxZ),
    );
    const geom = createTwoSidedPlaqueGeometry(
      cbCenter,
      new Vector3(1, 0, 0),
      zUp,
      cbW,
      cbH,
      Math.max(1e-4, diag * 0.0015),
    );
    const mat = createAnnotationMaterial(
      materialStyle,
      false,
      1,
      cbTex?.texture ?? null,
      cageColor,
    );
    disposables.push(geom, mat);
    if (cbTex?.texture) disposables.push(cbTex.texture);
    materials.push(mat);
    const cbMesh = new Mesh(geom, mat);
    cbMesh.name = sanitizeGlTfNodeName("plot_colorbar_legend", usedNodeNames, "colorbar");
    cbMesh.userData = {
      fullmag: sanitizeJsonExtrasValue({
        role: "plot_colorbar",
        title: cb.title,
        min: cb.min,
        max: cb.max,
        unit: cb.unit,
      }),
    };
    group.add(cbMesh);
    meshCount += 1;
    vertexCount += 8;
    triangleCount += 4;
  }

  // 4. Optional Figure Title / Parameter Header Card centered above back-top edge
  if (annotations.headerTitle) {
    addLabelPlaque({
      name: "plot_header_title",
      text: annotations.headerTitle,
      subtitle: annotations.headerSubtitle,
      center: new Vector3(
        0.5 * (minX + maxX),
        maxY,
        maxZ + arrowOverhang + arrowHeight + axisTitleH * 1.15,
      ),
      right: new Vector3(1, 0, 0),
      up: zUp,
      heightWorld: annotations.headerSubtitle ? axisTitleH * 1.65 : axisTitleH * 1.15,
      fontSizePx: 28,
      bold: true,
    });
  }

  return {
    group,
    disposables,
    materials,
    meshCount,
    vertexCount,
    triangleCount,
  };
}
