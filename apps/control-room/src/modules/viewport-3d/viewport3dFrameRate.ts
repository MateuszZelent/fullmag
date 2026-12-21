const SAMPLE_WINDOW_MS = 450;
export const VIEWPORT_FPS_READOUT_TIMEOUT_MS = 1_200;
export const VIEWPORT_MOTION_PAUSE_MS = 1_000;
const SLOW_FPS = 28;
const SLOW_WINDOWS_TO_SIMPLIFY = 2;

export type Viewport3DInteractionMeshMode = "auto" | "on" | "off";
type InteractionGesture = number | "move" | null;

export function createViewport3DFrameRateSampler() {
  let firstFrame: number | null = null;
  let lastFrame: number | null = null;
  let frames = 0;
  let slowFrames = 0;

  return {
    reset() {
      firstFrame = lastFrame = null;
      frames = slowFrames = 0;
    },
    frame(now: number) {
      const gap = lastFrame === null ? Infinity : now - lastFrame;
      lastFrame = now;
      if (firstFrame === null || gap > VIEWPORT_MOTION_PAUSE_MS) {
        firstFrame = now;
        frames = slowFrames = 0;
        return null;
      }

      frames += 1;
      if (gap > 1000 / SLOW_FPS) slowFrames += 1;
      const elapsed = now - firstFrame;
      if (elapsed < SAMPLE_WINDOW_MS || frames < 2) return null;

      const fps = frames * 1000 / elapsed;
      const sample = { fps, sustainedSlowdown: fps < SLOW_FPS && slowFrames * 2 > frames };
      firstFrame = now;
      frames = slowFrames = 0;
      return sample;
    },
  };
}

export function createViewport3DInteractionQuality() {
  const sampler = createViewport3DFrameRateSampler();
  let activeGesture: InteractionGesture = null;
  let lastMotionFrame: number | null = null;
  let lastMode: Viewport3DInteractionMeshMode | null = null;
  let slowWindows = 0;
  let motionFrames = 0;
  let simplified = false;

  return {
    update(now: number, gesture: InteractionGesture, mode: Viewport3DInteractionMeshMode, moved = true) {
      if (gesture !== activeGesture || mode !== lastMode ||
          (lastMotionFrame !== null && now - lastMotionFrame > VIEWPORT_MOTION_PAUSE_MS)) {
        sampler.reset();
        activeGesture = gesture;
        lastMode = mode;
        lastMotionFrame = null;
        slowWindows = motionFrames = 0;
        simplified = false;
      }

      if (gesture === null || mode === "off") return false;
      if (moved) {
        lastMotionFrame = now;
        motionFrames += 1;
      }
      if (lastMotionFrame === null) return false;
      if (mode === "on") {
        simplified = true;
        return true;
      }
      // Measure at full detail. A faster preview would otherwise switch itself off.
      if (simplified) return true;
      const sample = sampler.frame(now);
      if (sample) {
        slowWindows = sample.sustainedSlowdown && motionFrames >= 2 ? slowWindows + 1 : 0;
        motionFrames = 0;
        simplified = slowWindows >= SLOW_WINDOWS_TO_SIMPLIFY;
      }
      return simplified;
    },
  };
}

export function createViewport3DFrameRateChannel() {
  const listeners = new Set<(fps: number) => void>();
  return {
    subscribe(listener: (fps: number) => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    publish(fps: number) {
      listeners.forEach((listener) => listener(fps));
    },
  };
}

export type Viewport3DFrameRateChannel = ReturnType<typeof createViewport3DFrameRateChannel>;
