import type { TextureEventWireV2, TextureResultManifestResourceV2, TextureTrackSampleWireV2 } from "@/kernel/api/apiTypes";
import { sha256HexSync } from "./magneticTexturesReportDownload";

export interface TextureSourceProof {
  readonly kind: "active_session" | "saved_study";
  readonly sha256: string;
  readonly scopeSha256: string;
  readonly discretization: "fdm" | "fem";
  readonly execution: string;
}

export function textureSourceProof(manifest: TextureResultManifestResourceV2): TextureSourceProof | null {
  const identity = manifest.sourceIdentity, provenance = manifest.provenance;
  if (!identity || (identity.kind !== "active_session" && identity.kind !== "saved_study") ||
      !identity.portableSha256 || !/^[a-f0-9]{64}$/.test(identity.portableSha256) ||
      (identity.kind === "saved_study" && (!identity.sourceId || !identity.stageId || !identity.datasetId)) ||
      (provenance.discretization !== "fdm" && provenance.discretization !== "fem") ||
      !identity.execution || identity.execution.length > 1024 ||
      !provenance.resolved_execution || provenance.resolved_execution === "unknown") return null;
  return {kind:identity.kind, sha256:identity.portableSha256, discretization:provenance.discretization,
    execution:hash(identity.execution),
    scopeSha256:hash({stage:identity.stageId,dataset:identity.datasetId,
      study:identity.kind === "saved_study" ? identity.sourceId : null})};
}

export function readTextureSourceProof(value: unknown): TextureSourceProof | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const p = value as Record<string,unknown>;
  if ((p.kind !== "active_session" && p.kind !== "saved_study") ||
      typeof p.sha256 !== "string" || !/^[a-f0-9]{64}$/.test(p.sha256) ||
      typeof p.scopeSha256 !== "string" || !/^[a-f0-9]{64}$/.test(p.scopeSha256) ||
      (p.discretization !== "fdm" && p.discretization !== "fem") ||
      typeof p.execution !== "string" || !/^[a-f0-9]{64}$/.test(p.execution)) return null;
  return {kind:p.kind,sha256:p.sha256,scopeSha256:p.scopeSha256,discretization:p.discretization,execution:p.execution};
}

export function sameTextureSourceProof(a: TextureSourceProof | null | undefined, b: TextureSourceProof | null | undefined): boolean {
  return Boolean(a && b && a.kind === b.kind && a.sha256 === b.sha256 && a.scopeSha256 === b.scopeSha256 &&
    a.discretization === b.discretization && a.execution === b.execution);
}

export interface TextureSceneBinding {
  readonly digest: string;
  readonly sourceProof: TextureSourceProof;
  readonly tracks: Readonly<Record<string, string>>;
  readonly events: Readonly<Record<string, string>>;
}

function canonical(value: unknown): string {
  const order = (v: unknown): unknown => Array.isArray(v) ? v.map(order)
    : v && typeof v === "object" ? Object.fromEntries(Object.entries(v)
      .sort(([a], [b]) => a.localeCompare(b)).map(([k, item]) => [k, order(item)])) : v;
  return JSON.stringify(order(value));
}

function hash(value: unknown): string {
  return sha256HexSync(new TextEncoder().encode(canonical(value)));
}

/** Session-local IDs are deliberately excluded. All measured sample and event
 * values, their order, and the spatial support remain part of the evidence. */
export function bindTextureScene(manifest: TextureResultManifestResourceV2,
  samples: readonly TextureTrackSampleWireV2[], events: readonly TextureEventWireV2[],
  parameters: Readonly<Record<string, unknown>>, phasor: string): TextureSceneBinding | null {
  const sourceProof = textureSourceProof(manifest);
  if (!sourceProof || !samples.length || manifest.provenance.field_revision == null ||
      (sourceProof.discretization === "fem" && manifest.provenance.mesh_revision == null)) return null;
  const grouped = new Map<string, {sequence:number; value:unknown}[]>();
  for (const sample of samples) {
    if (!sample.track_id || sample.sequence == null || !Number.isSafeInteger(sample.sequence) ||
        sample.sequence < 0 || !Number.isFinite(sample.time_s)) return null;
    const {analysis_id, track_id, segment_id, frame_id, detection_id, ...measurement} = sample;
    void analysis_id; void segment_id; void frame_id;
    const group = grouped.get(track_id) ?? [];
    group.push({sequence:sample.sequence, value:{...measurement, detected:detection_id != null}});
    grouped.set(track_id, group);
  }
  const tracks: Record<string, string> = Object.create(null) as Record<string, string>;
  const measurements: Record<string, unknown> = Object.create(null) as Record<string, unknown>;
  const anchors = new Set<string>();
  for (const [id, group] of grouped) {
    group.sort((a,b) => a.sequence - b.sequence);
    if (new Set(group.map(s => s.sequence)).size !== group.length) return null;
    const key = hash(group[0].value);
    if (anchors.has(key)) return null;
    anchors.add(key);
    tracks[id] = key;
    measurements[key] = group.map(s => s.value);
  }
  const eventKeys: Record<string, string> = Object.create(null) as Record<string, string>;
  const journal: unknown[] = [];
  const seenEvents = new Set<string>();
  for (const event of events) {
    const {event_id, before_ids, after_ids, ...measurement} = event;
    if (!event_id || [...before_ids, ...after_ids].some(id => !tracks[id])) return null;
    const value = {...measurement, before_ids:before_ids.map(id => tracks[id]), after_ids:after_ids.map(id => tracks[id])};
    const key = hash(value);
    if (seenEvents.has(key)) return null;
    seenEvents.add(key);
    eventKeys[event_id] = key;
    journal.push(value);
  }
  journal.sort((a,b) => canonical(a).localeCompare(canonical(b)));
  // A track ID in the tracking request is a session-local UI selection.
  const {track_id, overrides, ...settings} = parameters;
  void track_id; void overrides;
  return {sourceProof, digest:hash({sourceProof, support:manifest.support, execution:manifest.provenance.resolved_execution,
    discretization:manifest.provenance.discretization, settings, phasor, measurements, journal}),
    tracks, events:eventKeys};
}

export function readTextureSceneBinding(value: unknown): TextureSceneBinding | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const v = value as Record<string, unknown>;
  const validHash = (s: unknown): s is string => typeof s === "string" && /^[a-f0-9]{64}$/.test(s);
  const validMap = (m: unknown): m is Record<string,string> => Boolean(m && typeof m === "object" && !Array.isArray(m) &&
    Object.entries(m).every(([id,key]) => id.length > 0 && validHash(key)) &&
    new Set(Object.values(m)).size === Object.keys(m).length);
  const sourceProof = readTextureSourceProof(v.sourceProof);
  if (!sourceProof || !validHash(v.digest) || !validMap(v.tracks) || !validMap(v.events)) return undefined;
  return {sourceProof, digest:v.digest, tracks:v.tracks, events:v.events};
}

/** Persist only IDs actually needed by a review. The digest still covers all
 * measurements. Large scenes therefore do not copy all track/event metadata. */
export function compactTextureSceneBinding(binding: TextureSceneBinding | null, trackIds: readonly string[],
  eventIds: readonly string[]): TextureSceneBinding | undefined {
  if (!binding) return undefined;
  const tracks = [...new Set(trackIds)], events = [...new Set(eventIds)];
  const safeId = (id: string) => /^[A-Za-z0-9_.:-]{1,160}$/.test(id);
  if (tracks.length > 128 || events.length > 128 || tracks.some(id=>!safeId(id) || !binding.tracks[id]) ||
      events.some(id=>!safeId(id) || !binding.events[id])) return undefined;
  return {digest:binding.digest,sourceProof:binding.sourceProof,
    tracks:Object.fromEntries(tracks.map(id=>[id,binding.tracks[id]!])),
    events:Object.fromEntries(events.map(id=>[id,binding.events[id]!]))};
}

export function rebindTextureIds(old: TextureSceneBinding, current: TextureSceneBinding): {
  track: (id: string) => string; event: (id: string) => string;
} | null {
  if (old.digest !== current.digest) return null;
  const inverse = (map: Readonly<Record<string,string>>) => new Map(Object.entries(map).map(([id,key]) => [key,id]));
  const tracks = inverse(current.tracks), events = inverse(current.events);
  const resolve = (oldMap: Readonly<Record<string,string>>, next: Map<string,string>, id: string) => {
    const result = next.get(oldMap[id]);
    if (!result) throw new Error("The saved track review cannot be matched to this source.");
    return result;
  };
  return {track:id => resolve(old.tracks, tracks, id), event:id => resolve(old.events, events, id)};
}
