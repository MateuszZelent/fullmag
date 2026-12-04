import { beforeEach, describe, expect, it, vi } from "vitest";

import type { SceneResource } from "@/kernel/api/apiTypes";
import { buildBaselineFromScene } from "./geometrySerialization";

const mocks = vi.hoisted(() => ({
  clearOverlay: vi.fn(),
  createObject: vi.fn(),
  invalidate: vi.fn(),
  publish: vi.fn(),
  runWithHistory: vi.fn(),
}));

vi.mock("@/kernel/authoring/authoringHistoryMutation", () => ({
  runAuthoringMutationWithHistory: mocks.runWithHistory,
}));

vi.mock("@/kernel/authoring/geometryLifecycleCommands", () => ({
  applyArray3DTransaction: vi.fn(),
  createObjectTransaction: mocks.createObject,
  patchObjectGeometryTransaction: vi.fn(),
  primitiveDraftOverlayStore: { clear: mocks.clearOverlay },
}));

vi.mock("@/kernel/authoring/authoringMutationInvalidation", () => ({
  acknowledgedAuthoringSceneRevision: (response: { scene_revision?: number }) =>
    response.scene_revision ?? null,
  invalidateAuthoringMutationDependents: mocks.invalidate,
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  publishCommittedSceneResource: mocks.publish,
}));

import { applyGeometryDraftMutation } from "./geometryMutations";

describe("applyGeometryDraftMutation", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    let canonicalRevision = 2;
    mocks.runWithHistory.mockImplementation(
      async (
        _context: unknown,
        _label: string,
        mutate: (preparation: { baseRevision: number }) => Promise<unknown>,
        _resolve?: unknown,
        options?: { expectedSceneRevision?: number },
      ) => {
        const baseRevision = options?.expectedSceneRevision ?? canonicalRevision;
        const result = await mutate({ baseRevision });
        canonicalRevision += 1;
        return result;
      },
    );
    mocks.createObject.mockImplementation(async () => ({
      committed_scene: { objects: [], revision: 3 },
      scene_revision: 3,
    }));
  });

  it("uses the current prepared revision for consecutive primitive creates", async () => {
    const sceneData = { objects: [], revision: 1 } as unknown as SceneResource;
    const selection = {
      kind: "builder.primitive" as const,
      label: "New cylinder",
      nodeId: "geometry:draft:cylinder",
      objectId: null,
      ref: null,
    };
    const draft = {
      ...buildBaselineFromScene(selection, sceneData, true),
      height: 50e-9,
      primitiveKind: "Cylinder" as const,
      radius: 40e-9,
    };
    const kernel = {
      api: {},
      authoringHistory: { getGeneration: () => 1 },
      commands: { getSessionScopeKey: () => "session=one" },
      resources: {},
      selection: { set: vi.fn() },
    };
    const objectEditSession = {
      beginSceneMutation: vi.fn(() => ({ id: "create" })),
      endSceneMutation: vi.fn(),
    };
    const apply = () =>
      applyGeometryDraftMutation({
        draft,
        kernel: kernel as never,
        selection: selection as never,
        sceneData,
        sceneSessionScopeKey: "session=one",
        getLatestSessionIdentity: () => null,
        resolveActiveScopeKey: () => "session=one",
        objectEditSession: objectEditSession as never,
        editIdentity: null,
        canonicalSessionDraft: null,
        createDraftSlugId: () => "cylinder",
        onSyncEditVersion: vi.fn(),
        onSetOwnCreatePending: vi.fn(),
        onCommittedSuccess: vi.fn(),
        onRevisionConflict: vi.fn(),
      });

    await expect(apply()).resolves.toBe(true);
    await expect(apply()).resolves.toBe(true);

    expect(mocks.createObject).toHaveBeenNthCalledWith(
      1,
      expect.anything(),
      expect.objectContaining({ base_revision: 2 }),
      { sessionScopeKey: "session=one" },
    );
    expect(mocks.createObject).toHaveBeenNthCalledWith(
      2,
      expect.anything(),
      expect.objectContaining({ base_revision: 3 }),
      { sessionScopeKey: "session=one" },
    );
    for (const [, , , , options] of mocks.runWithHistory.mock.calls) {
      expect(options).not.toHaveProperty("expectedSceneRevision");
    }
  });
});
