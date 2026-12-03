import type { SceneResource } from "@/kernel/api/apiTypes";

type SceneObject = NonNullable<SceneResource["objects"]>[number];

export type SceneObjectPresentationRole =
  | "antenna"
  | "magnet"
  | "conductor"
  | "electrode"
  | "solid"
  | "auxiliary";

export function isTransportConductorRole(role: unknown): role is "conductor" | "electrode" {
  return role === "conductor" || role === "electrode";
}

export function isElasticSolidRole(role: unknown): role is "solid" {
  return typeof role === "string" && role.trim().toLowerCase() === "solid";
}

export function isMagneticRole(role: unknown): boolean {
  if (role == null || (typeof role === "string" && role.trim() === "")) {
    return true;
  }
  if (typeof role !== "string") return false;
  const normalized = role.trim().toLowerCase();
  return (
    normalized !== "solid" &&
    normalized !== "conductor" &&
    normalized !== "electrode" &&
    normalized !== "auxiliary" &&
    normalized !== "spacer_dielectric" &&
    normalized !== "antenna"
  );
}

export function resolveObjectMagneticModel(
  role: string | null | undefined,
): "magnetic" | "nonmagnetic" {
  return isMagneticRole(role) ? "magnetic" : "nonmagnetic";
}

export function allowsObjectMagneticControls(object: SceneObject | null | undefined): boolean {
  return !object?.role || object.role === "magnet"
    || (object.role === "antenna" && !hasEmptyObjectMagneticModel(object));
}

/** Proves only the absence of any authored magnetic configuration, not capabilities of a configured stack. */
export function hasEmptyObjectMagneticModel(object: SceneObject | null | undefined): boolean {
  return object != null && object.magnetization_ref == null
    && !object.physics_stack?.length
    && !Object.keys(object.region_overrides ?? {}).length
    && !object.material_parameter_fields?.length
    && !object.absorbing_boundary
    && !(object.regions ?? []).some((region) =>
      region.texture_override != null || Boolean(region.material_overrides?.length),
    );
}
