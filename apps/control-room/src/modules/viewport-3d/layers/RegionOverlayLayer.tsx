"use client";

import type { ThreeEvent } from "@react-three/fiber";
import { useCallback, useMemo } from "react";
import { type Material, Quaternion, Vector3 } from "three";

import { useViewport3DTrimAndPeelState } from "../viewport3dStore";
import { isTargetAffectedByViewport3DTrim } from "../viewport3dTrimModel";
import { applyViewport3DTrimShaderPatch } from "../viewport3dTrimShader";

import {
  buildRegionOverlayModels,
  type RegionOverlayInput,
  type RegionOverlayModel,
  type RegionOverlayTheme,
} from "./regionOverlayModel";

export interface RegionOverlaySelection {
  objectId: string;
  regionId: string;
}

export interface RegionOverlayLayerProps {
  onSelectRegion?: (selection: RegionOverlaySelection) => void;
  regions: readonly RegionOverlayInput[];
  selectedObjectId?: string | null;
  selectedRegionId?: string | null;
  theme?: RegionOverlayTheme;
  visible?: boolean;
}

const CYLINDER_DEFAULT_AXIS = new Vector3(0, 1, 0);
const MIN_SHAPE_SIZE = 1e-12;
const CSS_VARIABLE_COLOR_PATTERN = /^var\((--[-_a-zA-Z0-9]+)\)$/;

function resolveCssColorToken(color: string): string {
  const match = CSS_VARIABLE_COLOR_PATTERN.exec(color.trim());
  if (!match || typeof document === "undefined") return color;

  const resolved = getComputedStyle(document.documentElement)
    .getPropertyValue(match[1])
    .trim();
  return resolved || color;
}

export function RegionOverlayLayer({
  onSelectRegion,
  regions,
  selectedObjectId = null,
  selectedRegionId = null,
  theme = "mocha",
  visible = true,
}: RegionOverlayLayerProps) {
  const models = useMemo(
    () =>
      buildRegionOverlayModels(regions, {
        selectedObjectId,
        selectedRegionId,
        theme,
      }),
    [regions, selectedObjectId, selectedRegionId, theme],
  );

  if (!visible || models.length === 0) return null;

  return (
    <group name="region-overlays">
      {models.map((model) => (
        <RegionOverlayShape
          key={model.regionId}
          model={model}
          onSelectRegion={onSelectRegion}
          selectedObjectId={selectedObjectId}
        />
      ))}
    </group>
  );
}

function RegionOverlayShape({
  model,
  onSelectRegion,
  selectedObjectId = null,
}: {
  model: RegionOverlayModel;
  onSelectRegion?: (selection: RegionOverlaySelection) => void;
  selectedObjectId?: string | null;
}) {
  const { trim, dynamicCameraPeel: peel } = useViewport3DTrimAndPeelState();
  const targetTrim = useMemo(
    () =>
      isTargetAffectedByViewport3DTrim({
        objectId: model.objectId,
        peel,
        selectedObjectId,
        trim,
      }),
    [model.objectId, peel, selectedObjectId, trim],
  );
  const attachMaterial = useCallback(
    (material: Material | null) => {
      if (!material) return;
      applyViewport3DTrimShaderPatch(material, {
        peelApply: targetTrim.peelActive,
        trimApply: targetTrim.trimActive,
      });
    },
    [targetTrim.peelActive, targetTrim.trimActive],
  );
  const handlePointerDown = (event: ThreeEvent<PointerEvent>) => {
    event.stopPropagation();
    onSelectRegion?.({ objectId: model.objectId, regionId: model.regionId });
  };
  const selectRegionFromClick = (event: ThreeEvent<MouseEvent>) => {
    event.stopPropagation();
    onSelectRegion?.({ objectId: model.objectId, regionId: model.regionId });
  };

  const quaternion = useMemo(() => {
    if (model.kind !== "cylinder") return undefined;
    const target = new Vector3(...model.axis).normalize();
    return new Quaternion().setFromUnitVectors(CYLINDER_DEFAULT_AXIS, target);
  }, [model]);
  const ownerQuaternion = useMemo(
    () => new Quaternion(...model.transform.quaternion),
    [model.transform.quaternion],
  );

  const wireframeScale = model.style.wireframeScale;
  const wireframeColor = resolveCssColorToken(
    model.style.wireframeColor ?? model.color,
  );

  return (
    <group
      name={`region-overlay:${model.regionId}`}
      position={model.transform.position}
      quaternion={ownerQuaternion}
      scale={model.transform.scale}
    >
      <group
        position={model.center}
        quaternion={quaternion}
      >
        {model.style.wireframeVisible ? (
          <mesh
            onClick={selectRegionFromClick}
            onPointerDown={handlePointerDown}
            renderOrder={43}
            scale={[wireframeScale, wireframeScale, wireframeScale]}
          >
            <RegionOverlayGeometry model={model} />
            <meshBasicMaterial
              color={wireframeColor}
              depthTest
              depthWrite={false}
              opacity={model.style.wireframeOpacity}
              ref={attachMaterial}
              transparent
              wireframe
            />
          </mesh>
        ) : null}
      </group>
    </group>
  );
}

function RegionOverlayGeometry({ model }: { model: RegionOverlayModel }) {
  if (model.kind === "box") {
    return (
      <boxGeometry
        args={[
          Math.max(model.size[0], MIN_SHAPE_SIZE),
          Math.max(model.size[1], MIN_SHAPE_SIZE),
          Math.max(model.size[2], MIN_SHAPE_SIZE),
        ]}
      />
    );
  }

  if (model.kind === "cylinder") {
    return (
      <cylinderGeometry
        args={[
          Math.max(model.radius, MIN_SHAPE_SIZE),
          Math.max(model.radius, MIN_SHAPE_SIZE),
          Math.max(model.height, MIN_SHAPE_SIZE),
          48,
          1,
          false,
        ]}
      />
    );
  }

  return (
    <sphereGeometry
      args={[Math.max(model.radius, MIN_SHAPE_SIZE), 48, 24]}
    />
  );
}
