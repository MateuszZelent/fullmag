// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import { buildAddStudyPipelineSweepMergePatch } from "@/shared/domain/study/sweepLoopPipelinePatch";

import { ComputeEngineStatusChip } from "./ComputeEngineStatusChip";
import { createDefaultRemoteEnginePolicy, setStudyRouting } from "./computeEngineModel";

const active = vi.hoisted(() => ({ sessionId: "A", locked: [] as string[], stage: "", recovery: "" }));
const view = vi.hoisted(() => ({ enabled: true, scene: {} as Record<string, unknown> }));
vi.mock("@/kernel/remote/microLabModule", () => ({ useMicroLabEnabled: () => view.enabled }));
vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  useSceneResource: () => ({ data: view.scene }),
}));
vi.mock("@/kernel/runtime/useRuntimeContext", () => ({ useIsRemoteBackend: () => false }));
vi.mock("@/kernel/resources/useSessionStatus", () => ({ useSessionResourceIdentity: () => active }));
vi.mock("@/kernel/resources/useRemoteEngine", () => ({
  useRemoteEngine: () => {
    const policy = createDefaultRemoteEnginePolicy();
    const a = { ...setStudyRouting(policy, "pcss", "pcss_runner", [], "A"), runner_id: "r1" };
    return {
      policy, signedIn: true, runs: active.stage ? [{
        workspace_project_id: "A", runner_id: "r1", status: active.stage === "failed" ? "failed" : "running",
        recovery: active.recovery || undefined,
        current_stage_status: active.stage, completed_stages: 0, total_stages: 1,
      }] : [], reservations: [],
      state: { policy, session_policies: { A: a }, locked_sessions: active.locked },
    };
  },
}));

it("opens the local sweep without enabling MicroLab and stays hidden for ordinary studies", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const host = document.createElement("div");
  const root = createRoot(host);
  const onOpen = vi.fn();
  const refresh = () => act(async () => root.render(<ComputeEngineStatusChip onOpen={onOpen} />));
  try {
    view.enabled = false;
    await refresh();
    expect(host.querySelector("button")).toBeNull();
    const preset = buildAddStudyPipelineSweepMergePatch(14, { study: { stages: [] } }, "fmr");
    view.scene = { revision: 14, study: preset.request.merge_patch.study };
    await refresh();
    const button = host.querySelector<HTMLButtonElement>('[data-action="open-compute-engine"]');
    expect(button?.textContent).toContain("Local sweep");
    await act(async () => button!.click());
    expect(onOpen).toHaveBeenCalledTimes(1);
  } finally {
    view.enabled = true;
    view.scene = {};
    await act(async () => root.unmount());
  }
});

it("labels only the active study's runner and distinguishes a locked account", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const host = document.createElement("div");
  const root = createRoot(host);
  const refresh = () => act(async () => root.render(<ComputeEngineStatusChip onOpen={vi.fn()} />));
  try {
    await refresh();
    expect(host.textContent).toBe("MicroLab · Shared runner");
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
    active.stage = "failed";
    active.recovery = "resume_or_stop";
    await refresh();
    expect(host.textContent).toBe("Status unconfirmed");
    expect(host.querySelector("button")?.dataset.engineTone).toBe("warn");
    active.recovery = "confirm_stop";
    await refresh();
    expect(host.textContent).toBe("Stop unconfirmed");
    active.recovery = "";
    await refresh();
    expect(host.textContent).toBe("Run failed");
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
