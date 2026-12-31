import { normalizeControlRoomApiBase } from "@/kernel/api/apiRuntimeTarget";
import type { ControlRoomApiTargetLike } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import type {
  AnalysisDatasetKind,
  AnalysisSource,
  AnalyzeModuleId,
  DerivedDataset,
  DerivedDatasetArtifactIntegrity,
  DerivedDatasetParentRef,
  DerivedDatasetRecipeRef,
} from "./analysisContextTypes";

export interface DerivedDatasetOwnerIdentity {
  readonly api?: ControlRoomApiTargetLike | null;
  readonly apiBaseUrl?: string | null;
  readonly sessionId?: string | null;
  readonly sessionScopeKey?: string | null;
}

/**
 * Builds the canonical owner key shared by Postprocess registration and downstream
 * Analyze lookups (Eigensolve, Resonance, Dispersion, Runs, Hysteresis, Inspector)
 * so derived datasets produced under one backend/session/generation (`A@1`) are never
 * auto-selected or resolved by ID under a different workspace or generation (`A@2`).
 */
export function buildDerivedDatasetOwnerKey(
  input?: DerivedDatasetOwnerIdentity | null,
): string | undefined {
  if (!input) return undefined;
  const rawBaseUrl = input.apiBaseUrl ?? input.api?.getBaseUrl?.() ?? null;
  const normalizedBase = rawBaseUrl
    ? (normalizeControlRoomApiBase(rawBaseUrl) ?? rawBaseUrl.trim())
    : null;
  const rawSessionId = input.sessionId ?? input.api?.getActiveSessionId?.() ?? null;
  const normalizedSession = rawSessionId?.trim() || null;
  const rawScopeKey = input.sessionScopeKey ?? input.api?.getSessionScopeKey?.() ?? null;
  const normalizedScope = rawScopeKey?.trim() || null;
  if (!normalizedBase && !normalizedSession && !normalizedScope) {
    return undefined;
  }
  return `owner:base=${encodeURIComponent(normalizedBase ?? "local")}:session=${encodeURIComponent(normalizedSession ?? "none")}:scope=${encodeURIComponent(normalizedScope ?? "none")}`;
}

export const DEFAULT_DERIVED_PAYLOAD_CACHE_MAX_BYTES = 256 * 1024 * 1024;

export type DerivedDatasetAvailability =
  | "in-cache"
  | "persisted-artifact"
  | "evicted-unavailable"
  | "missing";

export interface DerivedPayloadCacheStats {
  readonly entryCount: number;
  readonly usedBytes: number;
  readonly maxBytes: number;
}

export interface DerivedPayloadPutOptions {
  /** Optional time-to-live in milliseconds for automatic lease expiration. */
  readonly ttlMs?: number;
  /** Optional wall-clock override (ms since epoch) for deterministic testing. */
  readonly nowMs?: number;
}

export interface DerivedPayloadPutResult {
  readonly leaseId: string;
  readonly byteSize: number;
  readonly stored: boolean;
  readonly evictedLeaseIds: readonly string[];
  readonly expiresAtMs: number | null;
}

export interface RegisterDerivedDatasetInput<TPayload = unknown> {
  readonly id?: string;
  readonly ownerKey?: string;
  readonly cacheKey: string;
  readonly label: string;
  readonly parentSourceId: string;
  readonly parentSourceKind: AnalysisSource["kind"];
  /** Producing analysis or analytical model instance ID (Spec 36 §5/§8). */
  readonly producerInstanceId?: string;
  /** Logical output identifier (e.g. `"spectrum"`, `"peaks"`, `"mode_slice"`). */
  readonly outputId?: string;
  /** Output revision number (defaults to `1`, or increments per producer/output). */
  readonly outputRevision?: number;
  /** Explicit multi-parent descriptor list; auto-populated from `parentSourceId` when omitted. */
  readonly parentInputs?: readonly DerivedDatasetParentRef[];
  readonly datasetKind: AnalysisDatasetKind;
  readonly compatibleModules?: readonly AnalyzeModuleId[];
  readonly recipe: DerivedDatasetRecipeRef;
  readonly hasSpatialModeSlice?: boolean;
  readonly persistedArtifactPath?: string;
  readonly persistedArtifactIntegrity?: DerivedDatasetArtifactIntegrity;
  readonly createdAtIso?: string;
  readonly isSynthetic?: boolean;
  readonly payloadLeaseId?: string;
  readonly payload?: TPayload;
  readonly payloadByteSize?: number;
  readonly leaseTtlMs?: number;
  readonly nowMs?: number;
}

export interface DerivedDatasetRegistryOptions {
  readonly maxPayloadBytes?: number;
}

export function compatibleModulesForDatasetKind(
  kind: AnalysisDatasetKind,
): readonly AnalyzeModuleId[] {
  switch (kind) {
    case "dispersion_1d":
    case "dispersion_2d_ifc":
    case "dsf_1d":
    case "dsf_3d":
      return [
        "analysis.dispersion",
        "analysis.space-time-fft",
        "analysis.comparison",
        "analysis.runs",
      ];
    case "fft_spatial_mode":
      return ["analysis.fft-spectrum", "analysis.space-time-fft"];
    case "fmr_spectrum":
    case "fmr_field_map":
      return [
        "analysis.fft-spectrum",
        "analysis.resonance",
        "analysis.linewidth-damping",
        "analysis.comparison",
        "analysis.runs",
      ];
    case "folder_sweep_map":
      return [
        "analysis.sweep-map",
        "analysis.resonance",
        "analysis.dispersion",
        "analysis.comparison",
        "analysis.runs",
      ];
    case "folder_overlay_bundle":
      return [
        "analysis.comparison",
        "analysis.sweep-map",
        "analysis.resonance",
        "analysis.hysteresis",
        "analysis.time-traces",
        "analysis.dispersion",
        "analysis.runs",
      ];
    case "eigen_spectrum":
      return [
        "analysis.eigensolve",
        "analysis.mode-overlap",
        "analysis.topological-modes",
        "analysis.comparison",
        "analysis.dispersion",
        "analysis.resonance",
        "analysis.runs",
      ];
    case "parametric_cube":
      return ["analysis.eigensolve", "analysis.dispersion", "analysis.runs"];
    case "hysteresis_loop":
    case "saved_scalar_trace":
      return [
        "analysis.hysteresis",
        "analysis.time-traces",
        "analysis.comparison",
        "analysis.runs",
      ];
    case "time_trajectory":
    case "stft_spectrogram":
    case "core_trajectory":
      return [
        "analysis.fft-spectrum",
        "analysis.space-time-fft",
        "analysis.stft",
        "analysis.core-tracking",
        "analysis.time-traces",
        "analysis.runs",
      ];
  }
}

/**
 * Estimates in-memory byte footprint of arbitrary derived payloads
 * (typed arrays, ArrayBuffers, numeric arrays, and nested DTO objects).
 */
export function estimatePayloadBytes(payload: unknown): number {
  const seen = new WeakSet<object>();

  function measure(value: unknown, depth: number): number {
    if (value == null) return 0;
    if (typeof value === "number" || typeof value === "boolean") return 8;
    if (typeof value === "string") return value.length * 2;
    if (value instanceof ArrayBuffer) return value.byteLength;
    if (ArrayBuffer.isView(value)) return value.byteLength;
    if (typeof value !== "object" || depth > 8) return 16;
    if (seen.has(value)) return 0;
    seen.add(value);

    if (Array.isArray(value)) {
      if (value.length === 0) return 16;
      const first = value[0];
      if (typeof first === "number") {
        return value.length * 8;
      }
      let total = 16;
      for (let i = 0; i < value.length; i++) {
        total += measure(value[i], depth + 1);
      }
      return total;
    }

    let total = 32;
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      total += k.length * 2 + measure(v, depth + 1);
    }
    return total;
  }

  return Math.max(1, measure(payload, 0));
}

interface CacheEntry {
  readonly value: unknown;
  readonly byteSize: number;
  readonly expiresAtMs: number | null;
  activeLeases: number;
}

/**
 * Byte-budgeted LRU cache storing heavy numeric arrays/heatmaps/FMVP payloads
 * outside React state and `localStorage`, supporting explicit lease expiry and
 * cleanup when analysis views are hidden (Spec 36 §2 & §8).
 */
export class DerivedPayloadCache {
  private maxBytes: number;
  private usedBytes = 0;
  private readonly entries = new Map<string, CacheEntry>();

  constructor(maxBytes = DEFAULT_DERIVED_PAYLOAD_CACHE_MAX_BYTES) {
    this.maxBytes = Math.max(0, Math.floor(maxBytes));
  }

  private isExpired(entry: CacheEntry, nowMs: number): boolean {
    return entry.expiresAtMs !== null && nowMs >= entry.expiresAtMs;
  }

  put<T>(
    leaseId: string,
    payload: T,
    explicitByteSize?: number,
    options: DerivedPayloadPutOptions = {},
  ): DerivedPayloadPutResult {
    const now = options.nowMs ?? Date.now();
    const ttlMs =
      options.ttlMs !== undefined && Number.isFinite(options.ttlMs) && options.ttlMs > 0
        ? Math.floor(options.ttlMs)
        : null;
    const expiresAtMs = ttlMs !== null ? now + ttlMs : null;

    const byteSize = Math.max(
      1,
      Math.floor(explicitByteSize ?? estimatePayloadBytes(payload)),
    );
    const evictedLeaseIds: string[] = [...this.pruneExpired(now)];

    // Reject entries exceeding maxBytes BEFORE touching any unrelated cached entries.
    if (byteSize > this.maxBytes) {
      const existingSameKey = this.entries.get(leaseId);
      if (existingSameKey) {
        this.usedBytes = Math.max(0, this.usedBytes - existingSameKey.byteSize);
        this.entries.delete(leaseId);
        evictedLeaseIds.push(leaseId);
      }
      return { leaseId, byteSize, stored: false, evictedLeaseIds, expiresAtMs };
    }

    const existing = this.entries.get(leaseId);
    const preservedLeaseCount = existing?.activeLeases ?? 0;
    if (existing) {
      this.usedBytes = Math.max(0, this.usedBytes - existing.byteSize);
      this.entries.delete(leaseId);
    }

    while (this.usedBytes + byteSize > this.maxBytes && this.entries.size > 0) {
      const oldest = this.entries.entries().next().value as [string, CacheEntry] | undefined;
      if (!oldest) break;
      this.entries.delete(oldest[0]);
      this.usedBytes = Math.max(0, this.usedBytes - oldest[1].byteSize);
      evictedLeaseIds.push(oldest[0]);
    }

    this.entries.set(leaseId, {
      value: payload,
      byteSize,
      expiresAtMs,
      activeLeases: preservedLeaseCount,
    });
    this.usedBytes += byteSize;
    return { leaseId, byteSize, stored: true, evictedLeaseIds, expiresAtMs };
  }

  get<T = unknown>(leaseId: string, nowMs = Date.now()): T | undefined {
    const entry = this.entries.get(leaseId);
    if (!entry) return undefined;
    if (this.isExpired(entry, nowMs)) {
      this.entries.delete(leaseId);
      this.usedBytes = Math.max(0, this.usedBytes - entry.byteSize);
      return undefined;
    }
    // Refresh LRU recency by reinserting at tail
    this.entries.delete(leaseId);
    this.entries.set(leaseId, entry);
    return entry.value as T;
  }

  has(leaseId: string, nowMs = Date.now()): boolean {
    const entry = this.entries.get(leaseId);
    if (!entry) return false;
    if (this.isExpired(entry, nowMs)) {
      this.entries.delete(leaseId);
      this.usedBytes = Math.max(0, this.usedBytes - entry.byteSize);
      return false;
    }
    return true;
  }

  acquireLease(leaseId: string, nowMs = Date.now()): boolean {
    const entry = this.entries.get(leaseId);
    if (!entry) return false;
    if (this.isExpired(entry, nowMs)) {
      this.entries.delete(leaseId);
      this.usedBytes = Math.max(0, this.usedBytes - entry.byteSize);
      return false;
    }
    entry.activeLeases += 1;
    return true;
  }

  releaseLease(
    leaseId: string,
    options: { readonly evictWhenUnused?: boolean } = {},
  ): boolean {
    const entry = this.entries.get(leaseId);
    if (!entry) return false;
    entry.activeLeases = Math.max(0, entry.activeLeases - 1);
    if (options.evictWhenUnused && entry.activeLeases === 0) {
      this.entries.delete(leaseId);
      this.usedBytes = Math.max(0, this.usedBytes - entry.byteSize);
      return true;
    }
    return false;
  }

  pruneExpired(nowMs = Date.now()): readonly string[] {
    const evicted: string[] = [];
    for (const [leaseId, entry] of Array.from(this.entries.entries())) {
      if (this.isExpired(entry, nowMs)) {
        this.entries.delete(leaseId);
        this.usedBytes = Math.max(0, this.usedBytes - entry.byteSize);
        evicted.push(leaseId);
      }
    }
    return evicted;
  }

  evict(leaseId: string): boolean {
    const entry = this.entries.get(leaseId);
    if (!entry) return false;
    this.entries.delete(leaseId);
    this.usedBytes = Math.max(0, this.usedBytes - entry.byteSize);
    return true;
  }

  evictAll(): void {
    this.entries.clear();
    this.usedBytes = 0;
  }

  dispose(): void {
    this.evictAll();
  }

  setMaxBytes(maxBytes: number): readonly string[] {
    this.maxBytes = Math.max(0, Math.floor(maxBytes));
    const evicted: string[] = [];
    while (this.usedBytes > this.maxBytes && this.entries.size > 0) {
      const oldest = this.entries.entries().next().value as [string, CacheEntry] | undefined;
      if (!oldest) break;
      this.entries.delete(oldest[0]);
      this.usedBytes = Math.max(0, this.usedBytes - oldest[1].byteSize);
      evicted.push(oldest[0]);
    }
    return evicted;
  }

  stats(nowMs = Date.now()): DerivedPayloadCacheStats {
    this.pruneExpired(nowMs);
    return {
      entryCount: this.entries.size,
      usedBytes: this.usedBytes,
      maxBytes: this.maxBytes,
    };
  }
}

type RegistryListener = () => void;

/**
 * Chaining registry connecting outputs from Analyze instances and analytical
 * models (`fft_spectrum`, `dsf_3d`, `folder_sweep_map`, `comparison`, etc.) to
 * downstream consumers.
 *
 * Metadata identities (including multi-parent provenance and output revisions)
 * are stored independently of the byte-budgeted LRU/TTL `DerivedPayloadCache`,
 * so payload eviction or lease expiry NEVER mutates active identities or triggers
 * silent recomputation (Spec 36 §8).
 */
export class DerivedDatasetRegistry {
  private readonly datasets = new Map<string, DerivedDataset>();
  private readonly payloadCache: DerivedPayloadCache;
  private readonly listeners = new Set<RegistryListener>();
  private revision = 0;

  constructor(options: DerivedDatasetRegistryOptions = {}) {
    this.payloadCache = new DerivedPayloadCache(
      options.maxPayloadBytes ?? DEFAULT_DERIVED_PAYLOAD_CACHE_MAX_BYTES,
    );
  }

  register<TPayload = unknown>(input: RegisterDerivedDatasetInput<TPayload>): DerivedDataset {
    const id = input.id ?? `derived:${input.cacheKey}`;
    const payloadLeaseId = input.payloadLeaseId ?? `lease:${input.cacheKey}`;
    const compatibleModules =
      input.compatibleModules && input.compatibleModules.length > 0
        ? [...input.compatibleModules]
        : [...compatibleModulesForDatasetKind(input.datasetKind)];

    const parentInputs: readonly DerivedDatasetParentRef[] =
      input.parentInputs && input.parentInputs.length > 0
        ? input.parentInputs.map((ref) => ({ ...ref }))
        : input.parentSourceId.trim().length > 0
          ? [
              {
                kind: "source_dataset",
                id: input.parentSourceId,
                revision: input.cacheKey,
                role: "primary",
              },
            ]
          : [];

    const outputRevision =
      input.outputRevision !== undefined && Number.isInteger(input.outputRevision) && input.outputRevision >= 1
        ? input.outputRevision
        : 1;

    const record: DerivedDataset = {
      id,
      ...(input.ownerKey ? { ownerKey: input.ownerKey } : {}),
      cacheKey: input.cacheKey,
      label: input.label,
      parentSourceId: input.parentSourceId,
      parentSourceKind: input.parentSourceKind,
      ...(input.producerInstanceId ? { producerInstanceId: input.producerInstanceId } : {}),
      ...(input.outputId ? { outputId: input.outputId } : {}),
      outputRevision,
      parentInputs,
      datasetKind: input.datasetKind,
      compatibleModules,
      recipe: input.recipe,
      hasSpatialModeSlice: input.hasSpatialModeSlice === true,
      ...(input.persistedArtifactPath
        ? { persistedArtifactPath: input.persistedArtifactPath }
        : {}),
      ...(input.persistedArtifactIntegrity
        ? { persistedArtifactIntegrity: { ...input.persistedArtifactIntegrity } }
        : {}),
      createdAtIso: input.createdAtIso ?? new Date().toISOString(),
      ...(input.isSynthetic ? { isSynthetic: true } : {}),
      payloadLeaseId,
    };

    // Keep most-recently-registered ordering deterministic
    if (this.datasets.has(id)) {
      this.datasets.delete(id);
    }
    this.datasets.set(id, record);

    if (input.payload !== undefined) {
      this.payloadCache.put(payloadLeaseId, input.payload, input.payloadByteSize, {
        ...(input.leaseTtlMs !== undefined ? { ttlMs: input.leaseTtlMs } : {}),
        ...(input.nowMs !== undefined ? { nowMs: input.nowMs } : {}),
      });
    }

    this.notify();
    return record;
  }

  private matchesOwner(dataset: DerivedDataset, ownerKey?: string): boolean {
    if (ownerKey === undefined) return true;
    if (dataset.ownerKey === undefined) return true;
    return dataset.ownerKey === ownerKey;
  }

  get(id: string, ownerKey?: string): DerivedDataset | null {
    const dataset = this.datasets.get(id) ?? null;
    if (!dataset) return null;
    return this.matchesOwner(dataset, ownerKey) ? dataset : null;
  }

  listAll(ownerKey?: string): readonly DerivedDataset[] {
    if (ownerKey === undefined) {
      return Array.from(this.datasets.values());
    }
    return Array.from(this.datasets.values()).filter((d) => this.matchesOwner(d, ownerKey));
  }

  listForSource(sourceId: string, ownerKey?: string): readonly DerivedDataset[] {
    const results: DerivedDataset[] = [];
    for (const dataset of this.datasets.values()) {
      const matchesPrimary = dataset.parentSourceId === sourceId;
      const matchesMultiParent =
        dataset.parentInputs?.some(
          (parent) => parent.kind === "source_dataset" && parent.id === sourceId,
        ) ?? false;
      if (!matchesPrimary && !matchesMultiParent) continue;
      if (!this.matchesOwner(dataset, ownerKey)) {
        continue;
      }
      results.push(dataset);
    }
    return results;
  }

  listForProducer(producerInstanceId: string, ownerKey?: string): readonly DerivedDataset[] {
    const results: DerivedDataset[] = [];
    for (const dataset of this.datasets.values()) {
      if (dataset.producerInstanceId !== producerInstanceId) continue;
      if (!this.matchesOwner(dataset, ownerKey)) continue;
      results.push(dataset);
    }
    return results;
  }

  getLatestForProducer(
    producerInstanceId: string,
    outputId?: string,
    ownerKey?: string,
  ): DerivedDataset | null {
    let latest: DerivedDataset | null = null;
    for (const dataset of this.datasets.values()) {
      if (dataset.producerInstanceId !== producerInstanceId) continue;
      if (outputId !== undefined && dataset.outputId !== outputId) continue;
      if (!this.matchesOwner(dataset, ownerKey)) continue;
      if (
        !latest ||
        (dataset.outputRevision ?? 1) >= (latest.outputRevision ?? 1)
      ) {
        latest = dataset;
      }
    }
    return latest;
  }

  getByOutputRevision(
    producerInstanceId: string,
    outputId: string,
    outputRevision: number,
    ownerKey?: string,
  ): DerivedDataset | null {
    for (const dataset of this.datasets.values()) {
      if (
        dataset.producerInstanceId === producerInstanceId &&
        dataset.outputId === outputId &&
        (dataset.outputRevision ?? 1) === outputRevision &&
        this.matchesOwner(dataset, ownerKey)
      ) {
        return dataset;
      }
    }
    return null;
  }

  listConsumersOfParent(parentId: string, ownerKey?: string): readonly DerivedDataset[] {
    const results: DerivedDataset[] = [];
    for (const dataset of this.datasets.values()) {
      if (!this.matchesOwner(dataset, ownerKey)) continue;
      const matches =
        dataset.parentSourceId === parentId ||
        (dataset.parentInputs?.some((parent) => parent.id === parentId) ?? false);
      if (matches) {
        results.push(dataset);
      }
    }
    return results;
  }

  listForOwner(ownerKey: string): readonly DerivedDataset[] {
    const results: DerivedDataset[] = [];
    for (const dataset of this.datasets.values()) {
      if (this.matchesOwner(dataset, ownerKey)) {
        results.push(dataset);
      }
    }
    return results;
  }

  listForModule(
    moduleId: AnalyzeModuleId,
    sourceId?: string,
    ownerKey?: string,
  ): readonly DerivedDataset[] {
    const results: DerivedDataset[] = [];
    for (const dataset of this.datasets.values()) {
      if (sourceId !== undefined) {
        const matchesSource =
          dataset.parentSourceId === sourceId ||
          (dataset.parentInputs?.some(
            (parent) => parent.kind === "source_dataset" && parent.id === sourceId,
          ) ?? false);
        if (!matchesSource) continue;
      }
      if (!this.matchesOwner(dataset, ownerKey)) {
        continue;
      }
      if (dataset.compatibleModules.includes(moduleId)) {
        results.push(dataset);
      }
    }
    return results;
  }

  /**
   * Reports whether a dataset's numeric payload is currently resident in memory,
   * recoverable from a persisted artifact, or evicted/expired and unavailable.
   */
  getAvailability(
    datasetId: string,
    ownerKey?: string,
    nowMs = Date.now(),
  ): DerivedDatasetAvailability {
    const dataset = this.get(datasetId, ownerKey);
    if (!dataset) return "missing";
    if (this.payloadCache.has(dataset.payloadLeaseId, nowMs)) {
      return "in-cache";
    }
    if (dataset.persistedArtifactPath || dataset.persistedArtifactIntegrity?.path) {
      return "persisted-artifact";
    }
    return "evicted-unavailable";
  }

  getPayload<T = unknown>(leaseId: string, nowMs = Date.now()): T | undefined {
    return this.payloadCache.get<T>(leaseId, nowMs);
  }

  getPayloadForDataset<T = unknown>(
    datasetId: string,
    ownerKey?: string,
    nowMs = Date.now(),
  ): T | undefined {
    const dataset = this.get(datasetId, ownerKey);
    if (!dataset) return undefined;
    return this.payloadCache.get<T>(dataset.payloadLeaseId, nowMs);
  }

  hasPayload(leaseId: string, nowMs = Date.now()): boolean {
    return this.payloadCache.has(leaseId, nowMs);
  }

  putPayload<T>(
    leaseId: string,
    payload: T,
    explicitByteSize?: number,
    options?: DerivedPayloadPutOptions,
  ): DerivedPayloadPutResult {
    return this.payloadCache.put(leaseId, payload, explicitByteSize, options);
  }

  acquirePayloadLease(leaseId: string, nowMs = Date.now()): boolean {
    return this.payloadCache.acquireLease(leaseId, nowMs);
  }

  releasePayloadLease(
    leaseId: string,
    options: { readonly evictWhenUnused?: boolean } = {},
  ): boolean {
    const evicted = this.payloadCache.releaseLease(leaseId, options);
    if (evicted) {
      this.notify();
    }
    return evicted;
  }

  pruneExpiredPayloads(nowMs = Date.now()): readonly string[] {
    const evicted = this.payloadCache.pruneExpired(nowMs);
    if (evicted.length > 0) {
      this.notify();
    }
    return evicted;
  }

  remove(id: string): boolean {
    const existing = this.datasets.get(id);
    if (!existing) return false;
    this.datasets.delete(id);
    this.payloadCache.evict(existing.payloadLeaseId);
    this.notify();
    return true;
  }

  /**
   * Evicts all cached numeric payloads from the LRU cache while preserving
   * active `DerivedDataset` metadata identities.
   */
  evictAll(): void {
    this.payloadCache.evictAll();
    this.notify();
  }

  /**
   * Prunes stale session-owned derived datasets on session or generation transition
   * (`A -> B` or `A@1 -> A@2`) while keeping explicitly unowned saved-simulation records.
   */
  pruneForSessionTransition(nextOwnerKey?: string): number {
    let removed = 0;
    for (const [id, dataset] of Array.from(this.datasets.entries())) {
      const ownerMismatched =
        dataset.ownerKey !== undefined &&
        (nextOwnerKey === undefined || dataset.ownerKey !== nextOwnerKey);
      const isStaleActiveStudy =
        dataset.parentSourceKind === "active-study" &&
        (dataset.ownerKey === undefined || dataset.ownerKey !== nextOwnerKey);
      if (ownerMismatched || isStaleActiveStudy) {
        this.datasets.delete(id);
        this.payloadCache.evict(dataset.payloadLeaseId);
        removed += 1;
      }
    }
    if (removed > 0) {
      this.notify();
    }
    return removed;
  }

  /** Clears both cached payloads and dataset metadata entries. */
  clear(): void {
    this.payloadCache.evictAll();
    this.datasets.clear();
    this.notify();
  }

  /** Safe teardown releasing all payload references and listeners. */
  dispose(): void {
    this.payloadCache.dispose();
    this.datasets.clear();
    this.listeners.clear();
  }

  setMaxPayloadBytes(maxBytes: number): readonly string[] {
    return this.payloadCache.setMaxBytes(maxBytes);
  }

  cacheStats(nowMs = Date.now()): DerivedPayloadCacheStats {
    return this.payloadCache.stats(nowMs);
  }

  getRevision(): number {
    return this.revision;
  }

  subscribe(listener: RegistryListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private notify(): void {
    this.revision += 1;
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export function createDerivedDatasetRegistry(
  options?: DerivedDatasetRegistryOptions,
): DerivedDatasetRegistry {
  return new DerivedDatasetRegistry(options);
}

export const derivedDatasetRegistry = new DerivedDatasetRegistry();
