// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ControlRoomApiError } from "../api/ControlRoomApi";
import type { RunnerList, RunnerReceipt, RunnerReserve } from "../api/microLabRunners";
import {
  readPendingRunnerReservation,
  writePendingRunnerReservation,
} from "../api/microLabRunners";
import { useMicroLabRunners, type MicroLabRunnerApi, type UseMicroLabRunnersResult } from "./useMicroLabRunners";

vi.mock("../remote/microLabModule", () => ({ useMicroLabEnabled: () => true }));
vi.mock("./useMicroLabSession", () => ({
  getMicroLabSessionHandle: (client?: { readonly handle?: string }) => client?.handle ?? "test-session-handle",
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const userId = 21;
const firstRequest: Omit<RunnerReserve, "request_id"> = {
  project_id: 17,
  partition: "standard",
  name: "overnight runner",
  num_cpus: 10,
  memory_gb: 24,
  time_limit: "04:00:00",
  idle_seconds: 1800,
  expected_release: "5024469635cc-23e0d22e34717700d49f",
  expected_sif_sha256: "cd8cda6cdcec029d071a920cfb0a3dc2dc2f82b436e251a7308f20ce9208c168",
};

function emptyList(): RunnerList {
  return { protocol: 2, items: [], before: null };
}

function makeApi() {
  const list = vi.fn<MicroLabRunnerApi["list"]>(async () => emptyList());
  const readiness = vi.fn<MicroLabRunnerApi["readiness"]>(async () => ({
    protocol: 2,
    project_id: 17,
    partition: "standard",
    can_reserve: true,
    existing_runner_id: null,
    reasons: [],
    lanes: ["fdm:strict"],
  }));
  const reserve = vi.fn<MicroLabRunnerApi["reserve"]>(async () => ({ runner_id: "runner-17", task_id: 8031 }));
  return {
    list,
    readiness,
    reserve,
    detail: vi.fn(),
    log: vi.fn(),
    control: vi.fn(),
  } satisfies MicroLabRunnerApi;
}

describe("useMicroLabRunners reservation recovery", () => {
  let host: HTMLDivElement;
  let root: Root;
  let latest!: UseMicroLabRunnersResult;
  let api: ReturnType<typeof makeApi>;
  let client: unknown;

  function Probe() {
    latest = useMicroLabRunners(client as never, true, userId);
    return <span>{latest.pendingReservation?.request.request_id ?? "none"}</span>;
  }

  beforeEach(() => {
    window.localStorage.removeItem(`fullmag:microlab:runner-reservation:${userId}`);
    host = document.createElement("div");
    document.body.append(host);
    root = createRoot(host);
    api = makeApi();
    client = { runners: api };
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
    window.localStorage.removeItem(`fullmag:microlab:runner-reservation:${userId}`);
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("accepts only matching personal readiness and retries the same null-project reservation", async () => {
    api.readiness.mockResolvedValueOnce({
      protocol: 2, project_id: null, partition: "standard", can_reserve: true,
      existing_runner_id: null, reasons: [], lanes: ["fdm:double"],
      release: firstRequest.expected_release, sif_sha256: firstRequest.expected_sif_sha256,
    });
    await act(async () => root.render(<Probe />));
    await act(async () => { await latest.checkReadiness(null, "standard"); });
    expect(api.readiness).toHaveBeenCalledWith("test-session-handle", null, "standard", undefined);
    expect(latest.readiness?.project_id).toBeNull();
    await act(async () => { await latest.checkReadiness(null, "standard"); });
    expect(latest.error).toContain("incompatible");
    api.reserve.mockRejectedValueOnce(new Error("network interrupted"));
    await act(async () => { await latest.reserve({ ...firstRequest, project_id: null }); });
    const saved = readPendingRunnerReservation(userId)?.request;
    expect(saved?.project_id).toBeNull();
    await act(async () => { await latest.retryPendingReservation(); });
    expect(api.reserve.mock.calls[0]?.[1]).toEqual(saved);
    expect(api.reserve.mock.calls[1]?.[1]).toEqual(saved);
    expect(readPendingRunnerReservation(userId)).toBeNull();
  });

  it("waits for a cold SIF verification without ever sending a reservation", async () => {
    vi.useFakeTimers();
    try {
      api.readiness.mockResolvedValueOnce({
        protocol: 2, project_id: 17, partition: "standard", can_reserve: false,
        reasons: ["RUNNER_IMAGE_VERIFYING"], lanes: [], existing_runner_id: null,
      });
      await act(async () => root.render(<Probe />));
      let request!: ReturnType<UseMicroLabRunnersResult["checkReadiness"]>;
      await act(async () => { request = latest.checkReadiness(17, "standard", new AbortController().signal); });
      expect(api.readiness).toHaveBeenCalledOnce();
      expect(latest.readiness?.reasons).toEqual(["RUNNER_IMAGE_VERIFYING"]);
      await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
      expect(api.readiness).toHaveBeenCalledTimes(2);
      expect((await request)?.can_reserve).toBe(true);
      expect(latest.readiness?.can_reserve).toBe(true);
      expect(api.reserve).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("stops a pending image check on cancellation and never polls a rejected profile", async () => {
    vi.useFakeTimers();
    try {
      const controller = new AbortController();
      const pending = {
        protocol: 2 as const, project_id: 17, partition: "standard" as const, can_reserve: false,
        reasons: ["RUNNER_IMAGE_VERIFYING"], lanes: [], existing_runner_id: null,
      };
      api.readiness.mockResolvedValueOnce(pending).mockResolvedValueOnce({
        ...pending, reasons: ["RUNNER_IMAGE_VERIFYING", "RUNNER_PROFILE_IN_USE"],
      });
      await act(async () => root.render(<Probe />));
      let request!: ReturnType<UseMicroLabRunnersResult["checkReadiness"]>;
      await act(async () => { request = latest.checkReadiness(17, "standard", controller.signal); });
      controller.abort();
      await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
      expect(await request).toBeNull();
      expect(api.readiness).toHaveBeenCalledOnce();
      await act(async () => { await latest.checkReadiness(17, "standard", new AbortController().signal); });
      await act(async () => { await vi.advanceTimersByTimeAsync(20_000); });
      expect(api.readiness).toHaveBeenCalledTimes(2);
      expect(api.reserve).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("restores an uncertain reservation without auto-submitting it", async () => {
    const saved = { ...firstRequest, request_id: "8f9e84fb-5b16-4b33-88cc-b87bbf5ef1ce" };
    writePendingRunnerReservation(userId, saved);
    await act(async () => root.render(<Probe />));

    expect(api.list).toHaveBeenCalledTimes(1);
    expect(api.reserve).not.toHaveBeenCalled();
    expect(host.textContent).toBe(saved.request_id);

    await act(async () => { await latest.retryPendingReservation(); });
    expect(api.reserve).toHaveBeenCalledOnce();
    expect(api.reserve.mock.calls[0]?.[1]).toEqual(saved);
    expect(readPendingRunnerReservation(userId)).toBeNull();
  });

  it("persists the generated UUID before sending and retains it after an uncertain failure", async () => {
    vi.stubGlobal("crypto", { randomUUID: () => "f94e6bb2-31cb-4d33-8eac-a4e0a7e6be61" });
    api.reserve.mockImplementationOnce(async (_handle, request) => {
      expect(readPendingRunnerReservation(userId)?.request).toEqual(request);
      throw new Error("connection closed after request");
    });
    await act(async () => root.render(<Probe />));

    await act(async () => { await latest.reserve(firstRequest); });
    const pending = readPendingRunnerReservation(userId);
    expect(pending?.request.request_id).toBe("f94e6bb2-31cb-4d33-8eac-a4e0a7e6be61");
    expect(api.reserve).toHaveBeenCalledOnce();
    expect(latest.error).toContain("may still be pending");

    await act(async () => { await latest.reserve({ ...firstRequest, name: "another runner" }); });
    expect(api.reserve).toHaveBeenCalledOnce();
    expect(readPendingRunnerReservation(userId)).toEqual(pending);

    await act(async () => { await latest.retryPendingReservation(); });
    expect(api.reserve).toHaveBeenCalledTimes(2);
    expect(api.reserve.mock.calls[1]?.[1]).toEqual(pending?.request);
    expect(readPendingRunnerReservation(userId)).toBeNull();
  });

  it("validates and sends the expected Shared Engine pin on a new reservation", async () => {
    vi.stubGlobal("crypto", { randomUUID: () => "46cc643e-b1a7-45fd-b7b3-2416a9c588b4" });
    await act(async () => root.render(<Probe />));

    await act(async () => { await latest.reserve(firstRequest); });

    expect(api.reserve).toHaveBeenCalledOnce();
    expect(api.reserve.mock.calls[0]?.[1]).toMatchObject({
      expected_release: firstRequest.expected_release,
      expected_sif_sha256: firstRequest.expected_sif_sha256,
    });
    expect(readPendingRunnerReservation(userId)).toBeNull();
  });

  it.each([400, 403, 422])("allows correcting a rejected request after HTTP %i", async status => {
    vi.stubGlobal("crypto", { randomUUID: () => "f94e6bb2-31cb-4d33-8eac-a4e0a7e6be61" });
    api.reserve.mockRejectedValueOnce(new ControlRoomApiError("Project not available", status));
    await act(async () => root.render(<Probe />));
    await act(async () => { await latest.reserve(firstRequest); });
    expect(readPendingRunnerReservation(userId)).toBeNull();
    expect(latest.error).toContain("Project not available");
    expect(latest.error).not.toContain("pending");
    await act(async () => { await latest.reserve({ ...firstRequest, project_id: 29 }); });
    expect(api.reserve).toHaveBeenCalledTimes(2);
  });

  it.each([400, 403, 422])("preserves an unconfirmed legacy replay after HTTP %i", async status => {
    const { expected_release: _release, expected_sif_sha256: _digest, ...legacyBody } = firstRequest;
    const saved = { ...legacyBody, request_id: "8f9e84fb-5b16-4b33-88cc-b87bbf5ef1ce" };
    writePendingRunnerReservation(userId, saved);
    api.reserve.mockRejectedValueOnce(new ControlRoomApiError("Legacy server rejected this payload", status));
    await act(async () => root.render(<Probe />));

    await act(async () => { await latest.retryPendingReservation(); });

    expect(api.reserve).toHaveBeenCalledOnce();
    expect(api.reserve.mock.calls[0]?.[1]).toEqual(saved);
    expect(readPendingRunnerReservation(userId)?.request).toEqual(saved);
    expect(latest.error).toContain("may still be pending");
    await act(async () => { await latest.reserve(firstRequest); });
    expect(api.reserve).toHaveBeenCalledOnce();
    expect(readPendingRunnerReservation(userId)?.request).toEqual(saved);
  });

  it("requires a complete current image identity before creating a new reservation", async () => {
    await act(async () => root.render(<Probe />));
    const { expected_release: _release, expected_sif_sha256: _digest, ...withoutImage } = firstRequest;
    await act(async () => { await latest.reserve(withoutImage); });
    expect(api.reserve).not.toHaveBeenCalled();
    expect(latest.error).toContain("release and SIF SHA-256");
  });

  it.each([
    { num_cpus: 9, memory_gb: 24 },
    { num_cpus: 10, memory_gb: 23 },
  ])("rejects a new shared runner below the PCSS resource minimum %#", async resources => {
    await act(async () => root.render(<Probe />));
    await act(async () => { await latest.reserve({ ...firstRequest, ...resources }); });
    expect(api.reserve).not.toHaveBeenCalled();
    expect(readPendingRunnerReservation(userId)).toBeNull();
    expect(latest.error).toContain("10 CPU cores and 24 GB RAM");
  });

  it("clears only a release-changed pending request and requires a fresh check", async () => {
    vi.stubGlobal("crypto", { randomUUID: () => "f94e6bb2-31cb-4d33-8eac-a4e0a7e6be61" });
    api.reserve.mockRejectedValueOnce(new ControlRoomApiError(
      "RUNNER_RELEASE_CHANGED", 409, null, "RUNNER_RELEASE_CHANGED",
    ));
    await act(async () => root.render(<Probe />));
    await act(async () => { await latest.reserve(firstRequest); });
    expect(api.reserve).toHaveBeenCalledOnce();
    expect(readPendingRunnerReservation(userId)).toBeNull();
    expect(latest.readiness).toBeNull();
    expect(latest.error).toContain("changed after this availability check");
    await act(async () => { await latest.retryPendingReservation(); });
    expect(api.reserve).toHaveBeenCalledOnce();
    const refreshedRelease = "5024469635cd-23e0d22e34717700d49f";
    api.readiness.mockResolvedValueOnce({
      protocol: 2, project_id: 17, partition: "standard", can_reserve: true,
      existing_runner_id: null, reasons: [], lanes: ["fdm:strict"],
      release: refreshedRelease, sif_sha256: firstRequest.expected_sif_sha256,
    });
    await act(async () => { await latest.checkReadiness(17, "standard"); });
    expect(latest.readiness?.release).toBe(refreshedRelease);
    await act(async () => { await latest.reserve({
      ...firstRequest,
      expected_release: refreshedRelease,
      expected_sif_sha256: firstRequest.expected_sif_sha256,
    }); });
    expect(api.reserve).toHaveBeenCalledTimes(2);
    expect(api.reserve.mock.calls[1]?.[1]).toMatchObject({
      expected_release: refreshedRelease,
      expected_sif_sha256: firstRequest.expected_sif_sha256,
    });
  });

  it("unlocks a legacy uncertain replay only after MicroLab confirms it never existed", async () => {
    const { expected_release: _release, expected_sif_sha256: _digest, ...legacyRequest } = firstRequest;
    const saved = { ...legacyRequest, request_id: "f94e6bb2-31cb-4d33-8eac-a4e0a7e6be61" };
    writePendingRunnerReservation(userId, saved);
    api.reserve.mockRejectedValueOnce(new ControlRoomApiError(
      "RUNNER_REPLAY_NOT_FOUND", 409, null, "RUNNER_REPLAY_NOT_FOUND",
    ));
    await act(async () => root.render(<Probe />));
    expect(latest.pendingReservation?.request).toEqual(saved);
    await act(async () => { await latest.retryPendingReservation(); });
    expect(api.reserve).toHaveBeenCalledOnce();
    expect(api.reserve.mock.calls[0]?.[1]).toEqual(saved);
    expect(readPendingRunnerReservation(userId)).toBeNull();
    expect(latest.readiness).toBeNull();
    expect(latest.error).toContain("no matching reservation");
    await act(async () => { await latest.retryPendingReservation(); });
    expect(api.reserve).toHaveBeenCalledOnce();
  });

  it("preserves the original request when the gateway cannot confirm acceptance", async () => {
    vi.stubGlobal("crypto", { randomUUID: () => "f94e6bb2-31cb-4d33-8eac-a4e0a7e6be61" });
    api.reserve.mockRejectedValueOnce(new ControlRoomApiError("Unavailable", 503));
    await act(async () => root.render(<Probe />));
    await act(async () => { await latest.reserve(firstRequest); });
    expect(latest.pendingReservation?.request.project_id).toBe(firstRequest.project_id);
    await act(async () => { await latest.reserve({ ...firstRequest, project_id: 29 }); });
    expect(api.reserve).toHaveBeenCalledOnce();
  });

  it("sends only one request when the reserve action is invoked twice quickly", async () => {
    vi.stubGlobal("crypto", { randomUUID: () => "46cc643e-b1a7-45fd-b7b3-2416a9c588b4" });
    let resolveReservation!: (value: RunnerReceipt) => void;
    api.reserve.mockImplementationOnce(() => new Promise<RunnerReceipt>(resolve => { resolveReservation = resolve; }));
    await act(async () => root.render(<Probe />));

    await act(async () => {
      const first = latest.reserve(firstRequest);
      const duplicate = latest.reserve(firstRequest);
      expect(api.reserve).toHaveBeenCalledOnce();
      resolveReservation({ runner_id: "runner-17", task_id: 8031 });
      await Promise.all([first, duplicate]);
    });

    expect(api.reserve.mock.calls[0]?.[1].request_id).toBe("46cc643e-b1a7-45fd-b7b3-2416a9c588b4");
    expect(api.reserve).toHaveBeenCalledOnce();
  });

  it("can select an older active runner behind a full page of ended allocations", async () => {
    const row = (task_id: number, state: string) => ({
      task_id, state, task_status: state === "closed" ? "COMPLETED" : "RUNNING",
      runner_id: "r-" + task_id,
    }) as RunnerList["items"][number];
    const page = (task: number, before: number | null): RunnerList =>
      ({ items: [row(task, task === 7 ? "ready" : "closed")], protocol: 2, before });
    api.list.mockImplementation(async (_handle, before) => before ? page(7, null) : page(9, 9));
    await act(async () => root.render(<Probe />));
    expect(latest.hasOlderRunners).toBe(true);
    await act(async () => { await latest.loadOlderRunners(); });
    expect(latest.items.map(x => x.task_id)).toEqual([9, 7]);
    expect(latest.hasOlderRunners).toBe(false);
    await act(async () => { await latest.refresh(); });
    expect(latest.items.map(x => x.task_id)).toEqual([9, 7]);
    api.list.mockResolvedValue(page(9, null));
    await act(async () => { await latest.refresh(); });
    expect(latest.items.map(x => x.task_id)).toEqual([9]);
  });

  it("refreshes all visible pages and drops detached sessions from the queue", async () => {
    const page = (execution: string, state: string, next: number | null, attached = true) => ({
      runner_id: "r", next_offset: next,
      bindings: attached ? [{ binding_id: "b" }] : [],
      steps: [{ execution_id: execution, state }],
    });
    api.detail.mockResolvedValueOnce(page("s1", "ready", 1))
      .mockResolvedValueOnce(page("s2", "ready", null))
      .mockResolvedValueOnce(page("s2", "running", 1, false))
      .mockResolvedValueOnce(page("s1", "completed", null, false));
    await act(async () => root.render(<Probe />));
    await act(async () => { await latest.loadDetail("r"); });
    await act(async () => { await latest.loadDetail("r", 1); });
    expect(latest.details.r?.steps).toHaveLength(2);
    await act(async () => { await latest.loadDetail("r"); });
    expect(latest.details.r?.bindings).toEqual([]);
    expect(latest.details.r?.steps.map(s => [s.execution_id, s.state]))
      .toEqual([["s2", "running"], ["s1", "completed"]]);
    expect(latest.details.r?.next_offset).toBeNull();
  });

  it("fails closed when the MicroLab build lacks the v2 runner API", async () => {
    await act(async () => root.render(<FallbackProbe />));
    expect(latest.error).toContain("does not expose the shared runner API");
    expect(latest.items).toEqual([]);
  });

  it("hides prior-handle data and ignores a late response after switching accounts", async () => {
    let resolveOldList!: (value: RunnerList) => void;
    api.list.mockImplementationOnce(() => new Promise(resolve => { resolveOldList = resolve; }));
    await act(async () => root.render(<Probe />));

    const oldRunner = {
      runner_id: "old-account-runner",
      task_id: 8031,
      state: "ready",
      task_status: "RUNNING",
      remaining_seconds: 900,
    } as RunnerList["items"][number];
    const newApi = makeApi();
    client = { runners: newApi, handle: "different-account-handle" };
    await act(async () => root.render(<Probe />));
    expect(newApi.list).toHaveBeenCalledOnce();
    expect(latest.items).toEqual([]);

    await act(async () => {
      resolveOldList({ protocol: 2, items: [oldRunner], before: null });
      await Promise.resolve();
    });
    expect(latest.items).toEqual([]);
    expect(latest.updatedAtMs).not.toBeNull();
  });

  function FallbackProbe() {
    latest = useMicroLabRunners(fallbackClient, true, userId);
    return null;
  }
});

const fallbackClient = {} as never;
