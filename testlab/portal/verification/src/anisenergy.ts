import type { FidelityCheckRecord, ResolvedSolverSpec } from "@testlab/contracts";

export const ENERGY_RATIO_CERTIFICATE = "portal_energy_ratio_v1";
export const PARAMETRIC_ENERGY_CONSERVATION_CERTIFICATE =
  "portal_parametric_energy_conservation_v1";

const REFERENCE_GAMMA = 1.7595e11 * 4e-7 * Math.PI;
const MU0_SI = 4e-7 * Math.PI;

export type ConservativeEnergyTermKind =
  | "exchange"
  | "uniaxial_anisotropy"
  | "cubic_anisotropy"
  | "demag"
  | "dmi"
  | "rotated_dmi"
  | "static_zeeman";

const ALL_CONSERVATIVE_TERMS: ReadonlySet<ConservativeEnergyTermKind> = new Set([
  "exchange",
  "uniaxial_anisotropy",
  "cubic_anisotropy",
  "demag",
  "dmi",
  "rotated_dmi",
  "static_zeeman",
]);

export interface EnergyConservationSpec {
  readonly max_relative_drift?: number | null;
  readonly max_abs_drift_j?: number | null;
  readonly max_energy_ratio_R?: number | null;
  readonly require_damped_reference_stage?: boolean;
  readonly ms_max_a_per_m?: number | null;
  readonly v_mag_m3?: number | null;
  readonly precision?: "single" | "double" | null;
  readonly discretization?: "fdm" | "fdm_multilayer" | "fem" | null;
  readonly device?: "cpu" | "gpu" | null;
  readonly allowed_terms?: readonly ConservativeEnergyTermKind[] | null;
}

export interface StageEnergySamplePoint {
  readonly time: number;
  readonly e_total: number;
  readonly mx?: number | null;
  readonly my?: number | null;
  readonly mz?: number | null;
}

export interface StageEnergyModelDescriptor {
  readonly alpha: number;
  readonly temperature_K?: number | null;
  readonly time_dependent_drive?: boolean | null;
  readonly spin_driven?: boolean | null;
  readonly precessional?: boolean | null;
  readonly ms_max_a_per_m?: number | null;
  readonly v_mag_m3?: number | null;
  readonly terms?: readonly ConservativeEnergyTermKind[] | null;
}

export interface StageEnergyBoundary {
  readonly stage_id: string;
  readonly run_id?: string | null;
  readonly discretization?: "fdm" | "fdm_multilayer" | "fem" | null;
  readonly device?: "cpu" | "gpu" | null;
  readonly precision?: "single" | "double" | null;
  readonly sample_count?: number | null;
  readonly start: StageEnergySamplePoint;
  readonly end: StageEnergySamplePoint;
  readonly e_total_samples?: readonly number[] | null;
  readonly model?: StageEnergyModelDescriptor | null;
}

export interface ParametricEnergyConservationResult {
  readonly passed: boolean;
  readonly reason: string | null;
  readonly check: FidelityCheckRecord;
  readonly energy_drift_abs: number | null;
  readonly energy_drift_rel: number | null;
  readonly energy_scale_j: number | null;
  readonly energy_ratio_R: number | null;
  readonly evaluated_stage_ids: readonly string[];
}

type JsonRecord = Record<string, unknown>;

function object(value: unknown): JsonRecord {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as JsonRecord : {};
}

function vector(value: unknown, expected: number[], tolerance = 0): value is number[] {
  return Array.isArray(value) && value.length === expected.length && value.every(Number.isFinite)
    && Math.hypot(...expected.map((x, i) => (value[i] ?? 0) - x)) <= tolerance;
}

function computeCharacteristicEnergyScaleJ(
  eStart: number,
  eEnd: number,
  msMax: number,
  vMag: number,
): number {
  const magScale = msMax > 0 && vMag > 0 ? 0.5 * MU0_SI * msMax * msMax * vMag : 0;
  return Math.max(Math.abs(eStart), Math.abs(eEnd), magScale);
}

/**
 * Evaluates parametric energy conservation across arbitrary geometry, all conservative
 * micromagnetic Hamiltonian terms (exchange, uniaxial/cubic anisotropy, demag, DMI,
 * static Zeeman), and all 4 solver lanes (fdm_cpu, fdm_gpu, fem_cpu, fem_gpu, plus
 * fdm_multilayer), while preserving two-stage damped-vs-undamped `energy_ratio_R` support.
 */
export function evaluateParametricEnergyConservation(
  spec: EnergyConservationSpec,
  stages: readonly StageEnergyBoundary[],
): ParametricEnergyConservationResult {
  const fail = (
    reason: string,
    partial?: {
      driftAbs?: number | null;
      driftRel?: number | null;
      scaleJ?: number | null;
      ratioR?: number | null;
      stageIds?: readonly string[];
    },
  ): ParametricEnergyConservationResult => ({
    passed: false,
    reason,
    check: {
      check_id: PARAMETRIC_ENERGY_CONSERVATION_CERTIFICATE,
      label: "Parametryczna kontrola zachowania energii autonomicznego LLG",
      expected: "energy_conservation_spec/v1",
      observed: reason,
      passed: false,
      severity: "error",
    },
    energy_drift_abs: partial?.driftAbs ?? null,
    energy_drift_rel: partial?.driftRel ?? null,
    energy_scale_j: partial?.scaleJ ?? null,
    energy_ratio_R: partial?.ratioR ?? null,
    evaluated_stage_ids: partial?.stageIds ?? [],
  });

  if (!Array.isArray(stages) || stages.length === 0) {
    return fail("empty_stages");
  }

  if (
    spec.max_relative_drift != null &&
    (!Number.isFinite(spec.max_relative_drift) || spec.max_relative_drift < 0)
  ) {
    return fail("invalid_max_relative_drift");
  }
  if (
    spec.max_abs_drift_j != null &&
    (!Number.isFinite(spec.max_abs_drift_j) || spec.max_abs_drift_j < 0)
  ) {
    return fail("invalid_max_abs_drift_j");
  }
  if (
    spec.max_energy_ratio_R != null &&
    (!Number.isFinite(spec.max_energy_ratio_R) || spec.max_energy_ratio_R < 0)
  ) {
    return fail("invalid_max_energy_ratio_R");
  }

  const allowedTerms: ReadonlySet<ConservativeEnergyTermKind> = spec.allowed_terms
    ? new Set(spec.allowed_terms)
    : ALL_CONSERVATIVE_TERMS;

  for (const stage of stages) {
    if (!stage || typeof stage.stage_id !== "string" || !stage.stage_id.trim()) {
      return fail("invalid_stage_id");
    }
    if (
      spec.discretization &&
      stage.discretization &&
      stage.discretization !== spec.discretization
    ) {
      return fail("discretization_mismatch");
    }
    if (spec.device && stage.device && stage.device !== spec.device) {
      return fail("device_mismatch");
    }
    if (spec.precision && stage.precision && stage.precision !== spec.precision) {
      return fail("precision_mismatch");
    }
    if (
      stage.sample_count != null &&
      (!Number.isSafeInteger(stage.sample_count) || stage.sample_count < 2)
    ) {
      return fail("insufficient_samples");
    }
    const s = stage.start;
    const e = stage.end;
    if (
      !s ||
      !e ||
      !Number.isFinite(s.time) ||
      !Number.isFinite(e.time) ||
      e.time <= s.time ||
      !Number.isFinite(s.e_total) ||
      !Number.isFinite(e.e_total)
    ) {
      return fail("invalid_stage_boundaries");
    }
    if (stage.e_total_samples != null) {
      const traj = stage.e_total_samples;
      if (
        !Array.isArray(traj) ||
        traj.length < 2 ||
        !traj.every(Number.isFinite) ||
        traj[0] !== s.e_total ||
        traj[traj.length - 1] !== e.e_total
      ) {
        return fail("invalid_energy_trajectory");
      }
    }
  }

  const wantsRatio =
    spec.require_damped_reference_stage === true || spec.max_energy_ratio_R != null;
  let dampedStage: StageEnergyBoundary | null = null;
  const conservativeStages: StageEnergyBoundary[] = [];

  if (
    stages.length === 2 &&
    (stages[0]?.model?.alpha ?? (wantsRatio ? 1 : 0)) > 0 &&
    (stages[1]?.model?.alpha ?? 0) === 0
  ) {
    dampedStage = stages[0]!;
    conservativeStages.push(stages[1]!);
  } else {
    for (const st of stages) {
      const alpha = st.model?.alpha ?? 0;
      if (!Number.isFinite(alpha) || alpha < 0) {
        return fail("invalid_damping");
      }
      if (alpha > 0) {
        if (dampedStage === null && stages.length > 1) {
          dampedStage = st;
        } else {
          return fail("non_zero_damping");
        }
      } else {
        conservativeStages.push(st);
      }
    }
  }

  if (conservativeStages.length === 0) {
    return fail("non_zero_damping");
  }
  if (wantsRatio && dampedStage === null) {
    return fail("missing_damped_reference_stage");
  }

  let ratioR: number | null = null;
  if (dampedStage !== null) {
    const firstCons = conservativeStages[0]!;
    if (dampedStage.stage_id === firstCons.stage_id) {
      return fail("duplicate_stage_ids");
    }
    if (
      dampedStage.run_id &&
      firstCons.run_id &&
      dampedStage.run_id === firstCons.run_id
    ) {
      return fail("duplicate_run_ids");
    }
    const dm = dampedStage.model;
    if ((dm?.temperature_K ?? 0) !== 0 || !Number.isFinite(dm?.temperature_K ?? 0)) {
      return fail("thermal_noise_active");
    }
    if ((dm?.time_dependent_drive ?? false) !== false) {
      return fail("time_dependent_drive_active");
    }
    if ((dm?.spin_driven ?? false) !== false) {
      return fail("spin_torque_active");
    }
    const msDamped = dm?.ms_max_a_per_m ?? spec.ms_max_a_per_m ?? 0;
    const vDamped = dm?.v_mag_m3 ?? spec.v_mag_m3 ?? 0;
    if (!Number.isFinite(msDamped) || msDamped < 0 || !Number.isFinite(vDamped) || vDamped < 0) {
      return fail("invalid_scale_parameters");
    }
    const scaleDamped = computeCharacteristicEnergyScaleJ(
      dampedStage.start.e_total,
      dampedStage.end.e_total,
      msDamped,
      vDamped,
    );
    const effPrec = dampedStage.precision ?? spec.precision ?? "double";
    const eps = effPrec === "single" ? 2 ** -23 : Number.EPSILON;
    const floor = 64 * eps * scaleDamped;
    const dampedDelta = dampedStage.end.e_total - dampedStage.start.e_total;
    if (!Number.isFinite(dampedDelta) || dampedDelta >= -floor) {
      return fail("damped_stage_no_dissipation");
    }
    if (dampedStage.e_total_samples) {
      let runningMin = dampedStage.e_total_samples[0]!;
      let maxRise = 0;
      for (let i = 1; i < dampedStage.e_total_samples.length; i += 1) {
        const val = dampedStage.e_total_samples[i]!;
        maxRise = Math.max(maxRise, val - runningMin);
        runningMin = Math.min(runningMin, val);
      }
      if (maxRise > floor) {
        return fail("damped_stage_non_monotonic");
      }
    }
    const undampedDelta = firstCons.end.e_total - firstCons.start.e_total;
    ratioR = Math.abs(undampedDelta / dampedDelta);
    if (!Number.isFinite(ratioR)) {
      return fail("non_finite_energy_ratio");
    }
  }

  let worstDriftAbs = 0;
  let worstDriftRel = 0;
  let worstScaleJ = 0;
  const evaluatedStageIds: string[] = [];

  for (const st of conservativeStages) {
    const m = st.model;
    const alpha = m?.alpha ?? 0;
    if (alpha !== 0) {
      return fail("non_zero_damping");
    }
    const tempK = m?.temperature_K ?? 0;
    if (!Number.isFinite(tempK) || tempK !== 0) {
      return fail("thermal_noise_active");
    }
    if ((m?.time_dependent_drive ?? false) !== false) {
      return fail("time_dependent_drive_active");
    }
    if ((m?.spin_driven ?? false) !== false) {
      return fail("spin_torque_active");
    }
    if ((m?.precessional ?? true) !== true) {
      return fail("non_precessional_dynamics");
    }
    if (m?.terms) {
      for (const term of m.terms) {
        if (!ALL_CONSERVATIVE_TERMS.has(term) || !allowedTerms.has(term)) {
          return fail("disallowed_energy_term");
        }
      }
    }
    const msMax = m?.ms_max_a_per_m ?? spec.ms_max_a_per_m ?? 0;
    const vMag = m?.v_mag_m3 ?? spec.v_mag_m3 ?? 0;
    if (!Number.isFinite(msMax) || msMax < 0 || !Number.isFinite(vMag) || vMag < 0) {
      return fail("invalid_scale_parameters");
    }
    const scaleJ = computeCharacteristicEnergyScaleJ(
      st.start.e_total,
      st.end.e_total,
      msMax,
      vMag,
    );
    const driftAbs = Math.abs(st.end.e_total - st.start.e_total);
    if (!Number.isFinite(driftAbs) || !Number.isFinite(scaleJ)) {
      return fail("non_finite_energy_drift");
    }
    const driftRel = scaleJ > 0 ? driftAbs / scaleJ : driftAbs === 0 ? 0 : Infinity;
    if (!Number.isFinite(driftRel)) {
      return fail("zero_energy_scale_with_nonzero_drift");
    }
    evaluatedStageIds.push(st.stage_id);
    if (evaluatedStageIds.length === 1 || driftRel > worstDriftRel) {
      worstDriftRel = driftRel;
      worstDriftAbs = driftAbs;
      worstScaleJ = scaleJ;
    }
    if (spec.max_abs_drift_j != null && driftAbs > spec.max_abs_drift_j) {
      return fail("abs_drift_exceeded", {
        driftAbs,
        driftRel,
        scaleJ,
        ratioR,
        stageIds: evaluatedStageIds,
      });
    }
    if (spec.max_relative_drift != null && driftRel > spec.max_relative_drift) {
      return fail("relative_drift_exceeded", {
        driftAbs,
        driftRel,
        scaleJ,
        ratioR,
        stageIds: evaluatedStageIds,
      });
    }
  }

  if (
    spec.max_energy_ratio_R != null &&
    (ratioR === null || ratioR > spec.max_energy_ratio_R)
  ) {
    return fail("energy_ratio_exceeded", {
      driftAbs: worstDriftAbs,
      driftRel: worstDriftRel,
      scaleJ: worstScaleJ,
      ratioR,
      stageIds: evaluatedStageIds,
    });
  }

  const observedSummary: Record<string, unknown> = {
    energy_drift_abs: worstDriftAbs,
    energy_drift_rel: worstDriftRel,
    energy_scale_j: worstScaleJ,
    ...(ratioR !== null ? { energy_ratio_R: ratioR } : {}),
    evaluated_stage_ids: evaluatedStageIds,
  };

  return {
    passed: true,
    reason: null,
    check: {
      check_id: PARAMETRIC_ENERGY_CONSERVATION_CERTIFICATE,
      label: "Parametryczna kontrola zachowania energii autonomicznego LLG",
      expected: "energy_conservation_spec/v1",
      observed: observedSummary,
      passed: true,
      severity: "error",
    },
    energy_drift_abs: worstDriftAbs,
    energy_drift_rel: worstDriftRel,
    energy_scale_j: worstScaleJ,
    energy_ratio_R: ratioR,
    evaluated_stage_ids: evaluatedStageIds,
  };
}

function matchesModel(value: unknown) {
  const m = object(value);
  return m.Ms === 1e6 && m.A === 1e-11 && m.Ku1 === 1e6 && vector(m.axis, [0, 0, 1])
    && m.Ku2 === 0 && m.Kc1 === 0 && m.Kc2 === 0 && m.Kc3 === 0
    && m.Dind === 0 && m.Dbulk === 0 && m.rotated_interfacial_dmi === 0
    && m.temperature_K === 0 && m.spin_driven === false && m.frozen_spins === false
    && m.exchange === true && m.demag === false && m.uniform === true;
}

export interface EnergyEvidence {
  readonly target: string | null;
  readonly resolved: ResolvedSolverSpec | null;
  readonly requestedIntegrator: string | null;
  readonly requestedStepSeconds: number | null;
  readonly checks: readonly FidelityCheckRecord[];
  readonly observables: JsonRecord | null;
  readonly series: JsonRecord | null;
  readonly energyConservationSpec?: EnergyConservationSpec | null;
  readonly parametricStages?: readonly StageEnergyBoundary[] | null;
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
  if (evidence.energyConservationSpec) {
    const rawBoundaries = Array.isArray(evidence.parametricStages)
      ? evidence.parametricStages
      : Array.isArray(evidence.series?.stage_boundaries)
        ? (evidence.series.stage_boundaries as StageEnergyBoundary[])
        : [];
    const res = evaluateParametricEnergyConservation(
      {
        discretization:
          evidence.energyConservationSpec.discretization ??
          (evidence.resolved?.discretization as "fdm" | "fdm_multilayer" | "fem" | undefined) ??
          null,
        device:
          evidence.energyConservationSpec.device ??
          (evidence.resolved?.device as "cpu" | "gpu" | undefined) ??
          null,
        precision:
          evidence.energyConservationSpec.precision ??
          (evidence.resolved?.precision as "single" | "double" | undefined) ??
          null,
        ...evidence.energyConservationSpec,
      },
      rawBoundaries,
    );
    return {
      ...res.check,
      check_id: ENERGY_RATIO_CERTIFICATE,
    };
  }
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
