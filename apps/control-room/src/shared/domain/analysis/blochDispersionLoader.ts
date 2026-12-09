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
}

export function groupBlochDispersionBands(modes: readonly BlochDispersionModePoint[]) {
  const byBranch = new Map<string, BlochDispersionModePoint[]>();
  for (const mode of modes) {
    const id = mode.branchId ?? String(mode.modeIndex);
    const list = byBranch.get(id) ?? [];
    list.push(mode);
    byBranch.set(id, list);
  }
  return Array.from(byBranch.entries())
    .sort(([a], [b]) => a.localeCompare(b, "en", { numeric: true }))
    .map(([id, list]) => ({
      label: /^\d+$/.test(id) ? `Branch ${Number(id) + 1}` : id,
      modes: list.sort((a, b) => a.sampleIndex - b.sampleIndex),
    }));
}

function parseKVector3(raw: unknown): readonly [number, number, number] | null {
  if (!Array.isArray(raw) || raw.length < 3) return null;
  const kx = Number(raw[0]);
  const ky = Number(raw[1]);
  const kz = Number(raw[2]);
  if (!Number.isFinite(kx) || !Number.isFinite(ky) || !Number.isFinite(kz)) return null;
  return [kx, ky, kz];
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
      const resolvedSampleIndex =
        typeof sampleRec.sample_index === "number" && Number.isFinite(sampleRec.sample_index)
          ? Math.trunc(sampleRec.sample_index)
          : sIdx;
      const sampleId =
        typeof sampleRec.sample_id === "string" && sampleRec.sample_id.length > 0
          ? sampleRec.sample_id
          : `sample-${resolvedSampleIndex}`;
      const sampleK =
        sampleRec.k_vector ??
        sampleRec.k_rad_per_m ??
        sampleRec.k_vector_rad_per_m ??
        sampleRec.k_point ??
        sampleRec.wavevector_rad_per_m;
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
        rawRecords.push({
          sample_index: resolvedSampleIndex,
          sample_id: sampleId,
          ...(sampleK !== undefined ? { k_rad_per_m: sampleK } : {}),
          ...(sampleLabel ? { sample_label: sampleLabel } : {}),
          ...(m as Record<string, unknown>),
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
    readonly branchId: string;
    readonly label: string;
    readonly frequencyGHz: number;
    readonly kVectorRadPerM: readonly [number, number, number];
    readonly quantityId?: string;
    readonly snapshotId?: string;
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

    const kVec =
      parseKVector3(rec.k_vector) ??
      parseKVector3(rec.k_rad_per_m) ??
      parseKVector3(rec.k_vector_rad_per_m) ??
      parseKVector3(rec.k_point) ??
      parseKVector3(rec.wavevector_rad_per_m) ??
      axisMatch?.kVector ??
      null;
    if (!kVec) continue;

    const sampleIndex =
      typeof rec.sample_index === "number" && Number.isFinite(rec.sample_index)
        ? Math.trunc(rec.sample_index)
        : axisMatch
          ? axisMatch.index
          : (sampleIdRaw ? sampleMap.get(sampleIdRaw)?.sampleIndex : undefined) ?? sampleMap.size;
    const sampleId = sampleIdRaw ?? `sample-${sampleIndex}`;
    const rawSampleLabel =
      typeof rec.sample_label === "string" && rec.sample_label.trim().length > 0
        ? rec.sample_label.trim()
        : axisMatch?.label ?? null;

    if (!sampleMap.has(sampleId)) {
      sampleMap.set(sampleId, {
        sampleIndex,
        sampleId,
        rawLabel: rawSampleLabel,
        kVector: kVec,
      });
    }

    const sampleOrdinal = modesPerSample.get(sampleId) ?? 0;
    modesPerSample.set(sampleId, sampleOrdinal + 1);
    const modeIndex = [rec.display_index, rec.raw_mode_index, rec.mode_index, rec.modeIndex, rec.index]
      .find((value): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0)
      ?? sampleOrdinal;
    const branchId = typeof rec.branch_id === "number" || (typeof rec.branch_id === "string" && rec.branch_id.length > 0)
      ? String(rec.branch_id)
      : String(modeIndex);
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
    const quantityId =
      typeof rec.quantityId === "string" && rec.quantityId.length > 0
        ? rec.quantityId
        : directFieldId ??
          rawModeFieldId ??
          (typeof fieldRef?.quantity_id === "string" && fieldRef.quantity_id.length > 0
            ? fieldRef.quantity_id
            : undefined);
    const snapshotId =
      typeof rec.snapshotId === "string" && rec.snapshotId.length > 0
        ? rec.snapshotId
        : directFieldId
          ? undefined
          : fieldRefFieldId ?? undefined;
    const hasSpatialVector =
      typeof rec.mode_field_available === "boolean"
        ? rec.mode_field_available
        : fieldRef?.status === "unavailable" || (rec.status as { completeness?: string } | null)?.completeness === "spectrum_only"
          ? false
          : Boolean(directFieldId || fieldRef || rawModeFieldId || quantityId);

    prelim.push({
      id,
      sampleIndex,
      sampleId,
      rawSampleLabel,
      modeIndex,
      branchId,
      label,
      frequencyGHz: freqGHz,
      kVectorRadPerM: kVec,
      ...(quantityId ? { quantityId } : {}),
      ...(snapshotId ? { snapshotId } : {}),
      hasSpatialVector,
    });
  }

  // Must have >= 2 distinct k samples to qualify as Bloch dispersion
  if (sampleMap.size < 2 || prelim.length === 0) return null;

  const sortedSamples = Array.from(sampleMap.values()).sort(
    (a, b) => a.sampleIndex - b.sampleIndex,
  );
  // Ensure at least one non-zero k-vector exists across samples
  const hasNonZeroK = sortedSamples.some((s) => !isZeroWavevector(s.kVector));
  if (!hasNonZeroK) return null;

  const pathCoords = computeBlochPathCoordinatesRadPerUm(sortedSamples.map((s) => s.kVector));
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
    branchIds.add(m.branchId);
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
      branchId: m.branchId,
      label: m.label,
      frequencyGHz: m.frequencyGHz,
      kVectorRadPerM: m.kVectorRadPerM,
      kCoordRadPerUm: sInfo?.coord ?? 0,
      ...(m.quantityId ?? fallbackQuantityId ? { quantityId: m.quantityId ?? fallbackQuantityId } : {}),
      ...(m.snapshotId ? { snapshotId: m.snapshotId } : {}),
      hasSpatialVector: m.hasSpatialVector,
      ...(ctx.runId ? { runId: ctx.runId } : {}),
      ...(ctx.folderPath ? { folderPath: ctx.folderPath } : {}),
      ...(ctx.projectId ? { projectId: ctx.projectId } : {}),
      ...(ctx.stageId ? { stageId: ctx.stageId } : {}),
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
    const eigenDataset = datasets.find(
      (ds) =>
        mapProductKindToDatasetKind(ds.product_kind, ds.title ?? "") === "eigen_spectrum" ||
        ds.product_kind === "modal_eigen",
    );
    if (!eigenDataset) {
      // Fallback for live active-study with eigenSpectrumV3
      if (source.kind === "active-study" && typeof liveSpectrumV3Fn === "function") {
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

    const MAX_PAGES = 20;
    const allItems: AnalysisResultItemPageResource["items"] = [];
    let cursor: string | undefined;
    const seenCursors = new Set<string>();
    for (let pageIndex = 0; pageIndex < MAX_PAGES; pageIndex += 1) {
      const page = await loadItems(
        runId,
        eigenDataset.dataset_id,
        { ...query, limit: 200, ...(cursor ? { cursor } : {}) },
        signal,
      );
      if (Array.isArray(page?.items) && page.items.length > 0) {
        allItems.push(...page.items);
      }
      const nextCursor =
        typeof page?.next_cursor === "string" && page.next_cursor.trim().length > 0
          ? page.next_cursor.trim()
          : null;
      if (!nextCursor || seenCursors.has(nextCursor) || !Array.isArray(page?.items) || page.items.length === 0) {
        break;
      }
      seenCursors.add(nextCursor);
      cursor = nextCursor;
    }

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
    const parsedFromItems = parseNativeBlochDispersionPayload({ items: allItems }, manifest, {
      runId: eigenDataset.run_id ?? catalog?.run_id ?? runId,
      ...(folderPath ? { folderPath } : {}),
      ...(projectId ? { projectId } : {}),
      stageId: resolvedStageId,
      discretization: source.discretization ?? "fem",
    });
    if (parsedFromItems) return parsedFromItems;

    // Fallback: if items omitted k vectors and live eigenSpectrumV3 is available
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
          discretization: source.discretization ?? "fem",
        });
      }
    }
    return null;
  } catch {
    return null;
  }
}
