// Dedicated Hybrid FDM + FEM 3D Nanoring Assembly Renderer for fullmag.mzelent.pl.
//
// Echoes the hybrid FullMag vector logo:
//   - Lower ring: structured Cartesian FDM voxel cells (cyan / sky blue) with
//     authentic staircase boundaries along the inner and outer circle.
//   - Middle bridge: indigo-violet hybrid coupling interface uniting the two
//     discretizations across one shared ProblemIR.
//   - Upper ring: conforming unstructured Delaunay-style FEM triangular prism
//     elements (magenta / orchid) fitted smoothly to the curved ring boundaries.
//   - Convergence (t = 8.4 -> 11.6): both meshes physically draw together with
//     cyan-to-magenta coupling arcs into a single coherent magnetic object.

const PI = Math.PI;
const TAU = PI * 2;
const C = Math.cos;
const S = Math.sin;

const ramp = (t, a, b) => Math.max(0, Math.min(1, (t - a) / (b - a)));
const ease = (t, a, b) => {
  const x = ramp(t, a, b);
  return x * x * (3 - 2 * x);
};

// Geometry constants matching FullMag's orthographic stage proportions.
const RX = 188;
const RY = 140;
const R_INNER = 0.505;
const LAYER_DEPTH = 15;

// Palette directly aligned with the new hybrid FDM <-> FEM FullMag logo:
//   FDM (cyan/sky), Bridge (indigo/violet), FEM (magenta/orchid).
const PALETTE = {
  fdm: ["14,165,233", "56,189,248", "186,242,255", "11,88,164", "16,44,102"],
  bridge: ["99,102,241", "146,156,255", "224,232,255", "67,56,184", "39,35,108"],
  fem: ["192,38,211", "232,121,249", "252,205,248", "126,26,148", "68,17,88"],
};

/**
 * Precompute the Cartesian FDM voxel cells covering the annular disk.
 * Uses true axis-aligned (x, y) bricks so the inner and outer perimeters form
 * an unmistakable staircase FDM discretization.
 */
function buildFdmCells() {
  const dx = 28;
  const dy = 21;
  const cells = [];
  for (let gx = -7; gx <= 6; gx += 1) {
    for (let gy = -7; gy <= 6; gy += 1) {
      const x0 = gx * dx;
      const y0 = gy * dy;
      const cx = x0 + dx * 0.5;
      const cy = y0 + dy * 0.5;
      const normR = Math.hypot(cx / RX, cy / RY);
      if (normR < R_INNER + 0.015 || normR > 1.015) continue;
      const angle = Math.atan2(cy / RY, cx / RX);
      const orderAngle = (angle + 0.6 + TAU) % TAU;
      cells.push({
        x0,
        y0,
        x1: x0 + dx,
        y1: y0 + dy,
        cx,
        cy,
        normR,
        angle,
        order: orderAngle / TAU,
        shade: 0.5 + 0.5 * C(gx * 1.1 + gy * 0.8),
      });
    }
  }
  cells.sort((a, b) => a.order - b.order);
  return cells;
}

/**
 * Precompute a conforming unstructured Delaunay-style triangular FEM mesh on
 * the annulus: inner & outer vertices lie strictly on the smooth circular edges,
 * while interior ring vertices use deterministic organic jitter so every cell
 * is a distinct conforming triangular prism.
 */
function buildFemMesh() {
  const ringRadii = [R_INNER, 0.675, 0.84, 1.0];
  const segments = 26;
  const rings = [];

  for (let rIdx = 0; rIdx < ringRadii.length; rIdx += 1) {
    const baseR = ringRadii[rIdx];
    const isBoundary = rIdx === 0 || rIdx === ringRadii.length - 1;
    const ring = [];
    for (let i = 0; i < segments; i += 1) {
      const halfShift = (rIdx % 2) * 0.5;
      const angularJitter = isBoundary
        ? 0
        : 0.21 * S(i * 2.3 + rIdx * 1.7) + 0.11 * C(i * 3.7 - rIdx);
      const radialJitter = isBoundary
        ? 0
        : 0.032 * C(i * 2.9 + rIdx * 2.1);
      const a = ((i + halfShift + angularJitter) / segments) * TAU;
      const r = baseR + radialJitter;
      ring.push({ x: RX * r * C(a), y: RY * r * S(a), r, a });
    }
    rings.push(ring);
  }

  const triangles = [];
  for (let rIdx = 0; rIdx < rings.length - 1; rIdx += 1) {
    const inner = rings[rIdx];
    const outer = rings[rIdx + 1];
    for (let i = 0; i < segments; i += 1) {
      const next = (i + 1) % segments;
      const a0 = inner[i];
      const a1 = inner[next];
      const b0 = outer[i];
      const b1 = outer[next];
      // Alternate diagonal direction deterministically for authentic Delaunay facets.
      const pair =
        (i + rIdx) % 2 === 0
          ? [
              [a0, b0, b1],
              [a0, b1, a1],
            ]
          : [
              [a0, b0, a1],
              [a1, b0, b1],
            ];
      for (let p = 0; p < pair.length; p += 1) {
        const verts = pair[p];
        const cx = (verts[0].x + verts[1].x + verts[2].x) / 3;
        const cy = (verts[0].y + verts[1].y + verts[2].y) / 3;
        const angle = Math.atan2(cy / RY, cx / RX);
        const orderAngle = (TAU - ((angle + 1.2 + TAU) % TAU)) % TAU;
        // Deterministic facet tone for flat-shaded crystalline FEM look.
        const facetTone =
          0.5 + 0.32 * S(angle * 3 + rIdx * 1.4 + p * 2.1) + 0.18 * C(i * 1.7 + p);
        triangles.push({
          verts,
          cx,
          cy,
          angle,
          order: orderAngle / TAU,
          rBand: rIdx,
          isOuter: rIdx === rings.length - 2 && verts.filter((v) => v.r >= 0.99).length === 2,
          isInner: rIdx === 0 && verts.filter((v) => v.r <= R_INNER + 0.01).length === 2,
          facetTone,
        });
      }
    }
  }
  triangles.sort((a, b) => a.order - b.order);
  return { rings, triangles };
}

const FDM_CELLS = buildFdmCells();
const FEM_MESH = buildFemMesh();

/** @param {number} t */
export function hybridAssemblyPhase(t) {
  if (t < 1.35) return "Reference frame";
  if (t < 3.4) return "FDM & FEM wireframes";
  if (t < 8.7) return "Hybrid mesh assembly";
  if (t < 10.6) return "Coupling FDM ↔ FEM";
  return "Unified object";
}

/** @param {CanvasRenderingContext2D} ctx */
export function createHybridAssemblyRenderer(ctx) {
  const canvas = ctx.canvas;
  let W = 0;
  let cs = 0.9;
  let sn = 0.42;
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
  const at = (r, a, z) => project(RX * r * C(a), RY * r * S(a), z);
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

  function circle(r, z, a = 0, b = TAU, n = 108) {
    return coords((theta) => at(r, theta, z), a, b, n);
  }

  function orbit(r, z, a = 0, b = TAU, n = 140) {
    return coords((theta) => local(r * C(theta), r * S(theta), z), a, b, n);
  }

  function drawFloor(t, k) {
    const floor = -114;
    const stroke = bright ? "52,88,154" : "116,164,235";
    const accentCyan = bright ? "14,132,199" : "86,214,255";
    const accentFem = bright ? "168,42,188" : "238,130,250";

    ctx.save();
    ctx.globalAlpha = k;
    halo([-55, 110 * cs], 210, 72, "14,165,233", bright ? 0.12 : 0.22);
    halo([55, 110 * cs], 210, 72, "217,70,239", bright ? 0.1 : 0.18);

    for (let i = 0; i < 5; i += 1) {
      const r = [66, 148, 212, 230, 246][i];
      if (i === 4) ctx.setLineDash([1.5, 6]);
      path(
        orbit(r, floor, 0, TAU * (0.06 + 0.94 * k)),
        col(stroke, i === 2 ? 0.48 : 0.22),
        i === 2 ? 1 : 0.75,
      );
      ctx.setLineDash([]);
    }
    for (let i = 0; i < 96; i += 1) {
      const a = (TAU * i) / 96 + viewAngle * 0.24;
      const r = i % 12 === 0 ? 215 : i % 4 === 0 ? 219 : 223;
      line(
        local(r * C(a), r * S(a), floor),
        local(229 * C(a), 229 * S(a), floor),
        col(stroke, i % 12 === 0 ? 0.78 : 0.4),
        i % 12 === 0 ? 1.45 : 0.8,
      );
    }
    for (let i = 0; i < 4; i += 1) {
      const a = t * 0.24 + i * PI * 0.5;
      const pulseColor = i % 2 === 0 ? accentCyan : accentFem;
      path(orbit(230, floor, a, a + 0.19, 14), col(pulseColor, 0.88), 1.65);
      disc(local(230 * C(a), 230 * S(a), floor), 1.9, col(pulseColor, 0.96));
    }
    for (let i = -1; i <= 1; i += 1) {
      ctx.setLineDash([3, 5]);
      line(project(i * 147, -193, floor), project(i * 147, 193, floor), col(stroke, 0.24), 0.8);
      line(project(-235, i * 119, floor), project(235, i * 119, floor), col(stroke, 0.24), 0.8);
    }
    ctx.setLineDash([]);
    for (let c = 0; c < 4; c += 1) {
      const a = (c * PI) / 2;
      const b = at(1.06, a, floor);
      ctx.setLineDash([3, 5]);
      line(b, at(1.06, a, 88), col(stroke, 0.44), 0.8);
      ctx.setLineDash([]);
      disc(b, 1.8, col(c % 2 === 0 ? accentCyan : accentFem, 0.82));
    }
    ctx.setLineDash([1.5, 4]);
    line([0, -200], [0, 190], col(stroke, 0.36), 0.85);
    ctx.setLineDash([]);
    ctx.restore();
  }

  /**
   * Draw vertical coupling field arcs bridging FDM (cyan) below to FEM (magenta)
   * above, peaking as the two meshes physically unite into one coherent object.
   */
  function drawCouplingArcs(t, zBottom, zTop, intensity) {
    if (intensity <= 0.01) return;
    const cyan = bright ? "14,142,208" : "96,225,255";
    const fem = bright ? "178,46,204" : "245,150,255";
    const count = 18;
    ctx.save();
    for (let i = 0; i < count; i += 1) {
      const a = (TAU * i) / count + 0.18;
      if (S(a + viewAngle) > 0.5) continue;
      const bulge = 0.22 * (1 - ease(t, 8.8, 11.4)) + 0.06;
      const pts = coords(
        (q) =>
          at(
            1.02 + bulge * S(q * PI),
            a + 0.09 * S(PI * q),
            zBottom + (zTop - zBottom) * q,
          ),
        0,
        1,
        28,
      );
      const stroke = gradient(pts[0], pts[pts.length - 1], [
        [0, col(cyan, 0.46 * intensity)],
        [0.5, col("168,162,255", 0.52 * intensity)],
        [1, col(fem, 0.46 * intensity)],
      ]);
      path(pts, stroke, 1.05);
      const runner = (t * 0.42 + i / count) % 1;
      const idx = Math.min(pts.length - 1, Math.floor(runner * (pts.length - 1)));
      disc(
        pts[idx],
        1.6,
        col(runner < 0.5 ? cyan : fem, 0.85 * intensity),
      );
    }
    ctx.restore();
  }

  /**
   * Draw magnetization arrows along either lower (FDM) or upper (FEM) ring.
   */
  function drawMagnetizationArrows(z, isUpper, alpha) {
    if (alpha <= 0.01) return;
    const [mid, , hi, lo] = isUpper ? PALETTE.fem : PALETTE.fdm;
    const n = isUpper ? 20 : 16;
    const dir = isUpper ? 1 : -1;
    ctx.save();
    ctx.globalAlpha = alpha;
    for (let i = 0; i < n; i += 1) {
      const a = (i / n) * TAU + (isUpper ? 0.14 : 0.08);
      const p = (dr, da, h) => at(0.755 + dr, a + dir * da, z + h);
      const arrow = [
        p(-0.024, -0.1, 4.2),
        p(0.024, -0.1, 4.2),
        p(0.024, 0.024, 4.2),
        p(0.063, 0.024, 4.2),
        p(0, 0.116, 4.2),
        p(-0.063, 0.024, 4.2),
        p(-0.024, 0.024, 4.2),
      ];
      path(
        arrow.map(([x, y]) => [x, y + 2.4]),
        col(lo, 0.72),
        0.65,
        col(lo, 0.52),
        true,
      );
      path(
        arrow,
        col(bright ? mid : hi, 0.9),
        0.75,
        col("248,253,255", 0.96),
        true,
      );
    }
    ctx.restore();
  }

  /**
   * Lower Ring (FDM): Structured Cartesian voxel grid with staircase boundaries.
   */
  function drawFdmLayer(t, z) {
    const [mid, g1, hi, lo, shadow] = PALETTE.fdm;
    const wireProgress = ease(t, 0.25, 2.25);
    const assembleStart = 2.45;
    const assembleSpan = 2.65;
    const cellFlight = 0.52;
    const strokeBorder = bright ? "16,38,88" : "12,22,52";
    const edgeColor = bright ? mid : g1;

    if (wireProgress <= 0) return;

    // 1. Subtle FDM wireframe staircase outline before cells snap in.
    const solidDone = ease(t, assembleStart + assembleSpan, assembleStart + assembleSpan + 0.55);
    if (solidDone < 1) {
      ctx.save();
      ctx.globalAlpha = (1 - solidDone * 0.75) * ease(t, 0.25, 0.65);
      const visibleCount = Math.floor(FDM_CELLS.length * wireProgress);
      for (let i = 0; i < visibleCount; i += 1) {
        const cell = FDM_CELLS[i];
        const pts = [
          project(cell.x0, cell.y0, z),
          project(cell.x1, cell.y0, z),
          project(cell.x1, cell.y1, z),
          project(cell.x0, cell.y1, z),
        ];
        path(pts, col(edgeColor, 0.62), 0.85, null, true);
      }
      if (wireProgress < 1 && visibleCount > 0) {
        const head = FDM_CELLS[Math.min(FDM_CELLS.length - 1, visibleCount)];
        const tip = project(head.cx, head.cy, z);
        halo(tip, 20, 18, g1, 0.75);
        disc(tip, 2.5, col(hi, 0.98));
      }
      ctx.restore();
    }

    // 2. 3D Cartesian FDM brick voxels flying in and snapping into the grid.
    if (t <= assembleStart) return;
    const visibleCells = [];
    for (let i = 0; i < FDM_CELLS.length; i += 1) {
      const cell = FDM_CELLS[i];
      const start = assembleStart + cell.order * assembleSpan;
      const u = ramp(t, start, start + cellFlight);
      if (u <= 0) continue;
      const left = 1 - ease(u, 0, 1);
      const lift = -32 * left;
      const radialPush = left * 0.16;
      const ox = cell.cx * radialPush;
      const oy = cell.cy * radialPush;
      visibleCells.push({
        cell,
        u,
        start,
        ox,
        oy,
        dz: z + lift,
        depth: depthScore(cell.cx + ox, cell.cy + oy),
      });
    }
    // Painter's algorithm back-to-front sorting so overlapping 3D bricks occlude properly.
    visibleCells.sort((a, b) => a.depth - b.depth);

    for (const item of visibleCells) {
      const { cell, u, start, ox, oy, dz } = item;
      const flash =
        ease(u, 0.65, 1) * (1 - ease(t, start + cellFlight, start + cellFlight + 0.25));
      const x0 = cell.x0 + ox;
      const y0 = cell.y0 + oy;
      const x1 = cell.x1 + ox;
      const y1 = cell.y1 + oy;

      const t00 = project(x0, y0, dz);
      const t10 = project(x1, y0, dz);
      const t11 = project(x1, y1, dz);
      const t01 = project(x0, y1, dz);
      const b00 = project(x0, y0, dz - LAYER_DEPTH);
      const b10 = project(x1, y0, dz - LAYER_DEPTH);
      const b11 = project(x1, y1, dz - LAYER_DEPTH);
      const b01 = project(x0, y1, dz - LAYER_DEPTH);

      const gloss = Math.pow(Math.max(0, C(cell.angle + viewAngle + 2.3)), 4);
      const radialBright = 0.72 + 0.28 * ((cell.normR - R_INNER) / (1 - R_INNER));

      ctx.save();
      ctx.globalAlpha = ease(u, 0, 0.28);

      // Draw front-facing vertical voxel walls based on current camera view direction.
      const walls = [
        { face: [t00, t10, b10, b00], normalDepth: depthScore(0, -1), tone: lo },
        { face: [t10, t11, b11, b10], normalDepth: depthScore(1, 0), tone: shadow },
        { face: [t11, t01, b01, b11], normalDepth: depthScore(0, 1), tone: mid },
        { face: [t01, t00, b00, b01], normalDepth: depthScore(-1, 0), tone: lo },
      ];
      for (const wall of walls) {
        if (wall.normalDepth > -0.15) {
          path(
            wall.face,
            col(strokeBorder, 0.7),
            0.7,
            col(wall.tone, 0.94),
            true,
          );
        }
      }

      // Top Cartesian cell face with subtle metallic sheen & crisp FDM grid border.
      const topFill = gradient(t00, t11, [
        [0, col(g1, 0.92 * radialBright)],
        [0.55, col(mid, 0.96)],
        [1, col(lo, 0.94)],
      ]);
      path([t00, t10, t11, t01], col(strokeBorder, 0.85), 0.95, topFill, true);
      if (gloss > 0.05 || flash > 0) {
        path(
          [t00, t10, t11, t01],
          null,
          0,
          col(hi, 0.36 * gloss + 0.45 * flash + 0.06 * cell.shade),
          true,
        );
      }
      if (flash > 0.05) {
        path([t00, t10, t11, t01], col("235,252,255", 0.9 * flash), 1.45, null, true);
      }
      ctx.restore();
    }

    // Magnetization arrows emerge once FDM cells settle.
    drawMagnetizationArrows(z, false, ease(t, assembleStart + assembleSpan + 0.25, assembleStart + assembleSpan + 1.05));
  }

  /**
   * Middle Layer: Unified hybrid coupling ring connecting FDM and FEM.
   */
  function drawBridgeLayer(t, z) {
    const [mid, g1, hi, lo, shadow] = PALETTE.bridge;
    const trace = ease(t, 0.85, 2.75);
    const assembleStart = 4.1;
    const pieces = 20;
    const spacing = 0.095;
    const flight = 0.46;
    const settle = assembleStart + (pieces - 1) * spacing + flight;
    const lock = ease(t, settle - 0.1, settle + 0.35);
    const q = Math.atan2(-RY * sinA, RX * cosA);
    const rMax = Math.hypot(RX * cosA, RY * sinA);
    const edge = bright ? mid : g1;

    if (trace <= 0) return;

    // Wireframe guide before segments lock.
    if (lock < 1) {
      ctx.save();
      ctx.globalAlpha = ease(t, 0.85, 1.25) * (1 - lock * 0.6);
      for (const r of [R_INNER, 0.75, 1.0]) {
        path(
          circle(r, z, q, q + TAU * trace),
          col(edge, r === 1 ? 0.78 : 0.46),
          r === 1 ? 1.1 : 0.75,
        );
      }
      const spokeCount = Math.floor(48 * trace);
      for (let i = 0; i < spokeCount; i += 1) {
        const a = q + (TAU * i) / 48;
        line(at(R_INNER, a, z), at(1, a, z), col(edge, 0.34), 0.7);
      }
      ctx.restore();
    }

    // Assembling coupling segments.
    if (t > assembleStart && lock < 1) {
      const step = TAU / pieces;
      const batch = [];
      for (let i = 0; i < pieces; i += 1) {
        const start = assembleStart + i * spacing;
        const u = ramp(t, start, start + flight);
        if (u <= 0) continue;
        const left = 1 - ease(u, 0, 1);
        const ang = -0.3 + step * i;
        const radial = left * 0.28;
        const point = (r, f, h = 0) => {
          const a = ang + (f - 0.5) * step;
          const x = RX * (r * C(a) + radial * C(ang));
          const y = RY * (r * S(a) + radial * S(ang));
          return project(x, y, z + h);
        };
        batch.push({
          u,
          start,
          point,
          near: RX * sinA * C(ang) + RY * cosA * S(ang),
        });
      }
      batch.sort((a, b) => a.near - b.near);
      for (const { u, start, point: p, near } of batch) {
        const flash = ease(u, 0.65, 1) * (1 - ease(t, start + flight, start + flight + 0.2));
        const loop = (r, h) => coords((k) => p(r, k, h), 0, 1, 6);
        const topOuter = loop(1, 0);
        const topInner = loop(R_INNER, 0);
        const baseOuter = loop(1, -11);
        const side = gradient(p(0.51, 0, -10), p(1, 1, 0), [
          [0, col(shadow, 0.96)],
          [0.6, col(lo, 0.94)],
          [1, col(g1, 0.96)],
        ]);
        const face = gradient(p(0.5, 0.2), p(1, 0.8), [
          [0, col(mid, 0.9)],
          [0.5, col(g1, 0.92)],
          [1, col(mid, 0.94)],
        ]);
        ctx.save();
        ctx.globalAlpha = (1 - lock) * ease(u, 0, 0.3);
        const lid = [...topOuter, ...topInner.slice().reverse()];
        path(lid, col(hi, 0.85), 0.8, face, true);
        if (near > -24) {
          path([...topOuter, ...baseOuter.slice().reverse()], col(hi, 0.8), 0.75, side, true);
        }
        if (flash > 0) {
          path(topOuter, col("242,245,255", flash), 1.8);
        }
        ctx.restore();
      }
    }

    // Locked smooth coupling ring transitioning from cyan (FDM) through indigo to magenta (FEM).
    if (lock > 0) {
      const bridgeDepth = 11;
      ctx.save();
      ctx.globalAlpha = lock;
      const outside = circle(1, z);
      const inside = circle(R_INNER, z);
      const surface = gradient([-rMax, -z * cs - 40], [rMax, -z * cs + 40], [
        [0, col("56,189,248", 0.72)],
        [0.48, col(mid, 0.88)],
        [1, col("217,70,239", 0.76)],
      ]);
      path([...outside, ...inside.slice().reverse()], col(hi, 0.62), 1.0, surface, true);
      const frontTop = circle(1, z, q, q + PI, 72);
      const frontBase = circle(1, z - bridgeDepth, q, q + PI, 72);
      const wallGrad = gradient([-rMax, 0], [rMax, 0], [
        [0, col("14,165,233", 0.84)],
        [0.5, col(lo, 0.92)],
        [1, col("192,38,211", 0.84)],
      ]);
      path([...frontTop, ...frontBase.reverse()], col(hi, 0.7), 0.95, wallGrad, true);
      ctx.restore();
    }
  }

  /**
   * Upper Ring (FEM): Conforming unstructured Delaunay triangular prism elements
   * fitted smoothly to the circular inner and outer boundaries.
   */
  function drawFemLayer(t, z) {
    const [mid, g1, hi, lo, shadow] = PALETTE.fem;
    const wireProgress = ease(t, 1.35, 3.35);
    const assembleStart = 5.45;
    const assembleSpan = 2.95;
    const triFlight = 0.56;
    const meshStroke = bright ? "54,18,86" : "24,11,48";
    const wireColor = bright ? mid : g1;

    if (wireProgress <= 0) return;

    // 1. Conforming triangular FEM wireframe tracing smoothly around the upper ring.
    const solidDone = ease(t, assembleStart + assembleSpan, assembleStart + assembleSpan + 0.55);
    if (solidDone < 1) {
      ctx.save();
      ctx.globalAlpha = (1 - solidDone * 0.75) * ease(t, 1.35, 1.75);
      const visibleTris = Math.floor(FEM_MESH.triangles.length * wireProgress);
      for (let i = 0; i < visibleTris; i += 1) {
        const tri = FEM_MESH.triangles[i];
        const pts = tri.verts.map((v) => project(v.x, v.y, z));
        path(pts, col(wireColor, 0.65), 0.82, null, true);
      }
      // Smooth conforming outer/inner boundary circles.
      const q = Math.atan2(-RY * sinA, RX * cosA);
      path(circle(1, z, q, q + TAU * wireProgress), col(hi, 0.92), 1.35);
      path(circle(R_INNER, z, q, q + TAU * wireProgress), col(wireColor, 0.75), 1.05);
      if (wireProgress < 1 && visibleTris > 0) {
        const head = FEM_MESH.triangles[Math.min(FEM_MESH.triangles.length - 1, visibleTris)];
        const tip = project(head.cx, head.cy, z);
        halo(tip, 20, 18, g1, 0.78);
        disc(tip, 2.5, col(hi, 0.98));
      }
      ctx.restore();
    }

    // 2. Individual triangular prism FEM elements flying in from above and conforming cleanly.
    if (t <= assembleStart) return;
    const batch = [];
    for (let i = 0; i < FEM_MESH.triangles.length; i += 1) {
      const tri = FEM_MESH.triangles[i];
      const start = assembleStart + tri.order * assembleSpan;
      const u = ramp(t, start, start + triFlight);
      if (u <= 0) continue;
      const left = 1 - ease(u, 0, 1);
      const lift = 38 * left;
      const radialPush = left * 0.22;
      const ox = tri.cx * radialPush;
      const oy = tri.cy * radialPush;
      batch.push({
        tri,
        u,
        start,
        ox,
        oy,
        dz: z + lift,
        depth: depthScore(tri.cx + ox, tri.cy + oy),
      });
    }
    batch.sort((a, b) => a.depth - b.depth);

    for (const item of batch) {
      const { tri, u, start, ox, oy, dz } = item;
      const flash =
        ease(u, 0.65, 1) * (1 - ease(t, start + triFlight, start + triFlight + 0.25));
      const topPts = tri.verts.map((v) => project(v.x + ox, v.y + oy, dz));
      const botPts = tri.verts.map((v) =>
        project(v.x + ox, v.y + oy, dz - LAYER_DEPTH),
      );

      const gloss = Math.pow(Math.max(0, C(tri.angle + viewAngle + 2.1)), 4);
      const tone = tri.facetTone;

      ctx.save();
      ctx.globalAlpha = ease(u, 0, 0.28);

      // Draw exposed triangular prism side walls facing camera.
      for (let e = 0; e < 3; e += 1) {
        const next = (e + 1) % 3;
        const v0 = tri.verts[e];
        const v1 = tri.verts[next];
        const mx = (v0.x + v1.x) * 0.5;
        const my = (v0.y + v1.y) * 0.5;
        // Outward normal approximation for boundary facets & flying elements.
        const isBoundaryEdge =
          (v0.r >= 0.99 && v1.r >= 0.99) ||
          (v0.r <= R_INNER + 0.01 && v1.r <= R_INNER + 0.01);
        if (isBoundaryEdge || u < 0.95) {
          const wallDepth = depthScore(mx, my);
          const isOuterEdge = v0.r >= 0.99 && v1.r >= 0.99;
          const visibleWall = isOuterEdge ? wallDepth > -18 : wallDepth < 28;
          if (visibleWall || u < 0.95) {
            path(
              [topPts[e], topPts[next], botPts[next], botPts[e]],
              col(meshStroke, 0.62),
              0.7,
              col(isOuterEdge ? lo : shadow, 0.95),
              true,
            );
          }
        }
      }

      // Faceted triangular top element with distinct FEM Delaunay shading.
      const baseRgb = tone > 0.68 ? g1 : tone > 0.35 ? mid : lo;
      const facetFill = gradient(topPts[0], topPts[2], [
        [0, col(baseRgb, 0.97)],
        [1, col(tone > 0.5 ? hi : mid, 0.92)],
      ]);
      path(topPts, col(meshStroke, 0.88), 1.0, facetFill, true);

      if (gloss > 0.05 || flash > 0) {
        path(
          topPts,
          null,
          0,
          col(hi, 0.35 * gloss + 0.48 * flash),
          true,
        );
      }
      if (flash > 0.05) {
        path(topPts, col("255,240,255", 0.92 * flash), 1.45, null, true);
      }
      ctx.restore();
    }

    // Crisp conforming outer & inner FEM perimeter highlight once settled.
    if (solidDone > 0) {
      const q = Math.atan2(-RY * sinA, RX * cosA);
      ctx.save();
      ctx.globalAlpha = solidDone;
      path(circle(1, z, q, q + PI), col(hi, 0.95), 1.55);
      path(circle(R_INNER, z, q + PI, q + TAU), col(hi, 0.82), 1.15);
      ctx.restore();
    }

    // Magnetization arrows emerge once the FEM mesh settles.
    drawMagnetizationArrows(
      z,
      true,
      ease(t, assembleStart + assembleSpan + 0.25, assembleStart + assembleSpan + 1.05),
    );
  }

  function drawCallout(p, side, text, tone, amount, offsetY = 0) {
    if (amount <= 0.01 || W < 685 || W / zoom < 760) return;
    ctx.save();
    ctx.globalAlpha = amount;
    const x = side * 268;
    const y = p[1] + offsetY;
    const color = bright ? "56,88,138" : "166,190,228";
    const lead = side * (W / zoom > 875 ? 344 : 308);
    path([p, [x, y], [lead, y]], col(color, 0.68), 0.95);
    disc(p, 4.3, col(tone, 0.34));
    disc(p, 1.9, col(tone, 1));
    disc([lead, y], 1.6, col(color, 0.86));
    ctx.textAlign = side === 1 ? "right" : "left";
    ctx.fillStyle = col(bright ? "36,54,94" : "206,220,250");
    ctx.font = "500 " + Math.max(10, 11 / zoom) + "px ui-monospace, Consolas, monospace";
    ctx.fillText(text, lead, y - 8);
    ctx.restore();
  }

  return function draw(t, width, H, light, camera) {
    W = width;
    bright = light;
    const dpr = canvas.width / W;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    if (!W || !H) return;

    ctx.lineJoin = "round";
    ctx.lineCap = "round";
    zoom = Math.min(W / (W < 645 ? 505 : 675), H / 475, 1.44);
    ctx.setTransform(zoom * dpr, 0, 0, zoom * dpr, (W * dpr) / 2, H * dpr * 0.495);

    viewAngle =
      -0.72 +
      1.95 * ease(t, 0.1, 11.4) +
      0.85 * ease(t, 7.6, 12.6) +
      camera;
    sn = 0.42 + 0.085 * ease(t, 2.2, 8.2) + 0.028 * C(t * 0.65);
    cs = Math.sqrt(1 - sn * sn);
    cosA = C(viewAngle);
    sinA = S(viewAngle);

    // Initially well-separated so FDM and FEM meshes read clearly,
    // then tightly converging into ONE coherent hybrid object!
    const converge = ease(t, 8.2, 11.4);
    const half = 94 - converge * 62;
    const zBottom = -half + 6;
    const zBridge = 6;
    const zTop = half + 6;

    const floorFade = 0.4 + 0.6 * ease(t, 0, 0.85);
    halo([-42, 16], 210, 155, "14,165,233", bright ? 0.09 : 0.14);
    halo([42, -16], 210, 155, "217,70,239", bright ? 0.08 : 0.13);

    drawFloor(t, floorFade);

    // Coupling field arcs peak during FDM <-> FEM unification.
    const arcAlpha =
      ease(t, 2.2, 4.6) * 0.48 +
      ease(t, 8.0, 9.8) * (1 - 0.55 * ease(t, 11.0, 12.4)) * 0.52;
    drawCouplingArcs(t, zBottom, zTop, arcAlpha);

    // Draw back-to-front vertical stack: Lower FDM -> Middle Bridge -> Upper FEM.
    drawFdmLayer(t, zBottom);
    drawBridgeLayer(t, zBridge);
    drawFemLayer(t, zTop);

    // Subtle unification glow ring around the seam as the two structures lock together.
    const seamGlow = ease(t, 9.4, 10.8) * (1 - 0.45 * ease(t, 11.3, 12.6));
    if (seamGlow > 0.01) {
      ctx.save();
      ctx.globalAlpha = seamGlow;
      const glowPts = circle(1.03, zBridge + 2, 0, TAU, 108);
      const seamGrad = gradient([-200, 0], [200, 0], [
        [0, col("56,189,248", 0.72)],
        [0.5, col("224,232,255", 0.92)],
        [1, col("236,72,153", 0.72)],
      ]);
      path(glowPts, seamGrad, 2.1);
      ctx.restore();
    }

    // Orbiting initialization sparks during reference frame setup.
    if (t < 1.7) {
      const v = 1 - ease(t, 1.1, 1.65);
      for (const idx of [0, 1, 2]) {
        const h = (idx * TAU) / 3 + t * 2.4;
        const sparkColor = idx % 2 === 0 ? "56,189,248" : "232,121,249";
        path(orbit(108, 0, h, h + 1.25, 28), col(sparkColor, 0.58 * v), 1.6);
        disc(local(108 * C(h), 108 * S(h), 0), 2.1, col("235,248,255", v));
      }
    }

    // Technical callout labels for FDM, Unified Bridge, and FEM.
    const q = Math.atan2(-RY * sinA, RX * cosA);
    drawCallout(
      at(1, q + 0.12, zTop),
      1,
      "Upper ring · FEM mesh",
      bright ? "172,30,196" : "245,156,255",
      ease(t, 2.5, 3.4),
      -34,
    );
    drawCallout(
      at(1, q + PI - 0.06, zBridge),
      -1,
      "Unified ProblemIR",
      bright ? "82,86,214" : "180,190,255",
      ease(t, 4.1, 4.9),
      -10,
    );
    drawCallout(
      at(1, q + 0.42, zBottom),
      1,
      "Lower ring · FDM grid",
      bright ? "12,128,198" : "104,224,255",
      ease(t, 1.2, 2.1),
      26,
    );

    ctx.globalAlpha = 1;
  };
}
