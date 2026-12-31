import type { JsonObject, SceneResource } from "@/kernel/api/apiTypes";
import { parseArray3DGeometry } from "@/kernel/authoring/array3dModel";
import { resolveDraftObjectName } from "@/kernel/authoring/uniqueObjectName";

import { DEFAULT_WOODPILE, readWoodpileParams } from "@/shared/domain/geometry/woodpile";

import type { InspectorPanelProps } from "../../../inspectorTypes";
import {
  eulerDegToQuat,
  quatToEulerDeg,
} from "../../../panels/model-roots/SpecInspectorHost";

import {
  computeDraftSummaryMetrics,
  resolveMeshStatusFromObject,
  resolvePreviewOverlayDraft,
  updateLastValidDraftSnapshot,
} from "./geometryDraftMetrics";
import {
  applyArray3DConfigToGeometry,
  applyInlineNodePatchesToGeometry,
} from "./geometryNodeTreeOps";
import {
  axisVectorFromSymmetryAxis,
  buildCompositeGeometrySummary,
  createPolygonVertexRow,
  normalizePrimitiveKind,
  normalizeZero,
  parseImportedMeshUnitScale,
  parseSymmetryAxis,
  resolveDefaultDraftBaseName,
  vec3ApproxEqual,
  type ObjectGeometrySpecDraft,
  type PolygonVertexRow,
} from "./geometryShared";

export {
  computeDraftSummaryMetrics,
  resolveMeshStatusFromObject,
  resolvePreviewOverlayDraft,
  updateLastValidDraftSnapshot,
};

/* ── Serialization & Parsing ── */

export function serializeGeometryPayload(draft: ObjectGeometrySpecDraft): JsonObject {
  if (draft.compositeSummary && draft.preservedRawGeometry && draft.csgOperation === "none") {
    let next = applyInlineNodePatchesToGeometry(
      draft.preservedRawGeometry,
      draft.inlineNodePatches,
    );
    if (draft.array3dConfig === null && draft.compositeSummary.op === "array") {
      next = applyArray3DConfigToGeometry(next, null) as JsonObject;
    } else if (draft.array3dConfig && draft.array3dConfig.realization === "modifier_in_object") {
      next = applyArray3DConfigToGeometry(next, draft.array3dConfig) as JsonObject;
    }
    return next;
  }

  const rawGeomParams = draft.preservedRawGeometry?.geometry_params;
  const baseParams: Record<string, unknown> =
    rawGeomParams && typeof rawGeomParams === "object" && !Array.isArray(rawGeomParams)
      ? (rawGeomParams as Record<string, unknown>)
      : {};

  let primitiveDescriptor: JsonObject;
  switch (draft.primitiveKind) {
    case "Box":
      primitiveDescriptor = {
        geometry_kind: "Box",
        geometry_params: {
          ...baseParams,
          size: [draft.sizeX, draft.sizeY, draft.sizeZ],
        },
      };
      break;
    case "Cylinder":
      primitiveDescriptor = {
        geometry_kind: "Cylinder",
        geometry_params: {
          ...baseParams,
          radius: draft.radius,
          height: draft.height,
          axis: axisVectorFromSymmetryAxis(draft.symmetryAxis),
        },
      };
      break;
    case "Ellipsoid":
      primitiveDescriptor = {
        geometry_kind: "Ellipsoid",
        geometry_params: {
          ...baseParams,
          size: [draft.sizeX, draft.sizeY, draft.sizeZ],
          radii: [draft.sizeX / 2, draft.sizeY / 2, draft.sizeZ / 2],
        },
      };
      break;
    case "Sphere":
      primitiveDescriptor = {
        geometry_kind: "Sphere",
        geometry_params: {
          ...baseParams,
          radius: draft.radius,
        },
      };
      break;
    case "Tube":
      primitiveDescriptor = {
        geometry_kind: "Tube",
        geometry_params: {
          ...baseParams,
          inner_radius: draft.innerRadius,
          outer_radius: draft.outerRadius,
          height: draft.height,
          axis: draft.symmetryAxis,
        },
      };
      break;
    case "Cone": {
      const { bottom_radius: _legacyBottom, top_radius: _legacyTop, ...coneBaseParams } = baseParams;
      primitiveDescriptor = {
        geometry_kind: "Cone",
        geometry_params: {
          ...coneBaseParams,
          radius_bottom: draft.bottomRadius,
          radius_top: draft.topRadius,
          height: draft.height,
          axis: axisVectorFromSymmetryAxis(draft.symmetryAxis),
        },
      };
      break;
    }
    case "Torus":
      primitiveDescriptor = {
        geometry_kind: "Torus",
        geometry_params: {
          ...baseParams,
          major_radius: draft.majorRadius,
          minor_radius: draft.minorRadius,
          axis: axisVectorFromSymmetryAxis(draft.symmetryAxis),
        },
      };
      break;
    case "ArchWaveguide": {
      const effectiveArchHeight =
        draft.archProfile === "circular_arc"
          ? draft.archRadius * (1 - Math.cos(Math.abs(draft.archAngleRad) / 2))
          : draft.archHeight;
      primitiveDescriptor = {
        geometry_kind: "ArchWaveguide",
        geometry_params: {
          ...baseParams,
          profile_kind: draft.archProfile,
          length: draft.length,
          width: draft.width,
          height: draft.height,
          arch_height: effectiveArchHeight,
          z0: draft.z0,
          ...(draft.archProfile === "circular_arc"
            ? {
                arc_radius: draft.archRadius,
                arc_angle_rad: draft.archAngleRad,
              }
            : {}),
        },
      };
      break;
    }
    case "Woodpile":
      primitiveDescriptor = {
        geometry_kind: "Woodpile",
        geometry_params: { ...draft.woodpile },
      };
      break;
    case "WrinkleShell":
      primitiveDescriptor = {
        geometry_kind: "WrinkleShell",
        geometry_params: {
          ...baseParams,
          width: draft.width,
          period_y: draft.wrinklePeriodY,
          thickness: draft.wrinkleThickness,
          profile_expr: draft.wrinkleProfileExpr.trim(),
          membrane_strain: draft.wrinkleMembraneStrain,
          c13_over_c33: draft.wrinkleC13OverC33,
          z0: draft.z0,
        },
      };
      break;
    case "PolygonExtrusion": {
      const {
        vertices: _legacyVerts,
        height: _legacyHeight,
        axis: _legacyAxis,
        ...prismBaseParams
      } = baseParams;
      primitiveDescriptor = {
        geometry_kind: "PolygonPrism",
        geometry_params: {
          ...prismBaseParams,
          vertices_xy: draft.polygonVertices.map((v) => [v.x_m, v.y_m]),
          thickness: draft.height,
        },
      };
      break;
    }
    case "ImportedMesh": {
      const preservedKind =
        typeof draft.preservedRawGeometry?.geometry_kind === "string" &&
        normalizePrimitiveKind(draft.preservedRawGeometry.geometry_kind) === "ImportedMesh"
          ? draft.preservedRawGeometry.geometry_kind
          : "ImportedMesh";
      const trimmedPath = draft.meshAssetPath.trim();
      const isCanonicalImportedGeometry = preservedKind === "ImportedGeometry";
      primitiveDescriptor = {
        geometry_kind: preservedKind,
        geometry_params: isCanonicalImportedGeometry
          ? {
              ...baseParams,
              ...(trimmedPath ? { source: trimmedPath } : {}),
              ...(!Array.isArray(baseParams.scale)
                ? { scale: draft.meshUnitScale }
                : {}),
            }
          : {
              ...baseParams,
              asset_path: trimmedPath,
              unit_scale: draft.meshUnitScale,
            },
      };
      break;
    }
  }

  if (draft.csgOperation !== "none" && draft.csgToolObjectId.trim()) {
    return {
      ...primitiveDescriptor,
      csg_operation: {
        kind: draft.csgOperation,
        tool_object_id: draft.csgToolObjectId.trim(),
        keep_tool: draft.csgKeepTool,
      },
    };
  }
  if (draft.preservedComplexCsg && draft.csgOperation === "none") {
    return {
      ...draft.preservedRawGeometry,
      ...primitiveDescriptor,
      csg_tree: draft.preservedComplexCsg,
    };
  }
  const baseResult: JsonObject = {
    ...(draft.preservedRawGeometry ?? {}),
    ...primitiveDescriptor,
  };
  if (draft.array3dConfig && draft.array3dConfig.realization === "modifier_in_object") {
    return applyArray3DConfigToGeometry(baseResult, draft.array3dConfig) as JsonObject;
  }
  return baseResult;
}

/**
 * Merge a partial Transform3D patch onto an existing committed transform without
 * zeroing omitted components (`translation`, `rotation_quat`, `scale`, `pivot`,
 * `euler_xyz_deg`, or backend extension keys).
 */
export function mergeTransformPatch(
  existingTransform: Record<string, unknown> | null | undefined,
  patch: Record<string, unknown>,
): JsonObject {
  const base =
    existingTransform && typeof existingTransform === "object" && !Array.isArray(existingTransform)
      ? existingTransform
      : {};
  const merged: Record<string, unknown> = { ...base };
  for (const [key, value] of Object.entries(patch)) {
    if (value !== undefined) {
      merged[key] = value;
    }
  }
  return merged as JsonObject;
}

export function serializeTransformPayload(
  draft: ObjectGeometrySpecDraft,
  existingTransform?: Record<string, unknown> | null,
  baselineDraft?: Pick<
    ObjectGeometrySpecDraft,
    "translation" | "eulerDeg" | "scale" | "pivotMode" | "pivotCustom"
  > | null,
): JsonObject {
  const quat = eulerDegToQuat(draft.eulerDeg);
  const [tx, ty, tz] = draft.translation;
  const pivot: [number, number, number] =
    draft.pivotMode === "custom"
      ? [
          normalizeZero(draft.pivotCustom[0]),
          normalizeZero(draft.pivotCustom[1]),
          normalizeZero(draft.pivotCustom[2]),
        ]
      : draft.pivotMode === "origin"
        ? [normalizeZero(-tx), normalizeZero(-ty), normalizeZero(-tz)]
        : [0, 0, 0];

  const serialized: JsonObject = {
    translation: [normalizeZero(tx), normalizeZero(ty), normalizeZero(tz)],
    rotation_quat: quat,
    scale: [draft.scale[0], draft.scale[1], draft.scale[2]],
    pivot,
    ...(draft.pivotMode !== "centroid" ? { pivot_mode: draft.pivotMode } : {}),
  };

  if (!existingTransform) {
    return serialized;
  }

  const patch: Record<string, unknown> = {};
  if (!baselineDraft || !vec3ApproxEqual(draft.translation, baselineDraft.translation)) {
    patch.translation = serialized.translation;
  }
  if (!baselineDraft || !vec3ApproxEqual(draft.eulerDeg, baselineDraft.eulerDeg, 1e-9)) {
    patch.rotation_quat = serialized.rotation_quat;
  }
  if (!baselineDraft || !vec3ApproxEqual(draft.scale, baselineDraft.scale)) {
    patch.scale = serialized.scale;
  }
  const pivotChanged =
    !baselineDraft ||
    draft.pivotMode !== baselineDraft.pivotMode ||
    (draft.pivotMode === "custom" &&
      !vec3ApproxEqual(draft.pivotCustom, baselineDraft.pivotCustom)) ||
    (draft.pivotMode === "origin" &&
      !vec3ApproxEqual(draft.translation, baselineDraft.translation));
  if (pivotChanged) {
    patch.pivot = serialized.pivot;
    if (draft.pivotMode !== "centroid") {
      patch.pivot_mode = draft.pivotMode;
    }
  }

  return mergeTransformPatch(existingTransform, patch);
}

export function buildBaselineFromScene(
  selection: InspectorPanelProps["selection"],
  scene: SceneResource | null | undefined,
  forceBuilderMode: boolean,
  fallbackOriginObjectId?: string | null,
): ObjectGeometrySpecDraft {
  const defaultPolygon: readonly PolygonVertexRow[] = [
    createPolygonVertexRow(-50e-9, -30e-9, "vtx-0"),
    createPolygonVertexRow(50e-9, -30e-9, "vtx-1"),
    createPolygonVertexRow(50e-9, 30e-9, "vtx-2"),
    createPolygonVertexRow(-50e-9, 30e-9, "vtx-3"),
  ];

  const defaultBase: Omit<
    ObjectGeometrySpecDraft,
    "mode" | "objectId" | "draftName" | "materialRef" | "primitiveKind" | "meshStatusPill"
  > = {
    regionName: "",
    compositeSummary: null,
    symmetryAxis: "z",
    sizeX: 100e-9,
    sizeY: 100e-9,
    sizeZ: 10e-9,
    radius: 50e-9,
    height: 10e-9,
    innerRadius: 20e-9,
    outerRadius: 50e-9,
    bottomRadius: 50e-9,
    topRadius: 25e-9,
    majorRadius: 80e-9,
    minorRadius: 20e-9,
    archProfile: "parabolic_arch",
    length: 500e-9,
    width: 100e-9,
    archHeight: 30e-9,
    z0: 0,
    archRadius: 150e-9,
    archAngleRad: Math.PI / 3,
    woodpile: { ...DEFAULT_WOODPILE },
    wrinklePeriodY: 200e-9,
    wrinkleThickness: 10e-9,
    wrinkleProfileExpr: "45e-9 * exp(-(x / 120e-9)**2)",
    wrinkleMembraneStrain: 0.0,
    wrinkleC13OverC33: 0.25,
    polygonVertices: defaultPolygon,
    meshAssetPath: "",
    meshUnitScale: 1e-9,
    translation: [0, 0, 0],
    eulerDeg: [0, 0, 0],
    pivotMode: "centroid",
    pivotCustom: [0, 0, 0],
    uniformScale: true,
    scale: [1, 1, 1],
    csgOperation: "none",
    csgToolObjectId: "",
    csgKeepTool: false,
    array3dConfig: null,
    inlineNodePatches: {},
    preservedComplexCsg: null,
    preservedRawGeometry: null,
    hasRealizedOrDirtyMesh: false,
  };

  if (forceBuilderMode || selection.kind === "builder.primitive") {
    const slug = selection.nodeId?.split(":").at(-1) ?? "box";
    const primitiveKind = normalizePrimitiveKind(slug);
    const baseName = resolveDefaultDraftBaseName(selection, primitiveKind);
    const draftName = resolveDraftObjectName(
      selection.label?.trim() || baseName,
      baseName,
      scene,
    );
    return {
      ...defaultBase,
      mode: "draft-new",
      objectId: "draft",
      draftName,
      materialRef: scene?.materials?.[0]?.id ?? null,
      primitiveKind,
      meshStatusPill: { tone: "info", label: "New draft" },
    };
  }

  const objectId =
    selection.ref?.type === "scene-object"
      ? selection.ref.objectId
      : selection.objectId ?? "";
  const sceneObj = scene?.objects?.find((o) => o.id === objectId);
  if (!sceneObj) {
    return {
      ...defaultBase,
      mode: "missing",
      objectId: objectId || "none",
      draftName: selection.label ?? "Geometry",
      materialRef: null,
      primitiveKind: "Box",
      meshStatusPill: { tone: "warn", label: "Not found" },
    };
  }

  const geom = (sceneObj.geometry ?? null) as JsonObject | null;
  const rawParams = geom?.geometry_params;
  const params: Record<string, unknown> =
    rawParams && typeof rawParams === "object" && !Array.isArray(rawParams)
      ? (rawParams as Record<string, unknown>)
      : {};
  const primitiveKind = normalizePrimitiveKind(
    typeof geom?.geometry_kind === "string"
      ? geom.geometry_kind
      : typeof geom?.kind === "string"
        ? geom.kind
        : "Box",
  );
  const rawSize = Array.isArray(params.size) ? params.size : null;
  const rawRadii = Array.isArray(params.radii) ? params.radii : null;
  const rawTransform = sceneObj.transform as unknown;
  const tx: Record<string, unknown> =
    rawTransform && typeof rawTransform === "object" && !Array.isArray(rawTransform)
      ? (rawTransform as Record<string, unknown>)
      : {};
  const trArr = Array.isArray(tx.translation) ? tx.translation : [0, 0, 0];
  const scArr = Array.isArray(tx.scale) ? tx.scale : [1, 1, 1];
  const pvArr = Array.isArray(tx.pivot) ? tx.pivot : [0, 0, 0];
  const translation: readonly [number, number, number] = [
    Number(trArr[0]) || 0,
    Number(trArr[1]) || 0,
    Number(trArr[2]) || 0,
  ];
  const pivotVec: readonly [number, number, number] = [
    Number(pvArr[0]) || 0,
    Number(pvArr[1]) || 0,
    Number(pvArr[2]) || 0,
  ];
  const eulerDeg = quatToEulerDeg(
    Array.isArray(tx.rotation_quat) ? (tx.rotation_quat as number[]) : [0, 0, 0, 1],
  );

  let pivotMode: "centroid" | "origin" | "custom";
  if (tx.pivot_mode === "origin" || tx.pivot_mode === "centroid" || tx.pivot_mode === "custom") {
    pivotMode = tx.pivot_mode;
  } else {
    const isZeroPivot = pivotVec.every((v) => Math.abs(v) <= 1e-15);
    const hasNonZeroTranslation = translation.some((v) => Math.abs(v) > 1e-15);
    const matchesNegatedTranslation =
      hasNonZeroTranslation &&
      pivotVec.every(
        (v, idx) =>
          Math.abs(v + translation[idx]!) <= Math.max(1e-15, Math.abs(translation[idx]!) * 1e-9),
      );
    if (matchesNegatedTranslation) {
      pivotMode = "origin";
    } else if (!isZeroPivot) {
      pivotMode = "custom";
    } else if (fallbackOriginObjectId === objectId) {
      pivotMode = "origin";
    } else {
      pivotMode = "centroid";
    }
  }

  const rawVerts = Array.isArray(params.vertices_xy)
    ? params.vertices_xy
    : Array.isArray(params.vertices)
      ? params.vertices
      : null;
  const parsedVerts: readonly PolygonVertexRow[] =
    rawVerts && rawVerts.length >= 3
      ? rawVerts.map((pair, idx) => {
          const arr = Array.isArray(pair) ? pair : [0, 0];
          return {
            _rowId: `vtx-${objectId}-${idx}`,
            x_m: Number(arr[0]) || 0,
            y_m: Number(arr[1]) || 0,
          };
        })
      : defaultPolygon;

  const parsedRootArray = parseArray3DGeometry(geom);
  const csgOpRec = (geom?.csg_operation ?? null) as Record<string, unknown> | null;
  const csgTreeRec = (geom?.csg_tree ?? null) as JsonObject | null;
  const tags = Array.isArray(sceneObj.tags) ? sceneObj.tags : [];
  const hasRealizedOrDirtyMesh =
    tags.includes("mesh:ready") || tags.includes("mesh:dirty") || tags.includes("mesh:building");
  const meshStatusPill = resolveMeshStatusFromObject(sceneObj);

  return {
    mode: "committed",
    objectId,
    draftName: sceneObj.name?.trim() || objectId,
    materialRef:
      typeof sceneObj.material_ref === "string" && sceneObj.material_ref.trim().length > 0
        ? sceneObj.material_ref
        : null,
    regionName: typeof sceneObj.region_name === "string" ? sceneObj.region_name : "",
    primitiveKind,
    compositeSummary: buildCompositeGeometrySummary(geom),
    symmetryAxis: parseSymmetryAxis(params.axis),
    sizeX:
      typeof rawSize?.[0] === "number"
        ? rawSize[0]
        : typeof rawRadii?.[0] === "number"
          ? rawRadii[0] * 2
          : 100e-9,
    sizeY:
      typeof rawSize?.[1] === "number"
        ? rawSize[1]
        : typeof rawRadii?.[1] === "number"
          ? rawRadii[1] * 2
          : 100e-9,
    sizeZ:
      typeof rawSize?.[2] === "number"
        ? rawSize[2]
        : typeof rawRadii?.[2] === "number"
          ? rawRadii[2] * 2
          : 10e-9,
    radius: typeof params.radius === "number" ? params.radius : 50e-9,
    height:
      typeof params.height === "number"
        ? params.height
        : typeof params.thickness === "number"
          ? params.thickness
          : 10e-9,
    innerRadius: typeof params.inner_radius === "number" ? params.inner_radius : 20e-9,
    outerRadius: typeof params.outer_radius === "number" ? params.outer_radius : 50e-9,
    bottomRadius:
      typeof params.radius_bottom === "number"
        ? params.radius_bottom
        : typeof params.bottom_radius === "number"
          ? params.bottom_radius
          : 50e-9,
    topRadius:
      typeof params.radius_top === "number"
        ? params.radius_top
        : typeof params.top_radius === "number"
          ? params.top_radius
          : 25e-9,
    majorRadius: typeof params.major_radius === "number" ? params.major_radius : 80e-9,
    minorRadius: typeof params.minor_radius === "number" ? params.minor_radius : 20e-9,
    archProfile:
      params.profile_kind === "circular_arc" || typeof params.arc_radius === "number"
        ? "circular_arc"
        : "parabolic_arch",
    length: typeof params.length === "number" ? params.length : 500e-9,
    width: typeof params.width === "number" ? params.width : 100e-9,
    archHeight: typeof params.arch_height === "number" ? params.arch_height : 30e-9,
    z0: typeof params.z0 === "number" ? params.z0 : 0,
    archRadius: typeof params.arc_radius === "number" ? params.arc_radius : 150e-9,
    archAngleRad: typeof params.arc_angle_rad === "number" ? params.arc_angle_rad : Math.PI / 3,
    woodpile: primitiveKind === "Woodpile" ? readWoodpileParams(params) : { ...DEFAULT_WOODPILE },
    wrinklePeriodY: typeof params.period_y === "number" ? params.period_y : 200e-9,
    wrinkleThickness: typeof params.thickness === "number" ? params.thickness : 10e-9,
    wrinkleProfileExpr:
      typeof params.profile_expr === "string" && params.profile_expr.trim().length > 0
        ? params.profile_expr
        : typeof params.profile === "string" && params.profile.trim().length > 0
          ? params.profile
          : "45e-9 * exp(-(x / 120e-9)**2)",
    wrinkleMembraneStrain:
      typeof params.membrane_strain === "number" && Number.isFinite(params.membrane_strain)
        ? params.membrane_strain
        : 0.0,
    wrinkleC13OverC33:
      typeof params.c13_over_c33 === "number" && Number.isFinite(params.c13_over_c33)
        ? params.c13_over_c33
        : 0.25,
    polygonVertices: parsedVerts,
    meshAssetPath:
      typeof params.source === "string"
        ? params.source
        : typeof params.asset_path === "string"
          ? params.asset_path
          : typeof params.file_path === "string"
            ? params.file_path
            : typeof params.path === "string"
              ? params.path
              : typeof params.surface_asset_id === "string"
                ? params.surface_asset_id
                : typeof params.asset_ref === "string"
                  ? params.asset_ref
                  : "",
    meshUnitScale: parseImportedMeshUnitScale(
      typeof params.scale === "number"
        ? params.scale
        : Array.isArray(params.scale) && typeof params.scale[0] === "number"
          ? params.scale[0]
          : (params.unit_scale ?? params.unit),
    ),
    translation,
    eulerDeg,
    pivotMode,
    pivotCustom: pivotMode === "custom" ? pivotVec : [0, 0, 0],
    uniformScale:
      Math.abs((Number(scArr[0]) || 1) - (Number(scArr[1]) || 1)) < 1e-9 &&
      Math.abs((Number(scArr[1]) || 1) - (Number(scArr[2]) || 1)) < 1e-9,
    scale: [Number(scArr[0]) || 1, Number(scArr[1]) || 1, Number(scArr[2]) || 1],
    csgOperation:
      csgOpRec?.kind === "union" ||
      csgOpRec?.kind === "difference" ||
      csgOpRec?.kind === "intersection"
        ? csgOpRec.kind
        : "none",
    csgToolObjectId: typeof csgOpRec?.tool_object_id === "string" ? csgOpRec.tool_object_id : "",
    csgKeepTool: Boolean(csgOpRec?.keep_tool),
    array3dConfig: parsedRootArray
      ? {
          axes: parsedRootArray.axes,
          mergeOverlapping: parsedRootArray.mergeOverlapping,
          realization: "modifier_in_object",
        }
      : null,
    inlineNodePatches: {},
    preservedComplexCsg: csgTreeRec,
    preservedRawGeometry: geom,
    hasRealizedOrDirtyMesh,
    meshStatusPill,
  };
}
