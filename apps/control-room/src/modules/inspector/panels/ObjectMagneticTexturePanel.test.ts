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

  it("skips best-effort /model/syncs when the committed scene has explicit empty physics_stack and no interactions", async () => {
    const syncAuthoringScript = vi.fn(async () => ({}));
    const api = { model: { syncAuthoringScript } };
    const incompleteScene = {
      revision: 3,
      objects: [{ id: "sphere-1", name: "Sphere", role: "magnet", physics_stack: [] }],
      materials: [{ id: "mat-1", name: "Py", properties: { Ms: 800e3 } }],
    };

    await expect(
      syncAuthoringScriptBestEffort(api, "scope-1", incompleteScene as never),
    ).resolves.toBeNull();
    expect(syncAuthoringScript).not.toHaveBeenCalled();

    const completeScene = {
      ...incompleteScene,
      objects: [
        {
          id: "sphere-1",
          name: "Sphere",
          role: "magnet",
          physics_stack: [{ kind: "exchange", enabled: true }],
        },
      ],
    };
    await expect(
      syncAuthoringScriptBestEffort(api, "scope-1", completeScene as never),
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
