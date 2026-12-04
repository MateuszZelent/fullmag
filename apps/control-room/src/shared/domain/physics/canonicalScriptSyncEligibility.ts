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
 * Returns a user-readable reason when canonical rendering cannot safely run.
 * This catches both explicitly incomplete magnetic physics and references that
 * the SceneDocument renderer would reject before producing a script.
 */
export function canonicalScriptSyncPendingReason(
  scene: SceneResource | null | undefined,
): string | null {
  if (!scene) return null;
  const objects = Array.isArray(scene.objects) ? scene.objects : [];
  if (objects.length === 0) {
    return "Canonical script sync is pending until the scene contains an object.";
  }

  const sceneRec = scene as unknown as Record<string, unknown>;
  const rawAssets = sceneRec.magnetization_assets;
  const assetIds = Array.isArray(rawAssets)
    ? new Set(
        rawAssets
          .map((asset) => asRecord(asset)?.id)
          .filter((id): id is string => typeof id === "string" && id.trim().length > 0),
      )
    : null;

  for (const object of objects) {
    const role = String(object?.role ?? "magnet").trim().toLowerCase();
    if (role !== "magnet" && role !== "ferromagnet" && role !== "magnetic") continue;
    const objectRec = object as unknown as Record<string, unknown>;
    const reference = objectRec.magnetization_ref;
    if (
      typeof reference !== "string" ||
      reference.trim().length === 0 ||
      (assetIds !== null && !assetIds.has(reference))
    ) {
      return "Canonical script sync is pending until each magnetic object has a valid magnetization texture.";
    }
  }

  const study = asRecord(scene.study);
  if (
    study?.exchange_enabled === true ||
    study?.demag_enabled === true ||
    (study?.external_field !== undefined && study?.external_field !== null) ||
    (study?.rotated_interfacial_dmi !== undefined &&
      study?.rotated_interfacial_dmi !== null)
  ) {
    return null;
  }
  const physicsMode = String(study?.physics_mode ?? "").trim().toLowerCase();
  if (
    physicsMode === "field_only" ||
    physicsMode === "antenna" ||
    physicsMode === "elastic_only"
  ) {
    return null;
  }

  // If any global/study physics terms or couplings exist, allow sync.
  for (const key of [
    "couplings",
    "field_drives",
    "current_modules",
    "elasticity_modules",
    "magnetoelastic_modules",
  ]) {
    const arr = sceneRec[key];
    if (Array.isArray(arr) && arr.length > 0) return null;
  }

  // Check material-level anisotropy properties.
  const materials = Array.isArray(scene.materials) ? scene.materials : [];
  if (materials.some((mat) => hasNonZeroAnisotropy(mat?.properties))) {
    return null;
  }

  let sawExplicitPhysicsStack = false;
  for (const object of objects) {
    const role = String(object?.role ?? "magnet").trim().toLowerCase();
    if (role !== "magnet" && role !== "ferromagnet" && role !== "magnetic") {
      return null;
    }
    const stack = object?.physics_stack;
    if (!Array.isArray(stack)) continue;
    sawExplicitPhysicsStack = true;
    if (
      stack.some((entry) => {
        const rec = asRecord(entry);
        return rec !== null && rec.enabled !== false;
      })
    ) {
      return null;
    }
  }

  return sawExplicitPhysicsStack
    ? "Canonical script sync is pending until the scene has at least one interaction or material anisotropy."
    : null;
}

/**
 * Returns false when a full scene shows magnetic references or physics that
 * the canonical SceneDocument renderer cannot yet represent. Minimal fixtures
 * that omit physics_stack remain eligible when their other required references
 * are present.
 */
export function sceneAllowsCanonicalScriptSync(
  scene: SceneResource | null | undefined,
): boolean {
  return canonicalScriptSyncPendingReason(scene) === null;
}
