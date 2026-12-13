import type { FidelityCheckRecord } from "@testlab/contracts";

export const STATIC_DEMAG_CERTIFICATE = "portal_static_demag_v1";
const MU_0 = 4e-7 * Math.PI;

type JsonRecord = Record<string, unknown>;
type Vector = readonly [number, number, number];

interface StaticDemagEvidence {
  readonly bindings: readonly { key: string; stage_id: string; axis: number; m: readonly number[] }[];
  readonly checks: readonly FidelityCheckRecord[];
  readonly target: string | null;
  readonly series: JsonRecord | null;
  readonly observables: JsonRecord | null;
}

function object(value: unknown): JsonRecord {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as JsonRecord : {};
}

function vector(value: unknown): value is Vector {
  return Array.isArray(value) && value.length === 3 && [value[0], value[1], value[2]].every(Number.isFinite);
}

function invalidMeasurement({ bindings, checks, target, series, observables }: StaticDemagEvidence): string | null {
  if (!bindings.length) return "static_demag_bindings";
  const boundaries = series?.stage_boundaries;
  const count = new Set(bindings.map(b => b.stage_id)).size;
  if (!count || !observables || observables.stages_executed !== count ||
      !Array.isArray(boundaries) || boundaries.length !== count) return "static_demag_stages";
  if (series?.x_label !== "t" || series.x_unit !== "s" ||
      !Array.isArray(series.x) || series.x.length !== 1 || series.x[0] !== 0) return "static_demag_trace";

  const byId = new Map<string, FidelityCheckRecord>();
  for (const check of checks) {
    if (typeof check?.check_id !== "string" || !check.check_id.startsWith("static_field_probe_")) continue;
    if (byId.has(check.check_id)) return "static_demag_checks";
    byId.set(check.check_id, check);
  }
  if (byId.size !== count) return "static_demag_checks";

  // Equal timestamps collapse to one trace row. The individual native measurements
  // are preserved in stage_boundaries before the script's reporting hook runs.
  const runs = new Set<string>();
  const stages = new Map<string, { m: Vector; average: Vector }>();
  for (const [index, raw] of boundaries.entries()) {
    const { stage_id, run_id, start, end, static_field_probe } = object(raw);
    if (typeof stage_id !== "string" || !stage_id.trim() || stages.has(stage_id)) return "static_demag_stages";
    if (typeof run_id !== "string" || !run_id.trim() || run_id.startsWith("exec_") || runs.has(run_id) ||
        (index === count - 1 && run_id !== target)) return "static_demag_runs";
    runs.add(run_id);

    const check = byId.get("static_field_probe_" + stage_id);
    const sample = object(check?.observed);
    const m = sample.m;
    if (check?.passed !== true || check.severity !== "error" || sample.run_id !== run_id ||
        sample.accepted_solver_steps !== 0 || sample.time_s !== 0 || sample.step !== 0 || sample.dt_s !== 0 ||
        !vector(m)) return "static_field_probe_" + stage_id;
    for (const point of [object(start), object(end)]) {
      if (point.time !== 0 || point.mx !== m[0] || point.my !== m[1] || point.mz !== m[2]) return "static_demag_state";
    }

    const probe = object(static_field_probe);
    const volume = probe.magnetic_volume_m3;
    if (probe.quantity !== "H_demag" || probe.unit !== "A/m" || probe.time_s !== 0 || probe.step !== 0 ||
        typeof volume !== "number" || !Number.isFinite(volume) || volume <= 0 ||
        !vector(probe.average)) return "static_demag_field";
    stages.set(stage_id, { m, average: probe.average });
  }
  // Bind by stage ID because an expect can read a vector captured earlier.
  const keys = new Set<string>();
  for (const { key, stage_id, axis, m } of bindings) {
    const stage = stages.get(stage_id);
    if (!stage || !key || keys.has(key) || !Number.isInteger(axis) || axis < 0 || axis > 2 || !vector(m)) {
      return "static_demag_bindings";
    }
    keys.add(key);
    const norm = Math.hypot(...m);
    if (!Number.isFinite(norm) || norm === 0 ||
        Math.hypot(...m.map((v, i) => v / norm - stage.m[i]!)) > 1e-6) return "static_demag_direction";
    // Match the exact Python conversion. Physics tolerances apply only to the separate comparison with MuMax3.
    if (!Object.hasOwn(observables, key) || observables[key] !== MU_0 * stage.average[axis]!) {
      return "static_demag_observable_" + key;
    }
  }
  return null;
}

export function verifyStaticDemag(evidence: StaticDemagEvidence): FidelityCheckRecord {
  const reason = invalidMeasurement(evidence);
  return {
    check_id: STATIC_DEMAG_CERTIFICATE,
    label: "Niezależna kontrola statycznych odczytów pola rozmagnesowania",
    expected: "static-demag/v1",
    observed: reason ?? "static-demag/v1",
    passed: reason === null,
    severity: "error",
  };
}
