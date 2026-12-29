import type { LocalMeshRule } from "./localRules";

type Grain = { id: string; material_ref?: string | null; role?: string | null; name?: string | null };
type Selection = {
  objects: readonly Grain[];
  objectId: string;
  otherMaterial: string;
  exclude: readonly string[];
};

export const MAX_MATERIAL_PAIRS = 4096;

export function materialGroups(objects: readonly Grain[]) {
  const groups = new Map<string, Grain[]>();
  for (const object of objects) {
    const material = object.material_ref;
    if (object.role !== "magnet" || !material?.trim() || material === "unassigned") continue;
    const group = groups.get(material) ?? [];
    group.push(object);
    groups.set(material, group);
  }
  return groups;
}

/** Expand once at the user's request. The stored policy contains exact object
 * identities, even if a material or display name changes after Apply. */
export function materialPairRules({
  objects, objectId, otherMaterial, exclude, hmax,
}: Selection & { hmax: number }): LocalMeshRule[] {
  const groups = materialGroups(objects);
  const own = objects.find((o) => o.id === objectId && o.role === "magnet")?.material_ref;
  if (!own || otherMaterial === own) throw new Error("Choose two different assigned materials.");
  if (!(hmax > 0) || !Number.isFinite(hmax)) throw new Error("Enter a positive maximum size.");
  const a = groups.get(own) ?? [];
  const b = groups.get(otherMaterial) ?? [];
  const ids = new Set([...a, ...b].map((o) => o.id));
  const omitted = new Set(exclude);
  if (ids.size !== a.length + b.length || omitted.size !== exclude.length || exclude.some((id) => !ids.has(id))) {
    throw new Error("Check the object IDs and exclusions for these two materials.");
  }
  const first = a.filter((o) => !omitted.has(o.id));
  const second = b.filter((o) => !omitted.has(o.id));
  if (!first.length || !second.length) throw new Error("Include at least one object of each material.");
  if (first.length * second.length > MAX_MATERIAL_PAIRS) {
    throw new Error("Exclude objects to stay within " + MAX_MATERIAL_PAIRS + " candidate pairs.");
  }
  return first.flatMap((left) => second.map((right): LocalMeshRule => ({
    id: crypto.randomUUID(),
    name: (left.name || left.id) + " / " + (right.name || right.id),
    hmax, transition: 0, enabled: true, frame: "world",
    target: { kind: "pair", first_id: left.id, other_id: right.id, shared_only: true },
  })));
}
