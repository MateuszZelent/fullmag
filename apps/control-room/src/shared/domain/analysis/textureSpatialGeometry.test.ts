import { describe, expect, it } from "vitest";

import { buildTextureOverlayModel } from "./textureOverlay";
import { projectTextureOverlayToPlane, texturePlaneCoordinate, textureSupportToOverlay } from "./textureSpatialGeometry";

describe("texture spatial support", () => {
  it("uses absolute UV projections without adding the grid origin twice", () => {
    const support = textureSupportToOverlay({plane:"xz", origin_m:[5e-9, 7e-9, 9e-9],
      u_axis:[1,0,0], v_axis:[0,0,1], normal:[0,1,0], slice_offset_m:7e-9,
      periodic_axes:["u"], periodic_bounds_uv_m:[5e-9, 15e-9, 9e-9, 19e-9]})!;
    expect(texturePlaneCoordinate(support)).toBe(7e-9);
    const model = buildTextureOverlayModel({overlayId:"r", sourceId:"s", interactionKey:"owned",
      support, requireExactTime:true, activeTimeS:2e-9,
      tracks:[{trackId:"a", samples:[{trackId:"a", timeS:2e-9, wrappedUvM:[6e-9, 12e-9]}]}]})!;
    expect(model.markers[0].worldM).toEqual([6e-9, 7e-9, 12e-9]);
    const planar = projectTextureOverlayToPlane(model, "xz")!;
    expect(planar.markers[0].uvM).toEqual([6e-9, 12e-9]);
    expect(planar.interactionKey).toBe("owned");
    expect(projectTextureOverlayToPlane(model, "xy")).toBeNull();
  });

  it("projects flipped axes and never substitutes an older sample for a missing frame", () => {
    const support = textureSupportToOverlay({plane:"yz", origin_m:[1e-9,2e-9,3e-9],
      u_axis:[0,-1,0], v_axis:[0,0,1], normal:[-1,0,0], slice_offset_m:-1e-9})!;
    const spec = {overlayId:"r", sourceId:"s", support, requireExactTime:true, activeTimeS:1e-9,
      tracks:[{trackId:"a", samples:[{trackId:"a", timeS:1e-9, wrappedUvM:[-2e-9,3e-9] as const}]}]};
    const model = buildTextureOverlayModel(spec)!;
    expect(projectTextureOverlayToPlane(model, "yz")!.markers[0].uvM).toEqual([2e-9,3e-9]);
    expect(buildTextureOverlayModel({...spec, activeTimeS:2e-9})!.markers).toHaveLength(0);
    expect(textureSupportToOverlay({plane:"xy", origin_m:[0,0,0]})).toBeNull();
  });

  it("splits periodic image changes even when period bounds are unavailable", () => {
    const support = textureSupportToOverlay({plane:"xy", origin_m:[0,0,0], slice_offset_m:0, periodic_axes:["u"]})!;
    const model = buildTextureOverlayModel({overlayId:"r", sourceId:"s", support,
      tracks:[{trackId:"a", samples:[
        {trackId:"a", timeS:0, wrappedUvM:[1e-9,0], imageShift:[0,0]},
        {trackId:"a", timeS:1e-9, wrappedUvM:[2e-9,0], imageShift:[0,0]},
        {trackId:"a", timeS:2e-9, wrappedUvM:[0,0], imageShift:[1,0]},
      ]}]})!;
    expect(model.hasPbcBreaks).toBe(true);
    expect(model.trackSegments).toHaveLength(1);
  });
});
