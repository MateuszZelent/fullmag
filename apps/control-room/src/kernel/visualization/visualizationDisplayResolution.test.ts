import { describe, expect, it } from "vitest";

import {
  resolveManifestRenderableCarrierKind,
  resolveVisualizationRenderResolution,
  resolveVisualizationTopologyFreshness,
} from "./visualizationDisplayResolution";
import type { VisualizationTargetSettings } from "./ObjectVisualizationController";

const visibleShaderVectorSettings = {
  geometryScope: "full",
  surfaceOpacityPercent: 80,
  pointsVisible: true,
  renderMode: "surface",
  shaderVisible: true,
  vectorAlphaPercent: 100,
  vectorsVisible: true,
  visible: true,
  wireframeOpacityPercent: 30,
  wireframeVisible: false,
} as VisualizationTargetSettings;

describe("resolveVisualizationTopologyFreshness", () => {
  it("constrains stale topology to a wireframe-only ghost view", () => {
    const resolution = resolveVisualizationRenderResolution({
      effectiveSettings: visibleShaderVectorSettings,
      settings: visibleShaderVectorSettings,
      topologyFreshness: "stale",
    });

    expect(resolution.degradedReasons).toContainEqual(
      expect.objectContaining({ code: "topology-stale" }),
    );
    expect(resolution.finalSettings).toMatchObject({
      shaderVisible: false,
      pointsVisible: false,
      vectorsVisible: false,
      wireframeVisible: true,
    });
  });

  it("previews retained airbox nodes without stale fields or implicit edges", () => {
    const resolve = (pointsVisible: boolean) => {
      const settings = { ...visibleShaderVectorSettings, pointsVisible };
      return resolveVisualizationRenderResolution({
        effectiveSettings: settings,
        settings,
        staleAirboxPreview: true,
        topologyFreshness: "stale",
      });
    };
    const preview = resolve(true);
    expect(preview.degradedReasons[0]?.message).toContain("previous airbox mesh");
    expect(preview.finalSettings).toMatchObject({
      geometryScope: "full",
      pointsVisible: true,
      renderMode: "points",
      shaderVisible: false,
      vectorsVisible: false,
      wireframeVisible: false,
    });
    expect(resolve(false).finalSettings).toMatchObject({
      pointsVisible: false,
      renderMode: "off",
      vectorsVisible: false,
      wireframeVisible: false,
    });
  });

  it("treats explicit manifest provenance mismatch as stale before coverage heuristics", () => {
    expect(
      resolveVisualizationTopologyFreshness(
        { revision: 12, objects: [{ id: "film", tags: ["mesh:ready"] }] },
        { source_scene_revision: 11, mesh_parts: [{ object_id: "film" }] },
      ),
    ).toBe("stale");
  });

  it("accepts a retained mesh explicitly validated for the current scene", () => {
    const manifest = { source_scene_revision: 11, validated_for_scene_revision: 12 };
    expect(resolveVisualizationTopologyFreshness({ revision: 12 }, manifest)).toBe("current");
    expect(resolveVisualizationTopologyFreshness({ revision: 13 }, manifest)).toBe("stale");
  });

  it("accepts the API scene_revision alias", () => {
    expect(
      resolveVisualizationTopologyFreshness(
        { scene_revision: 12, objects: [{ id: "film", visible: true }] },
        { source_scene_revision: 12, mesh_parts: [{ object_id: "film" }] },
      ),
    ).toBe("current");
    expect(
      resolveVisualizationTopologyFreshness(
        { scene_revision: 12, objects: [{ id: "film", visible: true }] },
        { source_scene_revision: 11, mesh_parts: [{ object_id: "film" }] },
      ),
    ).toBe("stale");
  });

  it("treats primitive-only scenes without manifest coverage as unknown topology", () => {
    expect(
      resolveVisualizationTopologyFreshness(
        {
          revision: 3,
          objects: [{ id: "film", visible: true }],
        },
        {
          revision: 1,
          mesh_parts: [],
        },
      ),
    ).toBe("unknown");
  });

  it("accepts topology without source revision only when the manifest covers visible objects", () => {
    expect(
      resolveVisualizationTopologyFreshness(
        {
          revision: 3,
          objects: [{ id: "film", visible: true }],
        },
        {
          revision: 1,
          mesh_parts: [{ id: "part-1", object_id: "film" }],
        },
      ),
    ).toBe("current");
  });

  it("can scope coverage to the selected object when another object is still primitive-only", () => {
    const scene = {
      revision: 3,
      objects: [
        { id: "film", visible: true },
        { id: "antenna", visible: true },
      ],
    };
    const manifest = {
      revision: 1,
      mesh_parts: [{ id: "part-film", object_id: "film" }],
    };

    expect(resolveVisualizationTopologyFreshness(scene, manifest)).toBe("unknown");
    expect(
      resolveVisualizationTopologyFreshness(scene, manifest, {
        targetObjectId: "object:film",
      }),
    ).toBe("current");
  });

  it("recognizes object segments as explicit degraded manifest carriers", () => {
    expect(
      resolveManifestRenderableCarrierKind({
        meshPartCount: 0,
        objectSegmentCount: 1,
      }),
    ).toBe("object-segments");
    expect(
      resolveVisualizationTopologyFreshness(
        { revision: 3, objects: [{ id: "film", visible: true }] },
        { revision: 1, object_segments: [{ object_id: "film" }] },
      ),
    ).toBe("current");
  });

  it("does not classify a segment duplicated by a mesh part as mixed", () => {
    expect(
      resolveManifestRenderableCarrierKind({
        meshParts: [{ geometry_id: "film_geom" }],
        objectSegments: [{ object_id: "film" }],
      }),
    ).toBe("mesh-parts");
  });

  it("does not classify the production Airbox mesh part and segment pair as mixed", () => {
    expect(
      resolveManifestRenderableCarrierKind({
        meshParts: [
          {
            geometry_id: null,
            id: "part:__air__",
            object_id: null,
            role: "air",
          },
        ],
        objectSegments: [{ geometry_id: null, object_id: "__air__" }],
      }),
    ).toBe("mesh-parts");
  });

  it("covers a visible object through a mesh-part geometry alias", () => {
    expect(
      resolveVisualizationTopologyFreshness(
        { revision: 3, objects: [{ id: "film", visible: true }] },
        { revision: 1, mesh_parts: [{ geometry_id: "film_geom" }] },
      ),
    ).toBe("current");
  });
});
