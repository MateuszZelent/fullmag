"use client";

import React, { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";

import {
  buildLogoScene,
  buildStandaloneLogoSvg,
  clamp,
  lerp,
  lerpRgb,
  rgbCss,
  scopeSvgIds,
  smoothstep,
  springOut,
  type BrandLogoMode,
  type BrandLogoPreset,
  type BrandLogoTheme,
} from "./fullmagLogoGeometry";
import { FullmagLogoVector } from "./FullmagLogoVector";

export interface FullmagLogoShowcaseProps {
  readonly initialTheme?: BrandLogoTheme;
  readonly initialMode?: BrandLogoMode;
  readonly initialPreset?: BrandLogoPreset;
}

const LAYER_LABELS = [
  "01 · Liquid Glass Chassis",
  "02 · Magnetic Field Bloom",
  "03 · Monolithic Crystal Core",
  "04 · Watertight Hybrid Mesh",
  "05 · Tetra Bevels & Nodes",
  "06 · Liquid-Glass Cover",
] as const;

const MODE_LABELS: ReadonlyArray<readonly [BrandLogoMode, string]> = [
  ["spinwave", "Fala Spinowa ∞"],
  ["vortex", "Wir komórek"],
  ["xiaomi", "Rozkład Xiaomi (6 warstw)"],
  ["atomic", "Rozbicie + Składanie"],
  ["assembled", "Statyczny 3D"],
];

const MODE_TITLES: Record<BrandLogoMode, string> = {
  spinwave: "PROPAGACJA FALI SPINOWEJ (+m_z / −m_z) · ZERO ODDECHU SIATKI",
  vortex: "WIR TWORZENIA Z WOKSELI FDM I TETRAEDRÓW FEM",
  xiaomi: "ROZKŁAD WARSTWOWY CAD 3D (NAJEDŹ MYSZĄ, BY OBRÓCIĆ)",
  atomic: "ROZBICIE NA CZYNNIKI PIERWSZE + SKŁADANIE MAGNETYCZNE",
  assembled: "STATYCZNY LOGOTYP 3D (SZCZELNA SIATKA FDM ↔ DELAUNAY FEM)",
};

const MODE_DURATIONS: Record<Exclude<BrandLogoMode, "assembled">, number> = {
  spinwave: 2.8,
  vortex: 4.2,
  xiaomi: 4.5,
  atomic: 5.6,
};

const PRESET_OPTIONS: ReadonlyArray<readonly [BrandLogoPreset, string, string]> = [
  ["liquid-morph", "3A", "Liquid Glass Tetrahedral"],
  ["magnon-glow", "3B", "Luminous FEM Nodes"],
  ["architectural", "3C", "Pure Architectural"],
];

function wrapPlaneSvg(
  defs: string,
  content: string,
  isPrimary: boolean,
  scopeTag: string,
): string {
  const a11y = isPrimary
    ? 'role="img" aria-label="Fullmag 3D hybrid FDM and Delaunay FEM vector logo"'
    : 'aria-hidden="true"';
  const scopedDefs = defs ? scopeSvgIds(defs, scopeTag) : "";
  const scopedContent = defs ? scopeSvgIds(content, scopeTag) : content;
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 640" ${a11y}>${scopedDefs}${scopedContent}</svg>`;
}

export function FullmagLogoShowcase({
  initialTheme = "dark",
  initialMode = "spinwave",
  initialPreset = "liquid-morph",
}: FullmagLogoShowcaseProps) {
  const rawId = useId();
  const scopePrefix = useMemo(() => rawId.replace(/[^a-zA-Z0-9_-]/g, "u"), [rawId]);

  const [theme, setTheme] = useState<BrandLogoTheme>(initialTheme);
  const [preset, setPreset] = useState<BrandLogoPreset>(initialPreset);
  const [mode, setMode] = useState<BrandLogoMode>(initialMode);
  const [includeFrame, setIncludeFrame] = useState(true);
  const [parallaxEnabled, setParallaxEnabled] = useState(true);
  const [loopEnabled, setLoopEnabled] = useState(true);
  const [reducedMotion, setReducedMotion] = useState(false);
  const [isPlaying, setIsPlaying] = useState(initialMode !== "assembled");
  const [layerVisible, setLayerVisible] = useState<readonly boolean[]>([
    true,
    true,
    true,
    true,
    true,
    true,
  ]);
  const [sliderValue, setSliderValue] = useState(0);

  const scene = useMemo(() => buildLogoScene(preset, theme), [preset, theme]);

  const rigRef = useRef<HTMLDivElement | null>(null);
  const axisRef = useRef<HTMLDivElement | null>(null);
  const planeRefs = useRef<Array<HTMLDivElement | null>>([null, null, null, null, null, null]);

  const progressRef = useRef(0);
  const manualScrubRef = useRef(false);
  const isPlayingRef = useRef(isPlaying);
  const modeRef = useRef(mode);
  const loopRef = useRef(loopEnabled);
  const parallaxRef = useRef(parallaxEnabled);
  const tiltRef = useRef({ x: 0, y: 0, sx: 0, sy: 0 });
  const unitCacheRef = useRef<
    Array<{
      el: Element;
      face: Element | null;
      lat: Element | null;
      meta: (typeof scene.unitMeta)[number];
    }>
  >([]);
  const layerInnersRef = useRef<Array<Element | null>>([]);

  useEffect(() => {
    isPlayingRef.current = isPlaying;
  }, [isPlaying]);
  useEffect(() => {
    modeRef.current = mode;
  }, [mode]);
  useEffect(() => {
    loopRef.current = loopEnabled;
  }, [loopEnabled]);
  useEffect(() => {
    parallaxRef.current = parallaxEnabled;
  }, [parallaxEnabled]);

  useEffect(() => {
    if (typeof window === "undefined" || !window.matchMedia) return;
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)");
    const sync = (matches: boolean) => {
      setReducedMotion(matches);
      if (matches) {
        setIsPlaying(false);
        isPlayingRef.current = false;
      }
    };
    sync(mq.matches);
    const handler = (event: MediaQueryListEvent) => sync(event.matches);
    mq.addEventListener("change", handler);
    return () => mq.removeEventListener("change", handler);
  }, []);

  const renderFrame = useCallback(
    (tRaw: number) => {
      const rigEl = rigRef.current;
      const axisEl = axisRef.current;
      if (!rigEl || !axisEl) return;

      const t = clamp(tRaw, 0, 1);
      const activeMode = modeRef.current;
      const planes = planeRefs.current;
      const inners = layerInnersRef.current;
      const units = unitCacheRef.current;
      const tilt = tiltRef.current;

      setSliderValue(Math.round(t * 1000));

      const resetUnits = () => {
        for (let i = 0; i < units.length; i++) {
          const item = units[i]!;
          item.el.removeAttribute("transform");
          item.el.removeAttribute("opacity");
          item.lat?.removeAttribute("transform");
          item.face?.setAttribute("fill", rgbCss(item.meta.baseFill));
        }
        inners[4]?.setAttribute("opacity", "1");
        const cs = planes[3]?.querySelector(".fm-cross-shadow");
        cs?.removeAttribute("opacity");
      };

      const applySubtleParallax = () => {
        rigEl.dataset.exploded = "false";
        rigEl.dataset.showCallouts = "false";
        axisEl.style.opacity = "0";
        if (
          parallaxRef.current &&
          (Math.abs(tilt.sx) > 0.004 || Math.abs(tilt.sy) > 0.004)
        ) {
          const rx = -tilt.sy * 10;
          const ry = tilt.sx * 12;
          rigEl.style.transform = `rotateX(${rx.toFixed(2)}deg) rotateY(${ry.toFixed(2)}deg)`;
          const microZ = [-10, -4, 0, 5, 9, 14];
          planes.forEach((el, idx) => {
            if (el) el.style.transform = `translate3d(0px, 0px, ${microZ[idx]!}px)`;
            inners[idx]?.setAttribute("opacity", "1");
          });
        } else {
          rigEl.style.transform = "none";
          planes.forEach((el, idx) => {
            if (el) el.style.transform = "none";
            inners[idx]?.setAttribute("opacity", "1");
          });
        }
      };

      if (activeMode === "assembled") {
        applySubtleParallax();
        resetUnits();
        return;
      }

      if (activeMode === "spinwave") {
        /* Pure watertight magnon phase wave (+m_z cyan / -m_z orchid) strictly through
           cell fill colors — zero scaling, zero lifting, zero breathing wobble! */
        applySubtleParallax();
        const tPos = t;
        const tNeg = (t + 0.5) % 1;
        const wAmp = scene.config.waveAmp * 0.82;
        const cs = planes[3]?.querySelector(".fm-cross-shadow");
        cs?.removeAttribute("opacity");
        inners[4]?.setAttribute("opacity", "1");

        for (let i = 0; i < units.length; i++) {
          const item = units[i]!;
          item.el.removeAttribute("transform");
          item.el.removeAttribute("opacity");
          item.lat?.removeAttribute("transform");

          let dPos = Math.abs(tPos - item.meta.loopPhase);
          if (dPos > 0.5) dPos = 1 - dPos;
          let dNeg = Math.abs(tNeg - item.meta.loopPhase);
          if (dNeg > 0.5) dNeg = 1 - dNeg;

          const pPos = Math.exp(-Math.pow(dPos / 0.13, 2));
          const pNeg = Math.exp(-Math.pow(dNeg / 0.13, 2));
          const pMax = Math.max(pPos, pNeg);

          if (pMax > 0.02) {
            let col = item.meta.baseFill;
            if (pPos >= pNeg) {
              col = lerpRgb(col, scene.palette.posWave, pPos * wAmp);
              col = lerpRgb(col, [252, 254, 255], Math.pow(pPos, 2.4) * 0.34);
            } else {
              col = lerpRgb(col, scene.palette.negWave, pNeg * wAmp * 0.78);
            }
            item.face?.setAttribute("fill", rgbCss(col));
          } else {
            item.face?.setAttribute("fill", rgbCss(item.meta.baseFill));
          }
        }
        return;
      }

      if (activeMode === "vortex") {
        rigEl.dataset.exploded = "false";
        rigEl.dataset.showCallouts = "false";
        rigEl.style.transform = "none";
        axisEl.style.opacity = "0";
        planes.forEach((el) => {
          if (el) el.style.transform = "none";
        });

        const solidAlpha = smoothstep(0.56, 0.88, t);
        inners[0]?.setAttribute("opacity", "1");
        inners[1]?.setAttribute("opacity", smoothstep(0.16, 0.72, t).toFixed(2));
        inners[2]?.setAttribute("opacity", solidAlpha.toFixed(2));
        inners[3]?.setAttribute("opacity", "1");
        inners[4]?.setAttribute("opacity", smoothstep(0.68, 0.94, t).toFixed(2));
        inners[5]?.setAttribute("opacity", solidAlpha.toFixed(2));
        const cs = planes[3]?.querySelector(".fm-cross-shadow");
        cs?.setAttribute("opacity", (solidAlpha * scene.palette.overShadowOp).toFixed(2));

        for (let i = 0; i < units.length; i++) {
          const item = units[i]!;
          const start = item.meta.stagger * 0.28;
          const end = start + 0.5;
          const u = clamp((t - start) / (end - start), 0, 1);

          if (u >= 0.999) {
            item.el.removeAttribute("transform");
            item.el.removeAttribute("opacity");
            item.lat?.removeAttribute("transform");
            item.face?.setAttribute("fill", rgbCss(item.meta.baseFill));
            continue;
          }

          const sp = springOut(u);
          const rem = 1 - sp;
          const swirlAng =
            item.meta.orbitPhase + (1 - u) * 4.2 * (item.meta.kind === "fdm" ? 1 : -1);
          const curR = item.meta.orbitR * (1 - smoothstep(0, 0.88, u));
          const wx = Math.cos(swirlAng) * curR + (320 - item.meta.cx) * Math.max(0, 1 - u * 1.3);
          const wy = Math.sin(swirlAng) * curR + (320 - item.meta.cy) * Math.max(0, 1 - u * 1.3);
          const tx = wx * rem;
          const ty = wy * rem;
          const rot = item.meta.spinDeg * (1 - smoothstep(0, 0.95, u));
          const sc = clamp(lerp(0.28, 1, sp), 0.15, 1.18);
          const op = smoothstep(0, 0.18, u);
          const trStr = `translate(${(item.meta.cx + tx).toFixed(1)} ${(item.meta.cy + ty).toFixed(1)}) rotate(${rot.toFixed(1)}) scale(${sc.toFixed(3)}) translate(${(-item.meta.cx).toFixed(1)} ${(-item.meta.cy).toFixed(1)})`;

          item.el.setAttribute("transform", trStr);
          item.el.setAttribute("opacity", op.toFixed(2));
          item.lat?.setAttribute("transform", trStr);
          item.face?.setAttribute("fill", rgbCss(item.meta.baseFill));
        }
        return;
      }

      if (activeMode === "xiaomi") {
        let e: number;
        if (manualScrubRef.current) e = smoothstep(0, 1, t);
        else if (t < 0.38) e = springOut(t / 0.38);
        else if (t < 0.68) e = 1.0;
        else e = 1 - springOut((t - 0.68) / 0.32);
        const eClamped = clamp(e, 0, 1.12);

        rigEl.dataset.exploded = eClamped > 0.12 ? "true" : "false";
        rigEl.dataset.showCallouts = eClamped > 0.52 ? "true" : "false";
        axisEl.style.opacity = clamp(eClamped * 0.9, 0, 0.9).toFixed(2);

        const rx = 48 * eClamped + tilt.sy * 14 * clamp(eClamped);
        const rz = -26 * eClamped + tilt.sx * 16 * clamp(eClamped);
        const sc = lerp(1, 0.77, clamp(eClamped));
        rigEl.style.transform = `scale(${sc.toFixed(3)}) rotateX(${rx.toFixed(1)}deg) rotateZ(${rz.toFixed(1)}deg)`;

        const zOffsets = [-135, -81, -27, 27, 81, 135];
        planes.forEach((el, idx) => {
          if (el) {
            el.style.transform = `translate3d(0px, 0px, ${(zOffsets[idx]! * eClamped).toFixed(1)}px)`;
          }
          inners[idx]?.setAttribute("opacity", "1");
        });
        resetUnits();
        return;
      }

      /* activeMode === "atomic" */
      let layerE = 0;
      let cellE = 0;
      if (t < 0.25) layerE = springOut(t / 0.25);
      else if (t < 0.52) {
        layerE = 1;
        cellE = springOut((t - 0.25) / 0.27);
      } else if (t < 0.78) {
        layerE = 1;
        cellE = 1 - springOut((t - 0.52) / 0.26);
      } else {
        layerE = 1 - springOut((t - 0.78) / 0.22);
      }

      const lC = clamp(layerE, 0, 1.1);
      const cC = clamp(cellE, -0.08, 1.12);

      rigEl.dataset.exploded = lC > 0.15 ? "true" : "false";
      rigEl.dataset.showCallouts = lC > 0.65 && Math.abs(cC) < 0.35 ? "true" : "false";
      axisEl.style.opacity = clamp(lC * 0.85, 0, 0.85).toFixed(2);
      rigEl.style.transform = `scale(${lerp(1, 0.76, clamp(lC)).toFixed(3)}) rotateX(${(46 * lC + tilt.sy * 12 * clamp(lC)).toFixed(1)}deg) rotateZ(${(-25 * lC + tilt.sx * 14 * clamp(lC)).toFixed(1)}deg)`;

      const zOffsets = [-132, -79, -26, 28, 82, 134];
      planes.forEach((el, idx) => {
        if (el) {
          el.style.transform = `translate3d(0px, 0px, ${(zOffsets[idx]! * lC).toFixed(1)}px)`;
        }
        inners[idx]?.setAttribute(
          "opacity",
          idx === 2 ? clamp(1 - cC * 0.65, 0.25, 1).toFixed(2) : "1",
        );
      });
      const cs = planes[3]?.querySelector(".fm-cross-shadow");
      cs?.setAttribute("opacity", clamp((1 - cC * 1.2) * scene.palette.overShadowOp, 0, 1).toFixed(2));

      for (let i = 0; i < units.length; i++) {
        const item = units[i]!;
        if (Math.abs(cC) < 0.005) {
          item.el.removeAttribute("transform");
          item.lat?.removeAttribute("transform");
          item.face?.setAttribute("fill", rgbCss(item.meta.baseFill));
          continue;
        }
        const push = (82 + (i % 9) * 14) * cC;
        const tx = Math.cos(item.meta.baseTheta) * push;
        const ty = Math.sin(item.meta.baseTheta) * push;
        const rot = item.meta.spinDeg * 0.75 * cC;
        const sc = clamp(lerp(1, 0.74, clamp(cC)), 0.3, 1.12);
        const trStr = `translate(${(item.meta.cx + tx).toFixed(1)} ${(item.meta.cy + ty).toFixed(1)}) rotate(${rot.toFixed(1)}) scale(${sc.toFixed(3)}) translate(${(-item.meta.cx).toFixed(1)} ${(-item.meta.cy).toFixed(1)})`;
        item.el.setAttribute("transform", trStr);
        item.lat?.setAttribute("transform", trStr);
      }
    },
    [scene],
  );

  // Mount scoped plane SVGs cleanly whenever preset or theme changes
  useEffect(() => {
    const planes = planeRefs.current;
    planes.forEach((el, idx) => {
      if (!el) return;
      const needsDefs = idx === 0 || idx === 1 || idx === 2 || idx === 3 || idx === 5;
      el.innerHTML = wrapPlaneSvg(
        needsDefs ? scene.defs : "",
        scene.planes[idx]!,
        idx === 5,
        `${scopePrefix}p${idx}`,
      );
    });

    layerInnersRef.current = planes.map((el) => el?.querySelector(".fm-layer-inner") ?? null);
    const latMap = new Map<number, Element>();
    planes[4]?.querySelectorAll(".fm-lat-unit").forEach((el) => {
      const uid = Number((el as SVGElement).dataset.uid);
      if (!Number.isNaN(uid)) latMap.set(uid, el);
    });

    unitCacheRef.current = Array.from(planes[3]?.querySelectorAll(".fm-unit") ?? []).map((el) => {
      const uid = Number((el as SVGElement).dataset.uid);
      return {
        el,
        face: el.querySelector(".fm-unit-face") ?? el,
        lat: latMap.get(uid) ?? null,
        meta: scene.unitMeta[uid]!,
      };
    });

    renderFrame(progressRef.current);
  }, [scene, scopePrefix, renderFrame]);

  // Smooth 60 FPS loop
  useEffect(() => {
    let rafId = 0;
    let lastTs = 0;

    const tick = (ts: number) => {
      if (!lastTs) lastTs = ts;
      const dt = Math.min(0.05, (ts - lastTs) / 1000);
      lastTs = ts;

      const tilt = tiltRef.current;
      const prevSX = tilt.sx;
      const prevSY = tilt.sy;
      const damp = 1 - Math.exp(-10 * dt);
      tilt.sx += (tilt.x - tilt.sx) * damp;
      tilt.sy += (tilt.y - tilt.sy) * damp;
      const tiltChanged =
        Math.abs(tilt.sx - prevSX) > 0.0005 || Math.abs(tilt.sy - prevSY) > 0.0005;

      const activeMode = modeRef.current;
      if (isPlayingRef.current && !manualScrubRef.current && activeMode !== "assembled") {
        const dur = MODE_DURATIONS[activeMode];
        progressRef.current += dt / dur;
        if (progressRef.current >= 1) {
          if (loopRef.current || activeMode === "spinwave") {
            progressRef.current = progressRef.current % 1;
          } else {
            progressRef.current = 1;
            isPlayingRef.current = false;
            setIsPlaying(false);
          }
        }
        renderFrame(progressRef.current);
      } else if (tiltChanged) {
        renderFrame(progressRef.current);
      }

      rafId = window.requestAnimationFrame(tick);
    };

    rafId = window.requestAnimationFrame(tick);
    return () => window.cancelAnimationFrame(rafId);
  }, [renderFrame]);

  const selectMode = (nextMode: BrandLogoMode) => {
    modeRef.current = nextMode;
    setMode(nextMode);
    manualScrubRef.current = false;
    if (nextMode === "assembled") {
      progressRef.current = 1;
      isPlayingRef.current = false;
      setIsPlaying(false);
    } else {
      progressRef.current = 0;
      isPlayingRef.current = true;
      setIsPlaying(true);
    }
    renderFrame(progressRef.current);
  };

  const togglePlayPause = () => {
    if (modeRef.current === "assembled") {
      selectMode("spinwave");
      return;
    }
    if (!isPlayingRef.current && progressRef.current >= 0.999) {
      progressRef.current = 0;
    }
    manualScrubRef.current = false;
    const next = !isPlayingRef.current;
    isPlayingRef.current = next;
    setIsPlaying(next);
  };

  const handleScrub = (event: React.ChangeEvent<HTMLInputElement>) => {
    manualScrubRef.current = true;
    isPlayingRef.current = false;
    setIsPlaying(false);
    if (modeRef.current === "assembled") {
      modeRef.current = "xiaomi";
      setMode("xiaomi");
    }
    const nextT = Number(event.target.value) / 1000;
    progressRef.current = nextT;
    renderFrame(nextT);
  };

  const handlePointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!parallaxRef.current) return;
    const rect = event.currentTarget.getBoundingClientRect();
    tiltRef.current.x = clamp(((event.clientX - rect.left) / rect.width - 0.5) * 2, -1, 1);
    tiltRef.current.y = clamp(((event.clientY - rect.top) / rect.height - 0.5) * 2, -1, 1);
  };

  const handlePointerLeave = () => {
    tiltRef.current.x = 0;
    tiltRef.current.y = 0;
  };

  const toggleLayer = (idx: number) => {
    setLayerVisible((prev) => prev.map((v, i) => (i === idx ? !v : v)));
  };

  const downloadSvg = (withFrame: boolean) => {
    const content = buildStandaloneLogoSvg(scene, withFrame);
    const blob = new Blob([content], { type: "image/svg+xml;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `fullmag-logo-${preset}-${theme}${withFrame ? "-icon" : "-transparent"}.svg`;
    document.body.appendChild(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 1500);
  };

  return (
    <div className="fm-brand-showcase">
      <section className="fm-brand-stage-card" aria-label="Fullmag 3D vector logo stage">
        <div className="fm-brand-toolbar">
          <div className="fm-brand-toolbar-group" role="group" aria-label="Animation modes">
            {MODE_LABELS.map(([key, label]) => (
              <button
                key={key}
                type="button"
                className="fm-brand-pill"
                data-active={mode === key ? "true" : "false"}
                onClick={() => selectMode(key)}
              >
                {label}
              </button>
            ))}
          </div>

          <div className="fm-brand-toolbar-group">
            <button type="button" className="fm-brand-pill" onClick={togglePlayPause}>
              {isPlaying ? "Pauza" : "Odtwarzaj"}
            </button>
            <button
              type="button"
              className="fm-brand-pill"
              onClick={() => setLoopEnabled((v) => !v)}
            >
              {loopEnabled ? "Pętla: Wł." : "Pętla: Wył."}
            </button>
          </div>
        </div>

        <div className="fm-brand-surface" data-preview-theme={theme}>
          <div className="fm-brand-stage-meta">
            <span className="fm-brand-stage-status">{MODE_TITLES[mode]}</span>
            <div className="fm-brand-toolbar-group">
              <button
                type="button"
                className="fm-brand-surface-btn"
                onClick={() => setTheme((prev) => (prev === "dark" ? "light" : "dark"))}
              >
                {theme === "dark" ? "Dark Obsidian" : "Light Quartz"}
              </button>
              <button
                type="button"
                className="fm-brand-surface-btn"
                onClick={() => setIncludeFrame((v) => !v)}
              >
                {includeFrame ? "Ramka: Wł." : "Ramka: Wył."}
              </button>
              <button
                type="button"
                className="fm-brand-surface-btn"
                onClick={() => {
                  const next = !parallaxEnabled;
                  if (!next) {
                    tiltRef.current = { x: 0, y: 0, sx: 0, sy: 0 };
                  }
                  setParallaxEnabled(next);
                }}
              >
                {parallaxEnabled ? "3D: Wł." : "3D: Wył."}
              </button>
            </div>
          </div>

          {reducedMotion && (
            <div className="fm-brand-reduced-note">
              Aktywne <code>prefers-reduced-motion</code> — start w trybie statycznym. Wybierz dowolny tryb lub „Odtwarzaj”, aby uruchomić podgląd.
            </div>
          )}

          <div
            className="fm-brand-viewport"
            onPointerMove={handlePointerMove}
            onPointerLeave={handlePointerLeave}
          >
            <div
              ref={rigRef}
              className="fm-brand-rig"
              data-exploded="false"
              data-show-callouts="false"
            >
              <div ref={axisRef} className="fm-brand-axis" aria-hidden="true" />
              {LAYER_LABELS.map((label, idx) => {
                const visible = layerVisible[idx] && (idx !== 0 || includeFrame);
                return (
                  <div
                    key={label}
                    ref={(node) => {
                      planeRefs.current[idx] = node;
                    }}
                    className="fm-brand-plane"
                    data-plane-frame="true"
                    data-plane-idx={idx}
                    data-plane-label={label}
                    style={{ visibility: visible ? "visible" : "hidden" }}
                  />
                );
              })}
            </div>
          </div>

          <div className="fm-brand-scrubber">
            <label htmlFor={`${scopePrefix}-scrubber`}>Faza / Rozkład:</label>
            <input
              id={`${scopePrefix}-scrubber`}
              type="range"
              min={0}
              max={1000}
              value={sliderValue}
              onChange={handleScrub}
            />
            <span className="fm-brand-scrubber-val">{Math.round(sliderValue / 10)}%</span>
            <button
              type="button"
              className="fm-brand-surface-btn"
              onClick={() => {
                if (modeRef.current === "assembled") selectMode("vortex");
                else {
                  manualScrubRef.current = false;
                  progressRef.current = 0;
                  isPlayingRef.current = true;
                  setIsPlaying(true);
                  renderFrame(0);
                }
              }}
            >
              Restart
            </button>
          </div>
        </div>
      </section>

      <aside className="fm-brand-sidebar">
        <div className="fm-brand-panel">
          <div className="fm-brand-panel-head">
            <h2 className="fm-brand-panel-title">Wykończenie optyczne</h2>
          </div>
          <div className="fm-brand-toolbar-group">
            {PRESET_OPTIONS.map(([key, code, label]) => (
              <button
                key={key}
                type="button"
                className="fm-brand-pill"
                data-active={preset === key ? "true" : "false"}
                onClick={() => setPreset(key)}
              >
                {code} · {label}
              </button>
            ))}
          </div>
        </div>

        <div className="fm-brand-panel">
          <div className="fm-brand-panel-head">
            <h2 className="fm-brand-panel-title">Dark Obsidian vs Light Quartz</h2>
          </div>
          <div className="fm-brand-dual-grid">
            <button
              type="button"
              className="fm-brand-dual-card fm-brand-dual-card--dark"
              data-selected={theme === "dark" ? "true" : "false"}
              onClick={() => setTheme("dark")}
            >
              <FullmagLogoVector theme="dark" variant="icon" aria-hidden="true" />
              <span className="fm-brand-dual-label">Dark Obsidian</span>
            </button>
            <button
              type="button"
              className="fm-brand-dual-card fm-brand-dual-card--light"
              data-selected={theme === "light" ? "true" : "false"}
              onClick={() => setTheme("light")}
            >
              <FullmagLogoVector theme="light" variant="icon" aria-hidden="true" />
              <span className="fm-brand-dual-label">Light Quartz</span>
            </button>
          </div>
        </div>

        <div className="fm-brand-panel">
          <div className="fm-brand-panel-head">
            <h2 className="fm-brand-panel-title">
              6 warstw CAD ({scene.quadCount} FDM + {scene.triCount} FEM)
            </h2>
            <button
              type="button"
              className="fm-brand-surface-btn"
              onClick={() => {
                setLayerVisible([true, true, true, true, true, true]);
                setIncludeFrame(true);
              }}
            >
              Wszystkie
            </button>
          </div>
          <div className="fm-brand-layer-grid">
            {LAYER_LABELS.map((label, idx) => {
              const visible = layerVisible[idx] && (idx !== 0 || includeFrame);
              return (
                <button
                  key={label}
                  type="button"
                  className="fm-brand-layer-btn"
                  data-visible={visible ? "true" : "false"}
                  onClick={() => toggleLayer(idx)}
                >
                  <span className="fm-brand-layer-dot" aria-hidden="true" />
                  <span className="fm-brand-layer-name">{label}</span>
                </button>
              );
            })}
          </div>
        </div>

        <div className="fm-brand-panel">
          <h2 className="fm-brand-panel-title">Eksport czystego SVG</h2>
          <div className="fm-brand-export-row">
            <button type="button" className="fm-brand-pill" onClick={() => downloadSvg(false)}>
              SVG (Bez ramki)
            </button>
            <button type="button" className="fm-brand-pill" onClick={() => downloadSvg(true)}>
              SVG (App Icon)
            </button>
          </div>
        </div>
      </aside>
    </div>
  );
}
