export type TextureMeasurementKind = "bicoherence" | "collective" | "branches" | "energy_polarity";

export interface TextureMeasurementDescriptor {
  readonly id: string;
  readonly unit: string;
  readonly shape: readonly number[];
  readonly byteLength: number;
}

export interface TextureMeasurementBlock {
  readonly id: string;
  readonly unit: string;
  readonly shape: readonly number[];
  readonly values: readonly number[];
}

export interface TextureMeasurementResult {
  readonly resultId: string;
  readonly summary: Readonly<Record<string, unknown>>;
  readonly blocks: readonly TextureMeasurementDescriptor[];
  readonly unavailable: readonly string[];
}

export type TextureMeasurementResults = Partial<Record<TextureMeasurementKind, TextureMeasurementResult>>;

const isRecord = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === "object" && !Array.isArray(value);

export function parseTextureMeasurementObject(text: string, label: string): Record<string, unknown> {
  if (!text.trim()) return {};
  if (text.length > 262144) throw new Error(`${label} exceeds the 256 KiB input limit.`);
  let parsed: unknown;
  try { parsed = JSON.parse(text); } catch { throw new Error(`${label} must be a JSON object.`); }
  if (!isRecord(parsed)) throw new Error(`${label} must be a JSON object.`);
  return parsed;
}

export function bicoherenceEvidenceParameters(text: string): Record<string, unknown> {
  const values = parseTextureMeasurementObject(text, "Measured evidence");
  const allowed = new Set(["mode_evidence", "drive_evidence", "drive_signal", "drive_frequencies_hz",
    "mode_m_by_frequency_hz", "axisymmetric_symmetry_verified"]);
  for (const key of Object.keys(values)) if (!allowed.has(key)) throw new Error(`Unsupported evidence field: ${key}.`);
  if (values.axisymmetric_symmetry_verified !== undefined && typeof values.axisymmetric_symmetry_verified !== "boolean")
    throw new Error("axisymmetric_symmetry_verified must be a boolean.");
  if (values.mode_evidence !== undefined && (!isRecord(values.mode_evidence) ||
      typeof values.mode_evidence.source_id !== "string" || !values.mode_evidence.source_id.trim() ||
      typeof values.mode_evidence.mesh_id !== "string" || !values.mode_evidence.mesh_id.trim()))
    throw new Error("Spatial evidence requires source_id and mesh_id.");
  if (values.drive_evidence !== undefined && (!isRecord(values.drive_evidence) ||
      !["measured", "verified_off"].includes(String(values.drive_evidence.kind)) ||
      typeof values.drive_evidence.source_id !== "string" || !values.drive_evidence.source_id.trim() ||
      !Array.isArray(values.drive_signal)))
    throw new Error("Drive evidence requires kind, source_id and a recorded drive_signal.");
  return values;
}

/** Read explicit wave vectors in SI units. Empty input leaves spectra disabled. */
export function parseTextureWavevectors(text: string): readonly (readonly [number, number])[] {
  if (!text.trim()) return [];
  if (text.length > 32768) throw new Error("Wave vectors exceed the input limit.");
  let data: unknown;
  try { data = JSON.parse(text); } catch { throw new Error("Wave vectors must be a JSON array."); }
  if (!Array.isArray(data) || data.length < 1 || data.length > 64 ||
      data.some(v => !Array.isArray(v) || v.length !== 2 ||
        v.some(x => typeof x !== "number" || !Number.isFinite(x))))
    throw new Error("Supply 1 to 64 finite [kx, ky] pairs in rad/m.");
  return data as [number, number][];
}

export function collectiveMeasurementParameters(method: string, maxLagFraction: number, orbitText: string,
    gateText: string, wavevectorsText = "", primitiveText = ""): Record<string, unknown> {
  if (!["none", "drift", "rigid", "affine"].includes(method)) throw new Error("Select a removal method.");
  if (!Number.isFinite(maxLagFraction) || maxLagFraction <= 0 || maxLagFraction > 0.5)
    throw new Error("Maximum lag fraction must be in (0, 0.5].");
  const gate = parseTextureMeasurementObject(gateText, "Diffusion fit gate");
  const orbit = parseTextureMeasurementObject(orbitText, "Orbit evidence");
  if (Object.keys(orbit).length && (!isRecord(orbit.disk_centers_m) ||
      (orbit.polarities !== undefined && !isRecord(orbit.polarities))))
    throw new Error("Orbit evidence requires disk_centers_m and optional polarities by track ID.");
  if (isRecord(orbit.polarities) && Object.values(orbit.polarities).some(p => p !== -1 && p !== 1))
    throw new Error("Declared polarities must be -1 or +1.");
  const k = parseTextureWavevectors(wavevectorsText);
  const primitive = parseTextureWavevectors(primitiveText);
  if (primitive.length && (!k.length || primitive.length > 2))
    throw new Error("Crystal qualification requires wave vectors and one or two primitive vectors.");
  return {msd_analysis:{dimension:2, max_lag_fraction:maxLagFraction, removal_method:method,
    ...(Object.keys(gate).length ? {gate} : {})}, ...(Object.keys(orbit).length ? {orbit_phases:orbit} : {}),
    ...(k.length ? {k_vectors_rad_m:k} : {}),
    ...(primitive.length ? {crystal_primitive_vectors_m:primitive} : {})};
}

export interface MeasurementReference {
  readonly kind:"artifact_path" | "saved_run";
  readonly id:string;
  readonly stage?:string;
  readonly dataset?:string;
}

function referenceParameters(reference?: MeasurementReference): Record<string, unknown> {
  if (!reference) return {};
  if (!reference.id.trim()) throw new Error("Enter the reference source identity.");
  const ref = reference.kind === "artifact_path"
    ? {kind:reference.kind, path:reference.id.trim(), stage_id:reference.stage?.trim() || null,
        dataset_id:reference.dataset?.trim() || null}
    : {kind:reference.kind, run_id:reference.id.trim(), stage_id:reference.stage?.trim() || null,
        dataset_id:reference.dataset?.trim() || null};
  return {reference_source:ref};
}

export function deltaMMeasurementParameters(text: string, reference?: MeasurementReference): Record<string, unknown> {
  const options = parseTextureMeasurementObject(text, "Magnetization measurement");
  if (Object.keys(options).some(k => k !== "baseline" && k !== "region") ||
      (options.baseline !== "first_frame" && options.baseline !== "reference") || !isRecord(options.region))
    throw new Error("Magnetization measurement requires baseline and region.");
  if (options.baseline === "reference" && !reference) throw new Error("Select a reference source.");
  if (options.baseline === "first_frame" && reference) throw new Error("A reference requires the reference baseline.");
  const region = options.region;
  if (region.kind === "roi") {
    const b = region.bounds_uv_m;
    if (Object.keys(region).some(k => k !== "kind" && k !== "bounds_uv_m") ||
        !Array.isArray(b) || b.length !== 4 || b.some(x => typeof x !== "number" || !Number.isFinite(x)) ||
        b[1] <= b[0] || b[3] <= b[2]) throw new Error("ROI requires finite [u0,u1,v0,v1] bounds in metres.");
  } else if (region.kind === "cores") {
    const ids = region.track_ids;
    if (Object.keys(region).some(k => k !== "kind" && k !== "track_ids" && k !== "radius_m") ||
        !Array.isArray(ids) || !ids.length || ids.length > 64 ||
        ids.some(id => typeof id !== "string" || !id.trim()) || new Set(ids).size !== ids.length ||
        typeof region.radius_m !== "number" || !Number.isFinite(region.radius_m) || region.radius_m <= 0)
      throw new Error("Core measurement requires unique track_ids and a positive radius_m.");
  } else throw new Error("Select an ROI or cores for magnetization measurement.");
  return {delta_m_measurement:options, ...referenceParameters(reference)};
}

export function branchMeasurementParameters(group: string, exchange: number,
    reference?: MeasurementReference): Record<string, unknown> {
  if (!group.trim()) throw new Error("Select the source mode sweep group.");
  if (!Number.isFinite(exchange) || exchange <= 0 || exchange > 1)
    throw new Error("Minimum subspace exchange must be in (0, 1].");
  return {branch_tracking:{group:group.trim(), min_subspace_exchange:exchange, use_reference:!!reference},
    ...referenceParameters(reference)};
}

export function coreEnergyMeasurementParameters(track: string | null, group: string,
    reference?: MeasurementReference): Record<string, unknown> {
  if (!track) throw new Error("Select a measured track.");
  if (!group.trim()) throw new Error("Select the source core energy group.");
  return {track_id:track, compute_bicoherence:false,
    core_energy_polarity:{group:group.trim(), use_reference:!!reference}, ...referenceParameters(reference)};
}

export function measurementRecord(value: unknown): Record<string, unknown> {
  return isRecord(value) ? value : {};
}

export function measurementNumber(value: unknown): string {
  return typeof value === "number" && Number.isFinite(value) ? Number(value.toPrecision(5)).toString() : "Unavailable";
}
