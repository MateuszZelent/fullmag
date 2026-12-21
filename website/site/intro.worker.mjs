import {
  createHybridAssemblyRenderer,
  hybridAssemblyPhase,
} from "./intro-renderer.mjs";
import {
  INTRO_BUILD_MS,
  introGeometryTime,
  introProgress,
  introStageIndex,
  introStepMs,
} from "./intro-model.mjs";

let playback = null;

function reportError(error) {
  const message =
    error instanceof Error ? error.message : String(error ?? "Unknown worker error");
  try {
    self.postMessage({ type: "error", message });
  } catch {
    // Channel may already be closed during disposal.
  }
}

self.addEventListener("error", (event) => {
  reportError(event.error ?? event.message ?? "Intro worker error");
});

self.addEventListener("unhandledrejection", (event) => {
  reportError(event.reason ?? "Unhandled intro worker rejection");
});

function createIntroPlayback(canvas, report) {
  const context = canvas.getContext("2d");
  if (!context) throw new Error("Missing intro canvas 2D context");
  const draw = createHybridAssemblyRenderer(context);

  let state = null;
  let frame = 0;
  let previous = null;
  let elapsedMs = 0;
  let renderedFrames = 0;
  let lastPercent = -1;
  let lastStage = -1;
  let lastPhase = "";
  let lastBuildDone = false;
  let lastReportAt = -Infinity;

  function isAdvancing(current) {
    return Boolean(
      current &&
        !current.paused &&
        !current.hidden &&
        current.clockArmed !== false,
    );
  }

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
      clockArmed = true,
    } = state;
    const advancing = !paused && clockArmed !== false;
    if (advancing) frame = requestAnimationFrame(render);
    if (advancing) {
      const dtMs = introStepMs(previous, now);
      if (!dragging) {
        elapsedMs += dtMs;
      }
    }
    previous = advancing ? now : null;

    const t = introGeometryTime(elapsedMs);
    const w = Math.max(1, Math.round(width * scale));
    const h = Math.max(1, Math.round(height * scale));
    if (canvas.width !== w) canvas.width = w;
    if (canvas.height !== h) canvas.height = h;

    draw(t, width, height, light, azimuth + Math.max(0, t - 10.6) * 0.16);
    renderedFrames += 1;

    const phase = hybridAssemblyPhase(t);
    const percent = introProgress(elapsedMs);
    const stageIndex = introStageIndex(elapsedMs);
    const buildDone = elapsedMs >= INTRO_BUILD_MS && !paused && !dragging;
    const heartbeatDue = now - lastReportAt >= 120;

    if (
      renderedFrames === 1 ||
      percent !== lastPercent ||
      stageIndex !== lastStage ||
      phase !== lastPhase ||
      buildDone !== lastBuildDone ||
      heartbeatDue
    ) {
      lastPercent = percent;
      lastStage = stageIndex;
      lastPhase = phase;
      lastBuildDone = buildDone;
      lastReportAt = now;
      report({
        type: "frame",
        phase,
        percent,
        stageIndex,
        elapsedMs,
        t,
        buildDone,
        renderedFrames,
      });
    }
  }

  return {
    update(next) {
      const wasAdvancing = isAdvancing(state);
      state = next;
      if (state.hidden || !state.width || !state.height) {
        if (frame) cancelAnimationFrame(frame);
        frame = 0;
        previous = null;
        return;
      }
      const nextAdvancing = isAdvancing(state);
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

self.onmessage = ({ data }) => {
  if (!data || typeof data !== "object") return;
  try {
    if (data.type === "dispose") {
      playback?.dispose();
      playback = null;
      return;
    }
    if (data.surface) {
      playback = createIntroPlayback(data.surface, (message) => self.postMessage(message));
    }
    if (data.state && playback) {
      playback.update(data.state);
    }
  } catch (error) {
    reportError(error);
  }
};

let supported = false;
try {
  supported =
    typeof self.requestAnimationFrame === "function" &&
    typeof OffscreenCanvas !== "undefined" &&
    Boolean(new OffscreenCanvas(1, 1).getContext("2d"));
} catch {
  supported = false;
}

self.postMessage(supported ? "ready" : "unsupported");
