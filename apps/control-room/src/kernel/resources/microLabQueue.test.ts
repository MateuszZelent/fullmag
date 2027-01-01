// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { microLabModule } from "../remote/microLabModule";
import { remoteBackends } from "../remote/remoteBackends";
import { MicroLabQueue, parseCpuMpiBox, type Enqueue } from "./microLabQueue";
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

vi.mock("./microLabCopy", () => ({
  copyFile: vi.fn(),
  resolveCopyFolder: vi.fn(async (folder: FileSystemDirectoryHandle) => folder),
}));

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

const webui = { id: 42, mode: "remote", name: "Web simulation", status: "RUNNING", slurm_job_id: "8100" };
const webGrant = {
  ...access,
  operation: "connect_session",
  slurm_job_id: "8100",
  base_url: access.base_url.replace("worker", "session"),
};

it("joins an existing WebUI only once, reopens its tab, and restores the same model without enqueue", async () => {
  queue.close();
  const save = vi.fn();
  const start = () => new MicroLabQueue({ queue: request } as unknown as MicroLabClient, "verified", save);
  queue = start();
  request.mockImplementation(async (_handle, cmd) =>
    cmd.operation === "catalog" ? { ...catalog("ERROR"), activity: [webui] } : webGrant,
  );
  const target = { jobId: 42, slurmJobId: "8100", name: "Web simulation" };
  await Promise.all([queue.join(target), queue.join(target)]);
  const [tab] = remoteBackends.getSnapshot().connections;
  expect(tab).toMatchObject({ authToken: webGrant.token, viewMode: "lobby", microLabWorker: true });
  remoteBackends.setActiveSessionId(tab!.id, "session-37");
  remoteBackends.activate(null);
  await queue.join(target);
  expect(remoteBackends.getSnapshot().activeRemoteId).toBe(tab!.id);
  expect(request.mock.calls.map((call) => call[1])).toEqual([
    { operation: "connect_session", job_id: 42, slurm_job_id: "8100" },
  ]);
  const tabs = [{ jobId: 42, slurmJobId: "8100", sessionId: "session-37" }];
  expect(save).toHaveBeenLastCalledWith(tabs);
  expect(JSON.stringify(save.mock.calls)).not.toContain(webGrant.token);
  queue.close();
  queue = start();
  queue.restore(tabs);
  await vi.advanceTimersByTimeAsync(0);
  expect(remoteBackends.getSnapshot().connections).toMatchObject([
    { activeSessionId: "session-37", viewMode: "live-session" },
  ]);
  request.mockResolvedValueOnce({
    ...catalog("RUNNING"),
    activity: [{ ...webui, slurm_job_id: "9000" }],
  });
  await queue.refresh();
  expect(remoteBackends.getSnapshot().connections).toHaveLength(0);
  expect(save).toHaveBeenLastCalledWith([]);
  expect(request.mock.calls.map((call) => call[1].operation)).toEqual([
    "connect_session",
    "catalog",
    "connect_session",
    "catalog",
  ]);
});

it("never opens a WebUI after logout or after a mismatched allocation grant", async () => {
  const target = { jobId: 42, slurmJobId: "8100", name: "Web simulation" };
  request.mockResolvedValueOnce({ ...webGrant, slurm_job_id: "7777" }).mockResolvedValueOnce(webGrant);
  await queue.join(target);
  expect(remoteBackends.getSnapshot().connections).toHaveLength(0);
  const connecting = queue.join(target);
  queue.close();
  await connecting;
  expect(remoteBackends.getSnapshot().connections).toHaveLength(0);
});

it("admits a single enqueue when two submit events arrive before acknowledgement", async () => {
  request.mockResolvedValueOnce({ operation: "enqueue", ids: [42] }).mockResolvedValueOnce(catalog("PENDING"));
  await Promise.all([queue.enqueue(command, null), queue.enqueue(command, null)]);
  expect(request.mock.calls.filter((call) => call[1].operation === "enqueue")).toHaveLength(1);
});

it("keeps checking a WebUI joined after an earlier task finished", async () => {
  request.mockResolvedValueOnce(catalog("PENDING")).mockResolvedValueOnce(catalog("COMPLETED"));
  await queue.attach(42, null);
  await vi.advanceTimersByTimeAsync(6000);
  expect(queue.snapshot().waiting).toHaveLength(0);
  request
    .mockResolvedValueOnce(webGrant)
    .mockResolvedValueOnce({ ...catalog("COMPLETED"), activity: [] });
  await queue.join({ jobId: 42, slurmJobId: "8100", name: "Web simulation" });
  expect(queue.snapshot().joined).toEqual([42]);
  await vi.advanceTimersByTimeAsync(30000);
  expect(queue.snapshot().joined).toHaveLength(0);
});

const box = {
  schema: "fullmag.cpu_mpi.box.v1", engine: "fem", cells: [8, 6, 3], spacing_m: [3e-9, 3e-9, 3e-9],
  steps: 4, dt_s: 2e-14, ms_a_m: 800000, aex_j_m: 1.3e-11, alpha: 0.02,
  gamma0_m_a_s: 221100, m0: [1, 0, 0], field_a_m: [0, 20000, 0], demag: true,
};

it("accepts a bounded exported box and rejects unsupported fields or unsafe sizes", () => {
  expect(parseCpuMpiBox(JSON.stringify(box))).toEqual(box);
  for (const change of [{ cells: [512, 512, 512] }, { m0: [0, 0, 0] }, { steps: 1.5 },
    { command: "untrusted" }, { demag: 1 }, { engine: "gpu" }, { dt_s: 0 }, { field_a_m: [0] }]) {
    expect(() => parseCpuMpiBox(JSON.stringify({ ...box, ...change }))).toThrow();
  }
  expect(() => parseCpuMpiBox(" ".repeat(4096) + JSON.stringify(box))).toThrow();
});

it("checks the exact Solve identity without re-submitting on a different receipt", async () => {
  const identity = {
    request_id: command.request_id, task_id: 7, expected_attempt_id: "a1",
    expected_slurm_job_id: "77", solve_id: "256ab9e8-5634-4c65-8713-5fc8ef757ed5",
  };
  const submit = { operation: "solve_cpu_mpi" as const, ...identity, model: parseCpuMpiBox(JSON.stringify(box)) };
  const running = { operation: submit.operation, ...identity, engine: "fem", state: "running",
    nodes: 2, ranks: 4, summary: null };
  request.mockResolvedValueOnce(running)
    .mockResolvedValueOnce({ ...running, solve_id: command.request_id })
    .mockResolvedValueOnce({ ...running, expected_slurm_job_id: "8" })
    .mockResolvedValueOnce({ ...running, state: "succeeded" });
  await expect(queue.cpuMpiSolve(submit)).resolves.toEqual(running);
  for (let i = 0; i < 3; i++) await expect(queue.cpuMpiSolve(submit)).rejects.toThrow();
  expect(request).toHaveBeenCalledTimes(4);
  const status = { operation: "status_cpu_mpi_solve" as const, ...identity };
  request.mockResolvedValueOnce({ ...running, operation: status.operation });
  await expect(queue.cpuMpiSolve(status)).resolves.toMatchObject({ state: "running" });
});

it("checks publication on demand without connecting, polling, or copying", async () => {
  const signal = new AbortController().signal;
  const before = queue.snapshot();
  const file = { path: "run/result.zarr/zarr.json", size: 2, version: "b".repeat(64) };
  request
    .mockResolvedValueOnce({ operation: "results", files: [file], next_cursor: 1 })
    .mockResolvedValueOnce({ operation: "results", files: [], next_cursor: null })
    .mockResolvedValueOnce({ operation: "results", files: [file], next_cursor: 0 });
  await expect(queue.publishedFiles(42, signal)).resolves.toEqual({ count: 1, more: true });
  expect(request).toHaveBeenCalledWith(
    "test-only-session", { operation: "results", task_id: 42, cursor: 0 }, expect.any(AbortSignal),
  );
  await expect(queue.publishedFiles(42, signal)).resolves.toEqual({ count: 0, more: false });
  await expect(queue.publishedFiles(42, signal)).rejects.toThrow("Invalid result page");
  await vi.advanceTimersByTimeAsync(60_000);
  expect(request).toHaveBeenCalledTimes(3);
  expect(queue.snapshot()).toBe(before);
  const closed = new AbortController();
  closed.abort();
  await expect(queue.publishedFiles(42, closed.signal)).rejects.toMatchObject({ name: "AbortError" });
  expect(request).toHaveBeenCalledTimes(3);
});

it("does not mark an empty terminal sync as verified", async () => {
  request.mockImplementation(async (_handle, cmd) =>
    cmd.operation === "catalog" ? catalog("CANCELLED") : { operation: "results", files: [], next_cursor: null },
  );
  await queue.attach(42, { name: "test" } as FileSystemDirectoryHandle, { copyOnly: true });
  await vi.advanceTimersByTimeAsync(0);
  expect(queue.snapshot().transfers[42]).toMatchObject({ verified: false, active: false, files: [] });
  expect(queue.snapshot().copying).not.toContain("verified");
});

it("follows a progressing empty page on sync while keeping the on-demand check bounded", async () => {
  const file = { path: "run/result.zarr/zarr.json", size: 2, version: "c".repeat(64) };
  request.mockImplementation(async (_handle, cmd) => {
    if (cmd.operation === "catalog") return catalog("COMPLETED");
    return cmd.cursor === 0
      ? { operation: "results", files: [], next_cursor: 1 }
      : { operation: "results", files: [file], next_cursor: null };
  });
  await expect(queue.publishedFiles(42, new AbortController().signal)).resolves.toEqual({ count: 0, more: true });
  expect(request).toHaveBeenCalledTimes(1);
  await queue.attach(42, { name: "test" } as FileSystemDirectoryHandle, { copyOnly: true });
  await vi.advanceTimersByTimeAsync(0);
  expect(queue.snapshot().transfers[42]).toMatchObject({ verified: true, active: false, files: [file.path] });
});

it.each([false, true])("respects terminal history when the worker is absent (retry %s)", async (retry) => {
  request.mockImplementation(async (_handle, cmd) => cmd.operation === "catalog"
    ? { ...catalog("CANCELLED"), workers: [], activity: retry
        ? [{ mode: "remote-controlled", id: 42, status: "ERROR", next_retry_at: "2027-01-02T00:00:00Z" }]
        : [] }
    : { operation: "results", files: [], next_cursor: null });
  await queue.attach(42, { name: "test" } as FileSystemDirectoryHandle, { copyOnly: true, terminal: true });
  await vi.advanceTimersByTimeAsync(60_000);
  expect(queue.snapshot().transfers[42]).toMatchObject({ verified: false, active: retry, files: [] });
  const pages = request.mock.calls.filter(([, cmd]) => cmd.operation === "results").length;
  if (retry) expect(pages).toBeGreaterThan(1);
  else expect(pages).toBe(1);
});

it("discards failed attempt details if a retry cannot refresh the same task", async () => {
  request.mockResolvedValueOnce({ operation: "details", task_id: 42, status: "ERROR", exit_code: 1 })
    .mockRejectedValueOnce(new Error("details unavailable"));
  await queue.fetchTaskDetails(42);
  expect(queue.snapshot().detailsByTaskId[42]?.status).toBe("ERROR");
  await queue.fetchTaskDetails(42);
  expect(queue.snapshot().detailsByTaskId[42]).toBeUndefined();
});
