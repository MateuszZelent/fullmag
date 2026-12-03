/**
 * Pure TypeScript model and formatting helpers for Multi-GPU selection,
 * smart placement recommendations, and session-scoped reservations (ADR 0090).
 */

export type GpuSelectorMode = "any_compatible" | "required" | "allow_list";

export type GpuSelectionPolicy =
  | "auto"
  | "most_free_vram"
  | "least_utilized"
  | "highest_compute_capability";

export type GpuAllocationMode = "on_compute" | "session_reserved";

export type GpuEligibilityStatus =
  | "available"
  | "reserved_by_current_owner"
  | "reserved_by_other"
  | "busy_active_compute"
  | "incompatible_architecture"
  | "excluded_by_policy"
  | "masked_by_environment"
  | "insufficient_vram";

export interface GpuReservationInfo {
  readonly reservation_id: string;
  readonly gpu_uuid: string;
  readonly gpu_name: string;
  readonly gpu_ordinal_hint?: number | null;
  readonly owner_kind: "session" | "compute_run" | "python_script";
  readonly owner_id: string;
  readonly owner_label: string;
  readonly api_instance_id?: string | null;
  readonly created_at_unix_ms: number;
  readonly heartbeat_at_unix_ms: number;
  readonly expires_at_unix_ms: number;
}

export interface GpuInventoryDeviceView {
  readonly uuid: string;
  readonly host_index: number;
  readonly cuda_ordinal?: number | null;
  readonly name: string;
  readonly pci_bus_id: string;
  readonly compute_capability: string;
  readonly compute_capability_major: number;
  readonly compute_capability_minor: number;
  readonly memory_total_bytes: number;
  readonly memory_free_bytes: number;
  readonly memory_used_bytes: number;
  readonly utilization_gpu_percent: number;
  readonly utilization_memory_percent: number;
  readonly temperature_c?: number | null;
  readonly arch_compatible: boolean;
  readonly arch_compatibility_reason?: string | null;
  readonly policy_allowed: boolean;
  readonly eligibility: GpuEligibilityStatus;
  readonly eligibility_reason: string;
  readonly score: number;
  readonly reservation?: GpuReservationInfo | null;
}

export interface GpuInventoryView {
  readonly schema_version: string;
  readonly status: string;
  readonly reason?: string | null;
  readonly sample_time_unix_ms: number;
  readonly compiled_cuda_architectures: readonly string[];
  readonly cuda_visible_devices_mask?: string | null;
  readonly devices: readonly GpuInventoryDeviceView[];
  readonly active_reservations: readonly GpuReservationInfo[];
  readonly recommended_gpu_uuid?: string | null;
  readonly recommendation_reason?: string | null;
}

export interface GpuSelectionDraft {
  readonly selector: GpuSelectorMode;
  readonly deviceUuids: readonly string[];
  readonly selectionPolicy: GpuSelectionPolicy;
  readonly allocationMode: GpuAllocationMode;
  readonly minVramGiB: string;
}

export interface GpuSelectionWirePayload {
  readonly selector: GpuSelectorMode;
  readonly device_uuids: string[];
  readonly selection_policy: GpuSelectionPolicy;
  readonly allocation_mode: GpuAllocationMode;
  readonly vram_per_device_bytes?: number;
}

export const DEFAULT_GPU_SELECTION_DRAFT: GpuSelectionDraft = {
  selector: "any_compatible",
  deviceUuids: [],
  selectionPolicy: "auto",
  allocationMode: "on_compute",
  minVramGiB: "",
};

export const GPU_POLICY_OPTIONS: readonly {
  readonly value: GpuSelectionPolicy;
  readonly label: string;
  readonly description: string;
}[] = [
  {
    value: "auto",
    label: "Smart Balanced (Auto)",
    description: "Balances free VRAM, low compute load, and architecture capability.",
  },
  {
    value: "most_free_vram",
    label: "Most Free VRAM",
    description: "Prioritizes the GPU with the largest available video memory.",
  },
  {
    value: "least_utilized",
    label: "Least Utilized",
    description: "Prioritizes the quietest GPU with the lowest compute and memory load.",
  },
  {
    value: "highest_compute_capability",
    label: "Highest Compute Capability",
    description: "Prefers the newest GPU architecture (highest sm_XX).",
  },
];

const GIB = 1024 ** 3;

export function formatGpuBytesToGiB(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0.0 GiB";
  return `${(bytes / GIB).toFixed(1)} GiB`;
}

export function formatShortGpuUuid(uuid: string): string {
  const trimmed = uuid.trim();
  if (trimmed.length <= 16) return trimmed;
  return `${trimmed.slice(0, 12)}…${trimmed.slice(-4)}`;
}

export function formatGpuShortName(name: string): string {
  return name
    .replace(/^NVIDIA\s+GeForce\s+/i, "")
    .replace(/^NVIDIA\s+/i, "")
    .trim();
}

export function gpuMemoryUsedPercent(device: GpuInventoryDeviceView): number {
  if (!device.memory_total_bytes || device.memory_total_bytes <= 0) return 0;
  return Math.max(
    0,
    Math.min(100, (device.memory_used_bytes / device.memory_total_bytes) * 100),
  );
}

export type GpuDeviceBadgeTone = "accent" | "ok" | "warn" | "err" | "muted";

export interface GpuDeviceBadge {
  readonly label: string;
  readonly tone: GpuDeviceBadgeTone;
}

export function resolveGpuDeviceBadge(
  device: GpuInventoryDeviceView,
  recommendedUuid: string | null | undefined,
  currentSessionId?: string | null,
): GpuDeviceBadge {
  if (!device.arch_compatible) {
    return {
      label: `sm_${device.compute_capability_major}${device.compute_capability_minor} incompatible`,
      tone: "err",
    };
  }
  if (!device.policy_allowed) {
    return { label: "Excluded by policy", tone: "muted" };
  }
  if (device.eligibility === "masked_by_environment") {
    return { label: "Hidden by env", tone: "muted" };
  }
  if (device.reservation) {
    if (
      device.eligibility === "reserved_by_current_owner" ||
      (currentSessionId && device.reservation.owner_id === currentSessionId)
    ) {
      return { label: "Reserved · This session", tone: "ok" };
    }
    return {
      label:
        device.reservation.owner_kind === "compute_run"
          ? "Busy · Compute"
          : `Reserved · ${device.reservation.owner_label}`,
      tone: "warn",
    };
  }
  if (device.eligibility === "insufficient_vram") {
    return { label: "Insufficient VRAM", tone: "warn" };
  }
  if (recommendedUuid && device.uuid === recommendedUuid) {
    return { label: "Recommended", tone: "accent" };
  }
  return { label: "Available", tone: "ok" };
}

export function isGpuDeviceManuallySelectable(
  device: GpuInventoryDeviceView,
  currentSessionId?: string | null,
): boolean {
  if (!device.arch_compatible || !device.policy_allowed) return false;
  if (device.eligibility === "masked_by_environment") return false;
  if (device.reservation) {
    if (
      device.eligibility === "reserved_by_current_owner" ||
      (currentSessionId && device.reservation.owner_id === currentSessionId)
    ) {
      return true;
    }
    return false;
  }
  return true;
}

export function parseMinVramGiB(text: string): {
  readonly bytes: number | undefined;
  readonly error: string | null;
} {
  const trimmed = text.trim();
  if (!trimmed) return { bytes: undefined, error: null };
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed) || parsed <= 0) {
    return { bytes: undefined, error: "Enter a positive GiB value (e.g. 4 or 8)." };
  }
  if (parsed > 1024) {
    return { bytes: undefined, error: "Minimum VRAM must be at most 1024 GiB." };
  }
  return { bytes: Math.round(parsed * GIB), error: null };
}

export function validateGpuSelectionDraft(
  draft: GpuSelectionDraft,
  inventory: GpuInventoryView | null | undefined,
  currentSessionId?: string | null,
): string | null {
  const vram = parseMinVramGiB(draft.minVramGiB);
  if (vram.error) return vram.error;

  if (draft.selector === "required" && draft.deviceUuids.length !== 1) {
    return "Select one compatible GPU to pin this simulation.";
  }
  if (draft.selector === "allow_list" && draft.deviceUuids.length === 0) {
    return "Select at least one compatible GPU for the candidate pool.";
  }

  if (inventory && inventory.devices.length > 0) {
    const byUuid = new Map(inventory.devices.map((d) => [d.uuid, d]));
    if (draft.selector === "required" || draft.selector === "allow_list") {
      for (const uuid of draft.deviceUuids) {
        const dev = byUuid.get(uuid);
        if (!dev) {
          return `Selected GPU ${formatShortGpuUuid(uuid)} is not present on this host.`;
        }
        if (!dev.arch_compatible) {
          return (
            dev.arch_compatibility_reason ??
            `${dev.name} (sm_${dev.compute_capability_major}${dev.compute_capability_minor}) is incompatible with the compiled CUDA build.`
          );
        }
        if (!isGpuDeviceManuallySelectable(dev, currentSessionId)) {
          return `${dev.name} is currently unavailable: ${dev.eligibility_reason}.`;
        }
      }
    } else {
      const anyEligible = inventory.devices.some((d) =>
        isGpuDeviceManuallySelectable(d, currentSessionId),
      );
      if (!anyEligible) {
        return (
          inventory.recommendation_reason ??
          "No compatible free GPU is currently available on this host."
        );
      }
    }
  }
  return null;
}

export function gpuSelectionDraftToWire(
  draft: GpuSelectionDraft,
): GpuSelectionWirePayload {
  const vram = parseMinVramGiB(draft.minVramGiB);
  return {
    selector: draft.selector,
    device_uuids: draft.selector === "any_compatible" ? [] : [...draft.deviceUuids],
    selection_policy: draft.selectionPolicy,
    allocation_mode: draft.allocationMode,
    ...(vram.bytes !== undefined ? { vram_per_device_bytes: vram.bytes } : {}),
  };
}

export function gpuSelectionDraftFromWire(
  wire: Partial<GpuSelectionWirePayload> | null | undefined,
): GpuSelectionDraft {
  if (!wire) return DEFAULT_GPU_SELECTION_DRAFT;
  const selector: GpuSelectorMode =
    wire.selector === "required" || wire.selector === "allow_list"
      ? wire.selector
      : "any_compatible";
  const selectionPolicy: GpuSelectionPolicy =
    wire.selection_policy === "most_free_vram" ||
    wire.selection_policy === "least_utilized" ||
    wire.selection_policy === "highest_compute_capability"
      ? wire.selection_policy
      : "auto";
  const allocationMode: GpuAllocationMode =
    wire.allocation_mode === "session_reserved" ? "session_reserved" : "on_compute";
  const deviceUuids = Array.isArray(wire.device_uuids)
    ? wire.device_uuids.filter((id): id is string => typeof id === "string" && id.length > 0)
    : [];
  const minVramGiB =
    typeof wire.vram_per_device_bytes === "number" && wire.vram_per_device_bytes > 0
      ? Number((wire.vram_per_device_bytes / GIB).toFixed(2)).toString()
      : "";
  return {
    selector,
    deviceUuids,
    selectionPolicy,
    allocationMode,
    minVramGiB,
  };
}

export function gpuSelectionDraftsEqual(
  a: GpuSelectionDraft,
  b: GpuSelectionDraft,
): boolean {
  return (
    a.selector === b.selector &&
    a.selectionPolicy === b.selectionPolicy &&
    a.allocationMode === b.allocationMode &&
    a.minVramGiB.trim() === b.minVramGiB.trim() &&
    a.deviceUuids.length === b.deviceUuids.length &&
    a.deviceUuids.every((uuid, index) => uuid === b.deviceUuids[index])
  );
}

export function summarizeGpuSelection(
  draft: GpuSelectionDraft,
  inventory: GpuInventoryView | null | undefined,
): string {
  const byUuid = new Map((inventory?.devices ?? []).map((d) => [d.uuid, d]));
  if (draft.selector === "required" && draft.deviceUuids[0]) {
    const dev = byUuid.get(draft.deviceUuids[0]);
    return dev
      ? `GPU ${dev.host_index}: ${formatGpuShortName(dev.name)}`
      : formatShortGpuUuid(draft.deviceUuids[0]);
  }
  if (draft.selector === "allow_list" && draft.deviceUuids.length > 0) {
    return `Pool (${draft.deviceUuids.length} GPUs)`;
  }
  const policyLabel =
    draft.selectionPolicy === "most_free_vram"
      ? "Most Free VRAM"
      : draft.selectionPolicy === "least_utilized"
        ? "Least Utilized"
        : draft.selectionPolicy === "highest_compute_capability"
          ? "Highest CC"
          : "Smart Auto";
  return policyLabel;
}
