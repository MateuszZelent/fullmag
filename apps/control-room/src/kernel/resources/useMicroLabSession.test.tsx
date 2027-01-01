// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ControlRoomApiError } from "../api/ControlRoomApi";
import type { MicroLabWorkspaceResource } from "../api/apiTypes";
import { microLabModule } from "../remote/microLabModule";
import { toastStore } from "@/shared/ui/toastStore";

import { MicroLabResume } from "./microLabResume";

import {
  useMicroLabWorkspace,
  useRestoreMicroLab,
  type MicroLabClient,
} from "./useMicroLabSession";

const handle = "deadbeef-1111-4000-8000-0123456789ab";
const token = "valid-microlab-cli-token-1234";

function makeWorkspace(overrides?: Partial<MicroLabWorkspaceResource>): MicroLabWorkspaceResource {
  return {
    sessions: [
      {
        id: 10,
        name: "Interactive FMR",
        status: "PENDING",
        project_id: 2,
        project_name: "Spintronics",
        slurm_job_id: "9001",
        partition: "proxima",
        num_cpus: 8,
        num_gpus: 1,
        memory_gb: 32,
        time_limit: "04:00:00",
      },
    ],
    tasks: [
      {
        id: 20,
        name: "B_ext sweep",
        mode: "headless",
        status: "RUNNING",
        project_id: 2,
        slurm_job_id: "9002",
        progress: 40,
      },
      {
        id: 21,
        name: "OOM simulation",
        mode: "headless",
        status: "RUNNING",
        project_id: 2,
        slurm_job_id: "9003",
        progress: 80,
      },
    ],
    tasks_available: true,
    ...overrides,
  };
}

function createClient() {
  const identity = () => ({
    user_id: 42,
    username: "marie",
    expires_at_ms: Date.now() + 3_600_000,
  });
  return {
    available: () => true,
    resumeTarget: (): string | null => "http://127.0.0.1:3241",
    device: vi.fn(async () => ({
      available: true,
      host_token_saved: true,
      can_resume: true,
    })),
    deviceLogin: vi.fn(async () => null),
    signIn: vi.fn(async () => ({ ...identity(), session_handle: handle, host_token_saved: true })),
    signOut: vi.fn(async () => undefined),
    check: vi.fn(async () => identity()),
    workspace: vi.fn(async (_h: string, _signal?: AbortSignal) => makeWorkspace()),
    queue: vi.fn(async () => ({
      operation: "catalog" as const,
      enabled: true,
      projects: [{ id: 2, name: "Spintronics" }],
      workers: [],
    })),
    chunk: vi.fn(),
  } satisfies MicroLabClient;
}

describe("useMicroLabSession resilience, pause, host token vault, and toast alerts", () => {
  let root: Root;
  let host: HTMLDivElement;
  let api: ReturnType<typeof createClient>;
  let latest!: ReturnType<typeof useMicroLabWorkspace>;

  function Probe({ restore = false }: { readonly restore?: boolean }) {
    if (restore) {
      // eslint-disable-next-line react-hooks/rules-of-hooks
      useRestoreMicroLab(api);
    }
    latest = useMicroLabWorkspace(api);
    return null;
  }

  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    toastStore.dismissAll();
    microLabModule.setEnabled(true);
    host = document.createElement("div");
    document.body.append(host);
    root = createRoot(host);
    api = createClient();
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    microLabModule.setEnabled(false);
    toastStore.dismissAll();
    host.remove();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("retains last known workloads across transient outages, backs off exponentially, and notifies on recovery", async () => {
    await act(async () => root.render(<Probe />));
    await act(async () => {
      await latest.signIn(token, { rememberOnHost: true });
    });

    expect(latest.workspace?.sessions).toHaveLength(1);
    expect(latest.connectionHealth).toBe("healthy");
    expect(latest.hostTokenSaved).toBe(true);

    // 1st transient outage: keeps rows, backs off 3s, no degraded toast yet
    api.workspace.mockRejectedValueOnce(
      new ControlRoomApiError("Upstream down", 503, null, "microlab_upstream_unavailable"),
    );
    await act(async () => {
      await latest.refresh();
    });
    expect(latest.workspace?.sessions).toHaveLength(1);
    expect(latest.connectionHealth).toBe("degraded");
    expect(latest.outageOrigin).toBe("microlab-upstream");
    expect(latest.consecutiveFailures).toBe(1);
    expect(toastStore.getSnapshot().items.some((t) => t.dedupeKey === "microlab-connection-degraded")).toBe(false);

    // 2nd transient outage triggered by 3s backoff timer: emits degraded warning toast, backs off 6s
    api.workspace.mockRejectedValueOnce(
      new ControlRoomApiError("Gateway down", 502, null, "API_UNAVAILABLE"),
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3_000);
    });
    expect(latest.workspace?.sessions).toHaveLength(1);
    expect(latest.consecutiveFailures).toBe(2);
    expect(latest.outageOrigin).toBe("local-api");
    expect(toastStore.getSnapshot().items.some((t) => t.dedupeKey === "microlab-connection-degraded")).toBe(true);

    // Recovery after 6s backoff: emits connection-restored toast and resets health
    api.workspace.mockResolvedValueOnce(makeWorkspace());
    await act(async () => {
      await vi.advanceTimersByTimeAsync(6_000);
    });
    expect(latest.connectionHealth).toBe("healthy");
    expect(latest.consecutiveFailures).toBe(0);
    expect(toastStore.getSnapshot().items.some((t) => t.dedupeKey === "microlab-connection-restored")).toBe(true);
  });

  it("suspends polling when paused and resumes cleanly on demand", async () => {
    await act(async () => root.render(<Probe />));
    await act(async () => {
      await latest.signIn(token);
    });
    const baselineCalls = api.workspace.mock.calls.length;

    await act(async () => {
      latest.setPaused(true);
    });
    expect(latest.paused).toBe(true);
    expect(latest.connectionHealth).toBe("paused");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(45_000);
    });
    expect(api.workspace).toHaveBeenCalledTimes(baselineCalls);

    await act(async () => {
      await latest.reconnectNow();
    });
    expect(latest.paused).toBe(false);
    expect(api.workspace).toHaveBeenCalledTimes(baselineCalls + 1);
  });

  it("shows a nonzero allocation exit even if the task status says COMPLETED", async () => {
    await act(async () => root.render(<Probe />));
    await act(async () => { await latest.signIn(token); });
    api.workspace.mockResolvedValueOnce(makeWorkspace({
      tasks: [],
      history_tasks: [{
        id: 20, name: "B_ext sweep", mode: "headless", project_id: 2,
        slurm_job_id: "9002", status: "COMPLETED", progress: 40, exit_code: 1,
      }],
    }));
    await act(async () => { await latest.refresh(); });
    const items = toastStore.getSnapshot().items;
    expect(items.some((item) => item.dedupeKey === "ml-done-task:20")).toBe(false);
    expect(items.some((item) => item.variant === "error" && item.title.includes("exit code 1"))).toBe(true);
  });

  it("fires toastStore notifications for Ready, Completed, and Failed workload transitions and focuses Inspector", async () => {
    await act(async () => root.render(<Probe />));
    await act(async () => {
      await latest.signIn(token);
    });
    // Baseline load should not fire workload transition toasts
    expect(toastStore.getSnapshot().items).toHaveLength(0);

    // Next refresh transitions session #10 -> RUNNING, task #20 -> COMPLETED, task #21 -> OUT_OF_MEMORY
    api.workspace.mockResolvedValueOnce(
      makeWorkspace({
        sessions: [
          {
            id: 10,
            name: "Interactive FMR",
            status: "RUNNING",
            project_id: 2,
            project_name: "Spintronics",
            slurm_job_id: "9001",
            partition: "proxima",
            num_cpus: 8,
            num_gpus: 1,
            memory_gb: 32,
            time_limit: "04:00:00",
          },
        ],
        tasks: [],
        history_tasks: [
          {
            id: 20,
            name: "B_ext sweep",
            mode: "headless",
            status: "COMPLETED",
            project_id: 2,
            slurm_job_id: "9002",
            progress: 100,
          },
          {
            id: 21,
            name: "OOM simulation",
            mode: "headless",
            status: "OUT_OF_MEMORY",
            project_id: 2,
            slurm_job_id: "9003",
            progress: 80,
            error_summary: "Slurm stepd: Detected 1 oom_kill event",
            error_details: "cudaMalloc failed: out of memory at step 412",
          },
        ],
      }),
    );

    await act(async () => {
      await latest.refresh();
    });

    const items = toastStore.getSnapshot().items;
    const readyToast = items.find((t) => t.dedupeKey === "ml-ready-session:10");
    const doneToast = items.find((t) => t.dedupeKey === "ml-done-task:20");
    const failToast = items.find((t) => t.dedupeKey === "ml-fail-task:21:OUT_OF_MEMORY");

    expect(readyToast?.variant).toBe("success");
    expect(doneToast?.variant).toBe("success");
    expect(failToast?.variant).toBe("error");
    expect(failToast?.durationMs).toBe(10_000);
    expect(failToast?.technical).toContain("cudaMalloc failed");

    await act(async () => {
      failToast?.action?.onClick();
    });
    expect(latest.inspectTarget).toMatchObject({
      workloadKey: "task:21",
      tab: "diagnostics",
    });
  });

  it("resumes on a StrictMode remount without waiting for the next profile poll", async () => {
    await act(async () => root.render(<StrictMode><Probe restore /></StrictMode>));
    expect(latest.device?.host_token_saved).toBe(true);
    expect(api.deviceLogin).toHaveBeenCalledTimes(1);
  });

  it("does not restore a saved local handle when shared auto sign-in is disabled", async () => {
    api.device.mockResolvedValue({
      available: true,
      host_token_saved: true,
      can_resume: true,
      preferences: {
        module_enabled: true,
        remember_on_host: true,
        auto_sign_in: false,
        profile_revision: "a".repeat(32),
      },
    });
    const forget = vi.spyOn(MicroLabResume.prototype, "forget").mockResolvedValue();
    await act(async () => root.render(<Probe restore />));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(latest.device?.preferences?.auto_sign_in).toBe(false);
    expect(api.check).not.toHaveBeenCalled();
    expect(api.deviceLogin).not.toHaveBeenCalled();
    expect(api.signOut).not.toHaveBeenCalled();
    expect(forget).toHaveBeenCalledWith(true);
  });

  it("silently ignores AbortError on deviceLogin and supports explicit host token resume and forget", async () => {
    api.deviceLogin.mockRejectedValueOnce(new DOMException("Aborted", "AbortError"));
    await act(async () => root.render(<Probe restore />));
    expect(latest.error).toBeNull();
    expect(latest.device?.host_token_saved).toBe(true);

    api.deviceLogin.mockResolvedValueOnce({
      user_id: 42,
      username: "marie",
      expires_at_ms: Date.now() + 3_600_000,
      session_handle: handle,
      host_token_saved: true,
    });
    await act(async () => {
      await latest.resumeWithHostToken();
    });
    expect(api.deviceLogin).toHaveBeenLastCalledWith({ explicit: true });
    expect(latest.account?.username).toBe("marie");

    api.device.mockClear();
    api.device.mockResolvedValueOnce({
      available: true,
      host_token_saved: false,
      can_resume: false,
    });
    await act(async () => {
      await latest.forgetHostToken();
    });
    expect(api.signOut).toHaveBeenCalledWith(handle, { forgetHost: true });
    expect(latest.account).toBeNull();
    expect(latest.hostTokenSaved).toBe(false);
    expect(api.device).toHaveBeenCalledTimes(1);
  });
});
