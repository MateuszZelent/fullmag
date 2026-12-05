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

import { asDecodedComplexFieldVector } from "@/kernel/api/codecs/fieldVectorCodec";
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

export interface BulkModeLoadRequest {
  readonly modeId: string;
  readonly label?: string;
  readonly runId?: string;
  readonly folderPath?: string;
  readonly projectId?: string;
  readonly stageId?: string;
  readonly quantityId?: string;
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
  readonly onProgress?: (progress: BulkModeLoadProgress) => void;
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
  if (!request.runId || !request.quantityId) {
    throw new Error(
      `Cannot stream spatial vector for mode "${request.modeId}" without runId and quantityId.`,
    );
  }
  const response = await fetchRunScopedVectorField(
    {
      runId: request.runId,
      quantityId: request.quantityId,
      ...(request.folderPath ? { folderPath: request.folderPath } : {}),
      ...(request.projectId ? { projectId: request.projectId } : {}),
      ...(request.stageId ? { stageId: request.stageId } : {}),
      ...(request.snapshotId ? { snapshotId: request.snapshotId } : {}),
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

  getVector(modeId: string): ComplexModeVector | undefined {
    const existing = this.entries.get(modeId);
    if (!existing) return undefined;
    // Refresh LRU recency
    this.entries.delete(modeId);
    this.entries.set(modeId, existing);
    return existing.vector;
  }

  hasVector(modeId: string): boolean {
    return this.entries.has(modeId);
  }

  putVector(modeId: string, vector: ComplexModeVector): { readonly stored: boolean; readonly byteSize: number; readonly evictedIds: readonly string[] } {
    const byteSize = estimateModeVectorBytes(vector);
    const existing = this.entries.get(modeId);
    if (existing) {
      this.usedBytes = Math.max(0, this.usedBytes - existing.byteSize);
      this.entries.delete(modeId);
    }

    if (byteSize > this.maxBytes) {
      this.notify();
      return { stored: false, byteSize, evictedIds: [] };
    }

    const evictedIds = this.evictToBudget(byteSize, 1);
    this.entries.set(modeId, { vector, byteSize });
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

    emitProgress(withinModeCap[0]?.modeId ?? null, true);

    for (let i = 0; i < withinModeCap.length; i++) {
      if (options.signal?.aborted) {
        cancelled = true;
        break;
      }

      const req = withinModeCap[i]!;
      emitProgress(req.modeId, true);

      const cached = this.getVector(req.modeId);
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

      try {
        const fetched = this.customFetcher
          ? await this.customFetcher(req, options.signal)
          : await defaultRunScopedVectorFetcher(
              req,
              options.signal,
              options.clientOptions ?? this.defaultClientOptions,
            );
        if (options.signal?.aborted) {
          cancelled = true;
          break;
        }
        const bSize = estimateModeVectorBytes(fetched);
        if (batchUsedBytes + bSize > this.maxBytes) {
          skippedByCapIds.push(req.modeId);
          emitProgress(req.modeId, true);
          continue;
        }
        const putOutcome = this.putVector(req.modeId, fetched);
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
