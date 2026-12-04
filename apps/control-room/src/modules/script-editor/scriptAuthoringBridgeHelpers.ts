"use client";

import type {
  DeleteImpactPreviewResource,
  DslSchemaResource,
  ProposedTargetPath,
  SceneResource,
} from "@/kernel/api/apiTypes";
import {
  MODEL_MATERIAL_PATH,
  MODEL_OBJECT_GEOMETRY_PATH,
  MODEL_OBJECT_INTERACTION_PATH,
  MODEL_OBJECT_PATH,
  MODEL_STUDY_PATH,
  MODEL_TRANSACTIONS_PATH,
  MODEL_UNIVERSE_PATH,
} from "@/kernel/api/apiPaths";
import type { BeforeModelMutationContext } from "@/kernel/api/ControlRoomApi";

import type { DeleteImpactPreview } from "./DeleteScriptImpactDialog";
import type { NoDivergenceFenceEditedLine } from "./NoDivergenceFenceDialog";
import {
  utf16OffsetToUtf8ByteOffset,
  type AttributeSpec,
  type ByteRange,
  type CommandSpec,
  type DiskWritePolicy,
  type DslSchema,
  type EnumSpec,
  type ParamGroupSpec,
  type ParamSpec,
  type ScriptEntityBinding,
  type ScriptOrigin,
} from "./scriptEditorStore";

// ============================================================================
// Pure UTF-8 SHA-256 (Web Crypto primary + FIPS-180-4 JS fallback for jsdom)
// ============================================================================

const SHA256_K = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1,
  0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
  0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
  0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
  0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
  0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
  0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
  0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
  0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]);

function sha256HexFallback(bytes: Uint8Array): string {
  const bitLenHi = Math.floor(bytes.length / 0x20000000);
  const bitLenLo = (bytes.length << 3) >>> 0;
  const paddedLen = (((bytes.length + 9 + 63) >> 6) << 6);
  const padded = new Uint8Array(paddedLen);
  padded.set(bytes);
  padded[bytes.length] = 0x80;
  const view = new DataView(padded.buffer);
  view.setUint32(paddedLen - 8, bitLenHi, false);
  view.setUint32(paddedLen - 4, bitLenLo, false);

  let h0 = 0x6a09e667;
  let h1 = 0xbb67ae85;
  let h2 = 0x3c6ef372;
  let h3 = 0xa54ff53a;
  let h4 = 0x510e527f;
  let h5 = 0x9b05688c;
  let h6 = 0x1f83d9ab;
  let h7 = 0x5be0cd19;

  const w = new Uint32Array(64);
  for (let offset = 0; offset < paddedLen; offset += 64) {
    for (let i = 0; i < 16; i += 1) {
      w[i] = view.getUint32(offset + i * 4, false);
    }
    for (let i = 16; i < 64; i += 1) {
      const w15 = w[i - 15]!;
      const s0 = ((w15 >>> 7) | (w15 << 25)) ^ ((w15 >>> 18) | (w15 << 14)) ^ (w15 >>> 3);
      const w2 = w[i - 2]!;
      const s1 = ((w2 >>> 17) | (w2 << 15)) ^ ((w2 >>> 19) | (w2 << 13)) ^ (w2 >>> 10);
      w[i] = (w[i - 16]! + s0 + w[i - 7]! + s1) >>> 0;
    }

    let a = h0;
    let b = h1;
    let c = h2;
    let d = h3;
    let e = h4;
    let f = h5;
    let g = h6;
    let h = h7;

    for (let i = 0; i < 64; i += 1) {
      const S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const ch = (e & f) ^ (~e & g);
      const temp1 = (h + S1 + ch + SHA256_K[i]! + w[i]!) >>> 0;
      const S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const temp2 = (S0 + maj) >>> 0;

      h = g;
      g = f;
      f = e;
      e = (d + temp1) >>> 0;
      d = c;
      c = b;
      b = a;
      a = (temp1 + temp2) >>> 0;
    }

    h0 = (h0 + a) >>> 0;
    h1 = (h1 + b) >>> 0;
    h2 = (h2 + c) >>> 0;
    h3 = (h3 + d) >>> 0;
    h4 = (h4 + e) >>> 0;
    h5 = (h5 + f) >>> 0;
    h6 = (h6 + g) >>> 0;
    h7 = (h7 + h) >>> 0;
  }

  return [h0, h1, h2, h3, h4, h5, h6, h7]
    .map((word) => word.toString(16).padStart(8, "0"))
    .join("");
}

export async function computeUtf8Sha256Hex(source: string): Promise<string> {
  const bytes = new TextEncoder().encode(source);
  const subtle = globalThis.crypto?.subtle;
  if (subtle && typeof subtle.digest === "function") {
    try {
      const digest = await subtle.digest("SHA-256", bytes);
      return Array.from(new Uint8Array(digest), (byte) =>
        byte.toString(16).padStart(2, "0"),
      ).join("");
    } catch {
      // Fall through to pure-JS implementation when SubtleCrypto rejects in non-secure test contexts.
    }
  }
  return sha256HexFallback(bytes);
}

// ============================================================================
// Resource & Policy Normalization
// ============================================================================

export function resolveScriptOrigin(raw: string | null | undefined): ScriptOrigin {
  switch (raw) {
    case "user_file":
    case "generated":
    case "project":
    case "none":
      return raw;
    default:
      return "none";
  }
}

export function resolveDiskWritePolicy(
  raw: string | null | undefined,
): DiskWritePolicy {
  switch (raw) {
    case "direct":
    case "explicit_save_only":
    case "export_copy_only":
    case "host_dialog_required":
      return raw;
    default:
      return "explicit_save_only";
  }
}

export function normalizeDslSchemaResource(raw: DslSchemaResource): DslSchema {
  const commands: Record<string, CommandSpec> = {};
  for (const [key, entry] of Object.entries(raw.commands ?? {})) {
    const params: ParamSpec[] = (entry.params ?? []).map((param) => ({
      ...param,
      name: param.name ?? "",
    }));
    commands[key] = {
      id: entry.id ?? key,
      name: entry.name ?? key,
      owner: entry.owner ?? null,
      domain: entry.domain ?? "general",
      surface: entry.surface,
      summary: entry.summary ?? "",
      aliases: entry.aliases,
      params,
      param_groups: entry.param_groups,
      doc_path: entry.doc_path ?? null,
    };
  }

  const attributes: Record<string, AttributeSpec> = {};
  for (const [key, entry] of Object.entries(raw.attributes ?? {})) {
    attributes[key] = {
      id: entry.id ?? key,
      name: entry.name ?? key,
      owner: entry.owner ?? "",
      domain: entry.domain ?? "general",
      annotation: entry.annotation ?? null,
      unit: entry.unit ?? null,
      quantity_id: entry.quantity_id ?? null,
      min: entry.min ?? null,
      max: entry.max ?? null,
      exclusive_min: entry.exclusive_min,
      control: entry.control ?? null,
      scene_field: entry.scene_field ?? null,
      summary: entry.summary ?? "",
    };
  }

  const enums: Record<string, EnumSpec> = {};
  for (const [key, entry] of Object.entries(raw.enums ?? {})) {
    enums[key] = {
      id: entry.id ?? key,
      values: entry.values ?? [],
      labels: entry.labels,
      description: entry.description ?? null,
    };
  }

  const paramGroups: Record<string, readonly ParamGroupSpec[]> = {};
  for (const [key, groups] of Object.entries(raw.param_groups ?? {})) {
    paramGroups[key] = (groups ?? []).map((group, idx) => ({
      id: group.id ?? `${key}-${idx}`,
      command: group.command ?? null,
      label: group.label ?? group.id ?? key,
      mode: group.mode,
      params: group.params ?? [],
      description: group.description ?? null,
    }));
  }

  return {
    schema_version: raw.schema_version ?? "dsl_schema.v1",
    schema_sha256: raw.schema_sha256 ?? "",
    commands,
    attributes,
    enums,
    param_groups: paramGroups,
    quantities: raw.quantities ?? [],
  };
}

const ACTIVE_RUN_LOCK_STATES = new Set([
  "running",
  "paused",
  "starting",
  "pausing",
  "stopping",
  "queued",
  "pending",
  "active",
]);

export function resolveRunLockStatus(
  solverState: string | null | undefined,
  lifecycleSolverState: string | null | undefined,
): { readonly locked: boolean; readonly reason: string | null } {
  const normalizedSolver = solverState?.trim().toLowerCase() ?? "";
  const normalizedLifecycle = lifecycleSolverState?.trim().toLowerCase() ?? "";
  const activeLabel = ACTIVE_RUN_LOCK_STATES.has(normalizedSolver)
    ? normalizedSolver
    : ACTIVE_RUN_LOCK_STATES.has(normalizedLifecycle)
      ? normalizedLifecycle
      : null;
  if (activeLabel) {
    return {
      locked: true,
      reason: `Simulation run is currently ${activeLabel}. Buffer editing, live CST analysis, and disk save remain available.`,
    };
  }
  return { locked: false, reason: null };
}

// ============================================================================
// Buffer Diff Summary & Rebase-Check Derivation
// ============================================================================

interface RawLineSpan {
  readonly line: number;
  readonly text: string;
  readonly utf16Start: number;
  readonly utf16End: number;
}

function splitRawLinesWithOffsets(source: string): RawLineSpan[] {
  const lines: RawLineSpan[] = [];
  let lineNum = 1;
  let start = 0;
  for (let i = 0; i < source.length; i += 1) {
    if (source.charCodeAt(i) === 10) {
      const end = i + 1;
      const rawLine = source.slice(start, i).replace(/\r$/, "");
      lines.push({ line: lineNum, text: rawLine, utf16Start: start, utf16End: end });
      lineNum += 1;
      start = end;
    }
  }
  if (start < source.length || lines.length === 0) {
    lines.push({
      line: lineNum,
      text: source.slice(start).replace(/\r$/, ""),
      utf16Start: start,
      utf16End: source.length,
    });
  }
  return lines;
}

/**
 * Computes UTF-8 byte ranges in `editedText` that differ from `baseText` plus
 * concise line summaries for `<NoDivergenceFenceDialog>`.
 */
export function computeBufferEditedRanges(
  baseText: string,
  editedText: string,
): {
  readonly editedRanges: readonly ByteRange[];
  readonly editedLines: readonly NoDivergenceFenceEditedLine[];
} {
  if (baseText === editedText) {
    return { editedRanges: [], editedLines: [] };
  }

  const baseLines = splitRawLinesWithOffsets(baseText);
  const editedLinesAll = splitRawLinesWithOffsets(editedText);
  const ranges: ByteRange[] = [];
  const changedSummaries: NoDivergenceFenceEditedLine[] = [];

  let prefix = 0;
  while (
    prefix < baseLines.length &&
    prefix < editedLinesAll.length &&
    baseLines[prefix]!.text === editedLinesAll[prefix]!.text
  ) {
    prefix += 1;
  }

  let baseEnd = baseLines.length - 1;
  let editedEnd = editedLinesAll.length - 1;
  while (
    baseEnd >= prefix &&
    editedEnd >= prefix &&
    baseLines[baseEnd]!.text === editedLinesAll[editedEnd]!.text
  ) {
    baseEnd -= 1;
    editedEnd -= 1;
  }

  for (let idx = prefix; idx <= editedEnd; idx += 1) {
    const entry = editedLinesAll[idx];
    if (!entry) continue;
    const startByte = utf16OffsetToUtf8ByteOffset(editedText, entry.utf16Start);
    const endByte = utf16OffsetToUtf8ByteOffset(editedText, entry.utf16End);
    ranges.push({ start: startByte, end: Math.max(startByte, endByte) });
    if (changedSummaries.length < 8) {
      const trimmed = entry.text.trim();
      changedSummaries.push({
        line: entry.line,
        summary: trimmed.length > 64 ? `${trimmed.slice(0, 61)}...` : trimmed || "(blank line)",
      });
    }
  }

  // Handle pure line deletion (no edited lines between prefix and editedEnd).
  if (ranges.length === 0) {
    const anchorLine = editedLinesAll[Math.min(prefix, editedLinesAll.length - 1)];
    const anchorByte = anchorLine
      ? utf16OffsetToUtf8ByteOffset(editedText, anchorLine.utf16Start)
      : 0;
    ranges.push({ start: anchorByte, end: anchorByte });
    changedSummaries.push({
      line: anchorLine?.line ?? 1,
      summary: "(removed line)",
    });
  }

  return { editedRanges: ranges, editedLines: changedSummaries };
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

export function describeGuardedMutationAction(
  context: BeforeModelMutationContext,
): string {
  const body = asRecord(context.body);
  const kind = typeof body?.kind === "string" ? body.kind : null;
  if (context.path === MODEL_TRANSACTIONS_PATH && kind) {
    return kind.replace(/_/g, " ");
  }
  if (context.path.includes("/meshing/")) {
    return "Mesh configuration update";
  }
  const leaf = context.path.split("/").filter(Boolean).pop() ?? "model update";
  return `${context.method} ${leaf.replace(/-/g, " ")}`;
}

const CANONICAL_DSL_MATERIAL_ATTR: Readonly<Record<string, string>> = {
  ms: "Ms",
  Ms: "Ms",
  aex: "Aex",
  Aex: "Aex",
  alpha: "alpha",
  ku: "Ku",
  Ku: "Ku",
  ku1: "Ku",
  ku_axis: "Ku_axis",
  Ku_axis: "Ku_axis",
  dind: "Dind",
  Dind: "Dind",
  dbulk: "Dbulk",
  Dbulk: "Dbulk",
  gamma: "gamma",
  temp: "Temp",
  temperature: "Temp",
};

const METADATA_BODY_KEYS = new Set([
  "base_revision",
  "expected_revision",
  "kind",
  "operation_id",
  "object_id",
  "material_id",
  "region_id",
]);

function canonicalDslMaterialAttr(rawKey: string): string {
  return CANONICAL_DSL_MATERIAL_ATTR[rawKey] ?? rawKey;
}

function resolveBoundEntityId(
  rawObjectId: string | null,
  liveScene: SceneResource | null | undefined,
  bindings: readonly ScriptEntityBinding[],
): string | null {
  if (!rawObjectId) return null;
  if (bindings.some((b) => b.entity_id === rawObjectId)) {
    return rawObjectId;
  }
  const obj = liveScene?.objects?.find((entry) => entry.id === rawObjectId);
  const name = typeof obj?.name === "string" ? obj.name.trim() : "";
  if (name && bindings.some((b) => b.entity_id === name)) {
    return name;
  }
  return rawObjectId;
}

function resolveBoundFieldPath(
  bindings: readonly ScriptEntityBinding[],
  entityId: string | null,
  requested: string,
): string {
  const matches = (candidate: string) =>
    bindings.some(
      (b) =>
        b.scope === "base" &&
        (b.entity_id ?? null) === entityId &&
        b.field_path === candidate,
    );
  if (matches(requested)) return requested;
  if (requested.startsWith("material.")) {
    const bare = requested.slice("material.".length);
    if (matches(bare)) return bare;
  } else {
    const qualified = `material.${requested}`;
    if (matches(qualified)) return qualified;
  }
  return requested;
}

function resolveMaterialOwnerEntityIds(
  materialId: string | null,
  liveScene: SceneResource | null | undefined,
  bindings: readonly ScriptEntityBinding[],
): readonly (string | null)[] {
  if (!materialId || !liveScene?.objects?.length) {
    return [null];
  }
  const owners: string[] = [];
  for (const obj of liveScene.objects) {
    const record = asRecord(obj);
    if (record?.material_ref === materialId && typeof obj.id === "string") {
      owners.push(resolveBoundEntityId(obj.id, liveScene, bindings) ?? obj.id);
    }
  }
  return owners.length > 0 ? owners : [null];
}

function pushMaterialPatchPaths(
  out: ProposedTargetPath[],
  entityIds: readonly (string | null)[],
  rawProps: Record<string, unknown>,
  bindings: readonly ScriptEntityBinding[],
): void {
  const propMap = asRecord(rawProps.properties) ?? rawProps;
  for (const [rawKey, value] of Object.entries(propMap)) {
    if (
      value === undefined ||
      METADATA_BODY_KEYS.has(rawKey) ||
      rawKey === "name" ||
      rawKey === "references" ||
      rawKey === "source" ||
      rawKey === "id"
    ) {
      continue;
    }
    const attr = canonicalDslMaterialAttr(rawKey);
    for (const entityId of entityIds) {
      out.push({
        scope: "base",
        entity_id: entityId,
        field_path: resolveBoundFieldPath(bindings, entityId, `material.${attr}`),
        value,
      });
    }
  }
}

function pushGeometryPatchPaths(
  out: ProposedTargetPath[],
  entityId: string | null,
  rawGeom: Record<string, unknown>,
  bindings: readonly ScriptEntityBinding[],
): void {
  const paramsObj = asRecord(rawGeom.geometry_params);
  if (paramsObj) {
    for (const [key, value] of Object.entries(paramsObj)) {
      if (value === undefined) continue;
      out.push({
        scope: "base",
        entity_id: entityId,
        field_path: resolveBoundFieldPath(bindings, entityId, `geometry.${key}`),
        value,
      });
    }
  }
  const transformObj = asRecord(rawGeom.transform);
  if (transformObj) {
    for (const [key, value] of Object.entries(transformObj)) {
      if (value === undefined) continue;
      const requested = key === "translation" ? "geometry" : `transform.${key}`;
      out.push({
        scope: "base",
        entity_id: entityId,
        field_path: resolveBoundFieldPath(bindings, entityId, requested),
        value,
      });
    }
  }
  for (const [key, value] of Object.entries(rawGeom)) {
    if (
      value === undefined ||
      METADATA_BODY_KEYS.has(key) ||
      key === "geometry_params" ||
      key === "transform"
    ) {
      continue;
    }
    const requested = key === "translation" ? "geometry" : `geometry.${key}`;
    out.push({
      scope: "base",
      entity_id: entityId,
      field_path: resolveBoundFieldPath(bindings, entityId, requested),
      value,
    });
  }
}

function pushStudyPatchPaths(
  out: ProposedTargetPath[],
  rawStudy: Record<string, unknown>,
  bindings: readonly ScriptEntityBinding[],
): void {
  for (const [key, value] of Object.entries(rawStudy)) {
    if (value === undefined || METADATA_BODY_KEYS.has(key)) continue;
    let fieldPath: string;
    if (key === "requested_backend" || key === "backend") {
      fieldPath = "study.backend";
    } else if (
      key === "requested_device" ||
      key === "device" ||
      key === "requested_precision" ||
      key === "precision"
    ) {
      fieldPath = "study.device";
    } else {
      fieldPath = `study.${key}`;
    }
    out.push({
      scope: "base",
      entity_id: null,
      field_path: resolveBoundFieldPath(bindings, null, fieldPath),
      value,
    });
  }
}

function pushObjectPatchPaths(
  out: ProposedTargetPath[],
  entityId: string | null,
  rawPatch: Record<string, unknown>,
  bindings: readonly ScriptEntityBinding[],
): void {
  for (const [key, value] of Object.entries(rawPatch)) {
    if (value === undefined || METADATA_BODY_KEYS.has(key)) continue;
    if (key === "material_properties" || key === "material") {
      const matObj = asRecord(value);
      if (matObj) {
        pushMaterialPatchPaths(out, [entityId], matObj, bindings);
        continue;
      }
    }
    if (key === "geometry") {
      const geomObj = asRecord(value);
      if (geomObj) {
        pushGeometryPatchPaths(out, entityId, geomObj, bindings);
        continue;
      }
    }
    if (key === "transform") {
      const transformObj = asRecord(value);
      if (transformObj) {
        for (const [subKey, subVal] of Object.entries(transformObj)) {
          if (subVal === undefined) continue;
          const requested =
            subKey === "translation" ? "geometry" : `transform.${subKey}`;
          out.push({
            scope: "base",
            entity_id: entityId,
            field_path: resolveBoundFieldPath(bindings, entityId, requested),
            value: subVal,
          });
        }
        continue;
      }
    }
    out.push({
      scope: "base",
      entity_id: entityId,
      field_path: resolveBoundFieldPath(bindings, entityId, key),
      value,
    });
  }
}

export interface DeriveProposedTargetPathsOptions {
  readonly liveScene?: SceneResource | null;
  readonly bindings?: readonly ScriptEntityBinding[];
}

/**
 * Derives backend `diff.rs`-compatible `ProposedTargetPath` entries from a
 * guarded REST mutation so `POST /v2/sessions/current/model/script/patch`
 * (`mode: "rebase_check"`) matches `ScriptEntityBinding.field_path` entries
 * (e.g. `material.Ms` / `Ms`, `geometry.<param>`, `study.backend`) while
 * letting structural mutations fail closed.
 */
export function deriveProposedTargetPaths(
  context: BeforeModelMutationContext,
  options?: DeriveProposedTargetPathsOptions,
): ProposedTargetPath[] {
  const body = asRecord(context.body);
  const params = asRecord(context.params);
  const pathParams = asRecord(params?.path);
  const bindings = options?.bindings ?? [];
  const liveScene = options?.liveScene ?? null;
  const results: ProposedTargetPath[] = [];

  if (!body) return results;

  const rawObjectId =
    (typeof body.object_id === "string" ? body.object_id : null) ??
    (typeof pathParams?.object_id === "string" ? pathParams.object_id : null);
  const entityId = resolveBoundEntityId(rawObjectId, liveScene, bindings);
  const rawMaterialId =
    (typeof body.material_id === "string" ? body.material_id : null) ??
    (typeof pathParams?.material_id === "string" ? pathParams.material_id : null);
  const patchObj = asRecord(body.patch);

  // 1. Direct material PATCH (`PATCH /model/materials/{material_id}`).
  if (context.path === MODEL_MATERIAL_PATH) {
    const owners = resolveMaterialOwnerEntityIds(rawMaterialId, liveScene, bindings);
    pushMaterialPatchPaths(results, owners, patchObj ?? body, bindings);
    return results;
  }

  // 2. Direct object geometry PATCH (`PATCH /model/objects/{object_id}/geometry`).
  if (context.path === MODEL_OBJECT_GEOMETRY_PATH) {
    pushGeometryPatchPaths(results, entityId, patchObj ?? body, bindings);
    return results;
  }

  // 3. Direct object interaction PATCH (`PATCH /model/objects/{object_id}/interactions/{kind}`).
  if (context.path === MODEL_OBJECT_INTERACTION_PATH) {
    const interactionKind =
      typeof pathParams?.interaction_kind === "string"
        ? pathParams.interaction_kind
        : "interaction";
    const sourceMap = patchObj ?? body;
    for (const [key, value] of Object.entries(sourceMap)) {
      if (value === undefined || METADATA_BODY_KEYS.has(key)) continue;
      results.push({
        scope: "base",
        entity_id: entityId,
        field_path: resolveBoundFieldPath(
          bindings,
          entityId,
          `interactions.${interactionKind}.${key}`,
        ),
        value,
      });
    }
    if (results.length === 0) {
      results.push({
        scope: "base",
        entity_id: entityId,
        field_path: `interactions.${interactionKind}`,
        value: body,
      });
    }
    return results;
  }

  // 4. Direct study PATCH (`PATCH /model/study`).
  if (context.path === MODEL_STUDY_PATH) {
    pushStudyPatchPaths(results, patchObj ?? body, bindings);
    return results;
  }

  // 5. Direct object PATCH (`PATCH /model/objects/{object_id}`).
  if (context.path === MODEL_OBJECT_PATH && context.method === "PATCH") {
    pushObjectPatchPaths(results, entityId, patchObj ?? body, bindings);
    return results;
  }

  // 6. Direct universe PATCH (`PATCH /model/universe`).
  if (context.path === MODEL_UNIVERSE_PATH) {
    for (const [key, value] of Object.entries(patchObj ?? body)) {
      if (value === undefined || METADATA_BODY_KEYS.has(key)) continue;
      results.push({
        scope: "base",
        entity_id: null,
        field_path: `universe.${key}`,
        value,
      });
    }
    return results;
  }

  // 7. Meshing configuration PUTs (`/meshing/*`).
  if (context.path.includes("/meshing/")) {
    for (const [key, value] of Object.entries(patchObj ?? body)) {
      if (value === undefined || METADATA_BODY_KEYS.has(key)) continue;
      results.push({
        scope: "base",
        entity_id: entityId,
        field_path: `mesh.${key}`,
        value,
      });
    }
    if (results.length === 0) {
      results.push({
        scope: "base",
        entity_id: entityId,
        field_path: "mesh",
        value: body,
      });
    }
    return results;
  }

  // 8. Canonical authoring transactions (`POST /model/transactions`).
  if (context.path === MODEL_TRANSACTIONS_PATH && typeof body.kind === "string") {
    switch (body.kind) {
      case "patch_material": {
        const owners = resolveMaterialOwnerEntityIds(rawMaterialId, liveScene, bindings);
        pushMaterialPatchPaths(results, owners, patchObj ?? body, bindings);
        return results;
      }
      case "patch_object_geometry": {
        const geomPayload = asRecord(body.geometry);
        if (geomPayload) {
          pushGeometryPatchPaths(results, entityId, geomPayload, bindings);
        }
        const transformPayload = asRecord(body.transform);
        if (transformPayload) {
          pushGeometryPatchPaths(
            results,
            entityId,
            { transform: transformPayload },
            bindings,
          );
        }
        if (!geomPayload && !transformPayload) {
          pushGeometryPatchPaths(results, entityId, patchObj ?? body, bindings);
        }
        return results;
      }
      case "commit_object_transform": {
        const transformPayload = asRecord(body.transform);
        if (transformPayload) {
          pushGeometryPatchPaths(
            results,
            entityId,
            { transform: transformPayload },
            bindings,
          );
        } else {
          results.push({
            scope: "base",
            entity_id: entityId,
            field_path: resolveBoundFieldPath(bindings, entityId, "geometry"),
            value: body.transform ?? body,
          });
        }
        return results;
      }
      case "patch_object": {
        pushObjectPatchPaths(results, entityId, patchObj ?? body, bindings);
        return results;
      }
      case "patch_study": {
        pushStudyPatchPaths(results, patchObj ?? body, bindings);
        return results;
      }
      case "patch_magnetization":
      case "apply_magnetization": {
        const targetRec = asRecord(body.target);
        const magObjectId =
          entityId ??
          resolveBoundEntityId(
            typeof targetRec?.object_id === "string" ? targetRec.object_id : null,
            liveScene,
            bindings,
          );
        results.push({
          scope: "base",
          entity_id: magObjectId,
          field_path: resolveBoundFieldPath(bindings, magObjectId, "magnetization"),
          value: body.asset ?? body.magnetization_ref ?? body.target ?? body,
        });
        return results;
      }
      case "patch_object_material_fields": {
        const fields = Array.isArray(body.fields) ? body.fields : [];
        for (const entry of fields) {
          const rec = asRecord(entry);
          const param =
            typeof rec?.parameter === "string"
              ? canonicalDslMaterialAttr(rec.parameter)
              : null;
          results.push({
            scope: "base",
            entity_id: entityId,
            field_path: param
              ? resolveBoundFieldPath(bindings, entityId, `material.${param}`)
              : "material_fields",
            value: entry,
          });
        }
        if (results.length === 0) {
          results.push({
            scope: "base",
            entity_id: entityId,
            field_path: "material_fields",
            value: body,
          });
        }
        return results;
      }
      default: {
        // Structural transactions (delete_object, create_object, replace_scene, etc.)
        // emit their kind so backend `rebase_check` fails closed conservatively.
        results.push({
          scope: "base",
          entity_id: entityId,
          field_path: body.kind,
          value: body,
        });
        return results;
      }
    }
  }

  if (patchObj) {
    pushObjectPatchPaths(results, entityId, patchObj, bindings);
    return results;
  }

  for (const [key, value] of Object.entries(body)) {
    if (METADATA_BODY_KEYS.has(key) || value === undefined) continue;
    results.push({
      scope: "base",
      entity_id: entityId,
      field_path: resolveBoundFieldPath(bindings, entityId, key),
      value,
    });
  }
  return results;
}

export function extractDeleteObjectFromMutation(
  context: BeforeModelMutationContext,
): string | null {
  const body = asRecord(context.body);
  if (
    context.path === MODEL_TRANSACTIONS_PATH &&
    body?.kind === "delete_object" &&
    typeof body.object_id === "string" &&
    body.object_id.trim().length > 0
  ) {
    return body.object_id;
  }
  const params = asRecord(context.params);
  const pathParams = asRecord(params?.path);
  if (
    context.method === "DELETE" &&
    context.path === MODEL_OBJECT_PATH &&
    typeof pathParams?.object_id === "string" &&
    pathParams.object_id.trim().length > 0
  ) {
    return pathParams.object_id;
  }
  return null;
}

export function mapDeleteImpactPreviewResource(
  raw: DeleteImpactPreviewResource,
  entityLabel: string,
): DeleteImpactPreview {
  const references = raw.references.map((hit) => ({
    line: hit.start.line,
    category: hit.surface,
    snippet: hit.snippet,
    removable: Boolean(hit.auto_removable && !hit.blocks_auto_delete),
    blockingReason: hit.blocks_auto_delete
      ? `${hit.callee_or_context}: blocking reference (${hit.matched_token})`
      : null,
  }));
  const hasBlockingReferences =
    raw.references.some((hit) => hit.blocks_auto_delete) ||
    (raw.can_cascade_delete_cleanly === false && references.length > 0);
  const primaryLine =
    raw.references.length > 0 ? raw.references[0]!.start.line : null;

  return {
    entityId: raw.entity_id,
    entityLabel,
    handleVar: raw.handle_var ?? null,
    primaryLine,
    references,
    hasBlockingReferences,
  };
}
