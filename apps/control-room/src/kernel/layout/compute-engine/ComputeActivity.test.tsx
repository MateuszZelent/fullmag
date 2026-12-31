// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import type { HybridRunSummary } from "@/kernel/api/apiTypes";

import { ComputeActivity } from "./ComputeActivity";

vi.mock("@/kernel/KernelContext", () => ({ useKernel: () => ({ api: {} }) }));

it("shows only available actions when a shared run ends or needs confirmation", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const host = document.createElement("div");
  const root = createRoot(host);
  const engine = { sessionHandle: null, busyAction: null, controlRun: vi.fn() };
  const failed: HybridRunSummary = {
    run_id: "one", runner_id: "runner", name: "Study", status: "failed",
    transfer_mode: "smart_sync", total_stages: 1, completed_stages: 0, failed_stages: 1,
    created_at_ms: 10, updated_at_ms: 20, output_directory: "output",
  };
  async function actions(patch: Partial<HybridRunSummary>) {
    await act(async () => root.render(<ComputeActivity engine={engine} run={{ ...failed, ...patch }} />));
    return Array.from(host.querySelectorAll("button"), button => button.textContent);
  }
  try {
    expect(await actions({})).toEqual([]);
    expect(await actions({ recovery: "resume_or_stop" })).toEqual(["Resume", "Stop"]);
    expect(host.textContent).toContain("retrieve its results");
    expect(await actions({ recovery: "confirm_stop" })).toEqual(["Retry stop"]);
    expect(host.textContent).not.toContain("Resume");
    expect(await actions({ status: "running" })).toEqual(["Stop"]);
    expect(await actions({ runner_id: undefined })).toEqual(["Resume", "Stop"]);
    expect(engine.controlRun).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
  }
});
