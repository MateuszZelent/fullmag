import { describe, expect, it, vi } from "vitest";

import type { SceneResource } from "@/kernel/api/apiTypes";
import { commitGeometryStackTransaction } from "./geometryHistoryRunner";
import {
  buildBaselineFromScene,
  serializeGeometryPayload,
} from "./geometrySerialization";
import { normalizePrimitiveKind } from "./geometryShared";

describe("B2-1 ImportedGeometry recognition and round-trip preservation", () => {
  it("normalizes ImportedGeometry and ImportedSurface to ImportedMesh instead of Box", () => {
    expect(normalizePrimitiveKind("ImportedGeometry")).toBe("ImportedMesh");
    expect(normalizePrimitiveKind("imported_geometry")).toBe("ImportedMesh");
    expect(normalizePrimitiveKind("ImportedSurface")).toBe("ImportedMesh");
  });

  it("preserves ImportedGeometry kind, source path, scale, format, and source_asset on serialize", () => {
    const importedObj = {
      id: "obj-stl",
      name: "Bracket",
      role: "magnet",
      geometry: {
        geometry_kind: "ImportedGeometry",
        geometry_params: {
          format: "stl",
          scale: 1e-6,
          source: "/project/assets/bracket.stl",
          surface_asset_id: "asset-stl-42",
        },
        source_asset: {
          archive_path: "project/assets/abc.stl",
          asset_id: "asset-stl-42",
          content_sha256: "a".repeat(64),
        },
      },
      transform: {
        translation: [0, 0, 0],
        rotation_quat: [0, 0, 0, 1],
        scale: [1, 1, 1],
      },
    };
    const scene = {
      revision: 3,
      objects: [importedObj],
      materials: [],
    } as unknown as SceneResource;

    const draft = buildBaselineFromScene(
      {
        kind: "object.geometry",
        label: "Bracket",
        nodeId: "model:objects:obj-stl:geometry",
        objectId: "obj-stl",
        ref: { type: "scene-object", objectId: "obj-stl" },
      } as never,
      scene,
      false,
    );

    expect(draft.primitiveKind).toBe("ImportedMesh");
    expect(draft.meshAssetPath).toBe("/project/assets/bracket.stl");
    expect(draft.meshUnitScale).toBe(1e-6);

    const payload = serializeGeometryPayload(draft);
    expect(payload.geometry_kind).toBe("ImportedGeometry");
    expect(payload.source_asset).toEqual(importedObj.geometry.source_asset);
    const params = payload.geometry_params as Record<string, unknown>;
    expect(params.source).toBe("/project/assets/bracket.stl");
    expect(params.format).toBe("stl");
    expect(params.scale).toBe(1e-6);
    expect(params.surface_asset_id).toBe("asset-stl-42");
  });
});

describe("B1-3 commitGeometryStackTransaction stale-revision recovery after draft flush", () => {
  it("fetches fresh scene revision instead of reusing stale closure sceneData when refetchSceneBeforeExecute is true", async () => {
    const staleScene = {
      revision: 5,
      objects: [],
    } as unknown as SceneResource;
    const liveScene = {
      revision: 6,
      objects: [],
    } as unknown as SceneResource;

    const apiModelScene = vi.fn().mockResolvedValue(liveScene);
    const executeSpy = vi.fn().mockResolvedValue({
      committed_scene: { revision: 7, objects: [] } as unknown as SceneResource,
      scene_revision: 7,
    });

    const kernel = {
      api: {
        model: { scene: apiModelScene },
        resourceCacheScope: "test-scope",
      },
      authoringHistory: {
        captureCurrentScriptSnapshot: () => null,
        getGeneration: () => 1,
        record: vi.fn(),
      },
      commands: { getSessionScopeKey: () => "session=test" },
      layout: { getSnapshot: () => ({}) },
      resources: {
        getRevision: () => null,
        invalidate: vi.fn(),
        invalidatePrefix: vi.fn(),
        setRevision: vi.fn(),
      },
      selection: { get: () => null },
    };

    await commitGeometryStackTransaction({
      kernel: kernel as never,
      label: "Add cutout operand",
      refetchSceneBeforeExecute: true,
      sceneData: staleScene,
      sessionScopeKey: "session=test",
      execute: executeSpy,
    });

    expect(apiModelScene).toHaveBeenCalledTimes(1);
    expect(executeSpy).toHaveBeenCalledWith({ baseRevision: 6 });
  });
});
