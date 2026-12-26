import {
  validateWoodpile, withWoodpilePenetration, woodpileMetrics, type WoodpileParams,
} from "../geometry/woodpile";
import { crossingSelection, type LocalMeshRule } from "./localRules";

/** Analytic preview in SI. Pair identities remain stable in a gap. A change
 * in contact state suspends the saved selector until an explicit rebind. */
export function woodpilePenetrationSeries(
  geometry: WoodpileParams, depths: readonly number[], rules: readonly LocalMeshRule[],
) {
  const selectors = rules
    .filter((r) => r.enabled && (r.target.kind === "crossing" || r.target.kind === "layers"))
    .map((rule) => ({ rule, selection: crossingSelection(rule, geometry) }));
  return depths.map((penetration_m) => {
    const spec = withWoodpilePenetration(geometry, penetration_m);
    const m = woodpileMetrics(spec);
    const reason = validateWoodpile(spec);
    const rebind_rule_ids: string[] = [];
    const missing_rule_ids: string[] = [];
    const rule_hits = Object.fromEntries(selectors.map(({ rule, selection }) => {
      const same = rule.target.state === m.state && rule.target.inner_state === m.inner_state;
      if (selection.error) missing_rule_ids.push(rule.id);
      else if (!same) rebind_rule_ids.push(rule.id);
      return [rule.id, same && !selection.error ? selection.count : 0] as const;
    }));
    return {
      penetration_m, axis_spacing_m: spec.axis_spacing, state: m.state, inner_state: m.inner_state ?? null,
      crossings: m.crossings, overlaps: m.state === "overlap" ? m.crossings : 0,
      width_m: m.width, area_m2: m.area, valid: !reason, reason,
      rule_hits, rebind_rule_ids, missing_rule_ids,
    };
  });
}
