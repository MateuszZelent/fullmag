/**
 * Self-contained interactive 2D-PBC Hysteresis & Supervisor figures for FullMag public docs.
 * Zero external CDN dependencies; tracks the shared FullMag documentation theme
 * via `window.fullmagFigurePalette()`.
 *
 * Mounts onto elements with `[data-fm-hysteresis]`:
 *   - `loop-explorer`: Interactive Easy / Hard / Overlay M(H) explorer comparing
 *     Supervisor Off, Auto (T=0 variational), PBC Realistic (Voronoi), and exact
 *     Stoner-Wohlfarth theory, with clickable/hoverable Supervisor event markers,
 *     zoom/pan, and live metrics summary.
 *   - `energy-timeline`: Synchronized per-term micromagnetic energy decomposition
 *     (E_tot, E_Z, E_ani, E_ex, E_demag), adaptive step size dH(i) + Supervisor
 *     decision timeline, and interactive 2D spatial magnetization texture map m(x, y).
 *   - `sw-landscape`: Live analytical Stoner-Wohlfarth free-energy landscape E(theta)
 *     and polar magnetization compass demonstrating zero-torque saddle lock-in along
 *     both the easy axis (|H| > H_K) and the hard axis (|H| < H_K).
 */
(() => {
  "use strict";

  const UNICODE_MINUS = "\u2212";
  const dataCache = new Map();

  function palette() {
    if (typeof window.fullmagFigurePalette === "function") {
      return window.fullmagFigurePalette();
    }
    const dark = document.documentElement.dataset.theme === "dark";
    return {
      dark,
      bg: dark ? "#11111b" : "#f4f6fb",
      panelBg: dark ? "#181825" : "#ffffff",
      cardBg: dark ? "rgba(24,24,37,0.94)" : "rgba(255,255,255,0.95)",
      border: dark ? "#45475a" : "#bcc0cc",
      grid: dark ? "rgba(205,214,244,0.14)" : "rgba(76,79,105,0.14)",
      text: dark ? "#cdd6f4" : "#1e2030",
      textSec: dark ? "#bac2de" : "#4c4f69",
      muted: dark ? "#a6adc8" : "#5c5f77",
      mauve: dark ? "#cba6f7" : "#6b38b5",
      teal: dark ? "#5ee0cc" : "#0e746c",
      sky: dark ? "#89dceb" : "#186c9c",
      peach: dark ? "#f0b86e" : "#c05600",
      red: dark ? "#f38ba8" : "#c42b3c",
      blue: dark ? "#89b4fa" : "#1e66f5",
      green: dark ? "#a6e3a1" : "#1d6f30",
      halo: dark ? "rgba(17,17,27,0.88)" : "rgba(255,255,255,0.92)",
      font: "system-ui, -apple-system, 'Segoe UI', sans-serif",
      mono: "ui-monospace, 'SFMono-Regular', Consolas, monospace",
    };
  }

  function fmt(v, digits = 2, unit = "") {
    if (v === null || v === undefined || !Number.isFinite(Number(v))) return "—";
    const num = Number(v);
    const cleaned = Math.abs(num) < Math.pow(10, -(digits + 2)) ? 0 : num;
    const s = cleaned.toFixed(digits).replace(/^-/, UNICODE_MINUS);
    return unit ? `${s}\u2009${unit}` : s;
  }

  function fmtSigned(v, digits = 2, unit = "") {
    if (v === null || v === undefined || !Number.isFinite(Number(v))) return "—";
    const num = Number(v);
    const cleaned = Math.abs(num) < Math.pow(10, -(digits + 2)) ? 0 : num;
    const prefix = cleaned > 0 ? "+" : cleaned < 0 ? UNICODE_MINUS : "";
    const s = prefix + Math.abs(cleaned).toFixed(digits);
    return unit ? `${s}\u2009${unit}` : s;
  }

  function fmtSci(v, digits = 2, unit = "") {
    if (v === null || v === undefined || !Number.isFinite(Number(v))) return "—";
    const num = Number(v);
    if (num === 0) return unit ? `0\u2009${unit}` : "0";
    const s = num.toExponential(digits).replace(/^-/, UNICODE_MINUS);
    return unit ? `${s}\u2009${unit}` : s;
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
    for (let v = first; v <= max + step * 1e-6 && ticks.length < 18; v += step) {
      ticks.push(Math.abs(v) < step * 1e-6 ? 0 : v);
    }
    return ticks.length >= 2 ? ticks : [min, 0.5 * (min + max), max];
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
    const raw = el.dataset.src || "_static/data/pbc-hysteresis-tutorial-data.json";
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
        fetch(url).then((res) => {
          if (!res.ok) throw new Error(`HTTP ${res.status} loading ${url}`);
          return res.json();
        }),
      );
    }
    return dataCache.get(url);
  }

  // Standard micromagnetic HSL color wheel for in-plane magnetization angle phi = atan2(my, mx)
  function angleToRgb(mx, my, mz) {
    const phi = Math.atan2(my, mx); // [-pi, pi]
    const h = (((phi * 180) / Math.PI) % 360 + 360) % 360;
    const s = 0.85;
    const l = Math.max(0.15, Math.min(0.85, 0.5 + 0.35 * (mz || 0)));
    const c = (1 - Math.abs(2 * l - 1)) * s;
    const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
    const m = l - c / 2;
    let r = 0, g = 0, b = 0;
    if (h < 60) [r, g, b] = [c, x, 0];
    else if (h < 120) [r, g, b] = [x, c, 0];
    else if (h < 180) [r, g, b] = [0, c, x];
    else if (h < 240) [r, g, b] = [0, x, c];
    else if (h < 300) [r, g, b] = [x, 0, c];
    else [r, g, b] = [c, 0, x];
    return [
      Math.round((r + m) * 255),
      Math.round((g + m) * 255),
      Math.round((b + m) * 255),
    ];
  }

  function eventColor(ev, pal) {
    const out = String(ev.outcome || "");
    const act = String(ev.action || "");
    if (out === "saddle_escaped") return pal.green;
    if (act === "thermal_kick_quench") return pal.peach;
    if (act === "rollback_and_shrink" || out === "step_shrunk") return pal.red;
    if (out === "minimum_certified") return pal.sky;
    if (act === "accelerate_step" || out === "step_grown") return pal.teal;
    if (out === "advisory") return pal.mauve;
    return pal.blue;
  }

  function eventShape(ev) {
    const out = String(ev.outcome || "");
    const act = String(ev.action || "");
    if (out === "saddle_escaped") return "diamond";
    if (act === "rollback_and_shrink" || out === "step_shrunk") return "triangle";
    if (out === "minimum_certified") return "circle";
    return "square";
  }

  function drawMarker(ctx, x, y, r, shape, fill, stroke) {
    ctx.save();
    ctx.fillStyle = fill;
    ctx.strokeStyle = stroke;
    ctx.lineWidth = 1.6;
    ctx.beginPath();
    if (shape === "diamond") {
      ctx.moveTo(x, y - r - 1);
      ctx.lineTo(x + r + 1, y);
      ctx.lineTo(x, y + r + 1);
      ctx.lineTo(x - r - 1, y);
      ctx.closePath();
    } else if (shape === "triangle") {
      ctx.moveTo(x, y - r - 1);
      ctx.lineTo(x + r + 1, y + r);
      ctx.lineTo(x - r - 1, y + r);
      ctx.closePath();
    } else if (shape === "square") {
      ctx.rect(x - r, y - r, 2 * r, 2 * r);
    } else {
      ctx.arc(x, y, r, 0, Math.PI * 2);
    }
    ctx.fill();
    ctx.stroke();
    ctx.restore();
  }

  // =========================================================================
  // FIGURE 1: Interactive Easy / Hard / Overlay M(H) Loop Explorer
  // =========================================================================
  function mountLoopExplorer(el, data) {
    const Hk = Number(data.meta?.hk_mT ?? 100.0);
    const hMaxDefault = Number(data.meta?.field_max_mT ?? 160.0);

    const state = {
      view: "easy", // "easy" | "hard" | "overlay"
      showOff: true,
      showAuto: true,
      showRealistic: true,
      showTheory: true,
      showEvents: true,
      showTransverse: false,
      xMin: -hMaxDefault - 10,
      xMax: hMaxDefault + 10,
      yMin: -1.18,
      yMax: 1.18,
      hoverPt: null,
      drag: null,
    };

    el.innerHTML = "";
    const header = document.createElement("div");
    header.className = "fm-doc-fig__header";
    header.innerHTML = `
      <div class="fm-doc-fig__title-group">
        <h4 class="fm-doc-fig__title">Interactive Figure 1 — 2D-PBC Easy &amp; Hard Axis M(H) Loop Explorer</h4>
        <span class="fm-doc-fig__badge">RTX 4080 SUPER · FP64 · 2D PBC</span>
      </div>
      <div class="fm-doc-fig__tabs" role="tablist">
        <button type="button" class="fm-doc-fig__btn is-active" data-view="easy" aria-pressed="true">Easy Axis (H ∥ x)</button>
        <button type="button" class="fm-doc-fig__btn" data-view="hard" aria-pressed="false">Hard Axis (H ∥ y)</button>
        <button type="button" class="fm-doc-fig__btn" data-view="overlay" aria-pressed="false">Easy vs Hard Overlay</button>
      </div>
    `;
    el.appendChild(header);

    const controls = document.createElement("div");
    controls.className = "fm-doc-fig__controls";
    controls.innerHTML = `
      <div class="fm-doc-fig__toolbar">
        <label class="fm-doc-fig__toggle"><input type="checkbox" data-toggle="showOff" checked /> Supervisor Off (locked)</label>
        <label class="fm-doc-fig__toggle"><input type="checkbox" data-toggle="showAuto" checked /> Supervisor Auto (T = 0)</label>
        <label class="fm-doc-fig__toggle"><input type="checkbox" data-toggle="showRealistic" checked /> PBC Realistic (Voronoi)</label>
        <label class="fm-doc-fig__toggle"><input type="checkbox" data-toggle="showTheory" checked /> Stoner–Wohlfarth Theory</label>
        <label class="fm-doc-fig__toggle"><input type="checkbox" data-toggle="showEvents" checked /> Supervisor Events</label>
        <label class="fm-doc-fig__toggle"><input type="checkbox" data-toggle="showTransverse" /> Transverse ⟨m⊥⟩</label>
      </div>
      <div class="fm-doc-fig__toolbar">
        <button type="button" class="fm-doc-fig__btn" data-action="zoom-switch">Zoom H_K (±100 mT)</button>
        <button type="button" class="fm-doc-fig__btn" data-action="reset">Reset View</button>
      </div>
    `;
    el.appendChild(controls);

    const stage = document.createElement("div");
    stage.className = "fm-doc-fig__stage";
    const canvas = document.createElement("canvas");
    canvas.className = "fm-doc-fig__canvas";
    canvas.style.height = "430px";
    stage.appendChild(canvas);
    el.appendChild(stage);

    const footer = document.createElement("div");
    footer.className = "fm-doc-fig__footer";
    el.appendChild(footer);

    const caption = document.createElement("p");
    caption.className = "fm-doc-fig__caption";
    caption.innerHTML =
      "Scroll to zoom, drag to pan, and hover any simulated field point or diamond/triangle Supervisor event marker for exact magnetization components and per-term energies. Compare how <strong>Supervisor = Off</strong> stays trapped on both the easy-axis anti-aligned saddle and the hard-axis unloading saddle, while <strong>Supervisor = Auto</strong> recovers exact analytical Stoner–Wohlfarth reversal (<em>μ₀H<sub>K</sub></em> = 100.0 mT) and <strong>PBC Realistic</strong> reveals polycrystalline Voronoi nucleation.";
    el.appendChild(caption);

    function activeSeries(pal) {
      const runs = data.runs || {};
      const list = [];
      if (state.view === "easy") {
        if (state.showOff && runs.pbc_easy_off)
          list.push({ id: "pbc_easy_off", label: "Easy · Supervisor Off (locked)", run: runs.pbc_easy_off, color: pal.red, dash: [7, 4], width: 2.3, showMarkers: false });
        if (state.showAuto && runs.pbc_easy_auto)
          list.push({ id: "pbc_easy_auto", label: "Easy · Supervisor Auto (T=0)", run: runs.pbc_easy_auto, color: pal.blue, dash: [], width: 2.6, showMarkers: true });
        if (state.showRealistic && runs.pbc_easy_pbc_realistic)
          list.push({ id: "pbc_easy_pbc_realistic", label: "Easy · PBC Realistic (Voronoi)", run: runs.pbc_easy_pbc_realistic, color: pal.teal, dash: [], width: 2.2, showMarkers: true });
      } else if (state.view === "hard") {
        if (state.showOff && runs.pbc_hard_off)
          list.push({ id: "pbc_hard_off", label: "Hard · Supervisor Off (locked)", run: runs.pbc_hard_off, color: pal.red, dash: [7, 4], width: 2.3, showMarkers: false });
        if (state.showAuto && runs.pbc_hard_auto)
          list.push({ id: "pbc_hard_auto", label: "Hard · Supervisor Auto (T=0)", run: runs.pbc_hard_auto, color: pal.blue, dash: [], width: 2.6, showMarkers: true });
        if (state.showRealistic && runs.pbc_hard_pbc_realistic)
          list.push({ id: "pbc_hard_pbc_realistic", label: "Hard · PBC Realistic (Voronoi)", run: runs.pbc_hard_pbc_realistic, color: pal.teal, dash: [], width: 2.2, showMarkers: true });
      } else {
        if (state.showAuto && runs.pbc_easy_auto)
          list.push({ id: "pbc_easy_auto", label: "Easy · Auto (H ∥ x)", run: runs.pbc_easy_auto, color: pal.blue, dash: [], width: 2.6, showMarkers: true });
        if (state.showRealistic && runs.pbc_easy_pbc_realistic)
          list.push({ id: "pbc_easy_pbc_realistic", label: "Easy · PBC Realistic", run: runs.pbc_easy_pbc_realistic, color: pal.sky, dash: [5, 3], width: 2.0, showMarkers: false });
        if (state.showAuto && runs.pbc_hard_auto)
          list.push({ id: "pbc_hard_auto", label: "Hard · Auto (H ∥ y)", run: runs.pbc_hard_auto, color: pal.peach, dash: [], width: 2.6, showMarkers: true });
        if (state.showRealistic && runs.pbc_hard_pbc_realistic)
          list.push({ id: "pbc_hard_pbc_realistic", label: "Hard · PBC Realistic", run: runs.pbc_hard_pbc_realistic, color: pal.teal, dash: [5, 3], width: 2.0, showMarkers: false });
      }
      return list;
    }

    function updateFooter() {
      const runs = data.runs || {};
      const keyAuto = state.view === "hard" ? "pbc_hard_auto" : "pbc_easy_auto";
      const keyOff = state.view === "hard" ? "pbc_hard_off" : "pbc_easy_off";
      const keyReal = state.view === "hard" ? "pbc_hard_pbc_realistic" : "pbc_easy_pbc_realistic";
      const rOff = runs[keyOff];
      const rAuto = runs[keyAuto];
      const rReal = runs[keyReal];
      const hcStr = (r) => {
        if (!r) return "—";
        const hc = r.metrics?.hc_avg_mT;
        return hc === null || hc === undefined ? "locked (none)" : `${fmt(hc, 2, "mT")}`;
      };
      const mrStr = (r) => {
        if (!r) return "—";
        const mr = r.metrics?.mr_abs;
        return mr === null || mr === undefined ? "—" : fmt(mr, 3);
      };
      footer.innerHTML = `
        <span><strong>Theory μ₀H<sub>K</sub>:</strong> ${fmt(Hk, 1, "mT")}</span>
        <span><strong>Off H<sub>c</sub>:</strong> ${hcStr(rOff)}</span>
        <span><strong>Auto H<sub>c</sub> / |M<sub>r</sub>|:</strong> ${hcStr(rAuto)} / ${mrStr(rAuto)} (${rAuto?.points?.length ?? 0} pts, ${fmt(rAuto?.wall_s, 1, "s")})</span>
        <span><strong>PBC Realistic H<sub>c</sub> / |M<sub>r</sub>|:</strong> ${hcStr(rReal)} / ${mrStr(rReal)}</span>
        <span><strong>Zero-Rebuild:</strong> create=1 · step_alloc=0 · fft_rebuild=0</span>
      `;
    }

    let hitPoints = [];

    function draw() {
      const pal = palette();
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const cssW = Math.max(320, stage.clientWidth || 760);
      const cssH = 430;
      canvas.width = Math.round(cssW * dpr);
      canvas.height = Math.round(cssH * dpr);
      canvas.style.width = `${cssW}px`;
      canvas.style.height = `${cssH}px`;
      const ctx = canvas.getContext("2d");
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

      ctx.fillStyle = pal.bg;
      ctx.fillRect(0, 0, cssW, cssH);

      const padL = 62, padR = 22, padT = 22, padB = 46;
      const pw = Math.max(120, cssW - padL - padR);
      const ph = Math.max(120, cssH - padT - padB);
      const sx = (x) => padL + ((x - state.xMin) / (state.xMax - state.xMin)) * pw;
      const sy = (y) => padT + ((state.yMax - y) / (state.yMax - state.yMin)) * ph;

      // Plot card background
      ctx.fillStyle = pal.panelBg;
      ctx.fillRect(padL, padT, pw, ph);

      // Grid lines
      const xTicks = niceTicks(state.xMin, state.xMax, 8);
      const yTicks = niceTicks(state.yMin, state.yMax, 6);
      ctx.strokeStyle = pal.grid;
      ctx.lineWidth = 1;
      for (const tx of xTicks) {
        const px = sx(tx);
        ctx.beginPath();
        ctx.moveTo(px, padT);
        ctx.lineTo(px, padT + ph);
        ctx.stroke();
      }
      for (const ty of yTicks) {
        const py = sy(ty);
        ctx.beginPath();
        ctx.moveTo(padL, py);
        ctx.lineTo(padL + pw, py);
        ctx.stroke();
      }

      // Zero axes & +/- H_K guide lines
      ctx.save();
      ctx.beginPath();
      ctx.rect(padL, padT, pw, ph);
      ctx.clip();

      ctx.strokeStyle = pal.border;
      ctx.lineWidth = 1.2;
      if (state.xMin <= 0 && state.xMax >= 0) {
        ctx.beginPath();
        ctx.moveTo(sx(0), padT);
        ctx.lineTo(sx(0), padT + ph);
        ctx.stroke();
      }
      if (state.yMin <= 0 && state.yMax >= 0) {
        ctx.beginPath();
        ctx.moveTo(padL, sy(0));
        ctx.lineTo(padL + pw, sy(0));
        ctx.stroke();
      }

      // +/- H_K vertical reference markers
      ctx.strokeStyle = pal.mauve;
      ctx.globalAlpha = 0.45;
      ctx.setLineDash([3, 4]);
      for (const hkSign of [-Hk, Hk]) {
        const px = sx(hkSign);
        ctx.beginPath();
        ctx.moveTo(px, padT);
        ctx.lineTo(px, padT + ph);
        ctx.stroke();
      }
      ctx.setLineDash([]);
      ctx.globalAlpha = 1;

      // Exact Analytical Stoner-Wohlfarth Theory overlay
      if (state.showTheory) {
        ctx.save();
        ctx.strokeStyle = pal.mauve;
        ctx.lineWidth = 1.8;
        ctx.setLineDash([3, 3]);
        if (state.view === "easy" || state.view === "overlay") {
          ctx.beginPath();
          ctx.moveTo(sx(hMaxDefault), sy(1));
          ctx.lineTo(sx(-Hk), sy(1));
          ctx.lineTo(sx(-Hk), sy(-1));
          ctx.lineTo(sx(-hMaxDefault), sy(-1));
          ctx.lineTo(sx(Hk), sy(-1));
          ctx.lineTo(sx(Hk), sy(1));
          ctx.lineTo(sx(hMaxDefault), sy(1));
          ctx.stroke();
        }
        if (state.view === "hard" || state.view === "overlay") {
          ctx.beginPath();
          ctx.moveTo(sx(-hMaxDefault), sy(-1));
          ctx.lineTo(sx(-Hk), sy(-1));
          ctx.lineTo(sx(Hk), sy(1));
          ctx.lineTo(sx(hMaxDefault), sy(1));
          ctx.stroke();
        }
        ctx.restore();
      }

      hitPoints = [];
      const series = activeSeries(pal);

      // Draw each curve
      for (const s of series) {
        const pts = s.run.points || [];
        if (pts.length === 0) continue;

        ctx.save();
        ctx.strokeStyle = s.color;
        ctx.lineWidth = s.width;
        ctx.setLineDash(s.dash);
        ctx.lineJoin = "round";
        ctx.beginPath();
        pts.forEach((p, idx) => {
          const px = sx(p.h);
          const py = sy(p.m_par);
          if (idx === 0) ctx.moveTo(px, py);
          else ctx.lineTo(px, py);
        });
        ctx.stroke();
        ctx.setLineDash([]);

        // Optional transverse component
        if (state.showTransverse) {
          ctx.strokeStyle = s.color;
          ctx.globalAlpha = 0.45;
          ctx.lineWidth = 1.4;
          ctx.setLineDash([2, 3]);
          ctx.beginPath();
          pts.forEach((p, idx) => {
            const mPerp = s.id.includes("hard") ? p.mx : p.my;
            const px = sx(p.h);
            const py = sy(mPerp);
            if (idx === 0) ctx.moveTo(px, py);
            else ctx.lineTo(px, py);
          });
          ctx.stroke();
          ctx.setLineDash([]);
          ctx.globalAlpha = 1;
        }

        // Data points (subtle circles)
        ctx.fillStyle = s.color;
        for (const p of pts) {
          const px = sx(p.h);
          const py = sy(p.m_par);
          ctx.beginPath();
          ctx.arc(px, py, 2.5, 0, Math.PI * 2);
          ctx.fill();
          hitPoints.push({ px, py, kind: "point", series: s, point: p });
        }

        // Supervisor event markers
        if (state.showEvents && s.showMarkers && Array.isArray(s.run.events)) {
          const interesting = s.run.events.filter((ev) =>
            ["saddle_escaped", "minimum_certified", "step_shrunk", "rejected"].includes(ev.outcome) ||
            ["rollback_and_shrink", "thermal_kick_quench"].includes(ev.action),
          );
          for (const ev of interesting) {
            // Find closest accepted point on matching branch
            let best = pts[0];
            let bestDist = Infinity;
            for (const p of pts) {
              const branchMatch = !ev.branch_id || !p.branch || ev.branch_id === p.branch;
              const d = Math.abs(p.h - ev.field_mT) + (branchMatch ? 0 : 500);
              if (d < bestDist) {
                bestDist = d;
                best = p;
              }
            }
            if (!best) continue;
            const px = sx(ev.field_mT);
            const py = sy(best.m_par);
            const c = eventColor(ev, pal);
            drawMarker(ctx, px, py, 5.2, eventShape(ev), c, pal.halo);
            hitPoints.push({ px, py, kind: "event", series: s, point: best, event: ev });
          }
        }
        ctx.restore();
      }

      // Hover crosshair & highlight
      if (state.hoverPt) {
        const h = state.hoverPt;
        ctx.save();
        ctx.strokeStyle = pal.muted;
        ctx.setLineDash([3, 3]);
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(h.px, padT);
        ctx.lineTo(h.px, padT + ph);
        ctx.moveTo(padL, h.py);
        ctx.lineTo(padL + pw, h.py);
        ctx.stroke();
        ctx.setLineDash([]);
        ctx.fillStyle = h.kind === "event" ? eventColor(h.event, pal) : h.series.color;
        ctx.strokeStyle = pal.halo;
        ctx.lineWidth = 2.2;
        ctx.beginPath();
        ctx.arc(h.px, h.py, 6.2, 0, Math.PI * 2);
        ctx.fill();
        ctx.stroke();
        ctx.restore();
      }

      ctx.restore(); // end clip

      // Plot border
      ctx.strokeStyle = pal.border;
      ctx.lineWidth = 1;
      ctx.strokeRect(padL, padT, pw, ph);

      // Axis labels & ticks
      ctx.fillStyle = pal.textSec;
      ctx.font = `11px ${pal.mono}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "top";
      for (const tx of xTicks) {
        const px = sx(tx);
        if (px < padL - 2 || px > padL + pw + 2) continue;
        ctx.fillText(fmt(tx, 0), px, padT + ph + 6);
      }
      ctx.textAlign = "right";
      ctx.textBaseline = "middle";
      for (const ty of yTicks) {
        const py = sy(ty);
        if (py < padT - 2 || py > padT + ph + 2) continue;
        ctx.fillText(fmt(ty, 1), padL - 8, py);
      }

      ctx.fillStyle = pal.text;
      ctx.font = `600 12px ${pal.font}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "bottom";
      const axisTitle =
        state.view === "hard"
          ? "Applied Hard-Axis Field μ₀H_y (mT)"
          : state.view === "easy"
            ? "Applied Easy-Axis Field μ₀H_x (mT)"
            : "Applied Field μ₀H (mT)";
      ctx.fillText(axisTitle, padL + pw / 2, cssH - 6);

      ctx.save();
      ctx.translate(16, padT + ph / 2);
      ctx.rotate(-Math.PI / 2);
      ctx.textAlign = "center";
      ctx.textBaseline = "top";
      ctx.fillText("Projected Magnetization ⟨m∥⟩ = ⟨m⟩ · u_H", 0, 0);
      ctx.restore();

      // Legend card top-left
      const legendItems = series.map((s) => ({ label: s.label, color: s.color, dash: s.dash }));
      if (state.showTheory) {
        legendItems.push({ label: `Stoner–Wohlfarth Theory (±${fmt(Hk, 0)} mT)`, color: pal.mauve, dash: [3, 3] });
      }
      if (legendItems.length > 0) {
        const lw = 244;
        const lh = 14 + legendItems.length * 18;
        const lx = padL + 10;
        const ly = padT + 10;
        drawRoundedCard(ctx, lx, ly, lw, lh, pal.cardBg, pal.border, 6);
        ctx.font = `11px ${pal.font}`;
        ctx.textAlign = "left";
        ctx.textBaseline = "middle";
        legendItems.forEach((item, i) => {
          const y = ly + 16 + i * 18;
          ctx.save();
          ctx.strokeStyle = item.color;
          ctx.lineWidth = 2.4;
          ctx.setLineDash(item.dash);
          ctx.beginPath();
          ctx.moveTo(lx + 10, y);
          ctx.lineTo(lx + 30, y);
          ctx.stroke();
          ctx.restore();
          ctx.fillStyle = pal.text;
          ctx.fillText(item.label, lx + 37, y);
        });
      }

      // Hover tooltip card
      if (state.hoverPt) {
        const h = state.hoverPt;
        const p = h.point;
        const lines = [];
        if (h.kind === "event") {
          const ev = h.event;
          lines.push(`Supervisor · ${ev.action} (${ev.outcome})`);
          lines.push(`H = ${fmtSigned(ev.field_mT, 3, "mT")} · ${ev.branch_id || ""}`);
          if (ev.delta_e_tot_j !== null && ev.delta_e_tot_j !== undefined) {
            lines.push(`ΔE_tot = ${fmtSci(ev.delta_e_tot_j, 2, "J")}`);
          }
          if (ev.step_after !== null && ev.step_after !== undefined) {
            lines.push(`ΔH: ${fmt(ev.step_before, 2)} → ${fmt(ev.step_after, 2, "mT")}`);
          }
        } else {
          lines.push(`${h.series.label}`);
          lines.push(`H = ${fmtSigned(p.h, 3, "mT")} (${p.branch || ""})`);
          lines.push(`m∥ = ${fmtSigned(p.m_par, 4)}  (m_x=${fmtSigned(p.mx, 3)}, m_y=${fmtSigned(p.my, 3)})`);
          if (Number.isFinite(p.e_tot_aJ)) {
            lines.push(`E_tot=${fmt(p.e_tot_aJ, 2)} aJ · E_ani=${fmt(p.e_ani_aJ, 2)} aJ · E_Z=${fmt(p.e_z_aJ, 2)} aJ`);
          }
        }
        ctx.font = `11px ${pal.mono}`;
        const tw = Math.max(...lines.map((l) => ctx.measureText(l).width)) + 20;
        const th = 14 + lines.length * 16;
        let tx = h.px + 14;
        let ty = h.py - th - 10;
        if (tx + tw > padL + pw - 6) tx = h.px - tw - 14;
        if (ty < padT + 6) ty = h.py + 14;
        drawRoundedCard(ctx, tx, ty, tw, th, pal.cardBg, pal.border, 6);
        ctx.textAlign = "left";
        ctx.textBaseline = "top";
        lines.forEach((line, idx) => {
          ctx.fillStyle = idx === 0 ? pal.text : pal.textSec;
          ctx.font = idx === 0 ? `600 11px ${pal.font}` : `11px ${pal.mono}`;
          ctx.fillText(line, tx + 10, ty + 8 + idx * 16);
        });
      }
    }

    // Event listeners
    header.querySelectorAll("[data-view]").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.view = btn.dataset.view;
        header.querySelectorAll("[data-view]").forEach((b) => {
          const active = b.dataset.view === state.view;
          b.classList.toggle("is-active", active);
          b.setAttribute("aria-pressed", String(active));
        });
        state.hoverPt = null;
        updateFooter();
        draw();
      });
    });

    controls.querySelectorAll("input[data-toggle]").forEach((chk) => {
      chk.addEventListener("change", () => {
        state[chk.dataset.toggle] = chk.checked;
        state.hoverPt = null;
        draw();
      });
    });

    controls.querySelector("[data-action='reset']").addEventListener("click", () => {
      state.xMin = -hMaxDefault - 10;
      state.xMax = hMaxDefault + 10;
      state.yMin = -1.18;
      state.yMax = 1.18;
      draw();
    });

    controls.querySelector("[data-action='zoom-switch']").addEventListener("click", () => {
      if (state.view === "hard") {
        state.xMin = -125;
        state.xMax = 125;
      } else {
        state.xMin = -125;
        state.xMax = -75;
      }
      state.yMin = -1.12;
      state.yMax = 1.12;
      draw();
    });

    canvas.addEventListener("pointerdown", (ev) => {
      canvas.setPointerCapture(ev.pointerId);
      state.drag = {
        x0: ev.clientX,
        y0: ev.clientY,
        xMin: state.xMin,
        xMax: state.xMax,
        yMin: state.yMin,
        yMax: state.yMax,
      };
    });

    canvas.addEventListener("pointermove", (ev) => {
      const rect = canvas.getBoundingClientRect();
      const mx = ev.clientX - rect.left;
      const my = ev.clientY - rect.top;
      if (state.drag) {
        const pw = Math.max(120, rect.width - 84);
        const ph = Math.max(120, rect.height - 68);
        const dx = ((ev.clientX - state.drag.x0) / pw) * (state.drag.xMax - state.drag.xMin);
        const dy = ((ev.clientY - state.drag.y0) / ph) * (state.drag.yMax - state.drag.yMin);
        state.xMin = state.drag.xMin - dx;
        state.xMax = state.drag.xMax - dx;
        state.yMin = state.drag.yMin + dy;
        state.yMax = state.drag.yMax + dy;
        state.hoverPt = null;
        draw();
        return;
      }
      let best = null;
      let bestD = 18;
      for (const hp of hitPoints) {
        const d = Math.hypot(hp.px - mx, hp.py - my);
        // Slightly prefer supervisor event markers when overlapping
        const score = hp.kind === "event" ? d - 2.5 : d;
        if (d < 18 && score < bestD) {
          bestD = score;
          best = hp;
        }
      }
      if (best !== state.hoverPt) {
        state.hoverPt = best;
        draw();
      }
    });

    const endDrag = (ev) => {
      if (state.drag) {
        state.drag = null;
        if (canvas.hasPointerCapture(ev.pointerId)) canvas.releasePointerCapture(ev.pointerId);
      }
    };
    canvas.addEventListener("pointerup", endDrag);
    canvas.addEventListener("pointercancel", endDrag);
    canvas.addEventListener("pointerleave", () => {
      if (!state.drag && state.hoverPt) {
        state.hoverPt = null;
        draw();
      }
    });

    canvas.addEventListener(
      "wheel",
      (ev) => {
        ev.preventDefault();
        const rect = canvas.getBoundingClientRect();
        const padL = 62;
        const pw = Math.max(120, rect.width - padL - 22);
        const frac = Math.max(0, Math.min(1, (ev.clientX - rect.left - padL) / pw));
        const anchor = state.xMin + frac * (state.xMax - state.xMin);
        const factor = ev.deltaY > 0 ? 1.18 : 1 / 1.18;
        const newSpan = Math.max(12, Math.min(400, (state.xMax - state.xMin) * factor));
        state.xMin = anchor - frac * newSpan;
        state.xMax = anchor + (1 - frac) * newSpan;
        draw();
      },
      { passive: false },
    );

    updateFooter();
    const ro = new ResizeObserver(draw);
    ro.observe(stage);
    draw();
    return draw;
  }

  // =========================================================================
  // FIGURE 2: Synchronized Per-Term Energy, dH(i) Timeline & 2D Texture Map
  // =========================================================================
  function mountEnergyTimeline(el, data) {
    const runKeys = [
      { key: "pbc_easy_auto", label: "Easy · Auto" },
      { key: "pbc_easy_pbc_realistic", label: "Easy · PBC Realistic" },
      { key: "pbc_easy_off", label: "Easy · Off" },
      { key: "pbc_hard_auto", label: "Hard · Auto" },
      { key: "pbc_hard_pbc_realistic", label: "Hard · PBC Realistic" },
      { key: "pbc_hard_off", label: "Hard · Off" },
    ].filter((r) => data.runs && data.runs[r.key]);

    const state = {
      runKey: runKeys[0]?.key || "pbc_easy_auto",
      selectedIdx: 0,
      showComponents: true,
    };

    el.innerHTML = "";
    const header = document.createElement("div");
    header.className = "fm-doc-fig__header";
    header.innerHTML = `
      <div class="fm-doc-fig__title-group">
        <h4 class="fm-doc-fig__title">Interactive Figure 2 — Per-Term Energies, Adaptive ΔH(i) &amp; 2D Texture Scrubbing</h4>
        <span class="fm-doc-fig__badge">Synchronized Diagnostics</span>
      </div>
      <div class="fm-doc-fig__tabs" role="tablist">
        ${runKeys
          .map(
            (r, i) =>
              `<button type="button" class="fm-doc-fig__btn ${i === 0 ? "is-active" : ""}" data-run="${r.key}" aria-pressed="${i === 0}">${r.label}</button>`,
          )
          .join("")}
      </div>
    `;
    el.appendChild(header);

    const controls = document.createElement("div");
    controls.className = "fm-doc-fig__controls";
    controls.innerHTML = `
      <div class="fm-doc-fig__slider-group" style="flex:1;min-width:220px">
        <span>Field point i:</span>
        <input type="range" data-slider="point" min="0" max="10" value="0" style="width:180px" />
        <strong data-readout="point">0</strong>
      </div>
      <div class="fm-doc-fig__toolbar">
        <label class="fm-doc-fig__toggle"><input type="checkbox" data-toggle="showComponents" checked /> Show E_ani / E_Z / E_ex / E_demag</label>
      </div>
    `;
    el.appendChild(controls);

    const stage = document.createElement("div");
    stage.className = "fm-doc-fig__stage";
    const canvas = document.createElement("canvas");
    canvas.className = "fm-doc-fig__canvas";
    canvas.style.height = "470px";
    stage.appendChild(canvas);
    el.appendChild(stage);

    const footer = document.createElement("div");
    footer.className = "fm-doc-fig__footer";
    el.appendChild(footer);

    const caption = document.createElement("p");
    caption.className = "fm-doc-fig__caption";
    caption.innerHTML =
      "Drag the field-point slider or click anywhere along the energy or ΔH(i) tracks to scrub through the sweep. Top-left: per-term micromagnetic energies (aJ). Bottom-left: adaptive field step ΔH(i) showing automatic bisection around H_K and plateau acceleration. Right: real 2D spatial magnetization texture <strong>m</strong>(x, y) across the 160 × 160 nm periodic cell (in-plane angle color wheel + vector arrows).";
    el.appendChild(caption);

    const slider = controls.querySelector("input[data-slider='point']");
    const readout = controls.querySelector("[data-readout='point']");

    function currentRun() {
      return (data.runs && data.runs[state.runKey]) || { points: [], events: [], snapshots: [] };
    }

    function syncSlider() {
      const run = currentRun();
      const maxIdx = Math.max(0, (run.points?.length || 1) - 1);
      slider.max = String(maxIdx);
      if (state.selectedIdx > maxIdx) state.selectedIdx = Math.min(Math.floor(maxIdx / 2), maxIdx);
      slider.value = String(state.selectedIdx);
      const pt = run.points?.[state.selectedIdx];
      readout.textContent = pt
        ? `#${state.selectedIdx} (H = ${fmtSigned(pt.h, 2, "mT")}, m∥ = ${fmtSigned(pt.m_par, 3)})`
        : "0";
    }

    let leftBounds = { x: 60, w: 400 };

    function draw() {
      const pal = palette();
      const run = currentRun();
      const pts = run.points || [];
      syncSlider();

      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const cssW = Math.max(360, stage.clientWidth || 780);
      const stacked = cssW < 640;
      const cssH = stacked ? 660 : 470;
      canvas.width = Math.round(cssW * dpr);
      canvas.height = Math.round(cssH * dpr);
      canvas.style.width = `${cssW}px`;
      canvas.style.height = `${cssH}px`;
      const ctx = canvas.getContext("2d");
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

      ctx.fillStyle = pal.bg;
      ctx.fillRect(0, 0, cssW, cssH);

      const mapBoxSize = stacked ? Math.min(220, cssW - 40) : Math.min(250, Math.floor(cssW * 0.33));
      const padL = 62;
      const rightColW = stacked ? 0 : mapBoxSize + 36;
      const plotW = Math.max(180, cssW - padL - rightColW - 22);
      leftBounds = { x: padL, w: plotW };

      const topY = 26, topH = 205;
      const botY = topY + topH + 38, botH = 155;
      const n = Math.max(1, pts.length - 1);
      const sx = (i) => padL + (i / n) * plotW;

      // ---- TOP-LEFT: Per-term Energies ----
      ctx.fillStyle = pal.panelBg;
      ctx.fillRect(padL, topY, plotW, topH);

      const energySeries = [
        { key: "e_tot_aJ", label: "E_tot", color: pal.blue, width: 2.5 },
        ...(state.showComponents
          ? [
              { key: "e_z_aJ", label: "E_Zeeman", color: pal.peach, width: 1.8 },
              { key: "e_ani_aJ", label: "E_ani", color: pal.mauve, width: 1.8 },
              { key: "e_ex_aJ", label: "E_ex", color: pal.teal, width: 1.6 },
              { key: "e_demag_aJ", label: "E_demag", color: pal.green, width: 1.6 },
            ]
          : []),
      ];

      let eMin = Infinity, eMax = -Infinity;
      for (const s of energySeries) {
        for (const p of pts) {
          const v = Number(p[s.key]);
          if (Number.isFinite(v)) {
            if (v < eMin) eMin = v;
            if (v > eMax) eMax = v;
          }
        }
      }
      if (!Number.isFinite(eMin) || eMax <= eMin) {
        eMin = -1;
        eMax = 1;
      }
      const ePad = Math.max(0.2, 0.1 * (eMax - eMin));
      eMin -= ePad;
      eMax += ePad;
      const syE = (v) => topY + ((eMax - v) / (eMax - eMin)) * topH;

      const eTicks = niceTicks(eMin, eMax, 5);
      ctx.strokeStyle = pal.grid;
      ctx.lineWidth = 1;
      for (const et of eTicks) {
        const py = syE(et);
        ctx.beginPath();
        ctx.moveTo(padL, py);
        ctx.lineTo(padL + plotW, py);
        ctx.stroke();
      }

      for (const s of energySeries) {
        ctx.save();
        ctx.strokeStyle = s.color;
        ctx.lineWidth = s.width;
        ctx.beginPath();
        let started = false;
        pts.forEach((p, i) => {
          const v = Number(p[s.key]);
          if (!Number.isFinite(v)) return;
          const px = sx(i);
          const py = syE(v);
          if (!started) {
            ctx.moveTo(px, py);
            started = true;
          } else {
            ctx.lineTo(px, py);
          }
        });
        ctx.stroke();
        ctx.restore();
      }

      // Selected index cursor on Energy plot
      if (pts.length > 0) {
        const cx = sx(state.selectedIdx);
        ctx.save();
        ctx.strokeStyle = pal.red;
        ctx.lineWidth = 1.5;
        ctx.setLineDash([4, 3]);
        ctx.beginPath();
        ctx.moveTo(cx, topY);
        ctx.lineTo(cx, topY + topH);
        ctx.stroke();
        ctx.restore();
      }

      ctx.strokeStyle = pal.border;
      ctx.strokeRect(padL, topY, plotW, topH);
      ctx.fillStyle = pal.text;
      ctx.font = `600 11px ${pal.font}`;
      ctx.textAlign = "left";
      ctx.textBaseline = "bottom";
      ctx.fillText("Micromagnetic Energy Decomposition (aJ = 10⁻¹⁸ J)", padL, topY - 6);

      // Legend inline top-right of energy panel
      let lx = padL + plotW - 6;
      ctx.textAlign = "right";
      ctx.textBaseline = "top";
      ctx.font = `600 10.5px ${pal.font}`;
      for (let k = energySeries.length - 1; k >= 0; k -= 1) {
        const s = energySeries[k];
        ctx.fillStyle = s.color;
        ctx.fillText(s.label, lx, topY + 6);
        lx -= ctx.measureText(s.label).width + 12;
      }

      ctx.fillStyle = pal.textSec;
      ctx.font = `10.5px ${pal.mono}`;
      ctx.textAlign = "right";
      ctx.textBaseline = "middle";
      for (const et of eTicks) {
        ctx.fillText(fmt(et, 1), padL - 7, syE(et));
      }

      // ---- BOTTOM-LEFT: Adaptive Step Size dH(i) & m_parallel ----
      ctx.fillStyle = pal.panelBg;
      ctx.fillRect(padL, botY, plotW, botH);

      const dhs = pts.map((p, i) => (i === 0 ? 0 : Math.abs(p.h - pts[i - 1].h)));
      const maxDh = Math.max(10, ...dhs) * 1.15;
      const syDh = (v) => botY + ((maxDh - v) / maxDh) * botH;

      const dhTicks = niceTicks(0, maxDh, 4);
      ctx.strokeStyle = pal.grid;
      for (const dt of dhTicks) {
        const py = syDh(dt);
        ctx.beginPath();
        ctx.moveTo(padL, py);
        ctx.lineTo(padL + plotW, py);
        ctx.stroke();
      }

      const barW = Math.max(2, Math.min(12, plotW / Math.max(1, pts.length) - 1.5));
      for (let i = 1; i < pts.length; i += 1) {
        const x = sx(i);
        const y = syDh(dhs[i]);
        const selected = i === state.selectedIdx;
        ctx.fillStyle = selected ? pal.red : pal.teal;
        ctx.globalAlpha = selected ? 0.95 : 0.68;
        ctx.fillRect(x - barW / 2, y, barW, botY + botH - y);
      }
      ctx.globalAlpha = 1;

      // Overlay |m_parallel| subtle line on bottom chart
      ctx.save();
      ctx.strokeStyle = pal.blue;
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      pts.forEach((p, i) => {
        const px = sx(i);
        const py = botY + ((1.05 - Math.abs(p.m_par)) / 1.1) * botH;
        if (i === 0) ctx.moveTo(px, py);
        else ctx.lineTo(px, py);
      });
      ctx.stroke();
      ctx.restore();

      // Highlight selected point cursor on bottom chart
      if (pts.length > 0) {
        const cx = sx(state.selectedIdx);
        ctx.save();
        ctx.strokeStyle = pal.red;
        ctx.lineWidth = 1.5;
        ctx.setLineDash([4, 3]);
        ctx.beginPath();
        ctx.moveTo(cx, botY);
        ctx.lineTo(cx, botY + botH);
        ctx.stroke();
        ctx.restore();
      }

      ctx.strokeStyle = pal.border;
      ctx.strokeRect(padL, botY, plotW, botH);
      ctx.fillStyle = pal.text;
      ctx.font = `600 11px ${pal.font}`;
      ctx.textAlign = "left";
      ctx.textBaseline = "bottom";
      ctx.fillText("Adaptive Step Size |ΔH_i| (mT, teal bars) & |⟨m∥⟩| (blue line)", padL, botY - 6);

      ctx.fillStyle = pal.textSec;
      ctx.font = `10.5px ${pal.mono}`;
      ctx.textAlign = "right";
      ctx.textBaseline = "middle";
      for (const dt of dhTicks) {
        ctx.fillText(fmt(dt, 0), padL - 7, syDh(dt));
      }
      ctx.textAlign = "center";
      ctx.textBaseline = "top";
      const iTicks = niceTicks(0, n, 6);
      for (const it of iTicks) {
        ctx.fillText(fmt(it, 0), sx(it), botY + botH + 6);
      }
      ctx.fillStyle = pal.text;
      ctx.font = `600 11px ${pal.font}`;
      ctx.fillText("Accepted Sweep Point Index i", padL + plotW / 2, botY + botH + 22);

      // ---- RIGHT: 2D Spatial Magnetization Texture Map m(x, y) ----
      const mapX = stacked ? Math.floor((cssW - mapBoxSize) / 2) : padL + plotW + 28;
      const mapY = stacked ? botY + botH + 54 : 52;

      ctx.fillStyle = pal.text;
      ctx.font = `600 11.5px ${pal.font}`;
      ctx.textAlign = "left";
      ctx.textBaseline = "bottom";
      ctx.fillText("2D Magnetization m(x, y)", mapX, mapY - 8);

      // Find nearest saved spatial snapshot to selectedIdx
      const pt = pts[state.selectedIdx];
      let snap = null;
      if (Array.isArray(run.snapshots) && run.snapshots.length > 0 && pt) {
        let bestD = Infinity;
        for (const s of run.snapshots) {
          const d = Math.abs(s.point_index - state.selectedIdx);
          if (d < bestD) {
            bestD = d;
            snap = s;
          }
        }
      }

      if (snap && snap.nx && snap.ny && Array.isArray(snap.mx)) {
        const nx = snap.nx, ny = snap.ny;
        const off = document.createElement("canvas");
        off.width = nx;
        off.height = ny;
        const octx = off.getContext("2d");
        const img = octx.createImageData(nx, ny);
        for (let iy = 0; iy < ny; iy += 1) {
          for (let ix = 0; ix < nx; ix += 1) {
            const src = (ny - 1 - iy) * nx + ix;
            const dst = (iy * nx + ix) * 4;
            const [r, g, b] = angleToRgb(snap.mx[src], snap.my[src], snap.mz ? snap.mz[src] : 0);
            img.data[dst] = r;
            img.data[dst + 1] = g;
            img.data[dst + 2] = b;
            img.data[dst + 3] = 255;
          }
        }
        octx.putImageData(img, 0, 0);
        ctx.save();
        ctx.imageSmoothingEnabled = false;
        ctx.drawImage(off, mapX, mapY, mapBoxSize, mapBoxSize);
        ctx.restore();

        // Draw clean 8x8 vector arrow grid
        const stride = Math.max(1, Math.floor(nx / 8));
        ctx.save();
        ctx.strokeStyle = "rgba(255,255,255,0.88)";
        ctx.fillStyle = "rgba(255,255,255,0.88)";
        ctx.lineWidth = 1.25;
        const arrowLen = (mapBoxSize / 8) * 0.36;
        for (let iy = Math.floor(stride / 2); iy < ny; iy += stride) {
          for (let ix = Math.floor(stride / 2); ix < nx; ix += stride) {
            const src = iy * nx + ix;
            const vx = snap.mx[src];
            const vy = snap.my[src];
            const cx = mapX + ((ix + 0.5) / nx) * mapBoxSize;
            const cy = mapY + ((ny - 1 - iy + 0.5) / ny) * mapBoxSize;
            const ex = cx + vx * arrowLen;
            const ey = cy - vy * arrowLen;
            ctx.beginPath();
            ctx.moveTo(cx - vx * arrowLen * 0.6, cy + vy * arrowLen * 0.6);
            ctx.lineTo(ex, ey);
            ctx.stroke();
            const ang = Math.atan2(ey - cy, ex - cx);
            ctx.beginPath();
            ctx.moveTo(ex, ey);
            ctx.lineTo(ex - 4 * Math.cos(ang - 0.55), ey - 4 * Math.sin(ang - 0.55));
            ctx.lineTo(ex - 4 * Math.cos(ang + 0.55), ey - 4 * Math.sin(ang + 0.55));
            ctx.closePath();
            ctx.fill();
          }
        }
        ctx.restore();
      } else {
        // Fallback uniform color preview from average m
        const [r, g, b] = pt ? angleToRgb(pt.mx, pt.my, pt.mz) : [128, 128, 128];
        ctx.fillStyle = `rgb(${r},${g},${b})`;
        ctx.fillRect(mapX, mapY, mapBoxSize, mapBoxSize);
      }

      ctx.strokeStyle = pal.border;
      ctx.strokeRect(mapX, mapY, mapBoxSize, mapBoxSize);

      // Snapshot info card beneath 2D map
      if (pt) {
        const infoY = mapY + mapBoxSize + 12;
        drawRoundedCard(ctx, mapX, infoY, mapBoxSize, 98, pal.cardBg, pal.border, 6);
        ctx.fillStyle = pal.text;
        ctx.font = `600 11px ${pal.font}`;
        ctx.textAlign = "left";
        ctx.textBaseline = "top";
        ctx.fillText(`Point #${state.selectedIdx} · ${pt.branch || ""}`, mapX + 10, infoY + 8);
        ctx.fillStyle = pal.textSec;
        ctx.font = `10.5px ${pal.mono}`;
        ctx.fillText(`H = ${fmtSigned(pt.h, 2, "mT")}  (ΔH = ${fmt(dhs[state.selectedIdx], 2)})`, mapX + 10, infoY + 26);
        ctx.fillText(`⟨m⟩ = (${fmtSigned(pt.mx, 3)}, ${fmtSigned(pt.my, 3)}, ${fmtSigned(pt.mz, 3)})`, mapX + 10, infoY + 43);
        ctx.fillText(`E_tot = ${fmt(pt.e_tot_aJ, 2, "aJ")}`, mapX + 10, infoY + 60);
        ctx.fillText(`E_ani = ${fmt(pt.e_ani_aJ, 2, "aJ")} · E_Z = ${fmt(pt.e_z_aJ, 2, "aJ")}`, mapX + 10, infoY + 77);
      }

      // Footer summary for selected run
      const sum = run.supervisor_summary || {};
      footer.innerHTML = `
        <span><strong>Points:</strong> ${pts.length}</span>
        <span><strong>Rollbacks:</strong> ${sum.rollbacks ?? 0}</span>
        <span><strong>Saddle escapes:</strong> ${sum.saddle_escapes ?? 0} / ${sum.saddle_probes ?? 0} probes</span>
        <span><strong>Minima certified:</strong> ${sum.minima_certified ?? 0}</span>
        <span><strong>Step grows:</strong> ${sum.step_grows ?? 0}</span>
        <span><strong>Preflight realism:</strong> ${(sum.preflight_realism_applied || []).join(", ") || "none"}</span>
      `;
    }

    header.querySelectorAll("[data-run]").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.runKey = btn.dataset.run;
        const pts = currentRun().points || [];
        state.selectedIdx = Math.min(Math.floor(pts.length / 3), Math.max(0, pts.length - 1));
        header.querySelectorAll("[data-run]").forEach((b) => {
          const active = b.dataset.run === state.runKey;
          b.classList.toggle("is-active", active);
          b.setAttribute("aria-pressed", String(active));
        });
        draw();
      });
    });

    slider.addEventListener("input", () => {
      state.selectedIdx = Number(slider.value) || 0;
      draw();
    });

    controls.querySelector("input[data-toggle='showComponents']").addEventListener("change", (ev) => {
      state.showComponents = ev.target.checked;
      draw();
    });

    canvas.addEventListener("pointerdown", (ev) => {
      const rect = canvas.getBoundingClientRect();
      const mx = ev.clientX - rect.left;
      const run = currentRun();
      const pts = run.points || [];
      if (pts.length > 1 && mx >= leftBounds.x && mx <= leftBounds.x + leftBounds.w) {
        const frac = Math.max(0, Math.min(1, (mx - leftBounds.x) / leftBounds.w));
        state.selectedIdx = Math.round(frac * (pts.length - 1));
        draw();
      }
    });

    const ro = new ResizeObserver(draw);
    ro.observe(stage);
    draw();
    return draw;
  }

  // =========================================================================
  // FIGURE 3: Interactive Stoner-Wohlfarth Energy Landscape E(theta)
  // =========================================================================
  function mountSwLandscape(el, data) {
    const Hk = Number(data?.meta?.hk_mT ?? 100.0);
    // Film energy scale: K_u1 * V = 40e3 J/m^3 * (160e-9 * 160e-9 * 5e-9) = 5.12e-18 J = 5.12 aJ
    const KuV_aJ = Number(data?.meta?.ku_volume_aJ ?? 5.12);
    const kBT300_aJ = 1.380649e-23 * 300 * 1e18; // ~0.00414 aJ

    const state = {
      fieldMt: -120,
      angleDeg: 0,
    };

    el.innerHTML = "";
    const header = document.createElement("div");
    header.className = "fm-doc-fig__header";
    header.innerHTML = `
      <div class="fm-doc-fig__title-group">
        <h4 class="fm-doc-fig__title">Interactive Figure 3 — Stoner–Wohlfarth Free Energy E(θ) &amp; Zero-Torque Saddle Lab</h4>
        <span class="fm-doc-fig__badge">Analytical Oracle · μ₀H_K = ${fmt(Hk, 0)} mT</span>
      </div>
      <div class="fm-doc-fig__tabs">
        <button type="button" class="fm-doc-fig__btn is-active" data-preset="easy-saddle">Easy Saddle (H = −120 mT, ψ = 0°)</button>
        <button type="button" class="fm-doc-fig__btn" data-preset="hard-saddle">Hard Saddle (H = +60 mT, ψ = 90°)</button>
        <button type="button" class="fm-doc-fig__btn" data-preset="oblique">Oblique (H = −55 mT, ψ = 45°)</button>
      </div>
    `;
    el.appendChild(header);

    const controls = document.createElement("div");
    controls.className = "fm-doc-fig__controls";
    controls.innerHTML = `
      <div class="fm-doc-fig__slider-group">
        <span>Field μ₀H:</span>
        <input type="range" data-slider="field" min="-160" max="160" step="2" value="-120" />
        <strong data-readout="field">−120 mT</strong>
      </div>
      <div class="fm-doc-fig__slider-group">
        <span>Field angle ψ (from easy axis +x):</span>
        <input type="range" data-slider="angle" min="0" max="90" step="1" value="0" />
        <strong data-readout="angle">0°</strong>
      </div>
    `;
    el.appendChild(controls);

    const stage = document.createElement("div");
    stage.className = "fm-doc-fig__stage";
    const canvas = document.createElement("canvas");
    canvas.className = "fm-doc-fig__canvas";
    canvas.style.height = "340px";
    stage.appendChild(canvas);
    el.appendChild(stage);

    const footer = document.createElement("div");
    footer.className = "fm-doc-fig__footer";
    el.appendChild(footer);

    const caption = document.createElement("p");
    caption.className = "fm-doc-fig__caption";
    caption.innerHTML =
      "Drag <strong>μ₀H</strong> and <strong>ψ</strong> to watch stationary equilibria transform from stable minima (green dots, ∂²E/∂θ² &gt; 0) into <strong>zero-torque saddle points</strong> (red ×, ∂E/∂θ = 0, ∂²E/∂θ² &lt; 0). At ψ = 0° (Easy Axis), θ = 0° loses stability below −H<sub>K</sub> = −100 mT. At ψ = 90° (Hard Axis), θ = 90° loses stability as soon as H drops below +H<sub>K</sub> = +100 mT — explaining why unsupervised PBC sweeps freeze on both axes.";
    el.appendChild(caption);

    const fieldSlider = controls.querySelector("input[data-slider='field']");
    const angleSlider = controls.querySelector("input[data-slider='angle']");
    const fieldOut = controls.querySelector("[data-readout='field']");
    const angleOut = controls.querySelector("[data-readout='angle']");

    function energy(thetaRad, hNorm, psiRad) {
      // E(theta) = K_u V [ sin^2(theta) - 2 h cos(theta - psi) ]
      const s = Math.sin(thetaRad);
      return KuV_aJ * (s * s - 2 * hNorm * Math.cos(thetaRad - psiRad));
    }
    function dEnergy(thetaRad, hNorm, psiRad) {
      return KuV_aJ * (Math.sin(2 * thetaRad) + 2 * hNorm * Math.sin(thetaRad - psiRad));
    }
    function ddEnergy(thetaRad, hNorm, psiRad) {
      return KuV_aJ * (2 * Math.cos(2 * thetaRad) + 2 * hNorm * Math.cos(thetaRad - psiRad));
    }

    function findStationary(hNorm, psiRad) {
      const roots = [];
      const N = 720;
      const step = (2 * Math.PI) / N;
      for (let i = 0; i < N; i += 1) {
        const a = -Math.PI + i * step;
        const b = a + step;
        const fa = dEnergy(a, hNorm, psiRad);
        const fb = dEnergy(b, hNorm, psiRad);
        if (Math.abs(fa) < 1e-10) {
          roots.push(a);
        } else if (fa * fb < 0) {
          let lo = a, hi = b, flo = fa;
          for (let k = 0; k < 28; k += 1) {
            const mid = 0.5 * (lo + hi);
            const fm = dEnergy(mid, hNorm, psiRad);
            if (flo * fm <= 0) hi = mid;
            else {
              lo = mid;
              flo = fm;
            }
          }
          roots.push(0.5 * (lo + hi));
        }
      }
      // Deduplicate modulo 2*pi
      const unique = [];
      for (const r of roots) {
        let norm = r;
        while (norm <= -Math.PI) norm += 2 * Math.PI;
        while (norm > Math.PI) norm -= 2 * Math.PI;
        if (!unique.some((u) => Math.abs(u - norm) < 0.02 || Math.abs(Math.abs(u - norm) - 2 * Math.PI) < 0.02)) {
          unique.push(norm);
        }
      }
      return unique.map((th) => ({
        theta: th,
        deg: (th * 180) / Math.PI,
        e: energy(th, hNorm, psiRad),
        dd: ddEnergy(th, hNorm, psiRad),
      }));
    }

    function draw() {
      const pal = palette();
      const hNorm = state.fieldMt / Hk;
      const psiRad = (state.angleDeg * Math.PI) / 180;
      fieldOut.textContent = `${fmtSigned(state.fieldMt, 0, "mT")} (${fmtSigned(hNorm, 2)} H_K)`;
      angleOut.textContent = `${state.angleDeg}°`;

      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const cssW = Math.max(360, stage.clientWidth || 760);
      const stacked = cssW < 620;
      const cssH = stacked ? 540 : 340;
      canvas.width = Math.round(cssW * dpr);
      canvas.height = Math.round(cssH * dpr);
      canvas.style.width = `${cssW}px`;
      canvas.style.height = `${cssH}px`;
      const ctx = canvas.getContext("2d");
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

      ctx.fillStyle = pal.bg;
      ctx.fillRect(0, 0, cssW, cssH);

      const compassSize = stacked ? 200 : Math.min(240, Math.floor(cssW * 0.34));
      const padL = 58, padT = 24, padB = 42;
      const plotW = stacked ? cssW - padL - 20 : cssW - padL - compassSize - 46;
      const plotH = stacked ? 230 : cssH - padT - padB;

      // Sample E(theta)
      const samples = [];
      let eMin = Infinity, eMax = -Infinity;
      for (let deg = -180; deg <= 180; deg += 1) {
        const e = energy((deg * Math.PI) / 180, hNorm, psiRad);
        samples.push({ deg, e });
        if (e < eMin) eMin = e;
        if (e > eMax) eMax = e;
      }
      const pad = Math.max(0.4, 0.12 * (eMax - eMin));
      eMin -= pad;
      eMax += pad;
      const sx = (deg) => padL + ((deg + 180) / 360) * plotW;
      const sy = (e) => padT + ((eMax - e) / (eMax - eMin)) * plotH;

      ctx.fillStyle = pal.panelBg;
      ctx.fillRect(padL, padT, plotW, plotH);

      const xTicks = [-180, -90, 0, 90, 180];
      const yTicks = niceTicks(eMin, eMax, 5);
      ctx.strokeStyle = pal.grid;
      ctx.lineWidth = 1;
      for (const xt of xTicks) {
        ctx.beginPath();
        ctx.moveTo(sx(xt), padT);
        ctx.lineTo(sx(xt), padT + plotH);
        ctx.stroke();
      }
      for (const yt of yTicks) {
        ctx.beginPath();
        ctx.moveTo(padL, sy(yt));
        ctx.lineTo(padL + plotW, sy(yt));
        ctx.stroke();
      }

      // E(theta) curve
      ctx.save();
      ctx.strokeStyle = pal.blue;
      ctx.lineWidth = 2.6;
      ctx.beginPath();
      samples.forEach((s, i) => {
        const px = sx(s.deg);
        const py = sy(s.e);
        if (i === 0) ctx.moveTo(px, py);
        else ctx.lineTo(px, py);
      });
      ctx.stroke();
      ctx.restore();

      const stationary = findStationary(hNorm, psiRad);
      const minima = stationary.filter((s) => s.dd > 1e-6).sort((a, b) => a.e - b.e);
      const saddles = stationary.filter((s) => s.dd < -1e-6);

      for (const m of minima) {
        drawMarker(ctx, sx(m.deg), sy(m.e), 5.5, "circle", pal.green, pal.halo);
      }
      for (const s of saddles) {
        const px = sx(s.deg);
        const py = sy(s.e);
        ctx.save();
        ctx.strokeStyle = pal.red;
        ctx.lineWidth = 2.4;
        ctx.beginPath();
        ctx.moveTo(px - 5, py - 5);
        ctx.lineTo(px + 5, py + 5);
        ctx.moveTo(px + 5, py - 5);
        ctx.lineTo(px - 5, py + 5);
        ctx.stroke();
        ctx.restore();
      }

      ctx.strokeStyle = pal.border;
      ctx.strokeRect(padL, padT, plotW, plotH);

      ctx.fillStyle = pal.textSec;
      ctx.font = `10.5px ${pal.mono}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "top";
      for (const xt of xTicks) ctx.fillText(`${xt}°`, sx(xt), padT + plotH + 6);
      ctx.textAlign = "right";
      ctx.textBaseline = "middle";
      for (const yt of yTicks) ctx.fillText(fmt(yt, 1), padL - 7, sy(yt));

      ctx.fillStyle = pal.text;
      ctx.font = `600 11.5px ${pal.font}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "bottom";
      ctx.fillText("Magnetization Angle θ from Easy Axis +x (deg)", padL + plotW / 2, padT + plotH + 36);
      ctx.textAlign = "left";
      ctx.fillText("Total Free Energy E(θ) (aJ) — ● stable minimum · ✕ zero-torque saddle", padL, padT - 6);

      // ---- RIGHT: Polar Magnetization Compass ----
      const cx = stacked ? cssW / 2 : padL + plotW + 26 + compassSize / 2;
      const cy = stacked ? padT + plotH + 145 : padT + plotH / 2;
      const rad = compassSize * 0.39;

      ctx.save();
      ctx.fillStyle = pal.panelBg;
      ctx.strokeStyle = pal.border;
      ctx.lineWidth = 1.2;
      ctx.beginPath();
      ctx.arc(cx, cy, rad, 0, Math.PI * 2);
      ctx.fill();
      ctx.stroke();

      // Easy axis dashed line (horizontal +x/-x)
      ctx.strokeStyle = pal.mauve;
      ctx.setLineDash([4, 4]);
      ctx.lineWidth = 1.4;
      ctx.beginPath();
      ctx.moveTo(cx - rad - 10, cy);
      ctx.lineTo(cx + rad + 10, cy);
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.fillStyle = pal.mauve;
      ctx.font = `600 10.5px ${pal.font}`;
      ctx.textAlign = "center";
      ctx.fillText("Easy +x", cx + rad + 2, cy - 10);

      function drawArrow(angleRad, length, color, label, width = 2.6) {
        const ex = cx + Math.cos(angleRad) * length;
        const ey = cy - Math.sin(angleRad) * length;
        ctx.save();
        ctx.strokeStyle = color;
        ctx.fillStyle = color;
        ctx.lineWidth = width;
        ctx.beginPath();
        ctx.moveTo(cx, cy);
        ctx.lineTo(ex, ey);
        ctx.stroke();
        const a = Math.atan2(ey - cy, ex - cx);
        ctx.beginPath();
        ctx.moveTo(ex, ey);
        ctx.lineTo(ex - 9 * Math.cos(a - 0.4), ey - 9 * Math.sin(a - 0.4));
        ctx.lineTo(ex - 9 * Math.cos(a + 0.4), ey - 9 * Math.sin(a + 0.4));
        ctx.closePath();
        ctx.fill();
        ctx.font = `600 11px ${pal.font}`;
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillText(label, cx + Math.cos(angleRad) * (length + 14), cy - Math.sin(angleRad) * (length + 14));
        ctx.restore();
      }

      // Applied field H arrow
      if (Math.abs(state.fieldMt) > 1) {
        const hAngle = state.fieldMt >= 0 ? psiRad : psiRad + Math.PI;
        const hLen = rad * (0.35 + 0.55 * Math.min(1, Math.abs(state.fieldMt) / 160));
        drawArrow(hAngle, hLen, pal.peach, "H", 2.2);
      }

      // Global minimum vector
      if (minima.length > 0) {
        drawArrow(minima[0].theta, rad * 0.88, pal.green, "m_eq", 2.8);
      }
      // Relevant saddle vector
      if (saddles.length > 0) {
        // Highlight saddle closest to 0 deg (easy) or 90 deg (hard)
        const targetAngle = state.angleDeg >= 45 ? Math.PI / 2 : 0;
        const chosen = saddles.reduce((best, s) =>
          Math.abs(s.theta - targetAngle) < Math.abs(best.theta - targetAngle) ? s : best,
        );
        drawArrow(chosen.theta, rad * 0.72, pal.red, "saddle", 2.0);
      }
      ctx.restore();

      const minText = minima.map((m) => `${fmtSigned(m.deg, 1)}°`).join(", ") || "—";
      const sadText = saddles.map((s) => `${fmtSigned(s.deg, 1)}°`).join(", ") || "—";
      const drop =
        minima.length > 0 && saddles.length > 0
          ? saddles[0].e - minima[0].e
          : 0;
      footer.innerHTML = `
        <span><strong>Minima θ:</strong> ${minText}</span>
        <span><strong>Zero-torque saddles θ:</strong> ${sadText}</span>
        <span><strong>Escape ΔE:</strong> ${fmt(drop, 2, "aJ")} (${fmt(drop / kBT300_aJ, 0)} k_B T @ 300 K)</span>
      `;
    }

    header.querySelectorAll("[data-preset]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const p = btn.dataset.preset;
        if (p === "easy-saddle") {
          state.fieldMt = -120;
          state.angleDeg = 0;
        } else if (p === "hard-saddle") {
          state.fieldMt = 60;
          state.angleDeg = 90;
        } else {
          state.fieldMt = -55;
          state.angleDeg = 45;
        }
        fieldSlider.value = String(state.fieldMt);
        angleSlider.value = String(state.angleDeg);
        header.querySelectorAll("[data-preset]").forEach((b) => b.classList.toggle("is-active", b === btn));
        draw();
      });
    });

    fieldSlider.addEventListener("input", () => {
      state.fieldMt = Number(fieldSlider.value);
      draw();
    });
    angleSlider.addEventListener("input", () => {
      state.angleDeg = Number(angleSlider.value);
      draw();
    });

    const ro = new ResizeObserver(draw);
    ro.observe(stage);
    draw();
    return draw;
  }

  function bootAllHysteresisFigures() {
    const nodes = Array.from(document.querySelectorAll("[data-fm-hysteresis]"));
    if (nodes.length === 0) return;
    const redrawers = [];

    for (const el of nodes) {
      const kind = el.dataset.fmHysteresis;
      if (kind === "sw-landscape") {
        const redraw = mountSwLandscape(el, null);
        if (redraw) redrawers.push(redraw);
        continue;
      }
      const url = resolveDataUrl(el);
      el.innerHTML = `<div class="fm-doc-fig__status">Loading 2D-PBC hysteresis GPU dataset…</div>`;
      loadData(url)
        .then((data) => {
          let redraw = null;
          if (kind === "loop-explorer") redraw = mountLoopExplorer(el, data);
          else if (kind === "energy-timeline") redraw = mountEnergyTimeline(el, data);
          if (redraw) redrawers.push(redraw);
        })
        .catch((err) => {
          el.innerHTML = `<div class="fm-doc-fig__status">Interactive hysteresis figure could not load dataset (${String(err)}).</div>`;
        });
    }

    const mo = new MutationObserver(() => {
      for (const fn of redrawers) fn();
    });
    mo.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme", "data-fullmag-embedded"],
    });
    window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => {
      for (const fn of redrawers) fn();
    });
    document.fonts?.ready.then(() => {
      for (const fn of redrawers) fn();
    });
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", bootAllHysteresisFigures, { once: true });
  } else {
    bootAllHysteresisFigures();
  }
})();
