import type { SceneResource } from "@/kernel/api/apiTypes";

const NON_ZERO_ANISOTROPY_KEYS = [
  "Ku1",
  "ku1",
  "Ku2",
  "ku2",
  "Kc1",
  "kc1",
  "Kc2",
  "kc2",
] as const;

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function hasNonZeroAnisotropy(properties: unknown): boolean {
  const rec = asRecord(properties);
  if (!rec) return false;
  return NON_ZERO_ANISOTROPY_KEYS.some((key) => {
    const raw = rec[key];
    return typeof raw === "number" && Number.isFinite(raw) && raw !== 0;
  });
}

/**
 * Returns `false` only when a full `SceneResource` explicitly shows magnetic
 * objects with empty `physics_stack` arrays and no enabled global/material
 * physics terms (meaning `POST /model/syncs` is guaranteed to return
 * `400 scene_incomplete_physics`). Minimal test fixtures that omit
 * `physics_stack` return `true` so existing unit tests stay unaffected.
 */
export function sceneAllowsCanonicalScriptSync(
  scene: SceneResource | null | undefined,
): boolean {
  if (!scene) return true;
  const objects = Array.isArray(scene.objects) ? scene.objects : [];
  if (objects.length === 0) return false;

  const study = asRecord(scene.study);
  if (
    study?.exchange_enabled === true ||
    study?.demag_enabled === true ||
    (study?.external_field !== undefined && study?.external_field !== null) ||
    (study?.rotated_interfacial_dmi !== undefined &&
      study?.rotated_interfacial_dmi !== null)
  ) {
    return true;
  }
  const physicsMode = String(study?.physics_mode ?? "").trim().toLowerCase();
  if (
    physicsMode === "field_only" ||
    physicsMode === "antenna" ||
    physicsMode === "elastic_only"
  ) {
    return true;
  }

  // If any global/study physics terms or couplings exist, allow sync.
  const sceneRec = scene as unknown as Record<string, unknown>;
  for (const key of [
    "couplings",
    "field_drives",
    "current_modules",
    "elasticity_modules",
    "magnetoelastic_modules",
  ]) {
    const arr = sceneRec[key];
    if (Array.isArray(arr) && arr.length > 0) return true;
  }

  // Check material-level anisotropy properties.
  const materials = Array.isArray(scene.materials) ? scene.materials : [];
  if (materials.some((mat) => hasNonZeroAnisotropy(mat?.properties))) {
    return true;
  }

  let sawExplicitPhysicsStack = false;
  for (const obj of objects) {
    const role = String(obj?.role ?? "magnet").trim().toLowerCase();
    if (role !== "magnet" && role !== "ferromagnet" && role !== "magnetic") {
      return true;
    }
    const stack = obj?.physics_stack;
    if (!Array.isArray(stack)) {
      continue;
    }
    sawExplicitPhysicsStack = true;
    if (
      stack.some((entry) => {
        const rec = asRecord(entry);
        return rec !== null && rec.enabled !== false;
      })
    ) {
      return true;
    }
  }

  return !sawExplicitPhysicsStack;
}
