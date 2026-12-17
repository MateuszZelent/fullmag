import { describe, expect, it } from "vitest";

import {
  canAttachRunner,
  isRunnerActive,
  clearPendingRunnerReservation,
  readPendingRunnerReservation,
  writePendingRunnerReservation,
  type RunnerReserve,
} from "./microLabRunners";

const request: RunnerReserve = {
  request_id: "8f9e84fb-5b16-4b33-88cc-b87bbf5ef1ce",
  project_id: 17,
  partition: "standard",
  name: "overnight runner",
  num_cpus: 5,
  memory_gb: 32,
  time_limit: "04:00:00",
  idle_seconds: 1800,
};

function memoryStorage() {
  const values = new Map<string, string>();
  return {
    values,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => values.set(key, value),
    removeItem: (key: string) => values.delete(key),
  };
}

describe("MicroLab runner reservation persistence", () => {
  it("keeps the exact idempotent request across reloads, scoped to the account", () => {
    const storage = memoryStorage();
    expect(writePendingRunnerReservation(21, request, storage, 100)).toBe(true);
    expect(readPendingRunnerReservation(21, storage)).toEqual({ saved_at_ms: 100, request });
    expect(readPendingRunnerReservation(22, storage)).toBeNull();
    expect([...storage.values.keys()]).toEqual(["fullmag:microlab:runner-reservation:21"]);
  });

  it("stores only the reservation payload and no credential fields", () => {
    const storage = memoryStorage();
    const injected = { ...request, cli_token: "must-not-be-persisted", access_token: "must-not-be-persisted" } as RunnerReserve;
    expect(writePendingRunnerReservation(21, injected, storage, 100)).toBe(true);
    const serialized = [...storage.values.values()][0]!;
    expect(serialized).not.toContain("must-not-be-persisted");
    expect(readPendingRunnerReservation(21, storage)?.request).toEqual(request);
  });

  it("clears only after a receipt matching the saved request ID", () => {
    const storage = memoryStorage();
    writePendingRunnerReservation(21, request, storage, 100);
    clearPendingRunnerReservation(21, "e721da4f-a07a-44df-bb89-81fe9efbf36d", storage);
    expect(readPendingRunnerReservation(21, storage)).toEqual({ saved_at_ms: 100, request });
    clearPendingRunnerReservation(21, request.request_id, storage);
    expect(readPendingRunnerReservation(21, storage)).toBeNull();
  });

  it("rejects malformed or tampered storage without exposing extra payload keys", () => {
    const storage = memoryStorage();
    storage.setItem("fullmag:microlab:runner-reservation:21", JSON.stringify({
      saved_at_ms: 100,
      request: { ...request, partition: "unknown" },
    }));
    expect(readPendingRunnerReservation(21, storage)).toBeNull();
    expect(storage.values.has("fullmag:microlab:runner-reservation:21")).toBe(true);
  });
});

describe("runner lifecycle", () => {
  const ready = { state: "ready", task_status: "RUNNING", ended_at: null, accepting: true };
  it("uses the terminal runner signal even before Slurm status has caught up", () => {
    for (const change of [{ state: "closed" }, { ended_at: "2026-12-17T14:00:00Z" }, { task_status: "FAILED" }]) {
      expect(isRunnerActive({ ...ready, ...change })).toBe(false);
      expect(canAttachRunner({ ...ready, ...change })).toBe(false);
    }
  });

  it("can queue on pending runners, without attaching to a draining or uncertain allocation", () => {
    expect(canAttachRunner({ ...ready, state: "queued", task_status: "PENDING" })).toBe(true);
    for (const state of ["held_before_submit", "submission_unknown", "draining", "releasing"]) {
      expect(isRunnerActive({ ...ready, state })).toBe(true);
      expect(canAttachRunner({ ...ready, state })).toBe(false);
    }
    expect(canAttachRunner({ ...ready, accepting: false })).toBe(false);
  });
});
