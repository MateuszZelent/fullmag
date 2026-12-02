/**
 * Continuous magnon-to-phonon hybridization color mapping for coupled
 * magnetoelastic dispersion branches (`mode_hybridization_index`, χ_ph ∈ [0, 1]).
 *
 * - χ_ph = 0   → pure magnon character   (`--fm-chart-blue`)
 * - χ_ph = 0.5 → hybridized magnon-polaron (`--fm-chart-mauve`)
 * - χ_ph = 1   → pure phonon character   (`--fm-chart-peach`)
 *
 * Callers MUST pass resolved theme token strings (from `FullmagChartTokens` or
 * `ResolvedChartThemePalette`); no raw hex literals are stored here.
 */

export interface HybridizationColorStops {
  readonly magnon: string;
  readonly polaron: string;
  readonly phonon: string;
}

export type HybridizationRegime =
  | "magnon-like"
  | "hybridized polaron"
  | "phonon-like";

export const HYBRIDIZATION_GRADIENT_CSS =
  "linear-gradient(to right, var(--fm-chart-blue), var(--fm-chart-mauve), var(--fm-chart-peach))";

export function clampHybridizationIndex(chiPh: number): number {
  if (!Number.isFinite(chiPh)) return 0;
  if (chiPh <= 0) return 0;
  if (chiPh >= 1) return 1;
  return chiPh;
}

export function classifyHybridizationRegime(chiPh: number): HybridizationRegime {
  const clamped = clampHybridizationIndex(chiPh);
  if (clamped < 0.25) return "magnon-like";
  if (clamped > 0.75) return "phonon-like";
  return "hybridized polaron";
}

export function formatHybridizationIndex(chiPh: number): string {
  const clamped = clampHybridizationIndex(chiPh);
  return `${clamped.toFixed(3)} (${classifyHybridizationRegime(clamped)})`;
}

export function meanHybridizationIndex(
  values: readonly (number | null | undefined)[],
): number | null {
  let sum = 0;
  let count = 0;
  for (const value of values) {
    if (typeof value === "number" && Number.isFinite(value)) {
      sum += clampHybridizationIndex(value);
      count += 1;
    }
  }
  return count > 0 ? sum / count : null;
}

export function parseCssRgbTriplet(
  color: string,
): readonly [number, number, number] | null {
  const trimmed = color.trim();
  const hexMatch = /^#([0-9a-f]{6})$/i.exec(trimmed);
  if (hexMatch) {
    const hex = hexMatch[1]!;
    return [
      Number.parseInt(hex.slice(0, 2), 16),
      Number.parseInt(hex.slice(2, 4), 16),
      Number.parseInt(hex.slice(4, 6), 16),
    ];
  }
  const rgbMatch = /^rgba?\(\s*([0-9.]+)(?:\s*,\s*|\s+)([0-9.]+)(?:\s*,\s*|\s+)([0-9.]+)/i.exec(
    trimmed,
  );
  if (rgbMatch) {
    const r = Number.parseFloat(rgbMatch[1]!);
    const g = Number.parseFloat(rgbMatch[2]!);
    const b = Number.parseFloat(rgbMatch[3]!);
    if (Number.isFinite(r) && Number.isFinite(g) && Number.isFinite(b)) {
      return [
        Math.max(0, Math.min(255, Math.round(r))),
        Math.max(0, Math.min(255, Math.round(g))),
        Math.max(0, Math.min(255, Math.round(b))),
      ];
    }
  }
  return null;
}

export function interpolateHybridizationColor(
  chiPh: number,
  stops: HybridizationColorStops,
): string {
  const t = clampHybridizationIndex(chiPh);
  const magnon = parseCssRgbTriplet(stops.magnon);
  const polaron = parseCssRgbTriplet(stops.polaron);
  const phonon = parseCssRgbTriplet(stops.phonon);
  if (!magnon || !polaron || !phonon) {
    return t < 0.25 ? stops.magnon : t > 0.75 ? stops.phonon : stops.polaron;
  }
  const [from, to, localT] =
    t <= 0.5
      ? ([magnon, polaron, t * 2] as const)
      : ([polaron, phonon, (t - 0.5) * 2] as const);
  const r = Math.round(from[0] + (to[0] - from[0]) * localT);
  const g = Math.round(from[1] + (to[1] - from[1]) * localT);
  const b = Math.round(from[2] + (to[2] - from[2]) * localT);
  return `rgb(${r}, ${g}, ${b})`;
}
