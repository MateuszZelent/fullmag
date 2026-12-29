/**
 * Self-contained interactive 3D Finite-Size Permalloy Pyramid (200x200x50 nm, FEM GPU)
 * hysteresis figures for FullMag public docs. Zero external CDN dependencies;
 * tracks FullMag Light/Dark theme via `window.fullmagFigurePalette()`.
 *
 * Mounts onto elements with `[data-fm-pyramid-hysteresis]`:
 *   - `loop-explorer`: Interactive 3D multi-axis ([100], [110], [001]) and
 *     multi-technique (Clean, Voronoi Grains, Corner NucleationSpot, Slonczewski
 *     Spin Injection STT, Supervisor Off vs Auto) M(H) explorer with zoom/pan,
 *     out-of-plane m_z vortex-core overlay, and hoverable Supervisor markers.
 *   - `slice-inspector`: Synchronized total/structural/Zeeman energy decomposition,
 *     adaptive field step |dH_i| + m_z(i) timeline, and dual 3D FEM cross-sections
 *     (basal xy square at z~5 nm + vertical xz pyramid triangle at y=0).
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
    if (typeof ctx.roundRect === "function") ctx.roundRect(x, y, w, h, r);
    else ctx.rect(x, y, w, h);
    ctx.fill();
    ctx.stroke();
    ctx.restore();
  }

  function resolveDataUrl(el) {
    const raw = el.dataset.src || "_static/data/pyramid-hysteresis-tutorial-data.json";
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

  function angleToRgb(mx, my, mz) {
    const phi = Math.atan2(my, mx);
    const h = (((phi * 180) / Math.PI) % 360 + 360) % 360;
    const s = 0.85;
    const l = Math.max(0.14, Math.min(0.88, 0.5 + 0.38 * (mz || 0)));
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
    return [Math.round((r + m) * 255), Math.round((g + m) * 255), Math.round((b + m) * 255)];
  }

  function drawMarker(ctx, x, y, r, shape, fill, stroke) {
    ctx.save();
    ctx.fillStyle = fill;
    ctx.strokeStyle = stroke;
    ctx.lineWidth = 1.4;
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
    } else {
      ctx.arc(x, y, r, 0, Math.PI * 2);
    }
    ctx.fill();
    ctx.stroke();
    ctx.restore();
  }

  // =========================================================================
  // FIGURE 1: Multi-Axis & Multi-Technique 3D Pyramid Loop Explorer
  // =========================================================================
  function mountPyramidLoopExplorer(root, data) {
    root.innerHTML = "";
    const state = {
      view: "techniques", // "techniques" | "axes" | "all"
      showOff: false,
      showEvents: true,
      showMz: false,
      xMin: -135,
      xMax: 135,
      yMin: -1.12,
      yMax: 1.12,
      hover: null,
      dragging: false,
      dragStartX: 0,
      dragStartY: 0,
      dragXMin: -135,
      dragXMax: 135,
      dragYMin: -1.12,
      dragYMax: 1.12,
    };

    const header = document.createElement("div");
    header.className = "fm-doc-fig__header";
    header.innerHTML = `
      <div class="fm-doc-fig__title">
        <strong>Interactive Figure 1 — 200 × 200 × 50 nm Permalloy Pyramid Hysteresis Explorer (FEM GPU FP64)</strong>
        <span class="fm-doc-fig__badge">RTX 4080 SUPER · cuDSS P2 · 36,160 TETS</span>
      </div>
      <div class="fm-doc-fig__controls">
        <div class="fm-doc-fig__seg">
          <button type="button" class="fm-doc-fig__btn is-active" data-view="techniques">Techniques ([100] ±120 mT)</button>
          <button type="button" class="fm-doc-fig__btn" data-view="axes">3D Axes ([100] / [110] / [001])</button>
          <button type="button" class="fm-doc-fig__btn" data-view="all">All 7 Runs</button>
        </div>
        <div class="fm-doc-fig__toggles">
          <label class="fm-doc-fig__check"><input type="checkbox" data-flag="showOff" /> Supervisor Off (fixed 10 mT)</label>
          <label class="fm-doc-fig__check"><input type="checkbox" data-flag="showEvents" checked /> Supervisor Events</label>
          <label class="fm-doc-fig__check"><input type="checkbox" data-flag="showMz" /> Out-of-Plane m<sub>z</sub> (×5)</label>
        </div>
        <div class="fm-doc-fig__seg">
          <button type="button" class="fm-doc-fig__btn" data-zoom="ip">In-Plane (±130 mT)</button>
          <button type="button" class="fm-doc-fig__btn" data-zoom="flanks">Switching (±95 mT)</button>
          <button type="button" class="fm-doc-fig__btn" data-zoom="full">Full (±740 mT)</button>
        </div>
      </div>
    `;

    const stage = document.createElement("div");
    stage.className = "fm-doc-fig__stage";
    const canvas = document.createElement("canvas");
    canvas.style.width = "100%";
    canvas.style.height = "450px";
    canvas.style.display = "block";
    canvas.style.cursor = "crosshair";
    stage.appendChild(canvas);

    const footer = document.createElement("div");
    footer.className = "fm-doc-fig__footer";

    const caption = document.createElement("p");
    caption.className = "fm-doc-fig__caption";
    caption.innerHTML =
      "Compare all 7 verified FEM GPU double-precision runs on the exact same <code>200 × 200 × 50 nm</code> Permalloy pyramid. " +
      "Switch between <strong>Techniques ([100])</strong> (Clean vs. Voronoi Grains vs. Corner NucleationSpot vs. Asymmetric Slonczewski Spin Injection STT) and <strong>3D Axes</strong> (<code>[100]</code> edge vs. <code>[110]</code> diagonal vs. <code>[001]</code> apex). " +
      "Enable <strong>Out-of-Plane m<sub>z</sub> (×5)</strong> to see the 3D vortex core polarity spike during switching; scroll to zoom, drag to pan, and hover any point or red rollback marker.";

    root.append(header, stage, footer, caption);

    function applyDefaultRangeForView(v) {
      if (v === "techniques") {
        state.xMin = -135;
        state.xMax = 135;
      } else {
        state.xMin = -740;
        state.xMax = 740;
      }
      state.yMin = -1.12;
      state.yMax = 1.12;
    }

    function seriesList(pal) {
      const runs = data.runs || {};
      const out = [];
      if (state.view === "techniques") {
        if (state.showOff && runs.pyr_x_off) {
          out.push({ key: "pyr_x_off", label: "[100] Supervisor Off (10 mT)", color: pal.muted, width: 1.8, dash: [4, 4], run: runs.pyr_x_off, markers: false });
        }
        if (runs.pyr_x_auto) {
          out.push({ key: "pyr_x_auto", label: "[100] Clean Auto (Hc 44.3 mT)", color: pal.blue, width: 2.5, dash: [], run: runs.pyr_x_auto, markers: true });
        }
        if (runs.pyr_x_grains) {
          out.push({ key: "pyr_x_grains", label: "[100] Voronoi Grains (Hc 23.0 mT)", color: pal.mauve, width: 2.3, dash: [7, 3], run: runs.pyr_x_grains, markers: true });
        }
        if (runs.pyr_x_spot) {
          out.push({ key: "pyr_x_spot", label: "[100] Corner Spot (Hc 29.8 mT)", color: pal.red, width: 2.2, dash: [4, 3], run: runs.pyr_x_spot, markers: false });
        }
        if (runs.pyr_x_stt) {
          out.push({ key: "pyr_x_stt", label: "[100] Spin Injection STT (Heb +7.4 mT)", color: pal.peach, width: 2.6, dash: [], run: runs.pyr_x_stt, markers: true });
        }
      } else if (state.view === "axes") {
        if (state.showOff && runs.pyr_x_off) {
          out.push({ key: "pyr_x_off", label: "[100] Supervisor Off (10 mT)", color: pal.muted, width: 1.8, dash: [4, 4], run: runs.pyr_x_off, markers: false });
        }
        if (runs.pyr_x_auto) {
          out.push({ key: "pyr_x_auto", label: "[100] Edge Auto (Hc 44.3, Mr 0.882)", color: pal.blue, width: 2.5, dash: [], run: runs.pyr_x_auto, markers: true });
        }
        if (runs.pyr_diag_auto) {
          out.push({ key: "pyr_diag_auto", label: "[110] Diagonal Auto (Hc 25.7, Mr 0.624)", color: pal.mauve, width: 2.4, dash: [6, 3], run: runs.pyr_diag_auto, markers: true });
        }
        if (runs.pyr_z_auto) {
          out.push({ key: "pyr_z_auto", label: "[001] Out-of-Plane Auto (Hc 13.4, Mr 0.023)", color: pal.teal, width: 2.5, dash: [], run: runs.pyr_z_auto, markers: true });
        }
      } else {
        const defs = [
          ["pyr_x_off", "[100] Off", pal.muted, 1.6, [4, 4], false],
          ["pyr_x_auto", "[100] Clean Auto", pal.blue, 2.4, [], true],
          ["pyr_diag_auto", "[110] Diagonal Auto", pal.mauve, 2.2, [6, 3], false],
          ["pyr_z_auto", "[001] Apex Auto", pal.teal, 2.3, [], false],
          ["pyr_x_grains", "[100] Voronoi Grains", pal.green, 2.1, [5, 3], false],
          ["pyr_x_spot", "[100] Corner Spot", pal.red, 2.1, [3, 3], false],
          ["pyr_x_stt", "[100] Spin Injection STT", pal.peach, 2.5, [], true],
        ];
        for (const [k, lbl, col, w, d, mk] of defs) {
          if (runs[k]) out.push({ key: k, label: lbl, color: col, width: w, dash: d, run: runs[k], markers: mk });
        }
      }
      return out;
    }

    function updateFooter() {
      const r = data.runs || {};
      if (state.view === "axes") {
        footer.innerHTML = `
          <span><strong>[100] Edge:</strong> H<sub>c</sub> = ${fmt(r.pyr_x_auto?.metrics?.hc_avg_mT, 2, "mT")} · |M<sub>r</sub>| = ${fmt(r.pyr_x_auto?.metrics?.mr_abs, 3)} · Area ${fmt(r.pyr_x_auto?.metrics?.loop_area_mT, 1, "mT")}</span>
          <span><strong>[110] Diagonal:</strong> H<sub>c</sub> = ${fmt(r.pyr_diag_auto?.metrics?.hc_avg_mT, 2, "mT")} · |M<sub>r</sub>| = ${fmt(r.pyr_diag_auto?.metrics?.mr_abs, 3)} · Area ${fmt(r.pyr_diag_auto?.metrics?.loop_area_mT, 1, "mT")}</span>
          <span><strong>[001] Apex:</strong> H<sub>c</sub> = ${fmt(r.pyr_z_auto?.metrics?.hc_avg_mT, 2, "mT")} · |M<sub>r</sub>| = ${fmt(r.pyr_z_auto?.metrics?.mr_abs, 3)} · Area ${fmt(r.pyr_z_auto?.metrics?.loop_area_mT, 1, "mT")}</span>
          <span><strong>GPU Provenance:</strong> fallback=0 · H2D=0 B · cuDSS P2</span>
        `;
      } else {
        footer.innerHTML = `
          <span><strong>Clean [100]:</strong> H<sub>c</sub> = ${fmt(r.pyr_x_auto?.metrics?.hc_avg_mT, 2, "mT")}</span>
          <span><strong>Voronoi Grains:</strong> H<sub>c</sub> = ${fmt(r.pyr_x_grains?.metrics?.hc_avg_mT, 2, "mT")} (−48%)</span>
          <span><strong>Corner Spot:</strong> H<sub>c</sub> = ${fmt(r.pyr_x_spot?.metrics?.hc_avg_mT, 2, "mT")} (−33%, H<sub>eb</sub> ${fmtSigned(r.pyr_x_spot?.metrics?.h_eb_mT, 2, "mT")})</span>
          <span><strong>Spin Injection STT:</strong> H<sub>c</sub><sup>+</sup>/H<sub>c</sub><sup>−</sup> = ${fmtSigned(r.pyr_x_stt?.metrics?.hc_pos_mT, 1)}/${fmtSigned(r.pyr_x_stt?.metrics?.hc_neg_mT, 1, "mT")} (H<sub>eb</sub> ${fmtSigned(r.pyr_x_stt?.metrics?.h_eb_mT, 2, "mT")})</span>
        `;
      }
    }

    let plotBox = { left: 66, top: 24, right: 20, bottom: 48, w: 600, h: 360 };
    let hitItems = [];

    function draw() {
      const pal = palette();
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const cssW = Math.max(320, stage.clientWidth || 720);
      const cssH = 450;
      canvas.width = Math.round(cssW * dpr);
      canvas.height = Math.round(cssH * dpr);
      const ctx = canvas.getContext("2d");
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

      ctx.fillStyle = pal.panelBg;
      ctx.fillRect(0, 0, cssW, cssH);

      plotBox = {
        left: 64,
        top: 22,
        right: 20,
        bottom: 48,
        w: cssW - 84,
        h: cssH - 70,
      };
      const toX = (h) => plotBox.left + ((h - state.xMin) / (state.xMax - state.xMin)) * plotBox.w;
      const toY = (m) => plotBox.top + ((state.yMax - m) / (state.yMax - state.yMin)) * plotBox.h;

      // Grid
      const xTicks = niceTicks(state.xMin, state.xMax, 8);
      const yTicks = niceTicks(state.yMin, state.yMax, 6);
      ctx.strokeStyle = pal.grid;
      ctx.lineWidth = 1;
      for (const xt of xTicks) {
        const px = toX(xt);
        if (px < plotBox.left - 1 || px > plotBox.left + plotBox.w + 1) continue;
        ctx.beginPath();
        ctx.moveTo(px, plotBox.top);
        ctx.lineTo(px, plotBox.top + plotBox.h);
        ctx.stroke();
      }
      for (const yt of yTicks) {
        const py = toY(yt);
        if (py < plotBox.top - 1 || py > plotBox.top + plotBox.h + 1) continue;
        ctx.beginPath();
        ctx.moveTo(plotBox.left, py);
        ctx.lineTo(plotBox.left + plotBox.w, py);
        ctx.stroke();
      }

      // Zero axes
      ctx.strokeStyle = pal.border;
      ctx.lineWidth = 1.2;
      if (state.xMin <= 0 && state.xMax >= 0) {
        const zx = toX(0);
        ctx.beginPath();
        ctx.moveTo(zx, plotBox.top);
        ctx.lineTo(zx, plotBox.top + plotBox.h);
        ctx.stroke();
      }
      if (state.yMin <= 0 && state.yMax >= 0) {
        const zy = toY(0);
        ctx.beginPath();
        ctx.moveTo(plotBox.left, zy);
        ctx.lineTo(plotBox.left + plotBox.w, zy);
        ctx.stroke();
      }

      // Clip & plot series
      ctx.save();
      ctx.beginPath();
      ctx.rect(plotBox.left, plotBox.top, plotBox.w, plotBox.h);
      ctx.clip();

      hitItems = [];
      const active = seriesList(pal);
      for (const s of active) {
        const pts = s.run.points || [];
        if (pts.length === 0) continue;

        ctx.save();
        ctx.strokeStyle = s.color;
        ctx.lineWidth = s.width;
        ctx.setLineDash(s.dash);
        ctx.beginPath();
        pts.forEach((p, i) => {
          const px = toX(p.h);
          const py = toY(p.m_par);
          if (i === 0) ctx.moveTo(px, py);
          else ctx.lineTo(px, py);
        });
        ctx.stroke();
        ctx.restore();

        // Optional m_z * 5 vortex core overlay (for in-plane runs)
        if (state.showMz && s.run.axis_kind !== "oop_z") {
          ctx.save();
          ctx.strokeStyle = s.color;
          ctx.globalAlpha = 0.55;
          ctx.lineWidth = 1.4;
          ctx.setLineDash([2, 3]);
          ctx.beginPath();
          pts.forEach((p, i) => {
            const px = toX(p.h);
            const py = toY(Math.max(-1.08, Math.min(1.08, p.mz * 5.0)));
            if (i === 0) ctx.moveTo(px, py);
            else ctx.lineTo(px, py);
          });
          ctx.stroke();
          ctx.restore();
        }

        // Subtle point dots
        ctx.fillStyle = s.color;
        for (const p of pts) {
          const px = toX(p.h);
          const py = toY(p.m_par);
          if (px < plotBox.left - 8 || px > plotBox.left + plotBox.w + 8) continue;
          ctx.beginPath();
          ctx.arc(px, py, 2.2, 0, Math.PI * 2);
          ctx.fill();
          hitItems.push({ kind: "point", x: px, y: py, s, p });
        }

        // Supervisor event markers
        if (state.showEvents && s.markers && Array.isArray(s.run.events)) {
          for (const ev of s.run.events) {
            if (ev.action !== "rollback_and_shrink" && ev.outcome !== "advisory" && ev.detector !== "preflight") continue;
            // Find closest accepted point on matching branch
            let best = null;
            let bestD = Infinity;
            for (const p of pts) {
              if (ev.branch_id && p.branch !== ev.branch_id) continue;
              const d = Math.abs(p.h - ev.field_mT);
              if (d < bestD) {
                bestD = d;
                best = p;
              }
            }
            if (!best) continue;
            const px = toX(ev.field_mT);
            const py = toY(best.m_par);
            if (px < plotBox.left || px > plotBox.left + plotBox.w) continue;
            const isPre = ev.detector === "preflight";
            drawMarker(
              ctx,
              px,
              py,
              isPre ? 5 : 4.2,
              isPre ? "diamond" : "triangle",
              isPre ? pal.mauve : pal.red,
              pal.panelBg,
            );
            hitItems.push({ kind: "event", x: px, y: py, s, ev, p: best });
          }
        }
      }
      ctx.restore();

      // Frame border
      ctx.strokeStyle = pal.border;
      ctx.lineWidth = 1;
      ctx.strokeRect(plotBox.left, plotBox.top, plotBox.w, plotBox.h);

      // Tick labels
      ctx.fillStyle = pal.textSec;
      ctx.font = `11px ${pal.mono}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "top";
      for (const xt of xTicks) {
        const px = toX(xt);
        if (px < plotBox.left - 2 || px > plotBox.left + plotBox.w + 2) continue;
        ctx.fillText(fmt(xt, 0), px, plotBox.top + plotBox.h + 6);
      }
      ctx.textAlign = "right";
      ctx.textBaseline = "middle";
      for (const yt of yTicks) {
        const py = toY(yt);
        if (py < plotBox.top - 2 || py > plotBox.top + plotBox.h + 2) continue;
        ctx.fillText(fmt(yt, 1), plotBox.left - 8, py);
      }

      // Axis titles
      ctx.fillStyle = pal.text;
      ctx.font = `600 12px ${pal.font}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "bottom";
      ctx.fillText("Applied Field \u03bc\u2080H (mT)", plotBox.left + plotBox.w / 2, cssH - 6);
      ctx.save();
      ctx.translate(16, plotBox.top + plotBox.h / 2);
      ctx.rotate(-Math.PI / 2);
      ctx.textBaseline = "top";
      ctx.fillText("Projected Magnetization \u27e8m\u2225\u27e9 = \u27e8m\u27e9 \u00b7 u_H", 0, 0);
      ctx.restore();

      // Legend card
      const legW = Math.min(280, plotBox.w * 0.44);
      const legH = 14 + active.length * 18;
      const legX = plotBox.left + 10;
      const legY = plotBox.top + 10;
      drawRoundedCard(ctx, legX, legY, legW, legH, pal.cardBg, pal.border, 6);
      ctx.font = `11px ${pal.font}`;
      ctx.textAlign = "left";
      ctx.textBaseline = "middle";
      active.forEach((s, idx) => {
        const ly = legY + 14 + idx * 18;
        ctx.save();
        ctx.strokeStyle = s.color;
        ctx.lineWidth = s.width;
        ctx.setLineDash(s.dash);
        ctx.beginPath();
        ctx.moveTo(legX + 10, ly);
        ctx.lineTo(legX + 28, ly);
        ctx.stroke();
        ctx.restore();
        ctx.fillStyle = pal.text;
        ctx.fillText(s.label, legX + 34, ly);
      });

      // Hover tooltip
      if (state.hover) {
        const h = state.hover;
        ctx.save();
        ctx.strokeStyle = pal.text;
        ctx.lineWidth = 1.5;
        ctx.beginPath();
        ctx.arc(h.x, h.y, 6.5, 0, Math.PI * 2);
        ctx.stroke();
        ctx.restore();

        const lines =
          h.kind === "event"
            ? [
                `${h.s.run.label}`,
                `Supervisor #${h.ev.seq} (${h.ev.detector})`,
                `H = ${fmtSigned(h.ev.field_mT, 2, "mT")} · ${h.ev.action} → ${h.ev.outcome}`,
                String(h.ev.message || "").slice(0, 62),
              ]
            : [
                `${h.s.run.label} (${h.p.branch})`,
                `H = ${fmtSigned(h.p.h, 2, "mT")} · m\u2225 = ${fmtSigned(h.p.m_par, 4)}`,
                `m = (${fmtSigned(h.p.mx, 3)}, ${fmtSigned(h.p.my, 3)}, ${fmtSigned(h.p.mz, 3)})`,
                `E_tot = ${fmt(h.p.e_tot_aJ, 2, "aJ")} · E_struct = ${fmt(h.p.e_struct_aJ, 2, "aJ")} · steps = ${h.p.steps}`,
              ];
        ctx.font = `11px ${pal.mono}`;
        const tw = Math.max(...lines.map((l) => ctx.measureText(l).width)) + 20;
        const th = 14 + lines.length * 16;
        let tx = h.x + 14;
        let ty = h.y - th - 10;
        if (tx + tw > cssW - 10) tx = h.x - tw - 14;
        if (ty < 10) ty = h.y + 14;
        drawRoundedCard(ctx, tx, ty, tw, th, pal.cardBg, pal.border, 6);
        lines.forEach((ln, i) => {
          ctx.fillStyle = i === 0 ? h.s.color : pal.text;
          ctx.font = i === 0 ? `600 11px ${pal.font}` : `11px ${pal.mono}`;
          ctx.textAlign = "left";
          ctx.textBaseline = "top";
          ctx.fillText(ln, tx + 10, ty + 8 + i * 16);
        });
      }
      updateFooter();
    }

    // Interactions
    header.querySelectorAll("[data-view]").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.view = btn.dataset.view;
        applyDefaultRangeForView(state.view);
        header.querySelectorAll("[data-view]").forEach((b) => b.classList.toggle("is-active", b === btn));
        draw();
      });
    });
    header.querySelectorAll("[data-flag]").forEach((inp) => {
      inp.addEventListener("change", () => {
        state[inp.dataset.flag] = inp.checked;
        draw();
      });
    });
    header.querySelectorAll("[data-zoom]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const z = btn.dataset.zoom;
        if (z === "ip") {
          state.xMin = -130;
          state.xMax = 130;
        } else if (z === "flanks") {
          state.xMin = -95;
          state.xMax = 95;
        } else {
          state.xMin = -740;
          state.xMax = 740;
        }
        state.yMin = -1.12;
        state.yMax = 1.12;
        draw();
      });
    });

    canvas.addEventListener("mousemove", (e) => {
      const rect = canvas.getBoundingClientRect();
      const mx = e.clientX - rect.left;
      const my = e.clientY - rect.top;
      if (state.dragging) {
        const dx = ((mx - state.dragStartX) / plotBox.w) * (state.dragXMax - state.dragXMin);
        const dy = ((my - state.dragStartY) / plotBox.h) * (state.dragYMax - state.dragYMin);
        state.xMin = state.dragXMin - dx;
        state.xMax = state.dragXMax - dx;
        state.yMin = state.dragYMin + dy;
        state.yMax = state.dragYMax + dy;
        draw();
        return;
      }
      let best = null;
      let bestD = 16;
      for (const it of hitItems) {
        const d = Math.hypot(it.x - mx, it.y - my) - (it.kind === "event" ? 2.5 : 0);
        if (d < bestD) {
          bestD = d;
          best = it;
        }
      }
      state.hover = best;
      draw();
    });
    canvas.addEventListener("mouseleave", () => {
      state.dragging = false;
      state.hover = null;
      draw();
    });
    canvas.addEventListener("mousedown", (e) => {
      const rect = canvas.getBoundingClientRect();
      state.dragging = true;
      state.dragStartX = e.clientX - rect.left;
      state.dragStartY = e.clientY - rect.top;
      state.dragXMin = state.xMin;
      state.dragXMax = state.xMax;
      state.dragYMin = state.yMin;
      state.dragYMax = state.yMax;
    });
    window.addEventListener("mouseup", () => {
      state.dragging = false;
    });
    canvas.addEventListener(
      "wheel",
      (e) => {
        e.preventDefault();
        const rect = canvas.getBoundingClientRect();
        const mx = e.clientX - rect.left;
        const fx = Math.max(0, Math.min(1, (mx - plotBox.left) / plotBox.w));
        const factor = e.deltaY > 0 ? 1.18 : 1 / 1.18;
        const spanX = Math.max(10, Math.min(2000, (state.xMax - state.xMin) * factor));
        const hCenter = state.xMin + fx * (state.xMax - state.xMin);
        state.xMin = hCenter - fx * spanX;
        state.xMax = hCenter + (1 - fx) * spanX;
        draw();
      },
      { passive: false },
    );

    const ro = new ResizeObserver(draw);
    ro.observe(stage);
    draw();
    return draw;
  }

  // =========================================================================
  // FIGURE 2: Synchronized Energy, Adaptive Step & Dual 3D Pyramid Slices
  // =========================================================================
  function mountPyramidSliceInspector(root, data) {
    root.innerHTML = "";
    const runKeys = [
      "pyr_x_stt",
      "pyr_x_auto",
      "pyr_diag_auto",
      "pyr_z_auto",
      "pyr_x_grains",
      "pyr_x_spot",
      "pyr_x_off",
    ].filter((k) => data.runs && data.runs[k]);

    const state = {
      runKey: runKeys[0] || "pyr_x_auto",
      selectedIdx: 0,
    };

    function currentRun() {
      return (data.runs && data.runs[state.runKey]) || { points: [], events: [], snapshots: [] };
    }

    function selectInterestingPoint(run) {
      const pts = run.points || [];
      if (pts.length === 0) return 0;
      // Pick the peak |mz| vortex-core point if it's an in-plane run, else remanence
      if (run.axis_kind !== "oop_z") {
        let best = 0;
        let bestVal = -1;
        pts.forEach((p, i) => {
          const score = Math.abs(p.mz) + 0.25 * (1 - Math.abs(p.m_par));
          if (score > bestVal) {
            bestVal = score;
            best = i;
          }
        });
        return best;
      }
      return pts.reduce((best, p, i) => (Math.abs(p.h) < Math.abs(pts[best].h) ? i : best), 0);
    }

    state.selectedIdx = selectInterestingPoint(currentRun());

    const header = document.createElement("div");
    header.className = "fm-doc-fig__header";
    const optionsHtml = runKeys
      .map((k) => `<option value="${k}">${data.runs[k].label}</option>`)
      .join("");
    header.innerHTML = `
      <div class="fm-doc-fig__title">
        <strong>Interactive Figure 2 — Synchronized Energies, Adaptive Step & 3D Pyramid Cross-Sections</strong>
        <span class="fm-doc-fig__badge">REAL 3D FEM SLICES · XY BASE + XZ APEX TRIANGLE</span>
      </div>
      <div class="fm-doc-fig__controls">
        <label class="fm-doc-fig__slider">
          <span>Run:</span>
          <select data-run-select class="fm-doc-fig__btn">${optionsHtml}</select>
        </label>
        <label class="fm-doc-fig__slider">
          <span>Point:</span>
          <input type="range" min="0" max="60" value="0" data-point-slider />
          <strong data-point-readout>#0</strong>
        </label>
        <div class="fm-doc-fig__seg">
          <button type="button" class="fm-doc-fig__btn" data-jump="vortex">Peak Switching / Vortex</button>
          <button type="button" class="fm-doc-fig__btn" data-jump="rem">Remanence (H = 0)</button>
        </div>
      </div>
    `;

    const selectEl = header.querySelector("[data-run-select]");
    const sliderEl = header.querySelector("[data-point-slider]");
    const readoutEl = header.querySelector("[data-point-readout]");

    const stage = document.createElement("div");
    stage.className = "fm-doc-fig__stage";
    const canvas = document.createElement("canvas");
    canvas.style.width = "100%";
    canvas.style.height = "500px";
    canvas.style.display = "block";
    canvas.style.cursor = "pointer";
    stage.appendChild(canvas);

    const footer = document.createElement("div");
    footer.className = "fm-doc-fig__footer";

    const caption = document.createElement("p");
    caption.className = "fm-doc-fig__caption";
    caption.innerHTML =
      "Scrub the slider (or click directly on the energy/step panels) to inspect the real 3D tetrahedral FEM magnetization state across every field step. " +
      "The <strong>basal <code>xy</code> square cross-section</strong> (<code>z ≈ 5 nm</code>, HSL in-plane angle wheel; lighter = <code>+m<sub>z</sub></code>, darker = <code>−m<sub>z</sub></code>) and the " +
      "<strong>vertical <code>xz</code> triangular apex cut</strong> (<code>y = 0</code>, <code>200 × 50 nm</code>) reveal sloped-face curling, corner nucleation, and 3D vortex core columns.";

    root.append(header, stage, footer, caption);

    let leftBox = { x: 56, w: 360 };

    function syncControls() {
      const run = currentRun();
      const maxIdx = Math.max(0, (run.points?.length || 1) - 1);
      sliderEl.max = String(maxIdx);
      state.selectedIdx = Math.max(0, Math.min(maxIdx, state.selectedIdx));
      sliderEl.value = String(state.selectedIdx);
      const pt = run.points?.[state.selectedIdx];
      readoutEl.textContent = pt
        ? `#${state.selectedIdx} (H = ${fmtSigned(pt.h, 1, "mT")}, m\u2225 = ${fmtSigned(pt.m_par, 3)})`
        : "#0";
    }

    function drawArrow(ctx, cx, cy, vx, vy, len, col) {
      const mag = Math.hypot(vx, vy);
      if (mag < 0.05) return;
      const ux = (vx / mag) * len;
      const uy = (vy / mag) * len;
      ctx.strokeStyle = col;
      ctx.lineWidth = 1.1;
      ctx.beginPath();
      ctx.moveTo(cx - ux * 0.45, cy - uy * 0.45);
      ctx.lineTo(cx + ux * 0.55, cy + uy * 0.55);
      ctx.stroke();
      const ang = Math.atan2(uy, ux);
      ctx.beginPath();
      ctx.moveTo(cx + ux * 0.55, cy + uy * 0.55);
      ctx.lineTo(cx + ux * 0.55 - 3.2 * Math.cos(ang - 0.5), cy + uy * 0.55 - 3.2 * Math.sin(ang - 0.5));
      ctx.lineTo(cx + ux * 0.55 - 3.2 * Math.cos(ang + 0.5), cy + uy * 0.55 - 3.2 * Math.sin(ang + 0.5));
      ctx.closePath();
      ctx.fillStyle = col;
      ctx.fill();
    }

    function draw() {
      syncControls();
      const pal = palette();
      const run = currentRun();
      const pts = run.points || [];
      const pt = pts[state.selectedIdx] || null;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const cssW = Math.max(320, stage.clientWidth || 720);
      const narrow = cssW < 760;
      const sideBySideSlices = narrow && cssW >= 480;

      const leftW = narrow ? cssW - 74 : Math.round(cssW * 0.55) - 62;
      leftBox = { x: 56, w: leftW };
      const eTop = 28;
      const eH = narrow ? 182 : 195;
      const sTop = eTop + eH + 40;
      const sH = narrow ? 172 : 185;

      // Pre-compute 3D cross-section geometry so canvas height NEVER clips at any width
      let xySize, xyX, xyY, xzW, xzH, xzX, xzY, cssH;
      if (!narrow) {
        const rX = leftBox.x + leftBox.w + 34;
        const rW = cssW - rX - 20;
        xySize = Math.min(205, rW);
        xyX = rX + Math.max(0, (rW - xySize) / 2);
        xyY = 30;
        xzW = Math.min(260, rW);
        xzH = Math.round(xzW * 0.48);
        xzX = rX + Math.max(0, (rW - xzW) / 2);
        xzY = xyY + xySize + 44;
        cssH = Math.max(500, xzY + xzH + 28);
      } else if (sideBySideSlices) {
        const rowTop = sTop + sH + 62;
        const padX = 20;
        const gap = 22;
        const colW = Math.floor((cssW - 2 * padX - gap) / 2);
        xySize = Math.min(198, colW - 8);
        xyX = padX + Math.floor((colW - xySize) / 2);
        xyY = rowTop;
        xzW = Math.min(260, colW - 6);
        xzH = Math.round(xzW * 0.48);
        xzX = padX + colW + gap + Math.floor((colW - xzW) / 2);
        xzY = rowTop + Math.max(16, Math.floor((xySize - xzH) / 2));
        cssH = Math.max(xyY + xySize, xzY + xzH) + 30;
      } else {
        const rX = 24;
        const rW = cssW - 48;
        xySize = Math.min(205, rW);
        xyX = rX + Math.max(0, (rW - xySize) / 2);
        xyY = sTop + sH + 62;
        xzW = Math.min(260, rW);
        xzH = Math.round(xzW * 0.48);
        xzX = rX + Math.max(0, (rW - xzW) / 2);
        xzY = xyY + xySize + 48;
        cssH = xzY + xzH + 30;
      }

      canvas.style.height = `${cssH}px`;
      canvas.width = Math.round(cssW * dpr);
      canvas.height = Math.round(cssH * dpr);
      const ctx = canvas.getContext("2d");
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

      ctx.fillStyle = pal.panelBg;
      ctx.fillRect(0, 0, cssW, cssH);

      const n = Math.max(1, pts.length);
      const toIX = (i) => leftBox.x + (n > 1 ? (i / (n - 1)) * leftBox.w : 0);

      // --- Panel A: Energy Decomposition ---
      ctx.fillStyle = pal.text;
      ctx.font = `600 11.5px ${pal.font}`;
      ctx.textAlign = "left";
      ctx.textBaseline = "bottom";
      ctx.fillText("Micromagnetic Energy Decomposition (aJ = 10\u207b\u00b9\u2078 J)", leftBox.x, eTop - 6);

      const eVals = [];
      for (const p of pts) {
        if (p.e_tot_aJ !== null) eVals.push(p.e_tot_aJ);
        if (p.e_z_aJ !== null) eVals.push(p.e_z_aJ);
        if (p.e_struct_aJ !== null) eVals.push(p.e_struct_aJ);
      }
      const eMin = eVals.length ? Math.min(...eVals) - 4 : -50;
      const eMax = eVals.length ? Math.max(...eVals) + 4 : 50;
      const toEY = (v) => eTop + ((eMax - v) / (eMax - eMin)) * eH;

      const eTicks = niceTicks(eMin, eMax, 5);
      ctx.strokeStyle = pal.grid;
      ctx.lineWidth = 1;
      for (const t of eTicks) {
        const y = toEY(t);
        if (y < eTop - 1 || y > eTop + eH + 1) continue;
        ctx.beginPath();
        ctx.moveTo(leftBox.x, y);
        ctx.lineTo(leftBox.x + leftBox.w, y);
        ctx.stroke();
        ctx.fillStyle = pal.textSec;
        ctx.font = `10px ${pal.mono}`;
        ctx.textAlign = "right";
        ctx.textBaseline = "middle";
        ctx.fillText(fmt(t, 0), leftBox.x - 6, y);
      }

      const curves = [
        { k: "e_tot_aJ", lbl: "E_tot", col: pal.blue, w: 2.3 },
        { k: "e_z_aJ", lbl: "E_Zeeman", col: pal.peach, w: 1.7 },
        { k: "e_struct_aJ", lbl: "E_struct (demag+ex+ani)", col: pal.mauve, w: 1.9 },
      ];
      for (const c of curves) {
        ctx.save();
        ctx.strokeStyle = c.col;
        ctx.lineWidth = c.w;
        ctx.beginPath();
        let started = false;
        pts.forEach((p, i) => {
          const val = p[c.k];
          if (val === null || val === undefined) return;
          const px = toIX(i);
          const py = toEY(val);
          if (!started) {
            ctx.moveTo(px, py);
            started = true;
          } else ctx.lineTo(px, py);
        });
        ctx.stroke();
        ctx.restore();
      }
      ctx.strokeStyle = pal.border;
      ctx.strokeRect(leftBox.x, eTop, leftBox.w, eH);

      // Inline energy legend inside a subtle translucent halo pill with clean right inset
      ctx.font = `600 10px ${pal.font}`;
      const legendItems = curves.map((c) => ({
        col: c.col,
        lbl: leftBox.w < 430 && c.k === "e_struct_aJ" ? "E_struct" : c.lbl,
      }));
      const totalLegendW =
        legendItems.reduce((acc, it) => acc + ctx.measureText(it.lbl).width, 0) +
        (legendItems.length - 1) * 12 +
        14;
      const pillX = leftBox.x + leftBox.w - totalLegendW - 8;
      const pillY = eTop + 4;
      drawRoundedCard(ctx, pillX, pillY, totalLegendW, 18, pal.halo, pal.border, 4);
      ctx.textAlign = "right";
      ctx.textBaseline = "middle";
      let lx = pillX + totalLegendW - 7;
      for (let i = legendItems.length - 1; i >= 0; i--) {
        ctx.fillStyle = legendItems[i].col;
        ctx.fillText(legendItems[i].lbl, lx, pillY + 9.5);
        lx -= ctx.measureText(legendItems[i].lbl).width + 12;
      }

      // --- Panel B: Adaptive |dH_i| & Out-of-Plane m_z(i) ---
      ctx.fillStyle = pal.text;
      ctx.font = `600 11.5px ${pal.font}`;
      ctx.textAlign = "left";
      ctx.textBaseline = "bottom";
      ctx.fillText("Adaptive Step Size |\u0394H_i| (mT, teal bars) & \u27e8m_z\u27e9 (orange curve)", leftBox.x, sTop - 6);

      const dhs = pts.map((p, i) => (i === 0 ? 0 : Math.abs(p.h - pts[i - 1].h)));
      const maxDh = Math.max(10, ...dhs) * 1.15;
      const toSY = (v) => sTop + (1 - v / maxDh) * sH;
      const sTicks = niceTicks(0, maxDh, 4);
      ctx.strokeStyle = pal.grid;
      for (const t of sTicks) {
        const y = toSY(t);
        if (y < sTop - 1 || y > sTop + sH + 1) continue;
        ctx.beginPath();
        ctx.moveTo(leftBox.x, y);
        ctx.lineTo(leftBox.x + leftBox.w, y);
        ctx.stroke();
        ctx.fillStyle = pal.textSec;
        ctx.font = `10px ${pal.mono}`;
        ctx.textAlign = "right";
        ctx.textBaseline = "middle";
        ctx.fillText(fmt(t, 0), leftBox.x - 6, y);
      }

      const barW = Math.max(2, Math.min(8, leftBox.w / Math.max(1, n) - 1));
      ctx.fillStyle = pal.teal;
      ctx.globalAlpha = 0.72;
      dhs.forEach((dh, i) => {
        if (dh <= 0) return;
        const px = toIX(i) - barW / 2;
        const py = toSY(dh);
        ctx.fillRect(px, py, barW, sTop + sH - py);
      });
      ctx.globalAlpha = 1;

      // Overlay m_z(i) scaled to panel height
      const mzAbsMax = Math.max(0.05, ...pts.map((p) => Math.abs(p.mz || 0)));
      ctx.save();
      ctx.strokeStyle = pal.peach;
      ctx.lineWidth = 2.0;
      ctx.beginPath();
      pts.forEach((p, i) => {
        const px = toIX(i);
        const norm = 0.5 - 0.44 * ((p.mz || 0) / mzAbsMax);
        const py = sTop + norm * sH;
        if (i === 0) ctx.moveTo(px, py);
        else ctx.lineTo(px, py);
      });
      ctx.stroke();
      ctx.restore();

      ctx.strokeStyle = pal.border;
      ctx.strokeRect(leftBox.x, sTop, leftBox.w, sH);

      // Point index ticks
      const iTicks = niceTicks(0, Math.max(1, n - 1), 6);
      ctx.fillStyle = pal.textSec;
      ctx.font = `10px ${pal.mono}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "top";
      for (const it of iTicks) {
        if (it < 0 || it > n - 1) continue;
        ctx.fillText(String(Math.round(it)), toIX(it), sTop + sH + 5);
      }
      ctx.fillStyle = pal.text;
      ctx.font = `600 11px ${pal.font}`;
      ctx.fillText("Accepted Sweep Point Index i", leftBox.x + leftBox.w / 2, sTop + sH + 22);

      // Scrubber line across Panel A & B
      const scrubX = toIX(state.selectedIdx);
      ctx.save();
      ctx.strokeStyle = pal.red;
      ctx.lineWidth = 1.4;
      ctx.setLineDash([4, 3]);
      ctx.beginPath();
      ctx.moveTo(scrubX, eTop);
      ctx.lineTo(scrubX, eTop + eH);
      ctx.moveTo(scrubX, sTop);
      ctx.lineTo(scrubX, sTop + sH);
      ctx.stroke();
      ctx.restore();

      // --- 3D FEM cross-sections: Nearest real snapshot (XY base + XZ apex triangle) ---
      let snap = null;
      if (Array.isArray(run.snapshots) && run.snapshots.length > 0) {
        snap = run.snapshots.reduce((best, s) =>
          Math.abs(s.point_index - state.selectedIdx) < Math.abs(best.point_index - state.selectedIdx) ? s : best,
        );
      }

      // Basal XY slice (square 200x200 nm)
      ctx.fillStyle = pal.text;
      ctx.font = `600 11px ${pal.font}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "bottom";
      ctx.fillText(
        `Basal xy (z \u2248 5 nm)${snap ? ` · #${snap.point_index}, ${fmtSigned(snap.field_mT, 1, "mT")}` : ""}`,
        xyX + xySize / 2,
        xyY - 6,
      );

      if (snap && snap.xy) {
        const { nx, ny, mx, my, mz } = snap.xy;
        const cw = xySize / nx;
        const ch = xySize / ny;
        for (let j = 0; j < ny; j++) {
          for (let i = 0; i < nx; i++) {
            const idx = j * nx + i;
            const [r, g, b] = angleToRgb(mx[idx], my[idx], mz[idx]);
            ctx.fillStyle = `rgb(${r},${g},${b})`;
            // Flip y so +y is upward
            const py = xyY + (ny - 1 - j) * ch;
            const px = xyX + i * cw;
            ctx.fillRect(px, py, cw + 0.5, ch + 0.5);
            if (i % 2 === 0 && j % 2 === 0) {
              drawArrow(ctx, px + cw * 0.5, py + ch * 0.5, mx[idx], -my[idx], cw * 1.15, "rgba(255,255,255,0.88)");
            }
          }
        }
        // Highlight corner NucleationSpot location for pyr_x_spot
        if (state.runKey === "pyr_x_spot") {
          const sx = xyX + 0.15 * xySize;
          const sy = xyY + (1 - 0.15) * xySize;
          const sr = (35 / 200) * xySize;
          ctx.save();
          ctx.strokeStyle = "#ffffff";
          ctx.lineWidth = 2;
          ctx.setLineDash([4, 3]);
          ctx.beginPath();
          ctx.arc(sx, sy, sr, 0, Math.PI * 2);
          ctx.stroke();
          ctx.restore();
        }
      }
      ctx.strokeStyle = pal.border;
      ctx.lineWidth = 1.2;
      ctx.strokeRect(xyX, xyY, xySize, xySize);

      // Vertical XZ pyramid apex triangle (200 nm x 50 nm, exaggerated vertically for readability)
      ctx.fillStyle = pal.text;
      ctx.font = `600 11px ${pal.font}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "bottom";
      ctx.fillText("Vertical xz Apex Cut (y = 0, 200 \u00d7 50 nm)", xzX + xzW / 2, xzY - 6);

      // Clip to exact pyramid triangle
      ctx.save();
      ctx.beginPath();
      ctx.moveTo(xzX, xzY + xzH);
      ctx.lineTo(xzX + xzW, xzY + xzH);
      ctx.lineTo(xzX + xzW / 2, xzY);
      ctx.closePath();
      ctx.fillStyle = pal.bg;
      ctx.fill();
      ctx.clip();

      if (snap && snap.xz) {
        const { nx, nz, mx, my, mz } = snap.xz;
        const cw = xzW / nx;
        const ch = xzH / nz;
        for (let k = 0; k < nz; k++) {
          for (let i = 0; i < nx; i++) {
            const idx = k * nx + i;
            if (mx[idx] === null || mx[idx] === undefined) continue;
            const [r, g, b] = angleToRgb(mx[idx], my[idx], mz[idx]);
            ctx.fillStyle = `rgb(${r},${g},${b})`;
            const px = xzX + i * cw;
            const py = xzY + (nz - 1 - k) * ch;
            ctx.fillRect(px - 1, py - 1, cw + 2, ch + 2);
            if (i % 2 === 0) {
              drawArrow(ctx, px + cw * 0.5, py + ch * 0.5, mx[idx], -mz[idx], Math.min(cw, ch) * 0.95, "rgba(255,255,255,0.9)");
            }
          }
        }
      }
      ctx.restore();

      // Triangle outline + apex annotation
      ctx.strokeStyle = pal.text;
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      ctx.moveTo(xzX, xzY + xzH);
      ctx.lineTo(xzX + xzW, xzY + xzH);
      ctx.lineTo(xzX + xzW / 2, xzY);
      ctx.closePath();
      ctx.stroke();

      ctx.fillStyle = pal.textSec;
      ctx.font = `10px ${pal.mono}`;
      ctx.textAlign = "left";
      ctx.textBaseline = "top";
      ctx.fillText("\u2212100 nm", xzX, xzY + xzH + 5);
      ctx.textAlign = "right";
      ctx.fillText("+100 nm", xzX + xzW, xzY + xzH + 5);
      ctx.textAlign = "center";
      ctx.fillText("z = 0 (base) \u2192 50 nm (apex)", xzX + xzW / 2, xzY + xzH + 5);

      const sum = run.supervisor_summary || {};
      const regimeLabel = sum.energy_lyapunov_enabled === false ? "Non-conservative (STT)" : sum.mode ? "Deterministic T=0" : "Supervisor Off";
      footer.innerHTML = pt
        ? `
          <span><strong>Point #${state.selectedIdx} (${pt.branch}):</strong> H = ${fmtSigned(pt.h, 2, "mT")}</span>
          <span><strong>m<sub>avg</sub>:</strong> (${fmtSigned(pt.mx, 3)}, ${fmtSigned(pt.my, 3)}, ${fmtSigned(pt.mz, 3)})</span>
          <span><strong>E<sub>tot</sub> / E<sub>struct</sub>:</strong> ${fmt(pt.e_tot_aJ, 2, "aJ")} / ${fmt(pt.e_struct_aJ, 2, "aJ")}</span>
          <span><strong>Supervisor:</strong> ${regimeLabel} · Rollbacks ${sum.rollbacks ?? 0} · Grows ${sum.step_grows ?? 0}</span>
        `
        : "";
    }

    selectEl.addEventListener("change", () => {
      state.runKey = selectEl.value;
      state.selectedIdx = selectInterestingPoint(currentRun());
      draw();
    });
    sliderEl.addEventListener("input", () => {
      state.selectedIdx = Number(sliderEl.value);
      draw();
    });
    header.querySelectorAll("[data-jump]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const run = currentRun();
        const pts = run.points || [];
        if (btn.dataset.jump === "vortex") {
          state.selectedIdx = selectInterestingPoint(run);
        } else {
          state.selectedIdx = pts.reduce((best, p, i) => (Math.abs(p.h) < Math.abs(pts[best].h) ? i : best), 0);
        }
        draw();
      });
    });
    canvas.addEventListener("click", (e) => {
      const rect = canvas.getBoundingClientRect();
      const mx = e.clientX - rect.left;
      if (mx >= leftBox.x && mx <= leftBox.x + leftBox.w) {
        const n = Math.max(1, (currentRun().points || []).length);
        const f = Math.max(0, Math.min(1, (mx - leftBox.x) / leftBox.w));
        state.selectedIdx = Math.round(f * (n - 1));
        draw();
      }
    });

    const ro = new ResizeObserver(draw);
    ro.observe(stage);
    draw();
    return draw;
  }

  function bootAllPyramidFigures() {
    const nodes = Array.from(document.querySelectorAll("[data-fm-pyramid-hysteresis]"));
    if (nodes.length === 0) return;
    const redrawers = [];
    for (const el of nodes) {
      const kind = el.dataset.fmPyramidHysteresis;
      const url = resolveDataUrl(el);
      el.innerHTML = `<div class="fm-doc-fig__status">Loading 3D Pyramid FEM GPU dataset…</div>`;
      loadData(url)
        .then((data) => {
          let redraw = null;
          if (kind === "loop-explorer") redraw = mountPyramidLoopExplorer(el, data);
          else if (kind === "slice-inspector") redraw = mountPyramidSliceInspector(el, data);
          if (redraw) redrawers.push(redraw);
        })
        .catch((err) => {
          el.innerHTML = `<div class="fm-doc-fig__status">Interactive pyramid figure could not load dataset (${String(err)}).</div>`;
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
    document.addEventListener("DOMContentLoaded", bootAllPyramidFigures, { once: true });
  } else {
    bootAllPyramidFigures();
  }
})();
