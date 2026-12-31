import { describe, expect, it } from "vitest";
import type { SceneResource } from "../api/apiTypes";
import { sceneDocumentPayload, sceneWithCurrentAnalysis } from "./sceneDocumentPayload";

describe("thermal scene transport", () => {
  it("keeps all u64 seed digits through history/save JSON projection", () => {
    const thermal = { temperature: 300.1234567890123, seed: "18446744073709551615" };
    const scene = { study: { thermal_noise: thermal } } as SceneResource;
    const payload = sceneDocumentPayload(scene);
    expect(payload.study).toEqual({ thermal_noise: thermal });
    const serialized = JSON.stringify(payload);
    expect(JSON.parse(serialized).study.thermal_noise.seed).toBe(thermal.seed);
    expect(payload.study).not.toBe(scene.study);
  });
  it("retains an explicit clear without inventing a missing override", () => {
    expect(sceneDocumentPayload({ study: {} } as SceneResource).study).toEqual({});
    expect(sceneDocumentPayload({ study: { thermal_noise: null } } as SceneResource).study)
      .toEqual({ thermal_noise: null });
  });
});

describe("scene analysis transport", () => {
  it("preserves saved analysis records in project and history projections", () => {
    const analysis = { postprocessing_definitions: [{
      definition_id: "magnetic-textures-workspace-settings-v1",
      settings: { settings: { activeDomain: "cores" } },
    }] };
    const scene = { analysis } as unknown as SceneResource;
    const projected = sceneDocumentPayload(scene);
    expect(projected.analysis).toEqual(analysis);
    expect(projected.analysis).not.toBe(analysis);
  });

  it("preserves an explicit clear and leaves an absent registry absent", () => {
    expect(sceneDocumentPayload({ analysis: { postprocessing_definitions: [] } } as unknown as SceneResource).analysis)
      .toEqual({ postprocessing_definitions: [] });
    expect(sceneDocumentPayload({} as SceneResource)).not.toHaveProperty("analysis");
  });
});

describe("independent Results history", () => {
  it("keeps an explicit current clear instead of resurrecting a historical registry", () => {
    const old = { analysis: { postprocessing_definitions: [{ definition_id: "old" }] } };
    const current = { analysis: {} } as unknown as SceneResource;
    expect(sceneWithCurrentAnalysis(old, current)).toEqual({ analysis: {} });
  });

  it("stops history restore when the server does not expose the current registry", () => {
    expect(() => sceneWithCurrentAnalysis({}, {} as SceneResource)).toThrow("registry is unavailable");
  });
});
