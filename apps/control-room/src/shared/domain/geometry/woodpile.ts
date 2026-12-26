/** SI geometry shared by creation, Inspector and viewport. Only these ten
 * parameters are authored. Penetration and contact state are derived. */
export type WoodpileParams = {
  layers: number;
  rods_per_layer: number;
  length: number;
  radius: number;
  half_height: number;
  pitch: number;
  axis_spacing: number;
  shell_thickness: number;
  stagger: number;
  mode: "union" | "partition" | "separate";
};

export const DEFAULT_WOODPILE: WoodpileParams = {
  layers: 2, rods_per_layer: 3, length: 300e-9, radius: 30e-9, half_height: 10e-9,
  pitch: 90e-9, axis_spacing: 18e-9, shell_thickness: 0, stagger: 0, mode: "union",
};

/** Finite three-rod reconstruction. Material assignment is independent. */
export function woodpileShellPreset(layers: number): WoodpileParams {
  return {
    layers, rods_per_layer: 3, length: 4.31e-6, radius: 125e-9, half_height: 350e-9,
    pitch: 1e-6, axis_spacing: Math.SQRT2 * 1e-6 / 4, shell_thickness: 30e-9,
    stagger: 0.5e-6, mode: "union",
  };
}

export function readWoodpileParams(params: Record<string, unknown>): WoodpileParams {
  // Default only omitted fields. Malformed input stays visible to validation.
  const result = { ...DEFAULT_WOODPILE };
  for (const key of Object.keys(result) as (keyof WoodpileParams)[]) {
    if (Object.hasOwn(params, key)) {
      if (key === "mode") result.mode = params.mode as WoodpileParams["mode"];
      else result[key] = typeof params[key] === "number" ? params[key] : NaN;
    }
  }
  return result;
}

export function withWoodpilePenetration(p: WoodpileParams, penetration: number): WoodpileParams {
  return { ...p, axis_spacing: 2 * p.half_height - penetration };
}

function tangent(a: number, b: number) {
  return Math.abs(a - b) <= 1e-14 * Math.max(Math.abs(a), Math.abs(b));
}

export function woodpileMetrics(p: WoodpileParams) {
  const diameter = 2 * p.half_height;
  const penetration = diameter - p.axis_spacing;
  const state: "tangent" | "overlap" | "gap" = tangent(p.axis_spacing, diameter)
    ? "tangent" : penetration > 0 ? "overlap" : "gap";
  const innerDiameter = 2 * (p.half_height - p.shell_thickness);
  const inner_state: typeof state | undefined = !p.shell_thickness ? undefined
    : tangent(p.axis_spacing, innerDiameter) ? "tangent"
    : p.axis_spacing < innerDiameter ? "overlap" : "gap";
  const ratio = p.axis_spacing / diameter;
  const width = state === "overlap"
    ? 2 * p.radius * Math.sqrt((1 - ratio) * (1 + ratio))
    : 0;
  const size: [number, number, number] = [
    p.length,
    p.layers > 1 ? p.length : (p.rods_per_layer - 1) * p.pitch + 2 * p.radius,
    (p.layers - 1) * p.axis_spacing + diameter,
  ];
  return {
    penetration, state, inner_state, width, area: width ** 2, size, verticalPeriod: 4 * p.axis_spacing,
    rods: p.layers * p.rods_per_layer, crossings: (p.layers - 1) * p.rods_per_layer ** 2,
  };
}

export function validateWoodpile(p: WoodpileParams): string | null {
  if (![p.layers, p.rods_per_layer].every((v) => Number.isSafeInteger(v) && v >= 1)) {
    return "Layers and rods per layer must be positive integers.";
  }
  if (p.layers * p.rods_per_layer > 2500) return "FEM geometry supports at most 2,500 rods.";
  if (![p.length, p.radius, p.half_height, p.pitch, p.axis_spacing].every((v) => Number.isFinite(v) && v > 0)) {
    return "Rod dimensions, pitch and axis spacing must be finite and positive.";
  }
  if (!Number.isFinite(p.stagger)) return "Enter a finite stagger.";
  if (!["union", "partition", "separate"].includes(p.mode)) return "Choose how to combine the rods.";
  if (p.length <= 2 * p.radius) return "Length must exceed twice the horizontal radius.";
  if (p.rods_per_layer > 1 && p.pitch <= 2 * p.radius) return "Increase pitch to separate parallel rods.";
  if (p.layers > 2 && p.axis_spacing <= p.half_height) return "Increase spacing to avoid overlap with nonadjacent layers.";
  const reach = (p.rods_per_layer - 1) * p.pitch / 2 + (p.layers > 2 ? Math.abs(p.stagger) : 0);
  if (p.layers > 1 && reach + woodpileMetrics(p).width / 2 > p.length / 2 - p.radius) {
    return "Increase rod length or reduce pitch or stagger to keep crossings clear of the end caps.";
  }
  const limit = Math.min(p.radius, p.half_height) ** 2 / Math.max(p.radius, p.half_height);
  if (!Number.isFinite(p.shell_thickness) || p.shell_thickness < 0 || p.shell_thickness >= limit) {
    return "Shell thickness must be nonnegative and below the minimum radius of curvature (" +
      Number((limit * 1e9).toPrecision(6)) + " nm).";
  }
  if (p.layers === 1) return null;
  const state = woodpileMetrics(p).state;
  if (state === "tangent") return "Tangent rods form a singular contact. Set a gap or positive penetration.";
  if (p.mode === "separate" && state === "overlap") return "Separate rods require a gap. Choose Union or Partition for overlap.";
  if (p.shell_thickness > 0 && tangent(p.axis_spacing, 2 * (p.half_height - p.shell_thickness))) {
    return "The inner cores are tangent. Change axis spacing or shell thickness.";
  }
  return null;
}
