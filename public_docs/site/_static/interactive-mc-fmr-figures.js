/**
 * Self-contained interactive Magnonic Crystal FMR benchmark figures for FullMag public docs.
 * Zero external CDN dependencies; automatically tracks Sphinx Catppuccin Latte/Mocha theme.
 *
 * Mounts onto elements with `[data-fm-mc-fmr]`:
 *   - `benchmark-suite`: Multi-tab interactive explorer comparing FDM Time-Domain FFT,
 *     FEM Time-Domain FFT, and FEM k=0 Eigensolve (spectra, frequency shifts, spatial modes,
 *     and performance/discretization breakdown).
 */
(() => {
  "use strict";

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
          panelBg: "#181825",
          cardBg: "rgba(24, 24, 37, 0.92)",
          border: "#45475a",
          grid: "rgba(205, 214, 244, 0.14)",
          text: "#cdd6f4",
          textSec: "#bac2de",
          muted: "#a6adc8",
          fdm: "#89b4fa",
          femTd: "#94e2d5",
          femEig: "#cba6f7",
          femEigDark: "rgba(203, 166, 247, 0.36)",
          kittel: "#fab387",
          accent: "#89b4fa",
          pos: "#a6e3a1",
          neg: "#f38ba8",
          holeFill: "#1e1e2e",
          holeStroke: "rgba(205, 214, 244, 0.55)",
          halo: "rgba(17, 17, 27, 0.88)",
          font: "system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif",
          mono: "ui-monospace, 'SFMono-Regular', Menlo, Consolas, monospace",
        }
      : {
          dark: false,
          bg: "#f4f6fb",
          panelBg: "#ffffff",
          cardBg: "rgba(255, 255, 255, 0.94)",
          border: "#bcc0cc",
          grid: "rgba(76, 79, 105, 0.14)",
          text: "#1e2030",
          textSec: "#4c4f69",
          muted: "#5c5f77",
          fdm: "#1e66f5",
          femTd: "#179299",
          femEig: "#8839ef",
          femEigDark: "rgba(136, 57, 239, 0.32)",
          kittel: "#fe640b",
          accent: "#1e66f5",
          pos: "#40a02b",
          neg: "#d20f39",
          holeFill: "#e6e9ef",
          holeStroke: "rgba(76, 79, 105, 0.55)",
          halo: "rgba(255, 255, 255, 0.92)",
          font: "system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif",
          mono: "ui-monospace, 'SFMono-Regular', Menlo, Consolas, monospace",
        };
  }

  function fmtNum(v, decimals = 2, unit = "") {
    if (v === null || v === undefined || !Number.isFinite(Number(v))) return "—";
    const num = Number(v);
    const cleaned = Math.abs(num) < Math.pow(10, -(decimals + 1)) ? 0 : num;
    const s = cleaned.toFixed(decimals).replace(/^-/, UNICODE_MINUS);
    return unit ? `${s}\u2009${unit}` : s;
  }

  function fmtSigned(v, decimals = 1, unit = "") {
    if (v === null || v === undefined || !Number.isFinite(Number(v))) return "—";
    const num = Number(v);
    const cleaned = Math.abs(num) < Math.pow(10, -(decimals + 1)) ? 0 : num;
    const prefix = cleaned > 0 ? "+" : cleaned < 0 ? UNICODE_MINUS : "";
    const s = prefix + Math.abs(cleaned).toFixed(decimals);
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

  function niceTicks(min, max, targetCount = 6) {
    if (!Number.isFinite(min) || !Number.isFinite(max) || max <= min) return [min];
    const span = max - min;
    const rough = span / Math.max(2, targetCount - 1);
    const mag = Math.pow(10, Math.floor(Math.log10(rough)));
    const norm = rough / mag;
    const nice = norm <= 1.5 ? 1 : norm <= 3 ? 2 : norm <= 7 ? 5 : 10;
    const step = nice * mag;
    const first = Math.ceil((min - step * 1e-6) / step) * step;
    const ticks = [];
    for (let v = first; v <= max + step * 1e-6 && ticks.length < 16; v += step) {
      ticks.push(Math.abs(v) < step * 1e-6 ? 0 : v);
    }
    return ticks.length >= 2 ? ticks : [min, 0.5 * (min + max), max];
  }

  // Perceptually uniform Inferno-inspired palette for spatial mode amplitude |m_z(x, y)|
  const INFERNO_STOPS = [
    [0.0, 12, 10, 32],
    [0.2, 66, 10, 104],
    [0.4, 147, 38, 103],
    [0.6, 221, 81, 58],
    [0.8, 252, 165, 10],
    [1.0, 252, 255, 164],
  ];

  function infernoRgb(t) {
    const c = Math.max(0, Math.min(1, Number.isFinite(t) ? t : 0));
    for (let i = 0; i < INFERNO_STOPS.length - 1; i += 1) {
      const a = INFERNO_STOPS[i];
      const b = INFERNO_STOPS[i + 1];
      if (c >= a[0] && c <= b[0]) {
        const u = (c - a[0]) / Math.max(1e-9, b[0] - a[0]);
        return [
          Math.round(a[1] + u * (b[1] - a[1])),
          Math.round(a[2] + u * (b[2] - a[2])),
          Math.round(a[3] + u * (b[3] - a[3])),
        ];
      }
    }
    const last = INFERNO_STOPS[INFERNO_STOPS.length - 1];
    return [last[1], last[2], last[3]];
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

  function resolveDataUrl(el) {
    const raw = el.dataset.src || "_static/data/mc-fmr-tutorial-data.json";
    if (/^https?:\/\//.test(raw) || raw.startsWith("/")) return raw;
    const contentRoot =
      document.documentElement.getAttribute("data-content_root") ||
      document.documentElement.dataset.contentRoot ||
      "../";
    const base = contentRoot.endsWith("/") ? contentRoot : `${contentRoot}/`;
    return new URL(base + raw.replace(/^\/+/, ""), window.location.href).href;
  }

  function loadData(url) {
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

  function interpSeries(xs, ys, targetX) {
    if (!xs || !ys || xs.length === 0) return NaN;
    if (targetX <= xs[0]) return ys[0];
    if (targetX >= xs[xs.length - 1]) return ys[ys.length - 1];
    let lo = 0;
    let hi = xs.length - 1;
    while (hi - lo > 1) {
      const mid = (lo + hi) >> 1;
      if (xs[mid] <= targetX) lo = mid;
      else hi = mid;
    }
    const span = xs[hi] - xs[lo];
    if (span <= 0) return ys[lo];
    const u = (targetX - xs[lo]) / span;
    return ys[lo] + u * (ys[hi] - ys[lo]);
  }

  function mountBenchmarkSuite(root, data) {
    const meta = data.meta || {};
    const spectra = data.spectra || {};
    const eigenmodes = Array.isArray(data.eigenmodes) ? data.eigenmodes : [];
    const matchedModes = Array.isArray(data.matched_modes) ? data.matched_modes : [];
    const spatialModes = Array.isArray(data.spatial_modes) ? data.spatial_modes : [];
    const performance = Array.isArray(data.performance) ? data.performance : [];

    const hasSpatial = spatialModes.length > 0;
    const fMinDefault = Number.isFinite(meta.f_min_ghz) ? meta.f_min_ghz : 0;
    const fMaxDefault = Number.isFinite(meta.f_max_ghz) ? meta.f_max_ghz : 20;

    // Pre-decode any spatial mode rasters once
    const decodedSpatial = spatialModes.map((sm) => ({
      ...sm,
      fdmBytes: sm.fdm_amp_u8_b64 ? decodeBase64Bytes(sm.fdm_amp_u8_b64) : null,
      femTdBytes: sm.fem_td_amp_u8_b64 ? decodeBase64Bytes(sm.fem_td_amp_u8_b64) : null,
      femEigBytes: sm.fem_eig_amp_u8_b64 ? decodeBase64Bytes(sm.fem_eig_amp_u8_b64) : null,
    }));

    const state = {
      tab: "spectra", // "spectra" | "shifts" | "spatial" | "perf"
      scale: "db", // "db" | "linear"
      showFdm: true,
      showFemTd: true,
      showFemEig: true,
      showDarkEig: true,
      showKittel: true,
      xMin: fMinDefault,
      xMax: fMaxDefault,
      dbFloor: -45,
      hoverX: null,
      hoverY: null,
      drag: null,
      selectedModeIdx: 0,
      shiftMetric: "mhz", // "mhz" | "pct"
    };

    root.innerHTML = "";

    const header = document.createElement("div");
    header.className = "fm-doc-fig__header";
    header.innerHTML = `
      <div class="fm-doc-fig__title-group">
        <span class="fm-doc-fig__title">${meta.title || "Cross-Solver Magnonic Crystal FMR Benchmark"}</span>
        <span class="fm-doc-fig__badge">Live FDM vs FEM-TD vs FEM k=0 Data</span>
      </div>
      <div class="fm-doc-fig__tabs" role="tablist" aria-label="Benchmark comparison views">
        <button type="button" class="fm-doc-fig__btn is-active" role="tab" aria-selected="true" data-tab="spectra">FMR Spectra &amp; Eigenmodes</button>
        <button type="button" class="fm-doc-fig__btn" role="tab" aria-selected="false" data-tab="shifts">Frequency Shifts Δf</button>
        ${hasSpatial ? `<button type="button" class="fm-doc-fig__btn" role="tab" aria-selected="false" data-tab="spatial">Spatial Mode Maps</button>` : ""}
        <button type="button" class="fm-doc-fig__btn" role="tab" aria-selected="false" data-tab="perf">Performance &amp; Mesh</button>
      </div>
    `;

    const controls = document.createElement("div");
    controls.className = "fm-doc-fig__controls";

    const stage = document.createElement("div");
    stage.className = "fm-doc-fig__stage";
    const canvas = document.createElement("canvas");
    canvas.className = "fm-doc-fig__canvas";
    canvas.setAttribute("role", "img");
    canvas.setAttribute(
      "aria-label",
      "Interactive comparison of FDM Time-Domain FFT, FEM Time-Domain FFT, and FEM k=0 Eigensolve ferromagnetic resonance modes",
    );
    stage.appendChild(canvas);

    const footer = document.createElement("div");
    footer.className = "fm-doc-fig__footer";
    const footerLeft = document.createElement("span");
    const footerRight = document.createElement("span");
    footer.appendChild(footerLeft);
    footer.appendChild(footerRight);

    const caption = document.createElement("p");
    caption.className = "fm-doc-fig__caption";
    caption.textContent =
      meta.caption ||
      "Interactive cross-solver comparison powered directly by the FDM Time-Domain, FEM Time-Domain, and FEM k = 0 Eigensolve runs documented in this tutorial. Hover to inspect frequencies and shifts, scroll to zoom, or switch tabs to compare spatial localization and runtime.";

    root.appendChild(header);
    root.appendChild(controls);
    root.appendChild(stage);
    root.appendChild(footer);
    root.appendChild(caption);

    function renderControls() {
      if (state.tab === "spectra") {
        controls.innerHTML = `
          <div class="fm-doc-fig__toolbar">
            <label class="fm-doc-fig__toggle"><input type="checkbox" data-opt="showFdm" ${state.showFdm ? "checked" : ""} /> FDM Time-Domain</label>
            <label class="fm-doc-fig__toggle"><input type="checkbox" data-opt="showFemTd" ${state.showFemTd ? "checked" : ""} /> FEM Time-Domain</label>
            <label class="fm-doc-fig__toggle"><input type="checkbox" data-opt="showFemEig" ${state.showFemEig ? "checked" : ""} /> FEM k=0 Eigensolve</label>
            <label class="fm-doc-fig__toggle"><input type="checkbox" data-opt="showDarkEig" ${state.showDarkEig ? "checked" : ""} /> Dark eigenmodes</label>
            ${Number.isFinite(meta.kittel_ghz) ? `<label class="fm-doc-fig__toggle"><input type="checkbox" data-opt="showKittel" ${state.showKittel ? "checked" : ""} /> Kittel (${fmtNum(meta.kittel_ghz, 2, "GHz")})</label>` : ""}
          </div>
          <div class="fm-doc-fig__toolbar">
            <button type="button" class="fm-doc-fig__btn ${state.scale === "db" ? "is-active" : ""}" data-scale="db">Log (dB)</button>
            <button type="button" class="fm-doc-fig__btn ${state.scale === "linear" ? "is-active" : ""}" data-scale="linear">Linear</button>
            <button type="button" class="fm-doc-fig__btn" data-zoom="active">Zoom 2–16 GHz</button>
            <button type="button" class="fm-doc-fig__btn" data-zoom="reset">Reset</button>
          </div>
        `;
        controls.querySelectorAll("[data-opt]").forEach((cb) => {
          cb.addEventListener("change", () => {
            state[cb.dataset.opt] = cb.checked;
            draw();
          });
        });
        controls.querySelectorAll("[data-scale]").forEach((btn) => {
          btn.addEventListener("click", () => {
            state.scale = btn.dataset.scale;
            renderControls();
            draw();
          });
        });
        controls.querySelectorAll("[data-zoom]").forEach((btn) => {
          btn.addEventListener("click", () => {
            if (btn.dataset.zoom === "active") {
              state.xMin = Math.max(fMinDefault, 2.0);
              state.xMax = Math.min(fMaxDefault, 16.0);
            } else {
              state.xMin = fMinDefault;
              state.xMax = fMaxDefault;
            }
            draw();
          });
        });
      } else if (state.tab === "shifts") {
        controls.innerHTML = `
          <div class="fm-doc-fig__toolbar">
            <span>Discrepancy metric:</span>
            <button type="button" class="fm-doc-fig__btn ${state.shiftMetric === "mhz" ? "is-active" : ""}" data-metric="mhz">Absolute Δf (MHz)</button>
            <button type="button" class="fm-doc-fig__btn ${state.shiftMetric === "pct" ? "is-active" : ""}" data-metric="pct">Relative Δf (%)</button>
          </div>
          <div class="fm-doc-fig__toolbar">
            <span>Separates <strong>solver error</strong> (FEM-TD − FEM-Eig) from <strong>discretization shift</strong> (FDM − FEM)</span>
          </div>
        `;
        controls.querySelectorAll("[data-metric]").forEach((btn) => {
          btn.addEventListener("click", () => {
            state.shiftMetric = btn.dataset.metric;
            renderControls();
            draw();
          });
        });
      } else if (state.tab === "spatial") {
        const modeButtons = decodedSpatial
          .map(
            (m, i) =>
              `<button type="button" class="fm-doc-fig__btn ${i === state.selectedModeIdx ? "is-active" : ""}" data-mode-idx="${i}">${m.label || m.id}</button>`,
          )
          .join("");
        controls.innerHTML = `
          <div class="fm-doc-fig__toolbar">
            <span>Mode:</span>
            ${modeButtons}
          </div>
          <div class="fm-doc-fig__toolbar">
            <span>Normalized |m̃_z(x, y)| · dashed circle marks R = ${meta.hole_radius_nm || 200} nm antidot</span>
          </div>
        `;
        controls.querySelectorAll("[data-mode-idx]").forEach((btn) => {
          btn.addEventListener("click", () => {
            state.selectedModeIdx = Number(btn.dataset.modeIdx);
            renderControls();
            draw();
          });
        });
      } else {
        controls.innerHTML = `
          <div class="fm-doc-fig__toolbar">
            <span>Wall-clock execution time (Relax vs Dynamics / Eigensolve) &amp; discretization DOF budget</span>
          </div>
          <div class="fm-doc-fig__toolbar">
            <span>${meta.geometry || "1000 × 1000 × 20 nm Permalloy Magnonic Crystal (1 layer in z)"}</span>
          </div>
        `;
      }
    }

    function drawSpectra(ctx, W, H, pal) {
      const pad = { l: 64, r: 24, t: 38, b: 48 };
      const pw = Math.max(120, W - pad.l - pad.r);
      const ph = Math.max(120, H - pad.t - pad.b);

      const xMin = state.xMin;
      const xMax = state.xMax;
      const yMin = state.scale === "db" ? state.dbFloor : 0;
      const yMax = state.scale === "db" ? 3 : 1.08;

      const xToPx = (f) => pad.l + ((f - xMin) / Math.max(1e-9, xMax - xMin)) * pw;
      const yToPx = (v) => pad.t + ph - ((v - yMin) / Math.max(1e-9, yMax - yMin)) * ph;

      // Plot area background
      ctx.fillStyle = pal.panelBg;
      ctx.fillRect(pad.l, pad.t, pw, ph);

      // Grid lines
      const xTicks = niceTicks(xMin, xMax, 8);
      const yTicks = state.scale === "db" ? [-40, -30, -20, -10, 0] : [0, 0.25, 0.5, 0.75, 1.0];

      ctx.strokeStyle = pal.grid;
      ctx.lineWidth = 1;
      for (const xt of xTicks) {
        const px = xToPx(xt);
        ctx.beginPath();
        ctx.moveTo(px, pad.t);
        ctx.lineTo(px, pad.t + ph);
        ctx.stroke();
      }
      for (const yt of yTicks) {
        if (yt < yMin || yt > yMax) continue;
        const py = yToPx(yt);
        ctx.beginPath();
        ctx.moveTo(pad.l, py);
        ctx.lineTo(pad.l + pw, py);
        ctx.stroke();
      }

      // Clip interior
      ctx.save();
      ctx.beginPath();
      ctx.rect(pad.l, pad.t, pw, ph);
      ctx.clip();

      // Kittel reference vertical line
      if (state.showKittel && Number.isFinite(meta.kittel_ghz)) {
        const kx = xToPx(meta.kittel_ghz);
        ctx.save();
        ctx.strokeStyle = pal.kittel;
        ctx.setLineDash([5, 4]);
        ctx.lineWidth = 1.5;
        ctx.beginPath();
        ctx.moveTo(kx, pad.t);
        ctx.lineTo(kx, pad.t + ph);
        ctx.stroke();
        ctx.setLineDash([]);
        ctx.fillStyle = pal.kittel;
        ctx.font = `600 11px ${pal.font}`;
        ctx.textAlign = "left";
        ctx.fillText(`Kittel ${fmtNum(meta.kittel_ghz, 2, "GHz")}`, kx + 5, pad.t + 16);
        ctx.restore();
      }

      // FEM k=0 Eigenmodes vertical stems
      if (state.showFemEig && eigenmodes.length > 0) {
        let lastLabelX = -1e9;
        for (const em of eigenmodes) {
          const active = em.fmr_active !== false;
          if (!active && !state.showDarkEig) continue;
          const ex = xToPx(em.freq_ghz);
          if (ex < pad.l - 10 || ex > pad.l + pw + 10) continue;
          ctx.save();
          ctx.strokeStyle = active ? pal.femEig : pal.femEigDark;
          ctx.lineWidth = active ? 1.8 : 1.1;
          if (!active) ctx.setLineDash([3, 3]);
          ctx.beginPath();
          ctx.moveTo(ex, pad.t + ph);
          ctx.lineTo(ex, active ? pad.t + 26 : pad.t + ph * 0.42);
          ctx.stroke();
          ctx.setLineDash([]);

          // Top marker diamond/circle
          const topY = active ? pad.t + 26 : pad.t + ph * 0.42;
          ctx.fillStyle = active ? pal.femEig : pal.femEigDark;
          ctx.beginPath();
          ctx.arc(ex, topY, active ? 3.8 : 2.6, 0, Math.PI * 2);
          ctx.fill();

          if (active && em.matched_mode_id && ex - lastLabelX >= 26) {
            ctx.font = `700 10px ${pal.mono}`;
            ctx.textAlign = "center";
            ctx.fillText(em.matched_mode_id, ex, topY - 8);
            lastLabelX = ex;
          }
          ctx.restore();
        }
      }

      // Helper to plot a spectrum line
      const drawCurve = (series, color, width, dash = []) => {
        if (!series || !Array.isArray(series.freq_ghz)) return;
        const freqs = series.freq_ghz;
        const vals = state.scale === "db" ? series.norm_db : series.norm_linear;
        if (!vals || vals.length !== freqs.length) return;
        ctx.save();
        ctx.strokeStyle = color;
        ctx.lineWidth = width;
        ctx.setLineDash(dash);
        ctx.beginPath();
        let started = false;
        for (let i = 0; i < freqs.length; i += 1) {
          const f = freqs[i];
          if (f < xMin - 1 || f > xMax + 1) continue;
          const v = Math.max(yMin, Math.min(yMax, vals[i]));
          const px = xToPx(f);
          const py = yToPx(v);
          if (!started) {
            ctx.moveTo(px, py);
            started = true;
          } else {
            ctx.lineTo(px, py);
          }
        }
        ctx.stroke();
        ctx.restore();
      };

      if (state.showFdm && spectra.fdm) {
        drawCurve(spectra.fdm, pal.fdm, 2.2);
      }
      if (state.showFemTd && spectra.fem_td) {
        drawCurve(spectra.fem_td, pal.femTd, 2.2);
      }

      // Hover crosshair
      let hoverInfo = null;
      if (
        state.hoverX !== null &&
        state.hoverX >= pad.l &&
        state.hoverX <= pad.l + pw &&
        state.hoverY >= pad.t &&
        state.hoverY <= pad.t + ph
      ) {
        const fHover = xMin + ((state.hoverX - pad.l) / pw) * (xMax - xMin);
        ctx.save();
        ctx.strokeStyle = pal.muted;
        ctx.lineWidth = 1;
        ctx.setLineDash([3, 3]);
        ctx.beginPath();
        ctx.moveTo(state.hoverX, pad.t);
        ctx.lineTo(state.hoverX, pad.t + ph);
        ctx.stroke();
        ctx.restore();

        const fdmVal =
          state.showFdm && spectra.fdm
            ? interpSeries(
                spectra.fdm.freq_ghz,
                state.scale === "db" ? spectra.fdm.norm_db : spectra.fdm.norm_linear,
                fHover,
              )
            : NaN;
        const femVal =
          state.showFemTd && spectra.fem_td
            ? interpSeries(
                spectra.fem_td.freq_ghz,
                state.scale === "db" ? spectra.fem_td.norm_db : spectra.fem_td.norm_linear,
                fHover,
              )
            : NaN;

        let nearestEig = null;
        let minDist = 0.45;
        for (const em of eigenmodes) {
          const d = Math.abs(em.freq_ghz - fHover);
          if (d < minDist) {
            minDist = d;
            nearestEig = em;
          }
        }
        hoverInfo = { fHover, fdmVal, femVal, nearestEig };

        // Draw floating tooltip card
        const unit = state.scale === "db" ? "dB" : "norm";
        const lines = [`f = ${fmtNum(fHover, 3, "GHz")}`];
        if (Number.isFinite(fdmVal)) lines.push(`FDM-TD: ${fmtNum(fdmVal, 2, unit)}`);
        if (Number.isFinite(femVal)) lines.push(`FEM-TD: ${fmtNum(femVal, 2, unit)}`);
        if (nearestEig) {
          lines.push(
            `Eig #${nearestEig.index}: ${fmtNum(nearestEig.freq_ghz, 3, "GHz")} (${nearestEig.fmr_active === false ? "dark" : "active"})`,
          );
          if (nearestEig.character) lines.push(nearestEig.character);
        }
        ctx.font = `500 11px ${pal.mono}`;
        const maxTw = Math.max(...lines.map((l) => ctx.measureText(l).width));
        const boxW = Math.min(280, maxTw + 20);
        const boxH = lines.length * 16 + 14;
        const bx = state.hoverX + 14 + boxW > pad.l + pw ? state.hoverX - boxW - 14 : state.hoverX + 14;
        const by = Math.max(pad.t + 8, Math.min(pad.t + ph - boxH - 8, state.hoverY - 12));
        drawRoundedCard(ctx, bx, by, boxW, boxH, pal.cardBg, pal.border, 6);
        ctx.fillStyle = pal.text;
        ctx.textAlign = "left";
        lines.forEach((line, idx) => {
          ctx.font = idx === 0 ? `700 11px ${pal.mono}` : `500 11px ${pal.mono}`;
          ctx.fillText(line, bx + 10, by + 18 + idx * 16);
        });
      }

      ctx.restore();

      // Border
      ctx.strokeStyle = pal.border;
      ctx.lineWidth = 1;
      ctx.strokeRect(pad.l, pad.t, pw, ph);

      // Axis ticks & labels
      ctx.fillStyle = pal.textSec;
      ctx.font = `500 11px ${pal.mono}`;
      ctx.textAlign = "center";
      for (const xt of xTicks) {
        const px = xToPx(xt);
        ctx.fillText(fmtNum(xt, xt % 1 === 0 ? 0 : 1), px, pad.t + ph + 16);
      }
      ctx.font = `600 12px ${pal.font}`;
      ctx.fillText("Frequency f (GHz)", pad.l + pw * 0.5, pad.t + ph + 36);

      ctx.textAlign = "right";
      ctx.font = `500 11px ${pal.mono}`;
      for (const yt of yTicks) {
        if (yt < yMin || yt > yMax) continue;
        ctx.fillText(state.scale === "db" ? `${yt}` : fmtNum(yt, 2), pad.l - 8, yToPx(yt) + 4);
      }
      ctx.save();
      ctx.translate(18, pad.t + ph * 0.5);
      ctx.rotate(-Math.PI / 2);
      ctx.textAlign = "center";
      ctx.font = `600 12px ${pal.font}`;
      ctx.fillText(
        state.scale === "db" ? "Normalized FMR Power PSD(f) (dB)" : "Normalized FMR Power PSD(f)",
        0,
        0,
      );
      ctx.restore();

      // Top inline legend
      const legendItems = [
        { label: "FDM Time-Domain FFT", color: pal.fdm, show: state.showFdm, type: "line" },
        { label: "FEM Time-Domain FFT", color: pal.femTd, show: state.showFemTd, type: "line" },
        { label: "FEM k=0 Eigenmodes (active)", color: pal.femEig, show: state.showFemEig, type: "stem" },
        { label: "Dark / odd eigenmodes", color: pal.femEigDark, show: state.showFemEig && state.showDarkEig, type: "dashed" },
      ].filter((it) => it.show);

      let lx = pad.l + 4;
      const ly = 20;
      ctx.font = `600 11px ${pal.font}`;
      ctx.textAlign = "left";
      for (const it of legendItems) {
        ctx.save();
        ctx.strokeStyle = it.color;
        ctx.fillStyle = it.color;
        ctx.lineWidth = 2.4;
        if (it.type === "dashed") ctx.setLineDash([3, 3]);
        ctx.beginPath();
        ctx.moveTo(lx, ly - 3);
        ctx.lineTo(lx + 16, ly - 3);
        ctx.stroke();
        if (it.type === "stem") {
          ctx.beginPath();
          ctx.arc(lx + 8, ly - 3, 3.2, 0, Math.PI * 2);
          ctx.fill();
        }
        ctx.restore();
        ctx.fillStyle = pal.text;
        ctx.fillText(it.label, lx + 21, ly);
        lx += 21 + ctx.measureText(it.label).width + 18;
      }

      if (hoverInfo) {
        footerLeft.textContent = `Cursor: f = ${fmtNum(hoverInfo.fHover, 3, "GHz")} · Scroll to zoom, drag to pan`;
      } else {
        footerLeft.textContent = `Showing f ∈ [${fmtNum(xMin, 1)}, ${fmtNum(xMax, 1)}] GHz · Scroll to zoom, drag horizontally to pan`;
      }
      footerRight.textContent = `${matchedModes.length} matched FMR modes · ${eigenmodes.length} FEM k=0 eigenmodes`;
    }

    function drawShifts(ctx, W, H, pal) {
      if (matchedModes.length === 0) {
        ctx.fillStyle = pal.muted;
        ctx.font = `500 13px ${pal.font}`;
        ctx.textAlign = "center";
        ctx.fillText("No matched FMR modes in dataset.", W * 0.5, H * 0.5);
        return;
      }

      const splitX = Math.round(W * 0.48);
      const padL = { l: 118, r: 16, t: 48, b: 44 };
      const padR = { l: 38, r: 24, t: 48, b: 44 };
      const pwL = Math.max(100, splitX - padL.l - padL.r);
      const pwR = Math.max(100, W - splitX - padR.l - padR.r);
      const ph = Math.max(120, H - padL.t - padL.b);

      const n = matchedModes.length;
      const rowH = ph / n;

      // Left panel: Absolute frequencies across the 3 solvers
      const allFreqs = matchedModes
        .flatMap((m) => [m.fdm_ghz, m.fem_td_ghz, m.fem_eig_ghz])
        .filter((v) => Number.isFinite(v));
      const fLo = Math.max(0, Math.floor(Math.min(...allFreqs) - 1));
      const fHi = Math.ceil(Math.max(...allFreqs) + 1);
      const xL = (v) => padL.l + ((v - fLo) / Math.max(1e-6, fHi - fLo)) * pwL;

      ctx.fillStyle = pal.panelBg;
      ctx.fillRect(padL.l, padL.t, pwL, ph);
      ctx.fillRect(splitX + padR.l, padR.t, pwR, ph);

      // Left grid
      const fTicks = niceTicks(fLo, fHi, 5);
      ctx.strokeStyle = pal.grid;
      ctx.lineWidth = 1;
      for (const ft of fTicks) {
        const px = xL(ft);
        ctx.beginPath();
        ctx.moveTo(px, padL.t);
        ctx.lineTo(px, padL.t + ph);
        ctx.stroke();
      }

      // Right panel: Signed delta-f bars (MHz or %)
      const getVal = (m, keyBase) =>
        state.shiftMetric === "mhz" ? m[`${keyBase}_mhz`] : m[`${keyBase}_pct`];

      const shiftVals = matchedModes
        .flatMap((m) => [
          getVal(m, "df_fem_td_vs_eig"),
          getVal(m, "df_fdm_vs_fem_td"),
          getVal(m, "df_fdm_vs_fem_eig"),
        ])
        .filter((v) => Number.isFinite(v));
      const maxAbs = Math.max(
        state.shiftMetric === "mhz" ? 50 : 1.0,
        ...shiftVals.map((v) => Math.abs(v)),
      ) * 1.18;
      const xR = (v) => splitX + padR.l + ((v + maxAbs) / (2 * maxAbs)) * pwR;

      const sTicks = niceTicks(-maxAbs, maxAbs, 5);
      for (const st of sTicks) {
        const px = xR(st);
        ctx.strokeStyle = Math.abs(st) < 1e-6 ? pal.border : pal.grid;
        ctx.lineWidth = Math.abs(st) < 1e-6 ? 1.5 : 1;
        ctx.beginPath();
        ctx.moveTo(px, padR.t);
        ctx.lineTo(px, padR.t + ph);
        ctx.stroke();
      }

      // Draw rows
      let hoveredRow = -1;
      if (state.hoverY !== null && state.hoverY >= padL.t && state.hoverY <= padL.t + ph) {
        hoveredRow = Math.min(n - 1, Math.max(0, Math.floor((state.hoverY - padL.t) / rowH)));
      }

      matchedModes.forEach((m, idx) => {
        const yc = padL.t + (idx + 0.5) * rowH;
        if (idx === hoveredRow) {
          ctx.fillStyle = pal.dark ? "rgba(137, 180, 250, 0.08)" : "rgba(30, 102, 245, 0.06)";
          ctx.fillRect(padL.l, padL.t + idx * rowH, pwL, rowH);
          ctx.fillRect(splitX + padR.l, padR.t + idx * rowH, pwR, rowH);
        }

        // Row label
        ctx.fillStyle = pal.text;
        ctx.font = `600 11px ${pal.font}`;
        ctx.textAlign = "right";
        ctx.fillText(m.label || m.id, padL.l - 10, yc + 4);

        // Left: horizontal span connector + markers
        const pts = [
          { v: m.fdm_ghz, color: pal.fdm, dy: -6 },
          { v: m.fem_td_ghz, color: pal.femTd, dy: 0 },
          { v: m.fem_eig_ghz, color: pal.femEig, dy: 6 },
        ].filter((p) => Number.isFinite(p.v));
        if (pts.length >= 2) {
          const minX = Math.min(...pts.map((p) => xL(p.v)));
          const maxX = Math.max(...pts.map((p) => xL(p.v)));
          ctx.strokeStyle = pal.muted;
          ctx.lineWidth = 1.4;
          ctx.beginPath();
          ctx.moveTo(minX, yc);
          ctx.lineTo(maxX, yc);
          ctx.stroke();
        }
        for (const p of pts) {
          ctx.fillStyle = p.color;
          ctx.beginPath();
          ctx.arc(xL(p.v), yc + p.dy * 0.45, 4.5, 0, Math.PI * 2);
          ctx.fill();
        }

        // Right: bars per row: (1) FEM-TD - FEM-Eig (solver), (2) FDM - FEM-Eig (or FDM - FEM-TD above eigensolve cutoff)
        const barH = Math.min(10, Math.max(5, rowH * 0.24));
        const hasEig = Number.isFinite(getVal(m, "df_fem_td_vs_eig"));
        const bars = hasEig
          ? [
              { v: getVal(m, "df_fem_td_vs_eig"), color: pal.femTd, yOff: -barH - 1.5 },
              { v: getVal(m, "df_fdm_vs_fem_eig"), color: pal.fdm, yOff: 1.5 },
            ]
          : [{ v: getVal(m, "df_fdm_vs_fem_td"), color: pal.kittel, yOff: -barH * 0.5 }];
        const zeroX = xR(0);
        for (const b of bars) {
          if (!Number.isFinite(b.v)) continue;
          const bx = xR(b.v);
          ctx.fillStyle = b.color;
          ctx.fillRect(Math.min(zeroX, bx), yc + b.yOff, Math.max(1.5, Math.abs(bx - zeroX)), barH);
        }
      });

      // Borders
      ctx.strokeStyle = pal.border;
      ctx.lineWidth = 1;
      ctx.strokeRect(padL.l, padL.t, pwL, ph);
      ctx.strokeRect(splitX + padR.l, padR.t, pwR, ph);

      // Axis ticks & titles
      ctx.fillStyle = pal.textSec;
      ctx.font = `500 11px ${pal.mono}`;
      ctx.textAlign = "center";
      for (const ft of fTicks) {
        ctx.fillText(fmtNum(ft, 0), xL(ft), padL.t + ph + 16);
      }
      ctx.font = `600 12px ${pal.font}`;
      ctx.fillText("Resonant Frequency f (GHz)", padL.l + pwL * 0.5, padL.t + ph + 35);
      ctx.fillText("A. Mode Frequency Alignment", padL.l + pwL * 0.5, 22);

      ctx.font = `500 11px ${pal.mono}`;
      for (const st of sTicks) {
        ctx.fillText(
          state.shiftMetric === "mhz" ? fmtSigned(st, 0) : fmtSigned(st, 1),
          xR(st),
          padR.t + ph + 16,
        );
      }
      ctx.font = `600 12px ${pal.font}`;
      ctx.fillText(
        state.shiftMetric === "mhz" ? "Frequency Shift Δf (MHz)" : "Relative Frequency Shift Δf (%)",
        splitX + padR.l + pwR * 0.5,
        padR.t + ph + 35,
      );
      ctx.fillText("B. Solver vs Discretization Shift (Ref: FEM k=0)", splitX + padR.l + pwR * 0.5, 22);

      // Legend line at top-left / top-right
      ctx.font = `600 10.5px ${pal.font}`;
      ctx.textAlign = "left";
      const drawDotLegend = (items, x0, y0) => {
        let cx = x0;
        for (const it of items) {
          ctx.fillStyle = it.color;
          ctx.beginPath();
          ctx.arc(cx + 4, y0 - 3, 4, 0, Math.PI * 2);
          ctx.fill();
          ctx.fillStyle = pal.textSec;
          ctx.fillText(it.label, cx + 12, y0);
          cx += 12 + ctx.measureText(it.label).width + 12;
        }
      };
      drawDotLegend(
        [
          { label: "FDM-TD", color: pal.fdm },
          { label: "FEM-TD", color: pal.femTd },
          { label: "FEM k=0", color: pal.femEig },
        ],
        padL.l + 4,
        37,
      );
      drawDotLegend(
        [
          { label: "FEM-TD − Eig", color: pal.femTd },
          { label: "FDM − Eig", color: pal.fdm },
          { label: "FDM − FEM-TD", color: pal.kittel },
        ],
        splitX + padR.l + 4,
        39,
      );

      if (hoveredRow >= 0) {
        const m = matchedModes[hoveredRow];
        footerLeft.textContent = `${m.label}: FDM ${fmtNum(m.fdm_ghz, 3, "GHz")} · FEM-TD ${fmtNum(m.fem_td_ghz, 3, "GHz")} · FEM-Eig ${fmtNum(m.fem_eig_ghz, 3, "GHz")}`;
        footerRight.textContent = `FEM-TD−Eig: ${fmtSigned(m.df_fem_td_vs_eig_mhz, 1, "MHz")} (${fmtSigned(m.df_fem_td_vs_eig_pct, 2, "%")}) · FDM−Eig: ${fmtSigned(m.df_fdm_vs_fem_eig_mhz, 1, "MHz")} (${fmtSigned(m.df_fdm_vs_fem_eig_pct, 2, "%")})`;
      } else {
        footerLeft.textContent = "Hover any mode row for exact pairwise shifts and localization character";
        footerRight.textContent = `${matchedModes.length} matched modes compared across all 3 solvers`;
      }
    }

    function drawSpatial(ctx, W, H, pal) {
      const mode = decodedSpatial[state.selectedModeIdx] || decodedSpatial[0];
      if (!mode) return;

      const panels = [
        { key: "fdm", title: "FDM Time-Domain FFT", shortLabel: "FDM-TD", freq: mode.fdm_ghz, bytes: mode.fdmBytes, color: pal.fdm },
        { key: "femTd", title: "FEM Time-Domain FFT", shortLabel: "FEM-TD", freq: mode.fem_td_ghz, bytes: mode.femTdBytes, color: pal.femTd },
        { key: "femEig", title: "FEM k=0 Eigensolve", shortLabel: "FEM-Eig", freq: mode.fem_eig_ghz, bytes: mode.femEigBytes, color: pal.femEig },
      ].filter((p) => p.bytes);

      const gap = 22;
      const topPad = 42;
      const botPad = 44;
      const sidePad = 24;
      const cbWidth = 54;
      const availW = W - sidePad * 2 - cbWidth - gap * Math.max(0, panels.length - 1);
      const sqSize = Math.max(110, Math.min(H - topPad - botPad, availW / Math.max(1, panels.length)));
      const totalRowW = panels.length * sqSize + Math.max(0, panels.length - 1) * gap;
      const startX = sidePad + Math.max(0, (W - sidePad * 2 - cbWidth - totalRowW) * 0.5);
      const startY = topPad + Math.max(0, (H - topPad - botPad - sqSize) * 0.5);

      const nx = mode.grid_nx || 100;
      const ny = mode.grid_ny || 100;
      const xMinNm = mode.x_min_nm ?? -500;
      const xMaxNm = mode.x_max_nm ?? 500;
      const yMinNm = mode.y_min_nm ?? -500;
      const yMaxNm = mode.y_max_nm ?? 500;
      const holeR = mode.hole_radius_nm ?? meta.hole_radius_nm ?? 200;

      // Determine normalized cursor position if hovering inside any panel
      let cursorFrac = null;
      if (state.hoverX !== null && state.hoverY !== null) {
        panels.forEach((p, idx) => {
          const px = startX + idx * (sqSize + gap);
          if (
            state.hoverX >= px &&
            state.hoverX <= px + sqSize &&
            state.hoverY >= startY &&
            state.hoverY <= startY + sqSize
          ) {
            cursorFrac = {
              u: (state.hoverX - px) / sqSize,
              v: 1 - (state.hoverY - startY) / sqSize,
            };
          }
        });
      }

      const offCanvas = document.createElement("canvas");
      offCanvas.width = nx;
      offCanvas.height = ny;
      const offCtx = offCanvas.getContext("2d");

      const readoutParts = [];
      panels.forEach((p, idx) => {
        const px = startX + idx * (sqSize + gap);
        const img = offCtx.createImageData(nx, ny);
        const holeR2 = holeR * holeR;

        for (let iy = 0; iy < ny; iy += 1) {
          const yNm = yMinNm + ((iy + 0.5) / ny) * (yMaxNm - yMinNm);
          const rowOut = ny - 1 - iy;
          for (let ix = 0; ix < nx; ix += 1) {
            const xNm = xMinNm + ((ix + 0.5) / nx) * (xMaxNm - xMinNm);
            const raw = p.bytes[iy * nx + ix];
            const dst = (rowOut * nx + ix) * 4;
            if (xNm * xNm + yNm * yNm < holeR2 * 0.99 || raw === 0) {
              if (xNm * xNm + yNm * yNm < holeR2) {
                img.data[dst] = pal.dark ? 30 : 230;
                img.data[dst + 1] = pal.dark ? 30 : 233;
                img.data[dst + 2] = pal.dark ? 46 : 239;
                img.data[dst + 3] = 255;
                continue;
              }
            }
            const [r, g, b] = infernoRgb(raw / 255);
            img.data[dst] = r;
            img.data[dst + 1] = g;
            img.data[dst + 2] = b;
            img.data[dst + 3] = 255;
          }
        }
        offCtx.putImageData(img, 0, 0);

        ctx.save();
        ctx.imageSmoothingEnabled = false;
        ctx.drawImage(offCanvas, px, startY, sqSize, sqSize);
        ctx.restore();

        // Antidot circle overlay
        const cx = px + ((0 - xMinNm) / (xMaxNm - xMinNm)) * sqSize;
        const cy = startY + (1 - (0 - yMinNm) / (yMaxNm - yMinNm)) * sqSize;
        const radPx = (holeR / (xMaxNm - xMinNm)) * sqSize;
        ctx.save();
        ctx.strokeStyle = pal.holeStroke;
        ctx.setLineDash([4, 3]);
        ctx.lineWidth = 1.25;
        ctx.beginPath();
        ctx.arc(cx, cy, radPx, 0, Math.PI * 2);
        ctx.stroke();
        ctx.restore();

        // Synchronized cursor crosshair
        if (cursorFrac) {
          const hx = px + cursorFrac.u * sqSize;
          const hy = startY + (1 - cursorFrac.v) * sqSize;
          ctx.save();
          ctx.strokeStyle = "#ffffff";
          ctx.lineWidth = 1;
          ctx.beginPath();
          ctx.moveTo(hx - 7, hy);
          ctx.lineTo(hx + 7, hy);
          ctx.moveTo(hx, hy - 7);
          ctx.lineTo(hx, hy + 7);
          ctx.stroke();
          ctx.restore();

          const ix = Math.min(nx - 1, Math.max(0, Math.floor(cursorFrac.u * nx)));
          const iy = Math.min(ny - 1, Math.max(0, Math.floor(cursorFrac.v * ny)));
          const val = p.bytes[iy * nx + ix] / 255;
          readoutParts.push(`${p.shortLabel}: ${fmtNum(val, 2)}`);
        }

        // Frame & header
        ctx.strokeStyle = pal.border;
        ctx.lineWidth = 1.2;
        ctx.strokeRect(px, startY, sqSize, sqSize);

        ctx.fillStyle = p.color;
        ctx.font = `700 12px ${pal.font}`;
        ctx.textAlign = "center";
        ctx.fillText(p.title, px + sqSize * 0.5, startY - 20);
        ctx.fillStyle = pal.textSec;
        ctx.font = `600 11px ${pal.mono}`;
        ctx.fillText(`f = ${fmtNum(p.freq, 3, "GHz")}`, px + sqSize * 0.5, startY - 6);

        // Axis ticks under panel
        ctx.fillStyle = pal.muted;
        ctx.font = `500 10px ${pal.mono}`;
        ctx.textAlign = "left";
        ctx.fillText(`${xMinNm} nm`, px, startY + sqSize + 15);
        ctx.textAlign = "center";
        ctx.fillText("x (B₀ → +x)", px + sqSize * 0.5, startY + sqSize + 15);
        ctx.textAlign = "right";
        ctx.fillText(`+${xMaxNm} nm`, px + sqSize, startY + sqSize + 15);
      });

      // Vertical colorbar on right
      const cbX = startX + totalRowW + 18;
      const cbW = 14;
      for (let py = 0; py < sqSize; py += 1) {
        const t = 1 - py / Math.max(1, sqSize - 1);
        const [r, g, b] = infernoRgb(t);
        ctx.fillStyle = `rgb(${r},${g},${b})`;
        ctx.fillRect(cbX, startY + py, cbW, 1.5);
      }
      ctx.strokeStyle = pal.border;
      ctx.strokeRect(cbX, startY, cbW, sqSize);
      ctx.fillStyle = pal.textSec;
      ctx.font = `500 10px ${pal.mono}`;
      ctx.textAlign = "left";
      ctx.fillText("1.0", cbX + cbW + 5, startY + 8);
      ctx.fillText("0.5", cbX + cbW + 5, startY + sqSize * 0.5 + 3);
      ctx.fillText("0.0", cbX + cbW + 5, startY + sqSize);

      if (cursorFrac) {
        const xNm = xMinNm + cursorFrac.u * (xMaxNm - xMinNm);
        const yNm = yMinNm + cursorFrac.v * (yMaxNm - yMinNm);
        const inHole = xNm * xNm + yNm * yNm < holeR * holeR;
        footerLeft.textContent = inHole
          ? `(x, y) = (${fmtNum(xNm, 0)}, ${fmtNum(yNm, 0)}) nm · vacuum hole (r < ${fmtNum(holeR, 0, "nm")})`
          : `(x, y) = (${fmtNum(xNm, 0)}, ${fmtNum(yNm, 0)}) nm · ${readoutParts.join(" · ")}`;
      } else {
        footerLeft.textContent = `${mode.label}: ${mode.character || "Hover any map to compare synchronized amplitude across solvers"}`;
      }
      footerRight.textContent = `Antidot 1000 × 1000 × 20 nm · 1-layer z`;
    }

    function drawPerf(ctx, W, H, pal) {
      if (performance.length === 0) {
        ctx.fillStyle = pal.muted;
        ctx.font = `500 13px ${pal.font}`;
        ctx.textAlign = "center";
        ctx.fillText("No performance benchmark data present.", W * 0.5, H * 0.5);
        return;
      }

      const pad = { l: 158, r: 215, t: 46, b: 50 };
      const pw = Math.max(140, W - pad.l - pad.r);
      const ph = Math.max(120, H - pad.t - pad.b);

      const totals = performance.map((p) => Number(p.total_s) || (Number(p.relax_s || 0) + Number(p.solve_s || 0)));
      const maxT = Math.max(1, ...totals) * 1.18;
      const xToPx = (t) => pad.l + (t / maxT) * pw;

      ctx.fillStyle = pal.panelBg;
      ctx.fillRect(pad.l, pad.t, pw, ph);

      const ticks = niceTicks(0, maxT, 6);
      ctx.strokeStyle = pal.grid;
      ctx.lineWidth = 1;
      for (const tk of ticks) {
        const px = xToPx(tk);
        ctx.beginPath();
        ctx.moveTo(px, pad.t);
        ctx.lineTo(px, pad.t + ph);
        ctx.stroke();
      }

      const rowH = ph / performance.length;
      const colors = [pal.fdm, pal.femTd, pal.femEig];

      performance.forEach((p, idx) => {
        const yc = pad.t + (idx + 0.5) * rowH;
        const barH = Math.min(28, rowH * 0.45);
        const relaxS = Number(p.relax_s) || 0;
        const solveS = Number(p.solve_s) || 0;
        const totalS = Number(p.total_s) || relaxS + solveS;

        // Labels on left
        ctx.fillStyle = pal.text;
        ctx.font = `700 12px ${pal.font}`;
        ctx.textAlign = "right";
        ctx.fillText(p.method, pad.l - 12, yc - 2);
        ctx.fillStyle = pal.muted;
        ctx.font = `500 10.5px ${pal.mono}`;
        ctx.fillText(p.device || "", pad.l - 12, yc + 13);

        // Relax segment (amber/kittel) + Main solve segment (solver color) + optional Prep/IO overhead
        const wRelax = xToPx(relaxS) - pad.l;
        const wSolve = xToPx(relaxS + solveS) - xToPx(relaxS);
        const overheadS = Math.max(0, totalS - relaxS - solveS);
        const wOverhead = overheadS > 0.5 ? xToPx(totalS) - xToPx(relaxS + solveS) : 0;

        ctx.fillStyle = pal.kittel;
        ctx.fillRect(pad.l, yc - barH * 0.5, Math.max(2, wRelax), barH);
        ctx.fillStyle = colors[idx % colors.length];
        ctx.fillRect(pad.l + wRelax, yc - barH * 0.5, Math.max(2, wSolve), barH);
        if (wOverhead > 1) {
          ctx.fillStyle = pal.dark ? "rgba(166, 173, 200, 0.35)" : "rgba(92, 95, 119, 0.28)";
          ctx.fillRect(pad.l + wRelax + wSolve, yc - barH * 0.5, wOverhead, barH);
        }

        // Value annotation on right of bar
        ctx.fillStyle = pal.text;
        ctx.font = `700 11px ${pal.mono}`;
        ctx.textAlign = "left";
        const detail =
          overheadS > 1.0
            ? `${fmtNum(relaxS, 1)}s relax + ${fmtNum(solveS, 1)}s solve`
            : `${fmtNum(relaxS, 1)}s + ${fmtNum(solveS, 1)}s`;
        ctx.fillText(
          `${fmtNum(totalS, 1, "s")} (${detail})`,
          pad.l + wRelax + wSolve + wOverhead + 8,
          yc - 1,
        );
        ctx.fillStyle = pal.muted;
        ctx.font = `500 10px ${pal.font}`;
        ctx.fillText(p.mesh_summary || "", pad.l + wRelax + wSolve + wOverhead + 8, yc + 13);
      });

      ctx.strokeStyle = pal.border;
      ctx.lineWidth = 1;
      ctx.strokeRect(pad.l, pad.t, pw, ph);

      ctx.fillStyle = pal.textSec;
      ctx.font = `500 11px ${pal.mono}`;
      ctx.textAlign = "center";
      for (const tk of ticks) {
        ctx.fillText(fmtNum(tk, tk < 10 ? 1 : 0, "s"), xToPx(tk), pad.t + ph + 18);
      }
      ctx.font = `600 12px ${pal.font}`;
      ctx.fillText("Wall-Clock Runtime (seconds)", pad.l + pw * 0.5, pad.t + ph + 38);

      // Legend at top
      const legendItems = [
        { label: "Relax", color: pal.kittel },
        { label: "FDM Run", color: pal.fdm },
        { label: "FEM Run", color: pal.femTd },
        { label: "FEM k=0 Eig", color: pal.femEig },
        { label: "Prep/I/O", color: pal.dark ? "rgba(166, 173, 200, 0.45)" : "rgba(92, 95, 119, 0.35)" },
      ];
      let lx = pad.l;
      ctx.font = `600 11px ${pal.font}`;
      ctx.textAlign = "left";
      for (const it of legendItems) {
        ctx.fillStyle = it.color;
        ctx.fillRect(lx, 18, 12, 10);
        ctx.fillStyle = pal.text;
        ctx.fillText(it.label, lx + 17, 27);
        lx += 17 + ctx.measureText(it.label).width + 16;
      }

      footerLeft.textContent = "Measured wall-clock timings from the documented Control Room / RTX 4080 SUPER workstation runs";
      footerRight.textContent = meta.bc_summary || "1-layer Permalloy magnonic crystal";
    }

    function draw() {
      const pal = themePalette();
      const cssW = Math.max(320, Math.floor(stage.clientWidth || 760));
      const cssH = state.tab === "spatial" ? 370 : state.tab === "perf" ? 290 : 390;
      const ctx = setupHiDpiCanvas(canvas, cssW, cssH);

      ctx.fillStyle = pal.bg;
      ctx.fillRect(0, 0, cssW, cssH);

      if (state.tab === "spectra") drawSpectra(ctx, cssW, cssH, pal);
      else if (state.tab === "shifts") drawShifts(ctx, cssW, cssH, pal);
      else if (state.tab === "spatial") drawSpatial(ctx, cssW, cssH, pal);
      else drawPerf(ctx, cssW, cssH, pal);
    }

    // Tab switching
    header.querySelectorAll("[data-tab]").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.tab = btn.dataset.tab;
        state.hoverX = null;
        state.hoverY = null;
        header.querySelectorAll("[data-tab]").forEach((b) => {
          const active = b === btn;
          b.classList.toggle("is-active", active);
          b.setAttribute("aria-selected", String(active));
        });
        renderControls();
        draw();
      });
    });

    // Pointer interaction (hover + pan/zoom on spectra)
    canvas.addEventListener("pointermove", (ev) => {
      const rect = canvas.getBoundingClientRect();
      const x = ev.clientX - rect.left;
      const y = ev.clientY - rect.top;
      if (state.drag && state.tab === "spectra") {
        const dx = x - state.drag.x0;
        const pw = Math.max(120, rect.width - 88);
        const span = state.drag.xMax0 - state.drag.xMin0;
        const df = -(dx / pw) * span;
        let nextMin = state.drag.xMin0 + df;
        let nextMax = state.drag.xMax0 + df;
        if (nextMin < fMinDefault) {
          nextMax += fMinDefault - nextMin;
          nextMin = fMinDefault;
        }
        if (nextMax > fMaxDefault) {
          nextMin -= nextMax - fMaxDefault;
          nextMax = fMaxDefault;
        }
        state.xMin = Math.max(fMinDefault, nextMin);
        state.xMax = Math.min(fMaxDefault, nextMax);
      }
      state.hoverX = x;
      state.hoverY = y;
      draw();
    });

    canvas.addEventListener("pointerdown", (ev) => {
      if (state.tab !== "spectra") return;
      const rect = canvas.getBoundingClientRect();
      state.drag = {
        x0: ev.clientX - rect.left,
        xMin0: state.xMin,
        xMax0: state.xMax,
      };
      canvas.setPointerCapture(ev.pointerId);
    });

    const endDrag = (ev) => {
      if (state.drag) {
        state.drag = null;
        if (canvas.hasPointerCapture(ev.pointerId)) {
          canvas.releasePointerCapture(ev.pointerId);
        }
      }
    };
    canvas.addEventListener("pointerup", endDrag);
    canvas.addEventListener("pointercancel", endDrag);
    canvas.addEventListener("pointerleave", () => {
      if (!state.drag) {
        state.hoverX = null;
        state.hoverY = null;
        draw();
      }
    });

    canvas.addEventListener(
      "wheel",
      (ev) => {
        if (state.tab !== "spectra") return;
        ev.preventDefault();
        const rect = canvas.getBoundingClientRect();
        const padL = 64;
        const pw = Math.max(120, rect.width - padL - 24);
        const frac = Math.max(0, Math.min(1, (ev.clientX - rect.left - padL) / pw));
        const anchor = state.xMin + frac * (state.xMax - state.xMin);
        const factor = ev.deltaY > 0 ? 1.18 : 1 / 1.18;
        const newSpan = Math.max(1.5, Math.min(fMaxDefault - fMinDefault, (state.xMax - state.xMin) * factor));
        let nextMin = anchor - frac * newSpan;
        let nextMax = anchor + (1 - frac) * newSpan;
        if (nextMin < fMinDefault) {
          nextMax = Math.min(fMaxDefault, nextMax + (fMinDefault - nextMin));
          nextMin = fMinDefault;
        }
        if (nextMax > fMaxDefault) {
          nextMin = Math.max(fMinDefault, nextMin - (nextMax - fMaxDefault));
          nextMax = fMaxDefault;
        }
        state.xMin = nextMin;
        state.xMax = nextMax;
        draw();
      },
      { passive: false },
    );

    renderControls();
    const ro = new ResizeObserver(draw);
    ro.observe(stage);
    draw();
    return draw;
  }

  function bootAllMcFmrFigures() {
    const nodes = Array.from(document.querySelectorAll("[data-fm-mc-fmr]"));
    if (nodes.length === 0) return;
    const redrawers = [];

    for (const el of nodes) {
      const kind = el.dataset.fmMcFmr;
      const url = resolveDataUrl(el);
      el.innerHTML = `<div class="fm-doc-fig__status">Loading Magnonic Crystal FMR benchmark dataset…</div>`;
      loadData(url)
        .then((data) => {
          let redraw = null;
          if (kind === "benchmark-suite") redraw = mountBenchmarkSuite(el, data);
          if (redraw) redrawers.push(redraw);
        })
        .catch((err) => {
          el.innerHTML = `<div class="fm-doc-fig__status">Interactive benchmark figure could not load dataset (${String(err)}).</div>`;
        });
    }

    const mo = new MutationObserver(() => {
      for (const fn of redrawers) fn();
    });
    mo.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme", "class"],
    });
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", bootAllMcFmrFigures, { once: true });
  } else {
    bootAllMcFmrFigures();
  }
})();
