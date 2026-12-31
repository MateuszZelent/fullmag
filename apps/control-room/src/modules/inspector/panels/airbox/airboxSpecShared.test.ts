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
      revision: 13,
    });
    const universePolicy = vi.fn().mockResolvedValue({
      config: { mode: "auto", padding: [8e-8, 8e-8, 8e-8] },
      revision: 12,
    });
    const invalidate = vi.fn();

    await submitCanonicalUniversePolicy({
      baseConfigText: JSON.stringify({ mode: "auto", padding: [8e-8, 8e-8, 8e-8] }, null, 2),
      baseRevision: 8,
      config: { mode: "manual", size: [240e-9, 240e-9, 240e-9] },
      kernel: {
        api: {
          meshing: { replaceUniversePolicy, universePolicy },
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

    expect(universePolicy).toHaveBeenCalledOnce();
    expect(replaceUniversePolicy).toHaveBeenCalledWith(
      expect.objectContaining({ expected_revision: 12 }),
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

  it("does not overwrite a concurrent policy change when status arrives before the policy", async () => {
    const replaceUniversePolicy = vi.fn();
    const universePolicy = vi.fn().mockResolvedValue({
      revision: 11, config: { mode: "manual", size: [1, 2, 3] },
    });
    await expect(submitCanonicalUniversePolicy({
      baseConfigText: "{}",
      baseRevision: 8,
      config: { mode: "auto" },
      kernel: { api: { meshing: { replaceUniversePolicy, universePolicy } } } as never,
      label: "Update Airbox mesh parameters",
      lane: "fem",
      latestPolicy: { revision: 8, config: null, effective_config: null },
      runtimeLane: "fem",
      runtimeStatus: { resources: { mesh_revision: 11 } } as never,
      sceneData: null,
      sessionScopeKey: undefined,
    })).rejects.toMatchObject({ status: 409, code: "universe_mesh_policy_stale_revision" });
    expect(replaceUniversePolicy).not.toHaveBeenCalled();
  });
});
