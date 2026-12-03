import { describe, expect, it } from "vitest";

import {
  DEFAULT_GPU_SELECTION_DRAFT,
  formatGpuBytesToGiB,
  formatGpuShortName,
  gpuSelectionDraftFromWire,
  gpuSelectionDraftToWire,
  isGpuDeviceManuallySelectable,
  resolveGpuDeviceBadge,
  summarizeGpuSelection,
  validateGpuSelectionDraft,
  type GpuInventoryView,
} from "./gpuSelectionModel";

const GIB = 1024 ** 3;
const GPU0 = "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f";
const GPU1 = "GPU-29800bbf-865d-2464-c143-8caef386f74a";
const GPU2 = "GPU-51cf02ae-8254-00fd-d535-c0b492a42a1f";

const SAMPLE_INVENTORY: GpuInventoryView = {
  schema_version: "fullmag.platform_gpus.v1",
  status: "available",
  sample_time_unix_ms: 1_700_000_000_000,
  compiled_cuda_architectures: ["86-real"],
  recommended_gpu_uuid: GPU0,
  recommendation_reason: "Selected [0] RTX 3080 via policy 'auto' (8.0/10.0 GiB free, 12% load)",
  active_reservations: [],
  devices: [
    {
      uuid: GPU0,
      host_index: 0,
      cuda_ordinal: 0,
      name: "NVIDIA GeForce RTX 3080",
      pci_bus_id: "00000000:01:00.0",
      compute_capability: "8.6",
      compute_capability_major: 8,
      compute_capability_minor: 6,
      memory_total_bytes: 10 * GIB,
      memory_free_bytes: 8 * GIB,
      memory_used_bytes: 2 * GIB,
      utilization_gpu_percent: 12,
      utilization_memory_percent: 10,
      temperature_c: 48,
      arch_compatible: true,
      policy_allowed: true,
      eligibility: "available",
      eligibility_reason: "Available",
      score: 92,
      reservation: null,
    },
    {
      uuid: GPU1,
      host_index: 1,
      cuda_ordinal: null,
      name: "NVIDIA GeForce RTX 2080 Ti",
      pci_bus_id: "00000000:02:00.0",
      compute_capability: "7.5",
      compute_capability_major: 7,
      compute_capability_minor: 5,
      memory_total_bytes: 11 * GIB,
      memory_free_bytes: 10 * GIB,
      memory_used_bytes: 1 * GIB,
      utilization_gpu_percent: 4,
      utilization_memory_percent: 3,
      temperature_c: 40,
      arch_compatible: false,
      arch_compatibility_reason: "GPU sm_75 is incompatible with compiled CUDA target 86-real",
      policy_allowed: true,
      eligibility: "incompatible_architecture",
      eligibility_reason: "GPU sm_75 is incompatible with compiled CUDA target 86-real",
      score: 0,
      reservation: null,
    },
    {
      uuid: GPU2,
      host_index: 2,
      cuda_ordinal: 1,
      name: "NVIDIA GeForce RTX 3080",
      pci_bus_id: "00000000:03:00.0",
      compute_capability: "8.6",
      compute_capability_major: 8,
      compute_capability_minor: 6,
      memory_total_bytes: 10 * GIB,
      memory_free_bytes: 9 * GIB,
      memory_used_bytes: 1 * GIB,
      utilization_gpu_percent: 0,
      utilization_memory_percent: 0,
      temperature_c: 39,
      arch_compatible: true,
      policy_allowed: true,
      eligibility: "reserved_by_other",
      eligibility_reason: "Reserved by session 'Other Study'",
      score: 0,
      reservation: {
        reservation_id: "res-other",
        gpu_uuid: GPU2,
        gpu_name: "NVIDIA GeForce RTX 3080",
        owner_kind: "session",
        owner_id: "session-other",
        owner_label: "Other Study",
        created_at_unix_ms: 1_700_000_000_000,
        heartbeat_at_unix_ms: 1_700_000_000_000,
        expires_at_unix_ms: 1_700_000_900_000,
      },
    },
  ],
};

describe("gpuSelectionModel", () => {
  it("formats GiB and strips verbose NVIDIA GeForce prefixes", () => {
    expect(formatGpuBytesToGiB(10 * GIB)).toBe("10.0 GiB");
    expect(formatGpuShortName("NVIDIA GeForce RTX 3080")).toBe("RTX 3080");
  });

  it("distinguishes recommended, incompatible sm_75, and reserved-by-other GPUs", () => {
    expect(resolveGpuDeviceBadge(SAMPLE_INVENTORY.devices[0]!, GPU0)).toEqual({
      label: "Recommended",
      tone: "accent",
    });
    expect(resolveGpuDeviceBadge(SAMPLE_INVENTORY.devices[1]!, GPU0)).toEqual({
      label: "sm_75 incompatible",
      tone: "err",
    });
    expect(resolveGpuDeviceBadge(SAMPLE_INVENTORY.devices[2]!, GPU0)).toEqual({
      label: "Reserved · Other Study",
      tone: "warn",
    });
    expect(isGpuDeviceManuallySelectable(SAMPLE_INVENTORY.devices[0]!)).toBe(true);
    expect(isGpuDeviceManuallySelectable(SAMPLE_INVENTORY.devices[1]!)).toBe(false);
    expect(isGpuDeviceManuallySelectable(SAMPLE_INVENTORY.devices[2]!)).toBe(false);
    expect(
      isGpuDeviceManuallySelectable(SAMPLE_INVENTORY.devices[2]!, "session-other"),
    ).toBe(true);
  });

  it("validates required/pool selection and rejects incompatible GPU pins", () => {
    expect(validateGpuSelectionDraft(DEFAULT_GPU_SELECTION_DRAFT, SAMPLE_INVENTORY)).toBeNull();
    expect(
      validateGpuSelectionDraft(
        { ...DEFAULT_GPU_SELECTION_DRAFT, selector: "required", deviceUuids: [GPU1] },
        SAMPLE_INVENTORY,
      ),
    ).toContain("sm_75");
    expect(
      validateGpuSelectionDraft(
        { ...DEFAULT_GPU_SELECTION_DRAFT, minVramGiB: "-2" },
        SAMPLE_INVENTORY,
      ),
    ).toContain("positive");
  });

  it("round-trips draft <-> wire payload cleanly", () => {
    const draft = {
      selector: "allow_list" as const,
      deviceUuids: [GPU0],
      selectionPolicy: "most_free_vram" as const,
      allocationMode: "session_reserved" as const,
      minVramGiB: "6",
    };
    const wire = gpuSelectionDraftToWire(draft);
    expect(wire).toEqual({
      selector: "allow_list",
      device_uuids: [GPU0],
      selection_policy: "most_free_vram",
      allocation_mode: "session_reserved",
      vram_per_device_bytes: 6 * GIB,
    });
    expect(gpuSelectionDraftFromWire(wire)).toEqual(draft);
    expect(summarizeGpuSelection(draft, SAMPLE_INVENTORY)).toBe("Pool (1 GPUs)");
  });
});
