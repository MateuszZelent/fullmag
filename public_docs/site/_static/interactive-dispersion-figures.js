/**
 * Self-contained interactive 2D & 3D micromagnetic spin-wave figures for FullMag public docs.
 * Zero external CDN dependencies; automatically tracks Sphinx Catppuccin Latte/Mocha theme.
 *
 * Mounts onto elements with `[data-fm-interactive]`:
 *   - `waveguide-dynamics`: Real py_sw_de.h5 2D spin-wave animation, static B_int(y), and sinc antenna.
 *   - `skf-2d`: Zoomable/pannable GPU S(k_x, f) intensity map with live Kalinikos-Slavin 1D/2D overlays.
 *   - `dispersion-3d`: 360-deg rotatable 3D dispersion surface f(k_z, k_y) + 3D axes/HUD + real 1D ridge.
 */
(() => {
  "use strict";

  const MU0 = 4e-7 * Math.PI;
  const GAMMA_GHZ_T = 28.0249514242;
  const UNICODE_MINUS = "\u2212";

  const dataCache = new Map();

  function isDarkTheme() {
    const attr = document.documentElement.dataset.theme;
    if (attr === "dark") return true;
    if (attr === "light") return false;
    return window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches;
  }

  function themePalette() {
    const dark = isDarkTheme();
    return dark
      ? {
          dark: true,
          bg: "#11111b",
          cardBg: "rgba(24, 24, 37, 0.90)",
          border: "#45475a",
          grid: "rgba(205, 214, 244, 0.14)",
          text: "#cdd6f4",
          textSec: "#bac2de",
          muted: "#a6adc8",
          mauve: "#cba6f7",
          teal: "#94e2d5",
          sky: "#89dceb",
          peach: "#fab387",
          red: "#f38ba8",
          blue: "#89b4fa",
          green: "#a6e3a1",
          halo: "rgba(17, 17, 27, 0.86)",
          font: "system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif",
          mono: "ui-monospace, 'SFMono-Regular', Menlo, Consolas, monospace",
          serif: "Georgia, 'Times New Roman', serif",
        }
      : {
          dark: false,
          bg: "#f4f6fb",
          cardBg: "rgba(255, 255, 255, 0.92)",
          border: "#bcc0cc",
          grid: "rgba(76, 79, 105, 0.14)",
          text: "#1e2030",
          textSec: "#4c4f69",
          muted: "#5c5f77",
          mauve: "#8839ef",
          teal: "#179299",
          sky: "#04a5e5",
          peach: "#fe640b",
          red: "#d20f39",
          blue: "#1e66f5",
          green: "#40a02b",
          halo: "rgba(255, 255, 255, 0.90)",
          font: "system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif",
          mono: "ui-monospace, 'SFMono-Regular', Menlo, Consolas, monospace",
          serif: "Georgia, 'Times New Roman', serif",
        };
  }

  function fmtNum(v, decimals = 1, unit = "") {
    if (!Number.isFinite(v)) return "—";
    const cleaned = Math.abs(v) < Math.pow(10, -(decimals + 1)) ? 0 : v;
    const s = cleaned.toFixed(decimals).replace(/^-/, UNICODE_MINUS);
    return unit ? `${s}\u2009${unit}` : s;
  }

  function decodeBase64Bytes(b64) {
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i += 1) {
      out[i] = bin.charCodeAt(i);
    }
    return out;
  }

  function niceTicks(min, max, targetCount = 5) {
    if (!Number.isFinite(min) || !Number.isFinite(max) || max <= min) return [min];
    const span = max - min;
    const rough = span / Math.max(2, targetCount - 1);
    const mag = Math.pow(10, Math.floor(Math.log10(rough)));
    const norm = rough / mag;
    const nice = norm <= 1.5 ? 1 : norm <= 3 ? 2 : norm <= 7 ? 5 : 10;
    const step = nice * mag;
    const first = Math.ceil((min - step * 1e-6) / step) * step;
    const ticks = [];
    for (let v = first; v <= max + step * 1e-6 && ticks.length < 14; v += step) {
      ticks.push(Math.abs(v) < step * 1e-6 ? 0 : v);
    }
    return ticks.length >= 2 ? ticks : [min, 0.5 * (min + max), max];
  }

  function surfaceRgb(t, dark) {
    const c = Math.max(0, Math.min(1, Number.isFinite(t) ? t : 0));
    const h = ((258 - c * 216 + 360) % 360) / 360;
    const s = (dark ? 64 + c * 20 : 68 + c * 16) / 100;
    const l = (dark ? 28 + c * 40 : 34 + c * 28) / 100;
    const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
    const p = 2 * l - q;
    const hue2 = (tt) => {
      let x = tt;
      if (x < 0) x += 1;
      if (x > 1) x -= 1;
      if (x < 1 / 6) return p + (q - p) * 6 * x;
      if (x < 1 / 2) return q;
      if (x < 2 / 3) return p + (q - p) * (2 / 3 - x) * 6;
      return p;
    };
    return [
      Math.round(hue2(h + 1 / 3) * 255),
      Math.round(hue2(h) * 255),
      Math.round(hue2(h - 1 / 3) * 255),
    ];
  }

  function surfaceHsl(t, alpha, dark) {
    const c = Math.max(0, Math.min(1, Number.isFinite(t) ? t : 0));
    const hue = (258 - c * 216 + 360) % 360;
    const sat = dark ? 64 + c * 20 : 68 + c * 16;
    const light = dark ? 28 + c * 40 : 34 + c * 28;
    return `hsl(${hue.toFixed(1)}deg ${sat.toFixed(1)}% ${light.toFixed(1)}% / ${alpha.toFixed(2)})`;
  }

  function drawRoundedCard(ctx, x, y, w, h, fill, stroke, r = 6) {
    ctx.save();
    ctx.fillStyle = fill;
    ctx.strokeStyle = stroke;
    ctx.lineWidth = 1;
    ctx.beginPath();
    if (typeof ctx.roundRect === "function") {
      ctx.roundRect(x, y, w, h, r);
    } else {
      ctx.rect(x, y, w, h);
    }
    ctx.fill();
    ctx.stroke();
    ctx.restore();
  }

  // ==========================================================================
  // Analytical Kalinikos-Slavin (1986) + Guslienko (2002) 2D Waveguide Engine
  // ==========================================================================
  function evalKsDispersionGHz(kzRadUm, kyRadUm, params) {
    const Ms = params.Ms ?? 800e3;
    const Aex = params.Aex ?? 13e-12;
    const dM = (params.dNm ?? 5) * 1e-9;
    const H0T = Math.max(0, params.H0mT ?? 100) * 1e-3;
    const fdmDxNm = params.fdmDxNm ?? 0;
    const oop = Boolean(params.oop);
    const psswN = params.psswN ?? 0;

    const kz = kzRadUm * 1e6;
    const ky = kyRadUm * 1e6;
    const k2 = kz * kz + ky * ky;
    const k = Math.sqrt(k2);
    const kappa = (psswN * Math.PI) / dM;
    let k2Ex = k2;
    if (fdmDxNm > 0) {
      const dx = fdmDxNm * 1e-9;
      const sz = (2 / dx) * Math.sin(0.5 * kz * dx);
      const sy = (2 / dx) * Math.sin(0.5 * ky * dx);
      k2Ex = sz * sz + sy * sy;
    }

    const alphaEx = (2 * Aex) / (MU0 * Ms * Ms);
    const wM = GAMMA_GHZ_T * MU0 * Ms;
    const kd = k * dM;
    let Pnn;
    if (psswN === 0) {
      Pnn = kd < 1e-5 ? 0.5 * kd : 1 - (1 - Math.exp(-kd)) / kd;
    } else {
      const kTot2 = k2 + kappa * kappa;
      const fr = k2 / Math.max(1e-30, kTot2);
      const sgn = psswN % 2 === 0 ? 1 : -1;
      const surf = kd < 1e-5 ? 0 : ((2 * fr) / kd) * (1 - sgn * Math.exp(-kd));
      Pnn = Math.max(0, Math.min(1, fr * (1 - surf)));
    }
    const exTerm = wM * alphaEx * (k2Ex + kappa * kappa);

    if (oop) {
      const bInt = Math.max(0.02, H0T - MU0 * Ms);
      const om = GAMMA_GHZ_T * bInt + exTerm;
      return Math.sqrt(Math.max(0, om * (om + wM * Pnn)));
    }
    const wH = GAMMA_GHZ_T * H0T;
    const sin2Phi = k2 > 1e-18 ? (ky * ky) / k2 : 0;
    const f1 = wH + exTerm + wM * (1 - Pnn);
    const f2 = wH + exTerm + wM * Pnn * sin2Phi;
    return Math.sqrt(Math.max(0, f1 * f2));
  }

  function resolveWaveguide(widthNm, H0mT, dNm, Ms) {
    if (!widthNm || widthNm <= 0) {
      return { active: false, demag_mT: 0, Hint_mT: H0mT, wEffNm: null, kPerp0: 0 };
    }
    const p = dNm / widthNm;
    const demag_mT = -(2 / Math.PI) * (MU0 * Ms * 1e3) * Math.atan(p);
    let wEffNm = widthNm;
    if (p > 1e-4 && p < 0.4) {
      const dPin = (2 * Math.PI) / (p * (1 - 2 * Math.log(p)));
      wEffNm = widthNm * (1 + 2 / dPin);
    }
    const Hint_mT = Math.max(0, H0mT + demag_mT);
    const kPerp0 = Math.PI / (wEffNm * 1e-3);
    return { active: true, demag_mT, Hint_mT, wEffNm, kPerp0 };
  }

  function resolveDataUrl(el) {
    const raw = el.dataset.src || "_static/data/py-sw-de-tutorial-data.json";
    if (/^https?:\/\//.test(raw) || raw.startsWith("/")) return raw;
    const contentRoot =
      document.documentElement.getAttribute("data-content_root") ||
      document.documentElement.dataset.contentRoot ||
      "../";
    const base = contentRoot.endsWith("/") ? contentRoot : `${contentRoot}/`;
    return new URL(base + raw.replace(/^\/+/, ""), window.location.href).href;
  }

  function loadTutorialData(url) {
    if (!dataCache.has(url)) {
      dataCache.set(
        url,
        fetch(url).then((resp) => {
          if (!resp.ok) throw new Error(`HTTP ${resp.status} loading ${url}`);
          return resp.json();
        }),
      );
    }
    return dataCache.get(url);
  }

  function setupHiDpiCanvas(canvas, cssW, cssH) {
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    canvas.width = Math.round(cssW * dpr);
    canvas.height = Math.round(cssH * dpr);
    canvas.style.height = `${cssH}px`;
    const ctx = canvas.getContext("2d");
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    return ctx;
  }

  // ==========================================================================
  // FIGURE 1: Interactive 2D Waveguide Propagation, B_int(y), & sinc Antenna
  // ==========================================================================
  function mountWaveguideDynamics(root, data) {
    const frames = data.wave_snapshots.frames_u8_b64.map(decodeBase64Bytes);
    const timesPs = data.wave_snapshots.times_ps;
    const { nx, ny, x_min_nm: xMin, x_max_nm: xMax, y_min_nm: yMin, y_max_nm: yMax } =
      data.wave_snapshots;

    const state = {
      tab: "wave", // "wave" | "demag" | "sinc"
      frameIdx: 8, // ~400 ps where wavepacket has clearly launched
      playing: false,
      hover: null,
    };

    root.innerHTML = "";
    const header = document.createElement("div");
    header.className = "fm-doc-fig__header";
    header.innerHTML = `
      <div class="fm-doc-fig__title-group">
        <span class="fm-doc-fig__title">Interactive 2D Waveguide Dynamics &amp; Excitation</span>
        <span class="fm-doc-fig__badge">Live py_sw_de.h5 Data</span>
      </div>
      <div class="fm-doc-fig__tabs" role="tablist" aria-label="Waveguide figure views">
        <button type="button" class="fm-doc-fig__btn is-active" data-tab="wave">2D m_z(x, y, t)</button>
        <button type="button" class="fm-doc-fig__btn" data-tab="demag">Internal Field B_int(y)</button>
        <button type="button" class="fm-doc-fig__btn" data-tab="sinc">sinc Antenna &amp; 30 GHz Band</button>
      </div>
    `;

    const controls = document.createElement("div");
    controls.className = "fm-doc-fig__controls";
    controls.innerHTML = `
      <div class="fm-doc-fig__toolbar" data-wave-controls>
        <button type="button" class="fm-doc-fig__btn" data-play>▶ Play</button>
        <label class="fm-doc-fig__slider-group">
          <span>t =</span>
          <input type="range" min="0" max="${frames.length - 1}" step="1" value="${state.frameIdx}" data-time-slider aria-label="Simulation snapshot time" />
          <strong data-time-label>${fmtNum(timesPs[state.frameIdx], 1, "ps")}</strong>
        </label>
      </div>
      <div class="fm-doc-fig__toolbar" data-readout>
        <span>Permalloy 2000 × 200 × 5 nm · ABL X± 200 nm · B_ext = 100 mT (+Y)</span>
      </div>
    `;

    const stage = document.createElement("div");
    stage.className = "fm-doc-fig__stage";
    const canvas = document.createElement("canvas");
    canvas.className = "fm-doc-fig__canvas";
    canvas.setAttribute("role", "img");
    canvas.setAttribute(
      "aria-label",
      "Interactive 2D visualization of spin-wave propagation, static internal demagnetizing field, and space-time sinc antenna",
    );
    stage.appendChild(canvas);

    const footer = document.createElement("div");
    footer.className = "fm-doc-fig__footer";
    footer.innerHTML = `
      <span data-hover-info>Hover over the plot for quantitative readout.</span>
      <span>Grid: 400 × 40 × 1 (Δx = 5 nm) · GPU FP64</span>
    `;

    const caption = document.createElement("p");
    caption.className = "fm-doc-fig__caption";
    caption.innerHTML =
      "<strong>Interactive Figure 1:</strong> Real simulated dynamics from <code>py_sw_de.h5</code>. " +
      "Scrub or animate the <em>m<sub>z</sub>(x, y, t)</em> wave packet launching from the central <code>sinc</code> antenna and decaying smoothly inside the 200 nm quadratic ABL absorbers, inspect the transverse static internal field <em>B</em><sub>int</sub>(<em>y</em>) (84.1 mT center vs &minus;155 mT edge wells), or verify the 30 GHz rectangular excitation bandwidth.";

    root.append(header, controls, stage, footer, caption);

    const timeSlider = controls.querySelector("[data-time-slider]");
    const timeLabel = controls.querySelector("[data-time-label]");
    const playBtn = controls.querySelector("[data-play]");
    const waveControls = controls.querySelector("[data-wave-controls]");
    const hoverInfo = footer.querySelector("[data-hover-info]");

    // Pre-build offscreen snapshot textures on demand
    const offscreenCache = new Map();
    function getWaveFrameCanvas(idx, dark) {
      const key = `${idx}:${dark ? "d" : "l"}`;
      if (offscreenCache.has(key)) return offscreenCache.get(key);
      const off = document.createElement("canvas");
      off.width = nx;
      off.height = ny;
      const octx = off.getContext("2d");
      const img = octx.createImageData(nx, ny);
      const bytes = frames[idx];
      const dst = img.data;
      const bgR = dark ? 24 : 244;
      const bgG = dark ? 26 : 246;
      const bgB = dark ? 40 : 251;
      for (let iy = 0; iy < ny; iy += 1) {
        const py = ny - 1 - iy;
        for (let ix = 0; ix < nx; ix += 1) {
          const v = (bytes[iy * nx + ix] - 127) / 127; // [-1, 1]
          const a = Math.abs(v);
          let r, g, b;
          if (v >= 0) {
            // bg -> coral/red
            r = Math.round(bgR + (243 - bgR) * a);
            g = Math.round(bgG + (92 - bgG) * a);
            b = Math.round(bgB + (116 - bgB) * a);
          } else {
            // bg -> electric blue/cyan
            r = Math.round(bgR + (56 - bgR) * a);
            g = Math.round(bgG + (165 - bgG) * a);
            b = Math.round(bgB + (248 - bgB) * a);
          }
          const k = (py * nx + ix) * 4;
          dst[k] = r;
          dst[k + 1] = g;
          dst[k + 2] = b;
          dst[k + 3] = 255;
        }
      }
      octx.putImageData(img, 0, 0);
      offscreenCache.set(key, off);
      return off;
    }

    function draw() {
      const pal = themePalette();
      const cssW = Math.max(320, Math.round(stage.clientWidth || 720));
      const cssH = 290;
      const ctx = setupHiDpiCanvas(canvas, cssW, cssH);
      ctx.fillStyle = pal.bg;
      ctx.fillRect(0, 0, cssW, cssH);

      if (state.tab === "wave") {
        const pad = { left: 56, right: 20, top: 34, bottom: 44 };
        const pw = cssW - pad.left - pad.right;
        const ph = cssH - pad.top - pad.bottom;

        // Draw wave texture inside strip box (scaled vertically so 200 nm strip is legible)
        const off = getWaveFrameCanvas(state.frameIdx, pal.dark);
        ctx.imageSmoothingEnabled = false;
        ctx.drawImage(off, pad.left, pad.top, pw, ph);

        // Shade ABL absorber regions ([-1000, -800] and [800, 1000] nm -> 10% left & right)
        const ablW = pw * 0.1;
        ctx.fillStyle = pal.dark ? "rgba(250, 179, 135, 0.16)" : "rgba(254, 100, 11, 0.14)";
        ctx.fillRect(pad.left, pad.top, ablW, ph);
        ctx.fillRect(pad.left + pw - ablW, pad.top, ablW, ph);

        ctx.strokeStyle = pal.peach;
        ctx.lineWidth = 1.2;
        ctx.setLineDash([4, 3]);
        ctx.beginPath();
        ctx.moveTo(pad.left + ablW, pad.top);
        ctx.lineTo(pad.left + ablW, pad.top + ph);
        ctx.moveTo(pad.left + pw - ablW, pad.top);
        ctx.lineTo(pad.left + pw - ablW, pad.top + ph);
        ctx.stroke();

        // Central antenna line at x = 0
        const x0 = pad.left + pw * 0.5;
        ctx.strokeStyle = pal.mauve;
        ctx.lineWidth = 1.5;
        ctx.beginPath();
        ctx.moveTo(x0, pad.top);
        ctx.lineTo(x0, pad.top + ph);
        ctx.stroke();
        ctx.setLineDash([]);

        // Labels above strip
        ctx.font = `600 10px ${pal.font}`;
        ctx.textAlign = "center";
        ctx.textBaseline = "bottom";
        ctx.fillStyle = pal.peach;
        ctx.fillText("ABL X−", pad.left + ablW * 0.5, pad.top - 5);
        ctx.fillText("ABL X+", pad.left + pw - ablW * 0.5, pad.top - 5);
        ctx.fillStyle = pal.mauve;
        ctx.fillText("sinc Antenna (x = 0, f_c = 30 GHz)", x0, pad.top - 5);

        // B_ext arrow (+Y) & propagation arrows (±k_x)
        const bx = pad.left + ablW + 22;
        ctx.strokeStyle = pal.teal;
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.moveTo(bx, pad.top + ph - 16);
        ctx.lineTo(bx, pad.top + 18);
        ctx.stroke();
        ctx.fillStyle = pal.teal;
        ctx.beginPath();
        ctx.moveTo(bx, pad.top + 12);
        ctx.lineTo(bx - 4, pad.top + 20);
        ctx.lineTo(bx + 4, pad.top + 20);
        ctx.closePath();
        ctx.fill();
        ctx.font = `600 10px ${pal.mono}`;
        ctx.textAlign = "left";
        ctx.textBaseline = "middle";
        ctx.fillText("B_ext = 100 mT (+Y)", bx + 7, pad.top + 24);

        // Border & axis ticks
        ctx.strokeStyle = pal.border;
        ctx.lineWidth = 1;
        ctx.strokeRect(pad.left, pad.top, pw, ph);

        ctx.fillStyle = pal.muted;
        ctx.font = `10px ${pal.mono}`;
        ctx.textAlign = "center";
        ctx.textBaseline = "top";
        for (const xv of [-1000, -800, -400, 0, 400, 800, 1000]) {
          const px = pad.left + ((xv - xMin) / (xMax - xMin)) * pw;
          ctx.beginPath();
          ctx.moveTo(px, pad.top + ph);
          ctx.lineTo(px, pad.top + ph + 4);
          ctx.stroke();
          ctx.fillText(fmtNum(xv, 0), px, pad.top + ph + 6);
        }
        ctx.fillStyle = pal.textSec;
        ctx.font = `italic 11px ${pal.serif}`;
        ctx.fillText("x (nm) — propagation axis k ⊥ B_ext (Damon–Eshbach)", pad.left + pw * 0.5, pad.top + ph + 22);

        ctx.textAlign = "right";
        ctx.textBaseline = "middle";
        ctx.font = `10px ${pal.mono}`;
        ctx.fillStyle = pal.muted;
        for (const yv of [-100, 0, 100]) {
          const py = pad.top + (1 - (yv - yMin) / (yMax - yMin)) * ph;
          ctx.fillText(fmtNum(yv, 0), pad.left - 7, py);
        }
        ctx.save();
        ctx.translate(15, pad.top + ph * 0.5);
        ctx.rotate(-Math.PI / 2);
        ctx.textAlign = "center";
        ctx.font = `italic 11px ${pal.serif}`;
        ctx.fillStyle = pal.textSec;
        ctx.fillText("y (nm)", 0, 0);
        ctx.restore();
      } else if (state.tab === "demag") {
        const pad = { left: 60, right: 24, top: 24, bottom: 44 };
        const pw = cssW - pad.left - pad.right;
        const ph = cssH - pad.top - pad.bottom;
        const ys = data.static_profile.y_nm;
        const bInt = data.static_profile.b_int_mT;
        const bMin = -180;
        const bMax = 120;
        const mapX = (y) => pad.left + ((y + 100) / 200) * pw;
        const mapY = (b) => pad.top + (1 - (b - bMin) / (bMax - bMin)) * ph;

        // Grid
        ctx.strokeStyle = pal.grid;
        ctx.lineWidth = 1;
        for (const bv of [-150, -100, -50, 0, 50, 100]) {
          const py = mapY(bv);
          ctx.beginPath();
          ctx.moveTo(pad.left, py);
          ctx.lineTo(pad.left + pw, py);
          ctx.stroke();
        }

        // Shade negative internal field edge wells (B_int < 0)
        const y0Px = mapY(0);
        ctx.fillStyle = pal.dark ? "rgba(243, 139, 168, 0.12)" : "rgba(210, 15, 57, 0.08)";
        ctx.fillRect(pad.left, y0Px, pw, pad.top + ph - y0Px);

        // External applied field B_ext = 100 mT reference
        ctx.strokeStyle = pal.muted;
        ctx.lineWidth = 1.4;
        ctx.setLineDash([5, 4]);
        ctx.beginPath();
        ctx.moveTo(pad.left, mapY(100));
        ctx.lineTo(pad.left + pw, mapY(100));
        ctx.stroke();

        // Analytical center strip prediction 84.0 mT
        ctx.strokeStyle = pal.teal;
        ctx.beginPath();
        ctx.moveTo(pad.left, mapY(84.0));
        ctx.lineTo(pad.left + pw, mapY(84.0));
        ctx.stroke();
        ctx.setLineDash([]);

        // Simulated B_int,y(y) curve from H_eff
        ctx.strokeStyle = pal.mauve;
        ctx.lineWidth = 2.4;
        ctx.beginPath();
        for (let i = 0; i < ys.length; i += 1) {
          const px = mapX(ys[i]);
          const py = mapY(bInt[i]);
          if (i === 0) ctx.moveTo(px, py);
          else ctx.lineTo(px, py);
        }
        ctx.stroke();

        // Annotations
        ctx.font = `600 10px ${pal.mono}`;
        ctx.textAlign = "left";
        ctx.textBaseline = "bottom";
        ctx.fillStyle = pal.muted;
        ctx.fillText("B_ext = 100.0 mT (infinite film)", pad.left + 8, mapY(100) - 4);
        ctx.fillStyle = pal.teal;
        ctx.textAlign = "center";
        ctx.textBaseline = "top";
        ctx.fillText("Center B_int = 84.1 mT (analytic 84.0 mT)", pad.left + pw * 0.5, mapY(84) + 8);
        ctx.fillStyle = pal.red;
        ctx.textAlign = "center";
        ctx.fillText("Edge demagnetizing wells (B_int < 0 → dipolar pinning)", pad.left + pw * 0.5, y0Px + 14);

        ctx.strokeStyle = pal.border;
        ctx.lineWidth = 1;
        ctx.strokeRect(pad.left, pad.top, pw, ph);

        ctx.fillStyle = pal.muted;
        ctx.font = `10px ${pal.mono}`;
        ctx.textAlign = "right";
        ctx.textBaseline = "middle";
        for (const bv of [-150, -100, -50, 0, 50, 100]) {
          ctx.fillText(fmtNum(bv, 0), pad.left - 7, mapY(bv));
        }
        ctx.textAlign = "center";
        ctx.textBaseline = "top";
        for (const yv of [-100, -50, 0, 50, 100]) {
          ctx.fillText(fmtNum(yv, 0), mapX(yv), pad.top + ph + 6);
        }
        ctx.fillStyle = pal.textSec;
        ctx.font = `italic 11px ${pal.serif}`;
        ctx.fillText("Transverse coordinate y (nm)", pad.left + pw * 0.5, pad.top + ph + 22);
        ctx.save();
        ctx.translate(16, pad.top + ph * 0.5);
        ctx.rotate(-Math.PI / 2);
        ctx.fillText("Internal field B_int,y (mT)", 0, 0);
        ctx.restore();
      } else {
        // Dual panel: Left = temporal sinc pulse B_rf(t), Right = spectral bandwidth |B_rf(f)|
        const gap = 36;
        const pad = { left: 52, right: 18, top: 28, bottom: 42 };
        const halfW = (cssW - pad.left - pad.right - gap) * 0.5;
        const ph = cssH - pad.top - pad.bottom;

        // Left: temporal sinc(2*pi*fc*(t - t0)) on [0, 600 ps]
        const lx0 = pad.left;
        const mapT = (tPs) => lx0 + (tPs / 600) * halfW;
        const mapB = (b) => pad.top + (1 - (b + 0.35) / 1.45) * ph;
        ctx.strokeStyle = pal.grid;
        ctx.beginPath();
        ctx.moveTo(lx0, mapB(0));
        ctx.lineTo(lx0 + halfW, mapB(0));
        ctx.stroke();

        ctx.strokeStyle = pal.mauve;
        ctx.lineWidth = 2;
        ctx.beginPath();
        for (let i = 0; i <= 240; i += 1) {
          const tPs = (i / 240) * 600;
          const x = 2 * Math.PI * 0.03 * (tPs - 300); // fc = 30 GHz = 0.03 / ps
          const y = Math.abs(x) < 1e-6 ? 1 : Math.sin(x) / x;
          const px = mapT(tPs);
          const py = mapB(y);
          if (i === 0) ctx.moveTo(px, py);
          else ctx.lineTo(px, py);
        }
        ctx.stroke();
        ctx.strokeStyle = pal.border;
        ctx.lineWidth = 1;
        ctx.strokeRect(lx0, pad.top, halfW, ph);
        ctx.fillStyle = pal.text;
        ctx.font = `600 10.5px ${pal.font}`;
        ctx.textAlign = "center";
        ctx.textBaseline = "bottom";
        ctx.fillText("Temporal sinc Pulse (t₀ = 300 ps, f_c = 30 GHz)", lx0 + halfW * 0.5, pad.top - 6);
        ctx.fillStyle = pal.muted;
        ctx.font = `10px ${pal.mono}`;
        ctx.textBaseline = "top";
        for (const tv of [0, 150, 300, 450, 600]) {
          ctx.fillText(fmtNum(tv, 0), mapT(tv), pad.top + ph + 5);
        }
        ctx.fillStyle = pal.textSec;
        ctx.font = `italic 11px ${pal.serif}`;
        ctx.fillText("Time t (ps)", lx0 + halfW * 0.5, pad.top + ph + 21);

        // Right: ideal rectangular spectrum + Nyquist 40 GHz marker
        const rx0 = lx0 + halfW + gap;
        const mapF = (f) => rx0 + (f / 45) * halfW;
        const mapA = (a) => pad.top + (1 - a / 1.15) * ph;
        ctx.fillStyle = pal.dark ? "rgba(148, 226, 213, 0.18)" : "rgba(23, 146, 153, 0.16)";
        ctx.fillRect(rx0, mapA(1), mapF(30) - rx0, mapA(0) - mapA(1));

        ctx.strokeStyle = pal.teal;
        ctx.lineWidth = 2.2;
        ctx.beginPath();
        ctx.moveTo(rx0, mapA(1));
        ctx.lineTo(mapF(30), mapA(1));
        ctx.lineTo(mapF(30), mapA(0));
        ctx.lineTo(mapF(45), mapA(0));
        ctx.stroke();

        // Nyquist line at 40 GHz
        ctx.strokeStyle = pal.peach;
        ctx.lineWidth = 1.5;
        ctx.setLineDash([4, 3]);
        ctx.beginPath();
        ctx.moveTo(mapF(40), pad.top);
        ctx.lineTo(mapF(40), pad.top + ph);
        ctx.stroke();
        ctx.setLineDash([]);

        ctx.font = `600 9.5px ${pal.mono}`;
        ctx.fillStyle = pal.teal;
        ctx.textAlign = "center";
        ctx.textBaseline = "bottom";
        ctx.fillText("Uniform excitation ≤ 30 GHz", (rx0 + mapF(30)) * 0.5, mapA(1) - 4);
        ctx.fillStyle = pal.peach;
        ctx.textAlign = "right";
        ctx.fillText("f_Nyq = 40 GHz", mapF(40) - 4, pad.top + 16);

        ctx.strokeStyle = pal.border;
        ctx.lineWidth = 1;
        ctx.strokeRect(rx0, pad.top, halfW, ph);
        ctx.fillStyle = pal.text;
        ctx.font = `600 10.5px ${pal.font}`;
        ctx.textAlign = "center";
        ctx.textBaseline = "bottom";
        ctx.fillText("Excitation Spectrum & Sampling Headroom", rx0 + halfW * 0.5, pad.top - 6);
        ctx.fillStyle = pal.muted;
        ctx.font = `10px ${pal.mono}`;
        ctx.textBaseline = "top";
        for (const fv of [0, 10, 20, 30, 40]) {
          ctx.fillText(fmtNum(fv, 0), mapF(fv), pad.top + ph + 5);
        }
        ctx.fillStyle = pal.textSec;
        ctx.font = `italic 11px ${pal.serif}`;
        ctx.fillText("Frequency f (GHz)", rx0 + halfW * 0.5, pad.top + ph + 21);
      }
    }

    // Tabs & controls
    header.querySelectorAll("[data-tab]").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.tab = btn.dataset.tab;
        header.querySelectorAll("[data-tab]").forEach((b) => b.classList.toggle("is-active", b === btn));
        waveControls.style.display = state.tab === "wave" ? "flex" : "none";
        if (state.tab !== "wave") stopPlay();
        draw();
      });
    });

    let timer = null;
    function stopPlay() {
      state.playing = false;
      playBtn.textContent = "▶ Play";
      if (timer !== null) {
        clearInterval(timer);
        timer = null;
      }
    }
    playBtn.addEventListener("click", () => {
      if (state.playing) {
        stopPlay();
      } else {
        state.playing = true;
        playBtn.textContent = "⏸ Pause";
        timer = window.setInterval(() => {
          state.frameIdx = (state.frameIdx + 1) % frames.length;
          timeSlider.value = String(state.frameIdx);
          timeLabel.textContent = fmtNum(timesPs[state.frameIdx], 1, "ps");
          draw();
        }, 220);
      }
    });

    timeSlider.addEventListener("input", () => {
      state.frameIdx = Number(timeSlider.value);
      timeLabel.textContent = fmtNum(timesPs[state.frameIdx], 1, "ps");
      draw();
    });

    canvas.addEventListener("pointermove", (ev) => {
      const rect = canvas.getBoundingClientRect();
      const px = ev.clientX - rect.left;
      const py = ev.clientY - rect.top;
      if (state.tab === "wave") {
        const pw = rect.width - 76;
        const ph = rect.height - 78;
        const u = (px - 56) / pw;
        const v = 1 - (py - 34) / ph;
        if (u >= 0 && u <= 1 && v >= 0 && v <= 1) {
          const xNm = xMin + u * (xMax - xMin);
          const yNm = yMin + v * (yMax - yMin);
          const ix = Math.max(0, Math.min(nx - 1, Math.round(u * (nx - 1))));
          const iy = Math.max(0, Math.min(ny - 1, Math.round(v * (ny - 1))));
          const q = (frames[state.frameIdx][iy * nx + ix] - 127) / 127;
          const approxMz = Math.sign(q) * Math.pow(Math.abs(q), 1 / 0.72) * data.meta.vmax_mz;
          hoverInfo.textContent = `t = ${fmtNum(timesPs[state.frameIdx], 1, "ps")} · x = ${fmtNum(xNm, 0, "nm")} · y = ${fmtNum(yNm, 0, "nm")} · Δm_z ≈ ${approxMz.toExponential(2)}`;
        }
      } else if (state.tab === "demag") {
        const pw = rect.width - 84;
        const u = (px - 60) / pw;
        if (u >= 0 && u <= 1) {
          const idx = Math.max(0, Math.min(39, Math.round(u * 39)));
          hoverInfo.textContent = `y = ${fmtNum(data.static_profile.y_nm[idx], 1, "nm")} · B_demag,y = ${fmtNum(data.static_profile.b_demag_mT[idx], 2, "mT")} · B_int,y = ${fmtNum(data.static_profile.b_int_mT[idx], 2, "mT")}`;
        }
      } else {
        hoverInfo.textContent = "sinc_pulse: f_c = 30 GHz, t₀ = 300 ps · spatial period 25 nm → k_max = 251 rad/μm · sampling Δt = 12.5 ps → f_Nyq = 40 GHz";
      }
    });

    const ro = new ResizeObserver(draw);
    ro.observe(stage);
    draw();
    return draw;
  }

  // ==========================================================================
  // FIGURE 2: Interactive 2D S(k_x, f) Map + Live Kalinikos-Slavin Analyzer
  // ==========================================================================
  function mountSkf2D(root, data) {
    const skf = data.skf_map;
    const rawBytes = decodeBase64Bytes(skf.values_u8_b64);
    const nK = skf.nK;
    const nF = skf.nF;
    const kMinFull = skf.k_axis_rad_per_um[0];
    const kMaxFull = skf.k_axis_rad_per_um[nK - 1];
    const fMinFull = skf.f_axis_GHz[0];
    const fMaxFull = skf.f_axis_GHz[nF - 1];

    const state = {
      view: { kMin: -155, kMax: 155, fMin: 0, fMax: 34 },
      widthNm: 200,
      H0mT: 100,
      fdmDxNm: 5,
      showWaveguide: true,
      showInfFilm: true,
      showSubbands: true,
      showKittel: true,
      showBv: false,
      showRidge: false,
      hover: null,
      drag: null,
    };

    root.innerHTML = "";
    const header = document.createElement("div");
    header.className = "fm-doc-fig__header";
    header.innerHTML = `
      <div class="fm-doc-fig__title-group">
        <span class="fm-doc-fig__title">Interactive 2D Spin-Wave Dispersion S(k_x, f)</span>
        <span class="fm-doc-fig__badge">GPU cuFFT + Kalinikos–Slavin</span>
      </div>
      <div class="fm-doc-fig__toolbar">
        <button type="button" class="fm-doc-fig__btn" data-zoom-in>+ Zoom</button>
        <button type="button" class="fm-doc-fig__btn" data-zoom-out>− Zoom</button>
        <button type="button" class="fm-doc-fig__btn" data-reset>Reset View</button>
      </div>
    `;

    const controls = document.createElement("div");
    controls.className = "fm-doc-fig__controls";
    controls.innerHTML = `
      <div class="fm-doc-fig__toolbar">
        <label class="fm-doc-fig__toggle"><input type="checkbox" checked data-opt="showWaveguide" /> 2D Waveguide KS</label>
        <label class="fm-doc-fig__toggle"><input type="checkbox" checked data-opt="showInfFilm" /> 1D ∞ Film KS</label>
        <label class="fm-doc-fig__toggle"><input type="checkbox" checked data-opt="showSubbands" /> Modes n_y = 2, 4</label>
        <label class="fm-doc-fig__toggle"><input type="checkbox" checked data-opt="showKittel" /> Kittel f₀</label>
        <label class="fm-doc-fig__toggle"><input type="checkbox" data-opt="showBv" /> BV ∥ H</label>
        <label class="fm-doc-fig__toggle"><input type="checkbox" data-opt="showRidge" /> Sim Ridge (−30 dB)</label>
      </div>
      <div class="fm-doc-fig__toolbar">
        <label class="fm-doc-fig__slider-group">
          <span>w =</span>
          <input type="range" min="80" max="500" step="10" value="200" data-w-slider aria-label="Waveguide width in nm" />
          <strong data-w-val>200 nm</strong>
        </label>
        <label class="fm-doc-fig__slider-group">
          <span>μ₀H₀ =</span>
          <input type="range" min="50" max="200" step="5" value="100" data-h-slider aria-label="External field in mT" />
          <strong data-h-val>100 mT</strong>
        </label>
      </div>
    `;

    const stage = document.createElement("div");
    stage.className = "fm-doc-fig__stage";
    const canvas = document.createElement("canvas");
    canvas.className = "fm-doc-fig__canvas";
    canvas.style.cursor = "crosshair";
    canvas.setAttribute("role", "application");
    canvas.setAttribute(
      "aria-label",
      "Interactive zoomable 2D spin-wave dispersion heatmap with live Kalinikos-Slavin analytical curves",
    );
    stage.appendChild(canvas);

    const footer = document.createElement("div");
    footer.className = "fm-doc-fig__footer";
    footer.innerHTML = `
      <span data-hover-readout>Scroll to zoom · drag to pan · hover to compare simulated S(k_x, f) vs Kalinikos–Slavin.</span>
      <span data-wg-summary></span>
    `;

    const caption = document.createElement("p");
    caption.className = "fm-doc-fig__caption";
    caption.innerHTML =
      "<strong>Interactive Figure 2:</strong> GPU-computed <em>S</em>(<em>k<sub>x</sub></em>, <em>f</em>) spectrum from <code>py_sw_de.h5</code> (log dB scale) overlaid with live analytical dispersion curves. " +
      "Toggle between the <strong>1D infinite-film</strong> model and the <strong>2D finite-width waveguide</strong> model (with Guslienko dipolar pinning, strip-center demagnetizing field, and 5 nm FDM discrete exchange), or drag the width <em>w</em> and field &mu;<sub>0</sub><em>H</em><sub>0</sub> sliders to explore finite-size confinement.";

    root.append(header, controls, stage, footer, caption);

    const hoverReadout = footer.querySelector("[data-hover-readout]");
    const wgSummary = footer.querySelector("[data-wg-summary]");
    const wSlider = controls.querySelector("[data-w-slider]");
    const wVal = controls.querySelector("[data-w-val]");
    const hSlider = controls.querySelector("[data-h-slider]");
    const hVal = controls.querySelector("[data-h-val]");

    let cachedOffscreen = null;
    let cachedDark = null;
    function getHeatmapCanvas(dark) {
      if (cachedOffscreen && cachedDark === dark) return cachedOffscreen;
      const off = document.createElement("canvas");
      off.width = nK;
      off.height = nF;
      const octx = off.getContext("2d");
      const lut = new Uint8Array(256 * 3);
      for (let i = 0; i < 256; i += 1) {
        const [r, g, b] = surfaceRgb(i / 255, dark);
        lut[i * 3] = r;
        lut[i * 3 + 1] = g;
        lut[i * 3 + 2] = b;
      }
      const img = octx.createImageData(nK, nF);
      const dst = img.data;
      for (let ik = 0; ik < nK; ik += 1) {
        for (let jf = 0; jf < nF; jf += 1) {
          const q = rawBytes[ik * nF + jf];
          const li = q * 3;
          const py = nF - 1 - jf;
          const d = (py * nK + ik) * 4;
          dst[d] = lut[li];
          dst[d + 1] = lut[li + 1];
          dst[d + 2] = lut[li + 2];
          dst[d + 3] = 250;
        }
      }
      octx.putImageData(img, 0, 0);
      cachedOffscreen = off;
      cachedDark = dark;
      return off;
    }

    function strokeCurve(ctx, pts, mapX, mapY, color, halo, lw, dash) {
      if (pts.length < 2) return;
      const trace = () => {
        ctx.beginPath();
        for (let i = 0; i < pts.length; i += 1) {
          const x = mapX(pts[i][0]);
          const y = mapY(pts[i][1]);
          if (i === 0) ctx.moveTo(x, y);
          else ctx.lineTo(x, y);
        }
      };
      ctx.save();
      ctx.lineJoin = "round";
      ctx.lineCap = "round";
      ctx.setLineDash([]);
      ctx.strokeStyle = halo;
      ctx.lineWidth = lw + 2.2;
      trace();
      ctx.stroke();
      ctx.setLineDash(dash);
      ctx.strokeStyle = color;
      ctx.lineWidth = lw;
      trace();
      ctx.stroke();
      ctx.restore();
    }

    function draw() {
      const pal = themePalette();
      const cssW = Math.max(320, Math.round(stage.clientWidth || 720));
      const cssH = 360;
      const ctx = setupHiDpiCanvas(canvas, cssW, cssH);
      const pad = { left: 54, right: 16, top: 14, bottom: 38 };
      const pw = cssW - pad.left - pad.right;
      const ph = cssH - pad.top - pad.bottom;

      ctx.fillStyle = pal.bg;
      ctx.fillRect(0, 0, cssW, cssH);

      const { kMin, kMax, fMin, fMax } = state.view;
      const kSpan = Math.max(1e-6, kMax - kMin);
      const fSpan = Math.max(1e-6, fMax - fMin);
      const mapX = (k) => pad.left + ((k - kMin) / kSpan) * pw;
      const mapY = (f) => pad.top + ph - ((f - fMin) / fSpan) * ph;

      const wg = resolveWaveguide(state.widthNm, state.H0mT, 5, 800e3);
      const fKittel = evalKsDispersionGHz(0, 0, { H0mT: state.H0mT, dNm: 5 });
      const fWg0 = evalKsDispersionGHz(wg.kPerp0, 0, {
        H0mT: wg.Hint_mT,
        dNm: 5,
        fdmDxNm: state.fdmDxNm,
      });
      wgSummary.textContent = `B_demag = ${fmtNum(wg.demag_mT, 1, "mT")} · B_int = ${fmtNum(wg.Hint_mT, 1, "mT")} · w_eff = ${fmtNum(wg.wEffNm, 1, "nm")} · f_c(0) = ${fmtNum(fWg0, 2, "GHz")}`;

      // Clip inside plot area
      ctx.save();
      ctx.beginPath();
      ctx.rect(pad.left, pad.top, pw, ph);
      ctx.clip();

      const off = getHeatmapCanvas(pal.dark);
      const fullKSpan = kMaxFull - kMinFull;
      const fullFSpan = fMaxFull - fMinFull;
      const sx = ((kMin - kMinFull) / fullKSpan) * nK;
      const sw = (kSpan / fullKSpan) * nK;
      const sy = ((fMaxFull - fMax) / fullFSpan) * nF;
      const sh = (fSpan / fullFSpan) * nF;
      ctx.imageSmoothingEnabled = sw > pw * 0.5;
      ctx.drawImage(off, sx, sy, sw, sh, pad.left, pad.top, pw, ph);

      // Grid
      const kTicks = niceTicks(kMin, kMax, 7);
      const fTicks = niceTicks(fMin, fMax, 6);
      ctx.strokeStyle = "rgba(255,255,255,0.12)";
      ctx.lineWidth = 1;
      ctx.setLineDash([2, 4]);
      for (const kv of kTicks) {
        const x = mapX(kv);
        ctx.beginPath();
        ctx.moveTo(x, pad.top);
        ctx.lineTo(x, pad.top + ph);
        ctx.stroke();
      }
      for (const fv of fTicks) {
        const y = mapY(fv);
        ctx.beginPath();
        ctx.moveTo(pad.left, y);
        ctx.lineTo(pad.left + pw, y);
        ctx.stroke();
      }
      ctx.setLineDash([]);

      // Kittel FMR line
      if (state.showKittel && fKittel >= fMin && fKittel <= fMax) {
        const yK = mapY(fKittel);
        ctx.strokeStyle = pal.halo;
        ctx.lineWidth = 3;
        ctx.beginPath();
        ctx.moveTo(pad.left, yK);
        ctx.lineTo(pad.left + pw, yK);
        ctx.stroke();
        ctx.strokeStyle = pal.peach;
        ctx.lineWidth = 1.5;
        ctx.setLineDash([6, 4]);
        ctx.beginPath();
        ctx.moveTo(pad.left, yK);
        ctx.lineTo(pad.left + pw, yK);
        ctx.stroke();
        ctx.setLineDash([]);
      }

      // Sample analytical curves across visible k range
      const samples = 180;
      const ptsWg = [];
      const ptsInf = [];
      const ptsBv = [];
      const ptsN2 = [];
      const ptsN4 = [];
      for (let i = 0; i < samples; i += 1) {
        const k = kMin + (i / (samples - 1)) * kSpan;
        if (state.showWaveguide) {
          ptsWg.push([
            k,
            evalKsDispersionGHz(wg.kPerp0, k, {
              H0mT: wg.Hint_mT,
              dNm: 5,
              fdmDxNm: state.fdmDxNm,
            }),
          ]);
        }
        if (state.showInfFilm) {
          ptsInf.push([k, evalKsDispersionGHz(0, k, { H0mT: state.H0mT, dNm: 5 })]);
        }
        if (state.showBv) {
          ptsBv.push([k, evalKsDispersionGHz(k, 0, { H0mT: state.H0mT, dNm: 5 })]);
        }
        if (state.showSubbands) {
          ptsN2.push([
            k,
            evalKsDispersionGHz(3 * wg.kPerp0, k, {
              H0mT: wg.Hint_mT,
              dNm: 5,
              fdmDxNm: state.fdmDxNm,
            }),
          ]);
          ptsN4.push([
            k,
            evalKsDispersionGHz(5 * wg.kPerp0, k, {
              H0mT: wg.Hint_mT,
              dNm: 5,
              fdmDxNm: state.fdmDxNm,
            }),
          ]);
        }
      }

      if (state.showBv) strokeCurve(ctx, ptsBv, mapX, mapY, pal.teal, pal.halo, 1.6, [5, 4]);
      if (state.showInfFilm) strokeCurve(ctx, ptsInf, mapX, mapY, "#e2e8f0", pal.halo, 1.6, [4, 3]);
      if (state.showSubbands) {
        strokeCurve(ctx, ptsN2, mapX, mapY, pal.sky, pal.halo, 1.5, [5, 3]);
        strokeCurve(ctx, ptsN4, mapX, mapY, pal.red, pal.halo, 1.4, [2, 3]);
      }
      if (state.showWaveguide) strokeCurve(ctx, ptsWg, mapX, mapY, pal.mauve, pal.halo, 2.3, []);

      // Optional SNR-filtered Sim Ridge dots
      if (state.showRidge && Array.isArray(data.ridge_points)) {
        ctx.fillStyle = pal.peach;
        ctx.strokeStyle = pal.halo;
        ctx.lineWidth = 0.8;
        for (const pt of data.ridge_points) {
          if (pt[0] < kMin || pt[0] > kMax || pt[1] < fMin || pt[1] > fMax) continue;
          ctx.beginPath();
          ctx.arc(mapX(pt[0]), mapY(pt[1]), 2.6, 0, Math.PI * 2);
          ctx.fill();
          ctx.stroke();
        }
      }

      // Legend overlay
      const leg = [];
      if (state.showWaveguide) leg.push({ label: `2D Waveguide KS (w=${state.widthNm} nm, n_y=0)`, color: pal.mauve, dash: [] });
      if (state.showInfFilm) leg.push({ label: `1D ∞ Film KS (DE ⊥ H, ${state.H0mT} mT)`, color: "#e2e8f0", dash: [4, 3] });
      if (state.showSubbands) {
        leg.push({ label: "Waveguide n_y=2 (m=3)", color: pal.sky, dash: [5, 3] });
        leg.push({ label: "Waveguide n_y=4 (m=5)", color: pal.red, dash: [2, 3] });
      }
      if (state.showBv) leg.push({ label: "1D ∞ Film BV ∥ H", color: pal.teal, dash: [5, 4] });
      if (state.showKittel) leg.push({ label: `Kittel f₀ = ${fmtNum(fKittel, 2, "GHz")}`, color: pal.peach, dash: [5, 3] });

      if (leg.length > 0) {
        ctx.font = `10px ${pal.font}`;
        let maxW = 0;
        for (const it of leg) maxW = Math.max(maxW, ctx.measureText(it.label).width);
        const bw = Math.min(pw - 16, maxW + 34);
        const bh = leg.length * 15 + 10;
        drawRoundedCard(ctx, pad.left + 8, pad.top + 8, bw, bh, "rgba(17, 17, 27, 0.84)", pal.border, 6);
        ctx.textAlign = "left";
        ctx.textBaseline = "middle";
        for (let i = 0; i < leg.length; i += 1) {
          const ly = pad.top + 13 + i * 15 + 7.5;
          ctx.strokeStyle = leg[i].color;
          ctx.lineWidth = 2;
          ctx.setLineDash(leg[i].dash);
          ctx.beginPath();
          ctx.moveTo(pad.left + 14, ly);
          ctx.lineTo(pad.left + 30, ly);
          ctx.stroke();
          ctx.setLineDash([]);
          ctx.fillStyle = "#e2e8f0";
          ctx.fillText(leg[i].label, pad.left + 35, ly);
        }
      }

      // Hover crosshair
      if (state.hover) {
        ctx.strokeStyle = "rgba(255,255,255,0.45)";
        ctx.lineWidth = 1;
        ctx.setLineDash([3, 3]);
        ctx.beginPath();
        ctx.moveTo(state.hover.cx, pad.top);
        ctx.lineTo(state.hover.cx, pad.top + ph);
        ctx.moveTo(pad.left, state.hover.cy);
        ctx.lineTo(pad.left + pw, state.hover.cy);
        ctx.stroke();
        ctx.setLineDash([]);
      }

      ctx.restore();

      // Frame & ticks
      ctx.strokeStyle = pal.border;
      ctx.lineWidth = 1;
      ctx.strokeRect(pad.left, pad.top, pw, ph);

      ctx.fillStyle = pal.muted;
      ctx.font = `10px ${pal.mono}`;
      ctx.textAlign = "right";
      ctx.textBaseline = "middle";
      for (const fv of fTicks) {
        const y = mapY(fv);
        if (y < pad.top - 2 || y > pad.top + ph + 2) continue;
        ctx.fillText(fmtNum(fv, fSpan < 5 ? 1 : 0), pad.left - 7, y);
      }
      ctx.textAlign = "center";
      ctx.textBaseline = "top";
      for (const kv of kTicks) {
        const x = mapX(kv);
        if (x < pad.left - 2 || x > pad.left + pw + 2) continue;
        ctx.fillText(fmtNum(kv, kSpan < 10 ? 1 : 0), x, pad.top + ph + 5);
      }
      ctx.fillStyle = pal.textSec;
      ctx.font = `italic 11px ${pal.serif}`;
      ctx.fillText("k_x (rad/μm)", pad.left + pw * 0.5, pad.top + ph + 21);
      ctx.save();
      ctx.translate(15, pad.top + ph * 0.5);
      ctx.rotate(-Math.PI / 2);
      ctx.fillText("f (GHz)", 0, 0);
      ctx.restore();
    }

    function applyZoom(factor, anchorK, anchorF) {
      const v = state.view;
      const fullK = kMaxFull - kMinFull;
      const fullF = fMaxFull - fMinFull;
      const curK = v.kMax - v.kMin;
      const curF = v.fMax - v.fMin;
      const nextK = Math.max(fullK * 0.08, Math.min(fullK, curK * factor));
      const nextF = Math.max(fullF * 0.08, Math.min(fullF, curF * factor));
      const u = Math.max(0, Math.min(1, (anchorK - v.kMin) / curK));
      const vv = Math.max(0, Math.min(1, (anchorF - v.fMin) / curF));
      let kMin = anchorK - u * nextK;
      let kMax = kMin + nextK;
      if (kMin < kMinFull) { kMin = kMinFull; kMax = kMin + nextK; }
      if (kMax > kMaxFull) { kMax = kMaxFull; kMin = kMax - nextK; }
      let fMin = anchorF - vv * nextF;
      let fMax = fMin + nextF;
      if (fMin < fMinFull) { fMin = fMinFull; fMax = fMin + nextF; }
      if (fMax > fMaxFull) { fMax = fMaxFull; fMin = fMax - nextF; }
      state.view = { kMin, kMax, fMin, fMax };
      draw();
    }

    canvas.addEventListener(
      "wheel",
      (ev) => {
        ev.preventDefault();
        const rect = canvas.getBoundingClientRect();
        const pw = rect.width - 70;
        const ph = rect.height - 52;
        const u = Math.max(0, Math.min(1, (ev.clientX - rect.left - 54) / pw));
        const v = Math.max(0, Math.min(1, 1 - (ev.clientY - rect.top - 14) / ph));
        const ak = state.view.kMin + u * (state.view.kMax - state.view.kMin);
        const af = state.view.fMin + v * (state.view.fMax - state.view.fMin);
        applyZoom(ev.deltaY > 0 ? 1.2 : 1 / 1.2, ak, af);
      },
      { passive: false },
    );

    canvas.addEventListener("pointerdown", (ev) => {
      canvas.setPointerCapture(ev.pointerId);
      state.drag = { x: ev.clientX, y: ev.clientY, view: { ...state.view } };
      canvas.style.cursor = "grabbing";
    });
    canvas.addEventListener("pointermove", (ev) => {
      const rect = canvas.getBoundingClientRect();
      const pw = rect.width - 70;
      const ph = rect.height - 52;
      const cx = ev.clientX - rect.left;
      const cy = ev.clientY - rect.top;
      if (state.drag) {
        const dk = -((ev.clientX - state.drag.x) / pw) * (state.drag.view.kMax - state.drag.view.kMin);
        const df = ((ev.clientY - state.drag.y) / ph) * (state.drag.view.fMax - state.drag.view.fMin);
        const spanK = state.drag.view.kMax - state.drag.view.kMin;
        const spanF = state.drag.view.fMax - state.drag.view.fMin;
        let kMin = Math.max(kMinFull, Math.min(kMaxFull - spanK, state.drag.view.kMin + dk));
        let fMin = Math.max(fMinFull, Math.min(fMaxFull - spanF, state.drag.view.fMin + df));
        state.view = { kMin, kMax: kMin + spanK, fMin, fMax: fMin + spanF };
        draw();
        return;
      }
      if (cx >= 54 && cx <= rect.width - 16 && cy >= 14 && cy <= rect.height - 38) {
        const u = (cx - 54) / pw;
        const v = 1 - (cy - 14) / ph;
        const k = state.view.kMin + u * (state.view.kMax - state.view.kMin);
        const f = state.view.fMin + v * (state.view.fMax - state.view.fMin);
        const ik = Math.max(0, Math.min(nK - 1, Math.round(((k - kMinFull) / (kMaxFull - kMinFull)) * (nK - 1))));
        const jf = Math.max(0, Math.min(nF - 1, Math.round(((f - fMinFull) / (fMaxFull - fMinFull)) * (nF - 1))));
        const db = skf.log_db_min + (rawBytes[ik * nF + jf] / 255) * (skf.log_db_max - skf.log_db_min);
        const wg = resolveWaveguide(state.widthNm, state.H0mT, 5, 800e3);
        const fWg = evalKsDispersionGHz(wg.kPerp0, k, { H0mT: wg.Hint_mT, dNm: 5, fdmDxNm: state.fdmDxNm });
        const fWgPlus = evalKsDispersionGHz(wg.kPerp0, k + 0.5, { H0mT: wg.Hint_mT, dNm: 5, fdmDxNm: state.fdmDxNm });
        const vg = 2 * Math.PI * (fWgPlus - fWg) / 0.5;
        state.hover = { cx, cy };
        hoverReadout.textContent = `k_x = ${fmtNum(k, 1, "rad/μm")} · f = ${fmtNum(f, 2, "GHz")} · S = ${fmtNum(db, 1, "dB")} · KS_2D = ${fmtNum(fWg, 2, "GHz")} (v_g = ${fmtNum(vg, 2, "km/s")})`;
        draw();
      } else if (state.hover) {
        state.hover = null;
        draw();
      }
    });
    const endDrag = (ev) => {
      if (state.drag) {
        state.drag = null;
        canvas.style.cursor = "crosshair";
        if (canvas.hasPointerCapture(ev.pointerId)) canvas.releasePointerCapture(ev.pointerId);
      }
    };
    canvas.addEventListener("pointerup", endDrag);
    canvas.addEventListener("pointerleave", () => {
      if (!state.drag && state.hover) {
        state.hover = null;
        draw();
      }
    });

    header.querySelector("[data-zoom-in]").addEventListener("click", () => {
      applyZoom(0.7, 0.5 * (state.view.kMin + state.view.kMax), 0.5 * (state.view.fMin + state.view.fMax));
    });
    header.querySelector("[data-zoom-out]").addEventListener("click", () => {
      applyZoom(1 / 0.7, 0.5 * (state.view.kMin + state.view.kMax), 0.5 * (state.view.fMin + state.view.fMax));
    });
    header.querySelector("[data-reset]").addEventListener("click", () => {
      state.view = { kMin: -155, kMax: 155, fMin: 0, fMax: 34 };
      draw();
    });
    controls.querySelectorAll("[data-opt]").forEach((cb) => {
      cb.addEventListener("change", () => {
        state[cb.dataset.opt] = cb.checked;
        draw();
      });
    });
    wSlider.addEventListener("input", () => {
      state.widthNm = Number(wSlider.value);
      wVal.textContent = `${state.widthNm} nm`;
      draw();
    });
    hSlider.addEventListener("input", () => {
      state.H0mT = Number(hSlider.value);
      hVal.textContent = `${state.H0mT} mT`;
      draw();
    });

    const ro = new ResizeObserver(draw);
    ro.observe(stage);
    draw();
    return draw;
  }

  // ==========================================================================
  // FIGURE 3: Interactive Rotatable 3D Dispersion Surface f(k_z, k_y) + HUD
  // ==========================================================================
  function mountDispersion3D(root, data) {
    const state = {
      regime: "exchange", // "dipolar" | "exchange" | "oop"
      az: -38,
      el: 28,
      zoom: 1.0,
      f0Frac: 0.28,
      showHud: true,
      showSimRidge: true,
      showPssw: false,
      drag: null,
    };

    root.innerHTML = "";
    const header = document.createElement("div");
    header.className = "fm-doc-fig__header";
    header.innerHTML = `
      <div class="fm-doc-fig__title-group">
        <span class="fm-doc-fig__title">Interactive 3D Dispersion Surface f(k_z, k_y)</span>
        <span class="fm-doc-fig__badge">Rotatable 3D + 1D Sim Ridge</span>
      </div>
      <div class="fm-doc-fig__tabs">
        <button type="button" class="fm-doc-fig__btn" data-regime="dipolar">Dipolar DE/BV</button>
        <button type="button" class="fm-doc-fig__btn is-active" data-regime="exchange">Exchange Wide</button>
        <button type="button" class="fm-doc-fig__btn" data-regime="oop">OOP FVMSW</button>
      </div>
    `;

    const controls = document.createElement("div");
    controls.className = "fm-doc-fig__controls";
    controls.innerHTML = `
      <div class="fm-doc-fig__toolbar">
        <button type="button" class="fm-doc-fig__btn" data-cam="iso">Isometric</button>
        <button type="button" class="fm-doc-fig__btn" data-cam="de">DE View</button>
        <button type="button" class="fm-doc-fig__btn" data-cam="bv">BV View</button>
        <button type="button" class="fm-doc-fig__btn" data-cam="top">Top IFC</button>
      </div>
      <div class="fm-doc-fig__toolbar">
        <label class="fm-doc-fig__toggle"><input type="checkbox" checked data-opt="showSimRidge" /> 1D Sim Ridge</label>
        <label class="fm-doc-fig__toggle"><input type="checkbox" checked data-opt="showHud" /> Axes HUD</label>
        <label class="fm-doc-fig__slider-group">
          <span>f₀ =</span>
          <input type="range" min="0.05" max="0.92" step="0.01" value="0.28" data-f0-slider aria-label="Iso-frequency plane f0" />
          <strong data-f0-label>—</strong>
        </label>
      </div>
    `;

    const stage = document.createElement("div");
    stage.className = "fm-doc-fig__stage";
    const canvas = document.createElement("canvas");
    canvas.className = "fm-doc-fig__canvas";
    canvas.style.cursor = "grab";
    canvas.setAttribute("role", "application");
    canvas.setAttribute(
      "aria-label",
      "Interactive rotatable 3D spin-wave dispersion surface f(k_z, k_y) with 3D axes, ticks, colorbar, and simulated 1D ridge",
    );
    stage.appendChild(canvas);

    const footer = document.createElement("div");
    footer.className = "fm-doc-fig__footer";
    footer.innerHTML = `
      <span>Drag to orbit 360° · scroll to zoom · slide f₀ to slice iso-frequency contours (IFCs).</span>
      <span data-3d-stats></span>
    `;

    const caption = document.createElement("p");
    caption.className = "fm-doc-fig__caption";
    caption.innerHTML =
      "<strong>Interactive Figure 3:</strong> Interactive 3D Kalinikos–Slavin dispersion surface <em>f</em>(<em>k<sub>z</sub></em>, <em>k<sub>y</sub></em>) for Permalloy (<em>d</em> = 5 nm, &mu;<sub>0</sub><em>H</em><sub>0</sub> = 100 mT) with full scientific 3D axes, back-wall grid, orientation triad, frequency colorbar, and the live overlaid 1D Damon–Eshbach ridge from <code>py_sw_de.h5</code> (orange markers). Switch to <strong>Dipolar DE/BV</strong> to inspect the anisotropic dipolar saddle and hyperbolic caustics.";

    root.append(header, controls, stage, footer, caption);

    const f0Slider = controls.querySelector("[data-f0-slider]");
    const f0Label = controls.querySelector("[data-f0-label]");
    const statsEl = footer.querySelector("[data-3d-stats]");

    function project3D(nx, ny, nz, w, h) {
      const az = (state.az * Math.PI) / 180;
      const el = (state.el * Math.PI) / 180;
      const x1 = nx * Math.cos(az) - ny * Math.sin(az);
      const y1 = nx * Math.sin(az) + ny * Math.cos(az);
      const z2 = nz * Math.cos(el) + y1 * Math.sin(el);
      const depth = y1 * Math.cos(el) - nz * Math.sin(el);
      const persp = 3.6 / Math.max(1.2, 3.6 + depth * 0.55);
      const scale = Math.min(w, h) * 0.282 * Math.max(0.55, Math.min(2.2, state.zoom));
      return {
        x: w * 0.495 + x1 * scale * persp,
        y: h * 0.485 - z2 * scale * persp,
        depth,
      };
    }

    function buildSurface() {
      const n = 34;
      const oop = state.regime === "oop";
      const kzMax = state.regime === "exchange" ? 240 : oop ? 48 : 30;
      const kyMax = state.regime === "exchange" ? 240 : oop ? 48 : 4.5;
      const H0mT = oop ? 1200 : 100;
      const kzAxis = [];
      const kyAxis = [];
      for (let i = 0; i < n; i += 1) {
        const t = (i / (n - 1)) * 2 - 1;
        kzAxis.push(t * kzMax);
        kyAxis.push(t * kyMax);
      }
      const grid = new Float64Array(n * n);
      let fMin = Infinity;
      let fMax = -Infinity;
      for (let j = 0; j < n; j += 1) {
        for (let i = 0; i < n; i += 1) {
          const f = evalKsDispersionGHz(kzAxis[i], kyAxis[j], { H0mT, dNm: 5, oop });
          grid[j * n + i] = f;
          if (f < fMin) fMin = f;
          if (f > fMax) fMax = f;
        }
      }
      return { n, kzAxis, kyAxis, kzMax, kyMax, H0mT, oop, grid, fMin, fMax };
    }

    let surfCache = null;
    let surfRegime = null;
    function getSurface() {
      if (!surfCache || surfRegime !== state.regime) {
        surfCache = buildSurface();
        surfRegime = state.regime;
      }
      return surfCache;
    }

    function extractContours(surf, level) {
      const { n, kzAxis, kyAxis, grid } = surf;
      const segs = [];
      for (let j = 0; j < n - 1; j += 1) {
        for (let i = 0; i < n - 1; i += 1) {
          const v00 = grid[j * n + i] - level;
          const v10 = grid[j * n + i + 1] - level;
          const v11 = grid[(j + 1) * n + i + 1] - level;
          const v01 = grid[(j + 1) * n + i] - level;
          const pts = [];
          const interp = (a, b, va, vb) => {
            if ((va < 0 && vb >= 0) || (va >= 0 && vb < 0)) {
              const t = Math.abs(vb - va) > 1e-12 ? -va / (vb - va) : 0.5;
              pts.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
            }
          };
          const p00 = [kzAxis[i], kyAxis[j]];
          const p10 = [kzAxis[i + 1], kyAxis[j]];
          const p11 = [kzAxis[i + 1], kyAxis[j + 1]];
          const p01 = [kzAxis[i], kyAxis[j + 1]];
          interp(p00, p10, v00, v10);
          interp(p10, p11, v10, v11);
          interp(p11, p01, v11, v01);
          interp(p01, p00, v01, v00);
          if (pts.length >= 2) segs.push([pts[0], pts[1]]);
          if (pts.length === 4) segs.push([pts[2], pts[3]]);
        }
      }
      return segs;
    }

    function drawArrow(ctx, a, b, color) {
      const dx = b.x - a.x;
      const dy = b.y - a.y;
      const len = Math.hypot(dx, dy);
      if (len < 1e-3) return;
      const ux = dx / len;
      const uy = dy / len;
      ctx.fillStyle = color;
      ctx.beginPath();
      ctx.moveTo(b.x, b.y);
      ctx.lineTo(b.x - ux * 7 - uy * 3.5, b.y - uy * 7 + ux * 3.5);
      ctx.lineTo(b.x - ux * 7 + uy * 3.5, b.y - uy * 7 - ux * 3.5);
      ctx.closePath();
      ctx.fill();
    }

    function draw() {
      const pal = themePalette();
      const cssW = Math.max(320, Math.round(stage.clientWidth || 720));
      const cssH = 420;
      const ctx = setupHiDpiCanvas(canvas, cssW, cssH);
      const surf = getSurface();
      const { n, kzAxis, kyAxis, kzMax, kyMax, grid, fMin, fMax, oop, H0mT } = surf;
      const fSpan = Math.max(0.1, fMax - fMin);
      const f0 = fMin + state.f0Frac * fSpan;
      f0Label.textContent = fmtNum(f0, 2, "GHz");

      const baseZ = -0.78;
      const topZ = 0.94;
      const normKz = (v) => v / kzMax;
      const normKy = (v) => v / kyMax;
      const normF = (f) => ((f - fMin) / fSpan) * 1.45 - 0.55;
      const proj = (nx, ny, nz) => project3D(nx, ny, nz, cssW, cssH);

      ctx.fillStyle = pal.bg;
      ctx.fillRect(0, 0, cssW, cssH);

      // Find farthest back corner (largest depth)
      let backX = -1;
      let backY = 1;
      let maxD = -Infinity;
      for (const [cx, cy] of [[-1, -1], [1, -1], [1, 1], [-1, 1]]) {
        const p = proj(cx, cy, baseZ);
        if (p.depth > maxD) {
          maxD = p.depth;
          backX = cx;
          backY = cy;
        }
      }
      const frontX = -backX;
      const frontY = -backY;
      const pA = proj(frontX, backY, baseZ);
      const pB = proj(backX, frontY, baseZ);
      const [fCX, fCY] = pA.x <= pB.x ? [frontX, backY] : [backX, frontY];

      const kzTicks = niceTicks(-kzMax, kzMax, 5);
      const kyTicks = niceTicks(-kyMax, kyMax, 5);
      const fTicks = niceTicks(fMin, fMax, 5);

      // 1. Back-wall dashed grid & cage
      if (state.showHud) {
        ctx.save();
        ctx.strokeStyle = pal.grid;
        ctx.lineWidth = 0.9;
        ctx.setLineDash([2, 3]);
        ctx.beginPath();
        for (const kv of kzTicks) {
          const nx = normKz(kv);
          if (Math.abs(nx) > 0.99) continue;
          const a = proj(nx, -1, baseZ);
          const b = proj(nx, 1, baseZ);
          const c = proj(nx, backY, baseZ);
          const d = proj(nx, backY, topZ);
          ctx.moveTo(a.x, a.y); ctx.lineTo(b.x, b.y);
          ctx.moveTo(c.x, c.y); ctx.lineTo(d.x, d.y);
        }
        for (const kv of kyTicks) {
          const ny = normKy(kv);
          if (Math.abs(ny) > 0.99) continue;
          const a = proj(-1, ny, baseZ);
          const b = proj(1, ny, baseZ);
          const c = proj(backX, ny, baseZ);
          const d = proj(backX, ny, topZ);
          ctx.moveTo(a.x, a.y); ctx.lineTo(b.x, b.y);
          ctx.moveTo(c.x, c.y); ctx.lineTo(d.x, d.y);
        }
        for (const fv of fTicks) {
          const nz = normF(fv);
          if (nz < baseZ || nz > topZ) continue;
          const a = proj(backX, backY, nz);
          const b = proj(frontX, backY, nz);
          const c = proj(backX, frontY, nz);
          ctx.moveTo(a.x, a.y); ctx.lineTo(b.x, b.y);
          ctx.moveTo(a.x, a.y); ctx.lineTo(c.x, c.y);
        }
        ctx.stroke();
        ctx.setLineDash([]);

        ctx.strokeStyle = pal.border;
        ctx.globalAlpha = 0.65;
        ctx.lineWidth = 1;
        const backEdges = [
          [proj(backX, backY, baseZ), proj(backX, backY, topZ)],
          [proj(frontX, backY, baseZ), proj(frontX, backY, topZ)],
          [proj(backX, frontY, baseZ), proj(backX, frontY, topZ)],
          [proj(backX, backY, topZ), proj(frontX, backY, topZ)],
          [proj(backX, backY, topZ), proj(backX, frontY, topZ)],
          [proj(backX, backY, baseZ), proj(frontX, backY, baseZ)],
          [proj(backX, backY, baseZ), proj(backX, frontY, baseZ)],
        ];
        ctx.beginPath();
        for (const [e0, e1] of backEdges) {
          ctx.moveTo(e0.x, e0.y);
          ctx.lineTo(e1.x, e1.y);
        }
        ctx.stroke();
        ctx.restore();
      }

      // 2. Projected base IFC contours on z = baseZ
      for (let li = 1; li <= 5; li += 1) {
        const lvl = fMin + (li / 6) * fSpan;
        const segs = extractContours(surf, lvl);
        ctx.strokeStyle = pal.border;
        ctx.globalAlpha = 0.45;
        ctx.lineWidth = 0.9;
        ctx.beginPath();
        for (const [s0, s1] of segs) {
          const a = proj(normKz(s0[0]), normKy(s0[1]), baseZ);
          const b = proj(normKz(s1[0]), normKy(s1[1]), baseZ);
          ctx.moveTo(a.x, a.y);
          ctx.lineTo(b.x, b.y);
        }
        ctx.stroke();
      }
      const f0Segs = extractContours(surf, f0);
      ctx.strokeStyle = pal.mauve;
      ctx.globalAlpha = 0.9;
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      for (const [s0, s1] of f0Segs) {
        const a = proj(normKz(s0[0]), normKy(s0[1]), baseZ);
        const b = proj(normKz(s1[0]), normKy(s1[1]), baseZ);
        ctx.moveTo(a.x, a.y);
        ctx.lineTo(b.x, b.y);
      }
      ctx.stroke();
      ctx.globalAlpha = 1;

      // 3. Z-sorted surface quads (back-to-front: largest depth first in our camera convention)
      const verts = new Array(n * n);
      for (let j = 0; j < n; j += 1) {
        for (let i = 0; i < n; i += 1) {
          verts[j * n + i] = proj(normKz(kzAxis[i]), normKy(kyAxis[j]), normF(grid[j * n + i]));
        }
      }
      const quads = [];
      for (let j = 0; j < n - 1; j += 1) {
        for (let i = 0; i < n - 1; i += 1) {
          const p00 = verts[j * n + i];
          const p10 = verts[j * n + i + 1];
          const p11 = verts[(j + 1) * n + i + 1];
          const p01 = verts[(j + 1) * n + i];
          const fAvg =
            0.25 *
            (grid[j * n + i] + grid[j * n + i + 1] + grid[(j + 1) * n + i + 1] + grid[(j + 1) * n + i]);
          quads.push({
            pts: [p00, p10, p11, p01],
            depth: 0.25 * (p00.depth + p10.depth + p11.depth + p01.depth),
            t: (fAvg - fMin) / fSpan,
          });
        }
      }
      quads.sort((a, b) => b.depth - a.depth);
      for (const q of quads) {
        ctx.beginPath();
        ctx.moveTo(q.pts[0].x, q.pts[0].y);
        ctx.lineTo(q.pts[1].x, q.pts[1].y);
        ctx.lineTo(q.pts[2].x, q.pts[2].y);
        ctx.lineTo(q.pts[3].x, q.pts[3].y);
        ctx.closePath();
        ctx.fillStyle = surfaceHsl(q.t, 0.88, pal.dark);
        ctx.fill();
        ctx.strokeStyle = pal.border;
        ctx.globalAlpha = 0.2;
        ctx.lineWidth = 0.5;
        ctx.stroke();
        ctx.globalAlpha = 1;
      }

      // 4. Translucent f_0 slicing plane & highlighted surface IFC
      const f0Z = normF(f0);
      const planeC = [
        proj(-1, -1, f0Z),
        proj(1, -1, f0Z),
        proj(1, 1, f0Z),
        proj(-1, 1, f0Z),
      ];
      ctx.beginPath();
      ctx.moveTo(planeC[0].x, planeC[0].y);
      for (let i = 1; i < 4; i += 1) ctx.lineTo(planeC[i].x, planeC[i].y);
      ctx.closePath();
      ctx.fillStyle = pal.mauve;
      ctx.globalAlpha = 0.1;
      ctx.fill();
      ctx.globalAlpha = 0.7;
      ctx.strokeStyle = pal.mauve;
      ctx.setLineDash([5, 3]);
      ctx.lineWidth = 1.1;
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.globalAlpha = 1;

      ctx.strokeStyle = pal.mauve;
      ctx.lineWidth = 2;
      ctx.beginPath();
      for (const [s0, s1] of f0Segs) {
        const a = proj(normKz(s0[0]), normKy(s0[1]), f0Z);
        const b = proj(normKz(s1[0]), normKy(s1[1]), f0Z);
        ctx.moveTo(a.x, a.y);
        ctx.lineTo(b.x, b.y);
      }
      ctx.stroke();

      // 5. Real py_sw_de.h5 simulated 1D DE ridge (continuous contrast-halo curve + spaced markers)
      let plottedSim = 0;
      let clippedSim = 0;
      if (state.showSimRidge && !oop && Array.isArray(data.ridge_points)) {
        const ridgeProjected = [];
        for (const pt of data.ridge_points) {
          const ky = pt[0];
          const f = pt[1];
          if (Math.abs(ky) > kyMax || f < fMin - fSpan * 0.15 || f > fMax + fSpan * 0.15) {
            clippedSim += 1;
            continue;
          }
          ridgeProjected.push(proj(0, normKy(ky), normF(f)));
          plottedSim += 1;
        }
        if (ridgeProjected.length >= 2) {
          ctx.save();
          ctx.lineJoin = "round";
          ctx.lineCap = "round";
          ctx.beginPath();
          ctx.moveTo(ridgeProjected[0].x, ridgeProjected[0].y);
          for (let i = 1; i < ridgeProjected.length; i += 1) {
            ctx.lineTo(ridgeProjected[i].x, ridgeProjected[i].y);
          }
          ctx.strokeStyle = pal.halo;
          ctx.lineWidth = 5.0;
          ctx.stroke();
          ctx.strokeStyle = pal.peach;
          ctx.lineWidth = 2.4;
          ctx.stroke();

          // Draw evenly spaced bead markers so individual points stay luminous without occluding neighbors
          const stride = Math.max(1, Math.round(ridgeProjected.length / 26));
          ctx.fillStyle = pal.peach;
          ctx.strokeStyle = pal.dark ? "#11111b" : "#ffffff";
          ctx.lineWidth = 1.0;
          for (let i = 0; i < ridgeProjected.length; i += stride) {
            const p = ridgeProjected[i];
            ctx.beginPath();
            ctx.arc(p.x, p.y, 2.7, 0, Math.PI * 2);
            ctx.fill();
            ctx.stroke();
          }
          ctx.restore();
        }
      }
      statsEl.textContent = oop
        ? `OOP FVMSW (μ₀H₀ = 1200 mT) · f ∈ [${fmtNum(fMin, 1)}, ${fmtNum(fMax, 1)}] GHz`
        : `${plottedSim} sim ridge pts shown${clippedSim > 0 ? ` (${clippedSim} outside k-box)` : ""} · f ∈ [${fmtNum(fMin, 1)}, ${fmtNum(fMax, 1)}] GHz`;

      // 6. Color-coded Front-Bottom 3D Axes + Numeric Ticks + Viewport-style HUD
      if (state.showHud) {
        const drawAxis = (start, end, ticks, color, title, isVert) => {
          ctx.save();
          ctx.strokeStyle = color;
          ctx.lineWidth = 1.6;
          ctx.beginPath();
          ctx.moveTo(start.x, start.y);
          ctx.lineTo(end.x, end.y);
          ctx.stroke();
          drawArrow(ctx, start, end, color);

          ctx.font = `10px ${pal.mono}`;
          ctx.textBaseline = "middle";
          let prevLblX = -1e9;
          let prevLblY = -1e9;
          for (const tk of ticks) {
            ctx.strokeStyle = color;
            ctx.lineWidth = 1.1;
            ctx.beginPath();
            ctx.moveTo(tk.a.x, tk.a.y);
            ctx.lineTo(tk.b.x, tk.b.y);
            ctx.stroke();
            ctx.fillStyle = pal.textSec;
            const align = isVert ? (tk.l.x <= tk.a.x ? "right" : "left") : "center";
            ctx.textAlign = align;
            const lx =
              align === "right"
                ? Math.max(34, tk.l.x)
                : align === "left"
                  ? Math.min(cssW - 34, tk.l.x)
                  : Math.max(18, Math.min(cssW - 18, tk.l.x));
            const ly = Math.max(14, Math.min(cssH - 14, tk.l.y));
            // Skip overlapping foreshortened numeric labels during steep orbit angles
            if (Math.hypot(lx - prevLblX, ly - prevLblY) < (isVert ? 13 : 24)) continue;
            prevLblX = lx;
            prevLblY = ly;
            ctx.fillText(tk.label, lx, ly);
          }

          ctx.fillStyle = color;
          ctx.font = `italic 600 11px ${pal.serif}`;
          ctx.textAlign = "center";
          const tx = Math.max(58, Math.min(cssW - 58, end.titleX));
          const ty = Math.max(14, Math.min(cssH - 14, end.titleY));
          ctx.lineWidth = 3;
          ctx.strokeStyle = pal.halo;
          ctx.strokeText(title, tx, ty);
          ctx.fillText(title, tx, ty);
          ctx.restore();
        };

        const kzDec = kzMax < 10 ? 1 : 0;
        const kyDec = kyMax < 10 ? 1 : 0;
        const fDec = fSpan < 3 ? 2 : 1;

        const kzTitleP = proj(0, frontY * 1.45, baseZ);
        const kzEndP = proj(1.08, frontY, baseZ);
        drawAxis(
          proj(-1, frontY, baseZ),
          { ...kzEndP, titleX: kzTitleP.x, titleY: kzTitleP.y },
          kzTicks.map((v) => ({
            label: fmtNum(v, kzDec),
            a: proj(normKz(v), frontY, baseZ),
            b: proj(normKz(v), frontY * 1.07, baseZ),
            l: proj(normKz(v), frontY * 1.21, baseZ),
          })),
          pal.red,
          oop ? "k_z (OOP, rad/μm)" : "k_z (BV, rad/μm)",
          false,
        );

        const kyTitleP = proj(frontX * 1.45, 0, baseZ);
        const kyEndP = proj(frontX, 1.08, baseZ);
        const cbW = 136;
        const cbH = 38;
        const cbX = cssW - cbW - 10;
        const cbY = cssH - cbH - 10;
        const safeKyTitleY =
          kyTitleP.x + 56 > cbX && kyTitleP.y > cbY - 12 ? cbY - 12 : kyTitleP.y;
        drawAxis(
          proj(frontX, -1, baseZ),
          { ...kyEndP, titleX: kyTitleP.x, titleY: safeKyTitleY },
          kyTicks.map((v) => ({
            label: fmtNum(v, kyDec),
            a: proj(frontX, normKy(v), baseZ),
            b: proj(frontX * 1.07, normKy(v), baseZ),
            l: proj(frontX * 1.21, normKy(v), baseZ),
          })),
          pal.teal,
          oop ? "k_y (OOP, rad/μm)" : "k_y (DE, rad/μm)",
          false,
        );

        const fOutX = fCX * 0.08;
        const fOutY = fCY * 0.08;
        const fTitleP = proj(fCX, fCY, topZ + 0.18);
        const fEndP = proj(fCX, fCY, topZ + 0.1);
        drawAxis(
          proj(fCX, fCY, baseZ),
          { ...fEndP, titleX: fTitleP.x, titleY: fTitleP.y },
          fTicks
            .filter((v) => normF(v) >= baseZ - 0.05 && normF(v) <= topZ + 0.05)
            .map((v) => ({
              label: fmtNum(v, fDec),
              a: proj(fCX, fCY, normF(v)),
              b: proj(fCX + fOutX, fCY + fOutY, normF(v)),
              l: proj(fCX + fOutX * 2.1, fCY + fOutY * 2.1, normF(v)),
            })),
          pal.blue,
          "f (GHz)",
          true,
        );

        // Top-left Telemetry Card (measure each line in its exact font so nothing overflows!)
        const t1 = `Kalinikos–Slavin · Py d=5 nm · μ₀H₀=${H0mT} mT`;
        const t2 = `Az ${Math.round(state.az)}° · El ${Math.round(state.el)}° · k_z ∈ [${fmtNum(-kzMax, 0)}, ${fmtNum(kzMax, 0)}] rad/μm`;
        ctx.font = `600 10px ${pal.font}`;
        const w1 = ctx.measureText(t1).width;
        ctx.font = `10px ${pal.mono}`;
        const w2 = ctx.measureText(t2).width;
        const tw = Math.min(cssW - 96, Math.max(w1, w2) + 20);
        drawRoundedCard(ctx, 10, 10, tw, 36, pal.cardBg, pal.border, 6);
        ctx.textAlign = "left";
        ctx.textBaseline = "top";
        ctx.font = `600 10px ${pal.font}`;
        ctx.fillStyle = pal.text;
        ctx.fillText(t1, 18, 15);
        ctx.fillStyle = pal.muted;
        ctx.font = `10px ${pal.mono}`;
        ctx.fillText(t2, 18, 30);

        // Top-right H_0 slab gizmo
        const gs = 66;
        const gx = cssW - gs - 10;
        drawRoundedCard(ctx, gx, 10, gs, gs, pal.cardBg, pal.border, 8);
        const gp = (x, y, z) => {
          const az = (state.az * Math.PI) / 180;
          const el = (state.el * Math.PI) / 180;
          const x1 = x * Math.cos(az) - y * Math.sin(az);
          const y1 = x * Math.sin(az) + y * Math.cos(az);
          const z2 = z * Math.cos(el) + y1 * Math.sin(el);
          return { x: gx + gs * 0.5 + x1 * 21, y: 10 + gs * 0.54 - z2 * 21 };
        };
        const sl = [gp(-0.85, -0.55, 0.1), gp(0.85, -0.55, 0.1), gp(0.85, 0.55, 0.1), gp(-0.85, 0.55, 0.1)];
        ctx.beginPath();
        ctx.moveTo(sl[0].x, sl[0].y);
        for (let i = 1; i < 4; i += 1) ctx.lineTo(sl[i].x, sl[i].y);
        ctx.closePath();
        ctx.fillStyle = pal.blue;
        ctx.globalAlpha = 0.22;
        ctx.fill();
        ctx.globalAlpha = 0.85;
        ctx.strokeStyle = pal.blue;
        ctx.lineWidth = 1;
        ctx.stroke();
        ctx.globalAlpha = 1;
        const h0a = gp(0, 0, 0.1);
        const h0b = oop ? gp(0, 0, 1.0) : gp(0.95, 0, 0.1);
        ctx.strokeStyle = pal.red;
        ctx.lineWidth = 1.8;
        ctx.beginPath();
        ctx.moveTo(h0a.x, h0a.y);
        ctx.lineTo(h0b.x, h0b.y);
        ctx.stroke();
        ctx.fillStyle = pal.red;
        ctx.font = `italic 10px ${pal.serif}`;
        ctx.fillText("H₀", h0b.x + 2, h0b.y - 2);

        // Bottom-left Orientation Triad
        const ts = 72;
        const ty0 = cssH - ts - 10;
        drawRoundedCard(ctx, 10, ty0, ts, ts, pal.cardBg, pal.border, 8);
        const tp = (x, y, z) => {
          const az = (state.az * Math.PI) / 180;
          const el = (state.el * Math.PI) / 180;
          const x1 = x * Math.cos(az) - y * Math.sin(az);
          const y1 = x * Math.sin(az) + y * Math.cos(az);
          const z2 = z * Math.cos(el) + y1 * Math.sin(el);
          const depth = y1 * Math.cos(el) - z * Math.sin(el);
          return { x: 10 + ts * 0.5 + x1 * 23, y: ty0 + ts * 0.52 - z2 * 23, depth };
        };
        const tO = tp(0, 0, 0);
        const tAxes = [
          { end: tp(0.96, 0, 0), color: pal.red, tag: "k_z" },
          { end: tp(0, 0.96, 0), color: pal.teal, tag: "k_y" },
          { end: tp(0, 0, 0.96), color: pal.blue, tag: "f" },
        ].sort((a, b) => b.end.depth - a.end.depth);
        for (const ax of tAxes) {
          ctx.strokeStyle = ax.color;
          ctx.lineWidth = 2;
          ctx.beginPath();
          ctx.moveTo(tO.x, tO.y);
          ctx.lineTo(ax.end.x, ax.end.y);
          ctx.stroke();
          ctx.beginPath();
          ctx.arc(ax.end.x, ax.end.y, 7.5, 0, Math.PI * 2);
          ctx.fillStyle = ax.color;
          ctx.fill();
          ctx.fillStyle = pal.bg;
          ctx.font = `700 8px ${pal.mono}`;
          ctx.textAlign = "center";
          ctx.textBaseline = "middle";
          ctx.fillText(ax.tag, ax.end.x, ax.end.y + 0.5);
        }

        // Bottom-right Colorbar Legend
        const bw = 136;
        const bh = 38;
        const bx = cssW - bw - 10;
        const by = cssH - bh - 10;
        drawRoundedCard(ctx, bx, by, bw, bh, pal.cardBg, pal.border, 6);
        ctx.fillStyle = pal.muted;
        ctx.font = `600 9px ${pal.mono}`;
        ctx.textAlign = "left";
        ctx.textBaseline = "top";
        ctx.fillText("f (GHz)", bx + 8, by + 3);
        const grad = ctx.createLinearGradient(bx + 8, 0, bx + bw - 8, 0);
        for (let s = 0; s <= 10; s += 1) grad.addColorStop(s / 10, surfaceHsl(s / 10, 1, pal.dark));
        ctx.fillStyle = grad;
        ctx.fillRect(bx + 8, by + 14, bw - 16, 8);
        ctx.strokeStyle = pal.border;
        ctx.strokeRect(bx + 8, by + 14, bw - 16, 8);
        const f0X = bx + 8 + state.f0Frac * (bw - 16);
        ctx.strokeStyle = pal.mauve;
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.moveTo(f0X, by + 12);
        ctx.lineTo(f0X, by + 24);
        ctx.stroke();
        ctx.fillStyle = pal.textSec;
        ctx.font = `9px ${pal.mono}`;
        ctx.textAlign = "left";
        ctx.fillText(fmtNum(fMin, 1), bx + 8, by + 25);
        ctx.textAlign = "center";
        ctx.fillText(fmtNum(0.5 * (fMin + fMax), 1), bx + bw * 0.5, by + 25);
        ctx.textAlign = "right";
        ctx.fillText(fmtNum(fMax, 1), bx + bw - 8, by + 25);
      }
    }

    canvas.addEventListener("pointerdown", (ev) => {
      canvas.setPointerCapture(ev.pointerId);
      state.drag = { x: ev.clientX, y: ev.clientY, az: state.az, el: state.el };
      canvas.style.cursor = "grabbing";
    });
    canvas.addEventListener("pointermove", (ev) => {
      if (!state.drag) return;
      state.az = state.drag.az + (ev.clientX - state.drag.x) * 0.45;
      state.el = Math.max(8, Math.min(82, state.drag.el + (ev.clientY - state.drag.y) * 0.35));
      draw();
    });
    const endOrbit = (ev) => {
      if (state.drag) {
        state.drag = null;
        canvas.style.cursor = "grab";
        if (canvas.hasPointerCapture(ev.pointerId)) canvas.releasePointerCapture(ev.pointerId);
      }
    };
    canvas.addEventListener("pointerup", endOrbit);
    canvas.addEventListener(
      "wheel",
      (ev) => {
        ev.preventDefault();
        state.zoom = Math.max(0.6, Math.min(2.2, state.zoom * (ev.deltaY > 0 ? 0.9 : 1 / 0.9)));
        draw();
      },
      { passive: false },
    );

    header.querySelectorAll("[data-regime]").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.regime = btn.dataset.regime;
        header.querySelectorAll("[data-regime]").forEach((b) => b.classList.toggle("is-active", b === btn));
        draw();
      });
    });

    const camPresets = {
      iso: { az: -38, el: 28, zoom: 1.0 },
      de: { az: -90, el: 12, zoom: 1.05 },
      bv: { az: 0, el: 12, zoom: 1.05 },
      top: { az: -45, el: 82, zoom: 1.0 },
    };
    controls.querySelectorAll("[data-cam]").forEach((btn) => {
      btn.addEventListener("click", () => {
        Object.assign(state, camPresets[btn.dataset.cam]);
        draw();
      });
    });

    controls.querySelectorAll("[data-opt]").forEach((cb) => {
      cb.addEventListener("change", () => {
        state[cb.dataset.opt] = cb.checked;
        draw();
      });
    });
    f0Slider.addEventListener("input", () => {
      state.f0Frac = Number(f0Slider.value);
      draw();
    });

    const ro = new ResizeObserver(draw);
    ro.observe(stage);
    draw();
    return draw;
  }

  function bootAllFigures() {
    const nodes = Array.from(document.querySelectorAll("[data-fm-interactive]"));
    if (nodes.length === 0) return;
    const redrawers = [];

    for (const el of nodes) {
      const kind = el.dataset.fmInteractive;
      const url = resolveDataUrl(el);
      el.innerHTML = `<div class="fm-doc-fig__status">Loading real simulation dataset (py_sw_de.h5)…</div>`;
      loadTutorialData(url)
        .then((data) => {
          let redraw = null;
          if (kind === "waveguide-dynamics") redraw = mountWaveguideDynamics(el, data);
          else if (kind === "skf-2d") redraw = mountSkf2D(el, data);
          else if (kind === "dispersion-3d") redraw = mountDispersion3D(el, data);
          if (redraw) redrawers.push(redraw);
        })
        .catch((err) => {
          el.innerHTML = `<div class="fm-doc-fig__status">Interactive figure could not load dataset (${String(err)}).</div>`;
        });
    }

    // Re-render all interactive figures whenever Sphinx theme toggles light/dark
    const mo = new MutationObserver(() => {
      for (const fn of redrawers) fn();
    });
    mo.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme", "class"],
    });
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", bootAllFigures, { once: true });
  } else {
    bootAllFigures();
  }
})();
