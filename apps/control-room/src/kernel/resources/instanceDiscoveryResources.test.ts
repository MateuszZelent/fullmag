import { describe, expect, it } from "vitest";

import {
  computeInstanceDiscoveryDelayMs,
  INSTANCE_DISCOVERY_MAX_BACKOFF_MS,
  INSTANCE_DISCOVERY_REFRESH_MS,
  shouldPollInstanceDiscoveryLive,
} from "./instanceDiscoveryResources";

describe("instanceDiscoveryResources policy", () => {
  it("backs off discovery polling exponentially on consecutive failures up to the cap", () => {
    expect(computeInstanceDiscoveryDelayMs(0)).toBe(INSTANCE_DISCOVERY_REFRESH_MS);
    expect(computeInstanceDiscoveryDelayMs(1)).toBe(10_000);
    expect(computeInstanceDiscoveryDelayMs(2)).toBe(20_000);
    expect(computeInstanceDiscoveryDelayMs(3)).toBe(INSTANCE_DISCOVERY_MAX_BACKOFF_MS);
    expect(computeInstanceDiscoveryDelayMs(10)).toBe(INSTANCE_DISCOVERY_MAX_BACKOFF_MS);
  });

  it("only enables live polling when Home is actually shown or an instance tab is open", () => {
    expect(
      shouldPollInstanceDiscoveryLive({
        activeAnalyzeTabId: "analyze-1",
        activeInstancePort: null,
        activeRemoteId: null,
        hasPreviewSelection: false,
        homeOpen: false,
        liveSessionCount: 0,
        openInstanceTabCount: 0,
      }),
    ).toBe(false);

    expect(
      shouldPollInstanceDiscoveryLive({
        activeAnalyzeTabId: null,
        activeInstancePort: null,
        activeRemoteId: "remote-1",
        hasPreviewSelection: false,
        homeOpen: false,
        liveSessionCount: 0,
        openInstanceTabCount: 0,
      }),
    ).toBe(false);

    expect(
      shouldPollInstanceDiscoveryLive({
        activeAnalyzeTabId: null,
        activeInstancePort: null,
        activeRemoteId: null,
        hasPreviewSelection: false,
        homeOpen: false,
        liveSessionCount: 0,
        openInstanceTabCount: 0,
      }),
    ).toBe(true);

    expect(
      shouldPollInstanceDiscoveryLive({
        activeAnalyzeTabId: "analyze-1",
        activeInstancePort: null,
        activeRemoteId: null,
        hasPreviewSelection: false,
        homeOpen: false,
        liveSessionCount: 0,
        openInstanceTabCount: 1,
      }),
    ).toBe(true);

    expect(
      shouldPollInstanceDiscoveryLive({
        activeAnalyzeTabId: "analyze-1",
        activeInstancePort: null,
        activeRemoteId: null,
        hasPreviewSelection: false,
        homeOpen: true,
        liveSessionCount: 1,
        openInstanceTabCount: 0,
      }),
    ).toBe(true);
  });
});
