import {
  createAnalysisPersistenceAdapter,
  resolvePersistenceScopeForSource,
} from "@/kernel/analysis/analysisPersistenceAdapter";
import { extractActiveStudySourceIdentity, type AnalysisPersistenceAdapter, type AnalysisSource, type SavedAnalysisRecord } from "@/kernel/analysis";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { TextureJobSourceSpecV2, TextureResultManifestResourceV2, TextureTrackSampleWireV2, TextureEventWireV2 } from "@/kernel/api/apiTypes";
import { safeTextureRecipeParameters } from "./textureAnalysisHistory";
import { readTextureSceneBinding, type TextureSceneBinding } from "./textureSceneBinding";
import { sha256HexSync } from "./magneticTexturesReportDownload";

const MODULE_ID = "analysis.magnetic-textures";
const SCHEMA = "analysis.magnetic-textures.track-corrections.v1";

export interface TextureTrackCorrection {
  readonly from_track_id: string;
  readonly to_track_id: string;
  readonly from_sequence: number;
  readonly reason: string;
  readonly operator: string;
}

export interface TextureReviewHistoryEntry {
  readonly action: "apply" | "undo";
  readonly eventId: string;
  readonly correction: TextureTrackCorrection;
  readonly sourceId: string;
  readonly atIso: string;
}

export interface TextureReview {
  readonly baseRevision: string;
  readonly sceneBinding?: TextureSceneBinding;
  readonly history?: readonly TextureReviewHistoryEntry[];
  readonly liveSource?: { readonly sourceId: string; readonly fieldRevision: string; readonly meshRevision: string | null };
  readonly phasorConvention: "exp_plus_i_omega_t" | "exp_minus_i_omega_t";
  readonly baseParameters: Readonly<Record<string, unknown>>;
  readonly corrections: readonly TextureTrackCorrection[];
  readonly eventIds: readonly string[];
  readonly selectedTrackIds: readonly string[];
  readonly focusedTrackId: string | null;
  readonly frameIndex: number;
  readonly followMode: "follow_live" | "inspect_frame";
}

export function textureReviewOwnerId(sourceId: string): string {
  if (/^magnetic-textures-owner:[a-f0-9]{64}$/.test(sourceId)) return sourceId;
  return "magnetic-textures-owner:" + sha256HexSync(new TextEncoder().encode(sourceId));
}

function recordId(sourceId: string): string {
  let a = 2166136261;
  let b = 5381;
  for (let i = 0; i < sourceId.length; i++) {
    a = Math.imul(a ^ sourceId.charCodeAt(i), 16777619) >>> 0;
    b = (Math.imul(b, 33) ^ sourceId.charCodeAt(i)) >>> 0;
  }
  return "magnetic-textures-review-" + a.toString(16) + "-" + b.toString(16);
}

export async function resolveTextureReviewSource(api: ControlRoomApi, source: AnalysisSource): Promise<AnalysisSource | null> {
  if (source.kind === "saved-run" && source.apiBaseUrl &&
      source.apiBaseUrl.replace(/\/+$/, "") !== api.getBaseUrl().replace(/\/+$/, "")) return null;
  if (source.kind !== "saved-run" || source.folderPath) return source;
  if (!source.sessionId || !source.runId || source.runId === "current" || source.runId === "run:current") return null;
  try {
    const run = await api.simulation.run(source.runId);
    if (run.run_id !== source.runId || run.session_id !== source.sessionId) return null;
    if (source.projectId) {
      const owned = await api.persistence.projects.getRun(source.projectId, source.runId);
      if (owned.project_id !== source.projectId || owned.run_id !== source.runId) return null;
    }
    const path = run.artifact_dir?.trim();
    // Only the owning live run can authorize a sidecar directory.
    if (!path || !(/^(?:\/|[A-Za-z]:[\\/]|\\\\)/.test(path)) || path.split(/[\\/]/).includes("..")) return null;
    return {...source, folderPath:path};
  } catch {
    return null;
  }
}

export function createTextureReviewPersistence(api: ControlRoomApi, source: AnalysisSource): AnalysisPersistenceAdapter | null {
  const scope = resolvePersistenceScopeForSource(source, source.kind === "active-study");
  if (scope === "workspace-local") return null;
  const definitions = api.analysis.postprocessing.definitions;
  const sessionScopeKey = source.kind === "active-study" ? extractActiveStudySourceIdentity(source).sessionScopeKey : null;
  if (source.kind === "active-study" && !sessionScopeKey) return null;
  const pinnedDefinitions = sessionScopeKey ? {
    list: (options?: {signal?:AbortSignal}) => definitions.list({...options, sessionScopeKey}),
    create: (request: Parameters<typeof definitions.create>[0], options?: {signal?:AbortSignal}) =>
      definitions.create(request, {...options, sessionScopeKey}),
    patch: (id:string, request: Parameters<typeof definitions.patch>[1], options?: {signal?:AbortSignal}) =>
      definitions.patch(id, request, {...options, sessionScopeKey}),
    remove: (id:string, request: Parameters<typeof definitions.remove>[1], options?: {signal?:AbortSignal}) =>
      definitions.remove(id, request, {...options, sessionScopeKey}),
  } : definitions;
  return createAnalysisPersistenceAdapter(scope, {
    postprocessingDefinitions: pinnedDefinitions,
    clientOptions: { api, sessionless: true },
    allowWorkspaceLocalFallback: false,
    // Sidecar reads must not merge browser-local records into a project review.
    storage: { getItem: () => null, setItem: () => { throw new Error("Project persistence is unavailable."); },
      removeItem: () => undefined },
  });
}

function isObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function isStringList(value: unknown): value is string[] {
  return Array.isArray(value) && value.every(item => typeof item === "string" && item.length > 0);
}

export function readTextureReview(records: readonly SavedAnalysisRecord[], sourceId: string): TextureReview | null {
  const ownerId = textureReviewOwnerId(sourceId);
  const record = records.find(r => (r.sourceId === sourceId || r.sourceId === ownerId) &&
    r.recordId === recordId(r.sourceId) && r.moduleId === MODULE_ID &&
    r.kind === "postprocess-recipe" && r.schemaVersion === SCHEMA);
  if (!record) return null;
  const p = record.payload;
  if (typeof p.baseRevision !== "string" || !p.baseRevision ||
      !(p.phasorConvention === "exp_plus_i_omega_t" || p.phasorConvention === "exp_minus_i_omega_t") || !isObject(p.baseParameters) ||
      !Array.isArray(p.corrections) || !isStringList(p.eventIds) ||
      p.corrections.length !== p.eventIds.length || !isStringList(p.selectedTrackIds) ||
      !(p.focusedTrackId === null || typeof p.focusedTrackId === "string") ||
      typeof p.frameIndex !== "number" || !Number.isSafeInteger(p.frameIndex) || p.frameIndex < 0 ||
      !(p.followMode === "follow_live" || p.followMode === "inspect_frame")) return null;
  const corrections: TextureTrackCorrection[] = [];
  for (const c of p.corrections) {
    if (!isObject(c) || typeof c.from_track_id !== "string" || !c.from_track_id ||
        typeof c.to_track_id !== "string" || !c.to_track_id || typeof c.from_sequence !== "number" ||
        !Number.isSafeInteger(c.from_sequence) || c.from_sequence < 0 || typeof c.reason !== "string" ||
        !c.reason.trim() || typeof c.operator !== "string") return null;
    corrections.push({from_track_id:c.from_track_id, to_track_id:c.to_track_id,
      from_sequence:c.from_sequence, reason:c.reason, operator:c.operator});
  }
  if (p.liveSource != null && (!isObject(p.liveSource) || typeof p.liveSource.sourceId !== "string" ||
      !p.liveSource.sourceId || typeof p.liveSource.fieldRevision !== "string" || !p.liveSource.fieldRevision ||
      !(p.liveSource.meshRevision === null || (typeof p.liveSource.meshRevision === "string" && p.liveSource.meshRevision)))) return null;
  const liveSource = isObject(p.liveSource) ? {sourceId:String(p.liveSource.sourceId),
    fieldRevision:String(p.liveSource.fieldRevision), meshRevision:p.liveSource.meshRevision == null ? null : String(p.liveSource.meshRevision)} : undefined;
  const history: TextureReviewHistoryEntry[] = [];
  if (p.history != null) {
    if (!Array.isArray(p.history)) return null;
    for (const entry of p.history) {
      if (!isObject(entry) || (entry.action !== "apply" && entry.action !== "undo") ||
          typeof entry.eventId !== "string" || !entry.eventId || typeof entry.sourceId !== "string" ||
          !entry.sourceId || typeof entry.atIso !== "string" || !Number.isFinite(Date.parse(entry.atIso)) ||
          !isObject(entry.correction)) return null;
      const c = entry.correction;
      if (typeof c.from_track_id !== "string" || !c.from_track_id || typeof c.to_track_id !== "string" ||
          !c.to_track_id || typeof c.from_sequence !== "number" || !Number.isSafeInteger(c.from_sequence) ||
          c.from_sequence < 0 || typeof c.reason !== "string" || !c.reason.trim() || typeof c.operator !== "string") return null;
      history.push({action:entry.action, eventId:entry.eventId, sourceId:entry.sourceId, atIso:entry.atIso,
        correction:{from_track_id:c.from_track_id,to_track_id:c.to_track_id,from_sequence:c.from_sequence,
          reason:c.reason,operator:c.operator}});
    }
  }
  const sceneBinding = readTextureSceneBinding(p.sceneBinding);
  if (p.sceneBinding != null && !sceneBinding) return null;
  return {baseRevision:p.baseRevision, ...(p.history != null ? {history} : {}), ...(sceneBinding ? {sceneBinding} : {}), ...(liveSource ? {liveSource} : {}), phasorConvention:p.phasorConvention, baseParameters:p.baseParameters, corrections, eventIds:p.eventIds,
    selectedTrackIds:p.selectedTrackIds, focusedTrackId:p.focusedTrackId, frameIndex:p.frameIndex,
    followMode:p.followMode};
}

/** Find a review only within the current scene's definitions. Ambiguous
 * records cannot be rebound automatically. Older records remain source-bound. */
export function findSceneTextureReview(records: readonly SavedAnalysisRecord[], sourceId: string):
    {sourceId:string; review:TextureReview} | null {
  const exact = readTextureReview(records, sourceId);
  if (exact) return {sourceId, review:exact};
  const candidates = records.filter(r => r.moduleId === MODULE_ID && r.kind === "postprocess-recipe" &&
    r.schemaVersion === SCHEMA && textureReviewOwnerId(r.sourceId) !== textureReviewOwnerId(sourceId))
    .flatMap(r => {
      const review = readTextureReview([r], r.sourceId);
      return review?.sceneBinding ? [{sourceId:r.sourceId, review}] : [];
    });
  const owners = new Map<string, {sourceId:string;review:TextureReview}>();
  for (const candidate of candidates) {
    const key = textureReviewOwnerId(candidate.sourceId);
    if (!owners.has(key) || candidate.sourceId === key) owners.set(key, candidate);
  }
  return owners.size === 1 ? [...owners.values()][0]! : null;
}

/**
 * A live-scene definition write changes the scene revision and therefore the
 * server cache key. Bind the review to the measured field and track evidence
 * instead, while retaining the source and physical mesh identities.
 */
export function liveTextureReviewRevision(sourceId: string, manifest: TextureResultManifestResourceV2,
    samples: readonly TextureTrackSampleWireV2[], events: readonly TextureEventWireV2[],
    parameters: Readonly<Record<string, unknown>>, phasor: TextureReview["phasorConvention"]): string | null {
  const p = manifest.provenance;
  if (p.field_revision == null || (p.mesh_revision == null && p.discretization !== "fdm") || !manifest.source_id) return null;
  const ordered = (value: unknown): unknown => {
    if (Array.isArray(value)) return value.map(ordered);
    if (value && typeof value === "object") return Object.fromEntries(
      Object.entries(value).sort(([a], [b]) => a.localeCompare(b)).map(([key, item]) => [key, ordered(item)]));
    return value;
  };
  const tracks = samples.map(s => {
    // The analysis ID can depend on the cache key and is not field evidence.
    const {analysis_id: _analysisId, ...sample} = s;
    void _analysisId;
    return sample;
  }).sort((a, b) => a.track_id.localeCompare(b.track_id) ||
    (a.sequence ?? 0) - (b.sequence ?? 0) || a.frame_id.localeCompare(b.frame_id));
  const journal = [...events].sort((a, b) => a.event_id.localeCompare(b.event_id));
  const evidence = {sourceId, source:manifest.source_id, field:p.field_revision, mesh:p.mesh_revision,
    execution:p.resolved_execution, discretization:p.discretization, support:manifest.support,
    parameters, phasor, tracks, journal};
  return "live-track-v1:sha256:" + sha256HexSync(new TextEncoder().encode(JSON.stringify(ordered(evidence))));
}

export function textureReviewRecord(source: AnalysisSource, review: TextureReview): SavedAnalysisRecord {
  if (source.kind === "active-study") {
    if (!review.sceneBinding) throw new Error("The physical source or selected tracks cannot be verified for a saved review.");
    const safeText = (text: string) => text.length <= 512 && !/[\\/]/.test(text) &&
      !/(?:token|password|secret|credential)\s*[:=]/i.test(text);
    const safeId = (id: string) => /^[A-Za-z0-9_.:-]{1,160}$/.test(id);
    const corrections = [...review.corrections, ...(review.history ?? []).map(h=>h.correction)];
    const ids = [...review.selectedTrackIds, ...review.eventIds, ...(review.focusedTrackId ? [review.focusedTrackId] : []),
      ...corrections.flatMap(c=>[c.from_track_id,c.to_track_id]), ...(review.history ?? []).map(h=>h.eventId)];
    if (!safeTextureRecipeParameters(review.baseParameters) || !ids.every(safeId) ||
        (review.liveSource && !safeId(review.liveSource.sourceId)) ||
        corrections.some(c=>!safeText(c.reason) || !safeText(c.operator))) {
      throw new Error("The review contains paths, secrets or oversized inputs and cannot be saved in the study.");
    }
  }
  const sourceId = source.kind === "active-study" ? textureReviewOwnerId(source.id) : source.id;
  return {recordId:recordId(sourceId), kind:"postprocess-recipe", sourceId, moduleId:MODULE_ID,
    label:"Magnetic texture track corrections", schemaVersion:SCHEMA,
    payload:{...review}, updatedAtIso:new Date().toISOString()};
}

export function isMissingTextureReview(error: unknown): boolean {
  return isObject(error) && "status" in error && error.status === 404;
}

/** Replays the measured correction or its undo against the explicitly supplied original source. */
export function buildTextureReviewPythonScript(review: TextureReview, source: TextureJobSourceSpecV2): string {
  const path = source.kind === "artifact_path" ? source.path : null;
  const stageId = "stage_id" in source ? source.stage_id ?? null : null;
  const datasetId = "dataset_id" in source ? source.dataset_id ?? null : null;
  const literal = (value: unknown) => "json.loads(" + JSON.stringify(JSON.stringify(value)) + ")";
  const parameters = review.baseParameters;
  return [
    "# Reproduce the reviewed track assignment from the original source.",
    "import argparse",
    "import json",
    "from pathlib import Path",
    "from fullmag.analysis.textures.worker import execute_texture_analysis_job",
    "",
    "parser = argparse.ArgumentParser(description='Replay a magnetic texture track review')",
    "parser.add_argument('--source', " + (path ? "default=" + literal(path) : "required=True") + ")",
    "parser.add_argument('--undo', action='store_true', help='Recompute the original assignment without corrections')",
    "parser.add_argument('--output-json')",
    "args = parser.parse_args()",
    "review = " + literal(review),
    "parameters = " + literal(parameters),
    "if not args.undo:",
    "    parameters['overrides'] = review['corrections']",
    "request = {",
    "    'operation': 'track',",
    "    'phasor_convention': " + literal(review.phasorConvention) + ",",
    "    'stage_id': " + literal(stageId) + ", 'dataset_id': " + literal(datasetId) + ",",
    "    'object_id': parameters.get('object_id'), 'support': parameters.get('support'),",
    "    'parameters': parameters,",
    "}",
    ...(source.kind === "active_session" ? [
      "# Supply the original active-session snapshot JSON with mesh_revision provenance.",
      "snapshot = json.loads(Path(args.source).read_text(encoding='utf-8'))",
      "live = review.get('liveSource')",
      "if not live or snapshot.get('kind') not in ('active_session_snapshot', 'active_fem_snapshot'):",
      "    raise ValueError('A source-bound active-session snapshot is required')",
      "source_id = 'session:{}:e{}'.format(snapshot.get('session_id'), snapshot.get('session_epoch'))",
      "if source_id != live['sourceId'] or str(snapshot.get('field_revision')) != live['fieldRevision'] or (live['meshRevision'] is not None and str(snapshot.get('mesh_revision')) != live['meshRevision']):",
      "    raise ValueError('Active snapshot source, field or mesh revision differs from the review')",
      ...(source.stage_id ? ["if snapshot.get('stage_id') != " + literal(source.stage_id) + ":",
        "    raise ValueError('Active snapshot stage differs from the review')"] : []),
      ...(source.monitor_id ? ["if snapshot.get('monitor_id') != " + literal(source.monitor_id) + ":",
        "    raise ValueError('Active snapshot monitor differs from the review')"] : []),
      "request['inline_payload'] = snapshot",
    ] : source.kind === "study_result" ? [
      "snapshot = json.loads(Path(args.source).read_text(encoding='utf-8'))",
      "if snapshot.get('study_result_identity') != " + literal(source.identity) + ":",
      "    raise ValueError('Study result identity differs from the selected artifact')",
      "request['inline_payload'] = snapshot",
      "request['stage_id'] = snapshot['study_result_identity']['step_id']",
    ] : ["request['source_path'] = args.source"]),
    "result = execute_texture_analysis_job(request)",
    "if args.output_json:",
    "    with Path(args.output_json).open('x', encoding='utf-8') as output:",
    "        json.dump({'review': review, 'undo': args.undo, 'result': result}, output, allow_nan=False, indent=2)",
    "print(json.dumps({'analysis_id': result.get('analysis_id'), 'undo': args.undo,",
    "                  'original_revision': review['baseRevision']}, indent=2))",
    "",
  ].join("\n");
}
