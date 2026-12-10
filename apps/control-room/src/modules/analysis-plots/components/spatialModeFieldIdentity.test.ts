import { describe, expect, it } from "vitest";

import { fieldVectorResourceKey } from "@/kernel/api/fieldQueryIdentity";
import { resolveSpatialModeFieldRequestIdentity, spatialModeFieldFetchKey } from "./spatialModeFieldIdentity";

describe("resolveSpatialModeFieldRequestIdentity", () => {
  it("uses a separate fetch key for each resolved field component and folder", () => {
    const ref = {
      id: "mode|copy", sourceId: "run", sourceKind: "eigen-mode" as const,
      discretization: "fem" as const, label: "Mode", runId: "run",
      quantityId: "analysis:eigen:sample-0000:mode-0004",
    };
    const request = resolveSpatialModeFieldRequestIdentity(ref);
    const key = spatialModeFieldFetchKey(ref, request);
    expect(spatialModeFieldFetchKey(ref, { ...request, component: "x" })).not.toBe(key);
    expect(spatialModeFieldFetchKey(ref, { ...request, scopeKind: "object", scopeId: "left" })).not.toBe(key);
    expect(spatialModeFieldFetchKey({ ...ref, folderPath: "copy|folder" }, request)).not.toBe(key);
    expect(spatialModeFieldFetchKey(ref, resolveSpatialModeFieldRequestIdentity(ref))).toBe(key);
  });

  it("keeps canonical quantity, stage, and snapshot for complex eigenmode fetches", () => {
    const ref = {
      id: "eigen-mode:mode-4",
      sourceId: "saved-run:run-1",
      sourceKind: "eigen-mode" as const,
      discretization: "fem" as const,
      label: "Mode 4",
      runId: "run-1",
      stageId: "stage-stale",
      quantityId: "analysis:eigen:sample-0000:mode-0004",
      fieldId: "analysis:eigen:sample-0000:mode-0004",
      fieldQuantityId: "m",
      snapshotId: "snapshot-stale",
      fieldResourceKey: fieldVectorResourceKey("m", {
        snapshot_id: "snapshot-4",
        stage_id: "stage-4",
        view: "phase_rotated_real",
      }),
    };

    expect(resolveSpatialModeFieldRequestIdentity(ref)).toEqual({
      quantityId: "m",
      stageId: "stage-4",
      snapshotId: "snapshot-4",
      component: "full",
      scopeKind: "full",
      view: "complex",
      isComplex: true,
    });
  });

  it("uses explicit field identity when no canonical resource key is available", () => {
    const ref = {
      id: "eigen-mode:mode-4",
      sourceId: "saved-run:run-1",
      sourceKind: "eigen-mode" as const,
      discretization: "fem" as const,
      label: "Mode 4",
      runId: "run-1",
      quantityId: "analysis:eigen:sample-0000:mode-0004",
      fieldId: "analysis:eigen:sample-0000:mode-0004",
      fieldQuantityId: "m",
      snapshotId: "snapshot-4",
    };

    expect(resolveSpatialModeFieldRequestIdentity(ref)).toMatchObject({
      quantityId: "analysis:eigen:sample-0000:mode-0004",
      snapshotId: "snapshot-4",
      view: "complex",
      isComplex: true,
    });
  });
});
