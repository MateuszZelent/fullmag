"use client";

import { useMemo } from "react";
import { resolveCanonicalQuantityId } from "@/kernel/api/quantityIds";
import { useViewport3DTrimAndPeelState } from "../viewport3dStore";
import type { LivePhaseUniform } from "@/kernel/visualization/livePhaseUniform";
import type { VisualizationTargetSettings } from "@/kernel/visualization/ObjectVisualizationController";
import type { SessionResourceIdentity } from "@/kernel/resources/sessionResourceIdentity";
import type { ModeCompositionFieldLayerSnapshotMap } from "@/kernel/visualization/ModeCompositionFieldLayerController";

import type {
  Viewport3DMeshPart,
  Viewport3DPartSelection,
} from "../viewport3dDomainAdapter";
import type { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import type {
  Viewport3DMagnetizationTexturePreview,
  Viewport3DPrimitiveRenderModel,
} from "../viewport3dPrimitiveModel";
import {
  isViewport3DTopologyCurrent,
  resolveUnavailableTopologyVisualizationSettings,
  type Viewport3DTopologyFreshness,
} from "../viewport3dTopologyStaleness";
import type {
  Viewport3DFieldRenderModel,
  Viewport3DTopologyRenderModel,
  Viewport3DTopologyPartRenderModel,
} from "../viewport3dRenderModel";
import type { ScalarColorBuffer } from "../viewport3dFieldMapping";
import type { Viewport3DColors } from "../viewport3dTypes";
import { MeshPartLayer } from "./MeshPartLayer";
import {
  buildSharedFemInterfaceFaceKeys,
  type MechanicalDisplacementCarrier,
} from "./MeshPartLayer.model";
import { resolveMeshPartPresentationColor } from "./viewport3DLayerSettings";
import type { Viewport3DMaterialProfile } from "./viewport3DMaterialProfile";
import type { VectorFieldLayerVectorStyle } from "./VectorFieldLayer.model";
import type { Viewport3DRenderAdoptionRegistry } from "../model/viewport3DRenderAdoptionRegistry";
import { modeCompositionTargetIdForMeshPart } from "../model/modeCompositionViewportProjection";

export function TopologyMeshLayer({
  adoptionRegistry,
  authoredTextureSurfaceObjectIds,
  colors,
  cutOpen = false,
  primitiveModel,
  sessionIdentity,
  vectorColorMode,
  vectorScale,
  fieldModel,
  getPartSettings,
  materialProfile,
  magnetizationTexturePreviews,
  mechanicalDisplacementField,
  meshQualityColors,
  meshQualityOverlayVisible,
  modeCompositionFieldLayers,
  modeCompositionId,
  modeCompositionPhaseUniformByLayerId,
  onSelectPart,
  onGeometryReady,
  replacementObjectIds,
  onRenderableGeometryChange,
  renderableGeometryStageVisible = true,
  selectedObjectId = null,
  tracker,
  topologyModel,
  topologyFreshness,
  vectorStyle,
}: {
  adoptionRegistry?: Viewport3DRenderAdoptionRegistry;
  authoredTextureSurfaceObjectIds?: ReadonlySet<string>;
  colors: Viewport3DColors;
  cutOpen?: boolean;
  primitiveModel?: Viewport3DPrimitiveRenderModel | null;
  sessionIdentity?: SessionResourceIdentity | null;
  vectorColorMode: string;
  vectorScale: number;
  fieldModel: Viewport3DFieldRenderModel | null;
  getPartSettings: (part: Viewport3DMeshPart) => VisualizationTargetSettings;
  materialProfile: Viewport3DMaterialProfile;
  magnetizationTexturePreviews: Map<string, Viewport3DMagnetizationTexturePreview>;
  mechanicalDisplacementField?: MechanicalDisplacementCarrier | null;
  meshQualityColors: ScalarColorBuffer | null;
  meshQualityOverlayVisible: boolean;
  modeCompositionFieldLayers?: ModeCompositionFieldLayerSnapshotMap;
  modeCompositionId?: string | null;
  modeCompositionPhaseUniformByLayerId?: ReadonlyMap<string, LivePhaseUniform>;
  onSelectPart: (selection: Viewport3DPartSelection) => void;
  onGeometryReady?: (part: Viewport3DTopologyPartRenderModel<Viewport3DMeshPart>, ready: boolean) => void;
  replacementObjectIds?: ReadonlySet<string>;
  onRenderableGeometryChange?: (
    renderableGeometryKey: string,
    ready: boolean,
  ) => void;
  renderableGeometryStageVisible?: boolean;
  selectedObjectId?: string | null;
  tracker: Viewport3DResourceTracker;
  topologyModel: Viewport3DTopologyRenderModel<Viewport3DMeshPart> | null;
  topologyFreshness: Viewport3DTopologyFreshness;
  vectorStyle: VectorFieldLayerVectorStyle;
}) {
  const topologyCurrent = isViewport3DTopologyCurrent(topologyFreshness);
  const resolvedFieldModel = topologyCurrent
    ? fieldModel
    : null;

  const magneticParts = topologyModel?.magneticParts ?? null;
  const primitiveObjects = primitiveModel?.objects ?? null;

  const magneticPartDescriptors = useMemo(() => {
    if (!magneticParts?.length) return [];
    return magneticParts.map((partModel) => {
      const settings = getPartSettings(partModel.part);
      const previewObject = primitiveObjects?.find((object) =>
        [object.objectId, object.objectId.endsWith("_geom")
          ? object.objectId.slice(0, -5) : object.objectId + "_geom"]
          .some((id) => id === partModel.part.object_id || id === partModel.part.geometry_id),
      );
      const replacementVisible = !topologyCurrent || !previewObject ||
        previewObject.role !== "antenna" || !replacementObjectIds ||
        replacementObjectIds.has(previewObject.objectId);
      const authoredTextureOwnsSurface = previewObject !== undefined &&
        authoredTextureSurfaceObjectIds?.has(previewObject.objectId);
      const topologySettings = topologyCurrent
        ? settings
        : resolveUnavailableTopologyVisualizationSettings(settings);
      // The authored texture fills the object's surface. Drawing the FEM
      // solid over it makes the two tessellations intersect at the sidewall.
      const partSettings = authoredTextureOwnsSurface &&
        topologySettings.shaderVisible &&
        topologySettings.surfaceColorSource !== "solid" &&
        resolveCanonicalQuantityId(topologySettings.activeQuantityId) === "m"
        ? { ...topologySettings, shaderVisible: false }
        : topologySettings;
      const modeTargetId = modeCompositionTargetIdForMeshPart(partModel.part);
      const modeCompositionSnapshot = modeTargetId
        ? modeCompositionFieldLayers?.get(modeTargetId) ?? null
        : null;
      const modeCompositionPhase = modeCompositionSnapshot?.layer
        ? modeCompositionPhaseUniformByLayerId?.get(
            modeCompositionSnapshot.layer.layer_id,
          ) ?? null
        : null;
      const modalSurfaceOpaque = Boolean(
        modeCompositionSnapshot?.layer &&
          (modeCompositionSnapshot.layer.appearance.opacity ?? 1) >= 1,
      );
      const surfaceVisible =
        replacementVisible &&
        ((partSettings.visible && partSettings.shaderVisible) ||
          Boolean(modeCompositionSnapshot?.layer));
      const surfaceOpaque =
        surfaceVisible &&
        (modeCompositionSnapshot?.layer
          ? modalSurfaceOpaque
          : partSettings.surfaceOpacityPercent >= 100);
      return {
        modeCompositionPhase,
        modeCompositionSnapshot,
        partModel,
        partSettings,
        replacementVisible,
        surfaceOpaque,
        surfaceVisible,
      };
    });
  }, [
    authoredTextureSurfaceObjectIds,
    getPartSettings,
    magneticParts,
    modeCompositionFieldLayers,
    modeCompositionPhaseUniformByLayerId,
    primitiveObjects,
    replacementObjectIds,
    topologyCurrent,
  ]);

  const { trim, dynamicCameraPeel: peel } = useViewport3DTrimAndPeelState();
  const effectiveCutOpen = cutOpen || trim.mode !== "off" || peel.enabled;

  const sharedFemInterface = useMemo(() => {
    if (effectiveCutOpen || magneticPartDescriptors.length < 2) {
      return {
        opaqueInterfaceKey: "",
        shared: null,
        transparentInterfaceKey: "",
      };
    }
    const visibleSurfaceParts = magneticPartDescriptors
      .filter((entry) => entry.surfaceVisible)
      .map((entry) => ({
        opaque: entry.surfaceOpaque,
        partId: entry.partModel.part.id,
        surfaceIndices: entry.partModel.surfaceIndices,
      }));
    if (visibleSurfaceParts.length < 2) {
      return {
        opaqueInterfaceKey: "",
        shared: null,
        transparentInterfaceKey: "",
      };
    }
    const shared = buildSharedFemInterfaceFaceKeys(visibleSurfaceParts);
    const opaqueIds = visibleSurfaceParts
      .filter((entry) => entry.opaque)
      .map((entry) => entry.partId)
      .join(",");
    return {
      opaqueInterfaceKey: shared.opaqueToOpaque.size > 0 ? `oo:${opaqueIds}` : "",
      shared,
      transparentInterfaceKey:
        shared.opaqueSurfaceFaces.size > 0 ? `to:${opaqueIds}` : "",
    };
  }, [effectiveCutOpen, magneticPartDescriptors]);

  if (magneticPartDescriptors.length) {
    return (
      <>
        {magneticPartDescriptors.map(({
          modeCompositionPhase,
          modeCompositionSnapshot,
          partModel,
          partSettings,
          replacementVisible,
          surfaceOpaque,
        }) => {
          const suppressedInterfaceFaceKeys = sharedFemInterface.shared
            ? surfaceOpaque
              ? sharedFemInterface.shared.opaqueToOpaque
              : sharedFemInterface.shared.opaqueSurfaceFaces
            : null;
          const suppressedInterfaceKey = sharedFemInterface.shared
            ? surfaceOpaque
              ? sharedFemInterface.opaqueInterfaceKey
              : sharedFemInterface.transparentInterfaceKey
            : "";
          return (
            <MeshPartLayer
              adoptionRegistry={adoptionRegistry}
              colors={colors}
              surfaceFallbackColor={resolveMeshPartPresentationColor(
                partModel.part.object_id,
                primitiveModel?.objects ?? [],
                colors,
              )}
              sessionIdentity={sessionIdentity}
              fieldModel={resolvedFieldModel}
              key={partModel.part.id}
              magnetizationTexturePreview={(() => {
                const objectId = partModel.part.object_id;
                const geometryId = partModel.part.geometry_id;
                if (objectId) {
                  const direct = magnetizationTexturePreviews.get(objectId);
                  if (direct) return direct;
                  const withGeom = magnetizationTexturePreviews.get(`${objectId}_geom`);
                  if (withGeom) return withGeom;
                  if (objectId.endsWith("_geom")) {
                    const withoutGeom = magnetizationTexturePreviews.get(objectId.slice(0, -5));
                    if (withoutGeom) return withoutGeom;
                  }
                }
                if (geometryId) {
                  const direct = magnetizationTexturePreviews.get(geometryId);
                  if (direct) return direct;
                  const withGeom = magnetizationTexturePreviews.get(`${geometryId}_geom`);
                  if (withGeom) return withGeom;
                  if (geometryId.endsWith("_geom")) {
                    const withoutGeom = magnetizationTexturePreviews.get(geometryId.slice(0, -5));
                    if (withoutGeom) return withoutGeom;
                  }
                }
                return null;
              })()}
              materialProfile={materialProfile}
              mechanicalDisplacementField={mechanicalDisplacementField}
              meshQualityColors={meshQualityOverlayVisible ? meshQualityColors : null}
              modeCompositionId={modeCompositionId ?? null}
              modeCompositionPhase={modeCompositionPhase}
              modeCompositionSnapshot={modeCompositionSnapshot}
              onSelectPart={onSelectPart}
              onRenderableGeometryChange={onRenderableGeometryChange}
              renderableGeometryStageVisible={renderableGeometryStageVisible}
              partModel={partModel}
              onGeometryReady={onGeometryReady}
              renderVisible={replacementVisible}
              selectedObjectId={selectedObjectId}
              settings={partSettings}
              suppressedInterfaceFaceKeys={suppressedInterfaceFaceKeys}
              suppressedInterfaceKey={suppressedInterfaceKey}
              topologyModel={topologyModel}
              tracker={tracker}
              vectorColorMode={vectorColorMode}
              vectorScale={vectorScale}
              vectorStyle={vectorStyle}
            />
          );
        })}
      </>
    );
  }

  return null;
}
