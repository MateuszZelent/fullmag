// This file must be usable as a standalone browser module before React downloads.
// The interactive player imports the same geometry, projection and shading code.
// Orthographic projection of an illustrative three-layer sample. Time controls
// the illustration alone. Connection milestones are driven by the session API.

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

const startupIntro = 1.15;
const startupEnd = 10;

/** Start on the wireframe and settle into the normal orbit speed after assembly. */
export function startupFrame(seconds) {
  const end = startupEnd;
  const intro = startupIntro;
  const speed = 1.45;
  return (
    Math.min(end, intro + Math.max(0, seconds) * speed) + Math.max(0, seconds - (end - intro) / speed)
  );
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
  if (!bar || bar.value === value) return;
  bar.value = value;
  bar.parentElement.dataset.percent = String(value);
}

// Use only time between presented frames. A delayed JS task, a background tab or
// a slow first paint must not consume the next part of the assembly.
export function assemblyStep(previous, now) {
  return previous === null ? 0 : Math.max(0, Math.min(40, now - previous)) / 1000;
}

export function completionProgress(seconds) {
  return Math.floor(90 + 10 * ease(seconds, 0, 1.1));
}

// The same clock drives both the worker and the main-thread fallback. It starts
// with the first rendered frame, independently of scripts, session and UI state.
export function runAssembly(canvas, report) {
  const context = canvas.getContext("2d");
  if (!context) throw new Error("Missing assembly canvas context");
  const draw = createAssemblyRenderer(context);
  let state, frame = 0, previous = null, seconds = 0;
  let lastPhase, lastValue;

  function render(now) {
    frame = 0;
    const { width, height, scale, light, startup, motion, paused, azimuth, failed } = state;
    const moving = motion && !paused;
    if (moving) frame = requestAnimationFrame(render);
    if (moving && previous !== null && (!startup || startupFrame(seconds) >= startupEnd)
      && now - previous < 32) return;
    if (moving) seconds += assemblyStep(previous, now);
    previous = moving ? now : null;
    const t = failed ? 3.9 : !motion ? 11 : startup ? startupFrame(seconds) : seconds;
    const w = Math.round(width * scale);
    const h = Math.round(height * scale);
    if (canvas.width !== w) canvas.width = w;
    if (canvas.height !== h) canvas.height = h;
    draw(t, width, height, light, azimuth + Math.max(0, t - startupEnd) * 0.17, failed);
    const phase = assemblyPhase(t);
    const value = startup && motion ? startupProgress(t, false) : 0;
    if (lastValue !== value || lastPhase !== phase) {
      lastValue = value;
      lastPhase = phase;
      report({ phase, value });
    }
  }

  return {
    update(next) {
      const wasMoving = state?.motion && !state.paused && !state.hidden;
      state = next;
      if (state.hidden || !state.width || !state.height) {
        if (frame) cancelAnimationFrame(frame);
        frame = 0;
        previous = null;
        return;
      }
      if (!wasMoving || !state.motion || state.paused) previous = null;
      if (!frame) frame = requestAnimationFrame(render);
    },
    dispose() {
      if (frame) cancelAnimationFrame(frame);
      frame = 0;
    },
  };
}

// The worker must acknowledge support before the canvas is transferred. If
// loading is blocked (for example by CSP), the same canvas is still usable here.
function assemblySurface(canvas, report, unavailable) {
  let worker, local, timer, transferred = false, state, disposed = false;

  function stopWorker() {
    clearTimeout(timer);
    worker?.terminate();
    worker = null;
  }

  function fallback() {
    if (disposed || local) return;
    stopWorker();
    if (!transferred) {
      try {
        local = runAssembly(canvas, report);
        if (state) local.update(state);
        return;
      } catch {
        // The SVG guide remains available without a drawing context.
      }
    }
    unavailable();
  }

  if (canvas.hasAttribute("data-startup-model") && canvas.transferControlToOffscreen
    && typeof Worker !== "undefined" && typeof OffscreenCanvas !== "undefined") {
    try {
      worker = new Worker("/brand/session-assembly.worker.mjs?player=3", {
        type: "module", name: "Fullmag assembly",
      });
      worker.onerror = fallback;
      worker.onmessageerror = fallback;
      worker.onmessage = ({ data }) => {
        if (disposed || !worker) return;
        if (data === "unsupported") return fallback();
        if (data !== "ready") {
          report(data);
          return;
        }
        clearTimeout(timer);
        try {
          const surface = canvas.transferControlToOffscreen();
          transferred = true;
          worker.postMessage({ surface, state }, [surface]);
        } catch {
          fallback();
        }
      };
      // Never leave the guide waiting on a slow secondary request.
      timer = setTimeout(fallback, 450);
    } catch {
      fallback();
    }
  } else {
    fallback();
  }
  return {
    acceptInput() {
      // A gesture before the worker handshake needs a picture on the next frame.
      if (worker && !transferred) fallback();
    },
    update(next) {
      state = next;
      if (transferred) worker?.postMessage({ state });
      else local?.update(next);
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
function bindAssemblyInput(canvas, { acceptInput, rotate, pause, dragging }) {
  const events = new AbortController();
  const options = { signal: events.signal };
  let pointer = null, x = 0;
  canvas.addEventListener("pointerdown", (event) => {
    if (!event.isPrimary || event.button !== 0 || pointer !== null) return;
    acceptInput();
    canvas.setPointerCapture(event.pointerId);
    pointer = event.pointerId;
    x = event.clientX;
    canvas.setAttribute("data-dragging", "");
    dragging(true);
  }, options);
  canvas.addEventListener("pointermove", (event) => {
    if (event.pointerId !== pointer) return;
    rotate((event.clientX - x) * 0.012);
    x = event.clientX;
  }, options);
  const release = (event) => {
    if (event.pointerId !== pointer) return;
    pointer = null;
    canvas.removeAttribute("data-dragging");
    dragging(false);
  };
  for (const name of ["pointerup", "pointercancel", "lostpointercapture"]) {
    canvas.addEventListener(name, release, options);
  }
  const controls = canvas.parentElement.querySelector(".fm-assembly__controls");
  controls?.addEventListener("click", (event) => {
    acceptInput();
    const button = event.target.closest("button");
    switch (button?.dataset.assemblyAction) {
      case "left": rotate(-0.33); break;
      case "right": rotate(0.33); break;
      case "pause": pause(); break;
    }
  }, options);
  return () => events.abort();
}

export function assemblyPlayer(canvas, initialMotion = true) {
  if (canvas.assemblyPlayer) return canvas.assemblyPlayer;
  if (typeof ResizeObserver === "undefined" || typeof matchMedia !== "function") return null;
  const root = document.documentElement;
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const forced = matchMedia("(forced-colors: active)");
  const startup = canvas.hasAttribute("data-startup-model");
  const stage = canvas.parentElement;
  const phase = stage.querySelector("[data-assembly-phase]");
  const pauseButton = stage.querySelector('[data-assembly-action="pause"]');
  const bar = startup ? canvas.closest("dialog")?.querySelector("progress") : null;
  let motion = initialMotion, failed = false, paused = false, dragging = false;
  let disposed = false, unavailable = false, connected = false;
  let azimuth = 0, width = 0, height = 0;
  let target = 0, displayed = 0, frame = 0;
  let onAssemblyChange, lastComplete;
  let label = "Wireframe";
  const canAnimate = () => motion && !failed && !reduced.matches && !forced.matches && !unavailable;

  function publish() {
    if (!startup || !connected) return;
    const complete = !dragging && (!canAnimate() || (!paused && displayed === 90));
    if (lastComplete === complete) return;
    lastComplete = complete;
    onAssemblyChange?.(complete);
  }

  // A busy main thread can receive multiple worker messages in the same task.
  // Show the intermediate values instead of snapping to the latest report.
  function advance() {
    frame = 0;
    if (document.hidden || paused || !canAnimate() || disposed) return;
    displayed = Math.min(target, displayed + 1);
    paintStartupProgress(bar, displayed);
    if (displayed < target) frame = requestAnimationFrame(advance);
    publish();
  }

  function updateLabel() {
    if (!phase) return;
    const value = failed ? "Paused" : !motion ? "Motion off"
      : reduced.matches ? "Reduced motion" : label;
    if (phase.dataset.assemblyPhase !== value) phase.dataset.assemblyPhase = value;
  }

  const surface = assemblySurface(canvas, (message) => {
    if (disposed || unavailable) return;
    if (!canvas.hasAttribute("data-drawn")) canvas.setAttribute("data-drawn", "");
    if (label !== message.phase) {
      label = message.phase;
      updateLabel();
    }
    if (!startup || !canAnimate()) return;
    target = Math.max(target, message.value);
    if (target > displayed && !frame) frame = requestAnimationFrame(advance);
  }, () => {
    unavailable = true;
    canvas.removeAttribute("data-drawn");
    canvas.removeAttribute("data-interactive");
    publish();
  });

  function updateScene() {
    surface.update({
      startup, width, height, scale: Math.min(devicePixelRatio || 1, 2),
      light: root.dataset.theme === "light", motion: canAnimate(), failed, paused,
      azimuth, hidden: document.hidden || forced.matches,
    });
  }

  function refresh() {
    if (disposed) return;
    if (!canvas.isConnected) return dispose();
    const animated = canAnimate();
    if (!animated) paused = false;
    canvas.toggleAttribute("data-interactive", !unavailable);
    canvas.toggleAttribute("data-animated", animated);
    canvas.toggleAttribute("data-paused", paused);
    pauseButton?.setAttribute("aria-label", paused ? "Play animation" : "Pause animation");
    updateLabel();
    updateScene();
    if (target > displayed && !frame && !paused && animated) frame = requestAnimationFrame(advance);
    publish();
  }

  const unbind = bindAssemblyInput(canvas, {
    acceptInput: surface.acceptInput,
    rotate(delta) { azimuth += delta; updateScene(); },
    pause() { paused = !paused; refresh(); },
    dragging(active) { dragging = active; publish(); },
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
    if (frame) cancelAnimationFrame(frame);
    surface.dispose();
    unbind();
    size.disconnect();
    theme.disconnect();
    removed.disconnect();
    reduced.removeEventListener("change", refresh);
    forced.removeEventListener("change", refresh);
    document.removeEventListener("visibilitychange", refresh);
    delete canvas.assemblyPlayer;
  }

  canvas.assemblyPlayer = {
    connect(options) {
      connected = true;
      removed.disconnect();
      motion = options.motion;
      failed = options.failed;
      onAssemblyChange = options.onAssemblyChange;
      lastComplete = undefined;
      refresh();
      // React may disconnect and reconnect effects on the same DOM node in
      // development. A transferred canvas cannot be transferred a second time.
      return () => {
        connected = false;
        onAssemblyChange = undefined;
        queueMicrotask(() => { if (!connected) dispose(); });
      };
    },
  };
  if (startup) removed.observe(document.body, { childList: true, subtree: true });
  size.observe(canvas);
  theme.observe(root, { attributes: true, attributeFilter: ["data-theme"] });
  reduced.addEventListener("change", refresh);
  forced.addEventListener("change", refresh);
  document.addEventListener("visibilitychange", refresh);
  refresh();
  return canvas.assemblyPlayer;
}

export function startBeforeHydration(appearanceKey) {
  // Wait for the controls and meter when the HTML arrives in multiple chunks.
  const selector = "dialog.fm-assembly:has(progress) canvas[data-startup-model]";
  function mount(canvas) {
    if (canvas.assemblyPlayer) return;
    let motion = true;
    try {
      motion = JSON.parse(localStorage.getItem(appearanceKey) || "null")?.motion !== false;
    } catch {
      /* Storage is optional. */
    }
    assemblyPlayer(canvas, motion);
  }
  const canvas = document.querySelector(selector);
  if (canvas) mount(canvas);
  else if (document.readyState === "loading") {
    const observer = new MutationObserver(() => {
      const current = document.querySelector(selector);
      if (current) {
        observer.disconnect();
        mount(current);
      }
    });
    observer.observe(document.documentElement, { subtree: true, childList: true });
    document.addEventListener("DOMContentLoaded", () => observer.disconnect(), { once: true });
  }
}

/** Keep the same cover through lazy module loading, the final tenth and the fade.
 * The caller disconnects this observer whenever readiness or the target changes.
 */
export function presentAssembly(dialog, motion, onPresented) {
  const shell = dialog?.parentElement;
  if (!shell || typeof MutationObserver === "undefined" || typeof requestAnimationFrame === "undefined") {
    onPresented();
    return;
  }
  const bar = dialog.querySelector("progress");
  const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce), (forced-colors: active)");
  const pending = () => shell.querySelector("[data-fm-slot-loading]");
  let frame = 0, previous = null, elapsed = 0;
  let cancelled = false, fade = null;

  function reset() {
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    previous = null;
    elapsed = 0;
    fade?.cancel();
    fade = null;
    dialog.removeAttribute("data-complete");
    // A real readiness change invalidates the last tenth. A gesture only
    // suspends presentation, so leave the current value in place for resume.
    const holding = dialog.querySelector("canvas[data-paused], canvas[data-dragging]");
    if (bar?.value > 90 && (pending() || !holding)) paintStartupProgress(bar, 90);
  }

  function reveal(now) {
    frame = 0;
    if (cancelled || document.hidden || pending()) return;
    if (!motion || !dialog.animate || !reduced || reduced.matches || !bar || bar.value < 90) {
      paintStartupProgress(bar, 100);
      onPresented();
      return;
    }
    elapsed += assemblyStep(previous, now);
    previous = now;
    // Resuming after a late drag or pause must never rewind a visible percentage.
    const percent = Math.max(bar.value, completionProgress(elapsed));
    paintStartupProgress(bar, percent);
    if (percent < 100) {
      frame = requestAnimationFrame(reveal);
      return;
    }

    dialog.setAttribute("data-complete", "");
    const effect = dialog.animate([{ opacity: 1 }, { opacity: 0 }], {
      delay: 180,
      duration: 760,
      easing: "cubic-bezier(.4,0,.2,1)",
      fill: "forwards",
    });
    fade = effect;
    void effect.finished.then(
      () => {
        if (!cancelled && fade === effect && !document.hidden && !pending()) onPresented();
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
      fade?.pause();
    } else if (!pending() && fade) {
      if (fade.playState === "finished") onPresented();
      else fade.play();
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
