import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import { KernelContext } from "../KernelContext";
import { ControlRoomApiError } from "../api/ControlRoomApi";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import { installSimulationPreparationTestDom } from "../layout/simulationPreparationTestDom.test-support";
import { DiagnosticRecorderController } from "../performance/diagnostic-recorder/DiagnosticRecorderController";
import { errorRetryDelayMs } from "../realtime/communicationPolicy";
import type { KernelApi } from "../types";
import { ResourceInvalidationController } from "./ResourceInvalidationController";
import { resetSharedResourceRuntimeStoreForTests } from "./ResourceRuntimeStore";
import { sessionRequestScopeKey } from "./sessionResourceIdentity";
import { useStageRecoveryResource } from "./stageRecoveryResources";

vi.mock("./useSessionStatus", () => ({ useSessionStatusSelector: () => "run-a" }));

const identity = { sessionId: "a", sessionEpoch: "a:1", requestScopeEpoch: "api:2" };
const evidence = {
  session_id: identity.sessionId, session_epoch: identity.sessionEpoch,
  request_scope_epoch: identity.requestScopeEpoch, run_id: "run-a",
  notice: { message: "Armijo failure", catalog_revision: 4 },
};

function busy() {
  return new ControlRoomApiError("temporarily unavailable", 503, null, "stage_recovery_evidence_unavailable");
}

async function exercise(
  current: ReturnType<typeof vi.fn>,
  check: (render: (revision: string | null, enabled?: boolean) => Promise<void>,
          advance: (ms: number) => Promise<void>, text: () => string) => Promise<void>,
) {
  vi.useFakeTimers();
  const dom = installSimulationPreparationTestDom();
  const container = dom.document.createElement("div");
  dom.document.body.appendChild(container);
  const root = createRoot(container as unknown as Element);
  const bus = new EventBus<KernelEventMap>();
  const retry = vi.fn();
  const kernel = {
    api: { simulation: { stageRecovery: { current, retry } } }, bus,
    resources: new ResourceInvalidationController(bus),
    diagnosticRecorder: new DiagnosticRecorderController({ config: { enabled: false } }),
  } as unknown as KernelApi;
  function Harness({ revision, enabled }: { revision: string | null; enabled: boolean }) {
    const resource = useStageRecoveryResource(identity, enabled, revision);
    return <span>{resource.status}/{resource.data?.notice?.message}</span>;
  }
  const advance = async (ms: number) => {
    await act(async () => { await vi.advanceTimersByTimeAsync(ms); });
  };
  try {
    await check(async (revision, enabled = true) => {
      await act(async () => {
        root.render(<KernelContext.Provider value={kernel}>
          <Harness revision={revision} enabled={enabled} />
        </KernelContext.Provider>);
      });
      await advance(0);
    }, advance, () => container.textContent ?? "");
    expect(retry).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    resetSharedResourceRuntimeStoreForTests();
    dom.restore();
    vi.useRealTimers();
  }
}

describe("failure-scoped stage evidence", () => {
  it("reads again after typed 503 without a websocket event or a retry command", async () => {
    const current = vi.fn().mockRejectedValueOnce(busy()).mockResolvedValue(evidence);
    await exercise(current, async (render, advance, text) => {
      await render("failed-1");
      expect(text()).toContain("loading");
      await advance(errorRetryDelayMs());
      expect(text()).toContain("ready/Armijo failure");
      expect(current).toHaveBeenCalledTimes(2);
      for (const [options] of current.mock.calls) {
        expect(options.sessionScopeKey).toBe(sessionRequestScopeKey(identity));
      }
    });
  });

  it("keeps the existing temporary not-ready retry when evidence is still being published", async () => {
    const current = vi.fn()
      .mockRejectedValueOnce(new ControlRoomApiError("pending", 503, null, "not_ready"))
      .mockResolvedValue(evidence);
    await exercise(current, async (render, advance, text) => {
      await render("failed-1");
      await advance(errorRetryDelayMs());
      expect(current).toHaveBeenCalledTimes(2);
      expect(text()).toContain("ready/Armijo failure");
    });
  });

  it("stops at the current retry limit and rechecks on a later failed-stage publication", async () => {
    const current = vi.fn().mockRejectedValue(busy());
    await exercise(current, async (render, advance, text) => {
      await render("failed-1");
      await advance(31_000);
      expect(current).toHaveBeenCalledTimes(3);
      expect(text()).toContain("error");
      current.mockResolvedValue(evidence);
      await render("failed-2");
      await advance(errorRetryDelayMs());
      expect(text()).toContain("ready/Armijo failure");
      expect(current).toHaveBeenCalledTimes(4);
    });
  });

  it("replaces an early response on a new failure revision without polling unchanged stages", async () => {
    const current = vi.fn().mockResolvedValueOnce({ ...evidence, notice: null }).mockResolvedValue(evidence);
    await exercise(current, async (render, advance, text) => {
      await render("failed-1");
      await render("failed-1");
      await advance(31_000);
      expect(current).toHaveBeenCalledTimes(1);
      await render("failed-2");
      expect(current).toHaveBeenCalledTimes(2);
      expect(text()).toContain("ready/Armijo failure");
    });
  });

  it("retires the scheduled read when its scope goes away and skips stale conflicts", async () => {
    const current = vi.fn().mockRejectedValueOnce(busy())
      .mockRejectedValue(new ControlRoomApiError("stale", 409, null, "stage_recovery_stale"));
    await exercise(current, async (render, advance, text) => {
      await render("failed-1");
      await render(null, false);
      await advance(31_000);
      expect(current).toHaveBeenCalledTimes(1);
      await render("failed-2");
      await advance(31_000);
      expect(text()).toContain("error");
      expect(current).toHaveBeenCalledTimes(2);
    });
  });
});
