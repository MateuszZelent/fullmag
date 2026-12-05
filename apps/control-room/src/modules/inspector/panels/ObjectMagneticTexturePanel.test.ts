import { readFileSync } from "node:fs";

import { describe, expect, it, vi } from "vitest";

import {
  magneticTextureInspectorView,
  syncAuthoringScriptBestEffort,
} from "./ObjectMagneticTexturePanelViewModel";

describe("ObjectMagneticTexturePanel", () => {
  it("does not propagate canonical script rewrite failures from texture save", async () => {
    const api = {
      model: {
        syncAuthoringScript: vi.fn(async () => {
          throw new Error(
            "canonical rewrite does not yet support stage-local geometry, material, or output mutations",
          );
        }),
      },
    };

    await expect(syncAuthoringScriptBestEffort(api)).resolves.toContain(
      "stage-local geometry",
    );
    expect(api.model.syncAuthoringScript).toHaveBeenCalledWith({});
  });

  it.each([
    { serializedStack: "an explicit empty stack", fields: { physics_stack: [] } },
    { serializedStack: "an omitted empty stack", fields: {} },
    {
      serializedStack: "an omitted empty stack next to a non-magnetic object",
      fields: {},
      extraObjects: [{ id: "spacer-1", role: "dielectric" }],
    },
  ])("skips best-effort /model/syncs with $serializedStack and no interactions", async ({ fields, extraObjects = [] }) => {
    const syncAuthoringScript = vi.fn(async () => ({}));
    const api = { model: { syncAuthoringScript } };
    const incompleteScene = {
      revision: 3,
      objects: [...extraObjects, {
        id: "sphere-1",
        name: "Sphere",
        role: "magnet",
        magnetization_ref: "mag:sphere-1:uniform",
        ...fields,
      }],
      magnetization_assets: [{ id: "mag:sphere-1:uniform" }],
      materials: [{ id: "mat-1", name: "Py", properties: { Ms: 800e3 } }],
    };

    await expect(
      syncAuthoringScriptBestEffort(api, "scope-1", incompleteScene as never),
    ).resolves.toContain("at least one interaction or material anisotropy");
    expect(syncAuthoringScript).not.toHaveBeenCalled();

    const completeScene = {
      ...incompleteScene,
      objects: [
        ...extraObjects,
        {
          id: "sphere-1",
          name: "Sphere",
          role: "magnet",
          magnetization_ref: "mag:sphere-1:uniform",
          physics_stack: [{ kind: "exchange", enabled: true }],
        },
      ],
      magnetization_assets: [{ id: "mag:sphere-1:uniform" }],
    };
    await expect(
      syncAuthoringScriptBestEffort(api, "scope-1", completeScene as never),
    ).resolves.toBeNull();
    expect(syncAuthoringScript).toHaveBeenCalledOnce();
  });

  it("skips canonical rendering for an empty magnetization ref and resumes after texture assignment", async () => {
    const syncAuthoringScript = vi.fn(async () => ({}));
    const api = { model: { syncAuthoringScript } };
    const sceneWithoutTexture = {
      revision: 4,
      objects: [{
        id: "film",
        name: "Film",
        role: "magnet",
        magnetization_ref: "",
        physics_stack: [{ kind: "exchange", enabled: true }],
      }],
      magnetization_assets: [],
    };

    await expect(
      syncAuthoringScriptBestEffort(api, "scope-1", sceneWithoutTexture as never),
    ).resolves.toContain("valid magnetization texture");
    expect(syncAuthoringScript).not.toHaveBeenCalled();

    const sceneWithTexture = {
      ...sceneWithoutTexture,
      objects: [{
        ...sceneWithoutTexture.objects[0],
        magnetization_ref: "mag:film:uniform",
      }],
      magnetization_assets: [{ id: "mag:film:uniform" }],
    };
    await expect(
      syncAuthoringScriptBestEffort(api, "scope-1", sceneWithTexture as never),
    ).resolves.toBeNull();
    expect(syncAuthoringScript).toHaveBeenCalledOnce();
  });

  it("maps every magnetic texture tree node to its own inspector view", () => {
    expect(magneticTextureInspectorView("object.magnetic-texture")).toBe(
      "overview",
    );
    expect(magneticTextureInspectorView("object.magnetic-texture.asset")).toBe(
      "asset",
    );
    expect(magneticTextureInspectorView("object.magnetic-texture.load")).toBe(
      "load",
    );
    expect(magneticTextureInspectorView("object.magnetic-texture.transform")).toBe(
      "transform",
    );
    expect(magneticTextureInspectorView("object.region.texture")).toBe("region");
    expect(magneticTextureInspectorView("object.region-magnetic-texture")).toBe(
      "region",
    );
  });

  it("records immediate texture writes through the shared authoring history boundary", () => {
    const shared = readFileSync(new URL("./ObjectMagneticTexturePanelViewModel.ts", import.meta.url), "utf8");
    expect(shared).toContain("runAuthoringMutationWithHistory(");
    expect(shared).toContain("before.baseRevision !== baseRevision");
  });
});
