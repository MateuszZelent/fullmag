import {
  createAnalysisPersistenceAdapter,
  resolvePersistenceScopeForSource,
} from "@/kernel/analysis/analysisPersistenceAdapter";
import type { AnalysisPersistenceAdapter, AnalysisSource, SavedAnalysisRecord } from "@/kernel/analysis";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { TextureJobSourceSpecV2 } from "@/kernel/api/apiTypes";

const MODULE_ID = "analysis.magnetic-textures";
const SCHEMA = "analysis.magnetic-textures.track-corrections.v1";

export interface TextureTrackCorrection {
  readonly from_track_id: string;
  readonly to_track_id: string;
  readonly from_sequence: number;
  readonly reason: string;
  readonly operator: string;
}

export interface TextureReview {
  readonly baseRevision: string;
  readonly phasorConvention: "exp_plus_i_omega_t" | "exp_minus_i_omega_t";
  readonly baseParameters: Readonly<Record<string, unknown>>;
  readonly corrections: readonly TextureTrackCorrection[];
  readonly eventIds: readonly string[];
  readonly selectedTrackIds: readonly string[];
  readonly focusedTrackId: string | null;
  readonly frameIndex: number;
  readonly followMode: "follow_live" | "inspect_frame";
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
  return createAnalysisPersistenceAdapter(scope, {
    postprocessingDefinitions: api.analysis.postprocessing.definitions,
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
  const record = records.find(r => r.recordId === recordId(sourceId) && r.sourceId === sourceId &&
    r.moduleId === MODULE_ID && r.kind === "postprocess-recipe" && r.schemaVersion === SCHEMA);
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
  return {baseRevision:p.baseRevision, phasorConvention:p.phasorConvention, baseParameters:p.baseParameters, corrections, eventIds:p.eventIds,
    selectedTrackIds:p.selectedTrackIds, focusedTrackId:p.focusedTrackId, frameIndex:p.frameIndex,
    followMode:p.followMode};
}

export function textureReviewRecord(source: AnalysisSource, review: TextureReview): SavedAnalysisRecord {
  return {recordId:recordId(source.id), kind:"postprocess-recipe", sourceId:source.id, moduleId:MODULE_ID,
    label:"Magnetic texture track corrections", schemaVersion:SCHEMA,
    payload:{...review}, updatedAtIso:new Date().toISOString()};
}

export function isMissingTextureReview(error: unknown): boolean {
  return isObject(error) && "status" in error && error.status === 404;
}

/** Replays the measured correction or its undo against the explicitly supplied original source. */
export function buildTextureReviewPythonScript(review: TextureReview, source: TextureJobSourceSpecV2): string {
  const path = source.kind === "artifact_path" ? source.path : null;
  const stageId = source.stage_id ?? null;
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
    "    'operation': 'track', 'source_path': args.source,",
    "    'phasor_convention': " + literal(review.phasorConvention) + ",",
    "    'stage_id': " + literal(stageId) + ", 'dataset_id': " + literal(datasetId) + ",",
    "    'object_id': parameters.get('object_id'), 'support': parameters.get('support'),",
    "    'parameters': parameters,",
    "}",
    "result = execute_texture_analysis_job(request)",
    "if args.output_json:",
    "    with Path(args.output_json).open('x', encoding='utf-8') as output:",
    "        json.dump({'review': review, 'undo': args.undo, 'result': result}, output, allow_nan=False, indent=2)",
    "print(json.dumps({'analysis_id': result.get('analysis_id'), 'undo': args.undo,",
    "                  'original_revision': review['baseRevision']}, indent=2))",
    "",
  ].join("\n");
}
