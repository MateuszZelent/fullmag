import { describe, expect, it } from "vitest";
import { analysisTextureInteractionKey, liveTextureInteractionKey, TextureInteractionStore } from "./textureInteraction";

describe("texture interaction ownership", () => {
  it("separates reused monitor, track and result IDs across incarnations", () => {
    expect(liveTextureInteractionKey("session-1", "m", "sub-1") === liveTextureInteractionKey("session-2", "m", "sub-1")).toBe(false);
    expect(liveTextureInteractionKey("session-1", "m", "sub-1") === liveTextureInteractionKey("session-1", "m", "sub-2")).toBe(false);
    expect(analysisTextureInteractionKey("src", "r", "v1") === analysisTextureInteractionKey("src", "r", "v2")).toBe(false);
  });

  it("publishes only explicit, finite selections and unsubscribes", () => {
    const store = new TextureInteractionStore();
    const seen: string[] = [];
    const stop = store.subscribe(e => seen.push(e.trackId));
    store.publish({ownerKey:"owner", trackId:"a", timeS:1e-9, additive:false});
    store.publish({ownerKey:"owner", trackId:"bad", timeS:NaN, additive:false});
    stop();
    store.publish({ownerKey:"owner", trackId:"b", timeS:2e-9, additive:false});
    expect(seen).toEqual(["a"]);
  });
});
