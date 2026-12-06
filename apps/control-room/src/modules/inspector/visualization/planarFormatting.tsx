import type { ReactNode } from "react";

import { resolveCanonicalQuantityId } from "@/kernel/api/quantityIds";
import { isDirectionColormap } from "@/shared/visualization/directionColor";
import { scalarColorPaletteGradientCss } from "@/shared/visualization/scalarColorPalette";

export type PlanarLengthUnit = "nm" | "µm" | "mm" | "m";

export const PLANAR_LENGTH_UNITS: readonly PlanarLengthUnit[] = ["nm", "µm", "mm", "m"];

export const PLANAR_LENGTH_UNIT_FACTORS: Readonly<Record<PlanarLengthUnit, number>> = {
  nm: 1e-9,
  "µm": 1e-6,
  mm: 1e-3,
  m: 1,
};

const LENGTH_UNIT_SUFFIX_FACTORS: Readonly<Record<string, number>> = {
  nm: 1e-9,
  um: 1e-6,
  "µm": 1e-6,
  "μm": 1e-6,
  mm: 1e-3,
  cm: 1e-2,
  m: 1,
};

const UNICODE_MINUS = "\u2212";
const THIN_SPACE = "\u2009";

/** Choose a human-scale SI length unit from a reference extent/magnitude in metres. */
export function selectAdaptiveLengthUnit(referenceMeters: number): PlanarLengthUnit {
  const abs = Math.abs(referenceMeters);
  if (!Number.isFinite(abs) || abs === 0) return "nm";
  if (abs >= 1) return "m";
  if (abs >= 1e-3) return "mm";
  if (abs >= 1e-6) return "µm";
  return "nm";
}

/** Choose a shared SI length unit across several bounds/coordinates in metres. */
export function selectAdaptiveBoundsUnit(values: readonly number[]): PlanarLengthUnit {
  let maxAbs = 0;
  for (const value of values) {
    if (Number.isFinite(value)) {
      const abs = Math.abs(value);
      if (abs > maxAbs) maxAbs = abs;
    }
  }
  return selectAdaptiveLengthUnit(maxAbs);
}

/** Format a length in metres as an ASCII numeric string in `unit` (safe for input fields). */
export function formatLengthInUnit(meters: number, unit: PlanarLengthUnit): string {
  if (!Number.isFinite(meters)) return "";
  const scaled = meters / PLANAR_LENGTH_UNIT_FACTORS[unit];
  const rounded = Number(scaled.toFixed(3));
  return Object.is(rounded, -0) ? "0" : String(rounded);
}

/** Format a display length with typographic minus and thin-spaced SI unit (`nm / µm / mm / m`). */
export function formatAdaptiveLength(
  meters: number,
  preferredUnit?: PlanarLengthUnit,
): string {
  if (!Number.isFinite(meters)) return "—";
  const unit = preferredUnit ?? selectAdaptiveLengthUnit(meters);
  const scaled = meters / PLANAR_LENGTH_UNIT_FACTORS[unit];
  const abs = Math.abs(scaled);
  const decimals = abs >= 100 ? 0 : abs >= 10 ? 1 : 2;
  const fixed = abs < 1e-9 ? "0" : scaled.toFixed(decimals);
  const clean = fixed.replace(/\.00$/, "").replace(/(\.\d)0$/, "$1");
  const normalized = clean === "-0" ? "0" : clean.replace(/^-/, UNICODE_MINUS);
  return `${normalized}${THIN_SPACE}${unit}`;
}

/**
 * Parse a user-entered length string into metres. Accepts an explicit SI suffix
 * (`nm`, `um`, `µm`, `mm`, `cm`, `m`) or defaults to `defaultUnit`.
 */
export function parseLengthToMeters(
  raw: string,
  defaultUnit: PlanarLengthUnit,
): number | null {
  const trimmed = raw.trim().replaceAll(UNICODE_MINUS, "-");
  if (trimmed === "") return null;
  const match = /^([+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?)\s*([a-zA-Zµμ]*)$/.exec(trimmed);
  if (!match) return null;
  const numeric = Number(match[1]);
  if (!Number.isFinite(numeric)) return null;
  const suffix = match[2] ?? "";
  if (!suffix) {
    return numeric * PLANAR_LENGTH_UNIT_FACTORS[defaultUnit];
  }
  const factor = LENGTH_UNIT_SUFFIX_FACTORS[suffix.toLowerCase()] ?? LENGTH_UNIT_SUFFIX_FACTORS[suffix];
  return factor !== undefined ? numeric * factor : null;
}

/** Format a numeric readout with typographic minus sign for tabular UI output. */
export function formatTabularReadout(text: string): string {
  return text.replace(/^-/, UNICODE_MINUS);
}

const DIRECTION_SPECTRUM_GRADIENT =
  "linear-gradient(90deg in srgb, hsl(0 100% 50%), hsl(60 100% 50%), hsl(120 100% 50%), hsl(180 100% 50%), hsl(240 100% 50%), hsl(300 100% 50%), hsl(360 100% 50%))";

/** CSS `linear-gradient(90deg in srgb, ...)` preview swatch for any planar colormap. */
export function planarColormapGradientCss(colormap: string): string {
  if (isDirectionColormap(colormap)) return DIRECTION_SPECTRUM_GRADIENT;
  return scalarColorPaletteGradientCss(colormap, "90deg");
}

type QuantitySymbolSpec = { base: string; sub?: string; sup?: string };

const QUANTITY_SYMBOL_SPECS: Readonly<Record<string, QuantitySymbolSpec>> = {
  m: { base: "m" },
  H_eff: { base: "H", sub: "eff" },
  H_demag: { base: "H", sub: "demag" },
  H_ex: { base: "H", sub: "ex" },
  H_ext: { base: "H", sub: "ext" },
  H_ani: { base: "H", sub: "ani" },
  H_ani_cubic: { base: "H", sub: "cub" },
  H_dmi: { base: "H", sub: "DMI" },
  H_dmi_bulk: { base: "H", sub: "DMI" },
  H_rotated_dmi: { base: "H", sub: "DMI" },
  H_drive: { base: "H", sub: "drv" },
  H_ant: { base: "H", sub: "ant" },
  H_oe: { base: "H", sub: "Oe" },
  H_mel: { base: "H", sub: "mel" },
  H_therm: { base: "H", sub: "th" },
  B_drive: { base: "B", sub: "drv" },
  E_ex: { base: "E", sub: "ex" },
  E_demag: { base: "E", sub: "demag" },
  E_ani: { base: "E", sub: "ani" },
  E_dmi: { base: "E", sub: "DMI" },
  E_rotated_dmi: { base: "E", sub: "DMI" },
  E_ext: { base: "E", sub: "Z" },
  E_total: { base: "E", sub: "tot" },
  e_tot: { base: "e", sub: "tot" },
  eden_ex: { base: "e", sub: "ex" },
  eden_demag: { base: "e", sub: "demag" },
  eden_ani: { base: "e", sub: "ani" },
  eden_dmi: { base: "e", sub: "DMI" },
  eden_rotated_dmi: { base: "e", sub: "DMI" },
  eden_ext: { base: "e", sub: "Z" },
  eden_drive: { base: "e", sub: "drv" },
  eden_el: { base: "e", sub: "el" },
  eden_kin_el: { base: "e", sub: "kin" },
  eden_mel: { base: "e", sub: "mel" },
  eden_total: { base: "e", sub: "tot" },
  eps: { base: "ε" },
  gl_strain: { base: "E", sub: "GL" },
  u: { base: "u" },
  u_dot: { base: "u̇" },
  pressure: { base: "p" },
  omega_rot: { base: "ω", sub: "rot" },
  omega_lat_dot: { base: "Ω", sub: "lat" },
  sigma: { base: "σ" },
  pk2_stress: { base: "S", sub: "PK2" },
  pk1_stress: { base: "P", sub: "PK1" },
  sigma_rot: { base: "σ", sub: "rot" },
  sigma_edh: { base: "σ", sub: "EdH" },
  phi: { base: "φ" },
  phi_e: { base: "φ", sub: "e" },
  e_field: { base: "E" },
  d_field: { base: "D" },
  V_electric: { base: "V" },
  J_charge: { base: "J", sub: "c" },
  spin_potential: { base: "μ", sub: "s" },
  spin_current_tensor: { base: "J", sub: "s" },
  torque: { base: "τ" },
  dm_dt: { base: "∂m/∂t" },
  mat_ms: { base: "M", sub: "s" },
  mat_aex: { base: "A", sub: "ex" },
  mat_alpha: { base: "α" },
  mat_dind: { base: "D", sub: "ind" },
  mat_dbulk: { base: "D", sub: "bulk" },
  frozen_spins: { base: "χ", sub: "f" },
};

/** Render a STIX Two Text physics symbol for a quantity ID, or null if unmapped. */
export function renderQuantitySymbol(quantityId: string): ReactNode {
  const canonical = resolveCanonicalQuantityId(quantityId);
  const spec = QUANTITY_SYMBOL_SPECS[canonical] ?? QUANTITY_SYMBOL_SPECS[quantityId.trim()];
  if (!spec) return null;
  return (
    <span aria-hidden="true" className="fm-sym fm-planar-symbol">
      {spec.base}
      {spec.sub ? <sub>{spec.sub}</sub> : null}
      {spec.sup ? <sup>{spec.sup}</sup> : null}
    </span>
  );
}

/** Render a STIX Two Text italic coordinate axis symbol (`x`, `y`, `z`, `u`, `v`). */
export function renderAxisSymbol(axis: string): ReactNode {
  return (
    <span aria-hidden="true" className="fm-sym fm-planar-axis-symbol">
      {axis}
    </span>
  );
}
