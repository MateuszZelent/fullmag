import { describe, expect, it } from "vitest";

import {
  canAttachRunner,
  isRunnerActive,
  clearPendingRunnerReservation,
  readPendingRunnerReservation,
  parsePendingRunnerReservationSnapshot,
  writePendingRunnerReservation,
  type RunnerReserve,
  runnerImageCommit,
  runnerImageIdentity,
} from "./microLabRunners";

const request: RunnerReserve = {
  request_id: "8f9e84fb-5b16-4b33-88cc-b87bbf5ef1ce",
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
  it("preserves a personal reservation with a null project and rejects invalid IDs", () => {
    const storage = memoryStorage();
    const personal = { ...request, project_id: null };
    expect(writePendingRunnerReservation(21, personal, storage, 100)).toBe(true);
    expect(readPendingRunnerReservation(21, storage)?.request).toEqual(personal);
    for (const project_id of [0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1]) {
      expect(writePendingRunnerReservation(21, { ...request, project_id }, storage, 100)).toBe(false);
    }
  });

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

  it("retains the exact image pin in an idempotent retry", () => {
    const storage = memoryStorage();
    expect(writePendingRunnerReservation(21, request, storage, 100)).toBe(true);
    expect(readPendingRunnerReservation(21, storage)?.request).toEqual(request);
  });

  it("preserves historical idempotent request payloads that predate image pins", () => {
    const { expected_release: _release, expected_sif_sha256: _digest, ...legacyRequest } = request;
    const storage = memoryStorage();
    expect(writePendingRunnerReservation(21, legacyRequest, storage, 100)).toBe(true);
    expect(readPendingRunnerReservation(21, storage)?.request).toEqual(legacyRequest);
  });

  it("parses a historical pending request without adding an image pin", () => {
    const { expected_release: _release, expected_sif_sha256: _digest, ...legacyRequest } = request;
    const snapshot = JSON.stringify({ saved_at_ms: 100, request: legacyRequest });
    const pending = parsePendingRunnerReservationSnapshot(snapshot);
    expect(pending?.request).toEqual(legacyRequest);
    expect(pending?.request).not.toHaveProperty("expected_release");
    expect(pending?.request).not.toHaveProperty("expected_sif_sha256");
  });

  it("rejects a partial or malformed image pin in saved request data", () => {
    const storage = memoryStorage();
    const key = "fullmag:microlab:runner-reservation:21";
    const { expected_release: _release, expected_sif_sha256: _digest, ...unpinnedRequest } = request;
    for (const patch of [
      { expected_release: request.expected_release },
      { expected_sif_sha256: request.expected_sif_sha256 },
      { expected_release: "changed-release", expected_sif_sha256: "not-a-sha256" },
    ]) {
      storage.setItem(key, JSON.stringify({
        saved_at_ms: 100,
        request: { ...unpinnedRequest, ...patch },
      }));
      expect(readPendingRunnerReservation(21, storage)).toBeNull();
    }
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

describe("shared runner image identity", () => {
  const image = {
    release: "5024469635cc-23e0d22e34717700d49f",
    sif_sha256: "cd8cda6cdcec029d071a920cfb0a3dc2dc2f82b436e251a7308f20ce9208c168",
  };

  it("accepts a complete pinned image identity from MicroLab", () => {
    expect(runnerImageIdentity(image)).toEqual(image);
    expect(runnerImageCommit(image.release)).toBe("5024469635cc");
  });

  it.each([
    null,
    undefined,
    {},
    { ...image, release: "" },
    { ...image, release: "release with spaces" },
    { ...image, release: image.release.toUpperCase() },
    { ...image, sif_sha256: image.sif_sha256.toUpperCase() },
    { ...image, sif_sha256: image.sif_sha256.slice(1) },
    { ...image, sif_sha256: "not-an-image-hash" },
  ])("rejects a missing or malformed image pin %#", value => {
    expect(runnerImageIdentity(value as never)).toBeNull();
  });

  it("does not infer a commit from an unrelated release format", () => {
    expect(runnerImageCommit("custom-release-id")).toBeNull();
  });
});
