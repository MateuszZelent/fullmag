"use client";

import { useEffect, useMemo, type JSX } from "react";
import {
  BufferGeometry,
  Color,
  DoubleSide,
  Float32BufferAttribute,
  Line as ThreeLine,
  LineBasicMaterial,
  MeshBasicMaterial,
  RingGeometry,
  type ColorRepresentation,
} from "three";

import type { HysteresisPointSchema } from "@/kernel/api/apiTypes";
import type { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import type { Viewport3DColors } from "../viewport3dTypes";

export interface VortexCoreTrajectorySample {
  readonly x_m: number;
  readonly y_m: number;
  readonly z_m: number;
  readonly polarity?: number | null;
  readonly chirality?: number | null;
  readonly radius_m?: number | null;
  readonly local_energy_j?: number | null;
  readonly multi_core_detected?: boolean | null;
}

export interface VortexCoreOverlayModel {
  readonly id: string;
  readonly samples: readonly VortexCoreTrajectorySample[];
  readonly latestCore: VortexCoreTrajectorySample;
  readonly markerInnerRadiusM: number;
  readonly markerOuterRadiusM: number;
}

export function vortexCoreSamplesFromHysteresisPoints(
  points: readonly HysteresisPointSchema[],
  zHeightM = 0,
): VortexCoreTrajectorySample[] {
  const samples: VortexCoreTrajectorySample[] = [];
  for (const pt of points) {
    if (
      typeof pt.vortex_core_x_m !== "number" ||
      !Number.isFinite(pt.vortex_core_x_m) ||
      typeof pt.vortex_core_y_m !== "number" ||
      !Number.isFinite(pt.vortex_core_y_m)
    ) {
      continue;
    }
    samples.push({
      x_m: pt.vortex_core_x_m,
      y_m: pt.vortex_core_y_m,
      z_m: Number.isFinite(zHeightM) ? zHeightM : 0,
      polarity: pt.vortex_core_polarity ?? null,
      chirality: pt.vortex_core_chirality ?? null,
      radius_m: pt.vortex_core_radius_m ?? null,
      local_energy_j: pt.vortex_core_local_energy_j ?? null,
      multi_core_detected: pt.vortex_multi_core_detected ?? null,
    });
  }
  return samples;
}

export function buildVortexCoreOverlayModel(
  samples: readonly VortexCoreTrajectorySample[],
  options: { id?: string; defaultRadiusM?: number } = {},
): VortexCoreOverlayModel | null {
  const valid = samples.filter(
    (s) =>
      Number.isFinite(s.x_m) &&
      Number.isFinite(s.y_m) &&
      Number.isFinite(s.z_m),
  );
  const latestCore = valid[valid.length - 1];
  if (!latestCore) return null;

  const baseRadius =
    typeof latestCore.radius_m === "number" &&
    Number.isFinite(latestCore.radius_m) &&
    latestCore.radius_m > 0
      ? latestCore.radius_m
      : options.defaultRadiusM && Number.isFinite(options.defaultRadiusM) && options.defaultRadiusM > 0
        ? options.defaultRadiusM
        : 12e-9;

  return {
    id: options.id ?? "mtj-vortex-core-overlay",
    samples: valid,
    latestCore,
    markerInnerRadiusM: Math.max(1e-10, baseRadius * 0.65),
    markerOuterRadiusM: Math.max(2e-10, baseRadius * 1.15),
  };
}

function resolvePolarityColor(
  polarity: number | null | undefined,
  colors: Pick<Viewport3DColors, "accent" | "danger" | "wire">,
): Color {
  const raw: ColorRepresentation =
    polarity != null && polarity > 0
      ? colors.accent
      : polarity != null && polarity < 0
        ? (colors.danger ?? colors.accent)
        : colors.wire;
  return new Color(raw);
}

export interface VortexCoreOverlayResources {
  readonly trajectoryGeometry: BufferGeometry | null;
  readonly trajectoryMaterial: LineBasicMaterial | null;
  readonly trajectoryLine: ThreeLine | null;
  readonly markerGeometry: RingGeometry;
  readonly markerMaterial: MeshBasicMaterial;
  dispose: () => void;
}

export function createVortexCoreOverlayResources(
  model: VortexCoreOverlayModel,
  colors: Pick<Viewport3DColors, "accent" | "danger" | "wire">,
): VortexCoreOverlayResources {
  let trajectoryGeometry: BufferGeometry | null = null;
  let trajectoryMaterial: LineBasicMaterial | null = null;
  let trajectoryLine: ThreeLine | null = null;

  if (model.samples.length >= 2) {
    trajectoryGeometry = new BufferGeometry();
    const positions = new Float32Array(model.samples.length * 3);
    const vertexColors = new Float32Array(model.samples.length * 3);
    for (let i = 0; i < model.samples.length; i += 1) {
      const sample = model.samples[i]!;
      positions[i * 3] = sample.x_m;
      positions[i * 3 + 1] = sample.y_m;
      positions[i * 3 + 2] = sample.z_m;
      const c = resolvePolarityColor(sample.polarity, colors);
      vertexColors[i * 3] = c.r;
      vertexColors[i * 3 + 1] = c.g;
      vertexColors[i * 3 + 2] = c.b;
    }
    trajectoryGeometry.setAttribute("position", new Float32BufferAttribute(positions, 3));
    trajectoryGeometry.setAttribute("color", new Float32BufferAttribute(vertexColors, 3));
    trajectoryGeometry.computeBoundingSphere();

    trajectoryMaterial = new LineBasicMaterial({
      vertexColors: true,
      transparent: true,
      opacity: 0.92,
      depthTest: false,
    });
    trajectoryLine = new ThreeLine(trajectoryGeometry, trajectoryMaterial);
  }

  const markerGeometry = new RingGeometry(
    model.markerInnerRadiusM,
    model.markerOuterRadiusM,
    32,
  );
  const markerMaterial = new MeshBasicMaterial({
    color: resolvePolarityColor(model.latestCore.polarity, colors),
    transparent: true,
    opacity: 0.95,
    side: DoubleSide,
    depthTest: false,
  });

  return {
    trajectoryGeometry,
    trajectoryMaterial,
    trajectoryLine,
    markerGeometry,
    markerMaterial,
    dispose: () => {
      trajectoryGeometry?.dispose();
      trajectoryMaterial?.dispose();
      markerGeometry.dispose();
      markerMaterial.dispose();
    },
  };
}

export function VortexCoreOverlayLayer({
  colors,
  model,
  tracker,
}: {
  colors: Pick<Viewport3DColors, "accent" | "danger" | "wire">;
  model: VortexCoreOverlayModel;
  tracker?: Viewport3DResourceTracker | null;
}): JSX.Element {
  const resources = useMemo(
    () => createVortexCoreOverlayResources(model, colors),
    [colors, model],
  );

  useEffect(() => {
    if (tracker) {
      if (resources.trajectoryGeometry) {
        tracker.track("geometry", resources.trajectoryGeometry, {
          label: "MTJ vortex core trajectory",
          owner: model.id,
        });
      }
      if (resources.trajectoryMaterial) {
        tracker.track("material", resources.trajectoryMaterial, {
          label: "MTJ vortex core trajectory material",
          owner: model.id,
        });
      }
      tracker.track("geometry", resources.markerGeometry, {
        label: "MTJ vortex core marker",
        owner: model.id,
      });
      tracker.track("material", resources.markerMaterial, {
        label: "MTJ vortex core marker material",
        owner: model.id,
      });
    }
    return () => {
      if (tracker) {
        if (resources.trajectoryGeometry) {
          tracker.release("geometry", resources.trajectoryGeometry, "vortex-core-cleanup");
        }
        if (resources.trajectoryMaterial) {
          tracker.release("material", resources.trajectoryMaterial, "vortex-core-cleanup");
        }
        tracker.release("geometry", resources.markerGeometry, "vortex-core-cleanup");
        tracker.release("material", resources.markerMaterial, "vortex-core-cleanup");
      }
      resources.dispose();
    };
  }, [model.id, resources, tracker]);

  return (
    <group
      userData={{
        overlayKind: "vortex-core",
        multiCoreDetected: Boolean(model.latestCore.multi_core_detected),
        polarity: model.latestCore.polarity ?? null,
        chirality: model.latestCore.chirality ?? null,
      }}
    >
      {resources.trajectoryLine ? (
        <primitive object={resources.trajectoryLine} renderOrder={125} />
      ) : null}
      <mesh
        geometry={resources.markerGeometry}
        material={resources.markerMaterial}
        position={[model.latestCore.x_m, model.latestCore.y_m, model.latestCore.z_m]}
        renderOrder={126}
      />
    </group>
  );
}
