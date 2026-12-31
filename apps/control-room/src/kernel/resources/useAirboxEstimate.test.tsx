import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import { KernelContext } from "@/kernel/KernelContext";
import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { KernelApi } from "@/kernel/types";

import { useAirboxEstimate } from "./useAirboxEstimate";

describe("useAirboxEstimate", () => {
  let restoreDom: (() => void) | null = null;

  afterEach(() => {
    restoreDom?.();
    restoreDom = null;
  });

  it("resyncs authoritative scene revision and retries once cleanly on HTTP 409 (MO-8)", async () => {
    const dom = installSimulationPreparationTestDom();
    restoreDom = dom.restore;
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    const estimateAirbox = vi
      .fn()
      .mockRejectedValueOnce(
        new ControlRoomApiError(
          "Scene revision mismatch",
          409,
          null,
          "revision_mismatch",
        ),
      )
      .mockResolvedValueOnce({
        center_m: [0, 0, 0],
        padding_m: [80e-9, 80e-9, 80e-9],
        scene_revision: 11,
        size_m: [220e-9, 220e-9, 180e-9],
      });
    const fetchScene = vi.fn().mockResolvedValue({ revision: 11, objects: [] });

    let latestHook: ReturnType<typeof useAirboxEstimate> | null = null;
    function Harness({ revision }: { revision: number }) {
      const hook = useAirboxEstimate("session=s1&epoch=1", revision, false);
      latestHook = hook;
      return <div data-status={hook.state?.status ?? "idle"} />;
    }

    const kernel = {
      api: {
        meshing: { estimateAirbox },
        model: { scene: fetchScene },
      },
      resources: {
        getRevision: () => 9,
        invalidate: vi.fn(),
      },
    } as unknown as KernelApi;

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <Harness revision={9} />
          </KernelContext.Provider>,
        );
      });

      await act(async () => {
        await latestHook?.request();
      });

      expect(fetchScene).toHaveBeenCalledTimes(1);
      expect(estimateAirbox).toHaveBeenCalledTimes(2);
      expect(estimateAirbox.mock.calls[0]?.[0]).toMatchObject({
        expected_scene_revision: 9,
      });
      expect(estimateAirbox.mock.calls[1]?.[0]).toMatchObject({
        expected_scene_revision: 11,
      });
      expect(latestHook?.state?.status).toBe("ready");
      if (latestHook?.state?.status === "ready") {
        expect(latestHook.state.result.scene_revision).toBe(11);
      }

      // Remains visible after React catches up to revision 11
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <Harness revision={11} />
          </KernelContext.Provider>,
        );
      });
      expect(latestHook?.state?.status).toBe("ready");
    } finally {
      await act(async () => root.unmount());
    }
  });
});
