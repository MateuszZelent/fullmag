import { apmFromTesla, DEFAULT_RELAX_TORQUE_APM, teslaFromApm } from "./torqueUnits";

export const CUSTOM_RELAX_TORQUE_PRESET_ID = "custom";

/** Named stop thresholds. Only the numeric A/m value is stored in a study. */
export const RELAX_TORQUE_PRESETS = [
  { id: "light", label: "Light", thresholdApm: apmFromTesla(1e-5) },
  { id: "medium", label: "Medium", thresholdApm: DEFAULT_RELAX_TORQUE_APM },
  { id: "strong", label: "Strong", thresholdApm: apmFromTesla(1e-7) },
  { id: "very_strong", label: "Very strong", thresholdApm: 3e-3 },
] as const;

// Absorbs display-unit round trips, not deliberate edits.
const PRESET_MATCH_RELATIVE_TOLERANCE = 1e-6;
const DOUBLE_PRECISION_CAUTION_APM = 1e-2;
const SINGLE_PRECISION_CAUTION_APM = 1e-1;

export function relaxTorquePresetId(thresholdApm: number): string {
  const preset = RELAX_TORQUE_PRESETS.find(
    (candidate) =>
      Math.abs(thresholdApm - candidate.thresholdApm) <=
      PRESET_MATCH_RELATIVE_TOLERANCE * candidate.thresholdApm,
  );
  return preset?.id ?? CUSTOM_RELAX_TORQUE_PRESET_ID;
}

export function formatRelaxTorqueApm(thresholdApm: number): string {
  return `${Number(thresholdApm.toPrecision(3))} A/m`;
}

export function formatRelaxTorquePair(thresholdApm: number): string {
  return `${formatRelaxTorqueApm(thresholdApm)} · ${Number(teslaFromApm(thresholdApm).toPrecision(2)).toExponential()} T`;
}

export function relaxTorqueCaution(
  thresholdApm: number,
  precision?: string,
): string | null {
  const limit =
    precision === "single" ? SINGLE_PRECISION_CAUTION_APM : DOUBLE_PRECISION_CAUTION_APM;
  if (!(thresholdApm > 0) || thresholdApm >= limit) return null;
  return "This torque threshold is very strict. Numerical precision may prevent the solver from reaching it, so the stage can end at the step limit or with a solver error.";
}
