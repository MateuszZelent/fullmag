import type {
  KnownSceneExchangeBiasInterface,
  KnownSceneExternalCircuit,
  KnownSceneInterfacialAnisotropy,
  KnownSceneTunnelBarrier,
  SceneExchangeBiasAfModel,
  SceneExternalCircuitTopology,
  SceneTunnelBarrierFormulation,
} from "@/kernel/api/apiTypes";
import type { components } from "@/kernel/api/generated/openapi-v2-types";

export type SceneMultilayerAxis = components["schemas"]["SceneMultilayerAxis"];

export type SceneSurfaceSelector = components["schemas"]["SceneSurfaceSelector"];
export type SceneTunnelBreakdownPolicy = components["schemas"]["SceneTunnelBreakdownPolicy"];
export type SceneTunnelRefreshMode = components["schemas"]["SceneTunnelRefreshMode"];
export type SceneVoronoiParameterField = components["schemas"]["SceneVoronoiParameterField"];

/** Accessible validation display state following Modern Web Guidance: never flag errors before blur/submit. */
export interface MtjAccessibleFieldErrorState {
  readonly ariaDescribedBy: string | undefined;
  readonly ariaInvalid: "true" | undefined;
  readonly errorMessage: string | null;
  readonly showError: boolean;
}

export function resolveMtjAccessibleFieldError({
  error,
  errorId,
  submitted,
  touched,
}: {
  error: string | null | undefined;
  errorId: string;
  submitted: boolean;
  touched: boolean;
}): MtjAccessibleFieldErrorState {
  const normalized = error?.trim() ? error.trim() : null;
  const showError = normalized !== null && (touched || submitted);
  return {
    ariaDescribedBy: showError ? errorId : undefined,
    ariaInvalid: showError ? "true" : undefined,
    errorMessage: showError ? normalized : null,
    showError,
  };
}

export const MTJ_PARITY_UI_FIELDS_BY_FAMILY = {
  interlayer_exchange: ["j1", "j2", "surfaceSelector"],
  exchange_bias: ["jEb", "kRot", "afModel"],
  interfacial_anisotropy: ["kS", "vcmaXi"],
  voronoi_granular: ["grainSize", "gbExchangeScale"],
  tunnel_barrier: [
    "raP",
    "tmr0",
    "vHalf",
    "vBreakdown",
    "refreshMode",
    "barrierFormulation",
    "reactionOnReference",
  ],
  external_circuit: ["topology", "z0", "rSeries", "rfPowerDbm"],
  mtj_sweeps: ["recordElectrical", "ivSweep", "rfFrequencySweep", "biasCurrentSweep"],
} as const;

export interface SurfaceSelectorMultilayerDraft {
  axis: SceneMultilayerAxis;
  lowerObjectId: string;
  upperObjectId: string;
}

export interface TunnelBarrierDraft {
  id: string;
  exists: boolean;
  enabled: boolean;
  surfaceSelector: string;
  selectorAxis: SceneMultilayerAxis;
  selectorLowerObjectId: string;
  selectorUpperObjectId: string;
  raP: string;
  tmr0: string;
  gP: string;
  gAp: string;
  vHalf: string;
  vBreakdown: string;
  barrierThicknessM: string;
  refreshMode: SceneTunnelRefreshMode;
  refreshEpsilonM: string;
  barrierFormulation: SceneTunnelBarrierFormulation;
  breakdownPolicy: SceneTunnelBreakdownPolicy;
  reactionOnReference: boolean;
  bdrC1P: string;
  bdrC1Ap: string;
  bdrC2P: string;
  bdrC2Ap: string;
  torkanceDlA1: string;
  torkanceDlA2: string;
  torkanceFlB0: string;
  torkanceFlB1: string;
  torkanceFlB2: string;
  schemaVersion: string;
  formulaVersion: string;
}

export interface ExchangeBiasDraft {
  id: string;
  exists: boolean;
  enabled: boolean;
  surfaceSelector: string;
  selectorAxis: SceneMultilayerAxis;
  selectorLowerObjectId: string;
  selectorUpperObjectId: string;
  jEb: string;
  kRot: string;
  direction: readonly [number, number, number];
  afModel: SceneExchangeBiasAfModel;
  afThicknessM: string;
  afAnisotropyJpm3: string;
  afGrainSizeM: string;
  afSeed: string;
  schemaVersion: string;
}

export interface InterfacialAnisotropyDraft {
  id: string;
  exists: boolean;
  enabled: boolean;
  surfaceSelector: string;
  selectorAxis: SceneMultilayerAxis;
  selectorLowerObjectId: string;
  selectorUpperObjectId: string;
  kS: string;
  vcmaXi: string;
  barrierThickness: string;
  tunnelBarrierId: string;
  normal: readonly [number, number, number];
  schemaVersion: string;
  formulaVersion: string;
}

export interface ExternalCircuitDraft {
  id: string;
  exists: boolean;
  enabled: boolean;
  topology: SceneExternalCircuitTopology;
  tunnelBarrierId: string;
  topTerminalId: string;
  bottomTerminalId: string;
  z0: string;
  rSeries: string;
  rShunt: string;
  cPad: string;
  lFieldLine: string;
  biasTeeC: string;
  biasTeeL: string;
  rLoad: string;
  dcBiasCurrent: string;
  dcBiasVoltage: string;
  rfPowerDbm: string;
  rfFrequencyHz: string;
  rfPhaseRad: string;
  fieldLineDriveJson: string;
  dcEnvelopeJson: string;
  schemaVersion: string;
}

export interface InterlayerExchangeDraft {
  j1: string;
  j2: string;
  surfaceSelector: string;
}

export interface VoronoiGranularDraft {
  grainSize: string;
  gbExchangeScale: string;
  objectId: string;
  seed: string;
  msStd: string;
  ku1Mean: string;
  ku1Std: string;
  axisDistribution: SceneVoronoiParameterField["axis_distribution"];
}

export interface MtjSweepsDraft {
  recordElectrical: boolean;
  ivSweep: { source_mode: "voltage" | "current"; values: number[]; settle_steps: number };
  rfFrequencySweep: { frequencies_hz: number[]; rf_power_dbm: number; dc_bias_current_a: number };
  biasCurrentSweep: { currents_a: number[] };
}

function defaultSurfaceSelector(): SceneSurfaceSelector {
  return {
    kind: "multilayer_face_pair",
    axis: "z",
    lower_object_id: "pinned_layer",
    upper_object_id: "free_layer",
  };
}

function extractMultilayerPairFields(
  selector: SceneSurfaceSelector,
): SurfaceSelectorMultilayerDraft {
  if (selector.kind === "multilayer_face_pair") {
    return {
      axis: selector.axis,
      lowerObjectId: selector.lower_object_id,
      upperObjectId: selector.upper_object_id,
    };
  }
  return {
    axis: "z",
    lowerObjectId:
      "object_id" in selector
        ? selector.object_id
        : "plus_object_id" in selector
          ? selector.plus_object_id
          : "",
    upperObjectId: "",
  };
}

export function parseSurfaceSelectorJson(raw: string): SceneSurfaceSelector {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new Error("surfaceSelector must be valid JSON.");
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("surfaceSelector must be a JSON object.");
  }
  const rec = parsed as Record<string, unknown>;
  switch (rec.kind) {
    case "multilayer_face_pair":
      if (
        (rec.axis !== "x" && rec.axis !== "y" && rec.axis !== "z") ||
        typeof rec.lower_object_id !== "string" ||
        !rec.lower_object_id.trim() ||
        typeof rec.upper_object_id !== "string" ||
        !rec.upper_object_id.trim()
      ) {
        throw new Error(
          "multilayer_face_pair requires axis (x|y|z), lower_object_id, and upper_object_id.",
        );
      }
      return parsed as SceneSurfaceSelector;
    case "box_face":
    case "axial_cap":
    case "interface_marker":
      return parsed as SceneSurfaceSelector;
    default:
      throw new Error(
        `Unsupported surfaceSelector kind '${String(rec.kind ?? "")}'; expected multilayer_face_pair, box_face, axial_cap, or interface_marker.`,
      );
  }
}

export function withMultilayerPairSelector(
  axis: SceneMultilayerAxis,
  lowerObjectId: string,
  upperObjectId: string,
): string {
  const selector: SceneSurfaceSelector = {
    kind: "multilayer_face_pair",
    axis,
    lower_object_id: lowerObjectId,
    upper_object_id: upperObjectId,
  };
  return JSON.stringify(selector, null, 2);
}

function numString(value: number | null | undefined, fallback = ""): string {
  return typeof value === "number" && Number.isFinite(value) ? String(value) : fallback;
}

function parseRequiredNumber(raw: string, label: string): number {
  const value = Number(raw.trim());
  if (!raw.trim() || !Number.isFinite(value)) {
    throw new Error(`${label} must be a finite number.`);
  }
  return value;
}

function parsePositiveNumber(raw: string, label: string): number {
  const value = parseRequiredNumber(raw, label);
  if (value <= 0) {
    throw new Error(`${label} must be strictly greater than 0.`);
  }
  return value;
}

function parseNonNegativeNumber(raw: string, label: string): number {
  const value = parseRequiredNumber(raw, label);
  if (value < 0) {
    throw new Error(`${label} must be greater than or equal to 0.`);
  }
  return value;
}

function parseOptionalNumber(raw: string, label: string): number | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const value = Number(trimmed);
  if (!Number.isFinite(value)) {
    throw new Error(`${label} must be a finite number when provided.`);
  }
  return value;
}

function parseOptionalPositiveNumber(raw: string, label: string): number | null {
  const value = parseOptionalNumber(raw, label);
  if (value !== null && value <= 0) {
    throw new Error(`${label} must be strictly greater than 0 when provided.`);
  }
  return value;
}

function parseVec3(vec: readonly [number, number, number], label: string): [number, number, number] {
  if (vec.some((entry) => typeof entry !== "number" || !Number.isFinite(entry))) {
    throw new Error(`${label} components must all be finite numbers.`);
  }
  return [vec[0], vec[1], vec[2]];
}

export function tunnelBarrierDraft(
  value: KnownSceneTunnelBarrier | null,
  exists = value !== null,
): TunnelBarrierDraft {
  const selector = value?.surface_selector ?? defaultSurfaceSelector();
  const pair = extractMultilayerPairFields(selector);
  return {
    id: value?.id ?? "tunnel_barrier_1",
    exists,
    enabled: value?.enabled ?? true,
    surfaceSelector: JSON.stringify(selector, null, 2),
    selectorAxis: pair.axis,
    selectorLowerObjectId: pair.lowerObjectId,
    selectorUpperObjectId: pair.upperObjectId,
    raP: numString(value?.ra_p, "1e-11"),
    tmr0: numString(value?.tmr_0, "1.5"),
    gP: numString(value?.g_p, ""),
    gAp: numString(value?.g_ap, ""),
    vHalf: numString(value?.v_half, "0.5"),
    vBreakdown: numString(value?.v_breakdown, "1.5"),
    barrierThicknessM: numString(value?.barrier_thickness_m, "1e-9"),
    refreshMode: value?.refresh_mode ?? "per_rk_stage",
    refreshEpsilonM: numString(value?.refresh_epsilon_m, "1e-4"),
    barrierFormulation: value?.barrier_formulation ?? "broken_h1_robin",
    breakdownPolicy: value?.breakdown_policy ?? "abort_stage",
    reactionOnReference: value?.reaction_on_reference ?? false,
    bdrC1P: numString(value?.bdr_c1_p, "0"),
    bdrC1Ap: numString(value?.bdr_c1_ap, "0"),
    bdrC2P: numString(value?.bdr_c2_p, "0"),
    bdrC2Ap: numString(value?.bdr_c2_ap, "0"),
    torkanceDlA1: numString(value?.torkance_dl_a1, "0"),
    torkanceDlA2: numString(value?.torkance_dl_a2, "0"),
    torkanceFlB0: numString(value?.torkance_fl_b0, "0"),
    torkanceFlB1: numString(value?.torkance_fl_b1, "0"),
    torkanceFlB2: numString(value?.torkance_fl_b2, "0"),
    schemaVersion: value?.schema_version ?? "mtj_tunnel_barrier.v1",
    formulaVersion: value?.formula_version ?? "tunnel_barrier_bdr_torkance.fullmag.v1",
  };
}

export function buildTunnelBarrier(draft: TunnelBarrierDraft): KnownSceneTunnelBarrier {
  const id = draft.id.trim();
  if (!id) throw new Error("Tunnel barrier ID is required.");
  const surface_selector = parseSurfaceSelectorJson(draft.surfaceSelector);
  const ra_p = parseOptionalPositiveNumber(draft.raP, "raP");
  const g_p = parseOptionalPositiveNumber(draft.gP, "gP");
  const g_ap = parseOptionalPositiveNumber(draft.gAp, "gAp");
  const tmr_0 = parseOptionalNumber(draft.tmr0, "tmr0");
  if (tmr_0 !== null && tmr_0 < 0) throw new Error("tmr0 must be greater than or equal to 0.");
  if (ra_p === null && (g_p === null || g_ap === null)) {
    throw new Error("Provide positive raP or explicit gP and gAp.");
  }
  const v_half = parseOptionalPositiveNumber(draft.vHalf, "vHalf");
  const v_breakdown = parsePositiveNumber(draft.vBreakdown, "vBreakdown");
  const barrier_thickness_m = parseOptionalPositiveNumber(draft.barrierThicknessM, "barrierThicknessM");
  const refresh_epsilon_m = parseOptionalPositiveNumber(draft.refreshEpsilonM, "refreshEpsilonM");
  return {
    id,
    enabled: draft.enabled,
    surface_selector,
    ra_p,
    tmr_0,
    g_p,
    g_ap,
    v_half,
    v_breakdown,
    barrier_thickness_m,
    refresh_mode: draft.refreshMode,
    refresh_epsilon_m,
    barrier_formulation: draft.barrierFormulation,
    breakdown_policy: draft.breakdownPolicy,
    reaction_on_reference: draft.reactionOnReference,
    bdr_c1_p: parseRequiredNumber(draft.bdrC1P, "bdrC1P"),
    bdr_c1_ap: parseRequiredNumber(draft.bdrC1Ap, "bdrC1Ap"),
    bdr_c2_p: parseRequiredNumber(draft.bdrC2P, "bdrC2P"),
    bdr_c2_ap: parseRequiredNumber(draft.bdrC2Ap, "bdrC2Ap"),
    torkance_dl_a1: parseRequiredNumber(draft.torkanceDlA1, "torkanceDlA1"),
    torkance_dl_a2: parseRequiredNumber(draft.torkanceDlA2, "torkanceDlA2"),
    torkance_fl_b0: parseRequiredNumber(draft.torkanceFlB0, "torkanceFlB0"),
    torkance_fl_b1: parseRequiredNumber(draft.torkanceFlB1, "torkanceFlB1"),
    torkance_fl_b2: parseRequiredNumber(draft.torkanceFlB2, "torkanceFlB2"),
    schema_version: draft.schemaVersion.trim() || "mtj_tunnel_barrier.v1",
    formula_version: draft.formulaVersion.trim() || "tunnel_barrier_bdr_torkance.fullmag.v1",
  };
}

export function validateTunnelBarrierDraft(draft: TunnelBarrierDraft): Record<string, string | null> {
  const errors: Record<string, string | null> = {};
  errors.id = draft.id.trim() ? null : "Tunnel barrier ID is required.";
  try {
    const v = parseOptionalPositiveNumber(draft.raP, "raP");
    if (v === null && (!draft.gP.trim() || !draft.gAp.trim())) {
      errors.raP = "Provide positive RA_P or explicit G_P and G_AP.";
    } else {
      errors.raP = null;
    }
  } catch (err) {
    errors.raP = err instanceof Error ? err.message : String(err);
  }
  try {
    const tmr = parseOptionalNumber(draft.tmr0, "tmr0");
    errors.tmr0 = tmr !== null && tmr < 0 ? "tmr0 must be >= 0." : null;
  } catch (err) {
    errors.tmr0 = err instanceof Error ? err.message : String(err);
  }
  try {
    parseOptionalPositiveNumber(draft.vHalf, "vHalf");
    errors.vHalf = null;
  } catch (err) {
    errors.vHalf = err instanceof Error ? err.message : String(err);
  }
  try {
    parsePositiveNumber(draft.vBreakdown, "vBreakdown");
    errors.vBreakdown = null;
  } catch (err) {
    errors.vBreakdown = err instanceof Error ? err.message : String(err);
  }
  try {
    parseSurfaceSelectorJson(draft.surfaceSelector);
    errors.surfaceSelector = null;
  } catch (err) {
    errors.surfaceSelector = err instanceof Error ? err.message : String(err);
  }
  return errors;
}

export function exchangeBiasDraft(
  value: KnownSceneExchangeBiasInterface | null,
  exists = value !== null,
): ExchangeBiasDraft {
  const selector = value?.surface_selector ?? defaultSurfaceSelector();
  const pair = extractMultilayerPairFields(selector);
  const dir = value?.direction;
  return {
    id: value?.id ?? "exchange_bias_1",
    exists,
    enabled: value?.enabled ?? true,
    surfaceSelector: JSON.stringify(selector, null, 2),
    selectorAxis: pair.axis,
    selectorLowerObjectId: pair.lowerObjectId,
    selectorUpperObjectId: pair.upperObjectId,
    jEb: numString(value?.J_eb, "1e-4"),
    kRot: numString(value?.K_rot, "0"),
    direction: [
      typeof dir?.[0] === "number" ? dir[0] : 1,
      typeof dir?.[1] === "number" ? dir[1] : 0,
      typeof dir?.[2] === "number" ? dir[2] : 0,
    ],
    afModel: value?.af_model ?? "static_unidirectional",
    afThicknessM: numString(value?.af_thickness_m, ""),
    afAnisotropyJpm3: numString(value?.af_anisotropy_Jpm3, ""),
    afGrainSizeM: numString(value?.af_grain_size_m, ""),
    afSeed: value?.af_seed !== undefined && value?.af_seed !== null ? String(value.af_seed) : "",
    schemaVersion: value?.schema_version ?? "mtj_exchange_bias.v1",
  };
}

export function buildExchangeBias(draft: ExchangeBiasDraft): KnownSceneExchangeBiasInterface {
  const id = draft.id.trim();
  if (!id) throw new Error("Exchange bias ID is required.");
  const surface_selector = parseSurfaceSelectorJson(draft.surfaceSelector);
  const J_eb = parseNonNegativeNumber(draft.jEb, "J_eb");
  const K_rot = parseNonNegativeNumber(draft.kRot, "K_rot");
  const direction = parseVec3(draft.direction, "direction");
  if (Math.hypot(direction[0], direction[1], direction[2]) === 0) {
    throw new Error("Pinning direction vector must be non-zero.");
  }
  const af_seed_raw = draft.afSeed.trim();
  const af_seed = af_seed_raw ? Number(af_seed_raw) : null;
  if (af_seed !== null && (!Number.isSafeInteger(af_seed) || af_seed < 0)) {
    throw new Error("afSeed must be a non-negative integer when provided.");
  }
  return {
    id,
    enabled: draft.enabled,
    surface_selector,
    J_eb,
    K_rot,
    direction,
    af_model: draft.afModel,
    af_thickness_m: parseOptionalPositiveNumber(draft.afThicknessM, "afThicknessM"),
    af_anisotropy_Jpm3: parseOptionalPositiveNumber(draft.afAnisotropyJpm3, "afAnisotropyJpm3"),
    af_grain_size_m: parseOptionalPositiveNumber(draft.afGrainSizeM, "afGrainSizeM"),
    af_seed,
    schema_version: draft.schemaVersion.trim() || "mtj_exchange_bias.v1",
    formula_version: draft.afModel === "static_unidirectional"
      ? "exchange_bias_unidirectional.fullmag.v1"
      : "exchange_bias_rotatable_af.fullmag.v1",
  };
}

export function validateExchangeBiasDraft(draft: ExchangeBiasDraft): Record<string, string | null> {
  const errors: Record<string, string | null> = {};
  errors.id = draft.id.trim() ? null : "Exchange bias ID is required.";
  try {
    parseNonNegativeNumber(draft.jEb, "J_eb");
    errors.jEb = null;
  } catch (err) {
    errors.jEb = err instanceof Error ? err.message : String(err);
  }
  try {
    parseNonNegativeNumber(draft.kRot, "K_rot");
    errors.kRot = null;
  } catch (err) {
    errors.kRot = err instanceof Error ? err.message : String(err);
  }
  try {
    const dir = parseVec3(draft.direction, "direction");
    errors.direction = Math.hypot(dir[0], dir[1], dir[2]) === 0 ? "Direction vector must be non-zero." : null;
  } catch (err) {
    errors.direction = err instanceof Error ? err.message : String(err);
  }
  try {
    parseSurfaceSelectorJson(draft.surfaceSelector);
    errors.surfaceSelector = null;
  } catch (err) {
    errors.surfaceSelector = err instanceof Error ? err.message : String(err);
  }
  return errors;
}

export function interfacialAnisotropyDraft(
  value: KnownSceneInterfacialAnisotropy | null,
  exists = value !== null,
): InterfacialAnisotropyDraft {
  const selector = value?.surface_selector ?? defaultSurfaceSelector();
  const pair = extractMultilayerPairFields(selector);
  const norm = value?.normal;
  return {
    id: value?.id ?? "interfacial_pma_1",
    exists,
    enabled: value?.enabled ?? true,
    surfaceSelector: JSON.stringify(selector, null, 2),
    selectorAxis: pair.axis,
    selectorLowerObjectId: pair.lowerObjectId,
    selectorUpperObjectId: pair.upperObjectId,
    kS: numString(value?.K_s, "1.3e-3"),
    vcmaXi: numString(value?.vcma_xi, "5e-14"),
    barrierThickness: numString(value?.barrier_thickness, "1e-9"),
    tunnelBarrierId: value?.tunnel_barrier_id ?? "",
    normal: [
      typeof norm?.[0] === "number" ? norm[0] : 0,
      typeof norm?.[1] === "number" ? norm[1] : 0,
      typeof norm?.[2] === "number" ? norm[2] : 1,
    ],
    schemaVersion: value?.schema_version ?? "mtj_interfacial_anisotropy.v1",
    formulaVersion: value?.formula_version ?? "interfacial_pma_vcma.fullmag.v1",
  };
}

export function buildInterfacialAnisotropy(
  draft: InterfacialAnisotropyDraft,
): KnownSceneInterfacialAnisotropy {
  const id = draft.id.trim();
  if (!id) throw new Error("Interfacial anisotropy ID is required.");
  const surface_selector = parseSurfaceSelectorJson(draft.surfaceSelector);
  const normal = parseVec3(draft.normal, "normal");
  if (Math.hypot(normal[0], normal[1], normal[2]) === 0) {
    throw new Error("Interface normal vector must be non-zero.");
  }
  return {
    id,
    enabled: draft.enabled,
    surface_selector,
    K_s: parseRequiredNumber(draft.kS, "K_s"),
    vcma_xi: parseRequiredNumber(draft.vcmaXi, "vcmaXi"),
    barrier_thickness: parseOptionalPositiveNumber(draft.barrierThickness, "barrierThickness"),
    tunnel_barrier_id: draft.tunnelBarrierId.trim() || null,
    normal,
    schema_version: draft.schemaVersion.trim() || "mtj_interfacial_anisotropy.v1",
    formula_version: draft.formulaVersion.trim() || "interfacial_pma_vcma.fullmag.v1",
  };
}

export function validateInterfacialAnisotropyDraft(
  draft: InterfacialAnisotropyDraft,
): Record<string, string | null> {
  const errors: Record<string, string | null> = {};
  errors.id = draft.id.trim() ? null : "Interfacial anisotropy ID is required.";
  try {
    parseRequiredNumber(draft.kS, "K_s");
    errors.kS = null;
  } catch (err) {
    errors.kS = err instanceof Error ? err.message : String(err);
  }
  try {
    parseRequiredNumber(draft.vcmaXi, "vcmaXi");
    errors.vcmaXi = null;
  } catch (err) {
    errors.vcmaXi = err instanceof Error ? err.message : String(err);
  }
  try {
    const norm = parseVec3(draft.normal, "normal");
    errors.normal = Math.hypot(norm[0], norm[1], norm[2]) === 0 ? "Normal vector must be non-zero." : null;
  } catch (err) {
    errors.normal = err instanceof Error ? err.message : String(err);
  }
  try {
    parseSurfaceSelectorJson(draft.surfaceSelector);
    errors.surfaceSelector = null;
  } catch (err) {
    errors.surfaceSelector = err instanceof Error ? err.message : String(err);
  }
  return errors;
}

export function externalCircuitDraft(
  value: KnownSceneExternalCircuit | null,
  exists = value !== null,
): ExternalCircuitDraft {
  return {
    id: value?.id ?? "mtj_circuit_1",
    exists,
    enabled: value?.enabled ?? true,
    topology: value?.topology ?? "four_terminal",
    tunnelBarrierId: value?.tunnel_barrier_id ?? "tunnel_barrier_1",
    topTerminalId: value?.top_terminal_id ?? "top",
    bottomTerminalId: value?.bottom_terminal_id ?? "bottom",
    z0: numString(value?.z0, "50"),
    rSeries: numString(value?.r_series, "10"),
    rShunt: numString(value?.r_shunt, ""),
    cPad: numString(value?.c_pad, "0"),
    lFieldLine: numString(value?.l_field_line, "0"),
    biasTeeC: numString(value?.bias_tee_c, ""),
    biasTeeL: numString(value?.bias_tee_l, ""),
    rLoad: numString(value?.r_load, ""),
    dcBiasCurrent: numString(value?.dc_bias_current, "0"),
    dcBiasVoltage: numString(value?.dc_bias_voltage, ""),
    rfPowerDbm: numString(value?.rf_power_dbm, ""),
    rfFrequencyHz: numString(value?.rf_frequency_hz, ""),
    rfPhaseRad: numString(value?.rf_phase_rad, "0"),
    fieldLineDriveJson: value?.field_line_drive ? JSON.stringify(value.field_line_drive, null, 2) : "",
    dcEnvelopeJson: value?.dc_envelope ? JSON.stringify(value.dc_envelope, null, 2) : "",
    schemaVersion: value?.schema_version ?? "mtj_external_circuit.v1",
  };
}

export function buildExternalCircuit(draft: ExternalCircuitDraft): KnownSceneExternalCircuit {
  const id = draft.id.trim();
  if (!id) throw new Error("External circuit ID is required.");
  const tunnel_barrier_id = draft.tunnelBarrierId.trim();
  if (!tunnel_barrier_id) throw new Error("tunnelBarrierId is required.");
  let field_line_drive: unknown = null;
  if (draft.fieldLineDriveJson.trim()) {
    try {
      field_line_drive = JSON.parse(draft.fieldLineDriveJson);
    } catch {
      throw new Error("fieldLineDriveJson must be valid JSON.");
    }
  }
  let dc_envelope: unknown = null;
  if (draft.dcEnvelopeJson.trim()) {
    try {
      dc_envelope = JSON.parse(draft.dcEnvelopeJson);
    } catch {
      throw new Error("dcEnvelopeJson must be valid JSON.");
    }
  }
  return {
    id,
    enabled: draft.enabled,
    topology: draft.topology,
    tunnel_barrier_id,
    top_terminal_id: draft.topTerminalId.trim() || "top",
    bottom_terminal_id: draft.bottomTerminalId.trim() || "bottom",
    z0: parsePositiveNumber(draft.z0, "z0"),
    r_series: parseNonNegativeNumber(draft.rSeries, "rSeries"),
    r_shunt: parseOptionalPositiveNumber(draft.rShunt, "rShunt"),
    c_pad: parseNonNegativeNumber(draft.cPad, "cPad"),
    l_field_line: parseNonNegativeNumber(draft.lFieldLine, "lFieldLine"),
    bias_tee_c: parseOptionalPositiveNumber(draft.biasTeeC, "biasTeeC"),
    bias_tee_l: parseOptionalPositiveNumber(draft.biasTeeL, "biasTeeL"),
    r_load: parseOptionalPositiveNumber(draft.rLoad, "rLoad"),
    dc_bias_current: parseRequiredNumber(draft.dcBiasCurrent, "dcBiasCurrent"),
    dc_bias_voltage: parseOptionalNumber(draft.dcBiasVoltage, "dcBiasVoltage"),
    rf_power_dbm: parseOptionalNumber(draft.rfPowerDbm, "rfPowerDbm"),
    rf_frequency_hz: parseOptionalPositiveNumber(draft.rfFrequencyHz, "rfFrequencyHz"),
    rf_phase_rad: parseRequiredNumber(draft.rfPhaseRad, "rfPhaseRad"),
    field_line_drive,
    dc_envelope,
    schema_version: draft.schemaVersion.trim() || "mtj_external_circuit.v1",
  };
}

export function validateExternalCircuitDraft(draft: ExternalCircuitDraft): Record<string, string | null> {
  const errors: Record<string, string | null> = {};
  errors.id = draft.id.trim() ? null : "External circuit ID is required.";
  errors.tunnelBarrierId = draft.tunnelBarrierId.trim() ? null : "Tunnel barrier reference ID is required.";
  try {
    parsePositiveNumber(draft.z0, "z0");
    errors.z0 = null;
  } catch (err) {
    errors.z0 = err instanceof Error ? err.message : String(err);
  }
  try {
    parseNonNegativeNumber(draft.rSeries, "rSeries");
    errors.rSeries = null;
  } catch (err) {
    errors.rSeries = err instanceof Error ? err.message : String(err);
  }
  try {
    parseOptionalNumber(draft.rfPowerDbm, "rfPowerDbm");
    errors.rfPowerDbm = null;
  } catch (err) {
    errors.rfPowerDbm = err instanceof Error ? err.message : String(err);
  }
  return errors;
}

export function buildVoronoiFieldFromDraft(
  draft: VoronoiGranularDraft,
): SceneVoronoiParameterField {
  return {
    object_id: draft.objectId.trim() || "free_layer",
    grain_size: parsePositiveNumber(draft.grainSize, "grainSize"),
    gb_exchange_scale: parseNonNegativeNumber(draft.gbExchangeScale, "gbExchangeScale"),
    seed: Number(draft.seed.trim() || "1"),
    ms_std: parseNonNegativeNumber(draft.msStd, "msStd"),
    ku1_mean: parseRequiredNumber(draft.ku1Mean, "ku1Mean"),
    ku1_std: parseNonNegativeNumber(draft.ku1Std, "ku1Std"),
    axis_distribution: draft.axisDistribution,
  };
}
