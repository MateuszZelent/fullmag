"use client";

import { useEffect, useMemo, type JSX } from "react";
import {
  BufferGeometry,
  Color,
  Float32BufferAttribute,
  PointsMaterial,
} from "three";

import type { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import type { Viewport3DColors } from "../viewport3dTypes";
import type { SpatialFftOverlayModel } from "./useSpatialFftOverlay";

export interface SpatialFftOverlayResources {
  readonly geometry: BufferGeometry;
  readonly material: PointsMaterial;
  dispose: () => void;
}

export function createSpatialFftOverlayResources(
  model: SpatialFftOverlayModel,
  colors: Pick<Viewport3DColors, "accent" | "danger" | "field" | "wire">,
): SpatialFftOverlayResources {
  const lowColor = new Color(colors.wire);
  const midColor = new Color(colors.field || colors.accent);
  const highColor = new Color(
    model.displayMode === "phase_rad"
      ? colors.accent
      : (colors.danger ?? colors.accent),
  );
  const temp = new Color();

  const vertexColors = new Float32Array(model.pointCount * 3);
  for (let i = 0; i < model.pointCount; i += 1) {
    const t = Math.max(0, Math.min(1, model.normalizedValues[i] ?? 0));
    if (t < 0.5) {
      temp.copy(lowColor).lerp(midColor, t * 2);
    } else {
      temp.copy(midColor).lerp(highColor, (t - 0.5) * 2);
    }
    vertexColors[i * 3] = temp.r;
    vertexColors[i * 3 + 1] = temp.g;
    vertexColors[i * 3 + 2] = temp.b;
  }

  const geometry = new BufferGeometry();
  geometry.setAttribute("position", new Float32BufferAttribute(model.positions, 3));
  geometry.setAttribute("color", new Float32BufferAttribute(vertexColors, 3));
  geometry.computeBoundingSphere();

  const material = new PointsMaterial({
    vertexColors: true,
    transparent: true,
    opacity: 0.9,
    size: 6,
    sizeAttenuation: false,
    depthTest: false,
  });

  return {
    geometry,
    material,
    dispose: () => {
      geometry.dispose();
      material.dispose();
    },
  };
}

export function SpatialFftModeLayer({
  colors,
  model,
  tracker,
}: {
  colors: Pick<Viewport3DColors, "accent" | "danger" | "field" | "wire">;
  model: SpatialFftOverlayModel;
  tracker?: Viewport3DResourceTracker | null;
}): JSX.Element {
  const resources = useMemo(
    () => createSpatialFftOverlayResources(model, colors),
    [colors, model],
  );

  useEffect(() => {
    if (tracker) {
      tracker.track("geometry", resources.geometry, {
        byteLength: model.positions.byteLength,
        label: "MTJ spatial FFT overlay",
        owner: model.id,
      });
      tracker.track("material", resources.material, {
        label: "MTJ spatial FFT material",
        owner: model.id,
      });
    }
    return () => {
      if (tracker) {
        tracker.release("geometry", resources.geometry, "spatial-fft-cleanup");
        tracker.release("material", resources.material, "spatial-fft-cleanup");
      }
      resources.dispose();
    };
  }, [model.id, model.positions.byteLength, resources, tracker]);

  return (
    <points
      frustumCulled
      geometry={resources.geometry}
      material={resources.material}
      renderOrder={124}
      userData={{
        displayMode: model.displayMode,
        frequencyGHz: model.frequencyGHz,
        overlayKind: "spatial-fft",
        pointCount: model.pointCount,
      }}
    />
  );
}
