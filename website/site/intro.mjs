import {
  createHybridAssemblyRenderer,
  hybridAssemblyPhase,
} from "./intro-renderer.mjs";
import {
  INTRO_BUILD_MS,
  INTRO_CANVAS_END_MS,
  INTRO_DURATION_MS,
  INTRO_FADE_MS,
  INTRO_GEOMETRY_END,
  INTRO_PREMIERE_MS,
  introGeometryTime,
  introProgress,
  introStageIndex,
  introStepMs,
  shouldShowIntro,
} from "./intro-model.mjs";

const WORKER_HANDSHAKE_TIMEOUT_MS = 1400;
const root = document.documentElement;
const initialOverlay = document.getElementById("fm-intro");
const replayButtons = [...document.querySelectorAll("#fm-intro-replay, [data-intro-replay]")];

/** @type {HTMLElement | null} */
const overlayTemplate = initialOverlay ? initialOverlay.cloneNode(true) : null;
/** @type {ReturnType<typeof startIntroSession> | null} */
let activeSession = null;

function isLightScheme() {
  if (typeof window.siteTheme !== "undefined" && window.siteTheme?.scheme) {
    return window.siteTheme.scheme === "light";
  }
  const meta = document.querySelector('meta[name="color-scheme"]')?.content;
  if (meta === "light") return true;
  if (meta === "dark") return false;
  return !window.matchMedia("(prefers-color-scheme: dark)").matches;
}

function setBackgroundInert(active) {
  for (const selector of ["header", "main", "footer"]) {
    const el = document.querySelector(selector);
    if (!el) continue;
    el.inert = active;
  }
}

function createMainThreadSurface(canvas, onFrame, onUnavailable) {
  const context = canvas.getContext("2d");
  if (!context) {
    onUnavailable();
    return null;
  }
  const draw = createHybridAssemblyRenderer(context);
  let state = null;
  let frame = 0;
  let previous = null;
  let elapsedMs = 0;
  let renderedFrames = 0;
  let lastPercent = -1;
  let lastStage = -1;
  let lastPhase = "";
  let lastMorphStarted = false;
  let lastMorphDone = false;

  function render(now) {
    frame = 0;
    if (!state || state.hidden || !state.width || !state.height) return;
    const {
      width,
      height,
      scale,
      light,
      paused,
      dragging,
      azimuth,
      target = null,
      clockArmed = true,
    } = state;
    const advancing = !paused && clockArmed !== false;
    if (advancing && !dragging) {
      elapsedMs += introStepMs(previous, now);
    }
    previous = advancing ? now : null;

    const morphStarted = elapsedMs >= INTRO_BUILD_MS && !paused && !dragging;
    const morphDone = elapsedMs >= INTRO_CANVAS_END_MS && !paused && !dragging;
    if (advancing && !morphDone) frame = requestAnimationFrame(render);

    const t = morphDone ? INTRO_GEOMETRY_END : introGeometryTime(elapsedMs);
    const w = Math.max(1, Math.round(width * scale));
    const h = Math.max(1, Math.round(height * scale));
    if (canvas.width !== w) canvas.width = w;
    if (canvas.height !== h) canvas.height = h;

    draw(t, width, height, light, azimuth, target);
    renderedFrames += 1;

    const phase = hybridAssemblyPhase(t);
    const percent = introProgress(elapsedMs);
    const stageIndex = introStageIndex(elapsedMs);

    if (
      renderedFrames === 1 ||
      percent !== lastPercent ||
      stageIndex !== lastStage ||
      phase !== lastPhase ||
      morphStarted !== lastMorphStarted ||
      morphDone !== lastMorphDone
    ) {
      lastPercent = percent;
      lastStage = stageIndex;
      lastPhase = phase;
      lastMorphStarted = morphStarted;
      lastMorphDone = morphDone;
      onFrame({
        type: "frame",
        phase,
        percent,
        stageIndex,
        elapsedMs,
        t,
        morphStarted,
        morphDone,
        renderedFrames,
      });
    }
  }

  return {
    backend: "main-thread",
    update(next) {
      const wasAdvancing = Boolean(
        state && !state.paused && !state.hidden && state.clockArmed !== false,
      );
      state = next;
      if (state.hidden || !state.width || !state.height) {
        if (frame) cancelAnimationFrame(frame);
        frame = 0;
        previous = null;
        return;
      }
      const nextAdvancing = !state.paused && state.clockArmed !== false;
      if (!wasAdvancing || !nextAdvancing) previous = null;
      if (!frame) frame = requestAnimationFrame(render);
    },
    dispose() {
      if (frame) cancelAnimationFrame(frame);
      frame = 0;
      previous = null;
    },
  };
}

function createIntroSurface(canvas, onFrame, onUnavailable) {
  let worker = null;
  let local = null;
  let timer = null;
  let transferred = false;
  let disposed = false;
  let latestState = null;
  let backend = "initializing";

  function stopWorker() {
    clearTimeout(timer);
    timer = null;
    if (!worker) return;
    try {
      worker.postMessage({ type: "dispose" });
    } catch {
      /* Ignore already-terminated worker. */
    }
    worker.terminate();
    worker = null;
  }

  function fallback() {
    if (disposed || local) return;
    stopWorker();
    if (transferred) {
      backend = "unavailable";
      onUnavailable();
      return;
    }
    local = createMainThreadSurface(canvas, onFrame, () => {
      backend = "unavailable";
      onUnavailable();
    });
    if (local) {
      backend = "main-thread";
      if (latestState) local.update(latestState);
    }
  }

  if (
    typeof Worker === "function" &&
    typeof canvas.transferControlToOffscreen === "function"
  ) {
    try {
      worker = new Worker(new URL("./intro.worker.mjs", import.meta.url), {
        type: "module",
      });
      timer = setTimeout(fallback, WORKER_HANDSHAKE_TIMEOUT_MS);
      worker.onmessage = ({ data }) => {
        if (disposed) return;
        if (data === "ready") {
          clearTimeout(timer);
          timer = null;
          try {
            const offscreen = canvas.transferControlToOffscreen();
            transferred = true;
            backend = "worker";
            worker.postMessage({ surface: offscreen, state: latestState }, [offscreen]);
          } catch {
            fallback();
          }
          return;
        }
        if (data === "unsupported" || data?.type === "error") {
          fallback();
          return;
        }
        if (data?.type === "frame") {
          onFrame(data);
        }
      };
      worker.onerror = fallback;
      worker.onmessageerror = fallback;
    } catch {
      fallback();
    }
  } else {
    fallback();
  }

  return {
    getBackend: () => backend,
    update(next) {
      latestState = next;
      if (transferred && worker) {
        worker.postMessage({ state: next });
      } else if (local) {
        local.update(next);
      }
    },
    dispose() {
      disposed = true;
      stopWorker();
      local?.dispose();
    },
  };
}

function startIntroSession(overlay, { forced = false, reduced = false, opener = null } = {}) {
  overlay.toggleAttribute("data-reduced", reduced);
  root.dataset.intro = "active";
  overlay.dataset.act = "build";
  setBackgroundInert(true);
  document.dispatchEvent(new Event("fullmag-intro-start"));

  const canvas = overlay.querySelector("#fm-intro-canvas");
  const meterEl = overlay.querySelector("#fm-intro-meter");
  const progressEl = overlay.querySelector("#fm-intro-progress");
  const premiereEl = overlay.querySelector("#fm-intro-premiere");
  const premiereLogoEl = overlay.querySelector(".fm-intro__premiere-logo");
  const skipButton = overlay.querySelector("#fm-intro-skip");
  const playFullButton = overlay.querySelector("#fm-intro-play-full");
  if (playFullButton) playFullButton.hidden = !reduced || window.matchMedia("(forced-colors: active)").matches;
  const controlsEl = overlay.querySelector(".fm-intro__controls");
  const pauseButton = overlay.querySelector('[data-intro-action="pause"]');

  const events = new AbortController();
  const signal = events.signal;

  let width = 0;
  let height = 0;
  let logoTarget = null;
  let azimuth = 0;
  let paused = false;
  let dragging = false;
  let clockArmed = false;
  let armingPending = false;
  let act = "build";
  let closing = false;
  let closed = false;
  let lastPercent = 0;
  let lastPhase = "Reference frame";
  let lastRenderedFrames = 0;
  let lastElapsedMs = 0;
  let lastT = 0;
  let pointerId = null;
  let pointerX = 0;
  let failsafeTimer = null;
  let fallbackTickTimer = null;
  let premiereCloseTimer = null;

  const startedAt = performance.now();

  function paintMeter(percent) {
    const clamped = Math.max(0, Math.min(100, Math.round(percent)));
    if (clamped < lastPercent) return;
    lastPercent = clamped;
    if (progressEl && progressEl.value !== clamped) progressEl.value = clamped;
    if (meterEl && meterEl.dataset.percent !== String(clamped)) {
      meterEl.dataset.percent = String(clamped);
    }
  }

  function measurePremiereLogoTarget() {
    if (!canvas || !premiereLogoEl) return null;
    const cRect = canvas.getBoundingClientRect();
    const lRect = premiereLogoEl.getBoundingClientRect();
    if (!cRect.width || !cRect.height || !lRect.width) return null;
    return {
      cx: lRect.left + lRect.width / 2 - cRect.left,
      cy: lRect.top + lRect.height / 2 - cRect.top,
      scale: lRect.width / 640,
    };
  }

  function pushSurfaceState() {
    if (!surface || closed) return;
    const scale = Math.min(window.devicePixelRatio || 1, 2);
    surface.update({
      width,
      height,
      scale,
      light: isLightScheme(),
      paused,
      dragging,
      azimuth,
      target: logoTarget,
      hidden: document.hidden || (act !== "build" && act !== "morph"),
      clockArmed,
    });
  }

  function syncAttributes() {
    if (!canvas) return;
    canvas.toggleAttribute("data-paused", paused);
    canvas.toggleAttribute("data-dragging", dragging);
    if (pauseButton) {
      pauseButton.setAttribute(
        "aria-label",
        paused ? "Resume intro animation" : "Pause intro animation",
      );
      pauseButton.title = paused ? "Resume" : "Pause";
    }
  }

  function armClockAfterPresentation() {
    if (closed || clockArmed || armingPending || document.hidden) return;
    armingPending = true;
    requestAnimationFrame(() => {
      if (closed || document.hidden) {
        armingPending = false;
        return;
      }
      requestAnimationFrame(() => {
        armingPending = false;
        if (closed || document.hidden || clockArmed) return;
        clockArmed = true;
        pushSurfaceState();
      });
    });
  }

  /**
   * Act 1B: Dim the stage into cinema obsidian while the two mirrored vortex
   * disks evolve vertex-for-vertex into the FullMag infinity logotype.
   */
  function enterMorphAct() {
    if (closed || closing || act !== "build") return;
    act = "morph";
    pointerId = null;
    dragging = false;
    paintMeter(100);
    if (controlsEl?.contains(document.activeElement)) skipButton?.focus({ preventScroll: true });
    if (controlsEl) controlsEl.inert = true;
    overlay.dataset.act = "morph";
    logoTarget = measurePremiereLogoTarget() ?? logoTarget;
    syncAttributes();
    pushSurfaceState();
  }

  // Cross-dissolve the completed geometry into the FullMag mark.
  function enterPremiereAct() {
    if (closed || closing || (act !== "build" && act !== "morph")) return;
    act = "premiere";
    clearInterval(fallbackTickTimer);
    paintMeter(100);
    overlay.setAttribute("data-complete", "");
    overlay.dataset.act = "premiere";
    if (premiereEl) premiereEl.setAttribute("aria-hidden", "false");
    // Freeze the completed morph=1.0 infinity frame on canvas while CSS dissolves to SVG.
    pushSurfaceState();

    overlay.removeAttribute("aria-label");
    overlay.setAttribute("aria-labelledby", "fm-intro-premiere-brand");
    armClockAfterPresentation();

    if (!reduced) {
      premiereCloseTimer = setTimeout(() => {
        if (closed || closing) return;
        void closeIntro();
      }, INTRO_PREMIERE_MS);
    }
  }

  async function closeIntro({ immediate = false } = {}) {
    if (closing || closed) return;
    closing = true;
    act = "closing";
    clearTimeout(failsafeTimer);
    clearInterval(fallbackTickTimer);
    clearTimeout(premiereCloseTimer);

    if (!immediate) {
      overlay.setAttribute("data-closing", "");
      const animations = typeof overlay.getAnimations === "function" ? overlay.getAnimations() : [];
      if (animations.length > 0) {
        await Promise.race([
          Promise.allSettled(animations.map((anim) => anim.finished)),
          new Promise((resolve) => setTimeout(resolve, INTRO_FADE_MS + 350)),
        ]);
      } else {
        await new Promise((resolve) => setTimeout(resolve, INTRO_FADE_MS));
      }
    }
    if (closed) return;
    closed = true;
    events.abort();
    resizeObserver?.disconnect();
    surface?.dispose();
    overlay.remove();
    delete root.dataset.intro;
    setBackgroundInert(false);
    if (opener?.isConnected) opener.focus({ preventScroll: true });
    activeSession = null;
    document.dispatchEvent(new Event("fullmag-intro-done"));
  }

  function startTextOnlyFallback() {
    if (fallbackTickTimer || closed) return;
    let fakeElapsed = lastElapsedMs;
    let lastTick = performance.now();
    fallbackTickTimer = setInterval(() => {
      if (closed || closing || act !== "build") {
        clearInterval(fallbackTickTimer);
        return;
      }
      const now = performance.now();
      if (!paused && !document.hidden) {
        armClockAfterPresentation();
        fakeElapsed += Math.min(120, now - lastTick);
      }
      lastTick = now;
      lastElapsedMs = fakeElapsed;
      paintMeter(introProgress(fakeElapsed));
      if (fakeElapsed >= INTRO_BUILD_MS && !paused) {
        clearInterval(fallbackTickTimer);
        enterPremiereAct();
      }
    }, 60);
  }
  paintMeter(0);

  const surface = canvas && !reduced
    ? createIntroSurface(
        canvas,
        (frame) => {
          if (closed || (act !== "build" && act !== "morph")) return;
          lastRenderedFrames = frame.renderedFrames;
          lastElapsedMs = frame.elapsedMs;
          lastT = frame.t;
          if (!canvas.hasAttribute("data-drawn")) {
            canvas.setAttribute("data-drawn", "");
            canvas.setAttribute("data-interactive", "");
          }
          if (!clockArmed) armClockAfterPresentation();
          if (frame.phase && frame.phase !== lastPhase) {
            lastPhase = frame.phase;
          }
          if (act === "build") {
            if (typeof frame.percent === "number") paintMeter(frame.percent);
            if (frame.morphStarted && !closing && !paused && !dragging) {
              enterMorphAct();
            }
          }
          if (frame.morphDone && !closing && !paused && !dragging) {
            enterPremiereAct();
          }
        },
        () => {
          startTextOnlyFallback();
        },
      )
    : null;

  if (!surface && !reduced) startTextOnlyFallback();

  let resizeObserver = null;
  if (canvas && !reduced && typeof ResizeObserver === "function") {
    resizeObserver = new ResizeObserver(([entry]) => {
      width = entry.contentRect.width;
      height = entry.contentRect.height;
      logoTarget = measurePremiereLogoTarget() ?? logoTarget;
      pushSurfaceState();
    });
    resizeObserver.observe(canvas);
    const rect = canvas.getBoundingClientRect();
    width = rect.width;
    height = rect.height;
    logoTarget = measurePremiereLogoTarget();
    pushSurfaceState();
  }

  if (canvas) {
    canvas.addEventListener(
      "pointerdown",
      (event) => {
        if (act !== "build" || !event.isPrimary || event.button !== 0 || pointerId !== null) return;
        pointerId = event.pointerId;
        pointerX = event.clientX;
        dragging = true;
        try {
          canvas.setPointerCapture(event.pointerId);
        } catch {
          /* Synthetic pointer events in tests may not have an active pointer. */
        }
        syncAttributes();
        pushSurfaceState();
      },
      { signal },
    );
    canvas.addEventListener(
      "pointermove",
      (event) => {
        if (event.pointerId !== pointerId) return;
        azimuth += (event.clientX - pointerX) * 0.012;
        pointerX = event.clientX;
        pushSurfaceState();
      },
      { signal },
    );
    const endDrag = (event) => {
      if (event.pointerId !== pointerId) return;
      pointerId = null;
      dragging = false;
      syncAttributes();
      pushSurfaceState();
    };
    for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) {
      canvas.addEventListener(type, endDrag, { signal });
    }
  }

  controlsEl?.addEventListener(
    "click",
    (event) => {
      const button = event.target.closest("button");
      switch (button?.dataset.introAction) {
        case "left":
          azimuth -= 0.33;
          pushSurfaceState();
          break;
        case "right":
          azimuth += 0.33;
          pushSurfaceState();
          break;
        case "pause":
          paused = !paused;
          syncAttributes();
          pushSurfaceState();
          break;
      }
    },
    { signal },
  );

  function skipIntro() {
    return closeIntro({ immediate: true });
  }

  skipButton?.addEventListener("click", skipIntro, { signal });
  playFullButton?.addEventListener("click", () => replayIntro({ fullMotion: true, opener }), { signal });

  window.addEventListener(
    "keydown",
    (event) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      void skipIntro();
    },
    { signal },
  );

  document.addEventListener(
    "fullmag-themechange",
    () => {
      pushSurfaceState();
    },
    { signal },
  );

  document.addEventListener(
    "visibilitychange",
    () => {
      if (!document.hidden && !clockArmed && (lastRenderedFrames > 0 || act === "premiere")) {
        armClockAfterPresentation();
      }
      pushSurfaceState();
    },
    { signal },
  );

  // Absolute failsafe: never trap a visitor behind the intro if rAF stalls,
  // unless they explicitly paused or are actively dragging the model.
  const scheduleFailsafe = () => {
    failsafeTimer = setTimeout(() => {
      if (closed || closing) return;
      if (paused || dragging || document.hidden) {
        scheduleFailsafe();
        return;
      }
      if (act === "build" || act === "morph") {
        enterPremiereAct();
        scheduleFailsafe();
        return;
      }
      void closeIntro();
    }, INTRO_DURATION_MS + 4000);
  };
  if (reduced) enterPremiereAct();
  else scheduleFailsafe();

  syncAttributes();
  skipButton?.focus({ preventScroll: true });

  return {
    skip: skipIntro,
    getState: () => ({
      active: !closed,
      act,
      closing,
      forced,
      reduced,
      backend: surface?.getBackend?.() ?? "text-fallback",
      clockArmed,
      paused,
      dragging,
      percent: lastPercent,
      phase: lastPhase,
      elapsedMs: lastElapsedMs,
      t: lastT,
      renderedFrames: lastRenderedFrames,
      wallElapsedMs: Math.round(performance.now() - startedAt),
      durationMs: INTRO_DURATION_MS,
    }),
  };
}

function replayIntro({ fullMotion = false, opener = null } = {}) {
  if (!overlayTemplate) return null;
  if (activeSession) void activeSession.skip();
  document.getElementById("fm-intro")?.remove();
  const clone = overlayTemplate.cloneNode(true);
  document.body.prepend(clone);
  const forcedColors = window.matchMedia("(forced-colors: active)").matches;
  const reduced = forcedColors || (
    window.matchMedia("(prefers-reduced-motion: reduce)").matches &&
    !fullMotion && window.FullMagPrivacy.choice() !== "daily-full"
  );
  activeSession = startIntroSession(clone, { forced: true, reduced, opener });
  return activeSession;
}

for (const button of replayButtons) {
  if (!overlayTemplate) break;
  button.hidden = false;
  button.addEventListener("click", () => replayIntro({ opener: button }));
}

window.__FULLMAG_SITE_INTRO__ = {
  replay: replayIntro,
  skip: () => activeSession?.skip?.(),
  getState: () =>
    activeSession
      ? activeSession.getState()
      : {
          active: false,
          durationMs: INTRO_DURATION_MS,
        },
};

const decision = shouldShowIntro({
  fullMotion: window.FullMagPrivacy.choice() === "daily-full",
  search: window.location.search,
  reducedMotion: window.matchMedia("(prefers-reduced-motion: reduce)").matches,
  forcedColors: window.matchMedia("(forced-colors: active)").matches,
});

if (decision.show && initialOverlay) {
  activeSession = startIntroSession(initialOverlay, {
    forced: decision.forced,
    reduced: decision.reason === "reduced-motion",
    opener: replayButtons[0],
  });
} else {
  if (initialOverlay) initialOverlay.remove();
  delete root.dataset.intro;
  setBackgroundInert(false);
}
