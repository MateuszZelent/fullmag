import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { TextureAnalysisJobStatusResourceV2 } from "@/kernel/api/apiTypes";
import { KernelContext } from "@/kernel/KernelContext";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { DiagnosticRecorderController } from "@/kernel/performance/diagnostic-recorder/DiagnosticRecorderController";
import { RealtimeConnectionController } from "@/kernel/realtime/RealtimeConnectionController";
import { RealtimeInvalidationBridge } from "@/kernel/realtime/RealtimeInvalidationBridge";
import { ResourceInvalidationController } from "@/kernel/resources/ResourceInvalidationController";
import { resetSharedResourceRuntimeStoreForTests } from "@/kernel/resources/ResourceRuntimeStore";
import type { KernelApi } from "@/kernel/types";

import { TextureJobResourceMonitors } from "./TextureJobResourceMonitors";
import { TextureJobObserver } from "./textureJobObserver";

afterEach(() => {
  resetSharedResourceRuntimeStoreForTests();
  vi.useRealTimers();
});

describe("texture job resource monitor", () => {
  it("loads once, follows WS invalidations and refreshes once after reconnect without polling", async () => {
    vi.useFakeTimers();
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const bridge = new RealtimeInvalidationBridge(resources, {scheduleFlush: callback => {
      callback();
      return () => undefined;
    }});
    const connection = new RealtimeConnectionController();
    connection.update("connected");
    let status: TextureAnalysisJobStatusResourceV2 = {job_id:"job-1",operation:"track",status:"queued"};
    const getJob = vi.fn(async () => status);
    const kernel = {
      api:{resourceCacheScope:"test-client",analysis:{textures:{getJob}}},
      bus, resources, realtimeConnection:connection,
      diagnosticRecorder:new DiagnosticRecorderController({config:{enabled:false}}),
    } as unknown as KernelApi;
    const observer = new TextureJobObserver();
    const pending = observer.wait({job_id:"job-1",operation:"track",status:"queued"}, new AbortController().signal);
    const flush = async () => {
      await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    };
    try {
      await act(async () => {
        root.render(<KernelContext.Provider value={kernel}><TextureJobResourceMonitors observer={observer} /></KernelContext.Provider>);
      });
      await flush();
      expect(getJob).toHaveBeenCalledTimes(1);
      await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
      expect(getJob).toHaveBeenCalledTimes(1);

      status = {...status,status:"running"};
      await act(async () => {
        bridge.handleEvent({type:"resource.batch_changed",payload:{changes:[{
          resource:"analysis_texture_jobs",resource_id:"job-1",
          recommended_fetch:"/v2/analysis/textures/jobs/job-1",revision:2,
        }]}});
        await vi.advanceTimersByTimeAsync(0);
      });
      await flush();
      expect(getJob).toHaveBeenCalledTimes(2);
      expect(observer.getSnapshot()).toHaveLength(1);

      // The terminal notification was missed while the socket was disconnected.
      status = {...status,status:"completed",result_id:"result-1"};
      await act(async () => { connection.update("disconnected"); connection.update("connected"); });
      await flush();
      await expect(pending).resolves.toMatchObject({job_id:"job-1",result_id:"result-1"});
      expect(getJob).toHaveBeenCalledTimes(3);
      expect(observer.getSnapshot()).toHaveLength(0);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
