import { useFrame, useThree } from "@react-three/fiber";
import { useEffect, useMemo, useRef, type RefObject } from "react";

import { useBatchedInvalidate } from "../viewport3dBatchedInvalidate";
import {
  createViewport3DFrameRateSampler,
  createViewport3DInteractionQuality,
  VIEWPORT_MOTION_PAUSE_MS,
  type Viewport3DFrameRateChannel,
  type Viewport3DInteractionMeshMode,
} from "../viewport3dFrameRate";
import type { Viewport3DCameraGestureRef } from "./viewport3DCameraGesture";

export function Viewport3DFramePerformance({
  cameraGesture,
  channel,
  mode,
  moveGestureActive,
  showFps,
  simplified,
}: {
  cameraGesture: Viewport3DCameraGestureRef;
  channel?: Viewport3DFrameRateChannel;
  mode: Viewport3DInteractionMeshMode;
  moveGestureActive: boolean;
  showFps: boolean;
  simplified: RefObject<boolean>;
}) {
  const quality = useMemo(createViewport3DInteractionQuality, []);
  const sampler = useMemo(createViewport3DFrameRateSampler, []);
  const invalidate = useBatchedInvalidate("mesh-part-wireframe");
  const ownerDocument = useThree((state) => state.gl.domElement.ownerDocument);
  const objectMotionAt = useRef(-Infinity);
  const sampledMotionAt = useRef(-Infinity);
  const restoreAfterPause = useMemo(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const restore = () => {
      timer = undefined;
      if (!simplified.current) return;
      const wait = sampledMotionAt.current + VIEWPORT_MOTION_PAUSE_MS - performance.now();
      if (wait > 0) timer = setTimeout(restore, wait);
      else invalidate();
    };
    return {
      schedule() {
        timer ??= setTimeout(restore, VIEWPORT_MOTION_PAUSE_MS);
      },
      cancel() {
        clearTimeout(timer);
        timer = undefined;
      },
    };
  }, [invalidate, simplified]);

  useEffect(() => restoreAfterPause.cancel, [restoreAfterPause]);

  useEffect(() => {
    if (!moveGestureActive) return;
    objectMotionAt.current = -Infinity;
    const trackMove = () => { objectMotionAt.current = performance.now(); };
    ownerDocument.addEventListener("pointermove", trackMove, { passive: true });
    return () => ownerDocument.removeEventListener("pointermove", trackMove);
  }, [moveGestureActive, ownerDocument]);

  useEffect(() => {
    sampler.reset();
  }, [sampler, showFps]);

  useEffect(() => {
    invalidate();
  }, [invalidate, mode, moveGestureActive]);

  // Read OrbitControls' updated gesture before mesh layers choose their buffers.
  useFrame(() => {
    const now = performance.now();
    const camera = cameraGesture.current;
    const visible = !ownerDocument.hidden;
    const motionAt = moveGestureActive ? objectMotionAt.current : camera.lastMotionAt;
    const recentlyMoved = visible && now - motionAt < VIEWPORT_MOTION_PAUSE_MS;
    const gesture = !recentlyMoved ? null
      : moveGestureActive ? "move"
      : camera.active && camera.changed ? camera.epoch : null;
    const moved = gesture !== null && motionAt !== sampledMotionAt.current;
    if (moved) sampledMotionAt.current = motionAt;

    simplified.current = quality.update(now, gesture, mode, moved);
    if (simplified.current) restoreAfterPause.schedule();
    else restoreAfterPause.cancel();
    if (!showFps || !channel) return;
    if (!visible) {
      sampler.reset();
      return;
    }

    const sample = sampler.frame(now);
    if (sample) channel.publish(Math.round(sample.fps));
  }, -0.5);
  return null;
}
