export type ChartDimension =
  | "arbitrary"
  | "dimensionless"
  | "energy"
  | "energy_density"
  | "field"
  | "frequency"
  | "magnetic_flux_density"
  | "phase"
  | "power"
  | "rate"
  | "time"
  | "wavevector";

export interface ChartUnit {
  canonicalUnit: string;
  dimension: ChartDimension;
  scaleToCanonical: number;
  unit: string;
}

/** Vacuum permeability μ₀ [T·m/A] for explicit magnetic field H ↔ flux density B conversion. */
export const MU_0_T_PER_A_PER_M = 4 * Math.PI * 1e-7;

const UNIT_DEFINITIONS: Readonly<Record<string, Omit<ChartUnit, "unit">>> =
  Object.freeze({
    "": {
      canonicalUnit: "1",
      dimension: "dimensionless",
      scaleToCanonical: 1,
    },
    "1": {
      canonicalUnit: "1",
      dimension: "dimensionless",
      scaleToCanonical: 1,
    },
    "a.u.": {
      canonicalUnit: "a.u.",
      dimension: "arbitrary",
      scaleToCanonical: 1,
    },
    "rad": {
      canonicalUnit: "rad",
      dimension: "phase",
      scaleToCanonical: 1,
    },
    "fs": { canonicalUnit: "s", dimension: "time", scaleToCanonical: 1e-15 },
    "ps": { canonicalUnit: "s", dimension: "time", scaleToCanonical: 1e-12 },
    "ns": { canonicalUnit: "s", dimension: "time", scaleToCanonical: 1e-9 },
    "µs": { canonicalUnit: "s", dimension: "time", scaleToCanonical: 1e-6 },
    "us": { canonicalUnit: "s", dimension: "time", scaleToCanonical: 1e-6 },
    "ms": { canonicalUnit: "s", dimension: "time", scaleToCanonical: 1e-3 },
    "s": { canonicalUnit: "s", dimension: "time", scaleToCanonical: 1 },
    "Hz": {
      canonicalUnit: "Hz",
      dimension: "frequency",
      scaleToCanonical: 1,
    },
    "kHz": {
      canonicalUnit: "Hz",
      dimension: "frequency",
      scaleToCanonical: 1e3,
    },
    "MHz": {
      canonicalUnit: "Hz",
      dimension: "frequency",
      scaleToCanonical: 1e6,
    },
    "GHz": {
      canonicalUnit: "Hz",
      dimension: "frequency",
      scaleToCanonical: 1e9,
    },
    "THz": {
      canonicalUnit: "Hz",
      dimension: "frequency",
      scaleToCanonical: 1e12,
    },
    "1/s": { canonicalUnit: "1/s", dimension: "rate", scaleToCanonical: 1 },
    "s^-1": { canonicalUnit: "1/s", dimension: "rate", scaleToCanonical: 1 },
    "s⁻¹": { canonicalUnit: "1/s", dimension: "rate", scaleToCanonical: 1 },
    "1/ms": { canonicalUnit: "1/s", dimension: "rate", scaleToCanonical: 1e3 },
    "ms⁻¹": { canonicalUnit: "1/s", dimension: "rate", scaleToCanonical: 1e3 },
    "1/µs": { canonicalUnit: "1/s", dimension: "rate", scaleToCanonical: 1e6 },
    "µs⁻¹": { canonicalUnit: "1/s", dimension: "rate", scaleToCanonical: 1e6 },
    "1/ns": { canonicalUnit: "1/s", dimension: "rate", scaleToCanonical: 1e9 },
    "ns⁻¹": { canonicalUnit: "1/s", dimension: "rate", scaleToCanonical: 1e9 },
    "1/ps": { canonicalUnit: "1/s", dimension: "rate", scaleToCanonical: 1e12 },
    "ps⁻¹": { canonicalUnit: "1/s", dimension: "rate", scaleToCanonical: 1e12 },
    "1/fs": { canonicalUnit: "1/s", dimension: "rate", scaleToCanonical: 1e15 },
    "fs⁻¹": { canonicalUnit: "1/s", dimension: "rate", scaleToCanonical: 1e15 },
    "aW": { canonicalUnit: "W", dimension: "power", scaleToCanonical: 1e-18 },
    "fW": { canonicalUnit: "W", dimension: "power", scaleToCanonical: 1e-15 },
    "pW": { canonicalUnit: "W", dimension: "power", scaleToCanonical: 1e-12 },
    "nW": { canonicalUnit: "W", dimension: "power", scaleToCanonical: 1e-9 },
    "µW": { canonicalUnit: "W", dimension: "power", scaleToCanonical: 1e-6 },
    "mW": { canonicalUnit: "W", dimension: "power", scaleToCanonical: 1e-3 },
    "W": { canonicalUnit: "W", dimension: "power", scaleToCanonical: 1 },
    "kW": { canonicalUnit: "W", dimension: "power", scaleToCanonical: 1e3 },
    "zJ": { canonicalUnit: "J", dimension: "energy", scaleToCanonical: 1e-21 },
    "aJ": { canonicalUnit: "J", dimension: "energy", scaleToCanonical: 1e-18 },
    "fJ": { canonicalUnit: "J", dimension: "energy", scaleToCanonical: 1e-15 },
    "pJ": { canonicalUnit: "J", dimension: "energy", scaleToCanonical: 1e-12 },
    "nJ": { canonicalUnit: "J", dimension: "energy", scaleToCanonical: 1e-9 },
    "µJ": { canonicalUnit: "J", dimension: "energy", scaleToCanonical: 1e-6 },
    "mJ": { canonicalUnit: "J", dimension: "energy", scaleToCanonical: 1e-3 },
    "J": { canonicalUnit: "J", dimension: "energy", scaleToCanonical: 1 },
    "kJ": { canonicalUnit: "J", dimension: "energy", scaleToCanonical: 1e3 },
    "J/m3": {
      canonicalUnit: "J/m3",
      dimension: "energy_density",
      scaleToCanonical: 1,
    },
    "J/m³": {
      canonicalUnit: "J/m3",
      dimension: "energy_density",
      scaleToCanonical: 1,
    },
    "mA/m": { canonicalUnit: "A/m", dimension: "field", scaleToCanonical: 1e-3 },
    "A/m": {
      canonicalUnit: "A/m",
      dimension: "field",
      scaleToCanonical: 1,
    },
    "kA/m": { canonicalUnit: "A/m", dimension: "field", scaleToCanonical: 1e3 },
    "MA/m": { canonicalUnit: "A/m", dimension: "field", scaleToCanonical: 1e6 },
    "nT": {
      canonicalUnit: "T",
      dimension: "magnetic_flux_density",
      scaleToCanonical: 1e-9,
    },
    "µT": {
      canonicalUnit: "T",
      dimension: "magnetic_flux_density",
      scaleToCanonical: 1e-6,
    },
    "mT": {
      canonicalUnit: "T",
      dimension: "magnetic_flux_density",
      scaleToCanonical: 1e-3,
    },
    "T": {
      canonicalUnit: "T",
      dimension: "magnetic_flux_density",
      scaleToCanonical: 1,
    },
    "rad/m": {
      canonicalUnit: "rad/m",
      dimension: "wavevector",
      scaleToCanonical: 1,
    },
  });

/** Input aliases kept for resolution/conversion but omitted from duplicate dropdown options. */
const DISPLAY_OPTION_ALIASES = new Set(["us", "s^-1", "s⁻¹", "ms⁻¹", "µs⁻¹", "ns⁻¹", "ps⁻¹", "fs⁻¹"]);

export function resolveChartUnit(unit: string): ChartUnit | null {
  const definition = UNIT_DEFINITIONS[unit.trim()];
  return definition ? { ...definition, unit: unit.trim() } : null;
}

export function chartUnitsCompatible(left: string, right: string): boolean {
  const leftUnit = resolveChartUnit(left);
  const rightUnit = resolveChartUnit(right);
  if (!leftUnit || !rightUnit) return left.trim() === right.trim();
  return (
    leftUnit.dimension === rightUnit.dimension &&
    leftUnit.canonicalUnit === rightUnit.canonicalUnit
  );
}

/** Available display units within the same physical dimension for chart controls. */
export function chartDisplayUnitOptions(unit: string): string[] {
  const trimmed = unit.trim();
  const resolved = resolveChartUnit(trimmed);
  if (!resolved) return [trimmed];
  const compatible = Object.keys(UNIT_DEFINITIONS)
    .filter(
      (candidate) =>
        candidate !== "" &&
        (!DISPLAY_OPTION_ALIASES.has(candidate) || candidate === trimmed) &&
        chartUnitsCompatible(trimmed, candidate),
    );
  return [...new Set(compatible.length > 0 ? compatible : [trimmed])];
}

export function convertChartUnitValue(
  value: number,
  fromUnit: string,
  toUnit: string,
): number {
  if (!Number.isFinite(value)) return value;
  if (!chartUnitsCompatible(fromUnit, toUnit)) {
    throw new Error(
      `Incompatible chart units: ${fromUnit || "(empty)"} and ${toUnit || "(empty)"}.`,
    );
  }
  const from = resolveChartUnit(fromUnit);
  const to = resolveChartUnit(toUnit);
  if (!from || !to) return value;
  return (value * from.scaleToCanonical) / to.scaleToCanonical;
}

/**
 * Explicit vacuum permeability conversion (B = μ₀ H) between magnetic field
 * strength (`A/m` family) and magnetic flux density (`T`/`mT` family), or
 * standard in-dimension conversion when both units share a dimension.
 */
export function convertFieldOrFluxValue(
  value: number,
  fromUnit: string,
  toUnit: string,
): number {
  if (!Number.isFinite(value)) return value;
  if (chartUnitsCompatible(fromUnit, toUnit)) {
    return convertChartUnitValue(value, fromUnit, toUnit);
  }
  const from = resolveChartUnit(fromUnit);
  const to = resolveChartUnit(toUnit);
  if (from?.dimension === "field" && to?.dimension === "magnetic_flux_density") {
    const hAmpPerM = value * from.scaleToCanonical;
    return (hAmpPerM * MU_0_T_PER_A_PER_M) / to.scaleToCanonical;
  }
  if (from?.dimension === "magnetic_flux_density" && to?.dimension === "field") {
    const bTesla = value * from.scaleToCanonical;
    return (bTesla / MU_0_T_PER_A_PER_M) / to.scaleToCanonical;
  }
  throw new Error(
    `Incompatible magnetic field/flux units: ${fromUnit || "(empty)"} and ${toUnit || "(empty)"}.`,
  );
}
