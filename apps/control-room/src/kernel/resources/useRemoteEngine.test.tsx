// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  createDefaultRemoteEnginePolicy,
  FALLBACK_STAGE_CATALOG,
} from "@/kernel/layout/compute-engine/computeEngineModel";
import { useRemoteEngine } from "./useRemoteEngine";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let microLabEnabledMock = false;
let sessionHandle: string | null = null;
const catalogMock = vi.fn();
const stateMock = vi.fn();
const updatePolicyMock = vi.fn();

const mockKernel = {
  api: {
    microLab: {
      remoteEngine: {
        catalog: catalogMock,
        state: stateMock,
        updatePolicy: updatePolicyMock,
      },
    },
  },
};

vi.mock("@/kernel/KernelContext", () => ({
  useKernel: () => mockKernel,
}));

vi.mock("@/kernel/remote/microLabModule", () => ({
  useMicroLabEnabled: () => microLabEnabledMock,
}));

vi.mock("@/kernel/resources/useMicroLabSession", () => ({
  getMicroLabSessionHandle: () => sessionHandle,
  useMicroLabSession: () => ({
    account: null,
    hostTokenSaved: false,
  }),
}));

function Probe({ label }: { readonly label: string }) {
  const engine = useRemoteEngine({ enabled: true, pollActive: true });
  return (
    <div data-testid={label}>
      {engine.policy.local_lane}:{engine.catalog.compute_stages.length}{engine.runs[0]?.runner_id}
    </div>
  );
}

describe("useRemoteEngine strict MicroLab opt-in", () => {
  let root: Root | null = null;
  let container: HTMLDivElement | null = null;

  afterEach(async () => {
    if (root) {
      await act(async () => {
        root?.unmount();
      });
      root = null;
    }
    container?.remove();
    container = null;
    vi.useRealTimers();
    sessionHandle = null;
    microLabEnabledMock = false;
    catalogMock.mockReset();
    stateMock.mockReset();
    updatePolicyMock.mockReset();
  });

  it("issues zero /v2/platform/microlab/remote-engine/* requests when MicroLab is disabled", async () => {
    microLabEnabledMock = false;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);

    await act(async () => {
      root?.render(<Probe label="chip" />);
    });

    expect(catalogMock).not.toHaveBeenCalled();
    expect(stateMock).not.toHaveBeenCalled();
    expect(container.textContent).toBe("auto:19");
  });

  it("fetches catalog and state once MicroLab opt-in is enabled", async () => {
    microLabEnabledMock = true;
    const defaultPolicy = {
      ...createDefaultRemoteEnginePolicy(FALLBACK_STAGE_CATALOG),
      local_lane: "fdm_gpu" as const,
    };
    catalogMock.mockResolvedValue(FALLBACK_STAGE_CATALOG);
    stateMock.mockResolvedValue({
      schema_version: "fullmag.remote_engine_state.v1",
      policy: defaultPolicy,
      reservations: [],
      runs: [],
      cache_stats: { entries: 0, total_bytes: 0, hit_count: 0, saved_bytes: 0 },
      auth_preflight: { signed_in: false, host_token_saved: false, multi_day_safe: false },
      canonical_python_snippet: "",
    });

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);

    await act(async () => {
      root?.render(<Probe label="chip" />);
    });

    expect(catalogMock).toHaveBeenCalledTimes(1);
    expect(stateMock).toHaveBeenCalledTimes(1);
    expect(container.textContent).toBe("fdm_gpu:19");
  });

  it("rechecks a locked runner with a live local session and stops after two attempts", async () => {
    vi.useFakeTimers();
    microLabEnabledMock = true;
    sessionHandle = "session-a";
    const state = {
      policy: createDefaultRemoteEnginePolicy(FALLBACK_STAGE_CATALOG),
      auth_preflight: { signed_in: false }, locked_sessions: ["study"], reservations: [], runs: [],
    };
    stateMock.mockResolvedValue(state);
    container = document.createElement("div");
    root = createRoot(container);
    await act(async () => root?.render(<Probe label="chip" />));
    await act(async () => { await vi.advanceTimersByTimeAsync(90_000); });
    expect(stateMock).toHaveBeenCalledTimes(3);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("shares the two automatic account checks between the header and the open dialog", async () => {
    vi.useFakeTimers();
    microLabEnabledMock = true;
    sessionHandle = "locked-session";
    stateMock.mockResolvedValue({
      policy: createDefaultRemoteEnginePolicy(FALLBACK_STAGE_CATALOG),
      auth_preflight: { signed_in: false }, locked_sessions: ["study"], reservations: [], runs: [],
    });
    container = document.createElement("div");
    root = createRoot(container);
    await act(async () => root?.render(<><Probe label="chip" /><Probe label="dialog" /></>));
    stateMock.mockClear();
    await act(async () => { await vi.advanceTimersByTimeAsync(15_000); });
    expect(stateMock).toHaveBeenCalledTimes(1);
    await act(async () => root?.render(<Probe label="chip" />));
    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
    expect(stateMock).toHaveBeenCalledTimes(2);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("keeps a shared status read alive until its last subscriber leaves", async () => {
    vi.useFakeTimers();
    microLabEnabledMock = true;
    sessionHandle = "shared-session";
    stateMock.mockResolvedValue({
      policy: createDefaultRemoteEnginePolicy(FALLBACK_STAGE_CATALOG),
      auth_preflight: { signed_in: true }, reservations: [],
      runs: [{ runner_id: "runner", status: "running", current_stage_status: "running" }],
    });
    container = document.createElement("div");
    root = createRoot(container);
    await act(async () => root?.render(<><Probe key="chip" label="chip" /><Probe key="dialog" label="dialog" /></>));
    stateMock.mockClear().mockImplementation(() => new Promise(() => {}));
    await act(async () => { await vi.advanceTimersByTimeAsync(12_000); });
    expect(stateMock).toHaveBeenCalledTimes(1);
    const signal = stateMock.mock.calls[0][1] as AbortSignal;
    await act(async () => root?.render(<><Probe key="dialog" label="dialog" /></>));
    await act(async () => { await vi.advanceTimersByTimeAsync(24_000); });
    expect(stateMock).toHaveBeenCalledTimes(1);
    expect(signal.aborted).toBe(false);
    await act(async () => root?.unmount());
    root = null;
    expect(signal.aborted).toBe(true);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("resumes polling after one anonymous state and drops the task on sign out", async () => {
    vi.useFakeTimers();
    microLabEnabledMock = true;
    sessionHandle = "session-b";
    const running = {
      policy: createDefaultRemoteEnginePolicy(FALLBACK_STAGE_CATALOG),
      auth_preflight: { signed_in: true }, reservations: [],
      runs: [{ runner_id: "runner", status: "running", current_stage_status: "running" }],
    };
    const locked = { ...running, auth_preflight: { signed_in: false }, locked_sessions: ["study"], runs: [] };
    stateMock.mockResolvedValueOnce(running).mockResolvedValueOnce(locked).mockResolvedValue(running);
    container = document.createElement("div");
    root = createRoot(container);
    await act(async () => root?.render(<Probe label="chip" />));
    await act(async () => { await vi.advanceTimersByTimeAsync(12_000); });
    expect(stateMock).toHaveBeenCalledTimes(2);
    expect(container.textContent).not.toContain("runner");
    await act(async () => { await vi.advanceTimersByTimeAsync(15_000); });
    expect(container.textContent).toContain("runner");
    await act(async () => { await vi.advanceTimersByTimeAsync(12_000); });
    expect(stateMock).toHaveBeenCalledTimes(4);
    sessionHandle = null;
    stateMock.mockResolvedValue(locked);
    await act(async () => root?.render(<Probe label="chip" />));
    await act(async () => { await vi.advanceTimersByTimeAsync(90_000); });
    expect(container.textContent).not.toContain("runner");
    expect(stateMock).toHaveBeenCalledTimes(5);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("avoids overlapping polls and aborts a pending request when the chip unmounts", async () => {
    vi.useFakeTimers();
    microLabEnabledMock = true;
    const initial = {
      policy: createDefaultRemoteEnginePolicy(FALLBACK_STAGE_CATALOG),
      auth_preflight: {},
      reservations: [],
      runs: [{ status: "running" }],
    };
    catalogMock.mockResolvedValue(FALLBACK_STAGE_CATALOG);
    stateMock.mockResolvedValueOnce(initial).mockImplementation(() => new Promise(() => {}));
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => root?.render(<Probe label="chip" />));
    await act(async () => { await vi.advanceTimersByTimeAsync(14_000); });
    expect(stateMock).toHaveBeenCalledTimes(2);
    const signal = stateMock.mock.calls[1][1] as AbortSignal;
    expect(signal.aborted).toBe(false);
    await act(async () => { root?.unmount(); });
    root = null;
    expect(signal.aborted).toBe(true);
    expect(vi.getTimerCount()).toBe(0);
  });
});
