import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import {
  notifyMeshTopologyRendered,
  resetMeshTopologyRenderedConfirmations,
} from "@/modules/viewport-3d/Viewport3DModule.model";

const mocks = vi.hoisted(() => ({
  activeBuild: { data: { active_build: null, published_resources: { mesh_revision: 42 } }, status: "ready" as const },
  commandQueue: { data: { commands: [] as Array<Record<string, unknown>> }, status: "ready" as const },
  execute: vi.fn(async () => ({ status: "completed" as const })),
  latestBuild: {
    data: { last_success: { element_count: 5432, source_scene_revision: 9 } },
    status: "ready" as const,
  },
  sessionId: "sess-hydration",
}));

const busHolder = vi.hoisted(() => ({
  bus: null as EventBus<KernelEventMap> | null,
}));

vi.mock("@/kernel/KernelContext", () => ({
  useKernel: () => ({
    bus: busHolder.bus!,
    commands: {
      execute: mocks.execute,
      getSessionScopeKey: () => `session=${mocks.sessionId}&epoch=1`,
    },
  }),
}));

vi.mock("@/kernel/resources/useSessionStatus", () => ({
  SESSION_STATUS_RESOURCE_KEY: "/v2/sessions/current/status",
  useSessionResourceIdentity: () => ({
    requestScopeEpoch: "1",
    sessionEpoch: "1",
    sessionId: mocks.sessionId,
  }),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  useMeshBuildCurrent: () => mocks.activeBuild,
  useMeshBuildHistoryResource: () => ({ data: { history: [] }, status: "ready" }),
  useMeshBuildLatestSuccessful: () => mocks.latestBuild,
  useMeshSharedDomainManifestResource: () => ({ data: { revision: 42 }, status: "ready" }),
}));

vi.mock("@/kernel/resources/studyRuntimeResources", () => ({
  useCommandQueueResource: () => mocks.commandQueue,
  useEngineLogResource: () => ({ data: { entries: [], total: 0 }, status: "ready" }),
}));

import { MeshJobsPanel } from "./MeshJobsPanel";

describe("MeshJobsPanel sticky hydration & command queue cancel", () => {
  beforeEach(() => {
    busHolder.bus = new EventBus<KernelEventMap>();
    resetMeshTopologyRenderedConfirmations();
    mocks.execute.mockClear();
    mocks.commandQueue = { data: { commands: [] }, status: "ready" };
  });

  afterEach(() => {
    resetMeshTopologyRenderedConfirmations();
  });

  it("hydrates sticky viewport confirmation recorded before mount and wires Cancel build from command queue", async () => {
    notifyMeshTopologyRendered({
      bus: busHolder.bus!,
      lastRevision: { current: null },
      meshRevision: 42,
      rendererId: "viewport-3d-main",
      sessionId: mocks.sessionId,
    });

    mocks.commandQueue = {
      data: {
        commands: [
          { command_id: "cmd-mesh-42", kind: "mesh_build", seq: 4, status: "running" },
        ],
      },
      status: "ready",
    };

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(<MeshJobsPanel />);
      });

      expect(container.textContent).toContain("42 via viewport-3d-main");
      expect(container.textContent).not.toContain("not visible");
      expect(container.textContent).toContain("5432");
      expect(container.textContent).not.toContain("No active mesh build");

      const cancelBtn = Array.from(container.querySelectorAll("button")).find((btn) =>
        btn.textContent?.includes("Cancel build"),
      );
      expect(cancelBtn).toBeTruthy();
      await act(async () => {
        cancelBtn!.click();
      });
      expect(mocks.execute).toHaveBeenCalledWith(
        "mesh.cancel-build",
        expect.objectContaining({
          sessionScopeKey: "session=sess-hydration&epoch=1&request_scope_epoch=1",
          sourceDetail: "operations.mesh-builds",
        }),
      );
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
