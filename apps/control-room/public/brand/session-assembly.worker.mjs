import { runAssembly } from "./session-assembly.mjs?player=5";

// The browser owns presentation of the transferred OffscreenCanvas.
// Geometry renders on this dedicated thread without blocking or waiting on React.
let playback = null;

function reportError(error) {
  const message = error instanceof Error ? error.message : String(error ?? "Unknown worker error");
  try {
    self.postMessage({ type: "error", message });
  } catch {
    // Channel may already be closed during disposal.
  }
}

self.addEventListener("error", (event) => {
  reportError(event.error ?? event.message ?? "Worker error");
});

self.addEventListener("unhandledrejection", (event) => {
  reportError(event.reason ?? "Unhandled worker rejection");
});

self.onmessage = ({ data }) => {
  if (!data || typeof data !== "object") return;
  try {
    if (data.type === "diag") {
      self.postMessage({
        type: "diag",
        id: data.id,
        diag: playback ? playback.getDiag() : null,
      });
      return;
    }
    if (data.surface) {
      playback = runAssembly(data.surface, (frame) => self.postMessage(frame));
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
