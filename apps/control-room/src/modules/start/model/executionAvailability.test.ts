import { describe, expect, it } from "vitest";

import type { GpuInventoryView } from "@/shared/compute/gpuSelectionModel";

import type {
  ComputeEnvironment,
  ComputeNodeInventorySummary,
  ComputeNodeSnapshotSummary,
} from "./types";
import { resolveExecutionAvailability, standaloneScriptGpuReady } from "./executionAvailability";

const lane = (
  backend: "FDM" | "FEM",
  device: "CPU" | "GPU",
  availability: "available" | "unavailable" | "unknown",
) => ({
  backend,
  device,
  availability,
  precisions: ["double"],
  reason: availability === "available" ? undefined : `${backend} ${device} is ${availability}`,
});

const compute = (runtimeLanes = [
  lane("FDM", "CPU", "available"),
  lane("FDM", "GPU", "available"),
  lane("FEM", "CPU", "available"),
  lane("FEM", "GPU", "unknown"),
]): ComputeEnvironment => ({
  gpus: [{ name: "NVIDIA", vramTotalBytes: 1, vramFreeBytes: 1 }],
  cpuThreads: 8,
  preferredBackend: "cuda",
  warnings: [],
  gpuProbeStatus: "ready",
  cpuProbeStatus: "ready",
  runtimeLanes,
});

const inventory = (
  overrides: Partial<{
    resourceStatus: ComputeNodeInventorySummary["resourceStatus"];
    refreshFailed: boolean;
    state: ComputeNodeInventorySummary["state"];
    sampleFreshness: string | null;
    gpuStatus: "available" | "last_known" | "unavailable";
    gpuCount: number;
  }> = {},
): ComputeNodeInventorySummary => {
  const snapshot = {
    sample: { source: "runtime", collectedAt: "2026-10-17T12:00:00Z", freshness: overrides.sampleFreshness ?? "current" },
    gpus: {
      status: overrides.gpuStatus ?? "available",
      value: Array.from({ length: overrides.gpuCount ?? 1 }, (_, index) => ({ uuid: `GPU-${index}` })),
    },
  } as unknown as ComputeNodeSnapshotSummary;
  const state = overrides.state ?? "current";
  return {
    hasSnapshot: true,
    nodeCount: 1,
    nodes: [{ nodeId: "desktop-host", state, snapshot, nodePolicy: null }],
    refreshFailed: overrides.refreshFailed ?? false,
    resourceStatus: overrides.resourceStatus ?? "ready",
    staleAfterSeconds: 30,
    state,
  };
};

const input = (overrides: Partial<Parameters<typeof resolveExecutionAvailability>[0]> = {}) => ({
  compute: compute(),
  nodeInventory: inventory(),
  refreshing: false,
  stale: false,
  error: null,
  ...overrides,
});

describe("execution availability", () => {
  it("requires a current GPU device snapshot and a production lane", () => {
    const availability = resolveExecutionAvailability(input());

    expect(availability.byBackend.auto.gpu.enabled).toBe(true);
    expect(availability.byBackend.fdm.gpu.enabled).toBe(true);
    expect(availability.byBackend.fem.gpu.enabled).toBe(false);
    expect(availability.byBackend.hybrid.gpu.enabled).toBe(false);
    expect(availability.byBackend.auto.cpu.enabled).toBe(true);
  });

  it("does not infer a hybrid production lane from two concrete lanes", () => {
    const availability = resolveExecutionAvailability(input({
      compute: compute([
        lane("FDM", "GPU", "available"),
        lane("FEM", "GPU", "available"),
      ]),
    }));

    expect(availability.byBackend.hybrid.gpu.enabled).toBe(false);
    expect(availability.byBackend.hybrid.gpu.reason).toContain("explicitly advertised");
  });

  it.each([
    ["loading", { compute: undefined }],
    ["loading with no current proof", { nodeInventory: inventory({ resourceStatus: "loading", state: "unavailable" }) }],
    ["stale", { stale: true }],
    ["failed", { error: "telemetry failed" }],
    ["last-known device", { nodeInventory: inventory({ gpuStatus: "last_known" }) }],
    ["empty device list", { nodeInventory: inventory({ gpuCount: 0 }) }],
  ])("disables GPU for %s even when retained data has a GPU", (_label, overrides) => {
    const availability = resolveExecutionAvailability(input(overrides));

    expect(availability.byBackend.auto.gpu.enabled).toBe(false);
    expect(availability.byBackend.auto.gpu.reason).toBeTruthy();
  });

  it("keeps a confirmed current snapshot through a normal background refresh", () => {
    const availability = resolveExecutionAvailability(input({
      refreshing: true,
      nodeInventory: inventory({ resourceStatus: "stale" }),
    }));

    expect(availability.byBackend.auto.gpu.enabled).toBe(true);
  });

  it("does not enable CPU when the backend has no advertised CPU lane", () => {
    const availability = resolveExecutionAvailability(input({
      compute: compute([lane("FDM", "GPU", "available")]),
    }));

    expect(availability.byBackend.auto.cpu.enabled).toBe(false);
    expect(availability.byBackend.auto.gpu.enabled).toBe(true);
  });

  it("keeps CPU available when GPU detection has no current device", () => {
    const availability = resolveExecutionAvailability(input({
      nodeInventory: inventory({ gpuCount: 0 }),
    }));

    expect(availability.byBackend.auto.cpu.enabled).toBe(true);
    expect(availability.byBackend.auto.gpu.enabled).toBe(false);
  });
});

describe("standalone desktop script GPU", () => {
  const view: GpuInventoryView = {
    schema_version: "fullmag.platform_gpus.v1",
    status: "available",
    sample_time_unix_ms: 10_000,
    compiled_cuda_architectures: ["80-real", "80-virtual"],
    active_reservations: [],
    devices: [{
      host_index: 0, uuid: "GPU-0", name: "RTX", pci_bus_id: "01",
      compute_capability: "8.9", compute_capability_major: 8, compute_capability_minor: 9,
      memory_total_bytes: 4096, memory_free_bytes: 4096, memory_used_bytes: 0,
      utilization_gpu_percent: 0, utilization_memory_percent: 0,
      arch_compatible: true, policy_allowed: true, eligibility: "available",
      eligibility_reason: "available", score: 1,
    }],
  };
  const host: ComputeEnvironment = {
    ...compute(), source: "runtime",
    gpus: [{ ...compute().gpus[0], index: 0, uuid: "GPU-0" }],
  };
  const service = { configured: false, state: "not_configured" } as const;
  const local = {
    localScript: true, compute: host, inventoryAgeMs: 1200,
    service: { status: "ready", data: service },
    inventory: { status: "ready", data: view },
  } as const;
  const unprobed: ComputeNodeInventorySummary = {
    ...inventory({ state: "not_probed" }), nodeCount: 0, nodes: [],
  };

  it("allows local script overrides without qualifying managed profiles or missing lanes", () => {
    const source = input({ compute: host, nodeInventory: unprobed });
    const standalone = standaloneScriptGpuReady(local);
    expect(standalone).toBe(true);
    expect(resolveExecutionAvailability(source).byBackend.auto.gpu.enabled).toBe(false);
    const availability = resolveExecutionAvailability(source, standalone).byBackend;
    expect(availability.auto.gpu.enabled).toBe(true);
    expect(availability.fdm.gpu.enabled).toBe(true);
    expect(availability.fem.gpu.enabled).toBe(false);
    expect(availability.hybrid.gpu.enabled).toBe(false);
    for (const nodeInventory of [
      inventory({ state: "not_probed", sampleFreshness: "stale" }),
      { ...unprobed, refreshFailed: true },
      { ...unprobed, hasSnapshot: false },
      { ...unprobed, state: "unavailable" as const },
    ]) {
      expect(resolveExecutionAvailability({ ...source, nodeInventory }, standalone)
        .byBackend.auto.gpu.enabled).toBe(false);
    }
    expect(resolveExecutionAvailability({ ...source, stale: true }, standalone)
      .byBackend.auto.gpu.enabled).toBe(false);
  });

  it("requires a local script, explicit absence of the service and a fresh matching GPU", () => {
    const changes: Partial<Parameters<typeof standaloneScriptGpuReady>[0]>[] = [
      { localScript: false },
      { compute: { ...host, source: "desktop" } },
      { service: { ...local.service, data: null } },
      { service: { ...local.service, data: { configured: true, state: "ready" } } },
      { service: { ...local.service, data: { ...service, state: "unknown" } } },
      { service: { ...local.service, refreshError: new Error() } },
      { inventory: { ...local.inventory, refreshError: new Error() } },
      { inventory: { ...local.inventory, status: "error" } },
      { inventory: { ...local.inventory, data: { ...view, compiled_cuda_architectures: [] } } },
      { inventoryAgeMs: 30_001 },
    ];
    for (const change of changes) expect(standaloneScriptGpuReady({ ...local, ...change })).toBe(false);
    const devices: Partial<GpuInventoryView["devices"][number]>[] = [
      { host_index: 1 }, { uuid: "GPU-1" }, { arch_compatible: false },
      { policy_allowed: false }, { eligibility: "reserved_by_other" },
      { eligibility: "masked_by_environment" }, { eligibility: "insufficient_vram" },
    ];
    for (const device of devices) {
      const data = { ...view, devices: [{ ...view.devices[0], ...device }] };
      expect(standaloneScriptGpuReady({ ...local, inventory: { ...local.inventory, data } })).toBe(false);
    }
  });
});
