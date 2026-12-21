// This file must be usable as a standalone browser module before React downloads.
// The interactive player imports the same geometry, projection and shading code.
// Startup uses the shared mirrored FDM/FEM vortex and logo renderer. The
// independent three-layer illustration remains available in Home. Connection
// milestones are always driven by the session API.
import { createHybridAssemblyRenderer, hybridAssemblyPhase } from "./hybrid-assembly-renderer.mjs";

const PLAYER_PROTOCOL_VERSION = 5;
const DEFAULT_APPEARANCE_KEY = "fullmag.home.appearance.v1";
const WORKER_HANDSHAKE_TIMEOUT_MS = 2500;
const TRANSFERRED_CANVASES = new WeakSet();

const PI = Math.PI,
  TAU = PI * 2,
  C = Math.cos,
  S = Math.sin;
const ramp = (t, a, b) => Math.max(0, Math.min(1, (t - a) / (b - a)));
const ease = (t, a, b) => {
  const x = ramp(t, a, b);
  return x * x * (3 - 2 * x);
};
const piecesPerLayer = 20,
  flight = 0.49,
  spacing = 0.073;
const assembleAt = (j) => 3.84 + j * 1.14;
const settleAt = (j) => assembleAt(j) + (piecesPerLayer - 1) * spacing + flight;

/** @param {number} t @param {number} layer @param {number} piece */
export function pieceProgress(t, layer, piece) {
  const start = assembleAt(layer) + spacing * piece;
  return ramp(t, start, start + flight);
}

/** @param {number} t */
export function assemblyPhase(t) {
  return t < 1.1
    ? "Reference axes"
    : t < assembleAt(0)
      ? "Wireframe"
      : t < settleAt(2) + 0.34
        ? "Layer assembly"
        : "Shaded model";
}

/** Normalize persisted or caller-supplied motion policy.
 * @param {unknown} raw
 * @param {boolean} [fallbackMotion]
 * @returns {"system" | "always" | "off"}
 */
export function resolveMotionMode(raw, fallbackMotion = true) {
  if (raw === "system" || raw === "always" || raw === "off") return raw;
  return fallbackMotion === false ? "off" : "system";
}

/** Diagnose why automatic playback is active or paused/blocked. */
export function computeAutoplayStopReason({
  disposed = false,
  unavailable = false,
  failed = false,
  forcedMatches = false,
  motion = true,
  motionMode = "system",
  reducedMatches = false,
  paused = false,
  hidden = false,
  startup = true,
  clockArmed = true,
}) {
  if (disposed) return "disposed";
  if (unavailable) return "unavailable";
  if (failed) return "failed";
  if (forcedMatches) return "forced-colors";
  const resolved = resolveMotionMode(motionMode, motion);
  if (resolved === "off" || !motion) return "app-motion-off";
  if (resolved === "system" && reducedMatches) return "os-reduced-motion";
  if (paused) return "paused";
  if (hidden) return "document-hidden";
  if (startup && !clockArmed) return "waiting-first-paint";
  return "running";
}

/** @param {CanvasRenderingContext2D} ctx */
export function createAssemblyRenderer(ctx) {
  const canvas = ctx.canvas;
  let W = 0,
    cs = 0.9,
    sn = 0.42,
    cosA = 1,
    sinA = 0,
    viewAngle = 0,
    zoom = 1,
    bright = false;
  const rx = 187,
    ry = 139;
  const col = (ink, p = 1) => "rgba(" + ink + "," + Math.max(0, Math.min(1, p)) + ")";
  const local = (x, y, z) => [x, y * sn - z * cs];
  const project = (x, y, z) => local(x * cosA - y * sinA, x * sinA + y * cosA, z);
  const at = (r, a, z) => project(rx * r * C(a), ry * r * S(a), z);
  function path(pts, stroke, width = 1, fill = null, close = false) {
    if (!pts.length) return;
    ctx.beginPath();
    ctx.moveTo(...pts[0]);
    for (let i = 1; i < pts.length; i++) ctx.lineTo(...pts[i]);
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
    const g = ctx.createLinearGradient(...p, ...q);
    for (const [n, c] of stops) g.addColorStop(n, c);
    return g;
  }
  function halo([x, y], w, h, color, amt) {
    ctx.save();
    ctx.translate(x, y);
    ctx.scale(w, h);
    const g = ctx.createRadialGradient(0, 0, 0, 0, 0, 1);
    g.addColorStop(0, col(color, amt));
    g.addColorStop(0.48, col(color, amt * 0.35));
    g.addColorStop(1, col(color, 0));
    ctx.fillStyle = g;
    ctx.fillRect(-1, -1, 2, 2);
    ctx.restore();
  }
  function coords(f, a = 0, b = TAU, n = 96) {
    const ps = [];
    for (let i = 0; i <= n; i++) ps.push(f(a + ((b - a) * i) / n));
    return ps;
  }
  function circle(r, z, a = 0, b = TAU, n = 108) {
    return coords((theta) => at(r, theta, z), a, b, n);
  }
  function orbit(r, z, a = 0, b = TAU, n = 140) {
    return coords((t) => local(r * C(t), r * S(t), z), a, b, n);
  }
  const metallic = [
    ["57,121,235", "108,177,255", "185,225,255", "39,68,181", "57,83,142"],
    ["119,77,212", "178,140,251", "225,205,255", "89,54,170", "102,69,150"],
    ["11,153,178", "65,211,219", "185,255,255", "10,97,145", "55,93,142"],
  ];
  function drawFloor(t, k) {
    const floor = -104,
      stroke = bright ? "63,97,160" : "122,170,237",
      color = bright ? "33,126,180" : "123,211,255";
    ctx.save();
    ctx.globalAlpha = k;
    halo([0, 105 * cs], 270, 86, "33,93,185", bright ? 0.16 : 0.26);
    for (let i = 0; i < 5; i++) {
      const r = [65, 146, 211, 229, 245][i];
      if (i === 4) ctx.setLineDash([1.5, 6]);
      path(
        orbit(r, floor, 0, TAU * (0.05 + 0.95 * k)),
        col(stroke, i === 2 ? 0.5 : 0.23),
        i === 2 ? 1 : 0.75,
      );
      ctx.setLineDash([]);
    }
    for (let i = 0; i < 96; i++) {
      const a = (TAU * i) / 96 + viewAngle * 0.24,
        r = i % 12 === 0 ? 215 : i % 4 === 0 ? 218 : 222;
      line(
        local(r * C(a), r * S(a), floor),
        local(228 * C(a), 228 * S(a), floor),
        col(stroke, i % 12 === 0 ? 0.8 : 0.42),
        i % 12 === 0 ? 1.5 : 0.85,
      );
    }
    for (let i = 0; i < 4; i++) {
      const a = t * 0.22 + i * PI * 0.5;
      path(orbit(229, floor, a, a + 0.18, 15), col(color, 0.88), 1.6);
      disc(local(229 * C(a), 229 * S(a), floor), 1.9, col(color, 0.96));
    }
    for (let i = -1; i <= 1; i++) {
      ctx.setLineDash([3, 5]);
      line(project(i * 147, -193, floor), project(i * 147, 193, floor), col(stroke, 0.26), 0.8);
      line(project(-235, i * 119, floor), project(235, i * 119, floor), col(stroke, 0.26), 0.8);
    }
    ctx.setLineDash([]);
    for (let k = 0; k < 4; k++) {
      const a = (k * PI) / 2;
      const b = at(1.055, a, floor);
      ctx.setLineDash([3, 5]);
      line(b, at(1.055, a, 78), col(stroke, 0.5), 0.85);
      ctx.setLineDash([]);
      disc(b, 1.9, col(color, 0.8));
    }
    const m = [0, 0];
    ctx.setLineDash([1.5, 4]);
    line([m[0], -195], [m[0], 185], col(stroke, 0.42), 0.9);
    ctx.setLineDash([]);
    ctx.restore();
  }
  function drawArcs(t, alpha) {
    const mix = bright ? "36,114,169" : "111,221,255";
    for (let i = 0; i < 15; i++) {
      const a = (TAU * i) / 15 + 0.25;
      if (S(a + viewAngle) > 0.45) continue;
      const pts = coords(
        (q) => at(1.03 + 0.31 * S(q * PI), a + 0.1 * S(PI * q), 87 - 174 * q),
        0,
        1,
        44,
      );
      path(pts, col(mix, 0.18 * alpha), 0.8);
      const r = (t * 0.19 + i / 11) % 1;
      disc(pts[Math.floor(r * 43)], 1.25, col(mix, 0.58 * alpha));
    }
  }
  function ring(z, j, wave, fill, alpha, vec) {
    const colors = metallic[j],
      [mid, g1, hi, lo, shadow] = colors,
      depth = 16,
      r0 = 0.505,
      q = Math.atan2(-ry * sinA, rx * cosA),
      rMax = Math.hypot(rx * cosA, ry * sinA),
      edge = bright ? mid : g1;
    const spin = 1.2 + viewAngle * 0.3;
    ctx.save();
    ctx.globalAlpha = alpha;
    const em = bright ? mid : hi;
    if (wave < 1) {
      const count = Math.floor(72 * wave);
      for (const r of [r0, 0.63, 0.74, 0.87, 1]) {
        path(circle(r, z, q, q + TAU * wave), col(edge, r === 1 ? 0.96 : 0.63), r === 1 ? 1.3 : 0.85);
        path(circle(r, z - depth, q, q + TAU * wave), col(edge, 0.22), 0.7);
      }
      for (let i = 0; i < count; i++) {
        const angle = (TAU * i) / 72 + q;
        path(
          [at(r0, angle, z - depth), at(r0, angle, z), at(1, angle, z), at(1, angle, z - depth)],
          col(edge, i % 4 === 0 ? 0.8 : 0.42),
          0.8,
        );
      }
      const e = at(1, q + TAU * wave, z);
      halo(e, 19, 18, g1, 0.7);
      disc(e, 2.4, col(hi, 0.96));
      ctx.restore();
      return;
    }
    const gl = bright ? 0.81 : 1;
    // Back of the internal wall, holes and front rims share the same 3D projection.
    function wall(r, s, e, inside) {
      const f1 = circle(r, z, s, e, 75),
        f2 = circle(r, z - depth, s, e, 75);
      const x = r * rMax;
      const band = gradient(
        [-x, 0],
        [x, 0],
        [
          [0, col(lo, 0.87 * fill)],
          [0.045, col(hi, 0.95 * fill)],
          [0.086, col(g1, 0.96 * fill)],
          [0.21, col(mid, 0.96 * fill)],
          [0.3, col(lo, 0.99 * fill)],
          [0.47, col(shadow, 0.99 * fill)],
          [0.61, col(mid, 0.96 * fill)],
          [0.78, col(g1, fill)],
          [0.82, col(hi, 0.94 * fill)],
          [0.86, col(g1, 0.99 * fill)],
          [0.93, col(mid, 0.97 * fill)],
          [1, col(lo, 0.88 * fill)],
        ],
      );
      path([...f1, ...f2.reverse()], col(edge, 0.65), 0.9, band, true);
      for (let i = 0; i < 96; i++) {
        const a = (TAU * i) / 96;
        const inFront = S(a - q) > 0;
        if (inFront === inside) continue;
        line(
          at(r, a, z),
          at(r, a, z - depth),
          col(em, i % 6 === 0 ? 0.56 : 0.19),
          i % 6 === 0 ? 0.98 : 0.56,
        );
      }
      path(circle(r, z - depth * 0.23, s, e), col(hi, 0.43 * fill), 0.65);
      path(circle(r, z - depth * 0.8, s, e), col(lo, 0.5 * fill), 0.75);
      path(circle(r, z - depth, s, e), col(edge, 0.86), 1.12);
    }
    wall(r0, q + PI, q + TAU, true);
    path(circle(1, z - depth, q + PI, q + TAU), col(edge, 0.16 * (1 - fill)), 0.8);
    const outside = circle(1, z),
      inside = circle(r0, z);
    const surface = gradient(
      [-rMax, -z * cs - 50],
      [rMax, -z * cs + 55],
      [
        [0, col(g1, 0.97 * fill)],
        [0.23, col(mid, 0.98 * fill)],
        [0.43, col(lo, 0.96 * fill)],
        [0.56, col(mid, 0.98 * fill)],
        [0.87, col(g1, 0.99 * fill)],
        [1, col(hi, 0.98 * fill)],
      ],
    );
    path([...outside, ...inside.slice().reverse()], null, 0, surface, true);
    for (let i = 0; i < 64; i++) {
      const a = (i / 64) * TAU,
        b = a + TAU / 64,
        shine = Math.pow(Math.max(0, C(a + viewAngle + 2.35)), 8) * 0.35 + 0.026;
      path(
        [at(r0, a, z), at(1, a, z), at(1, b, z), at(r0, b, z)],
        null,
        0,
        col(hi, shine * fill),
        true,
      );
      line(
        at(r0, a, z),
        at(1, a, z),
        col(fill < 0.35 ? edge : hi, (i % 4 === 0 ? 0.64 : 0.3) * (1 - fill * 0.48)),
        i % 4 === 0 ? 0.93 : 0.67,
      );
    }
    for (let i = 0; i <= 8; i++) {
      const r = r0 + (1 - r0) * (i / 8);
      path(
        circle(r, z),
        col(
          i === 0 || i === 8 ? em : fill < 0.35 ? edge : hi,
          (i === 0 || i === 8 ? 0.98 : i % 2 === 0 ? 0.46 : 0.28) * gl,
        ),
        i === 0 || i === 8 ? 1.48 : 0.74,
      );
    }
    wall(1, q, q + PI, false);
    // Fine perimeter highlights provide edge depth on both themes.
    path(circle(1, z, q, q + PI), col(hi, 0.96 * fill), 1.45);
    path(circle(r0, z, q + PI, q + TAU), col(hi, 0.86 * fill), 1.1);
    if (fill > 0) {
      for (let h = 0; h < 3; h++) {
        const p = 1.76 + (h * TAU) / 3 + 0.7 * spin;
        path(circle(0.967, z + 0.25, p, p + 0.57, 24), col(hi, 0.95 * fill), 2.3);
        path(circle(0.55, z + 0.25, p + 0.4, p + 1, 24), col(hi, 0.86 * fill), 1.4);
        disc(at(0.965, p + 0.55, z + 1), 1.95, col(hi, 0.95 * fill));
      }
    }
    if (vec > 0 && j !== 1) {
      const n = j === 2 ? 20 : 16;
      ctx.save();
      ctx.globalAlpha = alpha * vec;
      const arrows = [];
      for (let i = 0; i < n; i++) {
        const a = (i / n) * TAU + 0.14;
        const d = j === 0 ? -1 : 1;
        const p = (dr, da, h) => at(0.75 + dr, a + d * da, z + h);
        const P = [
          p(-0.025, -0.103, 4),
          p(0.025, -0.103, 4),
          p(0.025, 0.025, 4),
          p(0.065, 0.025, 4),
          p(0, 0.117, 4),
          p(-0.065, 0.025, 4),
          p(-0.025, 0.025, 4),
        ];
        arrows.push(P);
      }
      for (const P of arrows) {
        path(
          P.map(([x, y]) => [x, y + 2.5]),
          col(lo, 0.7),
          0.7,
          col(lo, 0.53),
          true,
        );
        path(P, col(hi, 0.85), 0.7, col("245,253,255", 0.94), true);
      }
      ctx.restore();
    }
    ctx.restore();
  }
  function label(p, side, text, tone, amount, offsetY = 0) {
    if (amount <= 0 || W < 685 || W / zoom < 760) return;
    ctx.save();
    ctx.globalAlpha = amount;
    const x = side * 270,
      y = p[1] + offsetY;
    const color = bright ? "56,88,138" : "166,190,228";
    const lead = side * (W / zoom > 875 ? 338 : 305);
    path([p, [x, y], [lead, y]], col(color, 0.66), 0.95);
    disc(p, 4.1, col(tone, 0.34));
    disc(p, 1.8, col(tone, 1));
    disc([lead, y], 1.6, col(color, 0.86));
    ctx.textAlign = side === 1 ? "right" : "left";
    ctx.fillStyle = col(bright ? "44,63,103" : "198,214,248");
    ctx.font = "400 " + Math.max(10, 11 / zoom) + "px monospace";
    ctx.fillText(text, lead, y - 8);
    ctx.restore();
  }
  // Annular sectors are constructed in object space and projected after each piece's motion.
  function constructLayer(t, z, j, opacity) {
    const [mid, g1, hi, lo, shadow] = metallic[j],
      r0 = 0.505,
      depth = 16,
      step = TAU / piecesPerLayer,
      dir = j === 1 ? -1 : 1;
    const batch = [];
    for (let i = 0; i < piecesPerLayer; i++) {
      const start = assembleAt(j) + spacing * i,
        u = pieceProgress(t, j, i);
      if (!u) continue;
      const left = 1 - ease(u, 0, 1),
        ang = -0.43 + dir * step * i + j * 0.84;
      const radial = left * (0.335 + 0.05 * C(i * 1.6)),
        turn = -dir * 0.103 * left,
        lift = (j === 0 ? 22 : 30) * left,
        lean = 0.26 * left;
      const point = (r, f, h = 0) => {
        const a = ang + (f - 0.5) * step + turn,
          x = rx * (r * C(a) + radial * C(ang + turn)),
          y = ry * (r * S(a) + radial * S(ang + turn));
        return project(x, y, z + h + lift + lean * (r - 0.75) * 155);
      };
      batch.push({
        i,
        u,
        start,
        ang,
        point,
        near: rx * S(viewAngle) * C(ang) + ry * C(viewAngle) * S(ang),
      });
    }
    batch.sort((a, b) => a.near - b.near);
    for (const { u, start, ang, point: p, near } of batch) {
      const gloss = Math.pow(Math.max(0, C(ang + viewAngle + 2.35)), 5);
      const flash = ease(u, 0.68, 1) * (1 - ease(t, start + flight, start + flight + 0.22));
      ctx.save();
      ctx.globalAlpha = opacity * ease(u, 0, 0.32);
      const loop = (r, h) => coords((k) => p(r, k, h), 0, 1, 7);
      const topOuter = loop(1, 0),
        topInner = loop(r0, 0),
        baseOuter = loop(1, -depth),
        baseInner = loop(r0, -depth);
      const side = gradient(p(0.51, 0, -13), p(1, 1, -1), [
        [0, col(shadow, 0.99)],
        [0.64, col(lo, 0.97)],
        [1, col(g1, 0.99)],
      ]);
      const face = gradient(p(0.5, 0.2), p(1, 0.8), [
        [0, col(mid, 0.96)],
        [0.47, col(g1, 0.98)],
        [1, col(mid, 0.99)],
      ]);
      for (const f of [0, 1])
        path([p(r0, f), p(1, f), p(1, f, -depth), p(r0, f, -depth)], col(hi, 0.76), 0.76, side, true);
      if (near < 28)
        path([...topInner, ...baseInner.slice().reverse()], col(hi, 0.75), 0.7, side, true);
      const lid = [...topOuter, ...topInner.slice().reverse()];
      path(lid, col(hi, 0.94), 0.87, face, true);
      path(lid, null, 0, col(hi, 0.22 * gloss + 0.07 + flash * 0.52), true);
      for (const r of [0.62, 0.745, 0.87]) path(loop(r, 0.25), col(hi, 0.42), 0.59);
      if (near > -28) {
        path([...topOuter, ...baseOuter.slice().reverse()], col(hi, 0.91), 0.81, side, true);
        for (let f = 0; f <= 1; f += 0.25) line(p(1, f), p(1, f, -depth), col(hi, 0.43), 0.58);
      }
      path(topOuter, col(hi, 0.95), 1.25);
      if (flash > 0) {
        halo(p(0.83, 0.5, 1), 19, 11, hi, 0.45 * flash);
        path(loop(0.98, 0.06), col("249,253,255", flash), 2);
      }
      ctx.restore();
    }
  }

  return function draw(t, width, H, light, camera, failed) {
    W = width;
    bright = light;
    const dpr = canvas.width / W;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    if (!W || !H) return;
    ctx.lineJoin = "round";
    ctx.lineCap = "round";
    zoom = Math.min(W / (W < 645 ? 503 : 665), H / 465, 1.46);
    ctx.setTransform(zoom * dpr, 0, 0, zoom * dpr, (W * dpr) / 2, H * dpr * 0.485);
    viewAngle = -0.7 + 1.93 * ease(t, 0.1, 10.8) + 0.82 * ease(t, 6.1, 11.8) + camera;
    sn = 0.41 + 0.095 * ease(t, 2, 7) + 0.035 * C(t * 0.7);
    cs = Math.sqrt(1 - sn * sn);
    cosA = C(viewAngle);
    sinA = S(viewAngle);
    const fade = 0.38 + 0.62 * ease(t, 0, 0.8),
      end = ease(t, 7.3, 11.9),
      half = 85 - end * 29;
    const q = Math.atan2(-ry * sinA, rx * cosA),
      z0 = -half + 8,
      z1 = 8,
      z2 = half + 8;
    ctx.globalAlpha = failed ? 0.68 : 1;
    halo([0, -4], 225, 176, "110,140,250", bright ? 0.12 : 0.16);
    drawFloor(t, fade);
    drawArcs(t, ease(t, 1.5, 5.5));
    for (let j = 0; j < 3; j++) {
      const pivot = 0.25 + 0.66 * j;
      const trace = ease(t, pivot, pivot + 1.6),
        f = ease(t, 3.8 + j * 0.9, 5.8 + j * 1.08),
        a = ease(t, pivot, pivot + 0.38);
      const z = [z0, z1, z2][j] - (1 - trace) * 22;
      const build = !failed,
        lock = ease(t, settleAt(j) - 0.08, settleAt(j) + 0.34);
      if (a > 0)
        ring(
          z,
          j,
          trace,
          build ? lock : f,
          a * (failed ? 0.55 : 1),
          build
            ? ease(t, settleAt(j) + 0.04, settleAt(j) + 0.67)
            : ease(t, 5.9 + j * 0.75, 7.4 + j * 0.8),
        );
      if (build && t > assembleAt(j) && lock < 1) constructLayer(t, z, j, 1 - lock);
    }
    if (t < 1.6) {
      const v = 1 - ease(t, 1.03, 1.55);
      for (const a of [0, 1, 2]) {
        const h = (a * TAU) / 3 + t * 2.35;
        path(orbit(105, 0, h, h + 1.3, 30), col(bright ? "47,102,180" : "133,233,247", 0.58 * v), 1.6);
        disc(local(105 * C(h), 105 * S(h), 0), 2, col(bright ? "38,107,167" : "193,255,255", v));
      }
    }
    if (!failed) {
      label(
        at(1, q + 0.1, z2),
        1,
        "Upper layer",
        bright ? "8,100,154" : "130,236,255",
        ease(t, 2.95, 3.75),
        -31,
      );
      label(
        at(1, q + PI - 0.05, z1),
        -1,
        "Spacer",
        bright ? "97,64,180" : "211,172,255",
        ease(t, 2.2, 3.25),
        -18,
      );
      label(
        at(1, q + 0.42, z0),
        1,
        "Lower layer",
        bright ? "41,80,183" : "152,190,255",
        ease(t, 1.45, 2.4),
        25,
      );
    }
    ctx.globalAlpha = 1;
  };
}

const startupIntro = 0;
const startupMorph = 10.2;
const startupEnd = 13.6;
const startupBuildSeconds = 6.8;
const startupMorphSeconds = 2.2;

/** Use the website's geometry timeline and hold the final mark until ready. */
export function startupFrame(seconds) {
  const elapsed = Math.max(0, Number.isFinite(seconds) ? seconds : 0);
  if (elapsed <= startupBuildSeconds) {
    return startupMorph * elapsed / startupBuildSeconds;
  }
  return startupMorph + (startupEnd - startupMorph) * ramp(
    elapsed, startupBuildSeconds, startupBuildSeconds + startupMorphSeconds,
  );
}

export function startupPhase(frame) {
  return frame >= startupEnd ? "FullMag logotype" : hybridAssemblyPhase(frame);
}

/** The last tenth is reserved for the confirmed session and mounted interface.
 * This is progress through the startup sequence, not a byte or time estimate.
 * @param {number} frame
 * @param {boolean} ready
 */
export function startupProgress(frame, ready) {
  if (frame >= startupEnd && ready) return 100;
  return Math.floor(90 * ramp(frame, startupIntro, startupEnd));
}

/** @param {HTMLProgressElement | null} bar @param {number} value */
export function paintStartupProgress(bar, value) {
  if (!bar) return;
  if (bar.value !== value) bar.value = value;
  const meter = bar.parentElement;
  if (meter && meter.dataset.percent !== String(value)) {
    meter.dataset.percent = String(value);
  }
}

// Use only time between presented frames. A delayed JS task, a background tab or
// a slow first paint must not consume the next part of the assembly.
export function assemblyStep(previous, now) {
  return previous === null ? 0 : Math.max(0, Math.min(40, now - previous)) / 1000;
}

export function completionProgress(seconds) {
  return Math.floor(90 + 10 * ease(seconds, 0, 1.1));
}

// The same clock drives both the worker and the main-thread fallback. For startup
// canvases it renders frame 0 immediately and waits for clockArmed=true (after the
// main thread confirms compositor presentation) before advancing elapsed seconds.
export function runAssembly(canvas, report) {
  const context = canvas.getContext("2d");
  if (!context) throw new Error("Missing assembly canvas context");
  // Initialize only the renderer actually used by the canvas.
  let drawSample = null;
  let drawStartup = null;
  let state = null,
    frame = 0,
    previous = null,
    seconds = 0,
    lastResetToken = 0;
  let lastPhase,
    lastValue,
    lastT = 0,
    renderedFrames = 0,
    rafCallbacks = 0,
    lastRenderAt = 0,
    lastReportAt = -Infinity;

  function isMoving(current) {
    return Boolean(
      current &&
        current.motion &&
        !current.paused &&
        !current.hidden &&
        current.clockArmed !== false &&
        (!current.startup || startupFrame(seconds) < startupEnd),
    );
  }

  function render(now) {
    frame = 0;
    rafCallbacks += 1;
    if (!state || state.hidden || !state.width || !state.height) return;
    const {
      width,
      height,
      scale,
      light,
      startup,
      motion,
      azimuth,
      failed,
      ready = false,
      clockArmed = true,
      resetToken = 0,
    } = state;
    const moving = isMoving(state);
    if (moving && !startup && previous !== null && now - previous < 32) {
      frame = requestAnimationFrame(render);
      return;
    }
    // If the session and shell are ready, complete the remaining visual
    // sequence promptly instead of waiting for the full promotional timeline.
    if (moving) seconds += assemblyStep(previous, now) * (startup && ready ? 3 : 1);
    const t = startup
      ? (!motion || failed ? startupEnd : startupFrame(seconds))
      : (failed ? 3.9 : !motion ? 11 : seconds);
    const continueMoving = moving && (!startup || t < startupEnd);
    if (continueMoving) frame = requestAnimationFrame(render);
    previous = continueMoving ? now : null;
    const w = Math.max(1, Math.round(width * scale));
    const h = Math.max(1, Math.round(height * scale));
    if (canvas.width !== w) canvas.width = w;
    if (canvas.height !== h) canvas.height = h;
    if (startup) {
      drawStartup ??= createHybridAssemblyRenderer(context);
      drawStartup(t, width, height, light, azimuth);
    } else {
      drawSample ??= createAssemblyRenderer(context);
      drawSample(t, width, height, light, azimuth + Math.max(0, t - 10) * 0.17, failed);
    }
    renderedFrames += 1;
    lastT = t;
    lastRenderAt = now;
    const phase = startup ? startupPhase(t) : assemblyPhase(t);
    const value = startup && motion ? startupProgress(t, false) : 0;
    const heartbeatDue = now - lastReportAt >= 200;
    if (renderedFrames === 1 || lastValue !== value || lastPhase !== phase || heartbeatDue) {
      lastValue = value;
      lastPhase = phase;
      lastReportAt = now;
      report({
        type: "frame",
        phase,
        value,
        renderedFrames,
        rafCallbacks,
        seconds,
        t,
        clockArmed: clockArmed !== false,
        moving: continueMoving,
        resetToken,
      });
    }
  }

  return {
    update(next) {
      const wasMoving = isMoving(state);
      const nextReset = next.resetToken ?? 0;
      if (nextReset !== lastResetToken) {
        lastResetToken = nextReset;
        seconds = 0;
        previous = null;
        lastPhase = undefined;
        lastValue = undefined;
        lastReportAt = -Infinity;
      }
      state = next;
      if (state.hidden || !state.width || !state.height) {
        if (frame) cancelAnimationFrame(frame);
        frame = 0;
        previous = null;
        return;
      }
      const nextMoving = isMoving(state);
      if (!wasMoving || !nextMoving) previous = null;
      if (!frame) frame = requestAnimationFrame(render);
    },
    getDiag() {
      return {
        renderedFrames,
        rafCallbacks,
        seconds,
        t: lastT,
        phase: lastPhase ?? null,
        value: lastValue ?? 0,
        moving: isMoving(state),
        clockArmed: state ? state.clockArmed !== false : false,
        paused: Boolean(state?.paused),
        motion: Boolean(state?.motion),
        hidden: Boolean(state?.hidden),
        width: state?.width ?? 0,
        height: state?.height ?? 0,
        lastRenderAt,
      };
    },
    dispose() {
      if (frame) cancelAnimationFrame(frame);
      frame = 0;
      previous = null;
    },
  };
}

// The worker must acknowledge support before the canvas is transferred. If
// loading is blocked (for example by CSP), the same canvas is still usable here.
function assemblySurface(canvas, report, unavailable, onBackendChange) {
  let worker = null,
    local = null,
    timer = null,
    transferred = false,
    state = null,
    disposed = false,
    backend = "initializing",
    fallbackReason = null,
    diagSeq = 0;
  const pendingDiag = new Map();

  function setBackend(nextBackend, reason = null) {
    backend = nextBackend;
    if (reason) fallbackReason = reason;
    onBackendChange?.(backend, fallbackReason);
  }

  function clearPendingDiag(value = null) {
    for (const entry of pendingDiag.values()) {
      clearTimeout(entry.timeout);
      entry.resolve(value);
    }
    pendingDiag.clear();
  }

  function stopWorker() {
    clearTimeout(timer);
    timer = null;
    worker?.terminate();
    worker = null;
    clearPendingDiag(null);
  }

  function fallback(reason = "worker-fallback") {
    if (disposed || local) return;
    stopWorker();
    if (!transferred && !TRANSFERRED_CANVASES.has(canvas)) {
      try {
        local = runAssembly(canvas, report);
        setBackend("main-thread", reason);
        if (state) local.update(state);
        return;
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error ?? "context-error");
        setBackend("unavailable", `${reason}; main-thread-failed: ${message}`);
        unavailable();
        return;
      }
    }
    setBackend("unavailable", `${reason}; canvas-already-transferred`);
    unavailable();
  }

  const canUseWorker =
    canvas.hasAttribute("data-startup-model") &&
    !TRANSFERRED_CANVASES.has(canvas) &&
    typeof canvas.transferControlToOffscreen === "function" &&
    typeof Worker !== "undefined" &&
    typeof OffscreenCanvas !== "undefined";

  if (canUseWorker) {
    try {
      worker = new Worker(`/brand/session-assembly.worker.mjs?player=${PLAYER_PROTOCOL_VERSION}`, {
        type: "module",
        name: "Fullmag assembly",
      });
      worker.onerror = (event) => {
        fallback(event?.message ? `worker-error: ${event.message}` : "worker-error");
      };
      worker.onmessageerror = () => fallback("worker-messageerror");
      worker.onmessage = ({ data }) => {
        if (disposed || !worker) return;
        if (data === "unsupported") return fallback("worker-unsupported");
        if (data === "ready") {
          clearTimeout(timer);
          timer = null;
          try {
            const surface = canvas.transferControlToOffscreen();
            TRANSFERRED_CANVASES.add(canvas);
            transferred = true;
            setBackend("worker-offscreen", null);
            worker.postMessage({ type: "init", surface, state }, [surface]);
          } catch (error) {
            const message = error instanceof Error ? error.message : String(error ?? "transfer-failed");
            fallback(`transfer-failed: ${message}`);
          }
          return;
        }
        if (data && typeof data === "object") {
          if (data.type === "error") {
            fallback(`worker-runtime-error: ${data.message ?? "unknown"}`);
            return;
          }
          if (data.type === "diag") {
            const entry = pendingDiag.get(data.id);
            if (entry) {
              clearTimeout(entry.timeout);
              pendingDiag.delete(data.id);
              entry.resolve(data.diag ?? null);
            }
            return;
          }
          report(data);
        }
      };
      // Allow enough headroom under HTTP/1.1 connection contention so a slow
      // dev load does not prematurely kill the dedicated OffscreenCanvas thread.
      timer = setTimeout(() => fallback("worker-handshake-timeout"), WORKER_HANDSHAKE_TIMEOUT_MS);
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error ?? "worker-construct-failed");
      fallback(`worker-construct-failed: ${message}`);
    }
  } else {
    fallback(
      !canvas.hasAttribute("data-startup-model")
        ? "non-startup-preview"
        : TRANSFERRED_CANVASES.has(canvas)
          ? "canvas-already-transferred"
          : "offscreen-unavailable",
    );
  }

  return {
    acceptInput() {
      // Never kill an initializing Worker on early interaction: input state
      // (azimuth/paused) is buffered in `state` and sent immediately on "ready".
    },
    update(next) {
      state = next;
      if (transferred && worker) worker.postMessage({ type: "state", state });
      else local?.update(next);
    },
    getBackend() {
      return backend;
    },
    getFallbackReason() {
      return fallbackReason;
    },
    requestDiag() {
      if (local) return Promise.resolve(local.getDiag());
      if (transferred && worker) {
        const id = ++diagSeq;
        return new Promise((resolve) => {
          const timeout = setTimeout(() => {
            pendingDiag.delete(id);
            resolve(null);
          }, 1500);
          pendingDiag.set(id, { resolve, timeout });
          try {
            worker.postMessage({ type: "diag", id });
          } catch {
            clearTimeout(timeout);
            pendingDiag.delete(id);
            resolve(null);
          }
        });
      }
      return Promise.resolve(null);
    },
    dispose() {
      disposed = true;
      stopWorker();
      local?.dispose();
    },
  };
}

// Bind once to the server-rendered elements. React must not replay a drag,
// replace the camera, or install a second set of handlers during hydration.
function bindAssemblyInput(canvas, { acceptInput, rotate, pause, playAnyway, dragging }) {
  const events = new AbortController();
  const options = { signal: events.signal };
  let pointer = null,
    x = 0;
  canvas.addEventListener(
    "pointerdown",
    (event) => {
      if (!event.isPrimary || event.button !== 0 || pointer !== null) return;
      acceptInput();
      canvas.setPointerCapture(event.pointerId);
      pointer = event.pointerId;
      x = event.clientX;
      canvas.setAttribute("data-dragging", "");
      dragging(true);
    },
    options,
  );
  canvas.addEventListener(
    "pointermove",
    (event) => {
      if (event.pointerId !== pointer) return;
      rotate((event.clientX - x) * 0.012);
      x = event.clientX;
    },
    options,
  );
  const release = (event) => {
    if (event.pointerId !== pointer) return;
    pointer = null;
    canvas.removeAttribute("data-dragging");
    dragging(false);
  };
  for (const name of ["pointerup", "pointercancel", "lostpointercapture"]) {
    canvas.addEventListener(name, release, options);
  }
  const controls = canvas.parentElement?.querySelector(".fm-assembly__controls");
  controls?.addEventListener(
    "click",
    (event) => {
      acceptInput();
      const button = event.target.closest("button");
      switch (button?.dataset.assemblyAction) {
        case "left":
          rotate(-0.33);
          break;
        case "right":
          rotate(0.33);
          break;
        case "pause":
          pause();
          break;
        case "play-anyway":
          playAnyway();
          break;
      }
    },
    options,
  );
  return () => events.abort();
}

function persistMotionOverride(appearanceKey, motionMode) {
  if (!appearanceKey || typeof localStorage === "undefined") return;
  try {
    const existing = JSON.parse(localStorage.getItem(appearanceKey) || "null");
    const base = existing && typeof existing === "object" ? existing : {};
    localStorage.setItem(
      appearanceKey,
      JSON.stringify({
        ...base,
        motion: motionMode !== "off",
        motionMode,
      }),
    );
  } catch {
    /* Storage is optional. */
  }
}

export function assemblyPlayer(
  canvas,
  initialMotion = true,
  initialMotionMode = undefined,
  appearanceKey = DEFAULT_APPEARANCE_KEY,
) {
  if (canvas.assemblyPlayer) return canvas.assemblyPlayer;
  if (typeof ResizeObserver === "undefined" || typeof matchMedia !== "function") return null;
  const root = document.documentElement;
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const forced = matchMedia("(forced-colors: active)");
  const startup = canvas.hasAttribute("data-startup-model");
  const stage = canvas.parentElement;
  const phase = stage?.querySelector("[data-assembly-phase]") ?? null;
  const pauseButton = stage?.querySelector('[data-assembly-action="pause"]') ?? null;
  const dialog = startup ? canvas.closest("dialog") : null;
  const bar = dialog?.querySelector("progress") ?? null;

  let motionMode = resolveMotionMode(initialMotionMode, initialMotion);
  let motion = motionMode !== "off";
  let preConnectPlayAnyway = false;
  let failed = false,
    ready = false,
    paused = false,
    dragging = false;
  let disposed = false,
    unavailable = false,
    connected = false;
  let azimuth = 0,
    width = 0,
    height = 0;
  let target = 0,
    displayed = 0,
    frame = 0;
  let clockArmed = !startup;
  let armingPending = false;
  let firstFramePresentedAt = null;
  let resetToken = 0;
  let lastWorkerFrames = 0,
    lastWorkerSeconds = 0,
    lastWorkerT = 0,
    workerReports = 0;
  let onAssemblyChange, onMotionOverride, lastComplete;
  let label = startup ? "Reference frame" : "Wireframe";
  let disposeTimer = null;

  let firstFrameResolve = null;
  let firstFrameResolved = false;
  const firstFramePromise = new Promise((resolve) => {
    firstFrameResolve = resolve;
  });

  function resolveFirstFrame() {
    if (firstFrameResolved) return;
    firstFrameResolved = true;
    firstFrameResolve?.();
  }

  const isReducedByOs = () =>
    motionMode === "system" && motion && reduced.matches && !failed && !unavailable && !forced.matches;

  const canAnimate = () => {
    const allowed =
      motionMode === "always"
        ? true
        : motionMode === "off"
          ? false
          : motion && !reduced.matches;
    return allowed && !failed && !forced.matches && !unavailable;
  };

  function getDiagSnapshot() {
    const animated = canAnimate();
    const hidden = document.hidden || forced.matches;
    const autoplayReason = computeAutoplayStopReason({
      disposed,
      unavailable,
      failed,
      forcedMatches: forced.matches,
      motion,
      motionMode,
      reducedMatches: reduced.matches,
      paused,
      hidden,
      startup,
      clockArmed,
    });
    const stopReason = autoplayReason === "running" && startup && lastWorkerT >= startupEnd
      ? "logo-ready"
      : autoplayReason;
    return {
      protocolVersion: PLAYER_PROTOCOL_VERSION,
      backend: surface.getBackend(),
      fallbackReason: surface.getFallbackReason(),
      autoplayStopReason: stopReason,
      motion,
      motionMode,
      reducedMatches: reduced.matches,
      forcedMatches: forced.matches,
      paused,
      animated,
      moving: stopReason === "running",
      failed,
      unavailable,
      hidden,
      assembled: Boolean(lastComplete),
      connected,
      dragging,
      clockArmed,
      firstFramePresentedAt,
      seconds: lastWorkerSeconds,
      t: lastWorkerT,
      phase: label,
      displayed,
      target,
      renderedFrames: lastWorkerFrames,
      workerReports,
      width,
      height,
      azimuth,
      canvasDrawn: canvas.hasAttribute("data-drawn"),
      dialogConnected: Boolean(canvas.closest("dialog")?.isConnected),
    };
  }

  function publish() {
    if (!startup || !connected) return;
    const complete = !dragging && (!canAnimate() || (!paused && displayed === 90));
    if (lastComplete === complete) return;
    lastComplete = complete;
    onAssemblyChange?.(complete);
  }

  // A busy main thread can receive multiple worker messages in the same task.
  // Show intermediate values instead of snapping, while catching up smoothly
  // (<= 2 percentage points per frame) so the meter stays aligned with the model.
  function advance() {
    frame = 0;
    if (document.hidden || paused || !canAnimate() || disposed) return;
    const gap = target - displayed;
    const step = gap >= 6 ? 2 : 1;
    displayed = Math.min(target, displayed + step);
    paintStartupProgress(bar, displayed);
    if (displayed < target) frame = requestAnimationFrame(advance);
    publish();
  }

  function updateLabel() {
    if (!phase) return;
    const value = failed
      ? "Paused"
      : motionMode === "off" || !motion
        ? "Motion off"
        : isReducedByOs()
          ? "Reduced motion (OS)"
          : label;
    if (phase.dataset.assemblyPhase !== value) phase.dataset.assemblyPhase = value;
  }

  function armClockAfterPresentation() {
    if (disposed || clockArmed || armingPending) return;
    if (document.hidden) return;
    armingPending = true;
    requestAnimationFrame(() => {
      if (disposed || document.hidden) {
        armingPending = false;
        return;
      }
      requestAnimationFrame(() => {
        armingPending = false;
        if (disposed || document.hidden || clockArmed) return;
        clockArmed = true;
        firstFramePresentedAt = typeof performance !== "undefined" ? performance.now() : Date.now();
        resolveFirstFrame();
        updateScene();
      });
    });
  }

  const surface = assemblySurface(
    canvas,
    (message) => {
      if (disposed || unavailable) return;
      if (typeof message.resetToken === "number" && message.resetToken !== resetToken) return;
      workerReports += 1;
      if (typeof message.renderedFrames === "number") lastWorkerFrames = message.renderedFrames;
      if (typeof message.seconds === "number") lastWorkerSeconds = message.seconds;
      if (typeof message.t === "number") {
        lastWorkerT = message.t;
        if (dialog) {
          const act = message.t >= startupEnd ? "logo" : message.t >= startupMorph ? "morph" : "build";
          if (dialog.dataset.startupAct !== act) dialog.dataset.startupAct = act;
        }
      }
      if (!canvas.hasAttribute("data-drawn")) canvas.setAttribute("data-drawn", "");
      if (startup && !clockArmed) {
        if (canAnimate()) armClockAfterPresentation();
        else {
          firstFramePresentedAt = typeof performance !== "undefined" ? performance.now() : Date.now();
          resolveFirstFrame();
        }
      }
      if (message.phase && label !== message.phase) {
        label = message.phase;
        updateLabel();
      }
      if (!startup || !canAnimate() || !clockArmed) return;
      if (typeof message.value === "number") {
        target = Math.max(target, message.value);
      }
      if (target > displayed && !frame) frame = requestAnimationFrame(advance);
    },
    () => {
      unavailable = true;
      if (dialog) dialog.dataset.startupAct = "logo";
      canvas.removeAttribute("data-drawn");
      canvas.removeAttribute("data-interactive");
      resolveFirstFrame();
      publish();
    },
  );

  function updateScene() {
    surface.update({
      startup,
      width,
      height,
      scale: Math.min(devicePixelRatio || 1, 2),
      light: root.dataset.theme === "light",
      motion: canAnimate(),
      failed,
      ready,
      paused,
      azimuth,
      hidden: document.hidden || forced.matches,
      clockArmed,
      resetToken,
    });
  }

  function playAnyway({ persist = true } = {}) {
    if (disposed) return;
    if (!connected) preConnectPlayAnyway = true;
    motionMode = "always";
    motion = true;
    paused = false;
    resetToken += 1;
    lastWorkerT = 0;
    lastWorkerSeconds = 0;
    if (dialog) dialog.dataset.startupAct = "build";
    target = 0;
    displayed = 0;
    lastComplete = undefined;
    label = startup ? "Reference frame" : "Wireframe";
    if (startup) {
      clockArmed = true;
      if (firstFramePresentedAt === null) {
        firstFramePresentedAt = typeof performance !== "undefined" ? performance.now() : Date.now();
      }
      resolveFirstFrame();
      paintStartupProgress(bar, 0);
    }
    if (persist) persistMotionOverride(appearanceKey, "always");
    onMotionOverride?.("always");
    refresh();
  }

  function refresh() {
    if (disposed) return;
    if (!canvas.isConnected) return dispose();
    const animated = canAnimate();
    if (!animated) paused = false;
    canvas.toggleAttribute("data-interactive", !unavailable);
    canvas.toggleAttribute("data-animated", animated);
    canvas.toggleAttribute("data-paused", paused);
    canvas.toggleAttribute("data-reduced-motion", isReducedByOs());
    dialog?.toggleAttribute("data-motion-active", animated);
    pauseButton?.setAttribute("aria-label", paused ? "Play animation" : "Pause animation");
    updateLabel();
    if (startup && !clockArmed && canvas.hasAttribute("data-drawn")) {
      if (animated) armClockAfterPresentation();
      else resolveFirstFrame();
    }
    if (startup && bar && displayed > 0 && bar.value < displayed) {
      paintStartupProgress(bar, displayed);
    }
    updateScene();
    if (target > displayed && !frame && !paused && animated && clockArmed) {
      frame = requestAnimationFrame(advance);
    }
    publish();
  }

  const unbind = bindAssemblyInput(canvas, {
    acceptInput: surface.acceptInput,
    rotate(delta) {
      azimuth += delta;
      updateScene();
    },
    pause() {
      paused = !paused;
      refresh();
    },
    playAnyway() {
      playAnyway({ persist: true });
    },
    dragging(active) {
      dragging = active;
      publish();
    },
  });
  const size = new ResizeObserver(([entry]) => {
    width = entry.contentRect.width;
    height = entry.contentRect.height;
    refresh();
  });
  const theme = new MutationObserver(refresh);
  const removed = new MutationObserver(() => {
    if (!canvas.isConnected) dispose();
  });

  function dispose() {
    if (disposed) return;
    disposed = true;
    clearTimeout(disposeTimer);
    disposeTimer = null;
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    resolveFirstFrame();
    surface.dispose();
    unbind();
    size.disconnect();
    theme.disconnect();
    removed.disconnect();
    reduced.removeEventListener("change", refresh);
    forced.removeEventListener("change", refresh);
    document.removeEventListener("visibilitychange", refresh);
    if (startup && typeof window !== "undefined") {
      if (window.__FULLMAG_ASSEMBLY_DIAG__?.player === canvas.assemblyPlayer) {
        const finalState = getDiagSnapshot();
        window.__FULLMAG_ASSEMBLY_DIAG__ = {
          player: null,
          getState: () => finalState,
          requestWorkerDiag: () => Promise.resolve(null),
          playAnyway: () => undefined,
        };
      }
    }
    delete canvas.assemblyPlayer;
  }

  const player = {
    connect(options) {
      clearTimeout(disposeTimer);
      disposeTimer = null;
      connected = true;
      const incomingMode = resolveMotionMode(options.motionMode, options.motion);
      if (preConnectPlayAnyway && incomingMode !== "off") {
        preConnectPlayAnyway = false;
        motionMode = "always";
        motion = true;
        options.onMotionOverride?.("always");
      } else {
        preConnectPlayAnyway = false;
        motionMode = incomingMode;
        motion = motionMode !== "off";
      }
      failed = options.failed;
      ready = options.ready === true;
      onAssemblyChange = options.onAssemblyChange;
      onMotionOverride = options.onMotionOverride;
      lastComplete = undefined;
      refresh();
      // React may disconnect and reconnect effects on the same DOM node in
      // development (Fast Refresh / remounts). Defer disposal while the canvas
      // remains connected so a transferred OffscreenCanvas stays alive.
      return () => {
        connected = false;
        onAssemblyChange = undefined;
        onMotionOverride = undefined;
        if (!canvas.isConnected) {
          dispose();
        } else {
          disposeTimer = setTimeout(() => {
            if (!connected) dispose();
          }, 50);
        }
      };
    },
    getDisplayed() {
      return displayed;
    },
    getMotionMode() {
      return motionMode;
    },
    getState: getDiagSnapshot,
    requestWorkerDiag: surface.requestDiag,
    playAnyway,
    whenFirstFramePresented(timeoutMs = 350) {
      if (firstFrameResolved) return Promise.resolve();
      return new Promise((resolve) => {
        let settled = false;
        const finish = () => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          resolve();
        };
        const timer = setTimeout(finish, timeoutMs);
        void firstFramePromise.then(finish);
      });
    },
  };

  canvas.assemblyPlayer = player;

  if (startup && typeof window !== "undefined") {
    window.__FULLMAG_ASSEMBLY_DIAG__ = {
      player,
      getState: getDiagSnapshot,
      requestWorkerDiag: surface.requestDiag,
      playAnyway: () => playAnyway({ persist: true }),
    };
    window.__FULLMAG_SPLASH__ = {
      protocolVersion: PLAYER_PROTOCOL_VERSION,
      whenFirstFramePresented: (timeoutMs) => player.whenFirstFramePresented(timeoutMs),
      getState: getDiagSnapshot,
      playAnyway: () => playAnyway({ persist: true }),
    };
    window.dispatchEvent(new CustomEvent("fullmag:splash-ready"));
  }

  if (startup && document.body) {
    removed.observe(document.body, { childList: true, subtree: true });
  }
  size.observe(canvas);
  theme.observe(root, { attributes: true, attributeFilter: ["data-theme"] });
  reduced.addEventListener("change", refresh);
  forced.addEventListener("change", refresh);
  document.addEventListener("visibilitychange", refresh);
  refresh();
  return player;
}

export function startBeforeHydration(appearanceKey = DEFAULT_APPEARANCE_KEY) {
  // Wait for the controls and meter when the HTML arrives in multiple chunks.
  const selector = "dialog.fm-assembly:has(progress) canvas[data-startup-model]";
  function mount(canvas) {
    if (canvas.assemblyPlayer) return;
    let motion = true;
    let motionMode = "system";
    try {
      const saved = JSON.parse(localStorage.getItem(appearanceKey) || "null");
      motion = saved?.motion !== false;
      motionMode = resolveMotionMode(saved?.motionMode, motion);
    } catch {
      /* Storage is optional. */
    }
    assemblyPlayer(canvas, motion, motionMode, appearanceKey);
  }
  const canvas = document.querySelector(selector);
  if (canvas) {
    mount(canvas);
    return;
  }
  const observer = new MutationObserver(() => {
    const current = document.querySelector(selector);
    if (current) {
      observer.disconnect();
      clearTimeout(stopTimer);
      mount(current);
    }
  });
  observer.observe(document.documentElement, { subtree: true, childList: true });
  const stopTimer = setTimeout(() => observer.disconnect(), 10_000);
  window.addEventListener(
    "load",
    () => {
      const current = document.querySelector(selector);
      observer.disconnect();
      clearTimeout(stopTimer);
      if (current) mount(current);
    },
    { once: true },
  );
}

/** Keep the same cover through lazy module loading, the final tenth and the fade.
 * The caller disconnects this observer whenever readiness or the target changes.
 */
export function presentAssembly(dialog, motion, onPresented, motionMode = "system") {
  const shell = dialog?.parentElement;
  if (!shell || typeof MutationObserver === "undefined" || typeof requestAnimationFrame === "undefined") {
    onPresented();
    return;
  }
  const bar = dialog.querySelector("progress");
  const canvas = dialog.querySelector("canvas[data-startup-model]");
  const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)");
  const forced = window.matchMedia?.("(forced-colors: active)");
  const pending = () => shell.querySelector("[data-fm-slot-loading]");
  const resolvedMode = resolveMotionMode(motionMode, motion);
  let frame = 0,
    previous = null,
    elapsed = 0,
    fadeFallbackTimer = null;
  let cancelled = false,
    fade = null;

  function setPresentationState(value) {
    if (dialog.dataset.presentationState !== value) {
      dialog.dataset.presentationState = value;
    }
  }

  function canAnimatePresentation() {
    const activeMode = canvas?.assemblyPlayer?.getMotionMode?.() ?? resolvedMode;
    const allowed =
      activeMode === "always" ? true : activeMode === "off" ? false : motion && !reduced?.matches;
    return Boolean(allowed && !forced?.matches);
  }

  function reset() {
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    clearTimeout(fadeFallbackTimer);
    fadeFallbackTimer = null;
    previous = null;
    elapsed = 0;
    fade?.cancel();
    fade = null;
    dialog.removeAttribute("data-complete");
    setPresentationState("waiting-slots");
    // A real readiness change invalidates the last tenth. A gesture only
    // suspends presentation, so leave the current value in place for resume.
    const holding = dialog.querySelector("canvas[data-paused], canvas[data-dragging]");
    if (bar?.value > 90 && (pending() || !holding)) paintStartupProgress(bar, 90);
  }

  function finishPresentation() {
    if (cancelled || document.hidden || pending()) return;
    clearTimeout(fadeFallbackTimer);
    fadeFallbackTimer = null;
    setPresentationState("presented");
    onPresented();
  }

  function reveal(now) {
    frame = 0;
    if (cancelled || document.hidden || pending()) return;
    const shouldAnimate = canAnimatePresentation();
    const playerDisplayed = canvas?.assemblyPlayer?.getDisplayed?.() ?? 0;
    if (shouldAnimate && bar && bar.value < 90 && playerDisplayed >= 90) {
      paintStartupProgress(bar, 90);
    }
    if (!shouldAnimate || !dialog.animate || !bar || bar.value < 90) {
      paintStartupProgress(bar, 100);
      finishPresentation();
      return;
    }
    setPresentationState("advancing");
    // Allow up to 100ms per step during the final completion tenth so low-FPS
    // or software-rendered browsers still complete the 90->100% ramp smoothly in ~1.1s.
    elapsed += previous === null ? 0 : Math.max(0, Math.min(100, now - previous)) / 1000;
    previous = now;
    // Resuming after a late drag or pause must never rewind a visible percentage.
    const percent = Math.max(bar.value, completionProgress(elapsed));
    paintStartupProgress(bar, percent);
    if (percent < 100) {
      frame = requestAnimationFrame(reveal);
      return;
    }

    setPresentationState("fading");
    dialog.setAttribute("data-complete", "");
    const effect = dialog.animate([{ opacity: 1 }, { opacity: 0 }], {
      delay: 180,
      duration: 760,
      easing: "cubic-bezier(.4,0,.2,1)",
      fill: "forwards",
    });
    fade = effect;
    fadeFallbackTimer = setTimeout(() => {
      if (fade === effect) finishPresentation();
    }, 1500);
    void effect.finished.then(
      () => {
        if (fade === effect) finishPresentation();
      },
      () => {}, // The target or a pending slot changed during the transition.
    );
  }

  function check() {
    if (pending()) {
      reset();
    } else if (!document.hidden && !frame && !fade) {
      // Give the committed menu and workspace a paint before advancing the meter.
      frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(reveal);
      });
    }
  }

  function visibility() {
    previous = null;
    if (document.hidden) {
      if (frame) cancelAnimationFrame(frame);
      frame = 0;
      clearTimeout(fadeFallbackTimer);
      fadeFallbackTimer = null;
      fade?.pause();
    } else if (!pending() && fade) {
      if (fade.playState === "finished") finishPresentation();
      else {
        fade.play();
        fadeFallbackTimer = setTimeout(() => {
          finishPresentation();
        }, 1500);
      }
    } else {
      check();
    }
  }
  const observer = new MutationObserver(check);
  observer.observe(shell, { childList: true, subtree: true });
  document.addEventListener("visibilitychange", visibility);
  check();
  return () => {
    cancelled = true;
    observer.disconnect();
    document.removeEventListener("visibilitychange", visibility);
    reset();
  };
}
