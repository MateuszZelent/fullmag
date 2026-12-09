/** @typedef {import("@testlab/contracts").GpuDeviceDescriptor} GpuDevice */

/** @param {GpuDevice[]} devices @param {string} token */
function matchDevice(devices, token, localOrdinals = false) {
  if (/^\d+$/.test(token)) {
    const index = Number(token);
    if (!localOrdinals) return devices.find((gpu) => gpu.index === index);
    if (devices.length > 1 && devices.some((gpu) => gpu.index == null)) return undefined;
    return devices[index];
  }
  if (!/^(GPU|MIG)-.+/.test(token)) return undefined;
  const id = token.toLowerCase();
  const exact = devices.find((gpu) => gpu.uuid.toLowerCase() === id);
  if (exact) return exact;
  const matches = devices.filter((gpu) => gpu.uuid.toLowerCase().startsWith(id));
  return matches.length === 1 ? matches[0] : undefined;
}

/** NVIDIA container grants select a set of host devices, without changing their order.
 * @param {GpuDevice[]} inventory @param {string | null | undefined} mask */
function nvidiaGrant(inventory, mask) {
  if (mask == null || mask.trim() === "all") return inventory;
  const selected = new Set();
  for (const token of mask.split(",").map((part) => part.trim()).filter(Boolean)) {
    const device = matchDevice(inventory, token);
    if (!device) return [];
    selected.add(device.uuid);
  }
  return inventory.filter((device) => selected.has(device.uuid));
}

/** CUDA enumerates only the valid prefix of its ordered selectors.
 * @param {GpuDevice[]} devices @param {string | null | undefined} mask */
function cudaVisible(devices, mask, localOrdinals = false) {
  if (mask == null) return devices;
  const selected = [];
  const seen = new Set();
  // The driver chooses one selector syntax from the first token. Switching forms ends enumeration.
  const uuidPrefix = ["GPU-", "MIG-"].find((prefix) => mask.startsWith(prefix));
  for (const part of mask.split(",")) {
    let token;
    if (uuidPrefix) {
      if (!part.startsWith(uuidPrefix)) break;
      token = part.trimEnd();
    } else {
      const ordinal = /^\s*[+-]?\d+/.exec(part);
      if (!ordinal) break;
      token = String(Number(ordinal[0]));
    }
    const device = matchDevice(devices, token, localOrdinals);
    if (!device) break;
    if (seen.has(device.uuid)) return [];
    seen.add(device.uuid);
    selected.push(device);
  }
  return selected;
}

/** @param {string} csvOutput @param {string | null} [visibilityFilter] */
export function parseNvidiaSmiGpuList(csvOutput, visibilityFilter) {
  /** @type {GpuDevice[]} */
  const parsed = [];
  const seenUuids = new Set();
  for (const rawLine of csvOutput.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    const parts = line.split(",").map((p) => p.trim());
    if (parts.length < 3) continue;
    const indexNum = /^\d+$/.test(parts[0]) ? Number(parts[0]) : NaN;
    const uuid = parts[1];
    if (!uuid || seenUuids.has(uuid)) continue;
    const hasMemoryField = parts.length >= 4;
    const vramNum = hasMemoryField ? Number(parts[parts.length - 1]) : Number.NaN;
    const model = (hasMemoryField ? parts.slice(2, -1) : parts.slice(2)).join(", ").trim() || "NVIDIA GPU";
    seenUuids.add(uuid);
    parsed.push({
      uuid,
      model,
      index: Number.isInteger(indexNum) && indexNum >= 0 ? indexNum : null,
      vram_total_mb: Number.isFinite(vramNum) && vramNum > 0 ? Math.round(vramNum) : null,
    });
  }

  return cudaVisible(parsed, visibilityFilter);
}

/** Intersect the live/override inventory and both host grants by physical UUID before CUDA enumeration.
 * @param {GpuDevice[]} inventory
 * @param {Record<string, string | undefined>} env
 * @param {GpuDevice[]} [hostInventory] Inventory used to resolve host-facing indices and UUID prefixes.
 * @param {string[]} [deviceIds] Explicit NVIDIA DeviceRequest IDs from Docker inspect.
 */
export function applyGpuVisibility(inventory, env, hostInventory = inventory, deviceIds = []) {
  const capabilities = env.NVIDIA_DRIVER_CAPABILITIES?.trim();
  if (capabilities && !capabilities.split(",").some((cap) => ["compute", "all"].includes(cap.trim()))) return [];
  const nvidia = nvidiaGrant(hostInventory, env.NVIDIA_VISIBLE_DEVICES);
  const docker = nvidiaGrant(hostInventory, deviceIds.length ? deviceIds.join(",") : null);
  const granted = inventory.filter((gpu) =>
    nvidia.some((allowed) => allowed.uuid === gpu.uuid) && docker.some((allowed) => allowed.uuid === gpu.uuid));
  const localOrdinals = granted.length !== inventory.length;
  if (localOrdinals) granted.sort((a, b) => (a.index ?? Infinity) - (b.index ?? Infinity));
  return cudaVisible(granted, env.CUDA_VISIBLE_DEVICES, localOrdinals);
}
