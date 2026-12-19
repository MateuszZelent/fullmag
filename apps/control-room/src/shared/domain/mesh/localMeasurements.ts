import type { MeshRealizedSizeFieldsResource } from "@/kernel/api/apiTypes";

type SizeField = NonNullable<MeshRealizedSizeFieldsResource["realized_size_fields"]["fields"]>[number];
export type LocalField = SizeField & { rule_id: string };
export type MeasurementLevel = {
  generationId: string;
  inputSha256: string | null;
  fields: LocalField[];
};

function record(v: unknown): v is Record<string, unknown> {
  return v != null && typeof v === "object" && !Array.isArray(v);
}

const text = (v: unknown): v is string => typeof v === "string" && v.trim().length > 0;

export function currentMeasurementLevel(
  generationId: unknown, inputSha256: unknown, fields: unknown,
): MeasurementLevel | null {
  if (!text(generationId) || !Array.isArray(fields)) return null;
  const local = fields.filter((f): f is LocalField =>
    record(f) && text(f.rule_id) && text(f.kind) && text(f.status));
  return local.length ? {
    generationId, inputSha256: text(inputSha256) ? inputSha256 : null, fields: local,
  } : null;
}

/** Build history is chronological and may include failed or repeated builds.
 * A mesh generation is the identity. Never compare a generation to itself. */
export function localMeasurementHistory(history: unknown, current: string): MeasurementLevel[] {
  const results = new Map<string, MeasurementLevel>();
  if (!Array.isArray(history)) return [];
  for (const entry of history) {
    if (!record(entry) || entry.status !== "completed" || entry.mesh_generation_id === current) continue;
    const provenance = entry.mesh_provenance;
    const report = record(provenance) ? provenance.shared_domain_build_report : null;
    if (!record(report)) continue;
    const level = currentMeasurementLevel(entry.mesh_generation_id, entry.input_sha256, report.size_fields_realized);
    if (level) results.set(level.generationId, level);
  }
  return [...results.values()].reverse();
}

function p95(field?: LocalField) {
  const m = field?.measurement;
  return m?.metric === "tet4_longest_edge" && m.status === "measured" &&
    typeof m.p95_m === "number" && Number.isFinite(m.p95_m) && m.p95_m > 0 ? m.p95_m : null;
}

const cadGrading = new Set(["hmin", "growth", "effective_transition", "transition_by_side"]);

function canonicalTarget(target: Record<string, unknown> | null | undefined) {
  if (!target) return null;
  // A grading change is the variable under study. The geometric support,
  // entity fingerprint, scope and thickness must still identify the same ROI.
  const support = target.kind === "cad"
    ? Object.fromEntries(Object.entries(target).filter(([key]) => !cadGrading.has(key))) : target;
  return JSON.stringify(support, (_, v) => record(v)
    ? Object.fromEntries(Object.entries(v).sort(([a], [b]) => a.localeCompare(b))) : v);
}

export function compareLocalHit(field: LocalField, before?: MeasurementLevel) {
  const matches = text(field.owner_object_id) && text(field.hit_id) ? before?.fields.filter((f) =>
    f.owner_object_id === field.owner_object_id && f.rule_id === field.rule_id && f.hit_id === field.hit_id) : [];
  const previous = matches?.length === 1 ? matches[0] : undefined;
  const sameTarget = !!previous && !!field.resolved_target && !!field.measurement?.basis &&
    previous?.measurement?.basis === field.measurement.basis &&
    previous.pair_components === field.pair_components &&
    previous.pair_component_basis === field.pair_component_basis &&
    canonicalTarget(field.resolved_target) === canonicalTarget(previous.resolved_target);
  const prev = sameTarget ? p95(previous) : null;
  const next = p95(field);
  return { previous, p95DeltaM: prev == null || next == null ? null : next - prev };
}

/** A local mesh comparison does not imply convergence of any solved observable. */
export function localMeasurementReport(current: MeasurementLevel, before?: MeasurementLevel) {
  const levels = before && before.generationId !== current.generationId ? [before, current] : [current];
  return {
    schema: "fullmag.local-mesh-measurements.v1",
    units: { length: "m", mean_ratio: "1" },
    levels: levels.map((level) => ({
      generation_id: level.generationId,
      input_sha256: level.inputSha256,
      size_fields_realized: level.fields,
    })),
  };
}
