/**
 * Deterministic mathematical geometry engine for the Fullmag 3D vector logo:
 * a single watertight conformal hybrid mesh transitioning vertex-for-vertex from
 * structured Cartesian-style FDM squares on the left into bold unstructured 3D
 * Bowyer-Watson Delaunay FEM tetrahedra on the right around a smooth Möbius ∞.
 *
 * Uses CSS Color 4 space-separated `rgb(r g b)` formatting (zero raw `#hex`
 * literals) to comply cleanly with Control Room architecture hygiene rules.
 */

export type BrandLogoTheme = "dark" | "light";
export type BrandLogoPreset = "liquid-morph" | "magnon-glow" | "architectural";
export type BrandLogoMode = "spinwave" | "vortex" | "xiaomi" | "atomic" | "assembled";

export type RgbTuple = readonly [number, number, number];
type ColorStop = readonly [number, RgbTuple];

export interface LogoUnitMeta {
  readonly uid: number;
  readonly kind: "fdm" | "fem";
  readonly isTri: boolean;
  readonly cx: number;
  readonly cy: number;
  readonly loopPhase: number;
  readonly baseFill: RgbTuple;
  readonly mu: number;
  readonly baseTheta: number;
  readonly orbitR: number;
  readonly orbitPhase: number;
  readonly spinDeg: number;
  readonly stagger: number;
}

export interface LogoThemePalette {
  readonly fdmRamp: readonly ColorStop[];
  readonly femRamp: readonly ColorStop[];
  readonly midRamp: readonly ColorStop[];
  readonly chassis: readonly [RgbTuple, RgbTuple, RgbTuple];
  readonly chassisRim: readonly [RgbTuple, RgbTuple, RgbTuple];
  readonly chassisSheen: RgbTuple;
  readonly chassisSheenOp: number;
  readonly chassisShadow: RgbTuple;
  readonly chassisShadowOp: number;
  readonly chassisGrid: RgbTuple;
  readonly chassisGridOp: number;
  readonly meshStroke: RgbTuple;
  readonly femStroke: RgbTuple;
  readonly bevelHi: RgbTuple;
  readonly glassBody: readonly [RgbTuple, RgbTuple, RgbTuple];
  readonly glassRim: readonly [RgbTuple, RgbTuple, RgbTuple];
  readonly overShadow: RgbTuple;
  readonly overShadowOp: number;
  readonly underDimCol: RgbTuple;
  readonly castShadow: RgbTuple;
  readonly castOp: number;
  readonly haloL: RgbTuple;
  readonly haloR: RgbTuple;
  readonly haloC: RgbTuple;
  readonly haloOp: number;
  readonly posWave: RgbTuple;
  readonly negWave: RgbTuple;
  readonly isLight: boolean;
}

export interface LogoPresetConfig {
  readonly glowBoost: number;
  readonly sheenOp: number;
  readonly wireOp: number;
  readonly showFemNodes: boolean;
  readonly waveAmp: number;
}

export interface LogoTopologyStats {
  readonly quadCount: number;
  readonly triCount: number;
  readonly uniqueEdgeCount: number;
  readonly interiorEdgeCount: number;
  readonly boundaryEdgeCount: number;
  readonly nonManifoldEdgeCount: number;
}

export interface BuiltLogoScene {
  readonly preset: BrandLogoPreset;
  readonly theme: BrandLogoTheme;
  readonly palette: LogoThemePalette;
  readonly config: LogoPresetConfig;
  readonly quadCount: number;
  readonly triCount: number;
  readonly topology: LogoTopologyStats;
  readonly defs: string;
  readonly planes: readonly [string, string, string, string, string, string];
  readonly unitMeta: readonly LogoUnitMeta[];
}

export const LEM_A = 176;
export const LEM_YSCALE = 1.2;
export const TUBE_R = 35.5;
export const MESH_R = TUBE_R - 0.8;

const WHITE: RgbTuple = [255, 255, 255];

export function clamp(v: number, lo = 0, hi = 1): number {
  return Math.max(lo, Math.min(hi, v));
}

export function lerp(a: number, b: number, t: number): number {
  return a + (b - a) * t;
}

export function smoothstep(e0: number, e1: number, x: number): number {
  const t = clamp((x - e0) / (e1 - e0), 0, 1);
  return t * t * (3 - 2 * t);
}

export function lerpRgb(a: RgbTuple, b: RgbTuple, t: number): RgbTuple {
  return [
    Math.round(lerp(a[0], b[0], t)),
    Math.round(lerp(a[1], b[1], t)),
    Math.round(lerp(a[2], b[2], t)),
  ];
}

export function rgbCss(c: RgbTuple): string {
  return `rgb(${c[0]} ${c[1]} ${c[2]})`;
}

export function springOut(u: number): number {
  const t = clamp(u, 0, 1);
  if (t <= 0) return 0;
  if (t >= 1) return 1;
  return 1 - Math.exp(-6.4 * t) * Math.cos(10.5 * t);
}

function mulberry32(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a |= 0;
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function sampleRamp(ramp: readonly ColorStop[], t: number): RgbTuple {
  const tc = clamp(t, 0, 1);
  for (let i = 0; i < ramp.length - 1; i++) {
    const [t0, c0] = ramp[i]!;
    const [t1, c1] = ramp[i + 1]!;
    if (tc <= t1) {
      return lerpRgb(c0, c1, (tc - t0) / Math.max(1e-6, t1 - t0));
    }
  }
  return ramp[ramp.length - 1]![1];
}

export const BRAND_THEME_PALETTES: Record<BrandLogoTheme, LogoThemePalette> = {
  dark: {
    fdmRamp: [
      [0, [14, 24, 64]],
      [0.25, [28, 78, 178]],
      [0.55, [56, 162, 242]],
      [0.83, [140, 232, 255]],
      [1, [244, 253, 255]],
    ],
    femRamp: [
      [0, [30, 14, 68]],
      [0.24, [82, 42, 166]],
      [0.54, [168, 102, 246]],
      [0.82, [242, 172, 246]],
      [1, [255, 244, 255]],
    ],
    midRamp: [
      [0, [20, 26, 74]],
      [0.34, [72, 92, 210]],
      [0.68, [146, 166, 255]],
      [1, [240, 246, 255]],
    ],
    chassis: [
      [10, 13, 29],
      [18, 23, 47],
      [26, 21, 51],
    ],
    chassisRim: [
      [126, 232, 255],
      [154, 174, 255],
      [245, 194, 231],
    ],
    chassisSheen: [188, 238, 255],
    chassisSheenOp: 0.16,
    chassisShadow: [3, 4, 10],
    chassisShadowOp: 0.5,
    chassisGrid: [158, 180, 255],
    chassisGridOp: 0.052,
    meshStroke: [12, 17, 42],
    femStroke: [22, 13, 48],
    bevelHi: [242, 252, 255],
    glassBody: [
      [12, 21, 56],
      [23, 26, 68],
      [36, 18, 66],
    ],
    glassRim: [
      [152, 240, 255],
      [220, 228, 255],
      [252, 184, 240],
    ],
    overShadow: [4, 6, 16],
    overShadowOp: 0.72,
    underDimCol: [8, 11, 28],
    castShadow: [4, 6, 16],
    castOp: 0.45,
    haloL: [56, 189, 248],
    haloR: [236, 72, 153],
    haloC: [196, 181, 253],
    haloOp: 0.28,
    posWave: [152, 246, 255],
    negWave: [248, 140, 228],
    isLight: false,
  },
  light: {
    fdmRamp: [
      [0, [10, 42, 108]],
      [0.25, [14, 84, 176]],
      [0.55, [14, 136, 218]],
      [0.82, [68, 198, 250]],
      [1, [224, 248, 255]],
    ],
    femRamp: [
      [0, [48, 14, 108]],
      [0.24, [96, 30, 174]],
      [0.54, [160, 52, 216]],
      [0.82, [228, 92, 192]],
      [1, [255, 226, 249]],
    ],
    midRamp: [
      [0, [24, 34, 108]],
      [0.34, [58, 72, 190]],
      [0.68, [108, 120, 236]],
      [1, [218, 228, 255]],
    ],
    chassis: [
      [255, 255, 255],
      [242, 245, 252],
      [236, 231, 248],
    ],
    chassisRim: [
      [14, 165, 233],
      [99, 102, 241],
      [217, 70, 239],
    ],
    chassisSheen: [255, 255, 255],
    chassisSheenOp: 0.85,
    chassisShadow: [28, 40, 84],
    chassisShadowOp: 0.14,
    chassisGrid: [51, 71, 128],
    chassisGridOp: 0.048,
    meshStroke: [16, 27, 72],
    femStroke: [36, 13, 74],
    bevelHi: [250, 254, 255],
    glassBody: [
      [15, 40, 98],
      [30, 38, 98],
      [60, 22, 104],
    ],
    glassRim: [
      [56, 189, 248],
      [129, 140, 248],
      [236, 72, 153],
    ],
    overShadow: [20, 31, 70],
    overShadowOp: 0.38,
    underDimCol: [24, 30, 74],
    castShadow: [27, 39, 84],
    castOp: 0.19,
    haloL: [14, 165, 233],
    haloR: [192, 38, 211],
    haloC: [129, 140, 248],
    haloOp: 0.2,
    posWave: [108, 234, 255],
    negWave: [248, 124, 212],
    isLight: true,
  },
};

export const BRAND_PRESET_CONFIGS: Record<BrandLogoPreset, LogoPresetConfig> = {
  "liquid-morph": {
    glowBoost: 1.0,
    sheenOp: 0.54,
    wireOp: 0.44,
    showFemNodes: false,
    waveAmp: 0.72,
  },
  "magnon-glow": {
    glowBoost: 1.38,
    sheenOp: 0.66,
    wireOp: 0.56,
    showFemNodes: true,
    waveAmp: 0.9,
  },
  architectural: {
    glowBoost: 0.54,
    sheenOp: 0.28,
    wireOp: 0.32,
    showFemNodes: false,
    waveAmp: 0.56,
  },
};

function evalLemRaw(t: number): readonly [number, number] {
  const s = Math.sin(t);
  const c = Math.cos(t);
  const d = 1 + 0.5 * s * s;
  return [320 + (LEM_A * c) / d, 320 + (LEM_A * LEM_YSCALE * s * c) / d];
}

const ARC_SAMPLES = 1024;
const arcCum = new Float64Array(ARC_SAMPLES + 1);
const arcT = new Float64Array(ARC_SAMPLES + 1);
let prevP = evalLemRaw(0);
for (let i = 1; i <= ARC_SAMPLES; i++) {
  const t = (i / ARC_SAMPLES) * 2 * Math.PI;
  arcT[i] = t;
  const p = evalLemRaw(t);
  arcCum[i] = arcCum[i - 1]! + Math.hypot(p[0] - prevP[0], p[1] - prevP[1]);
  prevP = p;
}
const TOTAL_ARC = arcCum[ARC_SAMPLES]!;

function arcFracToT(sFrac: number): number {
  const sf = ((sFrac % 1) + 1) % 1;
  const target = sf * TOTAL_ARC;
  let lo = 0;
  let hi = ARC_SAMPLES;
  while (lo < hi - 1) {
    const mid = (lo + hi) >> 1;
    if (arcCum[mid]! <= target) lo = mid;
    else hi = mid;
  }
  const span = Math.max(1e-9, arcCum[hi]! - arcCum[lo]!);
  return lerp(arcT[lo]!, arcT[hi]!, (target - arcCum[lo]!) / span);
}

interface LemFrame {
  readonly p: readonly [number, number];
  readonly t: number;
  readonly zCenter: number;
  readonly tVec: readonly [number, number];
  readonly nVec: readonly [number, number];
}

function evalLemFrameByT(t: number): LemFrame {
  const dt = 0.0035;
  const p = evalLemRaw(t);
  const p1 = evalLemRaw(t - dt);
  const p2 = evalLemRaw(t + dt);
  const dx = p2[0] - p1[0];
  const dy = p2[1] - p1[1];
  const l = Math.hypot(dx, dy) || 1;
  const tx = dx / l;
  const ty = dy / l;
  return { p, t, zCenter: -Math.sin(t), tVec: [tx, ty], nVec: [-ty, tx] };
}

function evalLemFrameByU(U: number): LemFrame {
  return evalLemFrameByT(arcFracToT(U / TOTAL_ARC));
}

interface MappedVertex {
  readonly U: number;
  readonly V: number;
  readonly x: number;
  readonly y: number;
  readonly zTube: number;
  readonly zCenter: number;
  readonly s: number;
  readonly vSigned: number;
  readonly nz: number;
  readonly nx: number;
  readonly ny: number;
  pinned?: boolean;
  muV?: number;
}

function mapUVTo3D(U: number, V: number, zRelief = 0): MappedVertex {
  const f = evalLemFrameByU(U);
  const vSigned = clamp(V / MESH_R, -1, 1);
  const nz = Math.sqrt(Math.max(0.05, 1 - vSigned * vSigned));
  return {
    U,
    V,
    x: f.p[0] + f.nVec[0] * V,
    y: f.p[1] + f.nVec[1] * V,
    zTube: MESH_R * nz + zRelief,
    zCenter: f.zCenter,
    s: (((U / TOTAL_ARC) % 1) + 1) % 1,
    vSigned,
    nz,
    nx: f.nVec[0],
    ny: f.nVec[1],
  };
}

function lemPathRange(t0: number, t1: number, steps = 64, offset = 0): string {
  const pts: string[] = [];
  for (let i = 0; i <= steps; i++) {
    const f = evalLemFrameByT(lerp(t0, t1, i / steps));
    pts.push(
      `${(f.p[0] + f.nVec[0] * offset).toFixed(1)} ${(f.p[1] + f.nVec[1] * offset).toFixed(1)}`,
    );
  }
  return `M ${pts.join(" L ")}`;
}

interface UVPoint {
  U: number;
  V: number;
  pinned: boolean;
}

interface Circumcircle {
  readonly ux: number;
  readonly uy: number;
  readonly r2: number;
}

interface DelaunayTri {
  readonly a: number;
  readonly b: number;
  readonly c: number;
  readonly cc: Circumcircle | null;
}

function delaunayTriangulate(points: readonly UVPoint[]): DelaunayTri[] {
  const n = points.length;
  if (n < 3) return [];
  const pts: Array<[number, number]> = points.map((p) => [p.U, p.V]);
  const s0 = n;
  const s1 = n + 1;
  const s2 = n + 2;
  pts.push([-6000, -4000], [6000, -4000], [0, 8000]);

  function circumcircle(ia: number, ib: number, ic: number): Circumcircle | null {
    const [ax, ay] = pts[ia]!;
    const [bx, by] = pts[ib]!;
    const [cx, cy] = pts[ic]!;
    const d = 2 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if (Math.abs(d) < 1e-9) return null;
    const a2 = ax * ax + ay * ay;
    const b2 = bx * bx + by * by;
    const c2 = cx * cx + cy * cy;
    const ux = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / d;
    const uy = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / d;
    const r2 = (ax - ux) * (ax - ux) + (ay - uy) * (ay - uy);
    return { ux, uy, r2 };
  }

  let tris: DelaunayTri[] = [{ a: s0, b: s1, c: s2, cc: circumcircle(s0, s1, s2) }];

  for (let i = 0; i < n; i++) {
    const [px, py] = pts[i]!;
    const bad: DelaunayTri[] = [];
    const good: DelaunayTri[] = [];
    for (let j = 0; j < tris.length; j++) {
      const tr = tris[j]!;
      if (!tr.cc) continue;
      const dx = px - tr.cc.ux;
      const dy = py - tr.cc.uy;
      if (dx * dx + dy * dy <= tr.cc.r2 + 1e-7) bad.push(tr);
      else good.push(tr);
    }

    const edgeCount = new Map<string, { u: number; v: number; c: number }>();
    const addEdge = (u: number, v: number) => {
      const k = u < v ? `${u}_${v}` : `${v}_${u}`;
      const cur = edgeCount.get(k);
      if (cur) cur.c++;
      else edgeCount.set(k, { u, v, c: 1 });
    };
    for (const tr of bad) {
      addEdge(tr.a, tr.b);
      addEdge(tr.b, tr.c);
      addEdge(tr.c, tr.a);
    }

    tris = good;
    edgeCount.forEach((e) => {
      if (e.c === 1) {
        const cc = circumcircle(e.u, e.v, i);
        if (cc) tris.push({ a: e.u, b: e.v, c: i, cc });
      }
    });
  }

  return tris.filter((tr) => tr.a < n && tr.b < n && tr.c < n);
}

export function scopeSvgIds(svgMarkup: string, scopeTag: string): string {
  const safeTag = scopeTag.replace(/[^a-zA-Z0-9_-]/g, "");
  return svgMarkup
    .replace(/id="(fm-[^"]+)"/g, `id="$1-${safeTag}"`)
    .replace(/url\(#(fm-[^)]+)\)/g, `url(#$1-${safeTag})`);
}

const sceneCache = new Map<string, BuiltLogoScene>();

export function buildLogoScene(
  preset: BrandLogoPreset = "liquid-morph",
  theme: BrandLogoTheme = "dark",
): BuiltLogoScene {
  const cacheKey = `${preset}:${theme}`;
  const cached = sceneCache.get(cacheKey);
  if (cached) return cached;

  const mat = BRAND_THEME_PALETTES[theme];
  const cfg = BRAND_PRESET_CONFIGS[preset];
  const uid = `${preset}-${theme}`;
  const rand = mulberry32(20261227);
  const rr = (a: number, b: number) => a + rand() * (b - a);
  const gB = cfg.glowBoost;

  const defs = `
<defs>
  <linearGradient id="fm-bg-${uid}" x1="70" y1="60" x2="570" y2="580" gradientUnits="userSpaceOnUse">
    <stop offset="0%" stop-color="${rgbCss(mat.chassis[0])}"/>
    <stop offset="52%" stop-color="${rgbCss(mat.chassis[1])}"/>
    <stop offset="100%" stop-color="${rgbCss(mat.chassis[2])}"/>
  </linearGradient>
  <linearGradient id="fm-frim-${uid}" x1="72" y1="72" x2="568" y2="568" gradientUnits="userSpaceOnUse">
    <stop offset="0%" stop-color="${rgbCss(mat.chassisRim[0])}" stop-opacity="${mat.isLight ? "0.54" : "0.72"}"/>
    <stop offset="50%" stop-color="${rgbCss(mat.chassisRim[1])}" stop-opacity="0.40"/>
    <stop offset="100%" stop-color="${rgbCss(mat.chassisRim[2])}" stop-opacity="${mat.isLight ? "0.56" : "0.76"}"/>
  </linearGradient>
  <linearGradient id="fm-sheen-${uid}" x1="90" y1="72" x2="430" y2="380" gradientUnits="userSpaceOnUse">
    <stop offset="0%" stop-color="${rgbCss(mat.chassisSheen)}" stop-opacity="${mat.chassisSheenOp}"/>
    <stop offset="48%" stop-color="${rgbCss(mat.chassisSheen)}" stop-opacity="${(mat.chassisSheenOp * 0.25).toFixed(2)}"/>
    <stop offset="100%" stop-color="${rgbCss(mat.chassisSheen)}" stop-opacity="0"/>
  </linearGradient>
  <clipPath id="fm-sqclip-${uid}"><rect x="72" y="72" width="496" height="496" rx="116"/></clipPath>
  <radialGradient id="fm-grid-fade-${uid}" cx="218" cy="320" r="158" gradientUnits="userSpaceOnUse">
    <stop offset="0%" stop-color="${rgbCss(WHITE)}" stop-opacity="1"/>
    <stop offset="68%" stop-color="${rgbCss(WHITE)}" stop-opacity="0.5"/>
    <stop offset="100%" stop-color="${rgbCss(WHITE)}" stop-opacity="0"/>
  </radialGradient>
  <mask id="fm-grid-mask-${uid}"><rect x="72" y="72" width="496" height="496" fill="url(#fm-grid-fade-${uid})"/></mask>
  <radialGradient id="fm-hl-${uid}" cx="215" cy="320" r="196" gradientUnits="userSpaceOnUse">
    <stop offset="0%" stop-color="${rgbCss(mat.haloL)}" stop-opacity="${(mat.haloOp * gB).toFixed(2)}"/>
    <stop offset="100%" stop-color="${rgbCss(mat.haloL)}" stop-opacity="0"/>
  </radialGradient>
  <radialGradient id="fm-hr-${uid}" cx="425" cy="320" r="196" gradientUnits="userSpaceOnUse">
    <stop offset="0%" stop-color="${rgbCss(mat.haloR)}" stop-opacity="${(mat.haloOp * gB).toFixed(2)}"/>
    <stop offset="100%" stop-color="${rgbCss(mat.haloR)}" stop-opacity="0"/>
  </radialGradient>
  <radialGradient id="fm-hc-${uid}" cx="320" cy="320" r="126" gradientUnits="userSpaceOnUse">
    <stop offset="0%" stop-color="${rgbCss(mat.haloC)}" stop-opacity="${(0.22 * gB).toFixed(2)}"/>
    <stop offset="100%" stop-color="${rgbCss(mat.haloC)}" stop-opacity="0"/>
  </radialGradient>
  <linearGradient id="fm-gbody-${uid}" x1="140" y1="220" x2="500" y2="420" gradientUnits="userSpaceOnUse">
    <stop offset="0%" stop-color="${rgbCss(mat.glassBody[0])}"/>
    <stop offset="50%" stop-color="${rgbCss(mat.glassBody[1])}"/>
    <stop offset="100%" stop-color="${rgbCss(mat.glassBody[2])}"/>
  </linearGradient>
  <linearGradient id="fm-grim-${uid}" x1="140" y1="210" x2="500" y2="430" gradientUnits="userSpaceOnUse">
    <stop offset="0%" stop-color="${rgbCss(mat.glassRim[0])}"/>
    <stop offset="50%" stop-color="${rgbCss(mat.glassRim[1])}"/>
    <stop offset="100%" stop-color="${rgbCss(mat.glassRim[2])}"/>
  </linearGradient>
  <linearGradient id="fm-caustic-${uid}" x1="255" y1="382" x2="385" y2="258" gradientUnits="userSpaceOnUse">
    <stop offset="0%" stop-color="${rgbCss(WHITE)}" stop-opacity="0"/>
    <stop offset="22%" stop-color="rgb(224 247 255)" stop-opacity="${cfg.sheenOp}"/>
    <stop offset="50%" stop-color="${rgbCss(WHITE)}" stop-opacity="${clamp(cfg.sheenOp + 0.22, 0, 0.9).toFixed(2)}"/>
    <stop offset="78%" stop-color="rgb(255 230 250)" stop-opacity="${cfg.sheenOp}"/>
    <stop offset="100%" stop-color="${rgbCss(WHITE)}" stop-opacity="0"/>
  </linearGradient>
  <filter id="fm-blur-${uid}" x="-25%" y="-25%" width="150%" height="150%"><feGaussianBlur stdDeviation="12"/></filter>
</defs>`;

  const fullLoop = `${lemPathRange(0, Math.PI * 2, 160, 0)} Z`;

  const gridLines: string[] = [];
  for (let x = 112; x <= 304; x += 24) gridLines.push(`<line x1="${x}" y1="112" x2="${x}" y2="528"/>`);
  for (let y = 112; y <= 528; y += 24) gridLines.push(`<line x1="112" y1="${y}" x2="304" y2="${y}"/>`);

  const layer0Frame = `
<g class="fm-layer-inner" data-layer-idx="0">
  <rect x="74" y="84" width="492" height="492" rx="116" fill="${rgbCss(mat.chassisShadow)}" opacity="${mat.chassisShadowOp}" filter="url(#fm-blur-${uid})"/>
  <rect x="72" y="72" width="496" height="496" rx="116" fill="url(#fm-bg-${uid})"/>
  <g clip-path="url(#fm-sqclip-${uid})">
    <path d="M 72 72 H 568 V 242 Q 320 332 72 264 Z" fill="url(#fm-sheen-${uid})"/>
    <ellipse cx="195" cy="145" rx="185" ry="70" fill="${rgbCss(mat.chassisSheen)}" opacity="${mat.isLight ? "0.52" : "0.07"}"/>
    <g fill="none" stroke="${rgbCss(mat.chassisGrid)}" stroke-width="0.9" opacity="${mat.chassisGridOp}">
      <g mask="url(#fm-grid-mask-${uid})">${gridLines.join("")}</g>
      <circle cx="418" cy="320" r="126" stroke-dasharray="3 7"/>
    </g>
  </g>
  <rect x="73" y="73" width="494" height="494" rx="115" fill="none" stroke="url(#fm-frim-${uid})" stroke-width="2.1"/>
  <rect x="78" y="78" width="484" height="484" rx="110" fill="none" stroke="${rgbCss(WHITE)}" stroke-width="1.0" opacity="${mat.isLight ? "0.82" : "0.14"}"/>
</g>`;

  const layer1Halo = `
<g class="fm-layer-inner" data-layer-idx="1">
  <circle cx="215" cy="320" r="196" fill="url(#fm-hl-${uid})"/>
  <circle cx="425" cy="320" r="196" fill="url(#fm-hr-${uid})"/>
  <circle cx="320" cy="320" r="126" fill="url(#fm-hc-${uid})"/>
  <path d="${fullLoop}" transform="translate(0 14)" fill="none" stroke="${rgbCss(mat.castShadow)}" stroke-width="${(TUBE_R * 2 + 4).toFixed(1)}" stroke-linejoin="round" opacity="${mat.castOp}" filter="url(#fm-blur-${uid})"/>
</g>`;

  const layer2Core = `
<g class="fm-layer-inner" data-layer-idx="2">
  <path d="${fullLoop}" fill="none" stroke="url(#fm-gbody-${uid})" stroke-width="${(TUBE_R * 2).toFixed(1)}" stroke-linejoin="round"/>
</g>`;

  const N_S = 80;
  const N_V = 4;
  const dU = TOTAL_ARC / N_S;
  const dV = (2 * MESH_R) / N_V;
  const kFrontRow = [22, 20, 21, 23] as const;
  const kBackRow = [23, 21, 20, 22] as const;

  const fdmQuads: Array<{ pts: MappedVertex[]; Umid: number; Vmid: number }> = [];
  const fdmActive = (side: number, k: number, iv: number) =>
    side < 0 ? k >= kFrontRow[iv]! : k >= kBackRow[iv]!;

  for (const side of [-1, 1]) {
    for (let k = 18; k < N_S / 2; k++) {
      for (let iv = 0; iv < N_V; iv++) {
        if (!fdmActive(side, k, iv)) continue;
        const U0 = side < 0 ? -(k + 1) * dU : k * dU;
        const U1 = side < 0 ? -k * dU : (k + 1) * dU;
        const V0 = -MESH_R + iv * dV;
        const V1 = -MESH_R + (iv + 1) * dV;
        fdmQuads.push({
          pts: [mapUVTo3D(U0, V0, 0), mapUVTo3D(U1, V0, 0), mapUVTo3D(U1, V1, 0), mapUVTo3D(U0, V1, 0)],
          Umid: (U0 + U1) * 0.5,
          Vmid: (V0 + V1) * 0.5,
        });
      }
    }
  }

  function isInsideFdm(U: number, V: number): boolean {
    const iv = clamp(Math.floor((V + MESH_R) / dV), 0, N_V - 1);
    const k = Math.floor(Math.abs(U) / dU);
    return U < 0 ? k >= kFrontRow[iv]! : k >= kBackRow[iv]!;
  }

  const delPts: UVPoint[] = [];
  const ptSet = new Set<string>();
  function addDelPt(U: number, V: number, pinned = false): void {
    const key = `${Math.round(U * 10)}_${Math.round(V * 10)}`;
    if (ptSet.has(key)) return;
    ptSet.add(key);
    delPts.push({ U, V, pinned });
  }

  for (const side of [-1, 1]) {
    const rowKs = side < 0 ? kFrontRow : kBackRow;
    for (let iv = 0; iv < N_V; iv++) {
      const kf = rowKs[iv]!;
      const Uf = side * kf * dU;
      addDelPt(Uf, -MESH_R + iv * dV, true);
      addDelPt(Uf, -MESH_R + (iv + 1) * dV, true);
      if (iv > 0 && rowKs[iv] !== rowKs[iv - 1]) {
        const kLo = Math.min(rowKs[iv]!, rowKs[iv - 1]!);
        const kHi = Math.max(rowKs[iv]!, rowKs[iv - 1]!);
        for (let kk = kLo; kk <= kHi; kk++) {
          addDelPt(side * kk * dU, -MESH_R + iv * dV, true);
        }
      }
    }
  }

  function targetSpacing(U: number): number {
    const f = evalLemFrameByU(U);
    const mu = smoothstep(245, 455, f.p[0]);
    return lerp(16.6, 30.5, mu);
  }

  const uMinBot = -kFrontRow[0] * dU;
  const uMaxBot = kBackRow[0] * dU;
  const uMinTop = -kFrontRow[N_V - 1]! * dU;
  const uMaxTop = kBackRow[N_V - 1]! * dU;

  for (const [Vwall, uA, uB] of [
    [-MESH_R, uMinBot, uMaxBot],
    [MESH_R, uMinTop, uMaxTop],
  ] as const) {
    addDelPt(0, Vwall, true);
    for (const dir of [-1, 1]) {
      let curU = 0;
      const limit = dir < 0 ? uA : uB;
      while (true) {
        const step = targetSpacing(curU) * 0.8 * (0.95 + rr(-0.06, 0.06));
        const nextU = curU + dir * step;
        if (Math.abs(limit - nextU) < step * 0.65) break;
        curU = nextU;
        addDelPt(curU, Vwall, true);
      }
    }
  }

  const minLimitU = -Math.max(...kFrontRow) * dU;
  const maxLimitU = Math.max(...kBackRow) * dU;
  for (let a = 0; a < 2600; a++) {
    const candU = rr(minLimitU + 8, maxLimitU - 8);
    const candV = rr(-MESH_R + 7.5, MESH_R - 7.5);
    if (isInsideFdm(candU, candV)) continue;
    const h = targetSpacing(candU);
    if (MESH_R - Math.abs(candV) < h * 0.42) continue;

    let ok = true;
    for (let j = 0; j < delPts.length; j++) {
      const q = delPts[j]!;
      const dist = Math.hypot(candU - q.U, candV - q.V);
      if (dist < (h + targetSpacing(q.U)) * 0.44) {
        ok = false;
        break;
      }
    }
    if (ok) addDelPt(candU, candV, false);
  }

  for (let pass = 0; pass < 2; pass++) {
    const tPass = delaunayTriangulate(delPts);
    const sumU = new Float64Array(delPts.length);
    const sumV = new Float64Array(delPts.length);
    const cnt = new Int32Array(delPts.length);
    for (const tr of tPass) {
      const pa = delPts[tr.a]!;
      const pb = delPts[tr.b]!;
      const pc = delPts[tr.c]!;
      const cu = (pa.U + pb.U + pc.U) / 3;
      const cv = (pa.V + pb.V + pc.V) / 3;
      if (isInsideFdm(cu, cv)) continue;
      for (const idx of [tr.a, tr.b, tr.c]) {
        sumU[idx] = sumU[idx]! + cu;
        sumV[idx] = sumV[idx]! + cv;
        cnt[idx] = cnt[idx]! + 1;
      }
    }
    for (let i = 0; i < delPts.length; i++) {
      const pt = delPts[i]!;
      if (pt.pinned || cnt[i]! === 0) continue;
      const nu = lerp(pt.U, sumU[i]! / cnt[i]!, 0.45);
      const nv = clamp(lerp(pt.V, sumV[i]! / cnt[i]!, 0.45), -MESH_R + 9, MESH_R - 9);
      if (!isInsideFdm(nu, nv)) {
        pt.U = nu;
        pt.V = nv;
      }
    }
  }

  const finalTris = delaunayTriangulate(delPts);

  const delPts3D: MappedVertex[] = delPts.map((pt) => {
    const f = evalLemFrameByU(pt.U);
    const muV = smoothstep(260, 440, f.p[0]);
    const zRel = pt.pinned ? 0 : rr(-1.0, 1.0) * 11.5 * muV;
    const v3 = mapUVTo3D(pt.U, pt.V, zRel);
    v3.pinned = pt.pinned;
    v3.muV = muV;
    return v3;
  });

  function shadeCell(pts: readonly MappedVertex[], isTri: boolean) {
    const pcx = pts.reduce((a, p) => a + p.x, 0) / pts.length;
    const pcy = pts.reduce((a, p) => a + p.y, 0) / pts.length;
    const pzc = pts.reduce((a, p) => a + p.zCenter, 0) / pts.length;
    const pnz = pts.reduce((a, p) => a + p.nz, 0) / pts.length;
    const pvs = pts.reduce((a, p) => a + p.vSigned, 0) / pts.length;
    const pnx = pts.reduce((a, p) => a + p.nx, 0) / pts.length;
    const pny = pts.reduce((a, p) => a + p.ny, 0) / pts.length;

    const mu = smoothstep(195, 445, pcx);
    let nx = pvs * pnx;
    let ny = pvs * pny;
    let nz = pnz;

    if (isTri) {
      const p0 = pts[0]!;
      const p1 = pts[1]!;
      const p2 = pts[2]!;
      const ux = p1.x - p0.x;
      const uy = p1.y - p0.y;
      const uz = p1.zTube - p0.zTube;
      const vx = p2.x - p0.x;
      const vy = p2.y - p0.y;
      const vz = p2.zTube - p0.zTube;
      let fnx = uy * vz - uz * vy;
      let fny = uz * vx - ux * vz;
      let fnz = ux * vy - uy * vx;
      if (fnz < 0) {
        fnx = -fnx;
        fny = -fny;
        fnz = -fnz;
      }
      const fl = Math.hypot(fnx, fny, fnz) || 1;
      const tetWeight = smoothstep(0.18, 0.78, mu) * 0.88;
      nx = lerp(nx, fnx / fl, tetWeight);
      ny = lerp(ny, fny / fl, tetWeight);
      nz = lerp(nz, fnz / fl, tetWeight);
    }

    const nl = Math.hypot(nx, ny, nz) || 1;
    nx /= nl;
    ny /= nl;
    nz /= nl;

    const lx = lerp(-0.4, 0.36, mu);
    const ly = -0.4;
    const lz = 0.83;
    const diff = Math.max(0, nx * lx + ny * ly + nz * lz);
    const hx = lx;
    const hy = ly;
    const hz = lz + 1;
    const spec = Math.pow(
      Math.max(0, (nx * hx + ny * hy + nz * hz) / Math.hypot(hx, hy, hz)),
      14,
    );
    const fres = Math.pow(Math.max(0, 1 - Math.abs(nz)), 2.2);
    const tetFacetBias = isTri ? rr(-0.085, 0.095) * smoothstep(0.22, 0.82, mu) : 0;
    const shade = clamp(0.18 + 0.66 * diff + 0.4 * spec + 0.13 * fres + tetFacetBias, 0, 1);

    const cFdm = sampleRamp(mat.fdmRamp, shade);
    const cMid = sampleRamp(mat.midRamp, shade);
    const cFem = sampleRamp(mat.femRamp, shade);
    let col: RgbTuple;
    if (mu < 0.5) col = lerpRgb(cFdm, cMid, smoothstep(0.08, 0.52, mu) * 0.7);
    else col = lerpRgb(cMid, cFem, smoothstep(0.48, 0.92, mu));
    col = lerpRgb(col, lerpRgb(cFdm, cFem, mu), 0.48);

    const distCenter = Math.hypot(pcx - 320, pcy - 320);
    const underShadow = smoothstep(-0.18, -0.82, pzc) * Math.exp(-Math.pow(distCenter / 72, 2));
    if (underShadow > 0.01) {
      col = lerpRgb(col, mat.underDimCol, underShadow * (mat.isLight ? 0.52 : 0.68));
    }
    return { pcx, pcy, pzc, pnz, mu, col, spec };
  }

  interface RawCell {
    readonly isTri: boolean;
    readonly pts: readonly MappedVertex[];
    readonly cx: number;
    readonly cy: number;
    readonly zSort: number;
    readonly isFrontHalf: boolean;
    readonly col: RgbTuple;
    readonly spec: number;
    readonly mu: number;
    readonly loopPhase: number;
    readonly kind: "fdm" | "fem";
  }

  const rawCells: RawCell[] = [];
  for (const q of fdmQuads) {
    const sh = shadeCell(q.pts, false);
    rawCells.push({
      isTri: false,
      pts: q.pts,
      cx: sh.pcx,
      cy: sh.pcy,
      zSort: sh.pzc * 100 + sh.pnz * 10,
      isFrontHalf: sh.pzc >= -0.05,
      col: sh.col,
      spec: sh.spec,
      mu: sh.mu,
      loopPhase: (((q.Umid / TOTAL_ARC) % 1) + 1) % 1,
      kind: "fdm",
    });
  }

  for (const tr of finalTris) {
    const pa = delPts[tr.a]!;
    const pb = delPts[tr.b]!;
    const pc = delPts[tr.c]!;
    const cu = (pa.U + pb.U + pc.U) / 3;
    const cv = (pa.V + pb.V + pc.V) / 3;
    if (isInsideFdm(cu, cv)) continue;
    if (Math.abs(cv) > MESH_R - 0.2) continue;
    const maxEdge = Math.max(
      Math.hypot(pa.U - pb.U, pa.V - pb.V),
      Math.hypot(pb.U - pc.U, pb.V - pc.V),
      Math.hypot(pc.U - pa.U, pc.V - pa.V),
    );
    if (maxEdge > 62) continue;

    const pts3 = [delPts3D[tr.a]!, delPts3D[tr.b]!, delPts3D[tr.c]!];
    const sh = shadeCell(pts3, true);
    rawCells.push({
      isTri: true,
      pts: pts3,
      cx: sh.pcx,
      cy: sh.pcy,
      zSort: sh.pzc * 100 + sh.pnz * 10,
      isFrontHalf: sh.pzc >= -0.05,
      col: sh.col,
      spec: sh.spec,
      mu: sh.mu,
      loopPhase: (((cu / TOTAL_ARC) % 1) + 1) % 1,
      kind: sh.mu < 0.45 ? "fdm" : "fem",
    });
  }

  rawCells.sort((a, b) => a.zSort - b.zSort);

  // Measure watertight manifold edge statistics directly on the emitted mesh
  const edgeCounts = new Map<string, number>();
  const vertKey = (p: MappedVertex) => `${Math.round(p.x * 10)}_${Math.round(p.y * 10)}`;
  for (const c of rawCells) {
    const len = c.pts.length;
    for (let i = 0; i < len; i++) {
      const a = vertKey(c.pts[i]!);
      const b = vertKey(c.pts[(i + 1) % len]!);
      const ek = a < b ? `${a}|${b}` : `${b}|${a}`;
      edgeCounts.set(ek, (edgeCounts.get(ek) ?? 0) + 1);
    }
  }
  let interiorEdgeCount = 0;
  let boundaryEdgeCount = 0;
  let nonManifoldEdgeCount = 0;
  edgeCounts.forEach((count) => {
    if (count === 2) interiorEdgeCount++;
    else if (count === 1) boundaryEdgeCount++;
    else nonManifoldEdgeCount++;
  });

  const unitMeta: LogoUnitMeta[] = [];
  const backFaceParts: string[] = [];
  const frontFaceParts: string[] = [];
  const latticeBackParts: string[] = [];
  const latticeFrontParts: string[] = [];
  let quadCount = 0;
  let triCount = 0;

  for (const c of rawCells) {
    const uIdx = unitMeta.length;
    if (c.isTri) triCount++;
    else quadCount++;
    const ps = c.pts.map((p) => `${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(" ");
    const fillCss = rgbCss(c.col);
    const strokeCss = rgbCss(c.isTri ? mat.femStroke : mat.meshStroke);
    const strokeW = c.isTri ? (1.15 + 0.45 * smoothstep(0.3, 0.9, c.mu)).toFixed(2) : "1.15";

    const cellG = `<g class="fm-unit" data-uid="${uIdx}"><polygon class="fm-unit-face" points="${ps}" fill="${fillCss}" stroke="${strokeCss}" stroke-width="${strokeW}" stroke-linejoin="round"/></g>`;
    if (c.isFrontHalf) frontFaceParts.push(cellG);
    else backFaceParts.push(cellG);

    const hiCss = rgbCss(lerpRgb(c.col, mat.bevelHi, mat.isLight ? 0.72 : 0.6));
    let latEl: string;
    if (!c.isTri) {
      const p0 = c.pts[0]!;
      const p1 = c.pts[1]!;
      const p3 = c.pts[3]!;
      latEl = `<polyline class="fm-lat-unit" data-uid="${uIdx}" points="${p3.x.toFixed(1)},${p3.y.toFixed(1)} ${p0.x.toFixed(1)},${p0.y.toFixed(1)} ${p1.x.toFixed(1)},${p1.y.toFixed(1)}" fill="none" stroke="${hiCss}" stroke-width="1.0" opacity="${(cfg.wireOp * 1.45).toFixed(2)}" stroke-linecap="round" stroke-linejoin="round"/>`;
    } else {
      const p0 = c.pts[0]!;
      const p1 = c.pts[1]!;
      const p2 = c.pts[2]!;
      const wOp = clamp(cfg.wireOp * (0.78 + c.spec * 1.35), 0.2, 0.9);
      latEl = `<polygon class="fm-lat-unit" data-uid="${uIdx}" points="${p0.x.toFixed(1)},${p0.y.toFixed(1)} ${p1.x.toFixed(1)},${p1.y.toFixed(1)} ${p2.x.toFixed(1)},${p2.y.toFixed(1)}" fill="none" stroke="${hiCss}" stroke-width="0.92" opacity="${wOp.toFixed(2)}" stroke-linejoin="round"/>`;
    }
    if (c.isFrontHalf) latticeFrontParts.push(latEl);
    else latticeBackParts.push(latEl);

    const dxC = c.cx - 320;
    const dyC = c.cy - 320;
    const baseTheta = Math.atan2(dyC, dxC);
    unitMeta.push({
      uid: uIdx,
      kind: c.kind,
      isTri: c.isTri,
      cx: c.cx,
      cy: c.cy,
      loopPhase: c.loopPhase,
      baseFill: c.col,
      mu: c.mu,
      baseTheta,
      orbitR: 160 + (uIdx % 13) * 12.2,
      orbitPhase: baseTheta + (c.kind === "fdm" ? 2.65 : -2.65) + (uIdx % 7) * 0.14,
      spinDeg: ((uIdx * 53) % 260) - 130,
      stagger: (uIdx % 36) / 36,
    });
  }

  const femNodesSvg: string[] = [];
  if (cfg.showFemNodes) {
    for (const v of delPts3D) {
      if ((v.muV ?? 0) < 0.42) continue;
      const nOp = smoothstep(0.42, 0.78, v.muV ?? 0) * 0.88;
      femNodesSvg.push(
        `<circle cx="${v.x.toFixed(1)}" cy="${v.y.toFixed(1)}" r="2.1" fill="${rgbCss(WHITE)}" stroke="${rgbCss(mat.femStroke)}" stroke-width="0.75" opacity="${nOp.toFixed(2)}"/>`,
      );
    }
  }

  const crossingShadow = `<path class="fm-cross-shadow" d="${lemPathRange(Math.PI * 1.4, Math.PI * 1.6, 18)}" fill="none" stroke="${rgbCss(mat.overShadow)}" stroke-width="${(TUBE_R * 2 + 8).toFixed(1)}" stroke-linecap="round" opacity="${mat.overShadowOp}" filter="url(#fm-blur-${uid})"/>`;

  const layer3Mesh = `
<g class="fm-layer-inner" data-layer-idx="3">
  ${backFaceParts.join("")}
  ${crossingShadow}
  ${frontFaceParts.join("")}
</g>`;

  const layer4Lattice = `
<g class="fm-layer-inner" data-layer-idx="4">
  ${latticeBackParts.join("")}
  ${latticeFrontParts.join("")}
  ${femNodesSvg.length ? `<g class="fm-fem-nodes">${femNodesSvg.join("")}</g>` : ""}
</g>`;

  /* Layer 5: Liquid-Glass optical sheen & chromatic Fresnel rims (zero pulsing center dot!) */
  const layer5Glass = `
<g class="fm-layer-inner" data-layer-idx="5">
  <g fill="none" stroke-linecap="round" pointer-events="none">
    <path d="${lemPathRange(Math.PI * 1.28, Math.PI * 1.72, 36, -TUBE_R * 0.76)}" stroke="url(#fm-caustic-${uid})" stroke-width="4.2"/>
    <path d="${lemPathRange(Math.PI * 1.32, Math.PI * 1.68, 30, -TUBE_R * 0.8)}" stroke="${rgbCss(WHITE)}" stroke-width="1.3" opacity="${cfg.sheenOp}"/>
    <path d="${lemPathRange(Math.PI * 0.62, Math.PI * 1.38, 60, -TUBE_R)}" stroke="url(#fm-grim-${uid})" stroke-width="2.5" opacity="0.95"/>
    <path d="${lemPathRange(Math.PI * 0.68, Math.PI * 1.32, 54, TUBE_R)}" stroke="${rgbCss(mat.glassRim[0])}" stroke-width="1.45" opacity="0.56"/>
    <path d="${lemPathRange(-Math.PI * 0.38, Math.PI * 0.38, 60, TUBE_R)}" stroke="url(#fm-grim-${uid})" stroke-width="2.5" opacity="0.95"/>
    <path d="${lemPathRange(-Math.PI * 0.32, Math.PI * 0.32, 54, -TUBE_R)}" stroke="${rgbCss(mat.glassRim[2])}" stroke-width="1.45" opacity="0.56"/>
    <path d="${lemPathRange(Math.PI * 1.26, Math.PI * 1.74, 38, -TUBE_R)}" stroke="url(#fm-grim-${uid})" stroke-width="2.65" opacity="0.98"/>
    <path d="${lemPathRange(Math.PI * 1.26, Math.PI * 1.74, 38, TUBE_R)}" stroke="url(#fm-grim-${uid})" stroke-width="2.65" opacity="0.94"/>
  </g>
</g>`;

  const built: BuiltLogoScene = {
    preset,
    theme,
    palette: mat,
    config: cfg,
    quadCount,
    triCount,
    topology: {
      quadCount,
      triCount,
      uniqueEdgeCount: edgeCounts.size,
      interiorEdgeCount,
      boundaryEdgeCount,
      nonManifoldEdgeCount,
    },
    defs,
    planes: [layer0Frame, layer1Halo, layer2Core, layer3Mesh, layer4Lattice, layer5Glass],
    unitMeta,
  };

  sceneCache.set(cacheKey, built);
  return built;
}

export function buildStandaloneLogoSvg(
  scene: BuiltLogoScene,
  withFrame: boolean,
  scopeTag = "",
): string {
  let body = scene.planes
    .map((p, idx) => (idx === 0 && !withFrame ? "" : p))
    .join("\n")
    .replace(/\sdata-(?:uid|layer-idx)="[^"]*"/g, "");
  let defs = scene.defs;
  if (scopeTag) {
    defs = scopeSvgIds(defs, scopeTag);
    body = scopeSvgIds(body, scopeTag);
  }
  const suffix = scopeTag ? `-${scopeTag.replace(/[^a-zA-Z0-9_-]/g, "")}` : "";
  return `<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 640" width="640" height="640" role="img" aria-labelledby="fm-title${suffix} fm-desc${suffix}">
  <title id="fm-title${suffix}">Fullmag — Hybrid FDM and FEM Micromagnetic Platform</title>
  <desc id="fm-desc${suffix}">Pure vector 3D hybrid mesh transitioning smoothly vertex-for-vertex from structured FDM squares into unstructured Delaunay FEM tetrahedra.</desc>
${defs}
${body}
</svg>
`;
}

export function buildFaviconSvg(
  scene: BuiltLogoScene,
  scopeTag = "favicon",
): string {
  const uid = `${scene.preset}-${scene.theme}`;
  const clipRef = `fm-sqclip-${uid}`;
  // Strip outer drop shadow from Layer 0 so a tight 94% fill squircle crop has crisp alpha corners
  const tightFrame = scene.planes[0]!.replace(
    /<rect x="74" y="84"[^>]*\/>/,
    "",
  );
  // Clip Layer 1 ambient halo inside the squircle silhouette so zero glow bleeds outside corners
  const clippedHalo = `<g clip-path="url(#${clipRef})">${scene.planes[1]!}</g>`;
  let body = [tightFrame, clippedHalo, ...scene.planes.slice(2)]
    .join("\n")
    .replace(/\sdata-(?:uid|layer-idx)="[^"]*"/g, "");
  let defs = scene.defs;
  if (scopeTag) {
    defs = scopeSvgIds(defs, scopeTag);
    body = scopeSvgIds(body, scopeTag);
  }
  const suffix = scopeTag ? `-${scopeTag.replace(/[^a-zA-Z0-9_-]/g, "")}` : "";
  return `<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" viewBox="62 62 516 516" width="512" height="512" role="img" aria-labelledby="fm-fav-title${suffix}">
  <title id="fm-fav-title${suffix}">Fullmag</title>
${defs}
${body}
</svg>
`;
}

export function buildWordmarkLockupSvg(
  scene: BuiltLogoScene,
  scopeTag = "lockup",
): string {
  const isLight = scene.theme === "light";
  const textFill = isLight ? "rgb(15 23 42)" : "rgb(241 245 249)";
  const accentFill = isLight ? "rgb(3 105 161)" : "rgb(125 211 252)";
  const markBody = scene.planes
    .slice(1)
    .join("\n")
    .replace(/\sdata-(?:uid|layer-idx)="[^"]*"/g, "");
  let defs = scene.defs;
  let body = markBody;
  if (scopeTag) {
    defs = scopeSvgIds(defs, scopeTag);
    body = scopeSvgIds(body, scopeTag);
  }
  const suffix = scopeTag ? `-${scopeTag.replace(/[^a-zA-Z0-9_-]/g, "")}` : "";
  return `<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 248 64" width="248" height="64" role="img" aria-labelledby="fm-wm-title${suffix}">
  <title id="fm-wm-title${suffix}">FullMag</title>
${defs}
  <g transform="translate(0 0) scale(0.1)">
${body}
  </g>
  <text x="72" y="42" font-family="Inter, ui-sans-serif, system-ui, -apple-system, sans-serif" font-size="32" font-weight="700" letter-spacing="-0.8" fill="${textFill}">Full<tspan fill="${accentFill}">Mag</tspan></text>
</svg>
`;
}

export function buildCompactMarkSvg(theme: BrandLogoTheme): string {
  const isL = theme === "light";
  const c0 = isL ? "rgb(2 132 199)" : "rgb(125 211 252)";
  const c1 = isL ? "rgb(29 78 216)" : "rgb(96 165 250)";
  const c2 = isL ? "rgb(124 58 237)" : "rgb(192 132 252)";
  const c3 = isL ? "rgb(219 39 119)" : "rgb(249 168 212)";
  const seam = isL ? "rgb(10 28 66)" : "rgb(11 16 38)";
  const id = `fmc-${theme}`;
  const inf = "M 18 8 C 8 8 6 32 18 32 C 26 32 38 8 46 8 C 58 8 56 32 46 32 C 38 32 26 8 18 8 Z";
  return `<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 40" width="64" height="40" role="img" aria-label="Fullmag">
  <defs>
    <linearGradient id="${id}-g" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="${c0}"/>
      <stop offset="45%" stop-color="${c1}"/>
      <stop offset="62%" stop-color="${c2}"/>
      <stop offset="100%" stop-color="${c3}"/>
    </linearGradient>
  </defs>
  <path d="${inf}" fill="none" stroke="url(#${id}-g)" stroke-width="7.2" stroke-linejoin="round"/>
  <path d="M 11 16 V 24 M 18 11 V 29 M 27 25 L 36 14 M 44 12 L 50 20 L 44 28" fill="none" stroke="${seam}" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" opacity="0.88"/>
</svg>
`;
}
