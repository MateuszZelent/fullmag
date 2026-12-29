import { describe, expect, it, vi } from "vitest";

import {
  MODEL_GEOMETRY_DIAGNOSTICS_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
  MODEL_READINESS_PATH,
} from "@/kernel/api/apiPaths";
import { submitCanonicalUniversePolicy } from "./airboxSpecShared";

describe("submitCanonicalUniversePolicy", () => {
  it("invalidates geometry validation and model readiness resources and rebases stale mesh_revision", async () => {
    const replaceUniversePolicy = vi.fn().mockResolvedValue({
      config: { mode: "manual", size: [240e-9, 240e-9, 240e-9] },
      revision: 12,
    });
    const invalidate = vi.fn();

    await submitCanonicalUniversePolicy({
      baseConfigText: JSON.stringify({ mode: "auto", padding: [8e-8, 8e-8, 8e-8] }, null, 2),
      baseRevision: 8,
      config: { mode: "manual", size: [240e-9, 240e-9, 240e-9] },
      kernel: {
        api: {
          meshing: { replaceUniversePolicy },
          resourceCacheScope: "scope",
        },
        resources: { invalidate },
      } as never,
      label: "Update Airbox mesh parameters",
      lane: "fem",
      latestPolicy: {
        config: { mode: "auto", padding: [8e-8, 8e-8, 8e-8] },
        effective_config: null,
        revision: 8,
      },
      runtimeLane: "fem",
      runtimeStatus: {
        resources: { mesh_revision: 11 },
      } as never,
      sceneData: { revision: 44, objects: [] } as never,
      sessionScopeKey: undefined,
    });

    expect(replaceUniversePolicy).toHaveBeenCalledWith(
      expect.objectContaining({ expected_revision: 11 }),
      undefined,
    );
    expect(invalidate).toHaveBeenCalledWith(
      MODEL_GEOMETRY_VALIDATION_PATH,
      expect.anything(),
    );
    expect(invalidate).toHaveBeenCalledWith(
      MODEL_GEOMETRY_DIAGNOSTICS_PATH,
      expect.anything(),
    );
    expect(invalidate).toHaveBeenCalledWith(
      MODEL_READINESS_PATH,
      expect.anything(),
    );
  });
});
