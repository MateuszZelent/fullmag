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
  const [fps, setFps] = useState<number | null>(null);
  useEffect(() => {
    let timeout: ReturnType<typeof setTimeout> | undefined;
    const unsubscribe = channel.subscribe((next) => {
      clearTimeout(timeout);
      setFps(next);
      timeout = setTimeout(() => setFps(null), VIEWPORT_FPS_READOUT_TIMEOUT_MS);
    });
    return () => {
      unsubscribe();
      clearTimeout(timeout);
    };
  }, [channel]);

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
