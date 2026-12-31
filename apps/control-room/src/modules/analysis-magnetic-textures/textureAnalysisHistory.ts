import type { AnalysisSource, SavedAnalysisRecord } from "@/kernel/analysis";
import type { TextureAnalysisJobOperationV2 } from "@/kernel/api/apiTypes";
import { sha256HexSync } from "./magneticTexturesReportDownload";
import { compactTextureSceneBinding, readTextureSceneBinding, readTextureSourceProof, rebindTextureIds,
  type TextureSceneBinding, type TextureSourceProof } from "./textureSceneBinding";
import type { TextureReview } from "./textureReviewPersistence";

const SCHEMA = "analysis.magnetic-textures.analysis-recipe.v1";
const OPS: readonly TextureAnalysisJobOperationV2[] = ["detect","track","lattice","collective","waveguide",
  "classify_modes","thiele_fit","bicoherence_3ms"];
const ROOT_KEYS = new Set(["object_id","support","track_id","frame_id","segment_id","overrides","config",
  "analysis_device","classifier_config","recorded_modes","waveguide","waveguide_map","waveguide_probes",
  "protocol","scattering_from_probes","msd_analysis","orbit_phases","k_vectors_rad_m","delta_m_measurement",
  "crystal_primitive_vectors_m","peak","branch_tracking","core_energy_polarity","compute_bicoherence",
  "hilbert","fit_config","fit_inputs","coordinate","segment_samples","overlap_fraction","allow_resample",
  "drive_frequencies_hz","mode_m_by_frequency_hz","axisymmetric_symmetry_verified","mode_evidence","drive_evidence"]);
const PRIVATE_KEY = /(?:path|source|secret|token|password|credential|payload|blob|raw|equilibrium|magnetization|signal|^real$|^imag$|^modes$)/i;
const LOCAL_KEY = /(?:track|frame|segment|event|mode)_ids?$/i;

function digest(value: unknown): string {
  return sha256HexSync(new TextEncoder().encode(JSON.stringify(value)));
}
export function textureOwnerHash(id: string): string { return digest(["magnetic-textures-owner.v1", id]); }
function recipeId(resultId: string, p: TextureSourceProof): string {
  return "magnetic-textures-recipe-" + digest([resultId,p.kind,p.sha256,p.scopeSha256,p.discretization,p.execution]);
}

function object(v: unknown): v is Record<string,unknown> {
  return Boolean(v && typeof v === "object" && !Array.isArray(v));
}

/** Store only small, explicitly recognized request parameters. Never serialize
 * source paths, raw fields, signals, external references or result blocks. */
export function safeTextureRecipeParameters(value: unknown): Readonly<Record<string,unknown>> | null {
  if (!object(value) || Object.keys(value).some(k => !ROOT_KEYS.has(k))) return null;
  let nodes = 0;
  const valid = (v: unknown, depth: number): boolean => {
    if (++nodes > 2048 || depth > 8) return false;
    if (v === null || typeof v === "boolean") return true;
    if (typeof v === "number") return Number.isFinite(v);
    if (typeof v === "string") return v.length <= 160 && /^[A-Za-z0-9 _.,:+()|=-]*$/.test(v) &&
      !/(?:token|password|secret|credential)\s*[:=]/i.test(v) && !/^[A-Za-z]:/.test(v);
    if (Array.isArray(v)) return v.length <= 128 && v.every(x => valid(x, depth+1));
    return object(v) && Object.entries(v).every(([k,item]) => /^[A-Za-z0-9_+-]{1,100}$/.test(k) &&
      !PRIVATE_KEY.test(k) && valid(item,depth+1));
  };
  if (!Object.entries(value).every(([k,v]) => !PRIVATE_KEY.test(k) && valid(v,0))) return null;
  return JSON.stringify(value).length <= 32768 ? value : null;
}

export interface TextureAnalysisRecipe {
  readonly recordId: string;
  readonly resultId: string;
  readonly operation: TextureAnalysisJobOperationV2;
  readonly parameters: Readonly<Record<string,unknown>> | null;
  readonly phasor: TextureReview["phasorConvention"];
  readonly sourceProof: TextureSourceProof;
  readonly ownerHash: string;
  readonly recordedAt: string;
  readonly binding?: TextureSceneBinding;
}

function hasLocalIds(value: unknown): boolean {
  if (Array.isArray(value)) return value.some(hasLocalIds);
  return object(value) && Object.entries(value).some(([k,v]) =>
    LOCAL_KEY.test(k) || k === "disk_centers_m" || k === "polarities" || hasLocalIds(v));
}

export function textureAnalysisRecipeRecord(source: AnalysisSource, resultId: string,
  operation: TextureAnalysisJobOperationV2, parameters: Readonly<Record<string,unknown>>,
  phasor: TextureReview["phasorConvention"], sourceProof: TextureSourceProof,
  binding: TextureSceneBinding | null): SavedAnalysisRecord | null {
  if (!/^[A-Za-z0-9_.:-]{1,160}$/.test(resultId)) return null;
  const safe = safeTextureRecipeParameters(parameters);
  // Persist only the track anchors referenced by this recipe.
  const trackIds: string[] = [];
  const collect = (v: unknown, key = ""): void => {
    if (typeof v === "string" && ["track_id","from_track_id","to_track_id","reference_track_id"].includes(key)) trackIds.push(v);
    else if (Array.isArray(v)) {
      if (key === "track_ids" || key === "selected_track_ids") v.forEach(x=>{ if (typeof x === "string") trackIds.push(x); });
      else v.forEach(x=>collect(x));
    } else if (object(v)) {
      if (key === "disk_centers_m" || key === "polarities") trackIds.push(...Object.keys(v));
      else Object.entries(v).forEach(([k,x])=>collect(x,k));
    }
  };
  if (safe && hasLocalIds(safe)) collect(safe);
  const localBinding = safe && hasLocalIds(safe) ? compactTextureSceneBinding(binding,trackIds,[]) : undefined;
  const recordId = recipeId(resultId, sourceProof);
  const recipe: TextureAnalysisRecipe = {recordId,resultId,operation,parameters:safe,phasor,sourceProof,
    ownerHash:textureOwnerHash(source.id),recordedAt:new Date().toISOString(),
    ...(localBinding ? {binding:localBinding} : {})};
  return {recordId,sourceId:"magnetic-textures-scene",moduleId:"analysis.magnetic-textures",
    kind:"postprocess-recipe",label:"Magnetic Textures analysis recipe",schemaVersion:SCHEMA,
    payload:{recipe},updatedAtIso:recipe.recordedAt};
}

export function readTextureAnalysisRecipes(records: readonly SavedAnalysisRecord[]): readonly TextureAnalysisRecipe[] {
  return records.flatMap((record): TextureAnalysisRecipe[] => {
    if (record.moduleId !== "analysis.magnetic-textures" || record.kind !== "postprocess-recipe" ||
        record.schemaVersion !== SCHEMA) return [];
    const v = record.payload.recipe;
    if (!object(v) || typeof v.resultId !== "string" || !/^[A-Za-z0-9_.:-]{1,160}$/.test(v.resultId) ||
        typeof v.operation !== "string" || !OPS.includes(v.operation as TextureAnalysisJobOperationV2) ||
        (v.phasor !== "exp_plus_i_omega_t" && v.phasor !== "exp_minus_i_omega_t") ||
        typeof v.ownerHash !== "string" || !/^[a-f0-9]{64}$/.test(v.ownerHash) ||
        typeof v.recordedAt !== "string" || !Number.isFinite(Date.parse(v.recordedAt))) return [];
    const sourceProof = readTextureSourceProof(v.sourceProof);
    if (!sourceProof || record.recordId !== recipeId(v.resultId, sourceProof) ||
        v.recordId !== record.recordId) return [];
    const binding = readTextureSceneBinding(v.binding);
    if (v.binding != null && !binding) return [];
    const parameters = v.parameters === null ? null : safeTextureRecipeParameters(v.parameters);
    if (v.parameters !== null && !parameters) return [];
    return [{recordId:record.recordId,resultId:v.resultId,operation:v.operation as TextureAnalysisJobOperationV2,
      parameters,phasor:v.phasor,sourceProof,ownerHash:v.ownerHash,recordedAt:v.recordedAt,...(binding ? {binding} : {})}];
  }).sort((a,b)=>b.recordedAt.localeCompare(a.recordedAt) || a.recordId.localeCompare(b.recordId));
}

/** Rebinding is limited to track identities with measured evidence. Frame,
 * segment, event and mode IDs require a new explicit selection. */
export function textureRecipeParametersForSource(recipe: TextureAnalysisRecipe, sourceId: string,
  currentBinding: TextureSceneBinding | null): Readonly<Record<string,unknown>> {
  if (!recipe.parameters) throw new Error("This recipe contains inputs that cannot be stored safely. Enter them again.");
  if (recipe.ownerHash === textureOwnerHash(sourceId) || !hasLocalIds(recipe.parameters)) return recipe.parameters;
  const mapping = recipe.binding && currentBinding ? rebindTextureIds(recipe.binding,currentBinding) : null;
  if (!mapping) throw new Error("Restore the matching track review before replaying this recipe.");
  const walk = (v: unknown, key = ""): unknown => {
    if (key === "track_id" || key === "from_track_id" || key === "to_track_id" || key === "reference_track_id") {
      if (typeof v !== "string") throw new Error("The saved track selection is invalid.");
      return mapping.track(v);
    }
    if (key === "track_ids" || key === "selected_track_ids") {
      if (!Array.isArray(v) || !v.every(x=>typeof x === "string")) throw new Error("The saved track selection is invalid.");
      return v.map(mapping.track);
    }
    if (key === "disk_centers_m" || key === "polarities") {
      if (!object(v)) throw new Error("The saved track geometry is invalid.");
      return Object.fromEntries(Object.entries(v).map(([id,item])=>[mapping.track(id),item]));
    }
    if (LOCAL_KEY.test(key)) throw new Error("Select the frame, event or mode again for this source.");
    if (Array.isArray(v)) return v.map(x=>walk(x));
    if (object(v)) return Object.fromEntries(Object.entries(v).map(([k,item])=>[k,walk(item,k)]));
    return v;
  };
  return walk(recipe.parameters) as Readonly<Record<string,unknown>>;
}
