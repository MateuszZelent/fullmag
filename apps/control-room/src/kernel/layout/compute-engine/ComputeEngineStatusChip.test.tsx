// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import { ComputeEngineStatusChip } from "./ComputeEngineStatusChip";
import { createDefaultRemoteEnginePolicy, setStudyRouting } from "./computeEngineModel";

const active = vi.hoisted(() => ({ sessionId: "A", locked: [] as string[], stage: "" }));
vi.mock("@/kernel/remote/microLabModule", () => ({ useMicroLabEnabled: () => true }));
vi.mock("@/kernel/runtime/useRuntimeContext", () => ({ useIsRemoteBackend: () => false }));
vi.mock("@/kernel/resources/useSessionStatus", () => ({ useSessionResourceIdentity: () => active }));
vi.mock("@/kernel/resources/useRemoteEngine", () => ({
  useRemoteEngine: () => {
    const policy = createDefaultRemoteEnginePolicy();
    const a = { ...setStudyRouting(policy, "pcss", "pcss_runner", [], "A"), runner_id: "r1" };
    return {
      policy, signedIn: true, runs: active.stage ? [{
        workspace_project_id: "A", runner_id: "r1", status: "running",
        current_stage_status: active.stage, completed_stages: 0, total_stages: 1,
      }] : [], reservations: [],
      state: { policy, session_policies: { A: a }, locked_sessions: active.locked },
    };
  },
}));

it("labels only the active study's runner and distinguishes a locked account", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const host = document.createElement("div");
  const root = createRoot(host);
  const refresh = () => act(async () => root.render(<ComputeEngineStatusChip onOpen={vi.fn()} />));
  try {
    await refresh();
    expect(host.textContent).toBe("PCSS · Shared runner");
    active.stage = "provisioning";
    await refresh();
    expect(host.textContent).toBe("Runner · Queued");
    active.stage = "syncing";
    await refresh();
    expect(host.textContent).toBe("Transferring files");
    active.stage = "running";
    await refresh();
    expect(host.textContent).toBe("Computing · 0/1");
    expect(host.querySelector("button")?.getAttribute("aria-label")).toBe("Compute Engine · Computing · 0/1");
    expect(host.querySelector('[aria-live="polite"]')?.textContent).toBe("Computing · 0/1");
    active.sessionId = "B";
    await refresh();
    expect(host.textContent).toMatch(/^Local/);
    active.locked = ["B"];
    await refresh();
    expect(host.querySelector("button")?.dataset.engineTone).toBe("warn");
  } finally {
    await act(async () => root.unmount());
  }
});
