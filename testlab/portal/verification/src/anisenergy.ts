import type { FidelityCheckRecord, ResolvedSolverSpec } from "@testlab/contracts";

export const ENERGY_RATIO_CERTIFICATE = "portal_energy_ratio_v1";
const REFERENCE_GAMMA = 1.7595e11 * 4e-7 * Math.PI;

type JsonRecord = Record<string, unknown>;

function object(value: unknown): JsonRecord {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as JsonRecord : {};
}

function vector(value: unknown, expected: number[], tolerance = 0): value is number[] {
  return Array.isArray(value) && value.length === expected.length && value.every(Number.isFinite)
    && Math.hypot(...expected.map((x, i) => value[i] - x)) <= tolerance;
}

function matchesModel(value: unknown) {
  const m = object(value);
  return m.Ms === 1e6 && m.A === 1e-11 && m.Ku1 === 1e6 && vector(m.axis, [0, 0, 1])
    && m.Ku2 === 0 && m.Kc1 === 0 && m.Kc2 === 0 && m.Kc3 === 0
    && m.Dind === 0 && m.Dbulk === 0 && m.rotated_interfacial_dmi === 0
    && m.temperature_K === 0 && m.spin_driven === false && m.frozen_spins === false
    && m.exchange === true && m.demag === false && m.uniform === true;
}

interface EnergyEvidence {
  readonly target: string | null;
  readonly resolved: ResolvedSolverSpec | null;
  readonly requestedIntegrator: string | null;
  readonly requestedStepSeconds: number | null;
  readonly checks: readonly FidelityCheckRecord[];
  readonly observables: JsonRecord | null;
  readonly series: JsonRecord | null;
}

// Neither the worker's expected values nor a green worker verdict define the protocol.
// Check the independent observations against the uploaded samples before applying the
// study's numeric tolerance, which is deliberately separate from this fidelity check.
function invalidMeasurement(evidence: EnergyEvidence): string | null {
  const { target, resolved, checks, observables: obs, series, requestedIntegrator, requestedStepSeconds } = evidence;
  const observed = (id: string) => {
    const matches = checks.filter(c => c?.check_id === id);
    const c = matches.length === 1 ? matches[0] : null;
    return c?.passed === true && c.severity === "error" ? c.observed : undefined;
  };
  const boundaries = series?.stage_boundaries;
  if (!obs || !Array.isArray(boundaries) || boundaries.length !== 2 || observed("energy_ratio_stages") !== 2) {
    return "energy_ratio_stages";
  }
  const ids = observed("energy_ratio_runs");
  if (!target || !Array.isArray(ids) || ids.length !== 2 || ids[0] === ids[1] || ids[1] !== target ||
      ids.some(id => typeof id !== "string" || !id.trim() || id.startsWith("exec_"))) return "energy_ratio_runs";
  const lanes = observed("energy_ratio_lane");
  if (!resolved || resolved.engine !== "fullmag" || !["single", "double"].includes(resolved.precision ?? "") ||
      !["fdm", "fem"].includes(resolved.discretization ?? "") || !["cpu", "gpu"].includes(resolved.device ?? "") ||
      !Array.isArray(lanes) || lanes.length !== 2 || !lanes.every(lane => Array.isArray(lane) &&
        lane[0] === resolved.discretization && lane[1] === resolved.device && lane[2] === resolved.precision)) {
    return "energy_ratio_lane";
  }
  if (observed("stage_2_reset") !== true) return "stage_2_reset";
  const meshes = observed("energy_ratio_mesh");
  const filmSize = [32e-9, 20e-9, 6e-9];
  if (!Array.isArray(meshes) || meshes.length !== 2) return "energy_ratio_mesh";
  if (resolved.discretization === "fdm") {
    for (const mesh of meshes.map(object)) {
      if (!vector(mesh.cells, [32, 10, 2]) || !vector(mesh.cell_m, [1e-9, 2e-9, 3e-9])
          || mesh.active_cells !== 640) return "energy_ratio_mesh";
    }
  } else {
    const key = object(meshes[0]).topology_fingerprint;
    if (typeof key !== "string" || !key.trim()) return "energy_ratio_mesh";
    for (const mesh of meshes.map(object)) {
      if (mesh.topology_fingerprint !== key || mesh.magnetic_only !== true ||
          !vector(mesh.size_m, filmSize, 1e-20)) return "energy_ratio_mesh";
    }
  }
  const methods = observed("energy_ratio_integration");
  const name = resolved.integrator;
  if (!name || !["heun", "rk4", "rk23", "rk45", "abm3"].includes(name) ||
      (requestedIntegrator != null && name !== requestedIntegrator) ||
      !Array.isArray(methods) || methods.length !== 2) return "energy_ratio_integration";
  for (const method of methods.map(object)) {
    const dt = method.dt_s;
    if (method.authored_llg !== true || method.precessional !== true ||
        ![method.gamma, method.authored_gamma].every(g => typeof g === "number" && Number.isFinite(g)
          && Math.abs(g - REFERENCE_GAMMA) <= 1e-14 * REFERENCE_GAMMA) ||
        method.gamma !== object(methods[0]).gamma || method.authored_gamma !== object(methods[0]).authored_gamma ||
        method.authored !== name || method.planned !== name || method.resolved !== name ||
        dt !== method.authored_dt_s || dt !== object(methods[0]).dt_s ||
        (dt !== null && (typeof dt !== "number" || !Number.isFinite(dt) || dt <= 0)) ||
        (requestedStepSeconds != null && (typeof dt !== "number" || !Number.isFinite(requestedStepSeconds)
          || Math.abs(dt - requestedStepSeconds) > 1e-12 * dt))) return "energy_ratio_integration";
  }
  const initial = [1, 0, 0.1].map(x => x / Math.hypot(1, 0, 0.1));
  const counts: number[] = [];
  const endTimes: number[] = [];
  for (let i = 0; i < 2; i++) {
    const prefix = "stage_" + (i + 1) + "_";
    const boundary = object(boundaries[i]);
    if (boundary.run_id !== ids[i] || typeof boundary.stage_id !== "string" || !boundary.stage_id.trim()
        || boundary.stage_id === object(boundaries[1 - i]).stage_id) return "energy_ratio_runs";
    const alpha = object(observed(prefix + "alpha"));
    if (alpha.native !== 1 - i || alpha.authored !== 1 - i) return prefix + "alpha";
    const model = object(observed(prefix + "model"));
    if (!matchesModel(model.native) || !matchesModel(model.authored) ||
        !vector(model.size, filmSize, 1e-20)) return prefix + "model";
    const fields = observed(prefix + "field");
    if (!Array.isArray(fields) || fields.length !== 2 || !fields.every(f => vector(f, [0, 0, 0]))) return prefix + "field";
    const samples = object(observed(prefix + "samples"));
    const start = object(samples.start);
    const end = object(samples.end);
    const first = object(boundary.start);
    const last = object(boundary.end);
    if (typeof samples.count !== "number" || !Number.isSafeInteger(samples.count) || samples.count < 2 ||
        start.time !== 0 || first.time !== start.time || typeof end.time !== "number" ||
        !Number.isFinite(end.time) || Math.abs(end.time - 1e-9) > 1e-18 || last.time !== end.time ||
        !Number.isFinite(start.e_total) || !Number.isFinite(end.e_total) ||
        first.e_total !== start.e_total || last.e_total !== end.e_total ||
        first.e_total !== obs["E" + (i + 1) + "_0"] || last.e_total !== obs["E" + (i + 1) + "_1"]) {
      return prefix + "samples";
    }
    counts.push(samples.count);
    endTimes.push(end.time);
    const m = object(observed(prefix + "m0"));
    const authored = m.authored;
    const direction = Array.isArray(authored) && authored.length === 3 && authored.every(Number.isFinite)
      ? authored.map(x => x / Math.hypot(...authored)) : null;
    if (!vector(direction, initial, 1e-12) || !vector(m.native, initial, 1e-6) ||
        !vector([first.mx, first.my, first.mz], m.native) ||
        !vector([start.mx, start.my, start.mz], m.native)) return prefix + "m0";
  }

  const { E1_0: a, E1_1: b, E2_0: c, E2_1: d } = obs;
  if (typeof a !== "number" || typeof b !== "number" || typeof c !== "number" || typeof d !== "number") {
    return "energy_ratio_finite";
  }
  const damped = b - a;
  const undamped = d - c;
  const epsilon = resolved.precision === "single" ? 2 ** -23 : Number.EPSILON;
  const floor = 64 * epsilon * Math.max(Math.abs(a), Math.abs(b), 1e6 * 32e-9 * 20e-9 * 6e-9);
  // The trace keeps the left limit at 1 ns. Only stage_boundaries contains the reset value.
  const x = series?.x;
  const channel = object(object(series?.channels).e_total);
  const total = channel.values;
  const pivot = counts[0]! - 1;
  if (series?.x_label !== "t" || series.x_unit !== "s" || channel.unit !== "J" ||
      !Array.isArray(x) || !Array.isArray(total) || x.length !== pivot + counts[1]! ||
      total.length !== x.length || !total.every(Number.isFinite) ||
      x.some((t, i) => !Number.isFinite(t) || (i > 0 && t <= x[i - 1])) ||
      x[0] !== 0 || x[pivot] !== endTimes[0] || x.at(-1) !== 1e-9 + endTimes[1]! ||
      total[0] !== a || total[pivot] !== b || total.at(-1) !== d ||
      ("e_total_final" in obs && obs.e_total_final !== d)) return "energy_ratio_trace";
  let minimum = a;
  let rise = 0;
  for (let i = 1; i <= pivot; i++) {
    rise = Math.max(rise, total[i] - minimum);
    minimum = Math.min(minimum, total[i]);
  }
  if (rise > floor || observed("energy_ratio_monotonic") !== rise) return "energy_ratio_monotonic";
  if (!Number.isFinite(damped) || damped >= -floor || obs.dE1 !== damped ||
      observed("energy_ratio_dissipation") !== damped) return "energy_ratio_dissipation";
  if (Math.abs(a - c) > Math.max(floor, 1e-6 * Math.max(Math.abs(a), Math.abs(c))) ||
      observed("stage2_initial_energy_reset") !== c) return "stage2_initial_energy_reset";
  const ratio = Math.abs(undamped / damped);
  if (!Number.isFinite(ratio) || obs.dE0 !== undamped || obs.energy_ratio_R !== ratio ||
      observed("energy_ratio_finite") !== ratio) return "energy_ratio_finite";
  return null;
}

export function verifyEnergyRatio(evidence: EnergyEvidence): FidelityCheckRecord {
  const reason = invalidMeasurement(evidence);
  return {
    check_id: ENERGY_RATIO_CERTIFICATE,
    label: "Niezależna kontrola dwóch etapów i bilansu energii",
    expected: "anisenergy/v1",
    observed: reason ?? "anisenergy/v1",
    passed: reason === null,
    severity: "error",
  };
}
