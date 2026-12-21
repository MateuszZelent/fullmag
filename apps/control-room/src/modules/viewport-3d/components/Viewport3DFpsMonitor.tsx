import { useEffect, useState } from "react";

import {
  VIEWPORT_FPS_READOUT_TIMEOUT_MS,
  type Viewport3DFrameRateChannel,
} from "../viewport3dFrameRate";
import { useViewport3DAppearance } from "../viewport3dStore";

export function Viewport3DFpsMonitor({ channel }: { channel: Viewport3DFrameRateChannel }) {
  const { showFps } = useViewport3DAppearance();
  return showFps ? <Viewport3DFpsReadout channel={channel} /> : null;
}

function Viewport3DFpsReadout({ channel }: { channel: Viewport3DFrameRateChannel }) {
  const [sample, setSample] = useState<{ fps: number } | null>(null);
  useEffect(() => channel.subscribe((fps) => setSample({ fps })), [channel]);
  useEffect(() => {
    if (!sample) return;
    const timeout = setTimeout(() => setSample(null), VIEWPORT_FPS_READOUT_TIMEOUT_MS);
    return () => clearTimeout(timeout);
  }, [sample]);

  const fps = sample?.fps ?? null;
  return (
    <span
      aria-label={fps === null ? "Viewport frame rate idle" : `Viewport frame rate ${fps} FPS`}
      className="fm-viewport-3d__fps-monitor"
      role="note"
    >
      {fps ?? "—"} FPS
    </span>
  );
}
