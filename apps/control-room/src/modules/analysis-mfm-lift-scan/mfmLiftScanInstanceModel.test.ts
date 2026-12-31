import { describe, expect, it, vi } from "vitest";

import type { MfmLiftScanResource } from "@/kernel/api/apiTypes";

import {
  DEFAULT_MFM_LIFT_SCAN_PARAMS,
  evaluateMfmLiftScanCapabilities,
  executeLiveMfmLiftScan,
  openSavedMfmScanArtifact,
} from "./mfmLiftScanInstanceModel";

const SAMPLE_MFM_RESOURCE = {
  lift_m: 40e-9,
  nx: 4,
  ny: 1,
  phase_deg: [0.1, 0.5, -0.4, 0.0],
} as unknown as MfmLiftScanResource;

describe("analysis-mfm-lift-scan mfmLiftScanInstanceModel", () => {
  it("allows computing in a supported live session and allows read-only saved file open without session", async () => {
    const liveCaps = evaluateMfmLiftScanCapabilities({
      hasLiveSession: true,
      hasSupportedMagnetizationState: true,
    });
    expect(liveCaps.canComputeLiveScan).toBe(true);
    expect(liveCaps.computeBlockedReason).toBeNull();

    const computeSpy = vi.fn(async () => SAMPLE_MFM_RESOURCE);
    const computed = await executeLiveMfmLiftScan(
      { ...DEFAULT_MFM_LIFT_SCAN_PARAMS, liftNm: 35, nx: 16 },
      liveCaps,
      computeSpy,
    );
    expect(computeSpy).toHaveBeenCalledTimes(1);
    expect(computed.origin).toBe("live-compute");

    // Offline / saved file mode: compute is blocked cleanly, saved file opens with 0 solve/compute calls.
    const offlineCaps = evaluateMfmLiftScanCapabilities({
      hasLiveSession: false,
      hasSupportedMagnetizationState: false,
      savedScanArtifactId: "mfm-scan-r3",
    });
    expect(offlineCaps.canComputeLiveScan).toBe(false);
    expect(offlineCaps.canOpenSavedScan).toBe(true);

    await expect(
      executeLiveMfmLiftScan(DEFAULT_MFM_LIFT_SCAN_PARAMS, offlineCaps, computeSpy),
    ).rejects.toThrow("requires an active live session");
    expect(computeSpy).toHaveBeenCalledTimes(1);

    const readSpy = vi.fn(async () => SAMPLE_MFM_RESOURCE);
    const opened = await openSavedMfmScanArtifact("mfm-scan-r3", readSpy);
    expect(readSpy).toHaveBeenCalledWith("mfm-scan-r3");
    expect(opened.origin).toBe("saved-artifact");
    expect(opened.triggeredSimulationSolve).toBe(false);
  });
});
