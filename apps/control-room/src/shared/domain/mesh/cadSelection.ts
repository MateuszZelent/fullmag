/** Stable CAD identifiers and predicates operate on the committed scene in SI.
 * They are independent of tessellation and mesh element indices. */
export const cadLevels = { edge: "Edge", boundary: "Boundary", domain: "Domain", vertex: "Vertex" } as const;
export type CadLevel = keyof typeof cadLevels;
export type CadMode = "all" | "object" | "manual" | "sharp" | "intersection" | "material";
export type CadAction = "add" | "exclude";
export interface CadTarget {
  kind: "cad";
  level: CadLevel;
  mode: CadMode;
  include: string[];
  exclude: string[];
  angle_deg: number;
  hmin: number;
  thickness: number;
  growth: number;
  scope: "material" | "air" | "both";
}
export interface CadEntity {
  id: string;
  level: CadLevel;
  object_ids: string[];
  angle_deg: number | null;
  intersection: boolean;
  material: boolean;
  seam: boolean;
  ambiguous: boolean;
  unavailable_reason?: string | null;
  offset: number;
  count: number;
}
export interface CadCatalog {
  revision: number;
  entities: CadEntity[];
  positions: Float64Array;
}

export function defaultCadTarget(hmax: number): CadTarget {
  return { kind: "cad", level: "edge", mode: "manual", include: [], exclude: [],
    angle_deg: 45, hmin: hmax / 2, thickness: 2 * hmax, growth: 1.3, scope: "both" };
}

export function cadModes(level: CadLevel): [CadMode, string][] {
  const name = { vertex: "Vertices", boundary: "Boundaries", domain: "Domains", edge: "Edges" }[level];
  const modes: [CadMode, string][] = [["manual", "Manual"], ["all", "All " + name], ["object", "Object " + name]];
  if (level === "edge") modes.push(["sharp", "Sharp Edges"], ["intersection", "Intersection Edges"]);
  modes.push(["material", level === "edge" ? "Material Boundary Edges" : "Material " + name]);
  return modes;
}

function uniqueIds(value: unknown): value is string[] {
  return Array.isArray(value) && value.every(id => typeof id === "string" && id.trim().length > 0) &&
    new Set(value).size === value.length;
}

const cadKeys = new Set(Object.keys(defaultCadTarget(1)));
export function validateCadTarget(t: Partial<CadTarget>, hmax: number, requireSelection = true): string | null {
  if (Object.keys(t).some(key => !cadKeys.has(key))) return "Unexpected CAD selector property.";
  if (!t.level || !Object.hasOwn(cadLevels, t.level) || !cadModes(t.level).some(([mode]) => mode === t.mode))
    return "Choose a supported CAD level and selection mode.";
  if (!t.scope || !["material", "air", "both"].includes(t.scope) || t.level === "domain" && t.scope === "air")
    return "Choose a valid CAD refinement scope. Domains cannot target air only.";
  if (typeof t.angle_deg !== "number" || !(t.angle_deg >= 0 && t.angle_deg <= 180)) return "Use a sharp angle from 0 to 180°.";
  if (!Number.isFinite(t.hmin) || !(t.hmin! > 0 && t.hmin! <= hmax)) return "Minimum size must be positive and no larger than maximum size.";
  if (!Number.isFinite(t.thickness) || !(t.thickness! > 0)) return "Enter a positive refinement thickness.";
  if (!Number.isFinite(t.growth) || !(t.growth! > 1)) return "Growth must be greater than 1.";
  if (!uniqueIds(t.include) || !uniqueIds(t.exclude)) return "Use unique CAD IDs in additions and exclusions.";
  const excluded = new Set(t.exclude);
  if (t.include.some(id => excluded.has(id))) return "A CAD entity cannot be both included and excluded.";
  if (requireSelection && t.mode === "manual" && t.include.length === 0) return "Select at least one CAD entity.";
  return null;
}

function matches(entity: CadEntity, t: CadTarget, ownerId: string): boolean {
  if (entity.seam) return false;
  switch (t.mode) {
    case "all": return true;
    case "object": return entity.object_ids.includes(ownerId);
    case "sharp": return entity.angle_deg != null && entity.angle_deg + 1e-8 >= t.angle_deg;
    case "intersection": return entity.intersection;
    case "material": return entity.material;
    default: return false;
  }
}

export function cadSelection(
  entities: readonly CadEntity[], t: CadTarget, ownerId: string, requireSelection = true,
) {
  const available = entities.filter(entity => entity.level === t.level);
  const added = new Set(t.include);
  const excluded = new Set(t.exclude);
  const absent = new Set([...added, ...excluded]);
  const selected = new Set<string>();
  let error: string | null = null;
  let eligible = 0;
  for (const entity of available) {
    const { id } = entity;
    absent.delete(id);
    if (entity.unavailable_reason) {
      if (added.has(id) || excluded.has(id)) error ??= id + " · " + entity.unavailable_reason;
      continue;
    }
    eligible++;
    const requested = matches(entity, t, ownerId) || added.has(id);
    if (entity.ambiguous && (requested || excluded.has(id))) {
      error ??= "Ambiguous CAD entity " + id + ". Change the selection or repair the geometry.";
      continue;
    }
    if (requested && !excluded.has(id)) selected.add(id);
  }
  if (absent.size) error = "Missing CAD entity " + absent.values().next().value + ". Review the selection after the geometry change.";
  if (!eligible && available.length) error ??= available[0].unavailable_reason ?? "No editable CAD entities.";
  if (requireSelection && !selected.size) error ??= available.length ? "Select at least one CAD entity." : "No CAD entities at this level.";
  return { available, selected, error, absent };
}

export function pickCadEntity(t: CadTarget, id: string, action: CadAction): CadTarget {
  const include = new Set(t.include);
  const exclude = new Set(t.exclude);
  if (action === "add") {
    exclude.delete(id);
    include.add(id);
  } else {
    include.delete(id);
    exclude.add(id);
  }
  return { ...t, include: [...include], exclude: [...exclude] };
}

export function cadRamp(t: CadTarget, hmax: number, transition: number, background: number | null) {
  if (t.level === "domain") return 0;
  if (!background || t.growth <= 1) return null;
  return Math.max(transition, (background - hmax) / (t.growth - 1));
}
