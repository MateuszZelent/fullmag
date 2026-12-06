import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

import { BackSide, DoubleSide, FrontSide } from "three";

import {
  DEFAULT_OBJECT_VISUALIZATION,
  ObjectVisualizationController,
  type VisualizationTargetSettings,
} from "@/kernel/visualization/ObjectVisualizationController";

import { buildSharedFemInterfaceFaceKeys, createMeshPartSurfaceGeometry, hasMeshPartRenderableLayer, resolveMeshPartSurfacePickIdentity, resolveMeshPartBoundaryFaceIndexForPick, resolveMeshPartVisibleScalarColorState, resolveRetainedMeshPartScalarColors, resolveMeshPartScalarColors, resolveMeshPartVectorLayerInput, resolveMeshPartWireframeEdgeIndices, resolveMeshPartPointNodeSelection, recordMeshPartSurfaceAdoption, resolveMeshPartSurfacePassPolicies, createMeshPartScalarShaderMaterials, suppressSharedFemInterfaceTriangles, MESH_PART_SURFACE_USER_DATA } from "./MeshPartLayer.model";
import { resolveMeshPartSurfaceMaterialPlan } from "./viewport3DSurfaceMaterialPlans";
import {
  buildMeshPartScalarColorRetentionKey,
  resolveMeshPartCommittedScalarColorState,
} from "./meshPartScalarTransition";
import {
  buildMeshPartSurfaceGeometryUploadKey,
  resolveMeshPartSurfaceGeometryProjection,
} from "./meshPartGeometryPlan";
import { createViewport3DRenderAdoptionRegistry } from "../model/viewport3DRenderAdoptionRegistry";
import { resolveViewport3DScalarColorBufferKey } from "../viewport3dFieldMapping";
import { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import { RENDER_POLICIES } from "./viewport3DRenderPolicy";
import { updateScalarSurfaceShaderMaterial } from "../viewport3dScalarSurfaceShader";
import {
  resolveViewport3DPartVisualizationSettings,
  resolveViewport3DPrimitiveVisualizationSettings,
} from "../hooks/useViewport3DSceneModel";
import { resolveViewport3DRealizedTopologyObjectIds } from "./Viewport3DScene";
import { shouldRenderPrimitiveObject } from "./PrimitiveObjectLayerModel";
import { resolveViewport3DTargetRenderPlan } from "./viewport3DTargetRenderPlan";

describe("MeshPartLayer", () => {
  it("keeps a nonmagnetic antenna preview after mesh upload until a visible replacement pass exists", () => {
    const controller = new ObjectVisualizationController();
    const target = { kind: "object" as const, id: "object:antenna" };
    const object = { id: "antenna", role: "antenna", physics_stack: [], magnetization_ref: null };
    const primitive = { objectId: "antenna", role: "antenna", meshState: "mesh-ready" } as never;
    const surface = {
      part: { id: "signal", object_id: "antenna_geom" },
      surfaceIndices: new Uint32Array([0, 1, 2]),
    };
    const profile = { featureEdges: { opacity: 1 }, glyphs: { opacityScale: 1 } };
    const resolve = () => {
      const snapshot = controller.getSnapshot();
      const settings = resolveViewport3DPartVisualizationSettings({
        objectVisualizationSnapshot: snapshot, part: surface.part as never,
        sceneObjectIds: new Set([object.id]), sceneObjectsById: new Map([[object.id, object]]),
        quantityCatalog: null,
      });
      const ready = hasMeshPartRenderableLayer({
        renderPlan: resolveViewport3DTargetRenderPlan(settings, profile),
        surfaceReady: true, wireframeReady: true, pointsReady: true, vectorsReady: false,
      });
      const realized = resolveViewport3DRealizedTopologyObjectIds({
        enabled: true, committedParts: new Set(ready ? [surface] : []) as never,
        primitiveModel: { objects: [primitive] } as never,
        topologyModel: { positions: new Float32Array(9), magneticParts: [surface] } as never,
        topologyFreshness: "current",
      });
      const primitiveSettings = resolveViewport3DPrimitiveVisualizationSettings({
        snapshot, target, objectContext: { object, quantityCatalog: null },
      });
      return { settings, ready, primitiveVisible: shouldRenderPrimitiveObject(primitive,
        primitiveSettings, realized.has(object.id), object.role === "antenna"),
        previewWithoutAdmission: shouldRenderPrimitiveObject(primitive, primitiveSettings, realized.has(object.id)) };
    };
    expect(resolve()).toMatchObject({
      settings: { activeQuantityId: "", shaderVisible: false },
      ready: false, primitiveVisible: true, previewWithoutAdmission: false,
    });
    controller.patchTarget(target, { surfaceColorSource: "solid" });
    expect(resolve()).toMatchObject({ ready: true, primitiveVisible: false });
    controller.patchTarget(target, { visible: false });
    expect(resolve()).toMatchObject({ ready: false, primitiveVisible: false });
  });

  it("does not replace geometry with an unuploaded or explicitly disabled pass", () => {
    const profile = { featureEdges: { opacity: 1 }, glyphs: { opacityScale: 1 } };
    const plan = resolveViewport3DTargetRenderPlan({ ...DEFAULT_OBJECT_VISUALIZATION,
      shaderVisible: false, wireframeVisible: true }, profile);
    const input = { renderPlan: plan, surfaceReady: true,
      wireframeReady: false, pointsReady: false, vectorsReady: false };
    expect(hasMeshPartRenderableLayer(input)).toBe(false);
    expect(hasMeshPartRenderableLayer({ ...input, wireframeReady: true })).toBe(true);
    expect(hasMeshPartRenderableLayer({ ...input, wireframeReady: true,
      renderPlan: resolveViewport3DTargetRenderPlan({ ...DEFAULT_OBJECT_VISUALIZATION,
        shaderVisible: false }, profile) })).toBe(false);
  });

  it("maps both render triangles of a quad back to the same global facet", () => {
    const part = {
      boundary_face_count: 2,
      boundary_face_start: 7,
    };
    const mapping = new Uint32Array([7, 8, 8]);

    expect(resolveMeshPartBoundaryFaceIndexForPick({
      expandedSurfaceFaces: false,
      faceIndex: 1,
      part,
      surfaceTriangleFacetIndices: mapping,
    })).toBe(8);
    expect(resolveMeshPartBoundaryFaceIndexForPick({
      expandedSurfaceFaces: false,
      faceIndex: 2,
      part,
      surfaceTriangleFacetIndices: mapping,
    })).toBe(8);
  });

  it("resolves canonical cell identity only for actual surface hits", () => {
    const surfacePick = resolveMeshPartSurfacePickIdentity({
      expandedSurfaceFaces: false,
      faceIndex: 1,
      part: {
        boundary_face_count: 1,
        boundary_face_indices: [13],
        boundary_face_start: 13,
      },
      surfaceHit: true,
      surfaceTriangleCellTypes: new Uint32Array([2, 3]),
      surfaceTriangleFacetIndices: new Uint32Array([13, 13]),
      surfaceTriangleGlobalCellOrdinals: new BigUint64Array([
        BigInt(7),
        BigInt("9007199254740993"),
      ]),
    });
    expect(surfacePick).toEqual({
      boundaryFaceIndex: 13,
      elementFamily: "pyramid5",
      globalCellOrdinal: "9007199254740993",
    });

    expect(resolveMeshPartSurfacePickIdentity({
      expandedSurfaceFaces: false,
      faceIndex: 1,
      part: {
        boundary_face_count: 1,
        boundary_face_indices: [13],
        boundary_face_start: 13,
      },
      surfaceHit: false,
      surfaceTriangleCellTypes: new Uint32Array([2, 3]),
      surfaceTriangleFacetIndices: new Uint32Array([13, 13]),
      surfaceTriangleGlobalCellOrdinals: new BigUint64Array([BigInt(7), BigInt(8)]),
    })).toEqual({
      boundaryFaceIndex: null,
      elementFamily: null,
      globalCellOrdinal: null,
    });
  });

  it("fails closed for unresolved or misaligned surface cell mappings", () => {
    expect(resolveMeshPartSurfacePickIdentity({
      expandedSurfaceFaces: false,
      faceIndex: 0,
      part: {
        boundary_face_count: 1,
        boundary_face_start: 3,
      },
      surfaceHit: true,
      surfaceTriangleCellTypes: new Uint32Array([0]),
      surfaceTriangleFacetIndices: new Uint32Array([3]),
      surfaceTriangleGlobalCellOrdinals: new BigUint64Array([BigInt(0)]),
    })).toEqual({
      boundaryFaceIndex: null,
      elementFamily: null,
      globalCellOrdinal: null,
    });

    expect(resolveMeshPartSurfacePickIdentity({
      expandedSurfaceFaces: false,
      faceIndex: 0,
      part: {
        boundary_face_count: 2,
        boundary_face_start: 3,
      },
      surfaceHit: true,
      surfaceTriangleCellTypes: new Uint32Array([2, 2]),
      surfaceTriangleFacetIndices: new Uint32Array([3, 4]),
      surfaceTriangleGlobalCellOrdinals: new BigUint64Array([BigInt(9)]),
    })).toEqual({
      boundaryFaceIndex: null,
      elementFamily: null,
      globalCellOrdinal: null,
    });
  });

  it.each([
    ["facet only", new Uint32Array([3]), undefined, undefined],
    ["type only", undefined, new Uint32Array([2]), undefined],
    ["ordinal only", undefined, undefined, new BigUint64Array([BigInt(9)])],
    ["facet and type", new Uint32Array([3]), new Uint32Array([2]), undefined],
  ])("fails closed for a partial %s identity map", (
    _variant,
    surfaceTriangleFacetIndices,
    surfaceTriangleCellTypes,
    surfaceTriangleGlobalCellOrdinals,
  ) => {
    expect(resolveMeshPartSurfacePickIdentity({
      expandedSurfaceFaces: false,
      faceIndex: 0,
      part: {
        boundary_face_count: 1,
        boundary_face_start: 3,
      },
      surfaceHit: true,
      surfaceTriangleCellTypes,
      surfaceTriangleFacetIndices,
      surfaceTriangleGlobalCellOrdinals,
    })).toEqual({
      boundaryFaceIndex: null,
      elementFamily: null,
      globalCellOrdinal: null,
    });
  });

  it("keeps the boundary-only legacy pick when all identity maps are absent", () => {
    expect(resolveMeshPartSurfacePickIdentity({
      expandedSurfaceFaces: false,
      faceIndex: 0,
      part: {
        boundary_face_count: 1,
        boundary_face_start: 3,
      },
      surfaceHit: true,
    })).toEqual({
      boundaryFaceIndex: 3,
      elementFamily: null,
      globalCellOrdinal: null,
    });
  });
  it("changes scalar upload retention identity when the requested field appearance changes", () => {
    const key = ({
      mode = "orientation",
      palette = "viridis",
      quantityId = "m",
    }: {
      mode?: string;
      palette?: string;
      quantityId?: string;
    } = {}) =>
      buildMeshPartScalarColorRetentionKey({
        mode,
        partId: "part:film",
        projection: "indexed",
        quantityId,
        scalarColorPalette: palette,
        topologyRevision: 7,
        vertexCount: 12,
      });

    const initial = key();
    expect(key({ mode: "x" })).not.toBe(initial);
    expect(key({ palette: "magma" })).not.toBe(initial);
    expect(key({ quantityId: "H_eff" })).not.toBe(initial);
  });

  it("does not retain a previous field texture while another quantity or component is loading", () => {
    const previous = {
      colorMode: "x",
      colorPalette: "viridis",
      colors: new Float32Array(12),
      quantityId: "m",
      range: { max: 1, min: -1 },
    };

    expect(
      resolveRetainedMeshPartScalarColors({
        current: null,
        previous,
        scalarColorMode: "y",
        settings: {
          ...DEFAULT_OBJECT_VISUALIZATION,
          activeQuantityId: "H_demag",
          scalarColorPalette: "viridis",
          surfaceProjectionMode: "raw_nodal",
        },
        topologyRevision: 7,
        vertexCount: 4,
      }),
    ).toBeNull();
  });

  it("keeps the committed shader visible while requested vertex colors are pending", () => {
    const committedShader = {
      colors: new Float32Array(0),
      colorMode: "orientation",
      range: { max: 1, min: 0 },
      vectorValues: new Float32Array(6),
    };

    expect(
      resolveMeshPartCommittedScalarColorState({
        requestedPipeline: "vertex",
        visibleShaderColors: committedShader,
        visibleVertexColors: null,
      }),
    ).toEqual({ buffer: committedShader, fresh: true, pipeline: "shader" });
  });

  it("keeps committed vertex colors visible while a requested shader is pending", () => {
    const committedVertex = {
      colors: new Float32Array(6),
      colorMode: "orientation",
      range: { max: 1, min: 0 },
    };

    expect(
      resolveMeshPartCommittedScalarColorState({
        requestedPipeline: "shader",
        visibleShaderColors: null,
        visibleVertexColors: committedVertex,
      }),
    ).toEqual({ buffer: committedVertex, fresh: true, pipeline: "vertex" });
  });

  it("preserves retained scalar colors marked fresh: false without blanking the surface (LR-02)", () => {
    const retainedColors = {
      colors: new Float32Array(9),
      colorMode: "orientation",
      range: { max: 1, min: 0 },
    };

    const committedState = resolveMeshPartCommittedScalarColorState({
      requestedPipeline: "vertex",
      visibleShaderColors: null,
      visibleVertexColors: {
        buffer: retainedColors,
        fresh: false,
      },
    });

    expect(committedState).toEqual({
      buffer: retainedColors,
      fresh: false,
      pipeline: "vertex",
    });

    const visibleState = resolveMeshPartVisibleScalarColorState({
      effectiveScalarColors: null,
      meshQualityColors: null,
      surfaceVertexCount: 3,
      vertexColorsEnabled: true,
      visibleScalarColors: committedState.buffer,
    });

    expect(visibleState).toEqual({
      canUseVertexScalarColors: true,
      hasScalarColors: true,
    });

    const visibleStateFromUploadResult = resolveMeshPartVisibleScalarColorState({
      effectiveScalarColors: null,
      meshQualityColors: null,
      surfaceVertexCount: 3,
      vertexColorsEnabled: true,
      visibleScalarColors: {
        buffer: retainedColors,
        fresh: false,
      },
    });

    expect(visibleStateFromUploadResult).toEqual({
      canUseVertexScalarColors: true,
      hasScalarColors: true,
    });
  });

  it("keeps geometry upload identity stable across quantity, component, and colormap changes", () => {
    const geometryKey = (patch: Partial<VisualizationTargetSettings>) =>
      buildMeshPartSurfaceGeometryUploadKey({
        indicesByteLength: 96,
        partId: "part:film",
        positionsByteLength: 384,
        projection: resolveMeshPartSurfaceGeometryProjection({
          ...DEFAULT_OBJECT_VISUALIZATION,
          surfaceColorSource: "component_x",
          ...patch,
        }),
        topologyRevision: 7,
      });
    const initial = geometryKey({});

    expect(geometryKey({ activeQuantityId: "H_eff" })).toBe(initial);
    expect(geometryKey({ surfaceColorSource: "component_y" })).toBe(initial);
    expect(geometryKey({ scalarColorPalette: "magma" })).toBe(initial);
  });

  it("uses the effective full node selection for the points pass", () => {
    const fullNodeSelection = { nodeIndices: [4, 5, 6] };
    expect(
      resolveMeshPartPointNodeSelection("full", {
        fullNodeSelection,
        part: { node_indices: [0, 1, 2, 3, 4, 5, 6] },
        surfaceNodeSelection: { nodeIndices: [4, 5] },
      } as never),
    ).toBe(fullNodeSelection);
  });

  it("keeps Surface points empty while canonical surface membership is unavailable", () => {
    expect(
      resolveMeshPartPointNodeSelection("surface", {
        fullNodeSelection: { nodeIndices: [4, 5, 6] },
        part: { node_indices: [0, 1, 2, 3, 4, 5, 6] },
        surfaceNodeSelection: null,
      } as never),
    ).toEqual({ nodeIndices: [] });
  });
  it("records the actually visible retained scalar buffer, not merely the requested candidate", () => {
    const registry = createViewport3DRenderAdoptionRegistry();
    registry.setCarrierTargets(new Map([["part:a", ["object:a"]]]));
    registry.retainDemand("object:a");

    recordMeshPartSurfaceAdoption({
      carrierId: "part:a",
      fieldBufferId: "field-requested-new",
      registry,
      sessionIdentity: { sessionEpoch: "test-session@1000", sessionId: "test-session", requestScopeEpoch: "test-api:1" },
      scalarBuffer: {
        buildKey: "scalar-retained",
        colors: new Float32Array(9),
        range: { max: 1, min: 0 },
        sourceFieldBufferId: "field-retained-old",
        sourceResourceKey: "resource-retained-old",
      },
    });

    expect(registry.snapshot("object:a")[0]).toMatchObject({
      fieldBufferId: "field-retained-old",
      resourceKey: "resource-retained-old",
      scalarBufferKey: "scalar-retained",
    });
  });
  it("records a canonical scalar key when synchronous colors have no build key", () => {
    const registry = createViewport3DRenderAdoptionRegistry();
    registry.setCarrierTargets(new Map([["part:a", ["object:a"]]]));
    registry.retainDemand("object:a");
    const scalarBuffer = {
      colors: new Float32Array(6),
      colorMode: "x",
      quantityId: "H_demag",
      range: { max: 1, min: 0 },
    };

    recordMeshPartSurfaceAdoption({
      carrierId: "part:a",
      fieldBufferId: "field-a",
      registry,
      sessionIdentity: { sessionEpoch: "test-session@1000", sessionId: "test-session", requestScopeEpoch: "test-api:1" },
      scalarBuffer,
    });

    expect(registry.snapshot("object:a")[0]?.scalarBufferKey).toBe(
      resolveViewport3DScalarColorBufferKey(scalarBuffer),
    );
  });
  it("clears only its exact surface receipt when the adopted buffer is hidden or unmounted", () => {
    const source = readFileSync(
      fileURLToPath(new URL("./MeshPartLayer.tsx", import.meta.url)),
      "utf8",
    );

    expect(source).toContain("adoptionRegistry.clearAdoption(adoptionOwnerId, adoption)");
    expect(source).toContain("unregister();");
  });
  it("uses the scalar shader material when large scalar buffers skip CPU RGB colors", () => {
    const source = readFileSync(
      fileURLToPath(new URL("./MeshPartLayer.tsx", import.meta.url)),
      "utf8",
    );

    expect(source).toContain("canApplyScalarShaderColorBuffer");
    expect(source).toContain("useViewport3DScalarShaderColorUpload");
    expect(source).toContain("field-scalar-shader");
    expect(source).toContain("<primitive attach=\"material\" object={scalarShaderMaterial} />");
    expect(source).not.toContain("applyScalarShaderColorBuffer");
    expect(source).not.toContain("scalarShaderBufferRef.current =");
  });

  it("lets diagnostics bypass field-color buffer application without hiding surfaces", () => {
    const source = readFileSync(
      fileURLToPath(new URL("./MeshPartLayer.tsx", import.meta.url)),
      "utf8",
    );

    expect(source).toContain("viewport3DFieldColorLayersEnabledFromBrowserConfig");
    expect(source).toContain("fieldColorLayersEnabled");
    expect(source).toContain("useViewport3DScalarShaderColorUpload");
    expect(source).toContain("field-scalar-shader");
    expect(source).not.toContain("applyScalarShaderColorBuffer");
  });

  it("selects PBR only for uniform presentation surfaces and preserves quantitative color paths", () => {
    const profile = {
      magneticSurface: {
        presentation: { roughness: 0.27, metalness: 0.64, shadows: true },
        toneMapped: true,
      },
      uniformGeometry: {
        lit: true,
        pbr: true,
        roughness: 0.27,
        metalness: 0.64,
        shadows: true,
        toneMapped: true,
      },
    } as const;

    expect(resolveMeshPartSurfaceMaterialPlan({
      hasScalarShaderMaterial: false,
      hasUploadedVertexScalarColors: false,
      materialProfile: profile,
    })).toEqual({
      castShadow: true,
      kind: "standard",
      metalness: 0.64,
      receiveShadow: true,
      roughness: 0.27,
      toneMapped: true,
      vertexColors: false,
    });

    expect(resolveMeshPartSurfaceMaterialPlan({
      hasScalarShaderMaterial: false,
      hasUploadedVertexScalarColors: true,
      materialProfile: profile,
    })).toEqual({
      castShadow: true,
      kind: "standard",
      metalness: 0.64,
      receiveShadow: true,
      roughness: 0.27,
      toneMapped: true,
      vertexColors: true,
    });

    expect(resolveMeshPartSurfaceMaterialPlan({
      hasScalarShaderMaterial: true,
      hasUploadedVertexScalarColors: false,
      materialProfile: profile,
    })).toEqual({
      castShadow: true,
      kind: "scalar-shader",
      receiveShadow: true,
      vertexColors: false,
    });

    const scientificProfile = {
      ...profile,
      magneticSurface: { presentation: null, toneMapped: false },
      uniformGeometry: { ...profile.uniformGeometry, pbr: false },
    };
    expect(resolveMeshPartSurfaceMaterialPlan({
      hasScalarShaderMaterial: false,
      hasUploadedVertexScalarColors: false,
      materialProfile: scientificProfile,
    })).toMatchObject({ kind: "lambert", castShadow: false, receiveShadow: false });

    expect(resolveMeshPartSurfaceMaterialPlan({
      hasScalarShaderMaterial: false,
      hasUploadedVertexScalarColors: true,
      materialProfile: scientificProfile,
    })).toEqual({
      castShadow: false,
      kind: "basic",
      receiveShadow: false,
      toneMapped: false,
      vertexColors: true,
    });

    expect(resolveMeshPartSurfaceMaterialPlan({
      hasScalarShaderMaterial: true,
      hasUploadedVertexScalarColors: false,
      materialProfile: scientificProfile,
    })).toMatchObject({ kind: "scalar-shader", castShadow: false, receiveShadow: false });

    expect(resolveMeshPartSurfaceMaterialPlan({
      hasScalarShaderMaterial: true,
      hasUploadedVertexScalarColors: false,
      materialProfile: {
        ...profile,
        magneticSurface: {
          ...profile.magneticSurface,
          presentation: { ...profile.magneticSurface.presentation, shadows: false },
        },
      },
    })).toMatchObject({ kind: "scalar-shader", castShadow: false, receiveShadow: false });

    expect(resolveMeshPartSurfaceMaterialPlan({
      hasScalarShaderMaterial: false,
      hasUploadedVertexScalarColors: false,
      materialProfile: {
        ...profile,
        uniformGeometry: { ...profile.uniformGeometry, shadows: false },
      },
    })).toMatchObject({
      kind: "standard",
      castShadow: false,
      receiveShadow: false,
    });

    expect(resolveMeshPartSurfaceMaterialPlan({
      hasScalarShaderMaterial: false,
      hasUploadedVertexScalarColors: false,
      materialProfile: {
        ...profile,
        magneticSurface: { presentation: null, toneMapped: false },
        uniformGeometry: {
          ...profile.uniformGeometry,
          lit: false,
          pbr: false,
        },
      },
    })).toMatchObject({
      kind: "basic",
      castShadow: false,
      receiveShadow: false,
      toneMapped: false,
    });

    const source = readFileSync(
      fileURLToPath(new URL("./MeshPartLayer.tsx", import.meta.url)),
      "utf8",
    );

    expect(source).toContain("resolveMeshPartSurfaceMaterialPlan({");
    expect(source).toContain("<meshStandardMaterial");
    expect(source).toContain("<meshBasicMaterial");
    expect(source).toContain("castShadow={surfaceMaterialPlan.castShadow}");
    expect(source).toContain("computeVertexNormals");
  });

  it("does not render depth-bypassing hidden edges for magnetic-object wireframe", () => {
    const source = readFileSync(
      fileURLToPath(new URL("./MeshPartLayer.tsx", import.meta.url)),
      "utf8",
    );

    expect(source).not.toContain(
      "materialPolicyProps(\"hiddenEdges\")",
    );
    expect(source).not.toContain(
      "RENDER_POLICIES.hiddenEdges.renderOrder",
    );
  });

  it("does not require surface geometry before rendering mesh-backed subpasses", () => {
    const source = readFileSync(
      fileURLToPath(new URL("./MeshPartLayer.tsx", import.meta.url)),
      "utf8",
    );

    expect(source).toContain(
      "(!renderSettings.visible && !modalSurfaceActive && !modalVectorsActive)",
    );
    expect(source).toContain(
      "!hasAnyVisibleRenderableSubLayer",
    );
    expect(source).not.toContain(
      "if (!geometry || !renderSettings.visible",
    );
  });

  it("does not build point geometry when mesh-backed points are hidden", () => {
    const source = readFileSync(
      fileURLToPath(new URL("./MeshPartLayer.tsx", import.meta.url)),
      "utf8",
    );

    expect(source).toContain("if (!renderSettings.pointsVisible) return null;");
  });

  it("routes mesh part topology geometry adoption through the GPU upload manager", () => {
    const source = readFileSync(
      fileURLToPath(new URL("./MeshPartLayer.tsx", import.meta.url)),
      "utf8",
    );
    const componentSource = source.slice(
      source.indexOf("export const MeshPartLayer"),
    );

    expect(source).toContain("useViewport3DGeometryUpload");
    expect(source).toContain('lane: "topology-index"');
    expect(componentSource).not.toContain("const geometry = useMemo");
    expect(componentSource).not.toContain("const edgeGeometry = useMemo");
    expect(componentSource).not.toContain("const pointGeometry = useMemo");
  });

  it("builds unindexed face-expanded geometry for surface face projection", () => {
    const geometry = createMeshPartSurfaceGeometry({
      expandSurfaceFaces: true,
      positions: new Float32Array([
        0, 0, 0,
        1, 0, 0,
        0, 1, 0,
      ]),
      surfaceIndices: Uint32Array.from([0, 1, 2]),
    });

    expect(geometry?.index).toBeNull();
    expect(geometry?.getAttribute("position").count).toBe(3);
    expect(Array.from(geometry?.getAttribute("position").array ?? [])).toEqual([
      0, 0, 0,
      1, 0, 0,
      0, 1, 0,
    ]);
  });

  it("expands surface geometry for every projected surface mode", () => {
    expect(
      resolveMeshPartSurfaceGeometryProjection({
        surfaceColorSource: "component_x",
        surfaceProjectionMode: "surface_faces",
      }),
    ).toBe("surface_faces");
    expect(
      resolveMeshPartSurfaceGeometryProjection({
        surfaceColorSource: "component_x",
        surfaceProjectionMode: "thickness_average_z",
      }),
    ).toBe("thickness_average_z");
    expect(
      resolveMeshPartSurfaceGeometryProjection({
        surfaceColorSource: "component_x",
        surfaceProjectionMode: "raw_nodal",
      }),
    ).toBe("indexed");
  });

  it("requires positional facet mapping for face-expanded picks", () => {
    expect(
      resolveMeshPartBoundaryFaceIndexForPick({
        expandedSurfaceFaces: true,
        faceIndex: 2,
        part: {
          boundary_face_count: 2,
          boundary_face_start: 7,
        },
      }),
    ).toBeNull();
    expect(
      resolveMeshPartBoundaryFaceIndexForPick({
        expandedSurfaceFaces: true,
        faceIndex: 1,
        part: {
          boundary_face_count: 2,
          boundary_face_indices: [11, 13],
          boundary_face_start: 7,
        },
        surfaceTriangleFacetIndices: new Uint32Array([11, 13, 13]),
      }),
    ).toBe(13);
  });

  it("keeps previous uploaded geometry visible while replacement topology uploads", () => {
    const uploadSource = readFileSync(
      fileURLToPath(new URL("../hooks/useViewport3DGeometryUpload.ts", import.meta.url)),
      "utf8",
    ).replace(/\r\n/g, "\n");
    const uploadEffect = uploadSource.slice(
      uploadSource.indexOf("useEffect(() => {"),
      uploadSource.indexOf("const abortController = new AbortController();"),
    );

    expect(uploadEffect).toContain("if (!enabled) {");
    expect(uploadEffect).toContain("clearCurrentGeometry();");
    expect(uploadSource).toContain("if (store.getSnapshot().geometry !== uploadedGeometry)");
    expect(uploadSource).not.toContain("if (store.getSnapshot().geometry === uploadedGeometry)");
    expect(uploadSource).toContain("try {\n              store.publish(previousGeometry);\n            } finally {\n              releaseGeometry(uploadedGeometry);");
    expect(uploadEffect).not.toContain("useEffect(() => {\n    store.publish(null);");
  });

  it("keys scalar color upload retention by stable carrier semantics", () => {
    const source = readFileSync(
      fileURLToPath(new URL("./MeshPartLayer.tsx", import.meta.url)),
      "utf8",
    );

    expect(source).toContain("const scalarColorRetentionKey = useMemo");
    expect(source).toContain("buildMeshPartScalarColorRetentionKey({");
    expect(source).toContain("partId: part.id");
    expect(source).toContain("mode: scalarColorMode");
    expect(source).toContain("quantityId: renderSettings.activeQuantityId");
    expect(source).toContain("retentionKey: scalarColorRetentionKey");
  });

  it("routes mesh vector layer input through target-pass selection", () => {
    const source = readFileSync(
      fileURLToPath(new URL("./MeshPartLayer.tsx", import.meta.url)),
      "utf8",
    );
    const modelSource = readFileSync(
      fileURLToPath(new URL("./MeshPartLayer.model.ts", import.meta.url)),
      "utf8",
    );

    expect(modelSource).toContain("resolveViewport3DTargetVectorLayerInput");
    expect(source).toContain("vectorLayerInput.buildReference");
    expect(source).toContain("vectorLayerInput.segments");
    expect(source).not.toContain("fieldModel?.partVectorBuilds.get(part.id)");
    expect(source).not.toContain("fieldModel?.partVectorSegments.get(part.id)");
  });

  it("gives a ready modal layer ownership of glyph-only vector segments", () => {
    const source = readFileSync(
      fileURLToPath(new URL("./MeshPartLayer.tsx", import.meta.url)),
      "utf8",
    );
    const modelSource = readFileSync(
      fileURLToPath(new URL("./MeshPartLayer.model.ts", import.meta.url)),
      "utf8",
    );

    // Modal glyphs are phase-independent GPU glyphs; the layer phase cell is
    // bound into the glyph shader, never baked into segments.
    expect(source).toContain("buildModeCompositionComplexGlyphInput");
    expect(source).toContain("identity: modeRenderPlan.surfacePass.buffer.identity,");
    expect(source).toContain("<ComplexVectorGlyphLayer");
    expect(source).toContain("modeCompositionPhase ??");
    expect(source).not.toContain("modeCompositionPhaseRad");
    expect(modelSource).toContain("modalVectorsActive || renderPlan.vectors.visible");
  });

  it("uses volume edges for full magnetic-object wireframe and surface edges for surface mode", () => {
    const surfaceEdges = new Uint32Array([0, 1, 1, 2]);
    const volumeEdges = new Uint32Array([0, 1, 1, 2, 2, 3, 0, 3]);
    const partModel = {
      edgeIndices: surfaceEdges,
      volumeEdgeIndices: volumeEdges,
    };

    expect(resolveMeshPartWireframeEdgeIndices("full", partModel)).toBe(
      volumeEdges,
    );
    expect(resolveMeshPartWireframeEdgeIndices("surface", partModel)).toBe(
      surfaceEdges,
    );
  });

  it("does not touch edge buffers when magnetic-object wireframe is hidden", () => {
    const partModel = {
      get edgeIndices(): Uint32Array {
        throw new Error("surface edges should not be read");
      },
      get volumeEdgeIndices(): Uint32Array {
        throw new Error("volume edges should not be read");
      },
    };

    expect(
      resolveMeshPartWireframeEdgeIndices("full", partModel, false),
    ).toBeNull();
    expect(
      resolveMeshPartWireframeEdgeIndices("surface", partModel, false),
    ).toBeNull();
  });

  it("does not silently downgrade full magnetic-object wireframe to surface edges when volume edges are unavailable", () => {
    const surfaceEdges = new Uint32Array([0, 1, 1, 2]);
    const partModel = {
      edgeIndices: surfaceEdges,
      volumeEdgeIndices: null,
    };

    expect(resolveMeshPartWireframeEdgeIndices("full", partModel)).toBeNull();
    expect(resolveMeshPartWireframeEdgeIndices("surface", partModel)).toBe(
      surfaceEdges,
    );
  });

  it("does not reuse a global scalar color buffer for a different object quantity", () => {
    const globalMagnetizationY = {
      colors: new Float32Array(0),
      colorMode: "y",
      colorPalette: "viridis",
      quantityId: "m",
      range: { max: 1, min: -1 },
    };
    const partEffectiveFieldY = {
      colors: new Float32Array(0),
      colorMode: "y",
      colorPalette: "viridis",
      quantityId: "H_eff",
      range: { max: 5, min: -5 },
    };
    const fieldModel = {
      scalarColorsByMode: new Map([["y", globalMagnetizationY]]),
      scalarColorsByPartAndMode: new Map<string, Map<string, typeof partEffectiveFieldY>>(),
    };

    expect(
      resolveMeshPartScalarColors({
        fieldModel,
        partId: "part-a",
        scalarColorMode: "y",
        settings: {
          activeQuantityId: "H_eff",
          scalarColorPalette: "viridis",
        },
      }),
    ).toBeNull();

    fieldModel.scalarColorsByPartAndMode.set(
      "part-a",
      new Map([["y", partEffectiveFieldY]]),
    );

    expect(
      resolveMeshPartScalarColors({
        fieldModel,
        partId: "part-a",
        scalarColorMode: "y",
        settings: {
          activeQuantityId: "H_eff",
          scalarColorPalette: "viridis",
        },
      }),
    ).toBe(partEffectiveFieldY);
  });

  it("accepts an analysis mode scalar buffer for an m target", () => {
    const modeColors = {
      colors: new Float32Array(0),
      colorMode: "magnitude",
      colorPalette: "coolwarm",
      quantityId: "analysis:eigen:sample-0000:mode-0000",
      range: { max: 1, min: -1 },
    };

    expect(
      resolveMeshPartScalarColors({
        fieldModel: {
          scalarColorsByMode: new Map([["magnitude", modeColors]]),
          scalarColorsByPartAndMode: new Map(),
        },
        partId: "part-a",
        scalarColorMode: "magnitude",
        settings: {
          activeQuantityId: "m",
          scalarColorPalette: "coolwarm",
        },
      }),
    ).toBe(modeColors);
  });

  it("uses target-pass scalar colors before legacy part/global maps", () => {
    const globalMagnetizationY = {
      colors: new Float32Array(0),
      colorMode: "y",
      colorPalette: "viridis",
      quantityId: "m",
      range: { max: 1, min: -1 },
    };
    const targetEffectiveFieldY = {
      colors: new Float32Array(0),
      colorMode: "y",
      colorPalette: "viridis",
      quantityId: "H_eff",
      range: { max: 5, min: -5 },
    };

    expect(
      resolveMeshPartScalarColors({
        fieldModel: {
          scalarColorsByMode: new Map([["y", globalMagnetizationY]]),
          scalarColorsByPartAndMode: new Map(),
          targetPasses: new Map([
            [
              "part-a",
              {
                fieldBuffer: null,
                fieldBufferState: "target-buffer",
                surface: {
                  passId: "test:surface",
degradation: null,
                  scalarColorMode: "y",
                  scalarColors: targetEffectiveFieldY,
                },
                vectors: {
                  passId: "test:vector-glyph",
buildReference: null,
                  degradation: null,
                  segments: null,
                },
              },
            ],
          ]),
        },
        partId: "part-a",
        scalarColorMode: "y",
        settings: {
          activeQuantityId: "H_eff",
          scalarColorPalette: "viridis",
        },
      }),
    ).toBe(targetEffectiveFieldY);
  });

  it("keeps uploaded vertex colors visible while the next projection buffer uploads", () => {
    const previousProjectionColors = {
      colors: new Float32Array(9),
      colorMode: "x",
      colorPalette: "viridis",
      projectionMode: "surface_faces" as const,
      quantityId: "m",
      range: { max: 1, min: -1 },
    };
    const nextProjectionColors = {
      ...previousProjectionColors,
      colors: new Float32Array(9).fill(0.25),
      targetRevision: "field=next",
    };

    expect(
      resolveMeshPartVisibleScalarColorState({
        effectiveScalarColors: nextProjectionColors,
        meshQualityColors: null,
        surfaceVertexCount: 3,
        vertexColorsEnabled: true,
        visibleScalarColors: previousProjectionColors,
      }),
    ).toEqual({
      canUseVertexScalarColors: true,
      hasScalarColors: true,
    });
  });

  it("does not fall back to global colors when target-pass surface rejects the mode", () => {
    const globalMagnetizationY = {
      colors: new Float32Array(0),
      colorMode: "y",
      colorPalette: "viridis",
      quantityId: "m",
      range: { max: 1, min: -1 },
    };

    expect(
      resolveMeshPartScalarColors({
        fieldModel: {
          scalarColorsByMode: new Map([["y", globalMagnetizationY]]),
          scalarColorsByPartAndMode: new Map(),
          targetPasses: new Map([
            [
              "part-a",
              {
                fieldBuffer: null,
                fieldBufferState: "target-buffer",
                surface: {
                  passId: "test:surface",
degradation: "sampled-buffer-not-surface-capable",
                  scalarColorMode: "y",
                  scalarColors: null,
                },
                vectors: {
                  passId: "test:vector-glyph",
buildReference: null,
                  degradation: null,
                  segments: null,
                },
              },
            ],
          ]),
        },
        partId: "part-a",
        scalarColorMode: "y",
        settings: {
          activeQuantityId: "m",
          scalarColorPalette: "viridis",
        },
      }),
    ).toBeNull();
  });

  it("does not fall back to global colors when target-pass surface has a different mode", () => {
    const globalMagnetizationY = {
      colors: new Float32Array(0),
      colorMode: "y",
      colorPalette: "viridis",
      quantityId: "m",
      range: { max: 1, min: -1 },
    };
    const targetOrientation = {
      colors: new Float32Array(0),
      colorMode: "orientation",
      colorPalette: "viridis",
      quantityId: "m",
      range: { max: 1, min: 0 },
      vectorValues: new Float32Array(6),
    };

    expect(
      resolveMeshPartScalarColors({
        fieldModel: {
          scalarColorsByMode: new Map([["y", globalMagnetizationY]]),
          scalarColorsByPartAndMode: new Map(),
          targetPasses: new Map([
            [
              "part-a",
              {
                fieldBuffer: null,
                fieldBufferState: "target-buffer",
                surface: {
                  passId: "test:surface",
degradation: null,
                  scalarColorMode: "orientation",
                  scalarColors: targetOrientation,
                },
                vectors: {
                  passId: "test:vector-glyph",
buildReference: null,
                  degradation: null,
                  segments: null,
                },
              },
            ],
          ]),
        },
        partId: "part-a",
        scalarColorMode: "y",
        settings: {
          activeQuantityId: "m",
          scalarColorPalette: "viridis",
        },
      }),
    ).toBeNull();
  });

  it("uses target-pass vector segments before legacy part vector maps", () => {
    const legacySegments = new Float32Array([0, 0, 0, 1, 0, 0]);
    const targetSegments = new Float32Array([0, 0, 0, 0, 1, 0]);
    const legacyBuild = {
      buildKey: "legacy",
      fieldRevision: "r1",
      groupKey: "legacy",
      revisionSummary: "legacy",
      targetRevision: "legacy-target",
      topologyRevision: "legacy-topology",
    };
    const targetBuild = {
      buildKey: "target",
      fieldRevision: "r2",
      groupKey: "target",
      revisionSummary: "target",
      targetRevision: "target-target",
      topologyRevision: "target-topology",
    };

    expect(
      resolveMeshPartVectorLayerInput({
        fieldModel: {
          partVectorBuilds: new Map([["part-a", legacyBuild]]),
          partVectorSegments: new Map([["part-a", legacySegments]]),
          targetPasses: new Map([
            [
              "part-a",
              {
                fieldBuffer: null,
                fieldBufferState: "target-buffer",
                surface: {
                  passId: "test:surface",
degradation: null,
                  scalarColorMode: null,
                  scalarColors: null,
                },
                vectors: {
                  passId: "test:vector-glyph",
buildReference: targetBuild,
                  degradation: null,
                  segments: targetSegments,
                },
              },
            ],
          ]),
        },
        partId: "part-a",
      }),
    ).toEqual({
      buildReference: targetBuild,
      segments: targetSegments,
    });
  });

  it("does not fall back to legacy vector maps when target-pass vectors are rejected", () => {
    const legacySegments = new Float32Array([0, 0, 0, 1, 0, 0]);
    const legacyBuild = {
      buildKey: "legacy",
      fieldRevision: "r1",
      groupKey: "legacy",
      revisionSummary: "legacy",
      targetRevision: "legacy-target",
      topologyRevision: "legacy-topology",
    };

    expect(
      resolveMeshPartVectorLayerInput({
        fieldModel: {
          partVectorBuilds: new Map([["part-a", legacyBuild]]),
          partVectorSegments: new Map([["part-a", legacySegments]]),
          targetPasses: new Map([
            [
              "part-a",
              {
                fieldBuffer: null,
                fieldBufferState: "target-buffer",
                surface: {
                  passId: "test:surface",
degradation: null,
                  scalarColorMode: null,
                  scalarColors: null,
                },
                vectors: {
                  passId: "test:vector-glyph",
buildReference: null,
                  degradation: "scalar-buffer-not-vector-capable",
                  segments: null,
                },
              },
            ],
          ]),
        },
        partId: "part-a",
      }),
    ).toEqual({
      buildReference: null,
      segments: null,
    });
  });

  it("does not retain a scalar texture while a different color mode is building", () => {
    const previousOrientation = {
      colors: new Float32Array(0),
      colorMode: "orientation",
      colorPalette: "viridis",
      quantityId: "H_eff",
      range: { max: 1, min: 0 },
      vectorValues: new Float32Array(6),
    };
    const replacementY = {
      colors: new Float32Array(0),
      colorMode: "y",
      colorPalette: "viridis",
      quantityId: "H_eff",
      range: { max: 5, min: -5 },
      scalarValues: new Float32Array(2),
    };

    expect(
      resolveRetainedMeshPartScalarColors({
        current: null,
        previous: previousOrientation,
        scalarColorMode: "y",
        settings: {
          activeQuantityId: "H_eff",
          scalarColorPalette: "viridis",
        },
        vertexCount: 2,
      }),
    ).toBeNull();
    expect(
      resolveRetainedMeshPartScalarColors({
        current: replacementY,
        previous: previousOrientation,
        scalarColorMode: "y",
        settings: {
          activeQuantityId: "H_eff",
          scalarColorPalette: "viridis",
        },
        vertexCount: 2,
      }),
    ).toBe(replacementY);
  });

  it("does not retain a scalar texture while a different quantity is pending", () => {
    const previousMagnetizationY = {
      colors: new Float32Array(0),
      colorMode: "y",
      colorPalette: "viridis",
      quantityId: "m",
      range: { max: 1, min: -1 },
      scalarValues: new Float32Array(2),
    };

    expect(
      resolveRetainedMeshPartScalarColors({
        current: null,
        previous: previousMagnetizationY,
        scalarColorMode: "y",
        settings: {
          activeQuantityId: "H_eff",
          scalarColorPalette: "viridis",
        },
        vertexCount: 2,
      }),
    ).toBeNull();
  });

  it("retains the last same-mode scalar texture while replacement data is building", () => {
    const previousY = {
      colors: new Float32Array(0),
      colorMode: "y",
      colorPalette: "viridis",
      quantityId: "H_eff",
      range: { max: 1, min: -1 },
      scalarValues: new Float32Array(2),
    };

    expect(
      resolveRetainedMeshPartScalarColors({
        current: null,
        previous: previousY,
        scalarColorMode: "y",
        settings: {
          activeQuantityId: "H_eff",
          scalarColorPalette: "viridis",
        },
        vertexCount: 2,
      }),
    ).toBe(previousY);
  });

  it("does not retain scalar textures across topology revision changes", () => {
    const previousY = {
      colors: new Float32Array(0),
      colorMode: "y",
      colorPalette: "viridis",
      quantityId: "H_eff",
      range: { max: 1, min: -1 },
      scalarValues: new Float32Array(2),
      topologyRevision: "mesh-a",
    };

    expect(
      resolveRetainedMeshPartScalarColors({
        current: null,
        previous: previousY,
        scalarColorMode: "y",
        settings: {
          activeQuantityId: "H_eff",
          scalarColorPalette: "viridis",
        },
        topologyRevision: "mesh-b",
        vertexCount: 2,
      }),
    ).toBeNull();
  });

  it("does not retain face-expanded scalar textures after switching projection mode", () => {
    const previousSurfaceFaces = {
      colors: new Float32Array(9),
      colorMode: "x",
      colorPalette: "viridis",
      geometryRole: "face_expanded_surface" as const,
      projectionMode: "surface_faces" as const,
      quantityId: "m",
      range: { max: 1, min: -1 },
      scalarValues: new Float32Array(3),
    };

    expect(
      resolveRetainedMeshPartScalarColors({
        current: null,
        previous: previousSurfaceFaces,
        scalarColorMode: "x",
        settings: {
          activeQuantityId: "m",
          scalarColorPalette: "viridis",
          surfaceProjectionMode: "raw_nodal",
        },
        vertexCount: 3,
      }),
    ).toBeNull();
  });

  it("does not retain scalar textures across pending quantity changes or solid color", () => {
    const previousMagnetizationY = {
      colors: new Float32Array(0),
      colorMode: "y",
      colorPalette: "viridis",
      quantityId: "m",
      range: { max: 1, min: -1 },
      scalarValues: new Float32Array(2),
    };

    expect(
      resolveRetainedMeshPartScalarColors({
        current: null,
        previous: previousMagnetizationY,
        scalarColorMode: "y",
        settings: {
          activeQuantityId: "H_eff",
          scalarColorPalette: "viridis",
        },
        vertexCount: 2,
      }),
    ).toBeNull();
    expect(
      resolveRetainedMeshPartScalarColors({
        current: null,
        previous: previousMagnetizationY,
        scalarColorMode: null,
        settings: {
          activeQuantityId: "m",
          scalarColorPalette: "viridis",
        },
        vertexCount: 2,
      }),
    ).toBeNull();
  });

  describe("S-14: transparent surface pass ordering and lifecycle", () => {
    const dummyBuffer = {
      colors: new Float32Array(6),
      colorMode: "magnitude",
      colorPalette: "viridis",
      quantityId: "m",
      range: { max: 1, min: 0 },
      scalarValues: new Float32Array([0.2, 0.8]),
    };
    const materialProfile = { shadeStrength: 0.45, toneMapped: false };

    it("renders exactly one DoubleSide pass with depthWrite for opaque surfaces", () => {
      const policies = resolveMeshPartSurfacePassPolicies(1.0);
      expect(policies.back).toMatchObject({
        depthTest: true,
        depthWrite: true,
        polygonOffset: true,
        polygonOffsetFactor: 1,
        polygonOffsetUnits: 1,
        side: DoubleSide,
        transparent: false,
      });
      expect(policies.renderOrderBack).toBe(RENDER_POLICIES.solidSurface.renderOrder);
      expect(policies.front).toBeNull();
      expect(policies.renderOrderFront).toBeNull();
    });

    it("renders two passes (BackSide renderOrder 10, FrontSide renderOrder 11) for transparent surfaces", () => {
      const policies = resolveMeshPartSurfacePassPolicies(0.5);
      expect(policies.back).toMatchObject({
        depthTest: true,
        depthWrite: false,
        polygonOffset: true,
        polygonOffsetFactor: 1,
        polygonOffsetUnits: 1,
        side: BackSide,
        transparent: true,
      });
      expect(policies.renderOrderBack).toBe(RENDER_POLICIES.contextSurface.renderOrder);
      expect(policies.renderOrderBack).toBe(10);

      expect(policies.front).toMatchObject({
        depthTest: true,
        depthWrite: false,
        polygonOffset: true,
        polygonOffsetFactor: 1,
        polygonOffsetUnits: 1,
        side: FrontSide,
        transparent: true,
      });
      expect(policies.renderOrderFront).toBe(RENDER_POLICIES.contextSurfaceFront.renderOrder);
      expect(policies.renderOrderFront).toBe(11);
    });

    it("passes shadeStrength to both front and back scalar shader materials (S-01)", () => {
      const tracker = new Viewport3DResourceTracker();
      const policies = resolveMeshPartSurfacePassPolicies(0.5);
      const materials = createMeshPartScalarShaderMaterials({
        buffer: dummyBuffer,
        enabled: true,
        materialProfile: { shadeStrength: 0.33, toneMapped: false },
        surfaceOpacity: 0.5,
        surfacePolicy: policies.back,
        surfacePolicyFront: policies.front,
        tracker,
      });

      expect(materials.back?.uniforms.fmShadeStrength.value).toBe(0.33);
      expect(materials.front?.uniforms.fmShadeStrength.value).toBe(0.33);
    });

    it("creates and tracks two distinct ShaderMaterial instances for transparent scalar surfaces", () => {
      const tracker = new Viewport3DResourceTracker();
      const policies = resolveMeshPartSurfacePassPolicies(0.5);
      const materials = createMeshPartScalarShaderMaterials({
        buffer: dummyBuffer,
        enabled: true,
        materialProfile,
        surfaceOpacity: 0.5,
        surfacePolicy: policies.back,
        surfacePolicyFront: policies.front,
        tracker,
      });

      expect(materials.back).not.toBeNull();
      expect(materials.front).not.toBeNull();
      expect(materials.back).not.toBe(materials.front);
      expect(materials.back?.side).toBe(BackSide);
      expect(materials.front?.side).toBe(FrontSide);
      expect(materials.back?.transparent).toBe(true);
      expect(materials.front?.transparent).toBe(true);
      expect(materials.back?.depthWrite).toBe(false);
      expect(materials.front?.depthWrite).toBe(false);
      expect(tracker.getSnapshot().materials).toBe(2);
    });

    it("creates a single DoubleSide ShaderMaterial instance for opaque scalar surfaces", () => {
      const tracker = new Viewport3DResourceTracker();
      const policies = resolveMeshPartSurfacePassPolicies(1.0);
      const materials = createMeshPartScalarShaderMaterials({
        buffer: dummyBuffer,
        enabled: true,
        materialProfile,
        surfaceOpacity: 1.0,
        surfacePolicy: policies.back,
        surfacePolicyFront: policies.front,
        tracker,
      });

      expect(materials.back).not.toBeNull();
      expect(materials.front).toBeNull();
      expect(materials.back?.side).toBe(DoubleSide);
      expect(materials.back?.transparent).toBe(false);
      expect(materials.back?.depthWrite).toBe(true);
      expect(tracker.getSnapshot().materials).toBe(1);
    });

    it("returns null materials and does not track when enabled is false or buffer is missing", () => {
      const tracker = new Viewport3DResourceTracker();
      const transparentPolicies = resolveMeshPartSurfacePassPolicies(0.5);

      const disabledResult = createMeshPartScalarShaderMaterials({
        buffer: dummyBuffer,
        enabled: false,
        materialProfile,
        surfaceOpacity: 0.5,
        surfacePolicy: transparentPolicies.back,
        surfacePolicyFront: transparentPolicies.front,
        tracker,
      });
      expect(disabledResult.back).toBeNull();
      expect(disabledResult.front).toBeNull();
      expect(tracker.getSnapshot().materials).toBe(0);

      const nullBufferResult = createMeshPartScalarShaderMaterials({
        buffer: null,
        enabled: true,
        materialProfile,
        surfaceOpacity: 0.5,
        surfacePolicy: transparentPolicies.back,
        surfacePolicyFront: transparentPolicies.front,
        tracker,
      });
      expect(nullBufferResult.back).toBeNull();
      expect(nullBufferResult.front).toBeNull();
      expect(tracker.getSnapshot().materials).toBe(0);
    });

    it("correctly evaluates opacity boundary conditions", () => {
      // Zero opacity is still transparent (two passes)
      const zeroPolicies = resolveMeshPartSurfacePassPolicies(0.0);
      expect(zeroPolicies.back.side).toBe(BackSide);
      expect(zeroPolicies.renderOrderBack).toBe(10);
      expect(zeroPolicies.front?.side).toBe(FrontSide);
      expect(zeroPolicies.renderOrderFront).toBe(11);

      // 0.999 is just below 1.0 (two passes)
      const nearOpaquePolicies = resolveMeshPartSurfacePassPolicies(0.999);
      expect(nearOpaquePolicies.back.side).toBe(BackSide);
      expect(nearOpaquePolicies.front?.side).toBe(FrontSide);
      expect(nearOpaquePolicies.renderOrderBack).toBe(10);
      expect(nearOpaquePolicies.renderOrderFront).toBe(11);

      // Exact 1.0 is opaque (single pass)
      const exactOnePolicies = resolveMeshPartSurfacePassPolicies(1.0);
      expect(exactOnePolicies.back.side).toBe(DoubleSide);
      expect(exactOnePolicies.front).toBeNull();
      expect(exactOnePolicies.renderOrderBack).toBe(0);
      expect(exactOnePolicies.renderOrderFront).toBeNull();

      // > 1.0 remains opaque
      const overshootPolicies = resolveMeshPartSurfacePassPolicies(1.5);
      expect(overshootPolicies.back.side).toBe(DoubleSide);
      expect(overshootPolicies.front).toBeNull();
      expect(overshootPolicies.renderOrderBack).toBe(0);
      expect(overshootPolicies.renderOrderFront).toBeNull();
    });

    it("ensures picking recognizes surface hits across front and back passes with MESH_PART_SURFACE_USER_DATA", () => {
      const part = {
        boundary_face_count: 1,
        boundary_face_indices: [42],
        boundary_face_start: 42,
      };

      // When hitting any mesh tagged with MESH_PART_SURFACE_USER_DATA, surfaceHit evaluates to true
      const isSurfaceHit = MESH_PART_SURFACE_USER_DATA.viewportMeshPartSurface === true;
      expect(isSurfaceHit).toBe(true);

      const pickIdentity = resolveMeshPartSurfacePickIdentity({
        expandedSurfaceFaces: false,
        faceIndex: 0,
        part,
        surfaceHit: isSurfaceHit,
        surfaceTriangleCellTypes: new Uint32Array([1]),
        surfaceTriangleFacetIndices: new Uint32Array([42]),
        surfaceTriangleGlobalCellOrdinals: new BigUint64Array([BigInt(100)]),
      });

      expect(pickIdentity.boundaryFaceIndex).toBe(42);
      expect(pickIdentity.globalCellOrdinal).toBe("100");
    });

    it("releases previous materials without leaving orphans across simulated React component lifecycle transitions", () => {
      const tracker = new Viewport3DResourceTracker();

      // Helper simulating React's useEffect cleanup chaining pattern
      let activeCleanup: (() => void) | undefined;
      const simulateMountOrUpdate = (opacity: number, enabled = true) => {
        if (typeof activeCleanup === "function") {
          activeCleanup();
          activeCleanup = undefined;
        }
        const policies = resolveMeshPartSurfacePassPolicies(opacity);
        const materials = createMeshPartScalarShaderMaterials({
          buffer: dummyBuffer,
          enabled,
          materialProfile,
          surfaceOpacity: opacity,
          surfacePolicy: policies.back,
          surfacePolicyFront: policies.front,
          tracker,
        });
        activeCleanup = () => {
          tracker.release("material", materials.back);
          tracker.release("material", materials.front);
        };
        return materials;
      };

      // Step 1: Initial mount transparent (opacity 0.5) -> 2 materials tracked
      const trans1 = simulateMountOrUpdate(0.5);
      expect(trans1.back?.side).toBe(BackSide);
      expect(trans1.front?.side).toBe(FrontSide);
      expect(tracker.getSnapshot().materials).toBe(2);

      // Step 2: Update opacity to 0.7 (still transparent) -> 2 materials tracked (old 2 released)
      const trans2 = simulateMountOrUpdate(0.7);
      expect(trans2.back?.side).toBe(BackSide);
      expect(trans2.front?.side).toBe(FrontSide);
      expect(tracker.getSnapshot().materials).toBe(2);

      // Step 3: Transition to opaque (opacity 1.0) -> exactly 1 material tracked (old 2 released)
      const opaque = simulateMountOrUpdate(1.0);
      expect(opaque.back?.side).toBe(DoubleSide);
      expect(opaque.front).toBeNull();
      expect(tracker.getSnapshot().materials).toBe(1);

      // Step 4: Transition back to transparent (opacity 0.3) -> exactly 2 materials tracked (old 1 released)
      const trans3 = simulateMountOrUpdate(0.3);
      expect(trans3.back?.side).toBe(BackSide);
      expect(trans3.front?.side).toBe(FrontSide);
      expect(tracker.getSnapshot().materials).toBe(2);

      // Step 5: Shader pipeline disabled -> 0 materials tracked
      const disabled = simulateMountOrUpdate(0.3, false);
      expect(disabled.back).toBeNull();
      expect(disabled.front).toBeNull();
      expect(tracker.getSnapshot().materials).toBe(0);

      // Step 6: Final unmount cleanup -> 0 materials
      if (typeof activeCleanup === "function") {
        activeCleanup();
      }
      expect(tracker.getSnapshot().materials).toBe(0);
    });

    it("verifies MeshPartLayer source structure maintains two-pass rendering and needsUpdate sync", () => {
      const source = readFileSync(
        fileURLToPath(new URL("./MeshPartLayer.tsx", import.meta.url)),
        "utf8",
      );

      expect(source).toContain("surfacePassPolicies.renderOrderBack");
      expect(source).toContain("surfacePassPolicies.renderOrderFront");
      expect(source).toContain("materialFrontRef.current.needsUpdate = true");
      expect(source).toContain("scalarShaderMaterialFront");
      expect(source).toContain("updateScalarSurfaceShaderMaterial(");
    });

    it("ensures scalarShaderMaterials useMemo depends on scalarShaderVariantKey and excludes per-frame data", () => {
      const source = readFileSync(
        fileURLToPath(new URL("./MeshPartLayer.tsx", import.meta.url)),
        "utf8",
      );

      expect(source).toContain("scalarShaderVariantKey =");
      const useMemoMatch = source.match(
        /scalarShaderMaterials\s*=\s*useMemo\([\s\S]*?\[([\s\S]*?)\]\s*,?\s*\);/,
      );
      expect(useMemoMatch).toBeTruthy();
      const deps = useMemoMatch![1];
      expect(deps).toContain("scalarShaderVariantKey");
      expect(deps).not.toContain("scalarShaderBuffer");
      expect(deps).not.toContain("surfaceOpacity");
      expect(deps).not.toContain("surfacePolicy");
      expect(deps).not.toContain("surfacePolicyFront");
    });

    it("does not re-allocate materials during phase animation sweeps when variant key is constant (S-08 parity)", () => {
      const tracker = new Viewport3DResourceTracker();
      const initialBuffer = {
        ...dummyBuffer,
        complexPhaseRad: 0,
        complexRealValues: new Float32Array([1, 0, 0, 0, 1, 0]),
        complexImagValues: new Float32Array([0, 1, 0, 0, 0, 1]),
      };

      // Initial allocation for transparent surface: 2 materials (back and front)
      const materials = createMeshPartScalarShaderMaterials({
        buffer: initialBuffer,
        enabled: true,
        materialProfile,
        surfaceOpacity: 0.5,
        surfacePolicy: RENDER_POLICIES.contextSurface,
        surfacePolicyFront: RENDER_POLICIES.contextSurfaceFront,
        tracker,
      });

      expect(materials.back).not.toBeNull();
      expect(materials.front).not.toBeNull();
      expect(tracker.getSnapshot().materials).toBe(2);

      // Simulate 60 animation frames: phase changes continuously, buffer object is recreated every frame
      for (let step = 1; step <= 60; step++) {
        const frameBuffer = {
          ...dummyBuffer,
          complexPhaseRad: (step / 60) * 2 * Math.PI,
          complexRealValues: new Float32Array([1, 0, 0, 0, 1, 0]),
          complexImagValues: new Float32Array([0, 1, 0, 0, 0, 1]),
        };

        // Uniforms are updated in-place on existing materials without re-creating ShaderMaterial
        updateScalarSurfaceShaderMaterial(materials.back!, frameBuffer, 0.5);
        updateScalarSurfaceShaderMaterial(materials.front!, frameBuffer, 0.5);
      }

      // Zero new material allocations or releases during the entire 60-frame sweep
      expect(tracker.getSnapshot().materials).toBe(2);
      expect(materials.back!.uniforms.fmPhaseRad.value).toBeCloseTo(2 * Math.PI);
      expect(materials.front!.uniforms.fmPhaseRad.value).toBeCloseTo(2 * Math.PI);

      // Cleanup
      tracker.release("material", materials.back);
      tracker.release("material", materials.front);
      expect(tracker.getSnapshot().materials).toBe(0);
    });
  });

  describe("bilayer shared FEM interface suppression", () => {
    it("suppresses coplanar shared internal triangles between two visible opaque bilayer parts while preserving faceIndex count", () => {
      // Layer A has outer face (0,1,2) and shared interface face (3,4,5)
      // Layer B has shared interface face (5,4,3) (reversed winding) and outer face (6,7,8)
      const partA = {
        opaque: true,
        partId: "layer-a",
        surfaceIndices: new Uint32Array([0, 1, 2, 3, 4, 5]),
      };
      const partB = {
        opaque: true,
        partId: "layer-b",
        surfaceIndices: new Uint32Array([5, 4, 3, 6, 7, 8]),
      };

      const shared = buildSharedFemInterfaceFaceKeys([partA, partB]);
      expect(shared.opaqueToOpaque.size).toBe(1);

      const filteredA = suppressSharedFemInterfaceTriangles(
        partA.surfaceIndices,
        shared.opaqueToOpaque,
      );
      const filteredB = suppressSharedFemInterfaceTriangles(
        partB.surfaceIndices,
        shared.opaqueToOpaque,
      );
      // Preserves exact length so facetIndex & expanded vertex buffers remain aligned
      expect(filteredA.length).toBe(6);
      expect(filteredB.length).toBe(6);
      expect(Array.from(filteredA)).toEqual([0, 1, 2, 3, 3, 3]);
      expect(Array.from(filteredB)).toEqual([5, 5, 5, 6, 7, 8]);
    });

    it("suppresses only the transparent part's coplanar face when layered over an opaque part", () => {
      const opaqueBottom = {
        opaque: true,
        partId: "bottom",
        surfaceIndices: new Uint32Array([0, 1, 2, 3, 4, 5]),
      };
      const transparentTop = {
        opaque: false,
        partId: "top",
        surfaceIndices: new Uint32Array([5, 4, 3, 6, 7, 8]),
      };

      const shared = buildSharedFemInterfaceFaceKeys([opaqueBottom, transparentTop]);
      expect(shared.opaqueToOpaque.size).toBe(0);
      expect(shared.opaqueSurfaceFaces.size).toBe(2);

      // Opaque bottom keeps its interface face untouched; transparent top drops coplanar face
      const filteredTop = suppressSharedFemInterfaceTriangles(
        transparentTop.surfaceIndices,
        shared.opaqueSurfaceFaces,
      );
      expect(Array.from(filteredTop)).toEqual([5, 5, 5, 6, 7, 8]);
    });

    it("detects non-conformal / broken-H1 duplicated-node bilayer interfaces via quantized vertex positions and provides per-part secondary deduplication", () => {
      // Layer A uses nodes 0..5, Layer B uses completely disjoint nodes 6..11,
      // but nodes (3,4,5) and (6,7,8) sit at the exact same coplanar z = 2nm seam.
      const positions = new Float32Array([
        // Layer A bottom face (z = 0)
        0, 0, 0,
        100e-9, 0, 0,
        0, 100e-9, 0,
        // Layer A interface face (z = 2nm) -> nodes 3,4,5
        0, 0, 2e-9,
        100e-9, 0, 2e-9,
        0, 100e-9, 2e-9,
        // Layer B interface face (z = 2nm, duplicated nodes!) -> nodes 6,7,8
        0, 0, 2e-9,
        100e-9, 0, 2e-9,
        0, 100e-9, 2e-9,
        // Layer B top face (z = 4nm)
        0, 0, 4e-9,
        100e-9, 0, 4e-9,
        0, 100e-9, 4e-9,
      ]);
      const partA = {
        opaque: true,
        partId: "broken-h1-bottom",
        surfaceIndices: new Uint32Array([0, 1, 2, 3, 4, 5]),
      };
      const partB = {
        opaque: true,
        partId: "broken-h1-top",
        surfaceIndices: new Uint32Array([8, 7, 6, 9, 10, 11]),
      };

      const shared = buildSharedFemInterfaceFaceKeys([partA, partB], positions);
      expect(shared.opaqueToOpaque.size).toBe(1);
      expect(shared.spatialInvQuantStep).not.toBeNull();
      // Primary owner (bottom) has no secondary suppression; secondary owner (top) drops the duplicate seam
      expect(shared.secondaryOpaqueByPart.get("broken-h1-bottom")).toBeUndefined();
      const topSecondary = shared.secondaryOpaqueByPart.get("broken-h1-top");
      expect(topSecondary?.size).toBe(1);

      const dedupedBottom = suppressSharedFemInterfaceTriangles(
        partA.surfaceIndices,
        shared.secondaryOpaqueByPart.get("broken-h1-bottom"),
        positions,
        shared.spatialInvQuantStep,
      );
      const dedupedTop = suppressSharedFemInterfaceTriangles(
        partB.surfaceIndices,
        topSecondary,
        positions,
        shared.spatialInvQuantStep,
      );
      expect(Array.from(dedupedBottom)).toEqual([0, 1, 2, 3, 4, 5]);
      expect(Array.from(dedupedTop)).toEqual([8, 8, 8, 9, 10, 11]);
    });
  });
});
