// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { microLabModule } from "../remote/microLabModule";
import { remoteBackends } from "../remote/remoteBackends";
import { MicroLabQueue, type Enqueue } from "./microLabQueue";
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
  await vi.advanceTimersByTimeAsync(6000);
  expect(remoteBackends.getSnapshot().activeRemoteId).toBeNull();
  await vi.advanceTimersByTimeAsync(6000);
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
