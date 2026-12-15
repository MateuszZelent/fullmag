// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { microLabModule } from "../remote/microLabModule";
import { remoteBackends } from "../remote/remoteBackends";
import { MicroLabQueue, type Enqueue } from "./microLabQueue";
import { copyFile } from "./microLabCopy";
import type { MicroLabClient } from "./useMicroLabSession";

const command: Enqueue = {
  operation: "enqueue",
  project_id: 7,
  mode: "remote-controlled",
  name: "Film",
  scripts: [],
  num_cpus: 4,
  memory_gb: 8,
  time_limit: "01:00:00",
  request_id: "1cf8e14b-3e6f-4e16-a1c0-65356c564337",
};
const access = {
  operation: "connect",
  ready: true,
  token: "test-worker-grant",
  base_url: "https://workloads.amucontainers.orion.zfns.eu.org/@alice/fullmag-worker-42",
};
function catalog(status: string) {
  return {
    operation: "catalog",
    enabled: true,
    projects: [],
    workers: [{ id: 42, name: "Film", status, project_id: 7 }],
  };
}
const request = vi.fn();
let queue: MicroLabQueue;
beforeEach(() => {
  vi.useFakeTimers();
  microLabModule.setEnabled(true);
  queue = new MicroLabQueue({ queue: request } as unknown as MicroLabClient, "test-only-session");
});
afterEach(() => {
  queue.close();
  microLabModule.setEnabled(false);
  vi.useRealTimers();
  request.mockReset();
});
it("opens a single ephemeral tab only when the running worker has a tunnel and detaches on logout", async () => {
  request
    .mockResolvedValueOnce({ operation: "enqueue", ids: [42] })
    .mockResolvedValueOnce(catalog("PENDING"))
    .mockResolvedValueOnce(catalog("RUNNING"))
    .mockResolvedValueOnce({ ...access, ready: false, token: "" })
    .mockResolvedValueOnce(catalog("RUNNING"))
    .mockResolvedValueOnce(access)
    .mockResolvedValueOnce(catalog("RUNNING"));
  expect(await queue.enqueue(command, null)).toBe(true);
  expect(queue.snapshot().waiting).toEqual([42]);
  await vi.advanceTimersByTimeAsync(6000);
  expect(remoteBackends.getSnapshot().activeRemoteId).toBeNull();
  await vi.advanceTimersByTimeAsync(6000);
  expect(queue.snapshot().waiting).toEqual([]);
  const { connections, activeRemoteId } = remoteBackends.getSnapshot();
  expect(connections).toHaveLength(1);
  expect(connections[0]).toMatchObject({
    id: activeRemoteId,
    kind: "microlab",
    viewMode: "lobby",
    baseUrl: access.base_url,
  });
  expect(JSON.stringify(window.sessionStorage)).not.toContain(access.token);
  await vi.advanceTimersByTimeAsync(30000);
  expect(remoteBackends.getSnapshot().connections).toHaveLength(1);
  queue.close();
  expect(remoteBackends.getSnapshot().connections).toHaveLength(0);
  await vi.advanceTimersByTimeAsync(60000);
  expect(request).toHaveBeenCalledTimes(7);
});
it("discards a delayed grant after logout", async () => {
  let returnGrant!: (value: typeof access) => void;
  request.mockResolvedValueOnce(catalog("RUNNING")).mockReturnValueOnce(
    new Promise((resolve) => {
      returnGrant = resolve;
    }),
  );
  queue.attach(42, null);
  await vi.advanceTimersByTimeAsync(0);
  expect(request.mock.calls[1]?.[1]).toEqual({ operation: "connect", task_id: 42 });
  queue.close();
  returnGrant(access);
  await vi.advanceTimersByTimeAsync(0);
  expect(remoteBackends.getSnapshot().connections).toHaveLength(0);
});
it("submits a batch once without ever waiting for a worker or opening a tab", async () => {
  request.mockResolvedValueOnce({ operation: "enqueue", ids: Array.from({ length: 100 }, (_, i) => i + 1) });
  expect(await queue.enqueue({ ...command, mode: "headless", scripts: Array(100).fill("a.py") }, null)).toBe(
    true,
  );
  await vi.advanceTimersByTimeAsync(60000);
  expect(request).toHaveBeenCalledTimes(1);
  expect(remoteBackends.getSnapshot().connections).toHaveLength(0);
});

vi.mock("./microLabCopy", () => ({ copyFile: vi.fn() }));

it("mirrors each completed run once and keeps polling while a previous copy is busy", async () => {
  const folder = { name: "Local results" } as FileSystemDirectoryHandle;
  const first = { path: "601/first/results.zarr/c/0", size: 5, version: "a".repeat(64) };
  const second = { ...first, path: "601/second/results.zarr/c/0" };
  let resume!: () => void;
  vi.mocked(copyFile)
    .mockReturnValueOnce(
      new Promise<void>((resolve) => {
        resume = resolve;
      }),
    )
    .mockResolvedValue(undefined);
  let pages = 0;
  request.mockImplementation(async (_handle, body) => {
    if (body.operation === "enqueue") return { operation: "enqueue", ids: [42] };
    if (body.operation === "catalog") return catalog("RUNNING");
    if (body.operation === "connect") return access;
    pages++;
    return { operation: "results", files: pages === 1 ? [first] : [first, second], next_cursor: null };
  });
  expect(await queue.enqueue(command, folder)).toBe(true);
  await vi.advanceTimersByTimeAsync(30000);
  expect(copyFile).toHaveBeenCalledTimes(1);
  expect(request.mock.calls.filter(([, body]) => body.operation === "catalog").length).toBeGreaterThan(1);
  expect(pages).toBe(1);
  resume();
  await vi.advanceTimersByTimeAsync(60000);
  expect(vi.mocked(copyFile).mock.calls.map(([dir, id, file]) => [dir, id, file])).toEqual([
    [folder, 42, first],
    [folder, 42, second],
  ]);
  expect(queue.snapshot().copying).toContain("2 files verified");
});

// Reopening an allocation is not a second submission. The locally selected
// model belongs to that worker, not to the local Fullmag API.
it("rejoins a waiting worker with a fresh grant and restores the selected model exactly once", async () => {
  const save = vi.fn();
  queue.close();
  queue = new MicroLabQueue({ queue: request } as unknown as MicroLabClient, "verified", save);
  request.mockResolvedValueOnce(catalog("PENDING")).mockResolvedValueOnce(catalog("RUNNING"))
    .mockResolvedValueOnce({ ...access, ready: false, token: "" })
    .mockResolvedValueOnce(catalog("RUNNING")).mockResolvedValueOnce(access);
  queue.restore([{ taskId: 42, sessionId: "session-7" }]);
  await vi.advanceTimersByTimeAsync(6000);
  expect(remoteBackends.getSnapshot().connections).toHaveLength(0);
  await vi.advanceTimersByTimeAsync(6000);
  const [tab] = remoteBackends.getSnapshot().connections;
  expect(tab).toMatchObject({ activeSessionId: "session-7", authToken: access.token, viewMode: "live-session" });
  expect(request.mock.calls.map((call) => call[1].operation)).toEqual([
    "catalog", "catalog", "connect", "catalog", "connect",
  ]);
  remoteBackends.setActiveSessionId(tab!.id, "session-8");
  expect(save).toHaveBeenLastCalledWith([{ taskId: 42, sessionId: "session-8" }]);
  remoteBackends.remove(tab!.id);
  expect(save).toHaveBeenLastCalledWith([]);
  expect(JSON.stringify(save.mock.calls)).not.toContain(access.token);
});

it.each(["CANCELLED", "TIMEOUT", "COMPLETED", "MISSING"])("drops a restored %s worker without submitting", async (status) => {
  const save = vi.fn();
  queue.close();
  queue = new MicroLabQueue({ queue: request } as unknown as MicroLabClient, "verified", save);
  request.mockResolvedValueOnce(status === "MISSING" ? { ...catalog(status), workers: [] } : catalog(status));
  queue.restore([{ taskId: 42, sessionId: null }]);
  await vi.advanceTimersByTimeAsync(60_000);
  expect(request).toHaveBeenCalledTimes(1);
  expect(save).toHaveBeenLastCalledWith([]);
  expect(remoteBackends.getSnapshot().connections).toHaveLength(0);
});

it("remembers a submitted worker before it has a running allocation", async () => {
  const save = vi.fn();
  queue.close();
  queue = new MicroLabQueue({ queue: request } as unknown as MicroLabClient, "verified", save);
  request.mockResolvedValueOnce({ operation: "enqueue", ids: [42] }).mockResolvedValueOnce(catalog("PENDING"));
  await queue.enqueue(command, null);
  expect(save).toHaveBeenLastCalledWith([{ taskId: 42, sessionId: null }]);
  queue.close();
  expect(save).toHaveBeenLastCalledWith([{ taskId: 42, sessionId: null }]);
});

it("drops unavailable tabs in one update and preserves a pending worker", async () => {
  const save = vi.fn();
  queue.close();
  queue = new MicroLabQueue({ queue: request } as unknown as MicroLabClient, "verified", save);
  request.mockResolvedValueOnce({
    ...catalog("PENDING"),
    workers: [
      ...catalog("PENDING").workers,
      { id: 43, name: "Other", status: "COMPLETED", project_id: 7 },
    ],
  });
  const pending = { taskId: 42, sessionId: null };
  queue.restore([pending, { taskId: 43, sessionId: null }, { taskId: 44, sessionId: null }]);
  await vi.advanceTimersByTimeAsync(0);
  expect(save).toHaveBeenCalledExactlyOnceWith([pending]);
  expect(request).toHaveBeenCalledTimes(1);
});

it("pauses background polling on demand and resumes immediately when unpaused", async () => {
  request.mockResolvedValue(catalog("PENDING"));
  queue.attach(42, null);
  await vi.advanceTimersByTimeAsync(0);
  expect(request).toHaveBeenCalledTimes(1);

  queue.setPaused(true);
  expect(queue.snapshot().paused).toBe(true);
  await vi.advanceTimersByTimeAsync(30_000);
  expect(request).toHaveBeenCalledTimes(1);

  queue.setPaused(false);
  expect(queue.snapshot().paused).toBe(false);
  await vi.advanceTimersByTimeAsync(0);
  expect(request).toHaveBeenCalledTimes(2);
});

it("supports cancel, cancel_job, and untagged or tagged details replies", async () => {
  request
    .mockResolvedValueOnce({ status: "CANCELLED", cancelled: true })
    .mockResolvedValueOnce(catalog("CANCELLED"))
    .mockResolvedValueOnce({ operation: "cancel_job", status: "CANCELLED", cancelled: true })
    .mockResolvedValueOnce(catalog("CANCELLED"))
    .mockResolvedValueOnce({
      task_id: 42,
      status: "FAILED",
      exit_code: 137,
      state_reason: "OutOfMemory",
      error_summary: "CUDA out of memory",
      stderr_tail: "RuntimeError: CUDA out of memory",
    });

  expect(await queue.cancelTask(42)).toBe(true);
  expect(request.mock.calls[0]?.[1]).toEqual({ operation: "cancel", task_id: 42 });

  expect(await queue.cancelJob(99)).toBe(true);
  expect(request.mock.calls[2]?.[1]).toEqual({ operation: "cancel_job", job_id: 99 });

  const details = await queue.fetchTaskDetails(42);
  expect(details).toMatchObject({
    operation: "details",
    task_id: 42,
    status: "FAILED",
    exit_code: 137,
    error_summary: "CUDA out of memory",
  });
  expect(queue.snapshot().detailsByTaskId[42]?.stderr_tail).toContain("CUDA out of memory");
});
