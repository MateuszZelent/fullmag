"use client";

import { useEffect, useLayoutEffect, useMemo } from "react";
import { type ColorRepresentation } from "three";

import { useBatchedInvalidate } from "../viewport3dBatchedInvalidate";
import type { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import { useViewport3DTrimAndPeelState } from "../viewport3dStore";
import { applyViewport3DTrimShaderPatch } from "../viewport3dTrimShader";

import { type FrozenSpinsOverlayModel, createFrozenSpinsOverlayResources } from "./FrozenSpinsOverlay.model";

export function FrozenSpinsOverlay({
  color,
  model,
  tracker,
}: {
  color: ColorRepresentation;
  model: FrozenSpinsOverlayModel;
  tracker: Viewport3DResourceTracker;
}) {
  const invalidate = useBatchedInvalidate("frozen-spins-overlay");
  const { trim, dynamicCameraPeel: peel } = useViewport3DTrimAndPeelState();
  const trimApply = trim.mode !== "off" && trim.scope === "scene";
  const peelApply = peel.enabled && peel.scope === "scene";
  const resources = useMemo(
    () => createFrozenSpinsOverlayResources(model.positions, color),
    [color, model.positions],
  );
  const { geometry, material } = resources;

  useLayoutEffect(() => {
    applyViewport3DTrimShaderPatch(material, { peelApply, trimApply });
    invalidate();
  }, [invalidate, material, peelApply, trimApply]);

  useEffect(() => {
    tracker.track("geometry", geometry, {
      byteLength: model.positions.byteLength,
      label: "Frozen Spins overlay positions",
      owner: `frozen-spins:${model.previewId}`,
    });
    tracker.track("material", material, {
      label: "Frozen Spins overlay material",
      owner: `frozen-spins:${model.previewId}`,
    });
    tracker.recordDirtyFrame("frozen-spins-overlay");
    invalidate();
    return () => {
      tracker.release("geometry", geometry, "frozen-spins-overlay-cleanup");
      tracker.release("material", material, "frozen-spins-overlay-cleanup");
      tracker.recordDirtyFrame("frozen-spins-overlay-cleanup");
      invalidate();
    };
  }, [geometry, invalidate, material, model.positions.byteLength, model.previewId, tracker]);

  return (
    <points
      frustumCulled
      geometry={geometry}
      material={material}
      renderOrder={120}
      userData={{
        carrierKind: model.carrierKind,
        previewId: model.previewId,
      }}
    />
  );
}
