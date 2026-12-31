import { createHybridAssemblyRenderer } from "/brand/hybrid-assembly-renderer.mjs";

const MORPH_START = 10.2;
const TIMELINE_END = 13.6;
const BUILD_SECONDS = 1.45;
const MORPH_SECONDS = 0.75;
const EMBLEM_SIZE_PX = 210;
const MAX_FRAME_STEP_MS = 40;
const CLOSE_ANIMATION_TIMEOUT_MS = 400;
const READY_PAINT_FALLBACK_MS = 40;

const STAGE_DEFAULT_LABELS = {
  "starting-api": "Starting local engine…",
  "health-check": "Verifying local API…",
  "window-bridge": "Securing desktop bridge…",
  "loading-ui": "Loading Control Room…",
  "mounting-ui": "Mounting Control Room…",
  completing: "Opening Control Room…",
  failed: "Couldn’t start Fullmag",
};

function desktopTimelineFrame(seconds) {
  const elapsed = Math.max(0, Number.isFinite(seconds) ? seconds : 0);
  if (elapsed <= BUILD_SECONDS) {
    return (MORPH_START * elapsed) / BUILD_SECONDS;
  }
  const morphProgress = Math.max(
    0,
    Math.min(1, (elapsed - BUILD_SECONDS) / MORPH_SECONDS),
  );
  return MORPH_START + (TIMELINE_END - MORPH_START) * morphProgress;
}

function getTauriInvoke() {
  const invoke = window.__TAURI__?.core?.invoke;
  return typeof invoke === "function" ? invoke : null;
}

function getTauriListen() {
  const listen = window.__TAURI__?.event?.listen;
  return typeof listen === "function" ? listen : null;
}

async function safeInvoke(command, args) {
  const invoke = getTauriInvoke();
  if (!invoke) return undefined;
  try {
    return await invoke(command, args);
  } catch {
    return undefined;
  }
}

function waitForOnePaintOrTimeout(timeoutMs) {
  return new Promise((resolve) => {
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve();
    };
    const timer = window.setTimeout(finish, timeoutMs);
    if (typeof window.requestAnimationFrame === "function") {
      window.requestAnimationFrame(() => finish());
    }
  });
}

function applyOpaqueWindowMode(opaque) {
  if (opaque) {
    document.documentElement.dataset.opaqueWindow = "";
  } else {
    delete document.documentElement.dataset.opaqueWindow;
  }
}

function initSplash() {
  const card = document.querySelector("[data-splash-card]");
  const stage = document.querySelector("[data-splash-stage]");
  const canvas = document.querySelector("[data-splash-canvas]");
  const versionEl = document.querySelector("[data-splash-version]");
  const progressEl = document.querySelector("[data-splash-progress]");
  const labelEl = document.querySelector("[data-splash-label]");
  const percentEl = document.querySelector("[data-splash-percent]");
  const errorPanel = document.querySelector("[data-splash-error]");
  const errorDetailEl = document.querySelector("[data-splash-error-detail]");
  const retryBtn = document.querySelector('[data-splash-action="retry"]');
  const openLogBtn = document.querySelector('[data-splash-action="open-log"]');
  const quitBtn = document.querySelector('[data-splash-action="quit"]');

  if (!card || !stage || !canvas) return;

  if (window.__FULLMAG_SPLASH_OPAQUE__ === true) {
    applyOpaqueWindowMode(true);
  }

  const reducedMotionMq = window.matchMedia?.("(prefers-reduced-motion: reduce)");
  const lightThemeMq = window.matchMedia?.("(prefers-color-scheme: light)");

  let isReducedMotion = Boolean(reducedMotionMq?.matches);
  let isLightTheme = Boolean(lightThemeMq?.matches);
  let currentStage = "starting-api";
  let currentProgress = null;
  let elapsedSeconds = 0;
  let previousTs = null;
  let rafId = 0;
  let closing = false;
  let listening = false;
  let stateVersion = 0;
  let stageWidth = 0;
  let stageHeight = 0;
  let drawRenderer = null;

  const ctx = canvas.getContext("2d");
  if (ctx) {
    drawRenderer = createHybridAssemblyRenderer(ctx);
  }

  function measureStage() {
    const rect = stage.getBoundingClientRect();
    stageWidth = Math.max(1, Math.round(rect.width || 544));
    stageHeight = Math.max(1, Math.round(rect.height || 236));
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const backingW = Math.max(1, Math.round(stageWidth * dpr));
    const backingH = Math.max(1, Math.round(stageHeight * dpr));
    if (canvas.width !== backingW) canvas.width = backingW;
    if (canvas.height !== backingH) canvas.height = backingH;
  }

  function setAct(act) {
    if (card.dataset.act !== act) {
      card.dataset.act = act;
    }
  }

  function renderFrame(t) {
    if (isReducedMotion || !drawRenderer) {
      setAct("logo");
      return;
    }
    if (stageWidth <= 0 || stageHeight <= 0) {
      measureStage();
    }
    const target = {
      cx: stageWidth / 2,
      cy: stageHeight / 2,
      scale: EMBLEM_SIZE_PX / 640,
    };
    drawRenderer(t, stageWidth, stageHeight, isLightTheme, 0, target);
    if (!canvas.hasAttribute("data-drawn")) {
      canvas.setAttribute("data-drawn", "");
    }
    if (t >= TIMELINE_END) {
      setAct("logo");
    } else if (t >= MORPH_START) {
      setAct("morph");
    } else {
      setAct("build");
    }
  }

  function stopLoop() {
    if (rafId) {
      window.cancelAnimationFrame(rafId);
      rafId = 0;
    }
    previousTs = null;
  }

  function tick(now) {
    rafId = 0;
    if (closing || currentStage === "failed" || isReducedMotion || !drawRenderer) {
      previousTs = null;
      return;
    }
    const dtMs =
      previousTs === null
        ? 0
        : Math.max(0, Math.min(MAX_FRAME_STEP_MS, now - previousTs));
    previousTs = now;
    const speed =
      currentStage === "completing" || (typeof currentProgress === "number" && currentProgress >= 95)
        ? 3
        : 1;
    elapsedSeconds += (dtMs / 1000) * speed;
    const t = desktopTimelineFrame(elapsedSeconds);
    renderFrame(t);
    if (t < TIMELINE_END) {
      rafId = window.requestAnimationFrame(tick);
    } else {
      previousTs = null;
    }
  }

  function startLoop() {
    if (closing || currentStage === "failed") return;
    if (isReducedMotion || !drawRenderer) {
      setAct("logo");
      return;
    }
    if (!rafId && desktopTimelineFrame(elapsedSeconds) < TIMELINE_END) {
      previousTs = null;
      rafId = window.requestAnimationFrame(tick);
    }
  }

  function setProgress(value) {
    currentProgress = typeof value === "number" && Number.isFinite(value)
      ? Math.max(0, Math.min(100, Math.round(value)))
      : null;
    if (!progressEl) return;
    if (currentProgress === null) {
      progressEl.removeAttribute("value");
      if (percentEl) percentEl.textContent = "";
    } else {
      progressEl.value = currentProgress;
      if (percentEl) percentEl.textContent = `${currentProgress}%`;
    }
  }

  function isTerminalStage(stageName) {
    return stageName === "failed" || stageName === "completing";
  }

  async function finishAndClose() {
    if (closing) return;
    closing = true;
    setProgress(100);
    if (labelEl && !labelEl.textContent) {
      labelEl.textContent = STAGE_DEFAULT_LABELS.completing;
    }
    stopLoop();
    setAct("logo");

    await waitForOnePaintOrTimeout(50);

    card.setAttribute("data-closing", "");
    const animations = typeof card.getAnimations === "function"
      ? card.getAnimations()
      : [];
    if (animations.length > 0) {
      await Promise.race([
        Promise.allSettled(animations.map((animation) => animation.finished)),
        new Promise((resolve) => window.setTimeout(resolve, CLOSE_ANIMATION_TIMEOUT_MS)),
      ]);
    }
    await safeInvoke("desktop_splash_close_complete");
  }

  function applyState(state) {
    if (closing || !state || typeof state !== "object") return;
    stateVersion += 1;
    if (typeof state.opaque === "boolean") {
      applyOpaqueWindowMode(state.opaque);
      measureStage();
    }
    if (typeof state.version === "string" && state.version.trim() && versionEl) {
      const clean = state.version.trim().replace(/^v/i, "");
      versionEl.textContent = `v${clean} · Desktop`;
    }

    const nextStage = typeof state.stage === "string" ? state.stage : currentStage;
    const wasFailed = currentStage === "failed";
    currentStage = nextStage;

    const nextLabel =
      typeof state.label === "string" && state.label.trim()
        ? state.label.trim()
        : STAGE_DEFAULT_LABELS[nextStage] ?? "Starting Fullmag…";
    if (labelEl) {
      labelEl.textContent = nextLabel;
    }

    if (nextStage === "failed") {
      stopLoop();
      const detail =
        typeof state.detail === "string" && state.detail.trim()
          ? state.detail.trim()
          : "The local Fullmag engine failed to start. Check the API log or retry.";
      const hasLogPath =
        typeof state.logPath === "string" && state.logPath.trim().length > 0;
      // Avoid the View Transitions API here: Linux WebKitGTK 4.1 (2.52.x)
      // SIGSEGVs under WEBKIT_DISABLE_DMABUF_RENDERER=1 during View Transitions.
      card.setAttribute("data-failed", "");
      if (errorDetailEl) errorDetailEl.textContent = detail;
      if (openLogBtn) openLogBtn.hidden = !hasLogPath;
      if (errorPanel) errorPanel.hidden = false;
      retryBtn?.focus();
      return;
    }

    if (wasFailed) {
      elapsedSeconds = 0;
      setAct(isReducedMotion ? "logo" : "build");
      card.removeAttribute("data-failed");
      if (errorPanel) errorPanel.hidden = true;
      renderFrame(desktopTimelineFrame(0));
      startLoop();
    }

    setProgress(state.progress);

    if (nextStage === "completing") {
      void finishAndClose();
    }
  }

  // Dragging anywhere on the frameless card except interactive controls.
  card.addEventListener("mousedown", (event) => {
    if (event.button !== 0) return;
    if (event.target instanceof Element && event.target.closest("button, a, input, [data-no-drag]")) {
      return;
    }
    void safeInvoke("desktop_splash_start_dragging");
  });

  // A failed subscription must not leave the user staring at a stale boot
  // snapshot. Stop refreshing as soon as the user can act or the window closes.
  function refreshWithoutEvents() {
    if (listening || isTerminalStage(currentStage) || !getTauriInvoke()) return;
    window.setTimeout(async () => {
      if (closing || isTerminalStage(currentStage)) return;
      const snapshot = await safeInvoke("desktop_splash_ready");
      applyState(snapshot);
      refreshWithoutEvents();
    }, 500);
  }

  retryBtn?.addEventListener("click", async () => {
    const before = stateVersion;
    retryBtn.disabled = true;
    const snapshot = await safeInvoke("desktop_splash_retry");
    retryBtn.disabled = false;
    // Keep the error and all actions visible on rejection. A live event
    // delivered during the request is more recent than its response.
    if (before === stateVersion) applyState(snapshot);
    if (currentStage === "failed") retryBtn.focus();
    refreshWithoutEvents();
  });

  openLogBtn?.addEventListener("click", () => {
    void safeInvoke("desktop_splash_open_log");
  });

  quitBtn?.addEventListener("click", () => {
    void safeInvoke("desktop_splash_quit");
  });

  if (typeof ResizeObserver === "function") {
    const observer = new ResizeObserver(() => {
      measureStage();
      renderFrame(desktopTimelineFrame(elapsedSeconds));
    });
    observer.observe(stage);
  }

  window.addEventListener("resize", () => {
    measureStage();
    renderFrame(desktopTimelineFrame(elapsedSeconds));
  });

  lightThemeMq?.addEventListener?.("change", (event) => {
    isLightTheme = event.matches;
    renderFrame(desktopTimelineFrame(elapsedSeconds));
  });

  reducedMotionMq?.addEventListener?.("change", (event) => {
    isReducedMotion = event.matches;
    if (isReducedMotion) {
      stopLoop();
      setAct("logo");
    } else if (currentStage !== "failed" && !closing) {
      renderFrame(desktopTimelineFrame(elapsedSeconds));
      startLoop();
    }
  });

  // Paint frame 0 synchronously before notifying Tauri so the splash is crisp on first map.
  measureStage();
  renderFrame(0);

  void (async () => {
    let readyInvokeSent = false;
    let sawLiveEventAfterReadySent = false;

    const listen = getTauriListen();
    if (listen) {
      try {
        await listen("desktop-startup:state", (event) => {
          if (readyInvokeSent) {
            sawLiveEventAfterReadySent = true;
          }
          applyState(event?.payload);
        });
        listening = true;
      } catch {
        // Continue with snapshots returned by desktop_splash_ready.
      }
    }

    await waitForOnePaintOrTimeout(READY_PAINT_FALLBACK_MS);
    readyInvokeSent = true;
    const initialSnapshot = await safeInvoke("desktop_splash_ready");
    if (initialSnapshot && typeof initialSnapshot === "object") {
      const snapshotStage =
        typeof initialSnapshot.stage === "string" ? initialSnapshot.stage : "";
      const shouldApplySnapshot =
        !sawLiveEventAfterReadySent ||
        (isTerminalStage(snapshotStage) && !isTerminalStage(currentStage));
      if (shouldApplySnapshot) {
        applyState(initialSnapshot);
      }
    }
    refreshWithoutEvents();
    startLoop();
  })();
}

if (document.readyState === "loading") {
  document.addEventListener("DOMContentLoaded", initSplash, { once: true });
} else {
  initSplash();
}
