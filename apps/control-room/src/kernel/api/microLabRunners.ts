import type { components } from "./generated/openapi-v2-types";

// Keep request fields and response nullability in sync with the typed API.
type Schemas = components["schemas"];
type RunnerView<T> = { readonly [K in keyof T]: T[K] extends (infer E)[] ? readonly E[] : T[K] };
export type RunnerPartition = Schemas["MicroLabRunnerPartition"];
export type RunnerConfiguration = RunnerView<Schemas["RunnerConfiguration"]>;
export type RunnerSummary = RunnerView<Schemas["RunnerSummary"]>;
export type RunnerList = RunnerView<Schemas["RunnerList"]>;
export type RunnerReadiness = RunnerView<Schemas["RunnerReadiness"]>;
export type RunnerReserve = RunnerView<Schemas["RunnerReserve"]>;
export type RunnerReceipt = RunnerView<Schemas["RunnerReceipt"]>;
export type RunnerControl = RunnerView<Schemas["RunnerControl"]>;
export type RunnerControlReceipt = RunnerView<Schemas["RunnerControlReceipt"]>;
export type RunnerBinding = RunnerView<Schemas["RunnerBinding"]>;
export type RunnerStep = RunnerView<Schemas["RunnerStep"]>;
export type RunnerDetail = RunnerView<Schemas["RunnerDetail"]>;
export type RunnerLog = RunnerView<Schemas["RunnerLog"]>;

type RunnerLifecycle = Pick<RunnerSummary, "state" | "task_status" | "ended_at" | "accepting">;

const terminalStates = new Set(["closed", "released", "completed", "failed", "cancelled", "revoked"]);

export function isRunnerActive(runner: RunnerLifecycle): boolean {
  return !runner.ended_at && !terminalStates.has(runner.state) &&
    !["COMPLETED", "FAILED", "CANCELLED", "ERROR"].includes(runner.task_status);
}

export function canAttachRunner(runner: RunnerLifecycle): boolean {
  return isRunnerActive(runner) && runner.accepting &&
    !["releasing", "draining", "held_before_submit", "submission_unknown"].includes(runner.state);
}

export type RunnerSolver = "fdm" | "fem";
export type RunnerPrecision = "single" | "double";
export type RunnerDevice = "cpu" | "gpu";

export interface RunnerImageIdentity {
  readonly release: string;
  readonly sif_sha256: string;
}

/** Reject partial or malformed PCSS image identity before it reaches UI or a request. */
export function runnerImageIdentity(value: {
  readonly release?: unknown;
  readonly sif_sha256?: unknown;
} | null | undefined): RunnerImageIdentity | null {
  if (
    !value ||
    typeof value.release !== "string" ||
    !/^[0-9a-f]{12}-[0-9a-f]{20}$/.test(value.release) ||
    typeof value.sif_sha256 !== "string" ||
    !/^[a-f0-9]{64}$/.test(value.sif_sha256)
  ) return null;
  return { release: value.release, sif_sha256: value.sif_sha256 };
}

/** The release prefix identifies the build commit for current PCSS release IDs. */
export function runnerImageCommit(release: string): string | null {
  const match = /^([a-f0-9]{12})-[a-f0-9]{20}$/.exec(release);
  return match?.[1] ?? null;
}

export interface RunnerSolverCapability {
  readonly solver: RunnerSolver;
  readonly precision: RunnerPrecision;
  readonly label: string;
}

export interface RunnerDeviceCapabilities {
  readonly device: RunnerDevice;
  readonly label: "CPU" | "GPU";
  readonly capabilities: readonly RunnerSolverCapability[];
}

const RUNNER_SOLVERS = new Set<RunnerSolver>(["fdm", "fem"]);
const RUNNER_PRECISIONS = new Set<RunnerPrecision>(["single", "double"]);

export function primaryRunnerDevice(partition: string): RunnerDevice | null {
  if (partition === "proxima") return "gpu";
  if (partition === "standard" || partition === "proxima-cpu") return "cpu";
  return null;
}

/**
 * Protocol 2 keeps the legacy solver:precision entries. They describe the
 * allocation's primary device. Explicit CPU entries are the only extension
 * that can add CPU work to a GPU allocation.
 */
export function runnerDeviceCapabilities(
  lanes: readonly string[],
  partition: string,
): readonly RunnerDeviceCapabilities[] {
  const primary = primaryRunnerDevice(partition);
  const supported = new Map<RunnerDevice, Map<string, RunnerSolverCapability>>();

  for (const lane of lanes) {
    if (typeof lane !== "string") continue;
    const parts = lane.split(":");
    let device: RunnerDevice | null = null;
    let solver: string | undefined;
    let precision: string | undefined;
    if (parts.length === 2) {
      [solver, precision] = parts;
      device = primary;
    } else if (parts.length === 3 && parts[0] === "cpu" && parts[2] === "double" && partition === "proxima") {
      [, solver, precision] = parts;
      device = "cpu";
    }
    if (
      !device || !solver || !precision ||
      !RUNNER_SOLVERS.has(solver as RunnerSolver) ||
      !RUNNER_PRECISIONS.has(precision as RunnerPrecision)
    ) continue;

    const key = `${solver}:${precision}`;
    let deviceCapabilities = supported.get(device);
    if (!deviceCapabilities) {
      deviceCapabilities = new Map();
      supported.set(device, deviceCapabilities);
    }
    deviceCapabilities.set(key, {
      solver: solver as RunnerSolver,
      precision: precision as RunnerPrecision,
      label: `${solver.toUpperCase()} · ${precision === "single" ? "Single" : "Double"}`,
    });
  }

  return (["cpu", "gpu"] as const).flatMap((device) => {
    const capabilities = supported.get(device);
    if (!capabilities?.size) return [];
    return [{
      device,
      label: device.toUpperCase() as "CPU" | "GPU",
      capabilities: [...capabilities.values()].sort((left, right) =>
        left.solver.localeCompare(right.solver) || left.precision.localeCompare(right.precision)),
    }];
  });
}

export function runnerSupportsCapability(
  lanes: readonly string[],
  partition: string,
  device: RunnerDevice,
  solver: string,
  precision: string,
): boolean {
  if (!RUNNER_SOLVERS.has(solver as RunnerSolver) || !RUNNER_PRECISIONS.has(precision as RunnerPrecision)) {
    return false;
  }
  return runnerDeviceCapabilities(lanes, partition)
    .find((group) => group.device === device)
    ?.capabilities.some((capability) => capability.solver === solver && capability.precision === precision) ?? false;
}

export function describeRunnerPartition(partition: string): string {
  if (partition === "proxima") return "Proxima · CPU + H100";
  if (partition === "proxima-cpu") return "CPU · Proxima";
  if (partition === "standard") return "CPU · Standard";
  return "Device not reported";
}

/** Durable, account-scoped retry data. This intentionally contains no credential. */
export interface PendingRunnerReservation {
  readonly saved_at_ms: number;
  readonly request: RunnerReserve;
}

const PENDING_PREFIX = "fullmag:microlab:runner-reservation:";
const PENDING_RESERVATION_CHANGE = "fullmag:microlab:runner-reservation-change";

function browserStorage(): Storage | null {
  if (typeof window === "undefined") return null;
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

function storageKey(userId: number): string {
  return `${PENDING_PREFIX}${userId}`;
}

export function getPendingRunnerReservationStorageSnapshot(userId: number | null): string | null {
  if (userId == null || !Number.isInteger(userId) || userId < 1) return null;
  const storage = browserStorage();
  if (!storage) return null;
  try {
    return storage.getItem(storageKey(userId));
  } catch {
    return null;
  }
}

export function subscribePendingRunnerReservation(
  userId: number | null,
  onStoreChange: () => void,
): () => void {
  if (typeof window === "undefined" || userId == null || !Number.isInteger(userId) || userId < 1) {
    return () => {};
  }
  const key = storageKey(userId);
  const onStorage = (event: StorageEvent) => {
    if (event.key === key || event.key === null) onStoreChange();
  };
  window.addEventListener("storage", onStorage);
  window.addEventListener(PENDING_RESERVATION_CHANGE, onStoreChange);
  return () => {
    window.removeEventListener("storage", onStorage);
    window.removeEventListener(PENDING_RESERVATION_CHANGE, onStoreChange);
  };
}

function parsePendingRunnerReservation(value: unknown): PendingRunnerReservation | null {
  if (!value || typeof value !== "object") return null;
  const pending = value as Partial<PendingRunnerReservation>;
  const request = pending.request;
  if (!Number.isFinite(pending.saved_at_ms) || !request ||
    typeof request.request_id !== "string" ||
    !/^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(request.request_id) ||
    (request.project_id !== null && (!Number.isSafeInteger(request.project_id) || request.project_id! <= 0)) ||
    !["standard", "proxima-cpu", "proxima"].includes(request.partition) ||
    typeof request.name !== "string" ||
    !Number.isInteger(request.num_cpus) ||
    !Number.isInteger(request.memory_gb) ||
    typeof request.time_limit !== "string" ||
    !Number.isInteger(request.idle_seconds)) return null;
  const hasRelease = request.expected_release != null;
  const hasImageDigest = request.expected_sif_sha256 != null;
  if (hasRelease !== hasImageDigest) return null;
  const expectedImage = hasRelease
    ? runnerImageIdentity({ release: request.expected_release, sif_sha256: request.expected_sif_sha256 })
    : null;
  if (hasRelease && !expectedImage) return null;
  // Reconstruct from the allow-listed protocol fields so localStorage cannot
  // smuggle arbitrary values into an idempotent retry request.
  return {
    saved_at_ms: pending.saved_at_ms!,
    request: {
      request_id: request.request_id,
      project_id: request.project_id,
      partition: request.partition as RunnerPartition,
      name: request.name,
      num_cpus: request.num_cpus!,
      memory_gb: request.memory_gb!,
      time_limit: request.time_limit,
      idle_seconds: request.idle_seconds!,
      ...(expectedImage ? {
        expected_release: expectedImage.release,
        expected_sif_sha256: expectedImage.sif_sha256,
      } : {}),
    },
  };
}

export function parsePendingRunnerReservationSnapshot(raw: string | null): PendingRunnerReservation | null {
  if (!raw) return null;
  try {
    return parsePendingRunnerReservation(JSON.parse(raw));
  } catch {
    return null;
  }
}

function notifyPendingRunnerReservationChange(): void {
  if (typeof window !== "undefined") window.dispatchEvent(new Event(PENDING_RESERVATION_CHANGE));
}

export function readPendingRunnerReservation(
  userId: number,
  storage: Pick<Storage, "getItem" | "removeItem"> | null = browserStorage(),
): PendingRunnerReservation | null {
  if (!storage || !Number.isInteger(userId) || userId < 1) return null;
  try {
    const raw = storage.getItem(storageKey(userId));
    return parsePendingRunnerReservationSnapshot(raw);
  } catch {
    return null;
  }
}

export function writePendingRunnerReservation(
  userId: number,
  request: RunnerReserve,
  storage: Pick<Storage, "setItem"> | null = browserStorage(),
  nowMs = Date.now(),
): boolean {
  if (!storage || !Number.isInteger(userId) || userId < 1) return false;
  try {
    const pending = parsePendingRunnerReservation({ saved_at_ms: nowMs, request });
    if (!pending) return false;
    storage.setItem(storageKey(userId), JSON.stringify(pending));
    notifyPendingRunnerReservationChange();
    return true;
  } catch {
    return false;
  }
}

export function clearPendingRunnerReservation(
  userId: number,
  requestId: string,
  storage: Pick<Storage, "getItem" | "removeItem"> | null = browserStorage(),
): void {
  if (!storage || !Number.isInteger(userId) || userId < 1) return;
  const current = readPendingRunnerReservation(userId, storage);
  if (current?.request.request_id === requestId) {
    storage.removeItem(storageKey(userId));
    notifyPendingRunnerReservationChange();
  }
}
