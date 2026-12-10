/**
 * Shared pure parser and canonical API loader for multi-`k` Bloch/Floquet eigenmode
 * dispersion (`KPath` / multi-sample `eigen_spectrum`).
 *
 * Lives in `shared/domain/analysis` so `analysis-dispersion` can load real simulated
 * Bloch `f(k)` bands and jump to exact `(sampleIndex, modeIndex, kVectorRadPerM)`
 * 2D/3D spatial mode visualizations without importing from `analysis-eigensolve`.
 */

import {
  mapProductKindToDatasetKind,
  type AnalysisSource,
} from "@/kernel/analysis";
import type {
  AnalysisResultDatasetCatalogResource,
  AnalysisResultDatasetManifestResource,
  AnalysisResultItemPageResource,
  FrequencyDomainJsonArtifactResource,
} from "@/kernel/api/apiTypes";
import { parseCanonicalFieldVectorResourceKey } from "@/kernel/api/fieldQueryIdentity";
import {
  computeBlochPathCoordinatesRadPerUm,
  formatBlochWavevector,
  isZeroWavevector,
} from "./eigenWavevector";
import {
  fetchRunScopedDatasetItems,
  fetchRunScopedDatasetManifest,
  fetchRunScopedDatasets,
  type RunScopedDatasetsQuery,
  type TrajectoryPostprocessingClient,
  type TrajectoryPostprocessingClientOptions,
} from "./trajectoryPostprocessingApi";

export interface BlochDispersionSample {
  readonly sampleIndex: number;
  readonly sampleId: string;
  readonly label: string;
  readonly kVectorRadPerM: readonly [number, number, number];
  readonly kCoordRadPerUm: number;
}

export interface BlochDispersionModePoint {
  readonly id: string;
  readonly sampleIndex: number;
  readonly sampleId: string;
  readonly sampleLabel: string;
  readonly modeIndex: number;
  readonly branchId?: string;
  readonly label: string;
  readonly frequencyGHz: number;
  readonly kVectorRadPerM: readonly [number, number, number];
  readonly kCoordRadPerUm: number;
  readonly quantityId?: string;
  readonly snapshotId?: string;
  readonly fieldResourceKey?: string;
  readonly fieldRevision?: string;
  readonly datasetId?: string;
  readonly datasetRevision?: string;
  readonly hasSpatialVector: boolean;
  readonly runId?: string;
  readonly folderPath?: string;
  readonly projectId?: string;
  readonly stageId?: string;
  readonly discretization: "fdm" | "fem";
}

export interface NativeBlochDispersionPayload {
  readonly samples: readonly BlochDispersionSample[];
  readonly modes: readonly BlochDispersionModePoint[];
  readonly axisLabel: string;
  readonly isCollinear: boolean;
  readonly kMinRadPerUm: number;
  readonly kMaxRadPerUm: number;
  readonly fMinGHz: number;
  readonly fMaxGHz: number;
  readonly branchCount: number;
  /** Whether producer branch IDs are present for all, some, or none of the mode points. */
  readonly branchTracking?: "tracked" | "partial" | "untracked";
  readonly datasetId?: string;
  readonly stageId?: string;
}

export interface BlochDispersionBand {
  readonly id: string;
  readonly label: string;
  readonly tracked: boolean;
  readonly modes: readonly BlochDispersionModePoint[];
}

export function groupBlochDispersionBands(modes: readonly BlochDispersionModePoint[]): BlochDispersionBand[] {
  const byBranch = new Map<string, BlochDispersionModePoint[]>();
  const untrackedModes: BlochDispersionModePoint[] = [];
  for (const mode of modes) {
    // Raw mode index is local to one k sample; without a producer-tracked branch ID,
    // connecting equal indices across k can fabricate a physical branch at crossings.
    if (!mode.branchId) {
      untrackedModes.push(mode);
      continue;
    }
    const id = `branch:${mode.branchId}`;
    const list = byBranch.get(id) ?? [];
    list.push(mode);
    byBranch.set(id, list);
  }
  const bands = Array.from(byBranch.entries())
    .sort(([a], [b]) => a.localeCompare(b, "en", { numeric: true }))
    .map(([id, list]) => {
      const rawBranchId = id.slice("branch:".length);
      return {
        id,
        tracked: true,
        label: /^\d+$/.test(rawBranchId) ? `Branch ${Number(rawBranchId) + 1}` : rawBranchId,
        modes: list.sort((a, b) => a.sampleIndex - b.sampleIndex),
      };
    });
  if (untrackedModes.length > 0) {
    bands.push({
      id: "untracked:points",
      tracked: false,
      label: `Untracked points (${untrackedModes.length})`,
      modes: untrackedModes,
    });
  }
  return bands;
}

function parseKVector3(raw: unknown): readonly [number, number, number] | null {
  if (!Array.isArray(raw) || raw.length !== 3) return null;
  const kx = Number(raw[0]);
  const ky = Number(raw[1]);
  const kz = Number(raw[2]);
  if (!Number.isFinite(kx) || !Number.isFinite(ky) || !Number.isFinite(kz)) return null;
  return [kx, ky, kz];
}

function sameKVector(
  a: readonly [number, number, number],
  b: readonly [number, number, number],
): boolean {
  const scale = Math.max(1, Math.hypot(...a), Math.hypot(...b));
  return Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]) <= Math.max(1e-6, scale * 1e-12);
}

function vectorKey(k: readonly [number, number, number]): string {
  return `${k[0]},${k[1]},${k[2]}`;
}

function resolveRecordKVector(rec: Record<string, unknown>): readonly [number, number, number] | null {
  return parseKVector3(rec.k_vector) ??
    parseKVector3(rec.k_rad_per_m) ??
    parseKVector3(rec.k_vector_rad_per_m) ??
    parseKVector3(rec.k_point) ??
    parseKVector3(rec.wavevector_rad_per_m);
}

function resolveFrequencyGHz(rec: Record<string, unknown>): number | null {
  if (typeof rec.frequency_ghz === "number" && Number.isFinite(rec.frequency_ghz)) {
    return rec.frequency_ghz;
  }
  if (typeof rec.frequencyGHz === "number" && Number.isFinite(rec.frequencyGHz)) {
    return rec.frequencyGHz;
  }
  if (typeof rec.frequency_hz === "number" && Number.isFinite(rec.frequency_hz)) {
    return rec.frequency_hz * 1e-9;
  }
  if (typeof rec.frequencyHz === "number" && Number.isFinite(rec.frequencyHz)) {
    return rec.frequencyHz * 1e-9;
  }
  return null;
}

export interface BlochDispersionParseContext {
  readonly runId?: string;
  readonly folderPath?: string;
  readonly projectId?: string;
  readonly stageId?: string;
  readonly datasetId?: string;
  readonly datasetRevision?: string;
  readonly discretization?: "fdm" | "fem";
}

/**
 * Parses a multi-`k` Bloch/Floquet dispersion payload from either dataset items +
 * manifest (`axes[].inline_values`) or an `eigen/spectrum.v2`/`v3` JSON document.
 *
 * Returns `null` if fewer than 2 distinct wavevector samples exist (e.g. `k = 0` FMR).
 */
export function parseNativeBlochDispersionPayload(
  raw: unknown,
  manifest: AnalysisResultDatasetManifestResource | null = null,
  ctx: BlochDispersionParseContext = {},
): NativeBlochDispersionPayload | null {
  if (!raw || typeof raw !== "object") return null;

  const kByToken = new Map<
    string,
    {
      readonly kVector: readonly [number, number, number];
      readonly label: string | null;
      readonly index: number;
    }
  >();
  if (manifest && Array.isArray(manifest.axes)) {
    const waveAxis = manifest.axes.find(
      (axis) => axis.axis_id === "wavevector" || axis.role === "wavevector",
    );
    if (waveAxis && Array.isArray(waveAxis.inline_values)) {
      waveAxis.inline_values.forEach((val, idx) => {
        const token = typeof val.token === "string" ? val.token : `k-sample-${idx}`;
        const kVec = parseKVector3(val.vector3_si);
        if (!kVec) return;
        kByToken.set(token, {
          kVector: kVec,
          label: typeof val.label === "string" && val.label !== token ? val.label : null,
          index: idx,
        });
      });
    }
  }

  const obj = raw as Record<string, unknown>;
  const rawRecords: Record<string, unknown>[] = [];
  if (Array.isArray(obj.samples)) {
    for (let sIdx = 0; sIdx < obj.samples.length; sIdx += 1) {
      const sample = obj.samples[sIdx];
      if (!sample || typeof sample !== "object") continue;
      const sampleRec = sample as Record<string, unknown>;
      const rawSampleIndex = sampleRec.sample_index;
      if (rawSampleIndex !== undefined &&
        (typeof rawSampleIndex !== "number" || !Number.isSafeInteger(rawSampleIndex) || rawSampleIndex < 0)) {
        return null;
      }
      const resolvedSampleIndex = rawSampleIndex ?? sIdx;
      const sampleId =
        typeof sampleRec.sample_id === "string" && sampleRec.sample_id.length > 0
          ? sampleRec.sample_id
          : `sample-${resolvedSampleIndex}`;
      const sampleKRaw = sampleRec.k_vector ?? sampleRec.k_rad_per_m ?? sampleRec.k_vector_rad_per_m ??
        sampleRec.k_point ?? sampleRec.wavevector_rad_per_m;
      const sampleK = sampleKRaw === undefined ? null : parseKVector3(sampleKRaw);
      if (sampleKRaw !== undefined && !sampleK) return null;
      const sampleLabel =
        typeof sampleRec.label === "string"
          ? sampleRec.label
          : typeof sampleRec.k_label === "string"
            ? sampleRec.k_label
            : undefined;
      const sampleModes = Array.isArray(sampleRec.modes)
        ? sampleRec.modes
        : Array.isArray(sampleRec.items)
          ? sampleRec.items
          : [];
      for (const m of sampleModes) {
        if (!m || typeof m !== "object") continue;
        const modeRec = m as Record<string, unknown>;
        if (modeRec.sample_index !== undefined && modeRec.sample_index !== resolvedSampleIndex) return null;
        if (modeRec.sample_id !== undefined && modeRec.sample_id !== sampleId) return null;
        const modeK = resolveRecordKVector(modeRec);
        if (modeK && sampleK && !sameKVector(modeK, sampleK)) return null;
        rawRecords.push({
          ...modeRec,
          sample_index: resolvedSampleIndex,
          sample_id: sampleId,
          ...(sampleLabel ? { sample_label: sampleLabel } : {}),
          ...(sampleK ? { k_rad_per_m: sampleK } : {}),
        });
      }
    }
  } else if (Array.isArray(obj.items)) {
    for (const item of obj.items) {
      if (item && typeof item === "object") {
        rawRecords.push(item as Record<string, unknown>);
      }
    }
  } else if (Array.isArray(obj.modes)) {
    for (const item of obj.modes) {
      if (item && typeof item === "object") {
        rawRecords.push(item as Record<string, unknown>);
      }
    }
  }

  if (rawRecords.length === 0) return null;

  interface PreliminaryMode {
    readonly id: string;
    readonly sampleIndex: number;
    readonly sampleId: string;
    readonly rawSampleLabel: string | null;
    readonly modeIndex: number;
    readonly branchId?: string;
    readonly label: string;
    readonly frequencyGHz: number;
    readonly kVectorRadPerM: readonly [number, number, number];
    readonly quantityId?: string;
    readonly snapshotId?: string;
    readonly fieldResourceKey?: string;
    readonly fieldRevision?: string;
    readonly hasSpatialVector: boolean;
  }

  const prelim: PreliminaryMode[] = [];
  const sampleMap = new Map<
    string,
    {
      readonly sampleIndex: number;
      readonly sampleId: string;
      readonly rawLabel: string | null;
      readonly kVector: readonly [number, number, number];
    }
  >();

  const modesPerSample = new Map<string, number>();
  const sampleIdByIndex = new Map<number, string>();
  const seenModeKeys = new Set<string>();
  const seenBranchSamples = new Set<string>();
  for (const rec of rawRecords) {
    const freqGHz = resolveFrequencyGHz(rec);
    if (freqGHz === null) continue;

    const sampleIdRaw =
      typeof rec.sample_id === "string" && rec.sample_id.length > 0
        ? rec.sample_id
        : typeof rec.k_sample_id === "string" && rec.k_sample_id.length > 0
          ? rec.k_sample_id
          : null;
    const axisMatch = sampleIdRaw ? kByToken.get(sampleIdRaw) ?? null : null;

    const kVec = resolveRecordKVector(rec) ?? axisMatch?.kVector ?? null;
    if (!kVec) continue;
    if (axisMatch && resolveRecordKVector(rec) && !sameKVector(resolveRecordKVector(rec)!, axisMatch.kVector)) return null;

    const rawIndex = rec.sample_index;
    if (rawIndex !== undefined &&
      (typeof rawIndex !== "number" || !Number.isSafeInteger(rawIndex) || rawIndex < 0)) return null;
    if (axisMatch && rawIndex !== undefined && rawIndex !== axisMatch.index) return null;
    const sampleIndex = rawIndex ?? axisMatch?.index ??
      (sampleIdRaw ? sampleMap.get(sampleIdRaw)?.sampleIndex : undefined) ?? sampleMap.size;
    const sampleId = sampleIdRaw ?? `k:${vectorKey(kVec)}`;
    const rawSampleLabel =
      typeof rec.sample_label === "string" && rec.sample_label.trim().length > 0
        ? rec.sample_label.trim()
        : axisMatch?.label ?? null;

    const existingIndexId = sampleIdByIndex.get(sampleIndex);
    if (existingIndexId !== undefined && existingIndexId !== sampleId) return null;
    sampleIdByIndex.set(sampleIndex, sampleId);
    const priorSample = sampleMap.get(sampleId);
    if (priorSample && (priorSample.sampleIndex !== sampleIndex || !sameKVector(priorSample.kVector, kVec))) return null;
    if (!priorSample) {
      sampleMap.set(sampleId, {
        sampleIndex,
        sampleId,
        rawLabel: rawSampleLabel,
        kVector: kVec,
      });
    } else if (priorSample.rawLabel && rawSampleLabel && priorSample.rawLabel !== rawSampleLabel) {
      return null;
    }

    const sampleOrdinal = modesPerSample.get(sampleId) ?? 0;
    modesPerSample.set(sampleId, sampleOrdinal + 1);
    const modeIndex = [rec.display_index, rec.raw_mode_index, rec.mode_index, rec.modeIndex, rec.index]
      .find((value): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0)
      ?? sampleOrdinal;
    const rawBranchId = rec.branch_id;
    if (rawBranchId != null && typeof rawBranchId === "number" &&
      (!Number.isSafeInteger(rawBranchId) || rawBranchId < 0)) return null;
    const branchId = typeof rawBranchId === "number"
      ? String(rawBranchId)
      : typeof rawBranchId === "string" && rawBranchId.trim().length > 0
        ? rawBranchId.trim()
        : undefined;
    const modeKey = `${sampleIndex}:${modeIndex}`;
    if (seenModeKeys.has(modeKey)) return null;
    seenModeKeys.add(modeKey);
    if (branchId) {
      const branchSampleKey = `${branchId}:${sampleIndex}`;
      if (seenBranchSamples.has(branchSampleKey)) return null;
      seenBranchSamples.add(branchSampleKey);
    }
    const id =
      typeof rec.id === "string" && rec.id.length > 0
        ? rec.id
        : typeof rec.mode_id === "string" && rec.mode_id.length > 0
          ? rec.mode_id
          : typeof rec.item_id === "string" && rec.item_id.length > 0
            ? rec.item_id
            : `sample-${sampleIndex}:mode-${modeIndex}`;
    const label =
      typeof rec.label === "string" && rec.label.length > 0
        ? rec.label
        : `Mode ${modeIndex + 1}`;

    const fieldRef =
      rec.field_ref && typeof rec.field_ref === "object"
        ? (rec.field_ref as Record<string, unknown>)
        : null;
    const rawModeFieldId =
      typeof rec.mode_field_id === "string" && rec.mode_field_id.length > 0
        ? rec.mode_field_id
        : null;
    const fieldRefFieldId =
      typeof fieldRef?.field_id === "string" && fieldRef.field_id.length > 0
        ? fieldRef.field_id
        : null;
    const isAnalysisField = (v: string | null): v is string =>
      Boolean(v && (v.startsWith("analysis:eigen:") || v.startsWith("analysis:frequency-response:")));
    const directFieldId = isAnalysisField(rawModeFieldId)
      ? rawModeFieldId
      : isAnalysisField(fieldRefFieldId)
        ? fieldRefFieldId
        : null;
    const rawResourceKey = rec.mode_field_resource_key ?? fieldRef?.resource_key;
    const fieldResourceKey = typeof rawResourceKey === "string" ? rawResourceKey : undefined;
    const fieldRequest = fieldResourceKey ? parseCanonicalFieldVectorResourceKey(fieldResourceKey) : null;
    const fieldRevision = typeof fieldRef?.field_revision === "string" ? fieldRef.field_revision : undefined;
    const quantityId =
      typeof rec.quantityId === "string" && rec.quantityId.length > 0
        ? rec.quantityId
        : fieldRequest?.quantityId ?? directFieldId ??
          rawModeFieldId ??
          (typeof fieldRef?.quantity_id === "string" && fieldRef.quantity_id.length > 0
            ? fieldRef.quantity_id
            : undefined);
    const snapshotId =
      typeof rec.snapshotId === "string" && rec.snapshotId.length > 0
        ? rec.snapshotId
        : fieldRequest?.snapshotId ?? (directFieldId ? undefined : fieldRefFieldId ?? undefined);
    const completeness = (rec.status as { completeness?: string } | null)?.completeness;
    const explicitUnavailable = fieldRef?.status === "unavailable" || completeness === "spectrum_only";
    const hasSpatialVector =
      typeof rec.mode_field_available === "boolean"
        ? rec.mode_field_available
        : explicitUnavailable
          ? false
          : Boolean(fieldRequest || directFieldId || fieldRefFieldId || rawModeFieldId);

    prelim.push({
      id,
      sampleIndex,
      sampleId,
      rawSampleLabel,
      modeIndex,
      ...(branchId ? { branchId } : {}),
      label,
      frequencyGHz: freqGHz,
      kVectorRadPerM: kVec,
      ...(quantityId ? { quantityId } : {}),
      ...(snapshotId ? { snapshotId } : {}),
      ...(fieldResourceKey ? { fieldResourceKey } : {}),
      ...(fieldRevision ? { fieldRevision } : {}),
      hasSpatialVector,
    });
  }

  // Must have >= 2 distinct k samples to qualify as Bloch dispersion
  if (sampleMap.size < 2 || prelim.length === 0) return null;

  const sortedSamples = Array.from(sampleMap.values()).sort(
    (a, b) => a.sampleIndex - b.sampleIndex,
  );
  // Only existence of a second distinct physical k is needed. Avoid pairwise scans
  // over large result sets, while still applying the same scale-aware vector tolerance.
  const firstK = sortedSamples[0]!.kVector;
  const hasDistinctK = sortedSamples.some((sample) => !sameKVector(firstK, sample.kVector));
  const hasNonzeroK = sortedSamples.some((sample) => !isZeroWavevector(sample.kVector));
  if (!hasDistinctK || !hasNonzeroK) return null;

  const pathCoords = computeBlochPathCoordinatesRadPerUm(
    sortedSamples.map((s) => s.kVector),
    { preserveTraversal: true },
  );
  const sampleCoordById = new Map<string, { readonly coord: number; readonly label: string }>();
  const samples: BlochDispersionSample[] = sortedSamples.map((s, idx) => {
    const coord = pathCoords.coordsRadPerUm[idx] ?? 0;
    const label = formatBlochWavevector(s.kVector, {
      sampleLabel: s.rawLabel,
      compact: true,
    });
    sampleCoordById.set(s.sampleId, { coord, label });
    return {
      sampleIndex: s.sampleIndex,
      sampleId: s.sampleId,
      label,
      kVectorRadPerM: s.kVector,
      kCoordRadPerUm: coord,
    };
  });

  let kMinRadPerUm = Number.POSITIVE_INFINITY;
  let kMaxRadPerUm = Number.NEGATIVE_INFINITY;
  for (const s of samples) {
    if (s.kCoordRadPerUm < kMinRadPerUm) kMinRadPerUm = s.kCoordRadPerUm;
    if (s.kCoordRadPerUm > kMaxRadPerUm) kMaxRadPerUm = s.kCoordRadPerUm;
  }

  let fMinGHz = Number.POSITIVE_INFINITY;
  let fMaxGHz = Number.NEGATIVE_INFINITY;
  const branchIds = new Set<string>();
  const modes: BlochDispersionModePoint[] = prelim.map((m) => {
    if (m.frequencyGHz < fMinGHz) fMinGHz = m.frequencyGHz;
    if (m.frequencyGHz > fMaxGHz) fMaxGHz = m.frequencyGHz;
    if (m.branchId) branchIds.add(m.branchId);
    const sInfo = sampleCoordById.get(m.sampleId);
    const paddedSample = String(Math.max(0, m.sampleIndex)).padStart(4, "0");
    const paddedMode = String(Math.max(0, m.modeIndex)).padStart(4, "0");
    const fallbackQuantityId = m.hasSpatialVector
      ? `analysis:eigen:sample-${paddedSample}:mode-${paddedMode}`
      : undefined;
    return {
      id: m.id,
      sampleIndex: m.sampleIndex,
      sampleId: m.sampleId,
      sampleLabel: sInfo?.label ?? m.rawSampleLabel ?? `sample-${m.sampleIndex}`,
      modeIndex: m.modeIndex,
      ...(m.branchId ? { branchId: m.branchId } : {}),
      label: m.label,
      frequencyGHz: m.frequencyGHz,
      kVectorRadPerM: m.kVectorRadPerM,
      kCoordRadPerUm: sInfo?.coord ?? 0,
      ...(m.quantityId ?? fallbackQuantityId ? { quantityId: m.quantityId ?? fallbackQuantityId } : {}),
      ...(m.snapshotId ? { snapshotId: m.snapshotId } : {}),
      ...(m.fieldResourceKey ? { fieldResourceKey: m.fieldResourceKey } : {}),
      ...(m.fieldRevision ? { fieldRevision: m.fieldRevision } : {}),
      hasSpatialVector: m.hasSpatialVector,
      ...(ctx.runId ? { runId: ctx.runId } : {}),
      ...(ctx.folderPath ? { folderPath: ctx.folderPath } : {}),
      ...(ctx.projectId ? { projectId: ctx.projectId } : {}),
      ...(ctx.stageId ? { stageId: ctx.stageId } : {}),
      ...(ctx.datasetId ? { datasetId: ctx.datasetId } : {}),
      ...(ctx.datasetRevision ? { datasetRevision: ctx.datasetRevision } : {}),
      discretization: ctx.discretization ?? "fem",
    };
  });

  return {
    samples,
    modes,
    axisLabel: pathCoords.axisLabel,
    isCollinear: pathCoords.isCollinear,
    kMinRadPerUm: Number.isFinite(kMinRadPerUm) ? kMinRadPerUm : 0,
    kMaxRadPerUm: Number.isFinite(kMaxRadPerUm) ? kMaxRadPerUm : 1,
    fMinGHz: Number.isFinite(fMinGHz) ? fMinGHz : 0,
    fMaxGHz: Number.isFinite(fMaxGHz) ? fMaxGHz : 1,
    branchCount: branchIds.size,
    branchTracking: prelim.every((mode) => mode.branchId)
      ? "tracked"
      : prelim.some((mode) => mode.branchId)
        ? "partial"
        : "untracked",
    ...(ctx.datasetId ? { datasetId: ctx.datasetId } : {}),
    ...(ctx.stageId ? { stageId: ctx.stageId } : {}),
  };
}

export interface BlochDispersionLoaderDeps {
  readonly client?: TrajectoryPostprocessingClient;
  readonly clientOptions?: TrajectoryPostprocessingClientOptions;
  readonly fetchDatasets?: (
    runId: string,
    query?: RunScopedDatasetsQuery,
    signal?: AbortSignal,
  ) => Promise<AnalysisResultDatasetCatalogResource>;
  readonly fetchDatasetManifest?: (
    runId: string,
    datasetId: string,
    query?: RunScopedDatasetsQuery,
    signal?: AbortSignal,
  ) => Promise<AnalysisResultDatasetManifestResource>;
  readonly fetchDatasetItems?: (
    runId: string,
    datasetId: string,
    query?: RunScopedDatasetsQuery,
    signal?: AbortSignal,
  ) => Promise<AnalysisResultItemPageResource>;
  readonly fetchSpectrumV3?: (
    signal?: AbortSignal,
  ) => Promise<FrequencyDomainJsonArtifactResource | null>;
  /** Exact result scope from Analyze focus; never choose a neighboring stage implicitly. */
  readonly datasetId?: string;
  readonly stageId?: string;
}

/**
 * Loads a multi-`k` Bloch/Floquet dispersion spectrum for an `active-study` or `saved-run`
 * via the canonical API facade. Returns `null` for single-`k` (`k = 0`) runs.
 */
export async function loadNativeBlochDispersionForSource(
  source: AnalysisSource | null,
  deps: BlochDispersionLoaderDeps = {},
  signal?: AbortSignal,
): Promise<NativeBlochDispersionPayload | null> {
  if (!source || (source.kind !== "saved-run" && source.kind !== "active-study")) {
    return null;
  }

  const runId = source.runId;
  const folderPath = source.kind === "saved-run" ? source.folderPath : undefined;
  const projectId = source.kind === "saved-run" ? source.projectId : undefined;
  const query: RunScopedDatasetsQuery | undefined =
    folderPath || projectId
      ? {
          ...(folderPath ? { folder_path: folderPath } : {}),
          ...(projectId ? { project_id: projectId } : {}),
        }
      : undefined;

  interface LiveApiLike {
    readonly analysis?: {
      readonly eigen?: {
        readonly eigenSpectrumV3?: (
          options?: { sessionScopeKey?: string; signal?: AbortSignal },
        ) => Promise<FrequencyDomainJsonArtifactResource>;
      };
      readonly results?: {
        readonly datasets?: (
          runId: string,
          query?: Record<string, unknown>,
          options?: { sessionScopeKey?: string; signal?: AbortSignal },
        ) => Promise<AnalysisResultDatasetCatalogResource>;
        readonly items?: (
          runId: string,
          datasetId: string,
          query?: { limit?: number; cursor?: string },
          options?: { sessionScopeKey?: string; signal?: AbortSignal },
        ) => Promise<AnalysisResultItemPageResource>;
      };
    };
  }
  const maybeLiveApi = deps.clientOptions?.api as LiveApiLike | undefined;
  const liveDatasetsFn = maybeLiveApi?.analysis?.results?.datasets;
  const liveItemsFn = maybeLiveApi?.analysis?.results?.items;
  const liveSpectrumV3Fn = maybeLiveApi?.analysis?.eigen?.eigenSpectrumV3;
  const sessionScopeKey = deps.clientOptions?.sessionScopeKey ?? undefined;
  const useLiveApi =
    source.kind === "active-study" &&
    !folderPath &&
    !projectId &&
    typeof liveDatasetsFn === "function" &&
    typeof liveItemsFn === "function" &&
    (runId === "current" || Boolean(sessionScopeKey));

  const listDatasets =
    deps.fetchDatasets ??
    ((rid: string, q?: RunScopedDatasetsQuery, sig?: AbortSignal) =>
      useLiveApi && liveDatasetsFn
        ? liveDatasetsFn(rid, {}, { sessionScopeKey, signal: sig })
        : fetchRunScopedDatasets(rid, q, deps.client ?? { sessionless: true, ...deps.clientOptions }, {
            signal: sig,
          }));
  const loadItems =
    deps.fetchDatasetItems ??
    ((rid: string, did: string, q?: RunScopedDatasetsQuery, sig?: AbortSignal) =>
      useLiveApi && liveItemsFn
        ? liveItemsFn(
            rid,
            did,
            { limit: q?.limit ?? 200, ...(q?.cursor ? { cursor: q.cursor } : {}) },
            { sessionScopeKey, signal: sig },
          )
        : fetchRunScopedDatasetItems(
            rid,
            did,
            q,
            deps.client ?? { sessionless: true, ...deps.clientOptions },
            { signal: sig },
          ));

  try {
    const catalog = await listDatasets(runId, query, signal);
    const isCurrent = source.kind === "active-study" && (runId === "current" || runId === "run:current");
    if (!isCurrent && catalog?.run_id && catalog.run_id !== runId) return null;
    const datasets = Array.isArray(catalog?.items) ? catalog.items : [];
    const eigenDatasets = datasets.filter(
      (ds) =>
        mapProductKindToDatasetKind(ds.product_kind, ds.title ?? "") === "eigen_spectrum" ||
        ds.product_kind === "modal_eigen",
    );
    let scopedEigenDatasets = eigenDatasets;
    if (deps.datasetId) {
      scopedEigenDatasets = scopedEigenDatasets.filter((ds) => ds.dataset_id === deps.datasetId);
    }
    if (deps.stageId) {
      scopedEigenDatasets = scopedEigenDatasets.filter((ds) =>
        (typeof ds.stage_id === "string" && ds.stage_id.trim().length > 0
          ? ds.stage_id.trim()
          : ds.dataset_id) === deps.stageId,
      );
    }
    // Refuse the catalog's incidental order: a run can contain multiple independent
    // eigensolve stages, and they are not interchangeable dispersion realizations.
    if (scopedEigenDatasets.length !== 1) {
      if (eigenDatasets.length === 0 && !deps.datasetId && !deps.stageId &&
        source.kind === "active-study" && typeof liveSpectrumV3Fn === "function") {
        const specV3 = await liveSpectrumV3Fn({ sessionScopeKey, signal }).catch(() => null);
        if (specV3?.status === "ready" && specV3.payload) {
          if (!isCurrent && specV3.run_id && specV3.run_id !== runId) return null;
          return parseNativeBlochDispersionPayload(specV3.payload, null, {
            runId: specV3.run_id ?? catalog?.run_id ?? runId,
            discretization: source.discretization ?? "fem",
          });
        }
      }
      return null;
    }
    const eigenDataset = scopedEigenDatasets[0]!;
    if (!isCurrent && eigenDataset.run_id && eigenDataset.run_id !== runId) return null;
    if (!isCurrent && catalog?.run_id && eigenDataset.run_id && eigenDataset.run_id !== catalog.run_id) return null;

    const allItems: AnalysisResultItemPageResource["items"] = [];
    let cursor: string | undefined;
    let expectedTotalCount = Number.isSafeInteger(eigenDataset.item_count) && eigenDataset.item_count >= 0
      ? eigenDataset.item_count
      : null;
    let expectedRevision: string | null = null;
    let paginationComplete = false;
    const seenCursors = new Set<string>();
    const seenItemIds = new Set<string>();
    while (true) {
      if (signal?.aborted) return null;
      const page = await loadItems(
        runId,
        eigenDataset.dataset_id,
        { ...query, limit: 200, ...(cursor ? { cursor } : {}) },
        signal,
      );
      if (!page || page.dataset_id !== eigenDataset.dataset_id ||
        (eigenDataset.run_id && page.run_id !== eigenDataset.run_id)) return null;
      if (page.total_count !== undefined && page.total_count !== null) {
        if (!Number.isSafeInteger(page.total_count) || page.total_count < 0 ||
          (expectedTotalCount !== null && page.total_count !== expectedTotalCount)) return null;
        expectedTotalCount = page.total_count;
      }
      const pageRevision = typeof page.dataset_revision === "string" && page.dataset_revision.length > 0
        ? page.dataset_revision
        : null;
      if (expectedRevision === null) expectedRevision = pageRevision;
      else if (pageRevision !== null && pageRevision !== expectedRevision) return null;
      if (eigenDataset.dataset_revision && pageRevision && pageRevision !== eigenDataset.dataset_revision) return null;

      const pageItems = Array.isArray(page.items) ? page.items : [];
      let newItemCount = 0;
      for (const item of pageItems) {
        const itemId = typeof item.item_id === "string" && item.item_id.length > 0
          ? item.item_id
          : null;
        if (!itemId || seenItemIds.has(itemId)) return null;
        seenItemIds.add(itemId);
        newItemCount += 1;
      }
      if (newItemCount === 0 && pageItems.length > 0) return null;
      allItems.push(...pageItems);
      if (expectedTotalCount !== null && allItems.length > expectedTotalCount) return null;

      const nextCursor =
        typeof page.next_cursor === "string" && page.next_cursor.trim().length > 0
          ? page.next_cursor.trim()
          : null;
      if (!nextCursor) {
        paginationComplete = true;
        break;
      }
      if (seenCursors.has(nextCursor) || pageItems.length === 0 ||
        (expectedTotalCount !== null && allItems.length >= expectedTotalCount)) return null;
      seenCursors.add(nextCursor);
      cursor = nextCursor;
    }
    if (!paginationComplete || (expectedTotalCount !== null && allItems.length !== expectedTotalCount)) return null;

    const loadManifest =
      deps.fetchDatasetManifest ??
      (deps.fetchDatasets
        ? null
        : (rid: string, did: string, q?: RunScopedDatasetsQuery, sig?: AbortSignal) =>
            fetchRunScopedDatasetManifest(
              rid,
              did,
              q,
              deps.client ?? { sessionless: true, ...deps.clientOptions },
              { signal: sig },
            ));
    const manifest = loadManifest
      ? await loadManifest(runId, eigenDataset.dataset_id, query, signal).catch(() => null)
      : null;

    const resolvedStageId =
      typeof eigenDataset.stage_id === "string" && eigenDataset.stage_id.trim().length > 0
        ? eigenDataset.stage_id.trim()
        : eigenDataset.dataset_id;
    if (manifest && (
      manifest.dataset_id !== eigenDataset.dataset_id ||
      (eigenDataset.run_id && manifest.run_id !== eigenDataset.run_id) ||
      (eigenDataset.dataset_revision && manifest.dataset_revision !== eigenDataset.dataset_revision) ||
      (typeof manifest.stage_id === "string" && manifest.stage_id.length > 0 &&
        typeof eigenDataset.stage_id === "string" && eigenDataset.stage_id.length > 0 &&
        manifest.stage_id !== eigenDataset.stage_id)
    )) return null;
    const parsedFromItems = parseNativeBlochDispersionPayload({ items: allItems }, manifest, {
      runId: eigenDataset.run_id ?? catalog?.run_id ?? runId,
      ...(folderPath ? { folderPath } : {}),
      ...(projectId ? { projectId } : {}),
      stageId: resolvedStageId,
      datasetId: eigenDataset.dataset_id,
      datasetRevision: expectedRevision ?? eigenDataset.dataset_revision,
      discretization: source.discretization ?? "fem",
    });
    if (parsedFromItems) return parsedFromItems;

    // Fallback: if items omitted k vectors and live eigenSpectrumV3 is available
    if (deps.datasetId || deps.stageId || eigenDatasets.length > 1) return null;
    const loadSpecV3 =
      deps.fetchSpectrumV3 ??
      (source.kind === "active-study" && typeof liveSpectrumV3Fn === "function"
        ? (sig?: AbortSignal) => liveSpectrumV3Fn({ sessionScopeKey, signal: sig })
        : null);
    if (loadSpecV3) {
      const specV3 = await loadSpecV3(signal).catch(() => null);
      if (specV3?.status === "ready" && specV3.payload) {
        if (!isCurrent && specV3.run_id && specV3.run_id !== runId) return null;
        return parseNativeBlochDispersionPayload(specV3.payload, manifest, {
          runId: specV3.run_id ?? eigenDataset.run_id ?? catalog?.run_id ?? runId,
          ...(folderPath ? { folderPath } : {}),
          ...(projectId ? { projectId } : {}),
          stageId: resolvedStageId,
          datasetId: eigenDataset.dataset_id,
          datasetRevision: expectedRevision ?? eigenDataset.dataset_revision,
          discretization: source.discretization ?? "fem",
        });
      }
    }
    return null;
  } catch {
    return null;
  }
}
