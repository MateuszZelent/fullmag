import { runAssembly } from "./session-assembly.mjs?player=3";

// The browser owns presentation of the transferred canvas. No frame bitmaps
// or geometry need to cross the busy application thread during startup.
let playback;
self.onmessage = ({ data: { surface, state } }) => {
  if (surface) playback = runAssembly(surface, (frame) => self.postMessage(frame));
  if (state) playback.update(state);
};
const supported = typeof self.requestAnimationFrame === "function"
  && typeof OffscreenCanvas !== "undefined"
  && new OffscreenCanvas(1, 1).getContext("2d");
self.postMessage(supported ? "ready" : "unsupported");
