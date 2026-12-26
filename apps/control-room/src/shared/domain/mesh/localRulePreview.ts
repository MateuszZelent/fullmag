import { woodpileMetrics, type WoodpileParams } from "../geometry/woodpile";
import type { LocalMeshRule, LocalMeshTarget } from "./localRules";

const isCrossing = (t: LocalMeshTarget) => t.kind === "layers" || t.kind === "crossing";

function matchesHit(rule: LocalMeshRule, hit: string) {
  const t = rule.target;
  return !rule.exclude?.includes(hit) && (t.kind === "crossing"
    ? t.hit_id === hit : t.layer == null || hit.startsWith("L" + t.layer + ":"));
}

/** Compare common nominal targets without expanding a large array of rods. */
function sharesCrossing(a: LocalMeshRule, b: LocalMeshRule, p: WoodpileParams) {
  const x = a.target;
  const y = b.target;
  if ((x.zone ?? "core") !== (y.zone ?? "core")) return false;
  const hit = x.hit_id ?? y.hit_id;
  if (hit) return matchesHit(a, hit) && matchesHit(b, hit);
  if (x.layer != null && y.layer != null && x.layer !== y.layer) return false;
  const layer = x.layer ?? y.layer;
  const total = (layer == null ? p.layers - 1 : 1) * p.rods_per_layer ** 2;
  const omitted = new Set([...(a.exclude ?? []), ...(b.exclude ?? [])]);
  const excluded = [...omitted].filter((id) => layer == null || id.startsWith("L" + layer + ":"));
  return total > excluded.length;
}

function sharedTarget(a: LocalMeshRule, b: LocalMeshRule, p: WoodpileParams | null) {
  const x = a.target;
  const y = b.target;
  if (p && isCrossing(x) && isCrossing(y)) return sharesCrossing(a, b, p);
  if (x.kind === "object" && y.kind === "object") return true;
  if (x.kind === "region" && y.kind === "region") return x.region_id === y.region_id;
  if (!x.center || !y.center || a.frame !== b.frame) return false;
  const d = x.center.map((v, i) => Math.abs(v - y.center![i]));
  if (x.kind === "box" && y.kind === "box") {
    return d.every((v, i) => 2 * v < x.size![i] + y.size![i]);
  }
  if (x.kind === "ball" && y.kind === "ball") return Math.hypot(...d) < x.radius! + y.radius!;
  const box = x.kind === "box" ? x : y;
  const ball = x.kind === "ball" ? x : y;
  if (box.kind !== "box" || ball.kind !== "ball") return false;
  return Math.hypot(...d.map((v, i) => Math.max(0, v - box.size![i] / 2))) < ball.radius!;
}

function targetCount(t: LocalMeshTarget, p: WoodpileParams | null) {
  if (p && t.kind === "layers") return (t.layer == null ? p.layers - 1 : 1) * p.rods_per_layer ** 2;
  if (p && t.kind === "caps") return 2 * p.rods_per_layer * (t.layer == null ? p.layers : 1);
  return 1;
}

function zoneVolume(rule: LocalMeshRule, p: WoodpileParams | null) {
  const t = rule.target;
  if (t.kind === "box") return t.size!.reduce((v, n) => v * n, 1);
  if (t.kind === "cylinder") return Math.PI * t.radius! ** 2 * t.height!;
  if (t.kind === "surface") return Math.PI * t.radius! ** 2 * (t.thickness ?? rule.hmax);
  if (t.kind === "edge") {
    const length = Math.hypot(...t.end!.map((n, i) => n - t.center![i]));
    return Math.PI * t.radius! ** 2 * (length + 4 * t.radius! / 3);
  }
  let radius: number | undefined;
  if (t.kind === "point" || t.kind === "ball") radius = t.radius ?? rule.hmax;
  if (p && t.kind === "caps") radius = t.radius ?? Math.max(p.radius, p.half_height);
  if (p && isCrossing(t) && t.zone !== "rim") radius = t.radius ?? (woodpileMetrics(p).width / 2 || p.radius / 2);
  return radius ? 4 * Math.PI * radius ** 3 / 3 : null;
}

export function minimumSizeConflict(
  rules: readonly LocalMeshRule[], minimum: number | null, p: WoodpileParams | null,
) {
  if (!minimum || minimum <= 0) return null;
  for (const rule of rules) {
    const t = rule.target;
    if (!rule.enabled || t.zone === "air") continue;
    const thickness = t.thickness ?? p?.shell_thickness;
    const wall = thickness && t.through_thickness_elements ? thickness / t.through_thickness_elements : Infinity;
    const overrides = Object.values(rule.overrides ?? {});
    const useDefault = targetCount(t, p) > (rule.exclude?.length ?? 0) + overrides.length;
    if ((useDefault && rule.hmax < minimum) || wall < minimum || overrides.some((v) => v < minimum)) {
      return rule.name + " requires a size below the object minimum of " +
        Number((minimum * 1e9).toPrecision(6)) + " nm. Lower the minimum or adjust the rule.";
    }
  }
  return null;
}

/** Requires a validated rule set. V/h³ is a scale estimate, without clipping,
 * transition zones, overlap corrections or any assumed tetrahedron shape. */
export function localRuleSummary(
  rule: LocalMeshRule, rules: readonly LocalMeshRule[], p: WoodpileParams | null,
) {
  const expected = targetCount(rule.target, p);
  const selected = expected - (rule.exclude?.length ?? 0);
  const overlaps = rules.filter((r) => r.id !== rule.id && r.enabled && sharedTarget(rule, r, p));
  const volume = zoneVolume(rule, p);
  const overrides = Object.values(rule.overrides ?? {});
  const units = volume == null ? null : volume * (
    (selected - overrides.length) / rule.hmax ** 3 +
    overrides.reduce((sum, h) => sum + 1 / h ** 3, 0)
  );
  return { expected, selected, overlaps, volumeUnits: Number.isFinite(units) ? units : null };
}
