/**
 * Call E — Bounded LRU Bulk Mode Loader for complex spin-wave eigenmode vectors (`FMVP v5`).
 *
 * Enforces explicit configurable `maxModes` and `maxBytes` limits, streams mode vectors lazily
 * with progress reporting and `AbortSignal` cancellation, and keeps all heavy typed arrays
 * outside React state and `localStorage`.
 *
 * Uses `fetchRunScopedVectorField` from `@/shared/domain/analysis/trajectoryPostprocessingApi`
 * (exclusively via the generated OpenAPI transport, 100% API-hygiene compliant).
 */

import { analysisRunCatalogStore } from "@/kernel/analysis";
import { normalizeControlRoomApiBase } from "@/kernel/api/apiRuntimeTarget";
import { asDecodedComplexFieldVector } from "@/kernel/api/codecs/fieldVectorCodec";
import { parseCanonicalFieldVectorResourceKey } from "@/kernel/api/fieldQueryIdentity";
import {
  complexModeVectorFromInterleaved,
  type ComplexModeVector,
} from "@/shared/domain/analysis/modeDiagnostics";
import {
  fetchRunScopedVectorField,
  type TrajectoryPostprocessingClientOptions,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export const DEFAULT_BULK_MODE_MAX_MODES = 32;
export const DEFAULT_BULK_MODE_MAX_BYTES = 256 * 1024 * 1024; // 256 MB

export interface ModeVectorCacheScope {
  readonly apiBaseUrl?: string | null;
  readonly sessionId?: string | null;
  readonly sessionScopeKey?: string | null;
  readonly sourceId?: string | null;
  readonly runId?: string | null;
  readonly folderPath?: string | null;
  readonly projectId?: string | null;
  readonly stageId?: string | null;
  readonly quantityId?: string | null;
  readonly fieldId?: string | null;
  readonly fieldQuantityId?: string | null;
  readonly fieldRevision?: string | null;
  readonly fieldResourceKey?: string | null;
  readonly snapshotId?: string | null;
}

export interface BulkModeLoadRequest {
  readonly modeId: string;
  readonly cacheKey?: string;
  readonly apiBaseUrl?: string;
  readonly sessionId?: string;
  readonly sessionScopeKey?: string;
  readonly sourceId?: string;
  readonly label?: string;
  readonly runId?: string;
  readonly folderPath?: string;
  readonly projectId?: string;
  readonly stageId?: string;
  readonly quantityId?: string;
  readonly fieldId?: string;
  readonly fieldQuantityId?: string;
  readonly fieldRevision?: string;
  readonly fieldResourceKey?: string;
  readonly snapshotId?: string;
  /** Optional inline pre-decoded vector (e.g. derived dataset or synthetic fixture). */
  readonly inlineVector?: ComplexModeVector;
}

export interface BulkModeLoadProgress {
  readonly total: number;
  readonly requestedWithinCap: number;
  readonly loaded: number;
  readonly cachedHits: number;
  readonly failed: number;
  readonly skippedByCap: number;
  readonly usedBytes: number;
  readonly maxBytes: number;
  readonly maxModes: number;
  readonly activeModeId: string | null;
  readonly running: boolean;
  readonly cancelled: boolean;
}

export interface BulkModeLruStats {
  readonly entryCount: number;
  readonly usedBytes: number;
  readonly maxModes: number;
  readonly maxBytes: number;
  readonly loadedIds: readonly string[];
}

export interface BulkModeLoadResult {
  readonly vectors: ReadonlyMap<string, ComplexModeVector>;
  readonly loadedIds: readonly string[];
  readonly skippedByCapIds: readonly string[];
  readonly failures: readonly { readonly modeId: string; readonly error: string }[];
  readonly cancelled: boolean;
  readonly stats: BulkModeLruStats;
}

export type ModeVectorFetcher = (
  request: BulkModeLoadRequest,
  signal?: AbortSignal,
) => Promise<ComplexModeVector>;

export interface BoundedModeLruLoaderOptions {
  readonly maxModes?: number;
  readonly maxBytes?: number;
  readonly fetcher?: ModeVectorFetcher;
  readonly clientOptions?: TrajectoryPostprocessingClientOptions;
}

export interface BulkModeLoadCallOptions {
  readonly signal?: AbortSignal;
  readonly clientOptions?: TrajectoryPostprocessingClientOptions;
  readonly cacheScope?: ModeVectorCacheScope;
  readonly onProgress?: (progress: BulkModeLoadProgress) => void;
}

function normalizeCacheScopeSegment(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

/**
 * Extracts backend/session cache scope fields from `TrajectoryPostprocessingClientOptions`.
 */
export function extractModeVectorCacheScopeFromClientOptions(
  clientOptions?: TrajectoryPostprocessingClientOptions | null,
): ModeVectorCacheScope {
  if (!clientOptions) return {};
  const rawBaseUrl = clientOptions.baseUrl ?? clientOptions.api?.getBaseUrl?.() ?? null;
  const apiBaseUrl = rawBaseUrl
    ? (normalizeControlRoomApiBase(rawBaseUrl) ?? normalizeCacheScopeSegment(rawBaseUrl))
    : null;
  const rawSessionId =
    clientOptions.sessionId ??
    (clientOptions.sessionless ? null : (clientOptions.api?.getActiveSessionId?.() ?? null));
  const sessionId = normalizeCacheScopeSegment(rawSessionId);
  const rawSessionScopeKey =
    clientOptions.sessionScopeKey ?? clientOptions.api?.getSessionScopeKey?.() ?? null;
  const sessionScopeKey = normalizeCacheScopeSegment(rawSessionScopeKey);
  return {
    ...(apiBaseUrl ? { apiBaseUrl } : {}),
    ...(sessionId ? { sessionId } : {}),
    ...(sessionScopeKey ? { sessionScopeKey } : {}),
  };
}

/**
 * Builds a deterministic, collision-free LRU cache key for an eigenmode vector by combining
 * backend/session/source/run/folder/project/stage/quantity/snapshot scope with `modeId`.
 *
 * When no scope fields are populated (e.g. bare synthetic requests), returns `modeId` directly.
 */
export function buildModeVectorCacheKey(
  modeId: string,
  scope?: ModeVectorCacheScope | null,
): string {
  if (!scope) return modeId;
  const normalizedApiBase = scope.apiBaseUrl
    ? (normalizeControlRoomApiBase(scope.apiBaseUrl) ??
      normalizeCacheScopeSegment(scope.apiBaseUrl))
    : null;
  const parts: readonly (readonly [string, string | null])[] = [
    ["api", normalizedApiBase],
    ["session", normalizeCacheScopeSegment(scope.sessionId)],
    ["scope", normalizeCacheScopeSegment(scope.sessionScopeKey)],
    ["source", normalizeCacheScopeSegment(scope.sourceId)],
    ["run", normalizeCacheScopeSegment(scope.runId)],
    ["folder", normalizeCacheScopeSegment(scope.folderPath)],
    ["project", normalizeCacheScopeSegment(scope.projectId)],
    ["stage", normalizeCacheScopeSegment(scope.stageId)],
    ["qty", normalizeCacheScopeSegment(scope.quantityId)],
    ["field", normalizeCacheScopeSegment(scope.fieldId)],
    ["fieldqty", normalizeCacheScopeSegment(scope.fieldQuantityId)],
    ["fieldrev", normalizeCacheScopeSegment(scope.fieldRevision)],
    ["fieldref", normalizeCacheScopeSegment(scope.fieldResourceKey)],
    ["snap", normalizeCacheScopeSegment(scope.snapshotId)],
  ];
  const activeParts = parts.filter(
    (entry): entry is readonly [string, string] => entry[1] !== null,
  );
  if (activeParts.length === 0) {
    return modeId;
  }
  const scopePrefix = activeParts
    .map(([label, value]) => `${label}=${encodeURIComponent(value)}`)
    .join("&");
  return `${scopePrefix}::${modeId}`;
}

/** Estimates exact in-memory byte size of a 6-component `ComplexModeVector`. */
export function estimateModeVectorBytes(vec: ComplexModeVector): number {
  const componentBytes = (arr: Float64Array | Float32Array | readonly number[]): number => {
    if (ArrayBuffer.isView(arr)) return arr.byteLength;
    return arr.length * 8;
  };
  const total =
    componentBytes(vec.reX) +
    componentBytes(vec.imX) +
    componentBytes(vec.reY) +
    componentBytes(vec.imY) +
    componentBytes(vec.reZ) +
    componentBytes(vec.imZ);
  return Math.max(48, total);
}

interface LruEntry {
  readonly vector: ComplexModeVector;
  readonly byteSize: number;
}

async function defaultRunScopedVectorFetcher(
  request: BulkModeLoadRequest,
  signal?: AbortSignal,
  clientOptions?: TrajectoryPostprocessingClientOptions,
): Promise<ComplexModeVector> {
  if (request.inlineVector) {
    return request.inlineVector;
  }
  const resourceQuery = request.fieldResourceKey
    ? parseCanonicalFieldVectorResourceKey(request.fieldResourceKey)
    : null;
  const isAnalysisField = (value: string | null | undefined): boolean =>
    Boolean(
      value &&
        (value.startsWith("analysis:eigen:") ||
          value.startsWith("analysis:frequency-response:")),
    );
  const quantityId =
    resourceQuery?.quantityId ??
    (isAnalysisField(request.fieldId)
      ? request.fieldId
      : request.fieldQuantityId ?? request.quantityId ?? request.fieldId);
  if (!request.runId || !quantityId) {
    throw new Error(
      `Cannot stream spatial vector for mode "${request.modeId}" without runId and quantityId.`,
    );
  }
  const isAnalysisComplexField =
    isAnalysisField(quantityId) || isAnalysisField(request.fieldId);
  const snapshotId = resourceQuery?.snapshotId ?? request.snapshotId;
  const stageId = resourceQuery?.stageId ?? request.stageId;
  const component = resourceQuery?.component ?? "full";
  const scopeKind = resourceQuery?.scopeKind ?? "full";
  const scopeId = resourceQuery?.scopeId;
  const phaseRad = resourceQuery?.phaseRad;
  const view = isAnalysisComplexField ? "complex" : resourceQuery?.view;
  const sessionScopeKey =
    clientOptions?.sessionScopeKey ?? clientOptions?.api?.getSessionScopeKey?.() ?? null;
  interface LiveFieldVectorApiLike {
    readonly data?: {
      readonly fields?: {
        readonly vector?: (
          quantityId: string,
          query: {
            component?: string;
            scope_kind?: string;
            scope_id?: string;
            snapshot_id?: string;
            stage_id?: string;
            phase_rad?: number;
            view?: string;
          },
          options?: { sessionScopeKey?: string; signal?: AbortSignal },
        ) => Promise<{ readonly status: string; readonly data?: Parameters<typeof asDecodedComplexFieldVector>[0] | null }>;
      };
    };
  }
  const liveVectorFn = (clientOptions?.api as LiveFieldVectorApiLike | undefined)?.data?.fields
    ?.vector;
  const activeLiveRunId = analysisRunCatalogStore.get().activeSessionRunId;
  const isTargetActiveLiveRun =
    request.runId === "current" ||
    request.runId === "run:current" ||
    (activeLiveRunId !== null && request.runId === activeLiveRunId);
  const useLiveSessionApi =
    !request.folderPath &&
    !request.projectId &&
    isAnalysisComplexField &&
    typeof liveVectorFn === "function" &&
    Boolean(sessionScopeKey) &&
    isTargetActiveLiveRun;
  if (useLiveSessionApi && liveVectorFn) {
    const liveRes = await liveVectorFn(
      quantityId,
      {
        component,
        scope_kind: scopeKind,
        ...(scopeId ? { scope_id: scopeId } : {}),
        ...(snapshotId ? { snapshot_id: snapshotId } : {}),
        ...(stageId ? { stage_id: stageId } : {}),
        ...(phaseRad != null ? { phase_rad: phaseRad } : {}),
        ...(view ? { view } : {}),
      },
      {
        sessionScopeKey: sessionScopeKey ?? undefined,
        signal,
      },
    );
    const liveDecoded =
      liveRes.status === "ready" && liveRes.data
        ? asDecodedComplexFieldVector(liveRes.data)
        : null;
    if (!liveDecoded) {
      throw new Error(`Mode "${request.modeId}" did not decode as an FMVP v5 complex vector.`);
    }
    return complexModeVectorFromInterleaved(liveDecoded);
  }
  const response = await fetchRunScopedVectorField(
    {
      runId: request.runId,
      quantityId,
      ...(request.folderPath ? { folderPath: request.folderPath } : {}),
      ...(request.projectId ? { projectId: request.projectId } : {}),
      ...(stageId ? { stageId } : {}),
      ...(snapshotId ? { snapshotId } : {}),
      ...(component ? { component } : {}),
      ...(view ? { view } : {}),
      ...(phaseRad != null ? { phaseRad } : {}),
      ...(scopeKind ? { scopeKind } : {}),
      ...(scopeId ? { scopeId } : {}),
      decode: true,
    },
    clientOptions,
    { signal },
  );
  const decoded = response.decoded ? asDecodedComplexFieldVector(response.decoded) : null;
  if (!decoded) {
    throw new Error(`Mode "${request.modeId}" did not decode as an FMVP v5 complex vector.`);
  }
  return complexModeVectorFromInterleaved(decoded);
}

type LoaderListener = () => void;

export class BoundedModeLruLoader {
  private maxModes: number;
  private maxBytes: number;
  private usedBytes = 0;
  private evictionGeneration = 0;
  private readonly entries = new Map<string, LruEntry>();
  private readonly customFetcher: ModeVectorFetcher | null;
  private readonly defaultClientOptions: TrajectoryPostprocessingClientOptions | undefined;
  private readonly listeners = new Set<LoaderListener>();

  constructor(options: BoundedModeLruLoaderOptions = {}) {
    this.maxModes = Math.max(1, Math.floor(options.maxModes ?? DEFAULT_BULK_MODE_MAX_MODES));
    this.maxBytes = Math.max(1024, Math.floor(options.maxBytes ?? DEFAULT_BULK_MODE_MAX_BYTES));
    this.customFetcher = options.fetcher ?? null;
    this.defaultClientOptions = options.clientOptions;
  }

  subscribe(listener: LoaderListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  configureCaps(caps: { readonly maxModes?: number; readonly maxBytes?: number }): readonly string[] {
    if (caps.maxModes !== undefined && Number.isFinite(caps.maxModes)) {
      this.maxModes = Math.max(1, Math.floor(caps.maxModes));
    }
    if (caps.maxBytes !== undefined && Number.isFinite(caps.maxBytes)) {
      this.maxBytes = Math.max(1024, Math.floor(caps.maxBytes));
    }
    const evicted = this.evictToBudget(0);
    this.notify();
    return evicted;
  }

  getVector(
    modeId: string,
    scope?: ModeVectorCacheScope | null,
  ): ComplexModeVector | undefined {
    const cacheKey = buildModeVectorCacheKey(modeId, scope);
    const existing = this.entries.get(cacheKey);
    if (!existing) return undefined;
    // Refresh LRU recency
    this.entries.delete(cacheKey);
    this.entries.set(cacheKey, existing);
    return existing.vector;
  }

  hasVector(modeId: string, scope?: ModeVectorCacheScope | null): boolean {
    return this.entries.has(buildModeVectorCacheKey(modeId, scope));
  }

  putVector(
    modeId: string,
    vector: ComplexModeVector,
    scope?: ModeVectorCacheScope | null,
  ): { readonly stored: boolean; readonly byteSize: number; readonly evictedIds: readonly string[] } {
    const cacheKey = buildModeVectorCacheKey(modeId, scope);
    const byteSize = estimateModeVectorBytes(vector);
    const existing = this.entries.get(cacheKey);
    if (existing) {
      this.usedBytes = Math.max(0, this.usedBytes - existing.byteSize);
      this.entries.delete(cacheKey);
    }

    if (byteSize > this.maxBytes) {
      this.notify();
      return { stored: false, byteSize, evictedIds: [] };
    }

    const evictedIds = this.evictToBudget(byteSize, 1);
    this.entries.set(cacheKey, { vector, byteSize });
    this.usedBytes += byteSize;
    this.notify();
    return { stored: true, byteSize, evictedIds };
  }

  stats(): BulkModeLruStats {
    return {
      entryCount: this.entries.size,
      usedBytes: this.usedBytes,
      maxModes: this.maxModes,
      maxBytes: this.maxBytes,
      loadedIds: Array.from(this.entries.keys()),
    };
  }

  clear(): void {
    this.evictionGeneration += 1;
    this.entries.clear();
    this.usedBytes = 0;
    this.notify();
  }

  dispose(): void {
    this.clear();
    this.listeners.clear();
  }

  /**
   * Streams up to `maxModes` / `maxBytes` complex mode vectors lazily, emitting progress
   * after each mode and honoring `AbortSignal` cancellation immediately.
   */
  async loadModes(
    requests: readonly BulkModeLoadRequest[],
    options: BulkModeLoadCallOptions = {},
  ): Promise<BulkModeLoadResult> {
    const total = requests.length;
    const withinModeCap = requests.slice(0, this.maxModes);
    const skippedByCapIds = requests.slice(this.maxModes).map((r) => r.modeId);
    const failures: { modeId: string; error: string }[] = [];
    const loadedIds: string[] = [];
    const vectors = new Map<string, ComplexModeVector>();

    let cachedHits = 0;
    let cancelled = false;
    let batchUsedBytes = 0;

    const emitProgress = (activeModeId: string | null, running: boolean) => {
      options.onProgress?.({
        total,
        requestedWithinCap: withinModeCap.length,
        loaded: loadedIds.length,
        cachedHits,
        failed: failures.length,
        skippedByCap: skippedByCapIds.length,
        usedBytes: this.usedBytes,
        maxBytes: this.maxBytes,
        maxModes: this.maxModes,
        activeModeId,
        running,
        cancelled,
      });
    };

    const effectiveClientOptions = options.clientOptions ?? this.defaultClientOptions;
    const clientScope = extractModeVectorCacheScopeFromClientOptions(effectiveClientOptions);

    emitProgress(withinModeCap[0]?.modeId ?? null, true);

    for (let i = 0; i < withinModeCap.length; i++) {
      if (options.signal?.aborted) {
        cancelled = true;
        break;
      }

      const req = withinModeCap[i]!;
      const effectiveSessionScopeKey =
        normalizeCacheScopeSegment(req.sessionScopeKey) ??
        normalizeCacheScopeSegment(options.cacheScope?.sessionScopeKey) ??
        normalizeCacheScopeSegment(clientScope.sessionScopeKey);
      const reqScope: ModeVectorCacheScope = {
        ...clientScope,
        ...options.cacheScope,
        ...(req.apiBaseUrl !== undefined ? { apiBaseUrl: req.apiBaseUrl } : {}),
        ...(req.sessionId !== undefined ? { sessionId: req.sessionId } : {}),
        ...(effectiveSessionScopeKey ? { sessionScopeKey: effectiveSessionScopeKey } : {}),
        ...(req.sourceId !== undefined ? { sourceId: req.sourceId } : {}),
        ...(req.runId !== undefined ? { runId: req.runId } : {}),
        ...(req.folderPath !== undefined ? { folderPath: req.folderPath } : {}),
        ...(req.projectId !== undefined ? { projectId: req.projectId } : {}),
        ...(req.stageId !== undefined ? { stageId: req.stageId } : {}),
        ...(req.quantityId !== undefined ? { quantityId: req.quantityId } : {}),
        ...(req.fieldId !== undefined ? { fieldId: req.fieldId } : {}),
        ...(req.fieldQuantityId !== undefined ? { fieldQuantityId: req.fieldQuantityId } : {}),
        ...(req.fieldRevision !== undefined ? { fieldRevision: req.fieldRevision } : {}),
        ...(req.fieldResourceKey !== undefined ? { fieldResourceKey: req.fieldResourceKey } : {}),
        ...(req.snapshotId !== undefined ? { snapshotId: req.snapshotId } : {}),
      };
      const cacheKey =
        req.cacheKey &&
        (!effectiveSessionScopeKey ||
          req.cacheKey.includes(`scope=${encodeURIComponent(effectiveSessionScopeKey)}`))
          ? req.cacheKey
          : buildModeVectorCacheKey(req.modeId, reqScope);
      emitProgress(req.modeId, true);

      const cached = this.getVector(cacheKey);
      if (cached) {
        const bSize = estimateModeVectorBytes(cached);
        if (batchUsedBytes + bSize > this.maxBytes && vectors.size > 0) {
          skippedByCapIds.push(req.modeId);
          emitProgress(req.modeId, true);
          continue;
        }
        batchUsedBytes += bSize;
        cachedHits += 1;
        loadedIds.push(req.modeId);
        vectors.set(req.modeId, cached);
        emitProgress(req.modeId, true);
        continue;
      }

      const fetchGeneration = this.evictionGeneration;
      try {
        const fetched = this.customFetcher
          ? await this.customFetcher(req, options.signal)
          : await defaultRunScopedVectorFetcher(
              req,
              options.signal,
              effectiveClientOptions,
            );
        if (options.signal?.aborted || this.evictionGeneration !== fetchGeneration) {
          cancelled = true;
          break;
        }
        const bSize = estimateModeVectorBytes(fetched);
        if (batchUsedBytes + bSize > this.maxBytes) {
          skippedByCapIds.push(req.modeId);
          emitProgress(req.modeId, true);
          continue;
        }
        const putOutcome = this.putVector(cacheKey, fetched);
        if (!putOutcome.stored) {
          skippedByCapIds.push(req.modeId);
        } else {
          batchUsedBytes += bSize;
          loadedIds.push(req.modeId);
          vectors.set(req.modeId, fetched);
        }
      } catch (err) {
        if (options.signal?.aborted) {
          cancelled = true;
          break;
        }
        const message = err instanceof Error ? err.message : String(err);
        failures.push({ modeId: req.modeId, error: message });
      }

      emitProgress(req.modeId, true);
    }

    emitProgress(null, false);
    this.notify();

    return {
      vectors,
      loadedIds,
      skippedByCapIds,
      failures,
      cancelled,
      stats: this.stats(),
    };
  }

  private evictToBudget(incomingBytes: number, incomingCount = 0): string[] {
    const evicted: string[] = [];
    while (
      this.entries.size > 0 &&
      (this.usedBytes + incomingBytes > this.maxBytes ||
        this.entries.size + incomingCount > this.maxModes)
    ) {
      const oldest = this.entries.entries().next().value as [string, LruEntry] | undefined;
      if (!oldest) break;
      this.entries.delete(oldest[0]);
      this.usedBytes = Math.max(0, this.usedBytes - oldest[1].byteSize);
      evicted.push(oldest[0]);
    }
    return evicted;
  }

  private notify(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export function createBoundedModeLruLoader(
  options?: BoundedModeLruLoaderOptions,
): BoundedModeLruLoader {
  return new BoundedModeLruLoader(options);
}

export const eigensolveBulkModeLoader = new BoundedModeLruLoader();
