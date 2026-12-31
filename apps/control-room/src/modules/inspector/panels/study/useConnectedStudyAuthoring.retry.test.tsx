import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  MESHING_SHARED_DOMAIN_MANIFEST_PATH,
  MODEL_SCENE_PATH,
} from "@/kernel/api/apiPaths";
import type { SceneResource } from "@/kernel/api/apiTypes";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import { KernelContext } from "@/kernel/KernelContext";
import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { KernelApi } from "@/kernel/types";

import {
  createDefaultStudyStageDraft,
  withDefaultRelaxTimestepPolicy,
} from "../StudyStageAuthoringModel";
import { useKernelStudyAuthoring } from "./useConnectedStudyAuthoring";

const mocks = vi.hoisted(() => ({
  publishCommittedSceneResource: vi.fn(),
  sceneData: {
    objects: [],
    revision: 5,
    study: { backend: "fem", discretization: "fem", requested_device: "cpu", stages: [] },
  } as unknown as SceneResource,
  sceneStatus: "ready" as "ready" | "stale",
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/kernel/resources/geometryLifecycleResources")>();
  return {
    ...actual,
    invalidateFdmGridResources: vi.fn(),
    publishCommittedSceneResource: mocks.publishCommittedSceneResource,
    useSceneResource: () => ({
      data: mocks.sceneData,
      error: null,
      refetch: vi.fn(),
      status: mocks.sceneStatus,
    }),
  };
});

vi.mock("@/kernel/resources/useSessionStatus", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/kernel/resources/useSessionStatus")>();
  return {
    ...actual,
    useSessionResourceIdentity: () => ({
      requestScopeEpoch: "r1",
      sessionEpoch: "e1",
      sessionId: "sess-1",
    }),
    useSessionStatusSelector: (sel: (s: { data: unknown }) => unknown) =>
      sel({ data: { resources: { scene_revision: 7 } } }),
  };
});

vi.mock("@/kernel/resources/studyRuntimeResources", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/kernel/resources/studyRuntimeResources")>();
  const idle = { data: null, error: null, status: "idle" } as never;
  return {
    ...actual,
    shouldLoadRuntimeCurrentRun: () => false,
    shouldLoadRuntimeStageExecution: () => false,
    useCheckpointCatalogResource: () => idle,
    useCommandQueueResource: () => idle,
    useCurrentRunResource: () => idle,
    useSolverEnergyCurrentResource: () => idle,
    useSolverEnergyHistoryResource: () => idle,
    useSolverStatusResource: () => idle,
    useStageExecutionResource: () => idle,
  };
});

describe("useConnectedStudyAuthoring revision resync & commit publication (MO-8, MO-8b)", () => {
  let restoreDom: (() => void) | null = null;

  afterEach(() => {
    restoreDom?.();
    restoreDom = null;
    mocks.publishCommittedSceneResource.mockReset();
    mocks.sceneStatus = "ready";
  });

  it("picks highest scene revision, retries once on HTTP 409, and publishes committed_scene synchronously", async () => {
    const dom = installSimulationPreparationTestDom();
    restoreDom = dom.restore;
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    const committedScene = {
      objects: [],
      revision: 8,
      study: {
        discretization: "fem",
        stages: [{ id: "relax-1", kind: "relax" }],
      },
    } as unknown as SceneResource;

    const commitTransaction = vi
      .fn()
      .mockRejectedValueOnce(
        new ControlRoomApiError(
          "Revision mismatch",
          409,
          null,
          "revision_mismatch",
        ),
      )
      .mockResolvedValueOnce({
        committed_scene: committedScene,
        scene_revision: 8,
      });
    const fetchScene = vi.fn().mockResolvedValue({
      objects: [],
      revision: 7,
      study: { backend: "fem", discretization: "fem", requested_device: "cpu", stages: [] },
    });
    const invalidate = vi.fn();

    let hookRef: ReturnType<typeof useKernelStudyAuthoring> | null = null;
    function Harness() {
      const value = useKernelStudyAuthoring({
        kind: "study.stages",
        label: "Stages",
        nodeId: "model:study:stages",
        objectId: null,
        ref: null,
      });
      hookRef = value;
      return <div />;
    }

    const kernel = {
      api: {
        model: {
          commitTransaction,
          scene: fetchScene,
        },
      },
      commands: { execute: vi.fn() },
      resources: {
        getRevision: () => 7,
        invalidate,
        invalidatePrefix: vi.fn(),
        peek: (key: string) =>
          key === MODEL_SCENE_PATH
            ? {
                data: {
                  objects: [],
                  revision: 6,
                  study: { backend: "fem", discretization: "fem", requested_device: "cpu", stages: [] },
                },
              }
            : undefined,
      },
    } as unknown as KernelApi;

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <Harness />
          </KernelContext.Provider>,
        );
      });

      let saved = false;
      await act(async () => {
        saved = await hookRef!.commitStageDraftList([
          withDefaultRelaxTimestepPolicy(createDefaultStudyStageDraft("relax", 0)),
        ]);
      });

      expect(hookRef?.lastAuthoringError).toBeNull();
      expect(saved).toBe(true);
      // First attempt used peeked rev 6 (higher than stale React closure rev 5)
      expect(commitTransaction).toHaveBeenCalledTimes(2);
      expect(commitTransaction.mock.calls[0]?.[0]).toMatchObject({ base_revision: 6 });
      // After 409, fetched fresh rev 7 and retried cleanly
      expect(fetchScene).toHaveBeenCalledTimes(1);
      expect(commitTransaction.mock.calls[1]?.[0]).toMatchObject({ base_revision: 7 });
      // Synchronously published committed_scene at rev 8 so StudyStagesSpec never flashes Empty
      expect(mocks.publishCommittedSceneResource).toHaveBeenCalledWith(
        kernel.resources,
        expect.objectContaining({ revision: 8 }),
        8,
        undefined,
        false,
        expect.any(String),
      );
      expect(invalidate).toHaveBeenCalledWith(MODEL_SCENE_PATH, 8);
      expect(invalidate).toHaveBeenCalledWith(
        MESHING_SHARED_DOMAIN_MANIFEST_PATH,
        "study-scene:8",
      );
    } finally {
      await act(async () => root.unmount());
    }
  });
});
