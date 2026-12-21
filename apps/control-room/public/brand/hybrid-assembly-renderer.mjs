// Mirrored Dual-Discretization Magnetic Vortex Renderer & Infinity Logo Morph
// Shared by the FullMag application startup and public website.
//
// Act 1A (t: 0.0 -> 10.2) — Scientifically faithful mirrored comparison:
//   FullMag does NOT merge FDM and FEM into one simulation mesh. Instead, one
//   shared ProblemIR runs the SAME magnetic vortex problem independently in:
//     - Left disk (FDM · Cartesian grid, cyan): 96 rectilinear staircase cells
//       resolving a swirling CCW magnetic vortex with an out-of-plane +m_z core.
//     - Right disk (FEM · Conforming mesh, magenta): 120 conforming Delaunay
//       triangles along the smooth circular boundary carrying the mirrored CW
//       magnetic vortex across the x = 0 comparison plane.
//
// Act 1B (t: 10.2 -> 13.6) — Seamless Disk-to-Logotype Metamorphosis:
//   Once the side-by-side comparison completes, the stage dims into cinema
//   obsidian and every cyan FDM brick (96 -> 32x3 curved grid quads) and every
//   magenta FEM triangle (120 -> 30x4 Delaunay facets) evolves vertex-for-vertex
//   onto the exact FullMag infinity (∞) lemniscate matching `fullmag-logo-vector.svg`,
//   gliding pixel-locked into the premiere logo slot for an optical crossfade.

const PI = Math.PI;
const TAU = PI * 2;
const C = Math.cos;
const S = Math.sin;

const ramp = (t, a, b) => Math.max(0, Math.min(1, (t - a) / (b - a)));
const ease = (t, a, b) => {
  const x = ramp(t, a, b);
  return x * x * (3 - 2 * x);
};
const easeOutCubic = (x) => 1 - Math.pow(1 - Math.max(0, Math.min(1, x)), 3);
const lerp = (a, b, u) => a + (b - a) * u;

// Two identical circular magnetic nanodisks placed as mirror images across x = 0.
const DISK_RADIUS = 122;
const DISK_OFFSET = 166;
const DISK_DEPTH = 22;

// Exact FullMag infinity lemniscate constants (matching fullmag-logo-vector.svg 640x640!).
const LOGO_A = 176;
const LOGO_B = 211.2;
const LOGO_HALF_W = 34.7;

const PALETTE = {
  fdm: ["14,165,233", "56,189,248", "186,242,255", "11,88,164", "16,44,102"],
  fem: ["192,38,211", "232,121,249", "252,205,248", "126,26,148", "68,17,88"],
};

/**
 * Exact parametric centerline & unit normal of the FullMag infinity symbol (∞)
 * in centered 640x640 SVG coordinates (0,0 = center crossing; ±176,0 = lobe apices).
 */
function infinityCurve(s) {
  const cs = C(s);
  const sn = S(s);
  const denom = 1 + 0.5 * sn * sn;
  const x = (LOGO_A * cs) / denom;
  const y = (LOGO_B * sn * cs) / denom;
  const eps = 1e-4;
  const cs2 = C(s + eps);
  const sn2 = S(s + eps);
  const d2 = 1 + 0.5 * sn2 * sn2;
  const tx = (LOGO_A * cs2) / d2 - x;
  const ty = (LOGO_B * sn2 * cs2) / d2 - y;
  const len = Math.hypot(tx, ty) || 1;
  return { x, y, nx: -ty / len, ny: tx / len };
}

function infinityRibbonPt(s, offset) {
  const c = infinityCurve(s);
  return [c.x + c.nx * offset, c.y + c.ny * offset];
}

function buildInfinityCenterline(samples = 160) {
  const pts = [];
  for (let i = 0; i <= samples; i += 1) {
    const c = infinityCurve((i / samples) * TAU);
    pts.push([c.x, c.y]);
  }
  return pts;
}

function buildCrossingShadowPath(samples = 22) {
  // Lower-left to upper-right crossing segment (matching .fm-cross-shadow in logo SVG).
  const pts = [];
  const s0 = 1.38 * PI;
  const s1 = 1.62 * PI;
  for (let i = 0; i <= samples; i += 1) {
    const c = infinityCurve(lerp(s0, s1, i / samples));
    pts.push([c.x, c.y]);
  }
  return pts;
}

const INFINITY_CENTERLINE = buildInfinityCenterline(160);
const CROSSING_SHADOW_PATH = buildCrossingShadowPath(22);

/**
 * Analytic magnetic vortex texture on a normalized unit disk (ux, uy),
 * with polarity p = +1 (bright core) and chirality c = +1 (CCW) or -1 (CW
 * for mirror reflection across x = 0).
 */
function vortexField(ux, uy, coreX, coreY, chirality) {
  const dx = ux - coreX;
  const dy = uy - coreY;
  const r = Math.hypot(dx, dy);
  const coreRadius = 0.22;
  const mz = Math.exp(-(r * r) / (coreRadius * coreRadius));
  const inPlane = Math.sqrt(Math.max(0, 1 - mz * mz));
  const invR = r > 1e-4 ? 1 / r : 0;
  const mx = chirality * (-dy * invR) * inPlane;
  const my = chirality * (dx * invR) * inPlane;
  return { mx, my, mz, angle: Math.atan2(my, mx) };
}

/**
 * Compute RGB triplet for a disk cell/triangle with vortex angle tint and bright +m_z core.
 */
function vortexCellRgb(baseRgb, mx, my, mz, vortexStrength, bright) {
  const angle = Math.atan2(my, mx);
  const tr = 128 + 118 * C(angle);
  const tg = 128 + 118 * C(angle - (2 * PI) / 3);
  const tb = 128 + 118 * C(angle + (2 * PI) / 3);
  const tintWeight = 0.34 * vortexStrength;
  let r = baseRgb[0] * (1 - tintWeight) + tr * tintWeight;
  let g = baseRgb[1] * (1 - tintWeight) + tg * tintWeight;
  let b = baseRgb[2] * (1 - tintWeight) + tb * tintWeight;
  const coreGlow =
    Math.pow(Math.max(0, mz), 1.35) * vortexStrength * (bright ? 0.82 : 0.92);
  r = r + (250 - r) * coreGlow;
  g = g + (253 - g) * coreGlow;
  b = b + (255 - b) * coreGlow;
  return [r, g, b];
}

function mixRgbStr(a, b, u) {
  const r = Math.round(lerp(a[0], b[0], u));
  const g = Math.round(lerp(a[1], b[1], u));
  const bl = Math.round(lerp(a[2], b[2], u));
  return `${r},${g},${bl}`;
}

/**
 * Rotate a cyclic polygon array to minimize squared travel distance from `srcPts`,
 * guaranteeing zero twisting or edge-crossing during vertex-to-vertex morphing.
 */
function bestCyclicRotation(srcPts, dstPts) {
  const n = srcPts.length;
  let bestShift = 0;
  let bestDist = Infinity;
  for (let shift = 0; shift < n; shift += 1) {
    let dist = 0;
    for (let i = 0; i < n; i += 1) {
      const a = srcPts[i];
      const b = dstPts[(i + shift) % n];
      const dx = a[0] - b[0];
      const dy = a[1] - b[1];
      dist += dx * dx + dy * dy;
    }
    if (dist < bestDist) {
      bestDist = dist;
      bestShift = shift;
    }
  }
  const aligned = [];
  for (let i = 0; i < n; i += 1) aligned.push(dstPts[(i + bestShift) % n]);
  return aligned;
}

function ensureClockwise(pts) {
  let area2 = 0;
  for (let i = 0; i < pts.length; i += 1) {
    const a = pts[i];
    const b = pts[(i + 1) % pts.length];
    area2 += (b[0] - a[0]) * (b[1] + a[1]);
  }
  // In screen coordinates (+x right, +y down), shoelace sum < 0 is clockwise.
  return area2 < 0 ? pts : [...pts].reverse();
}

/**
 * Precompute the 96 symmetric Cartesian FDM staircase voxel cells (24/quadrant)
 * and assign each cell a 1-to-1 curved cyan quad on the left loop of the FullMag
 * infinity symbol (32 segments x 3 radial tracks = 96 quads).
 */
function buildFdmDiskCells() {
  const step = 22;
  const cells = [];
  for (let gx = -6; gx <= 5; gx += 1) {
    for (let gy = -6; gy <= 5; gy += 1) {
      const x0 = gx * step;
      const y0 = gy * step;
      const cx = x0 + step * 0.5;
      const cy = y0 + step * 0.5;
      const normR = Math.hypot(cx, cy) / DISK_RADIUS;
      if (normR > 1.0) continue; // Exact 96 symmetric Cartesian cells (24 per quadrant)!
      const angle = Math.atan2(cy, cx);
      const order = ((angle + PI) / TAU) * 0.65 + normR * 0.35;
      cells.push({
        x0,
        y0,
        x1: x0 + step,
        y1: y0 + step,
        cx,
        cy,
        ux: cx / DISK_RADIUS,
        uy: cy / DISK_RADIUS,
        normR,
        angle,
        order: Math.max(0, Math.min(1, order)),
        logoQuad: null,
        logoRgb: [78, 198, 248],
        logoDepth: 1,
        morphDelay: 0,
      });
    }
  }

  // Partition into 3 radial shells (inner, middle, outer) -> 3 tracks on left ∞ loop.
  const rows = 3;
  const cols = Math.floor(cells.length / rows); // 32
  const byRadius = [...cells].sort((a, b) => a.normR - b.normR);
  const vBreaks = [-LOGO_HALF_W, -LOGO_HALF_W / 3, LOGO_HALF_W / 3, LOGO_HALF_W];

  // Angular sweep matching left infinity loop traversal:
  // s: π/2 (center -> top-left) -> π (far-left) -> 3π/2 (bottom-left -> center)
  // On the left disk, theta = 0 faces center; going CCW: 0 -> -π/2 -> ±π -> +π/2 -> 0.
  const leftLoopSortKey = (cell) => {
    let a = -cell.angle; // 0 at center-right, +π/2 at top, +π at far-left, +3π/2 at bottom
    if (a < 0) a += TAU;
    return a;
  };

  for (let r = 0; r < rows; r += 1) {
    const startIdx = r * cols;
    const endIdx = r === rows - 1 ? byRadius.length : (r + 1) * cols;
    const shell = byRadius.slice(startIdx, endIdx).sort((a, b) => leftLoopSortKey(a) - leftLoopSortKey(b));
    const nSeg = shell.length;
    const v0 = vBreaks[r];
    const v1 = vBreaks[r + 1];

    for (let k = 0; k < nSeg; k += 1) {
      const cell = shell[k];
      const s0 = PI * 0.5 + (k / nSeg) * PI;
      const s1 = PI * 0.5 + ((k + 1) / nSeg) * PI;
      const rawQuad = ensureClockwise([
        infinityRibbonPt(s0, v0),
        infinityRibbonPt(s1, v0),
        infinityRibbonPt(s1, v1),
        infinityRibbonPt(s0, v1),
      ]);
      const diskCorners = [
        [-DISK_OFFSET + cell.x0, cell.y0],
        [-DISK_OFFSET + cell.x1, cell.y0],
        [-DISK_OFFSET + cell.x1, cell.y1],
        [-DISK_OFFSET + cell.x0, cell.y1],
      ];
      cell.logoQuad = bestCyclicRotation(diskCorners, rawQuad);

      // Authentic FullMag vector logo cyan-grid shading across the 3 ribbon tracks.
      const uFrac = (k + 0.5) / nSeg; // 0 at upper-crossing, 0.5 at far-left apex, 1 at lower-crossing
      const uApex = S(uFrac * PI);
      let rgb;
      if (r === 0) {
        rgb = [30 + 26 * uApex, 90 + 62 * uApex, 182 + 54 * uApex];
      } else if (r === 1) {
        rgb = [94 + 150 * uApex, 192 + 60 * uApex, 242 + 13 * uApex];
      } else {
        rgb = [68 + 76 * uApex, 168 + 65 * uApex, 236 + 18 * uApex];
      }
      // Subtle cool indigo blend right near the crossing junction (matching SVG).
      const crossingBlend = Math.max(0, 1 - uApex * 3.8);
      cell.logoRgb = [
        lerp(rgb[0], 66, crossingBlend * 0.65),
        lerp(rgb[1], 88, crossingBlend * 0.65),
        lerp(rgb[2], 144, crossingBlend * 0.65),
      ];
      // Upper-left crossing enters UNDER; lower-left crossing exits OVER!
      cell.logoDepth = uFrac < 0.16 ? 0 : uFrac > 0.82 ? 2 : 1;
      // Outer cells peel outward first so the disk opens like a clean iris into ∞.
      cell.morphDelay = (1 - Math.min(1, cell.normR)) * 0.16;
    }
  }

  cells.sort((a, b) => a.order - b.order);
  return cells;
}

/**
 * Precompute a 120-triangle conforming unstructured Delaunay-style FEM mesh on
 * the right circular disk, and assign each triangle a 1-to-1 faceted magenta
 * triangle on the right loop of the FullMag infinity symbol (30 x 4 = 120).
 */
function buildFemDiskMesh() {
  const ringSpecs = [
    { r: 0.24, n: 8, jitter: 0.05 },
    { r: 0.50, n: 16, jitter: 0.08 },
    { r: 0.76, n: 22, jitter: 0.07 },
    { r: 1.0, n: 28, jitter: 0 },
  ];
  const center = { x: 0, y: 0, r: 0, a: 0 };
  const rings = [];

  for (let rIdx = 0; rIdx < ringSpecs.length; rIdx += 1) {
    const { r: baseR, n, jitter } = ringSpecs[rIdx];
    const ring = [];
    for (let i = 0; i < n; i += 1) {
      const aJit = jitter ? jitter * S(i * 2.7 + rIdx * 1.9) : 0;
      const rJit = jitter ? jitter * 0.36 * C(i * 3.1 - rIdx * 1.4) : 0;
      const a = ((i + (rIdx % 2) * 0.5) / n) * TAU + aJit;
      const r = baseR + rJit;
      ring.push({ x: DISK_RADIUS * r * C(a), y: DISK_RADIUS * r * S(a), r, a });
    }
    rings.push(ring);
  }

  const triangles = [];
  const pushTri = (v0, v1, v2, rBand) => {
    // Ensure consistent clockwise winding in top-down (x, y) coordinates.
    const rawPts = [
      [v0.x, v0.y],
      [v1.x, v1.y],
      [v2.x, v2.y],
    ];
    const area2 =
      (rawPts[1][0] - rawPts[0][0]) * (rawPts[1][1] + rawPts[0][1]) +
      (rawPts[2][0] - rawPts[1][0]) * (rawPts[2][1] + rawPts[1][1]) +
      (rawPts[0][0] - rawPts[2][0]) * (rawPts[0][1] + rawPts[2][1]);
    const verts = area2 < 0 ? [v0, v1, v2] : [v0, v2, v1];
    const cx = (verts[0].x + verts[1].x + verts[2].x) / 3;
    const cy = (verts[0].y + verts[1].y + verts[2].y) / 3;
    const normR = Math.hypot(cx, cy) / DISK_RADIUS;
    const angle = Math.atan2(cy, cx);
    const mirrorAngle = Math.atan2(cy, -cx);
    const order = ((mirrorAngle + PI) / TAU) * 0.65 + normR * 0.35;
    const tone =
      0.5 + 0.32 * S(angle * 3 + rBand * 1.5) + 0.18 * C(cx * 0.05 - cy * 0.04);
    triangles.push({
      verts,
      cx,
      cy,
      ux: cx / DISK_RADIUS,
      uy: cy / DISK_RADIUS,
      normR,
      angle,
      order: Math.max(0, Math.min(1, order)),
      tone,
      logoTri: null,
      logoRgb: [204, 128, 245],
      logoDepth: 1,
      morphDelay: 0,
    });
  };

  const firstRing = rings[0];
  for (let i = 0; i < firstRing.length; i += 1) {
    pushTri(center, firstRing[i], firstRing[(i + 1) % firstRing.length], 0);
  }

  for (let rIdx = 0; rIdx < rings.length - 1; rIdx += 1) {
    const inner = rings[rIdx];
    const outer = rings[rIdx + 1];
    const ni = inner.length;
    const no = outer.length;
    let i = 0;
    let j = 0;
    while (i < ni || j < no) {
      const a0 = inner[i % ni];
      const a1 = inner[(i + 1) % ni];
      const b0 = outer[j % no];
      const b1 = outer[(j + 1) % no];
      const fracI = (i + 0.5) / ni;
      const fracJ = (j + 0.5) / no;
      if (j < no && (i >= ni || fracJ <= fracI)) {
        pushTri(a0, b0, b1, rIdx + 1);
        j += 1;
      } else {
        pushTri(a0, b0, a1, rIdx + 1);
        i += 1;
      }
    }
  }

  // Build 30x4 = 120 faceted Delaunay triangles along the right ∞ loop (s ∈ [-π/2, +π/2]).
  const segs = Math.floor(triangles.length / 4); // 30
  const innerNodes = [];
  const midNodes = [];
  const outerNodes = [];
  for (let k = 0; k <= segs; k += 1) {
    const frac = k / segs;
    const s = -PI * 0.5 + frac * PI;
    // On the right loop, +normal points INWARD and -normal points OUTWARD.
    innerNodes.push(infinityRibbonPt(s, LOGO_HALF_W));
    outerNodes.push(infinityRibbonPt(s, -LOGO_HALF_W));
    const jitterOk = k > 1 && k < segs - 1 ? 1 : 0;
    const sMid = s + jitterOk * 0.018 * S(k * 2.15);
    const vMid = jitterOk * 6.5 * C(k * 1.85);
    midNodes.push(infinityRibbonPt(sMid, vMid));
  }

  const innerTargets = [];
  const outerTargets = [];
  for (let k = 0; k < segs; k += 1) {
    const uFrac = (k + 0.5) / segs; // 0 at upper-crossing (-π/2), 0.5 at far-right (0), 1 at lower-crossing (+π/2)
    const uApex = S(uFrac * PI);
    const upperSpec = Math.max(0, C((uFrac - 0.34) * PI * 1.55));
    const depth = uFrac < 0.16 ? 2 : uFrac > 0.84 ? 0 : 1;

    const i0 = innerNodes[k];
    const i1 = innerNodes[k + 1];
    const m0 = midNodes[k];
    const m1 = midNodes[k + 1];
    const o0 = outerNodes[k];
    const o1 = outerNodes[k + 1];

    const facetShade = (band, sub) => {
      const crystal = S(k * 3.1 + band * 2.4 + sub * 1.7) * 18;
      let r;
      let g;
      let b;
      if (band === 0) {
        // Inner amethyst/violet band
        r = 124 + 54 * uApex + 34 * upperSpec + crystal;
        g = 68 + 44 * uApex + 38 * upperSpec + crystal * 0.7;
        b = 196 + 44 * uApex + 14 * upperSpec + crystal * 0.4;
      } else {
        // Outer luminous orchid-lavender highlight band (matching fullmag-logo-vector.svg!)
        r = 178 + 64 * uApex + 26 * upperSpec + crystal;
        g = 112 + 86 * uApex + 52 * upperSpec + crystal * 0.8;
        b = 228 + 24 * uApex + 14 * upperSpec + crystal * 0.3;
      }
      const crossBlend = Math.max(0, 1 - uApex * 3.8);
      return [
        Math.max(0, Math.min(255, lerp(r, 92, crossBlend * 0.65))),
        Math.max(0, Math.min(255, lerp(g, 76, crossBlend * 0.65))),
        Math.max(0, Math.min(255, lerp(b, 148, crossBlend * 0.65))),
      ];
    };

    if (k % 2 === 0) {
      innerTargets.push(
        { pts: ensureClockwise([i0, i1, m1]), rgb: facetShade(0, 0), depth, uApex },
        { pts: ensureClockwise([i0, m1, m0]), rgb: facetShade(0, 1), depth, uApex },
      );
      outerTargets.push(
        { pts: ensureClockwise([m0, m1, o1]), rgb: facetShade(1, 0), depth, uApex },
        { pts: ensureClockwise([m0, o1, o0]), rgb: facetShade(1, 1), depth, uApex },
      );
    } else {
      innerTargets.push(
        { pts: ensureClockwise([i0, i1, m0]), rgb: facetShade(0, 0), depth, uApex },
        { pts: ensureClockwise([i1, m1, m0]), rgb: facetShade(0, 1), depth, uApex },
      );
      outerTargets.push(
        { pts: ensureClockwise([m0, o1, o0]), rgb: facetShade(1, 0), depth, uApex },
        { pts: ensureClockwise([m0, m1, o1]), rgb: facetShade(1, 1), depth, uApex },
      );
    }
  }

  // Partition FEM disk triangles into inner half (60) and outer half (60) by normR,
  // then sort clockwise starting from θ = π (facing center crossing -> top -> far-right -> bottom -> center).
  const rightLoopSortKey = (tri) => {
    let a = tri.angle + PI; // 0 at center-left (-π), +π/2 at top (-π/2), +π at far-right (0), +3π/2 at bottom (+π/2)
    if (a < 0) a += TAU;
    if (a >= TAU) a -= TAU;
    return a;
  };

  const byRadius = [...triangles].sort((a, b) => a.normR - b.normR);
  const split = innerTargets.length;
  const innerShell = byRadius.slice(0, split).sort((a, b) => rightLoopSortKey(a) - rightLoopSortKey(b));
  const outerShell = byRadius.slice(split).sort((a, b) => rightLoopSortKey(a) - rightLoopSortKey(b));

  const bindShell = (shell, targets) => {
    for (let i = 0; i < shell.length; i += 1) {
      const tri = shell[i];
      const tgt = targets[Math.min(targets.length - 1, i)];
      const srcPts = tri.verts.map((v) => [DISK_OFFSET + v.x, v.y]);
      tri.logoTri = bestCyclicRotation(srcPts, tgt.pts);
      tri.logoRgb = tgt.rgb;
      tri.logoDepth = tgt.depth;
      tri.morphDelay = (1 - Math.min(1, tri.normR)) * 0.16;
    }
  };
  bindShell(innerShell, innerTargets);
  bindShell(outerShell, outerTargets);

  triangles.sort((a, b) => a.order - b.order);
  return { rings, triangles };
}

const FDM_CELLS = buildFdmDiskCells();
const FEM_MESH = buildFemDiskMesh();

/** @param {number} t */
export function hybridAssemblyPhase(t) {
  if (t < 1.5) return "Reference frame";
  if (t < 3.2) return "FDM | FEM wireframes";
  if (t < 6.4) return "Mirrored mesh build";
  if (t < 8.6) return "Vortex magnetization";
  if (t < 10.2) return "Direct solver comparison";
  return "Evolving into FullMag";
}

/** @param {CanvasRenderingContext2D} ctx */
export function createHybridAssemblyRenderer(ctx) {
  const canvas = ctx.canvas;
  let W = 0;
  let cs = 0.86;
  let sn = 0.51;
  let cosA = 1;
  let sinA = 0;
  let viewAngle = 0;
  let zoom = 1;
  let bright = false;

  const col = (ink, p = 1) =>
    "rgba(" + ink + "," + Math.max(0, Math.min(1, p)) + ")";
  const local = (x, y, z) => [x, y * sn - z * cs];
  const project = (x, y, z) =>
    local(x * cosA - y * sinA, x * sinA + y * cosA, z);
  const depthScore = (x, y) => x * sinA + y * cosA;

  function path(pts, stroke, width = 1, fill = null, close = false) {
    if (!pts.length) return;
    ctx.beginPath();
    ctx.moveTo(pts[0][0], pts[0][1]);
    for (let i = 1; i < pts.length; i += 1) ctx.lineTo(pts[i][0], pts[i][1]);
    if (close) ctx.closePath();
    if (fill) {
      ctx.fillStyle = fill;
      ctx.fill("evenodd");
    }
    if (stroke && width > 0) {
      ctx.strokeStyle = stroke;
      ctx.lineWidth = width;
      ctx.stroke();
    }
  }

  function line(a, b, stroke, w = 1) {
    path([a, b], stroke, w);
  }

  function disc([x, y], size, c) {
    ctx.beginPath();
    ctx.arc(x, y, size, 0, TAU);
    ctx.fillStyle = c;
    ctx.fill();
  }

  function gradient(p, q, stops) {
    const g = ctx.createLinearGradient(p[0], p[1], q[0], q[1]);
    for (const [n, c] of stops) g.addColorStop(n, c);
    return g;
  }

  function halo([x, y], w, h, color, amt) {
    if (amt <= 0.004) return;
    ctx.save();
    ctx.translate(x, y);
    ctx.scale(w, h);
    const g = ctx.createRadialGradient(0, 0, 0, 0, 0, 1);
    g.addColorStop(0, col(color, amt));
    g.addColorStop(0.5, col(color, amt * 0.34));
    g.addColorStop(1, col(color, 0));
    ctx.fillStyle = g;
    ctx.fillRect(-1, -1, 2, 2);
    ctx.restore();
  }

  function coords(f, a = 0, b = TAU, n = 96) {
    const ps = [];
    for (let i = 0; i <= n; i += 1) ps.push(f(a + ((b - a) * i) / n));
    return ps;
  }

  function diskCircle(cx, r, z, a = 0, b = TAU, n = 84) {
    return coords((theta) => project(cx + r * C(theta), r * S(theta), z), a, b, n);
  }

  /**
   * Stage blueprint floor + two side-by-side circular measurement pads +
   * glowing vertical symmetry/mirror plane at x = 0 separating FDM and FEM.
   */
  function drawFloorAndMirror(t, fade) {
    if (fade <= 0.01) return;
    const floorZ = -DISK_DEPTH - 26;
    const stroke = bright ? "52,88,154" : "116,164,235";
    const cyan = bright ? "14,132,199" : "86,214,255";
    const fem = bright ? "168,42,188" : "238,130,250";

    ctx.save();
    ctx.globalAlpha = fade;

    const leftFloor = project(-DISK_OFFSET, 0, floorZ);
    const rightFloor = project(DISK_OFFSET, 0, floorZ);
    halo(leftFloor, 185, 86, "14,165,233", bright ? 0.12 : 0.22);
    halo(rightFloor, 185, 86, "217,70,239", bright ? 0.11 : 0.2);

    for (const [cx, accent] of [
      [-DISK_OFFSET, cyan],
      [DISK_OFFSET, fem],
    ]) {
      path(
        diskCircle(cx, DISK_RADIUS * 1.16, floorZ, 0, TAU * (0.08 + 0.92 * fade), 72),
        col(accent, 0.36),
        0.95,
      );
      ctx.setLineDash([2, 6]);
      path(
        diskCircle(cx, DISK_RADIUS * 1.30, floorZ, 0, TAU * fade, 72),
        col(stroke, 0.24),
        0.75,
      );
      ctx.setLineDash([]);
      for (let i = 0; i < 36; i += 1) {
        const a = (TAU * i) / 36;
        const r0 = i % 9 === 0 ? DISK_RADIUS * 1.1 : DISK_RADIUS * 1.13;
        line(
          project(cx + r0 * C(a), r0 * S(a), floorZ),
          project(cx + DISK_RADIUS * 1.16 * C(a), DISK_RADIUS * 1.16 * S(a), floorZ),
          col(accent, i % 9 === 0 ? 0.65 : 0.3),
          i % 9 === 0 ? 1.25 : 0.75,
        );
      }
      const pulseA = (cx < 0 ? 1 : -1) * t * 0.45 + (cx < 0 ? 0 : PI);
      path(
        diskCircle(cx, DISK_RADIUS * 1.16, floorZ, pulseA, pulseA + 0.35, 16),
        col(accent, 0.9),
        1.7,
      );
      disc(
        project(
          cx + DISK_RADIUS * 1.16 * C(pulseA),
          DISK_RADIUS * 1.16 * S(pulseA),
          floorZ,
        ),
        2.1,
        col(accent, 0.98),
      );
    }

    const mirrorReveal = ease(t, 0.15, 1.35);
    if (mirrorReveal > 0) {
      const mY = 175 * mirrorReveal;
      const mTop = 78;
      const p0 = project(0, -mY, floorZ);
      const p1 = project(0, mY, floorZ);
      const p2 = project(0, mY, mTop);
      const p3 = project(0, -mY, mTop);

      const mirrorFill = gradient(p0, p2, [
        [0, col("56,189,248", bright ? 0.05 : 0.07)],
        [0.5, col("148,163,255", bright ? 0.08 : 0.11)],
        [1, col("232,121,249", bright ? 0.04 : 0.06)],
      ]);
      path([p0, p1, p2, p3], null, 0, mirrorFill, true);

      ctx.setLineDash([4, 5]);
      line(p0, p1, col(stroke, 0.7), 1.2);
      line(p3, p2, col(stroke, 0.34), 0.9);
      line(project(0, -mY, floorZ), project(0, -mY, mTop), col(stroke, 0.28), 0.8);
      line(project(0, mY, floorZ), project(0, mY, mTop), col(stroke, 0.28), 0.8);
      ctx.setLineDash([]);

      const baseLeft = project(-DISK_OFFSET, 0, floorZ);
      const baseMid = project(0, 0, floorZ);
      const baseRight = project(DISK_OFFSET, 0, floorZ);
      ctx.setLineDash([2, 5]);
      line(baseLeft, baseMid, col(cyan, 0.45), 0.9);
      line(baseMid, baseRight, col(fem, 0.45), 0.9);
      ctx.setLineDash([]);
      disc(baseMid, 2.8, col("168,180,255", 0.95));
    }

    ctx.restore();
  }

  /**
   * Draw clean 3D magnetization arrows tracing the magnetic vortex texture
   * on top of a disk (left: CCW vortex, right: CW mirror reflection).
   */
  function drawVortexArrows(centerX, zTop, coreX, coreY, chirality, alpha, isFem) {
    if (alpha <= 0.01) return;
    const [, , hi, lo] = isFem ? PALETTE.fem : PALETTE.fdm;
    ctx.save();
    ctx.globalAlpha = alpha;

    const rings = [
      { r: 0.44, count: 10, len: 18 },
      { r: 0.77, count: 16, len: 20 },
    ];
    for (const { r, count, len } of rings) {
      for (let i = 0; i < count; i += 1) {
        const theta = (i / count) * TAU + (isFem ? 0.18 : 0.12);
        const ux = r * C(theta);
        const uy = r * S(theta);
        const { mx, my } = vortexField(ux, uy, coreX, coreY, chirality);
        const mag = Math.hypot(mx, my);
        if (mag < 0.2) continue;
        const dx = (mx / mag) * len;
        const dy = (my / mag) * len;
        const px = -dy * 0.24;
        const py = dx * 0.24;
        const cx = centerX + ux * DISK_RADIUS;
        const cy = uy * DISK_RADIUS;
        const z = zTop + 3.5;

        const tail = project(cx - dx * 0.42, cy - dy * 0.42, z);
        const tip = project(cx + dx * 0.56, cy + dy * 0.56, z);
        const wing1 = project(cx + dx * 0.18 + px, cy + dy * 0.18 + py, z);
        const wing2 = project(cx + dx * 0.18 - px, cy + dy * 0.18 - py, z);

        line(
          [tail[0], tail[1] + 1.8],
          [tip[0], tip[1] + 1.8],
          col(lo, 0.58),
          2.0,
        );
        line(tail, tip, col("248,253,255", 0.94), 1.65);
        path([tip, wing1, wing2], col(hi, 0.8), 0.5, col("248,253,255", 0.96), true);
      }
    }

    const corePos = project(
      centerX + coreX * DISK_RADIUS,
      coreY * DISK_RADIUS,
      zTop + 4,
    );
    halo(corePos, 28, 22, "255,255,255", bright ? 0.52 : 0.7);
    disc(corePos, 4.2, col("255,255,255", 0.96));
    disc(corePos, 2.0, col(isFem ? "232,121,249" : "56,189,248", 0.95));

    ctx.restore();
  }

  /**
   * Draw one cyan FDM Cartesian voxel cell (during Act 1A build/vortex OR morphing into ∞).
   */
  function drawFdmCell(item, zTop, coreX, coreY, vortexStrength, morph, effectiveBright) {
    const [mid, , hi, lo, shadow] = PALETTE.fdm;
    const baseRgb = [22, 148, 226];
    const strokeBorder = effectiveBright > 0.5 ? "16,38,88" : "12,17,42";
    const { cell, u, start, ox, oy, dz, t } = item;
    const cellFlight = 0.54;
    const flash =
      morph > 0.01
        ? 0
        : ease(u, 0.65, 1) * (1 - ease(t, start + cellFlight, start + cellFlight + 0.24));

    const localMorph =
      morph <= 0
        ? 0
        : easeOutCubic(ramp(morph, cell.morphDelay, 0.82 + cell.morphDelay));

    const x0 = -DISK_OFFSET + cell.x0 + ox;
    const y0 = cell.y0 + oy;
    const x1 = -DISK_OFFSET + cell.x1 + ox;
    const y1 = cell.y1 + oy;
    const depth = DISK_DEPTH * (1 - localMorph);
    const zCur = dz * (1 - localMorph);

    const srcTop = [
      project(x0, y0, zCur),
      project(x1, y0, zCur),
      project(x1, y1, zCur),
      project(x0, y1, zCur),
    ];

    const topPts =
      localMorph <= 0.001
        ? srcTop
        : srcTop.map((p, idx) => [
            lerp(p[0], cell.logoQuad[idx][0], localMorph),
            lerp(p[1], cell.logoQuad[idx][1], localMorph),
          ]);

    const { mx, my, mz } = vortexField(cell.ux, cell.uy, coreX, coreY, 1);
    const diskRgb = vortexCellRgb(baseRgb, mx, my, mz, vortexStrength, effectiveBright > 0.5);
    const cellInk = mixRgbStr(diskRgb, cell.logoRgb, localMorph);

    ctx.save();
    ctx.globalAlpha = ease(u, 0, 0.28);

    if (depth > 0.8 && localMorph < 0.85) {
      const b00 = project(x0, y0, zCur - depth);
      const b10 = project(x1, y0, zCur - depth);
      const b11 = project(x1, y1, zCur - depth);
      const b01 = project(x0, y1, zCur - depth);
      const wallFade = 1 - ease(localMorph, 0.15, 0.72);
      const walls = [
        { face: [topPts[0], topPts[1], b10, b00], normalDepth: depthScore(0, -1), tone: lo },
        { face: [topPts[1], topPts[2], b11, b10], normalDepth: depthScore(1, 0), tone: shadow },
        { face: [topPts[2], topPts[3], b01, b11], normalDepth: depthScore(0, 1), tone: mid },
        { face: [topPts[3], topPts[0], b00, b01], normalDepth: depthScore(-1, 0), tone: lo },
      ];
      for (const wall of walls) {
        if (wall.normalDepth > -0.15 && wallFade > 0.02) {
          path(
            wall.face,
            col(strokeBorder, 0.72 * wallFade),
            0.7,
            col(wall.tone, 0.94 * wallFade),
            true,
          );
        }
      }
    }

    const borderWidth = lerp(0.95, 1.15, localMorph);
    path(topPts, col(strokeBorder, lerp(0.88, 0.96, localMorph)), borderWidth, col(cellInk, 0.98), true);
    if (flash > 0.04) {
      path(topPts, col("235,252,255", 0.88 * flash), 1.4, col(hi, 0.42 * flash), true);
    }
    ctx.restore();
  }

  /**
   * Draw one magenta FEM conforming triangle (during Act 1A build/vortex OR morphing into ∞).
   */
  function drawFemTriangle(item, zTop, coreX, coreY, vortexStrength, morph, effectiveBright) {
    const [, , hi, lo] = PALETTE.fem;
    const baseRgb = [188, 52, 214];
    const meshStroke = effectiveBright > 0.5 ? "54,18,86" : "22,13,48";
    const { tri, u, start, ox, oy, dz, t } = item;
    const triFlight = 0.54;
    const flash =
      morph > 0.01
        ? 0
        : ease(u, 0.65, 1) * (1 - ease(t, start + triFlight, start + triFlight + 0.24));

    const localMorph =
      morph <= 0
        ? 0
        : easeOutCubic(ramp(morph, tri.morphDelay, 0.82 + tri.morphDelay));

    const zCur = dz * (1 - localMorph);
    const depth = DISK_DEPTH * (1 - localMorph);
    const srcTop = tri.verts.map((v) => project(DISK_OFFSET + v.x + ox, v.y + oy, zCur));
    const topPts =
      localMorph <= 0.001
        ? srcTop
        : srcTop.map((p, idx) => [
            lerp(p[0], tri.logoTri[idx][0], localMorph),
            lerp(p[1], tri.logoTri[idx][1], localMorph),
          ]);

    const mCoreX = -coreX;
    const mCoreY = coreY;
    const { mx, my, mz } = vortexField(tri.ux, tri.uy, mCoreX, mCoreY, -1);
    const diskRgb = vortexCellRgb(baseRgb, mx, my, mz, vortexStrength, effectiveBright > 0.5);
    const facetBoost = (tri.tone - 0.5) * 26 * (1 - localMorph);
    const diskFacetRgb = [
      Math.max(0, Math.min(255, diskRgb[0] + facetBoost)),
      Math.max(0, Math.min(255, diskRgb[1] + facetBoost * 0.6)),
      Math.max(0, Math.min(255, diskRgb[2] + facetBoost)),
    ];
    const triInk = mixRgbStr(diskFacetRgb, tri.logoRgb, localMorph);

    ctx.save();
    ctx.globalAlpha = ease(u, 0, 0.28);
    if (u < 0.96 && depth > 1 && localMorph < 0.1) {
      const botPts = tri.verts.map((v) =>
        project(DISK_OFFSET + v.x + ox, v.y + oy, zCur - depth * 0.85),
      );
      for (let e = 0; e < 3; e += 1) {
        const next = (e + 1) % 3;
        path(
          [topPts[e], topPts[next], botPts[next], botPts[e]],
          col(meshStroke, 0.45),
          0.6,
          col(lo, 0.72),
          true,
        );
      }
    }
    const borderWidth = lerp(0.95, 1.55, localMorph);
    path(topPts, col(meshStroke, lerp(0.88, 0.96, localMorph)), borderWidth, col(triInk, 0.98), true);
    if (flash > 0.04) {
      path(topPts, col("255,240,255", 0.9 * flash), 1.4, col(hi, 0.42 * flash), true);
    }
    ctx.restore();
  }

  /**
   * Collect visible FDM cells for either Act 1A build or Act 1B morph.
   */
  function collectFdmItems(t, zTop) {
    const assembleStart = 2.4;
    const assembleSpan = 2.9;
    const cellFlight = 0.54;
    const items = [];
    for (let i = 0; i < FDM_CELLS.length; i += 1) {
      const cell = FDM_CELLS[i];
      const start = assembleStart + cell.order * assembleSpan;
      const u = ramp(t, start, start + cellFlight);
      if (u <= 0) continue;
      const left = 1 - ease(u, 0, 1);
      const lift = 34 * left;
      const ox = -24 * left + cell.cx * 0.14 * left;
      const oy = cell.cy * 0.14 * left;
      items.push({
        kind: "fdm",
        cell,
        u,
        start,
        ox,
        oy,
        dz: zTop + lift,
        t,
        depth: depthScore(-DISK_OFFSET + cell.cx + ox, cell.cy + oy),
        logoDepth: cell.logoDepth,
      });
    }
    return items;
  }

  /**
   * Collect visible FEM triangles for either Act 1A build or Act 1B morph.
   */
  function collectFemItems(t, zTop) {
    const assembleStart = 2.4;
    const assembleSpan = 2.9;
    const triFlight = 0.54;
    const items = [];
    for (let i = 0; i < FEM_MESH.triangles.length; i += 1) {
      const tri = FEM_MESH.triangles[i];
      const start = assembleStart + tri.order * assembleSpan;
      const u = ramp(t, start, start + triFlight);
      if (u <= 0) continue;
      const left = 1 - ease(u, 0, 1);
      const lift = 34 * left;
      const ox = 24 * left + tri.cx * 0.14 * left;
      const oy = tri.cy * 0.14 * left;
      items.push({
        kind: "fem",
        tri,
        u,
        start,
        ox,
        oy,
        dz: zTop + lift,
        t,
        depth: depthScore(DISK_OFFSET + tri.cx + ox, tri.cy + oy),
        logoDepth: tri.logoDepth,
      });
    }
    return items;
  }

  function drawFdmWireframe(t, zTop) {
    const [mid, g1, hi] = PALETTE.fdm;
    const wireProgress = ease(t, 0.35, 2.7);
    const solidDone = ease(t, 5.3, 5.85);
    if (wireProgress <= 0 || solidDone >= 1) return;
    const edgeColor = bright ? mid : g1;
    ctx.save();
    ctx.globalAlpha = (1 - solidDone * 0.72) * ease(t, 0.35, 0.8);
    const count = Math.floor(FDM_CELLS.length * wireProgress);
    for (let i = 0; i < count; i += 1) {
      const cell = FDM_CELLS[i];
      const pts = [
        project(-DISK_OFFSET + cell.x0, cell.y0, zTop),
        project(-DISK_OFFSET + cell.x1, cell.y0, zTop),
        project(-DISK_OFFSET + cell.x1, cell.y1, zTop),
        project(-DISK_OFFSET + cell.x0, cell.y1, zTop),
      ];
      path(pts, col(edgeColor, 0.68), 0.85, null, true);
    }
    if (wireProgress < 1 && count > 0) {
      const head = FDM_CELLS[Math.min(FDM_CELLS.length - 1, count)];
      const tip = project(-DISK_OFFSET + head.cx, head.cy, zTop);
      halo(tip, 18, 16, g1, 0.78);
      disc(tip, 2.3, col(hi, 0.98));
    }
    ctx.restore();
  }

  function drawFemWireframeAndWall(t, zTop, morph) {
    const [mid, g1, hi, lo, shadow] = PALETTE.fem;
    const wireProgress = ease(t, 0.35, 2.7);
    const solidDone = ease(t, 5.3, 5.85);
    const wireColor = bright ? mid : g1;

    if (wireProgress > 0 && solidDone < 1) {
      ctx.save();
      ctx.globalAlpha = (1 - solidDone * 0.72) * ease(t, 0.35, 0.8);
      const count = Math.floor(FEM_MESH.triangles.length * wireProgress);
      for (let i = 0; i < count; i += 1) {
        const tri = FEM_MESH.triangles[i];
        const pts = tri.verts.map((v) => project(DISK_OFFSET + v.x, v.y, zTop));
        path(pts, col(wireColor, 0.68), 0.84, null, true);
      }
      path(
        diskCircle(DISK_OFFSET, DISK_RADIUS, zTop, 0, TAU * wireProgress, 72),
        col(hi, 0.9),
        1.35,
      );
      if (wireProgress < 1 && count > 0) {
        const head = FEM_MESH.triangles[Math.min(FEM_MESH.triangles.length - 1, count)];
        const tip = project(DISK_OFFSET + head.cx, head.cy, zTop);
        halo(tip, 18, 16, g1, 0.78);
        disc(tip, 2.3, col(hi, 0.98));
      }
      ctx.restore();
    }

    // Smooth cylindrical conforming FEM sidewall fades cleanly as the disk flattens into ∞.
    const wallMorphFade = 1 - ease(morph, 0, 0.38);
    if (t > 2.4 && wallMorphFade > 0.01) {
      const wallAlpha = ease(t, 2.8, 5.6) * wallMorphFade;
      if (wallAlpha > 0.01) {
        const depth = DISK_DEPTH * (1 - morph);
        const q = Math.atan2(-sinA, cosA);
        const frontTop = diskCircle(DISK_OFFSET, DISK_RADIUS, zTop * (1 - morph), q, q + PI, 64);
        const frontBot = diskCircle(
          DISK_OFFSET,
          DISK_RADIUS,
          zTop * (1 - morph) - depth,
          q,
          q + PI,
          64,
        );
        const wallGrad = gradient(frontTop[0], frontTop[frontTop.length - 1], [
          [0, col(shadow, 0.96)],
          [0.25, col(lo, 0.97)],
          [0.54, col(mid, 0.98)],
          [0.8, col(g1, 0.96)],
          [1, col(shadow, 0.95)],
        ]);
        ctx.save();
        ctx.globalAlpha = wallAlpha;
        path([...frontTop, ...frontBot.slice().reverse()], null, 0, wallGrad, true);
        path(frontBot, col(lo, 0.8), 1.0);
        ctx.restore();
      }
    }
  }

  /**
   * Subtle glowing aura & underbody ribbon behind the morphing FullMag infinity mark,
   * sealing sub-pixel seams and matching the luminous backing of `assets/logo-mark.svg`.
   */
  function drawInfinityBacking(morph) {
    if (morph <= 0.2) return;
    const aura = ease(morph, 0.28, 0.96);
    halo([-105, 0], 196, 196, "56,189,248", 0.26 * aura);
    halo([105, 0], 196, 196, "236,72,153", 0.26 * aura);
    halo([0, 0], 126, 126, "196,181,253", 0.20 * aura);

    const bodyFade = ease(morph, 0.62, 0.96);
    if (bodyFade > 0.01) {
      ctx.save();
      ctx.globalAlpha = bodyFade;
      const bodyGrad = gradient([-180, -100], [180, 100], [
        [0, "rgb(12,21,56)"],
        [0.5, "rgb(23,26,68)"],
        [1, "rgb(36,18,66)"],
      ]);
      path(INFINITY_CENTERLINE, bodyGrad, 70, null, true);
      ctx.restore();
    }
  }

  function drawCrossingShadow(morph) {
    const alpha = ease(morph, 0.52, 0.94) * 0.62;
    if (alpha <= 0.01) return;
    ctx.save();
    ctx.globalAlpha = alpha;
    ctx.lineCap = "round";
    path(CROSSING_SHADOW_PATH, "rgba(4,6,16,0.72)", 74, null, false);
    ctx.restore();
  }

  function drawCallout(anchor, side, title, subtitle, tone, amount, offsetY = 0) {
    if (amount <= 0.01 || W < 620) return;
    ctx.save();
    ctx.globalAlpha = amount;
    const color = bright ? "56,88,138" : "166,190,228";
    const elbowX = anchor[0] + side * 46;
    const elbowY = anchor[1] + offsetY;
    const tipX = elbowX + side * (W / zoom > 820 ? 78 : 54);
    path([anchor, [elbowX, elbowY], [tipX, elbowY]], col(color, 0.68), 0.95);
    disc(anchor, 4.2, col(tone, 0.34));
    disc(anchor, 1.9, col(tone, 1));
    disc([tipX, elbowY], 1.6, col(color, 0.86));
    ctx.textAlign = side === 1 ? "right" : "left";
    ctx.fillStyle = col(bright ? "22,38,72" : "220,232,255");
    ctx.font = "600 " + Math.max(10, 11.5 / zoom) + "px ui-monospace, Consolas, monospace";
    if (subtitle) {
      ctx.fillText(title, tipX, elbowY - 19);
      ctx.fillStyle = col(bright ? "68,90,132" : "152,174,212");
      ctx.font = "400 " + Math.max(9.5, 10 / zoom) + "px ui-monospace, Consolas, monospace";
      ctx.fillText(subtitle, tipX, elbowY - 6);
    } else {
      ctx.fillText(title, tipX, elbowY - 7);
    }
    ctx.restore();
  }

  return function draw(t, width, H, light, camera, target = null) {
    W = width;
    bright = light;
    const dpr = canvas.width / W;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    if (!W || !H) return;

    ctx.lineJoin = "round";
    ctx.lineCap = "round";

    const morph = ease(t, 10.2, 13.45);
    const morphPos = ease(t, 10.35, 13.45);
    const effectiveBright = bright ? 1 - morph : 0;

    zoom = Math.min(W / (W < 645 ? 600 : 760), H / 410, 1.36);

    // Compute pixel-locked destination transform matching `.fm-intro__premiere-logo img`.
    const endScale =
      target && target.scale > 0 ? target.scale : Math.min(W * 0.44, 310) / 640;
    const halfMarkH = 128 * endScale;
    const rawEndCy = target && Number.isFinite(target.cy) ? target.cy : H * 0.44;
    const endCx = target && Number.isFinite(target.cx) ? target.cx : W / 2;
    const endCy = Math.max(halfMarkH + 6, Math.min(H - halfMarkH - 6, rawEndCy));

    const curCx = lerp(W / 2, endCx, morphPos);
    const curCy = lerp(H * 0.515, endCy, morphPos);
    const curScale = lerp(zoom, endScale, morphPos);

    ctx.setTransform(curScale * dpr, 0, 0, curScale * dpr, curCx * dpr, curCy * dpr);

    // Camera smoothly swings from 3D isometric comparison to dead-on flat frontal logo plane!
    const camFade = 1 - ease(t, 10.2, 12.1);
    viewAngle =
      (-0.22 + 0.44 * ease(t, 0.4, 9.8) + 0.08 * S(t * 0.55) + camera) * camFade;
    sn = lerp(0.50 + 0.06 * ease(t, 1.5, 8.2), 1.0, morph);
    cs = Math.sqrt(Math.max(0, 1 - sn * sn));
    cosA = C(viewAngle);
    sinA = S(viewAngle);

    const stageFadeOut = 1 - ease(morph, 0, 0.34);
    const floorFade = (0.42 + 0.58 * ease(t, 0, 0.85)) * stageFadeOut;
    drawFloorAndMirror(t, floorFade);
    drawInfinityBacking(morph);

    // Subtle gyrotropic vortex core orbit during Act 1A, smoothly centering as morph starts.
    const orbitAmt = ease(t, 6.8, 8.6) * 0.14 * (1 - morph);
    const orbitPhase = (t - 6.8) * 1.15;
    const coreX = orbitAmt * C(orbitPhase);
    const coreY = orbitAmt * S(orbitPhase);
    const vortexStrength = ease(t, 4.9, 7.2);
    const zTop = 10;

    if (morph < 0.01) {
      // Act 1A: Two clearly independent mirrored disks drawn back-to-front.
      const leftDepth = depthScore(-DISK_OFFSET, 0);
      const rightDepth = depthScore(DISK_OFFSET, 0);
      const renderFdm = () => {
        drawFdmWireframe(t, zTop);
        const fdmItems = collectFdmItems(t, zTop);
        fdmItems.sort((a, b) => a.depth - b.depth);
        for (const item of fdmItems) {
          drawFdmCell(item, zTop, coreX, coreY, vortexStrength, 0, effectiveBright);
        }
        drawVortexArrows(-DISK_OFFSET, zTop, coreX, coreY, 1, ease(t, 5.6, 7.4), false);
      };
      const renderFem = () => {
        drawFemWireframeAndWall(t, zTop, 0);
        const femItems = collectFemItems(t, zTop);
        femItems.sort((a, b) => a.depth - b.depth);
        for (const item of femItems) {
          drawFemTriangle(item, zTop, coreX, coreY, vortexStrength, 0, effectiveBright);
        }
        const solidDone = ease(t, 5.3, 5.85);
        if (solidDone > 0) {
          const q = Math.atan2(-sinA, cosA);
          ctx.save();
          ctx.globalAlpha = solidDone;
          path(
            diskCircle(DISK_OFFSET, DISK_RADIUS, zTop, q, q + PI, 64),
            col(PALETTE.fem[2], 0.92),
            1.5,
          );
          ctx.restore();
        }
        drawVortexArrows(DISK_OFFSET, zTop, -coreX, coreY, -1, ease(t, 5.6, 7.4), true);
      };

      if (leftDepth <= rightDepth) {
        renderFdm();
        renderFem();
      } else {
        renderFem();
        renderFdm();
      }
    } else {
      // Act 1B: Vertex-to-vertex metamorphosis into the layered ∞ infinity mark!
      drawFemWireframeAndWall(t, zTop, morph);

      const allItems = [...collectFdmItems(t, zTop), ...collectFemItems(t, zTop)];
      const under = [];
      const middle = [];
      const over = [];
      for (const item of allItems) {
        if (item.logoDepth === 0) under.push(item);
        else if (item.logoDepth === 2) over.push(item);
        else middle.push(item);
      }
      const sortDepth = (arr) => arr.sort((a, b) => a.depth - b.depth);
      sortDepth(under);
      sortDepth(middle);
      sortDepth(over);

      const drawItem = (item) => {
        if (item.kind === "fdm") {
          drawFdmCell(item, zTop, coreX, coreY, vortexStrength, morph, effectiveBright);
        } else {
          drawFemTriangle(item, zTop, coreX, coreY, vortexStrength, morph, effectiveBright);
        }
      };

      for (const item of under) drawItem(item);
      for (const item of middle) drawItem(item);
      drawCrossingShadow(morph);
      for (const item of over) drawItem(item);

      // Vortex arrows fade cleanly away during the first 30% of the morph.
      const arrowFade = ease(t, 5.6, 7.4) * (1 - ease(morph, 0, 0.28));
      if (arrowFade > 0.01) {
        drawVortexArrows(-DISK_OFFSET, zTop * (1 - morph), coreX, coreY, 1, arrowFade, false);
        drawVortexArrows(DISK_OFFSET, zTop * (1 - morph), -coreX, coreY, -1, arrowFade, true);
      }

      // Luminous specular rim & caustic glint right as the infinity emblem snaps into focus.
      const sheen = ease(morph, 0.78, 1.0);
      if (sheen > 0.01) {
        ctx.save();
        ctx.globalAlpha = sheen * 0.42;
        const causticGrad = gradient([-65, 62], [65, -62], [
          [0, "rgba(255,255,255,0)"],
          [0.25, "rgba(224,247,255,0.65)"],
          [0.5, "rgba(255,255,255,0.92)"],
          [0.75, "rgba(255,230,250,0.65)"],
          [1, "rgba(255,255,255,0)"],
        ]);
        path(CROSSING_SHADOW_PATH, causticGrad, 3.2, null, false);
        ctx.restore();
      }
    }

    // Center symmetry badge label & solver callouts (fade out smoothly as morph begins).
    const mirrorLabelAlpha = ease(t, 1.3, 2.2) * stageFadeOut;
    if (mirrorLabelAlpha > 0.01) {
      const topCenter = project(0, -145, 76);
      ctx.save();
      ctx.globalAlpha = mirrorLabelAlpha;
      ctx.textAlign = "center";
      ctx.fillStyle = col(bright ? "52,78,128" : "178,196,232");
      ctx.font = "500 " + Math.max(9.5, 10.5 / zoom) + "px ui-monospace, Consolas, monospace";
      ctx.fillText("SAME ProblemIR · MIRROR COMPARISON", topCenter[0], topCenter[1] - 8);
      ctx.restore();
    }

    const calloutAlpha = ease(t, 1.0, 1.9) * stageFadeOut;
    if (calloutAlpha > 0.01) {
      const leftAnchor = project(-DISK_OFFSET - DISK_RADIUS * 0.72, -DISK_RADIUS * 0.68, zTop + 2);
      const rightAnchor = project(DISK_OFFSET + DISK_RADIUS * 0.72, -DISK_RADIUS * 0.68, zTop + 2);
      drawCallout(
        leftAnchor,
        -1,
        "FDM · Cartesian grid",
        "Staircase cells · Vortex",
        bright ? "12,128,198" : "86,214,255",
        calloutAlpha,
        -34,
      );
      drawCallout(
        rightAnchor,
        1,
        "FEM · Conforming mesh",
        "Delaunay triangles · Vortex",
        bright ? "172,30,196" : "245,156,255",
        calloutAlpha,
        -34,
      );
    }

    ctx.globalAlpha = 1;
  };
}
