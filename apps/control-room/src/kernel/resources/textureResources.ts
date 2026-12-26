"use client";

import { useCallback, useEffect, useMemo, useSyncExternalStore } from "react";

import {
  ANALYSIS_TEXTURES_RESULT_EVENTS_PATH,
  ANALYSIS_TEXTURES_RESULT_PATH,
  ANALYSIS_TEXTURES_RESULT_TRACKS_PATH,
  SESSION_TEXTURES_FRAME_PATH,
  SESSION_TEXTURES_STATUS_PATH,
} from "../api/apiPaths";
import type {
  TextureEventPageResourceV2,
  TextureLiveFrameResourceV2,
  TextureLiveStatusResourceV2,
  TextureResultManifestResourceV2,
  TextureTrackPageQueryV2,
  TextureTrackPageResourceV2,
  TextureTrackSampleWireV2,
} from "../api/apiTypes";
import { ControlRoomApiError } from "../api/ControlRoomApi";
import type { CommandContribution } from "../commands/commandTypes";
import { useKernel } from "../KernelContext";
import {
  buildTextureOverlayModel,
  type TextureOverlayModel,
  type TextureOverlaySpec,
  type TextureTrackSampleInput,
} from "@/shared/domain/analysis/textureOverlay";

import { useSessionScopedResourceKey } from "./useSessionScopedResourceKey";
import { useResource } from "./useResource";

export const TOGGLE_LIVE_TEXTURE_TRACKS_COMMAND_ID =
  "magnetic-textures.toggle-live-tracks" as const;

export interface LiveTextureTracksPresentationState {
  readonly visible: boolean;
  readonly maxTrailSamples: number;
  readonly showLabels: boolean;
  readonly showVelocityVectors: boolean;
  readonly showUncertainty: boolean;
  readonly showContours: boolean;
  readonly selectedTrackIds: readonly string[];
  readonly focusedTrackId: string | null;
}

const DEFAULT_LIVE_TEXTURE_TRACKS_PRESENTATION: LiveTextureTracksPresentationState = {
  visible: false,
  maxTrailSamples: 48,
  showLabels: true,
  showVelocityVectors: true,
  showUncertainty: false,
  showContours: true,
  selectedTrackIds: [],
  focusedTrackId: null,
};

export class LiveTextureTracksStore {
  private state: LiveTextureTracksPresentationState = {
    ...DEFAULT_LIVE_TEXTURE_TRACKS_PRESENTATION,
  };
  private readonly listeners = new Set<() => void>();

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  readonly getSnapshot = (): LiveTextureTracksPresentationState => this.state;

  readonly getServerSnapshot = (): LiveTextureTracksPresentationState =>
    DEFAULT_LIVE_TEXTURE_TRACKS_PRESENTATION;

  toggleVisible(nextVisible?: boolean): boolean {
    const visible = nextVisible ?? !this.state.visible;
    if (visible === this.state.visible) return visible;
    this.state = { ...this.state, visible };
    this.notify();
    return visible;
  }

  patch(patch: Partial<LiveTextureTracksPresentationState>): void {
    this.state = { ...this.state, ...patch };
    this.notify();
  }

  selectTrack(trackId: string | null, additive = false): void {
    if (!trackId) {
      if (this.state.selectedTrackIds.length === 0 && this.state.focusedTrackId === null) {
        return;
      }
      this.state = { ...this.state, selectedTrackIds: [], focusedTrackId: null };
      this.notify();
      return;
    }
    const nextSelected = additive
      ? this.state.selectedTrackIds.includes(trackId)
        ? this.state.selectedTrackIds.filter((id) => id !== trackId)
        : [...this.state.selectedTrackIds, trackId]
      : [trackId];
    this.state = {
      ...this.state,
      selectedTrackIds: nextSelected,
      focusedTrackId: nextSelected.includes(trackId) ? trackId : (nextSelected[0] ?? null),
    };
    this.notify();
  }

  reset(): void {
    this.state = { ...DEFAULT_LIVE_TEXTURE_TRACKS_PRESENTATION };
    this.notify();
  }

  private notify(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export const liveTextureTracksStore = new LiveTextureTracksStore();

export function useLiveTextureTracksPresentation(
  store: LiveTextureTracksStore = liveTextureTracksStore,
): LiveTextureTracksPresentationState {
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getServerSnapshot);
}

export function createToggleLiveTextureTracksCommand(
  store: LiveTextureTracksStore = liveTextureTracksStore,
): CommandContribution {
  return {
    id: TOGGLE_LIVE_TEXTURE_TRACKS_COMMAND_ID,
    title: "Show texture tracks",
    shortTitle: "Texture tracks",
    group: "magnetic-textures",
    category: "Viewport",
    scope: "viewport",
    isActive: () => store.getSnapshot().visible,
    run: () => {
      store.toggleVisible();
      return { status: "completed" };
    },
  };
}

export const TOGGLE_LIVE_TEXTURE_TRACKS_COMMAND: CommandContribution =
  createToggleLiveTextureTracksCommand(liveTextureTracksStore);

export interface TextureLiveStreamSnapshot {
  readonly sessionScopeKey: string | null;
  readonly connectionState: "connected" | "disconnected" | "recovering";
  readonly highestStatusRevision: number;
  readonly highestFrameRevisionByMonitor: Readonly<Record<string, number>>;
  readonly status: TextureLiveStatusResourceV2 | null;
  readonly framesByMonitor: Readonly<Record<string, TextureLiveFrameResourceV2>>;
  /** Bounded rolling causal sample history per monitor & track for live viewport trails. */
  readonly historyByMonitor: Readonly<
    Record<string, Readonly<Record<string, readonly TextureTrackSampleWireV2[]>>>
  >;
  readonly rejectedStaleCount: number;
  readonly duplicateIgnoredCount: number;
}

const EMPTY_STREAM_SNAPSHOT: TextureLiveStreamSnapshot = {
  sessionScopeKey: null,
  connectionState: "connected",
  highestStatusRevision: -1,
  highestFrameRevisionByMonitor: {},
  status: null,
  framesByMonitor: {},
  historyByMonitor: {},
  rejectedStaleCount: 0,
  duplicateIgnoredCount: 0,
};

export interface TextureHttpRecoveryDeps {
  readonly fetchStatus: (options: {
    readonly sessionScopeKey?: string;
    readonly signal?: AbortSignal;
  }) => Promise<TextureLiveStatusResourceV2 | null>;
  readonly fetchFrame: (
    monitorId: string,
    frameId: string,
    options: {
      readonly sessionScopeKey?: string;
      readonly signal?: AbortSignal;
    },
  ) => Promise<TextureLiveFrameResourceV2 | null>;
}

/**
 * Deterministic monotonic-revision and session-scope coordinator for live Magnetic Textures
 * (plan Tasks 06-07):
 *   - Rejects out-of-order responses (`revision < highestAcceptedRevision`)
 *   - Deduplicates repeated revisions without mutating state identity
 *   - Rejects foreign `sessionScopeKey` / `sessionId` / `ownershipEpoch` payloads
 *   - Atomically clears live overlay history on session switch
 *   - Recovers authoritative current snapshot over HTTP upon WebSocket reconnect
 */
export class TextureLiveStreamCoordinator {
  private state: TextureLiveStreamSnapshot = EMPTY_STREAM_SNAPSHOT;
  private readonly listeners = new Set<() => void>();
  private readonly maxHistoryPerTrack: number;
  private activeEpochToken = 0;

  constructor(options: { readonly maxHistoryPerTrack?: number } = {}) {
    this.maxHistoryPerTrack = Math.max(8, options.maxHistoryPerTrack ?? 256);
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  readonly getSnapshot = (): TextureLiveStreamSnapshot => this.state;

  onSessionSwitch(nextSessionScopeKey: string | null): void {
    const normalized = nextSessionScopeKey?.trim() || null;
    if (this.state.sessionScopeKey === normalized) return;
    this.activeEpochToken += 1;
    this.state = {
      ...EMPTY_STREAM_SNAPSHOT,
      sessionScopeKey: normalized,
    };
    this.notify();
  }

  onDisconnected(): void {
    if (this.state.connectionState === "disconnected") return;
    this.state = {
      ...this.state,
      connectionState: "disconnected",
    };
    this.notify();
  }

  acceptStatus(
    incoming: TextureLiveStatusResourceV2,
    responseScopeKey: string | null,
  ): "accepted" | "duplicate" | "rejected_stale" | "rejected_owner" {
    const normalizedScope = responseScopeKey?.trim() || null;
    if (normalizedScope !== this.state.sessionScopeKey) {
      this.state = {
        ...this.state,
        rejectedStaleCount: this.state.rejectedStaleCount + 1,
      };
      this.notify();
      return "rejected_owner";
    }

    if (
      this.state.status?.ownership_epoch != null &&
      incoming.ownership_epoch != null &&
      String(this.state.status.ownership_epoch) !== String(incoming.ownership_epoch)
    ) {
      // Ownership epoch changed under same scope: reset history before adopting
      this.state = {
        ...EMPTY_STREAM_SNAPSHOT,
        sessionScopeKey: normalizedScope,
        highestStatusRevision: incoming.revision,
        status: incoming,
      };
      this.notify();
      return "accepted";
    }

    if (incoming.revision < this.state.highestStatusRevision) {
      this.state = {
        ...this.state,
        rejectedStaleCount: this.state.rejectedStaleCount + 1,
      };
      this.notify();
      return "rejected_stale";
    }

    if (incoming.revision === this.state.highestStatusRevision && this.state.status !== null) {
      this.state = {
        ...this.state,
        duplicateIgnoredCount: this.state.duplicateIgnoredCount + 1,
      };
      return "duplicate";
    }

    this.state = {
      ...this.state,
      connectionState: "connected",
      highestStatusRevision: incoming.revision,
      status: incoming,
    };
    this.notify();
    return "accepted";
  }

  acceptFrame(
    incoming: TextureLiveFrameResourceV2,
    responseScopeKey: string | null,
  ): "accepted" | "duplicate" | "rejected_stale" | "rejected_owner" {
    const normalizedScope = responseScopeKey?.trim() || null;
    if (normalizedScope !== this.state.sessionScopeKey) {
      this.state = {
        ...this.state,
        rejectedStaleCount: this.state.rejectedStaleCount + 1,
      };
      this.notify();
      return "rejected_owner";
    }

    const prevRev = this.state.highestFrameRevisionByMonitor[incoming.monitor_id] ?? -1;
    if (incoming.revision < prevRev) {
      this.state = {
        ...this.state,
        rejectedStaleCount: this.state.rejectedStaleCount + 1,
      };
      this.notify();
      return "rejected_stale";
    }
    if (incoming.revision === prevRev && this.state.framesByMonitor[incoming.monitor_id]) {
      this.state = {
        ...this.state,
        duplicateIgnoredCount: this.state.duplicateIgnoredCount + 1,
      };
      return "duplicate";
    }

    const prevMonitorHistory = this.state.historyByMonitor[incoming.monitor_id] ?? {};
    const nextMonitorHistory: Record<string, readonly TextureTrackSampleWireV2[]> = {
      ...prevMonitorHistory,
    };

    for (const sample of incoming.track_samples) {
      const existing = nextMonitorHistory[sample.track_id] ?? [];
      const last = existing[existing.length - 1];
      let updated: TextureTrackSampleWireV2[];
      if (last && (last.frame_id === sample.frame_id || last.time_s === sample.time_s)) {
        updated = [...existing.slice(0, -1), sample];
      } else if (!last || sample.time_s > last.time_s) {
        updated = [...existing, sample];
      } else {
        updated = [...existing, sample].sort((a, b) => a.time_s - b.time_s);
      }
      if (updated.length > this.maxHistoryPerTrack) {
        updated = updated.slice(updated.length - this.maxHistoryPerTrack);
      }
      nextMonitorHistory[sample.track_id] = updated;
    }

    this.state = {
      ...this.state,
      connectionState: "connected",
      highestFrameRevisionByMonitor: {
        ...this.state.highestFrameRevisionByMonitor,
        [incoming.monitor_id]: incoming.revision,
      },
      framesByMonitor: {
        ...this.state.framesByMonitor,
        [incoming.monitor_id]: incoming,
      },
      historyByMonitor: {
        ...this.state.historyByMonitor,
        [incoming.monitor_id]: nextMonitorHistory,
      },
    };
    this.notify();
    return "accepted";
  }

  /**
   * Executes authoritative HTTP snapshot recovery after a WebSocket reconnect,
   * guarded by both `sessionScopeKey` and `activeEpochToken` so late responses
   * from a superseded session never apply.
   */
  async recoverSnapshotViaHttp(
    deps: TextureHttpRecoveryDeps,
    signal?: AbortSignal,
  ): Promise<boolean> {
    const scopeKey = this.state.sessionScopeKey;
    const epochAtStart = this.activeEpochToken;
    this.state = { ...this.state, connectionState: "recovering" };
    this.notify();

    const status = await deps.fetchStatus({
      sessionScopeKey: scopeKey ?? undefined,
      signal,
    });
    if (
      signal?.aborted ||
      this.activeEpochToken !== epochAtStart ||
      this.state.sessionScopeKey !== scopeKey
    ) {
      return false;
    }
    if (!status) {
      this.state = { ...this.state, connectionState: "connected" };
      this.notify();
      return true;
    }

    const statusOutcome = this.acceptStatus(status, scopeKey);
    if (statusOutcome === "rejected_owner") return false;

    for (const monitor of status.monitors) {
      if (!monitor.latest_frame_id) continue;
      const frame = await deps.fetchFrame(monitor.monitor_id, monitor.latest_frame_id, {
        sessionScopeKey: scopeKey ?? undefined,
        signal,
      });
      if (
        signal?.aborted ||
        this.activeEpochToken !== epochAtStart ||
        this.state.sessionScopeKey !== scopeKey
      ) {
        return false;
      }
      if (frame) {
        this.acceptFrame(frame, scopeKey);
      }
    }

    return true;
  }

  reset(): void {
    this.activeEpochToken += 1;
    this.state = EMPTY_STREAM_SNAPSHOT;
    this.notify();
  }

  private notify(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export const sharedTextureLiveStreamCoordinator = new TextureLiveStreamCoordinator();

function ignoreNotFound<T>(error: unknown): T | null {
  if (error instanceof ControlRoomApiError && error.status === 404) return null;
  throw error;
}

export function textureLiveFrameResourceKey(monitorId: string, frameId: string): string {
  return SESSION_TEXTURES_FRAME_PATH.replace("{monitor_id}", encodeURIComponent(monitorId)).replace(
    "{frame_id}",
    encodeURIComponent(frameId),
  );
}

export function textureResultResourceKey(resultId: string): string {
  return ANALYSIS_TEXTURES_RESULT_PATH.replace("{result_id}", encodeURIComponent(resultId));
}

export function textureTracksResourceKey(
  resultId: string,
  query: TextureTrackPageQueryV2 = {},
): string {
  const base = ANALYSIS_TEXTURES_RESULT_TRACKS_PATH.replace(
    "{result_id}",
    encodeURIComponent(resultId),
  );
  const params = new URLSearchParams();
  for (const [k, v] of Object.entries(query).sort(([a], [b]) => a.localeCompare(b))) {
    if (v !== undefined) params.set(k, String(v));
  }
  const qs = params.toString();
  return qs ? `${base}?${qs}` : base;
}

export function textureEventsResourceKey(resultId: string): string {
  return ANALYSIS_TEXTURES_RESULT_EVENTS_PATH.replace("{result_id}", encodeURIComponent(resultId));
}

export function useTextureLiveStatusResource(options: { readonly enabled?: boolean } = {}) {
  const { api } = useKernel();
  const { resourceKey: scopedKey, sessionIdentity } = useSessionScopedResourceKey(
    SESSION_TEXTURES_STATUS_PATH,
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      api.analysis.textures
        .liveStatus({ sessionScopeKey, signal })
        .catch(ignoreNotFound<TextureLiveStatusResourceV2>),
    [api],
  );

  return useResource<TextureLiveStatusResourceV2 | null>({
    abortStaleInflight: true,
    enabled: options.enabled !== false && sessionIdentity !== null,
    load,
    resolveRevision: (data) => (data ? String(data.revision) : null),
    resourceKey: scopedKey,
  });
}

export function useTextureLiveFrameResource(
  monitorId: string | null | undefined,
  frameId: string | null | undefined,
  options: { readonly enabled?: boolean } = {},
) {
  const { api } = useKernel();
  const baseKey =
    monitorId && frameId
      ? textureLiveFrameResourceKey(monitorId, frameId)
      : `${SESSION_TEXTURES_FRAME_PATH}:none`;
  const { resourceKey: scopedKey, sessionIdentity } = useSessionScopedResourceKey(baseKey);
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) =>
      monitorId && frameId
        ? api.analysis.textures
            .liveFrame(monitorId, frameId, { sessionScopeKey, signal })
            .catch(ignoreNotFound<TextureLiveFrameResourceV2>)
        : Promise.resolve(null),
    [api, frameId, monitorId],
  );

  return useResource<TextureLiveFrameResourceV2 | null>({
    abortStaleInflight: true,
    enabled: Boolean(monitorId && frameId) && options.enabled !== false && sessionIdentity !== null,
    load,
    resolveRevision: (data) => (data ? String(data.revision) : null),
    resourceKey: scopedKey,
  });
}

export function useTextureResultResource(
  resultId: string | null | undefined,
  options: { readonly enabled?: boolean } = {},
) {
  const { api } = useKernel();
  const resourceKey = resultId
    ? textureResultResourceKey(resultId)
    : `${ANALYSIS_TEXTURES_RESULT_PATH}:none`;
  const load = useCallback(
    ({ signal }: { signal: AbortSignal }) =>
      resultId
        ? api.analysis.textures
            .result(resultId, { signal })
            .catch(ignoreNotFound<TextureResultManifestResourceV2>)
        : Promise.resolve(null),
    [api, resultId],
  );

  return useResource<TextureResultManifestResourceV2 | null>({
    enabled: Boolean(resultId) && options.enabled !== false,
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useTextureTracksResource(
  resultId: string | null | undefined,
  query: TextureTrackPageQueryV2 = {},
  options: { readonly enabled?: boolean } = {},
) {
  const { api } = useKernel();
  const queryKey = JSON.stringify(query);
  const stableQuery = useMemo(() => JSON.parse(queryKey) as TextureTrackPageQueryV2, [queryKey]);
  const resourceKey = resultId
    ? textureTracksResourceKey(resultId, stableQuery)
    : `${ANALYSIS_TEXTURES_RESULT_TRACKS_PATH}:none`;
  const load = useCallback(
    ({ signal }: { signal: AbortSignal }) =>
      resultId
        ? api.analysis.textures
            .tracks(resultId, stableQuery, { signal })
            .catch(ignoreNotFound<TextureTrackPageResourceV2>)
        : Promise.resolve(null),
    [api, resultId, stableQuery],
  );

  return useResource<TextureTrackPageResourceV2 | null>({
    enabled: Boolean(resultId) && options.enabled !== false,
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

export function useTextureEventsResource(
  resultId: string | null | undefined,
  options: { readonly enabled?: boolean } = {},
) {
  const { api } = useKernel();
  const resourceKey = resultId
    ? textureEventsResourceKey(resultId)
    : `${ANALYSIS_TEXTURES_RESULT_EVENTS_PATH}:none`;
  const load = useCallback(
    ({ signal }: { signal: AbortSignal }) =>
      resultId
        ? api.analysis.textures
            .events(resultId, {}, { signal })
            .catch(ignoreNotFound<TextureEventPageResourceV2>)
        : Promise.resolve(null),
    [api, resultId],
  );

  return useResource<TextureEventPageResourceV2 | null>({
    enabled: Boolean(resultId) && options.enabled !== false,
    load,
    resolveRevision: (data) => data?.revision ?? null,
    resourceKey,
  });
}

function wireSampleToOverlayInput(sample: TextureTrackSampleWireV2): TextureTrackSampleInput {
  return {
    trackId: sample.track_id,
    segmentId: sample.segment_id,
    frameId: sample.frame_id,
    sequence: sample.sequence,
    timeS: sample.time_s,
    wrappedUvM: sample.wrapped_m,
    unwrappedUvM: sample.unwrapped_m ?? null,
    imageShift: sample.image_shift ?? null,
    velocityUvMS: sample.velocity_m_s ?? null,
    polarity: sample.polarity ?? null,
    qLocal: sample.q_local ?? null,
    radiusM: sample.radius_m ?? null,
    qualityCode: sample.quality_code,
  };
}

/**
 * Converts a live monitor frame + rolling coordinator track history into a `TextureOverlayModel`
 * ready for `TextureTracksLayer` (Live 3D) and `FieldMapModule` (`fieldOverlayContent` Live 2D).
 */
export function buildLiveFrameOverlayModel(
  frame: TextureLiveFrameResourceV2 | null,
  historyByTrack: Readonly<Record<string, readonly TextureTrackSampleWireV2[]>>,
  presentation: LiveTextureTracksPresentationState,
  options: {
    readonly planeOverride?: "xy" | "xz" | "yz" | null;
    readonly cropBoundsUvM?: readonly [number, number, number, number] | null;
    readonly worldCoordScale?: number;
  } = {},
): TextureOverlayModel | null {
  if (!presentation.visible || !frame) return null;
  if (options.planeOverride && frame.support.plane !== options.planeOverride) {
    return null;
  }

  const trackIds = new Set<string>([
    ...Object.keys(historyByTrack),
    ...frame.track_samples.map((s) => s.track_id),
  ]);

  const detectionById = new Map(frame.detections.map((d) => [d.detection_id, d]));

  const tracks: TextureOverlaySpec["tracks"] = Array.from(trackIds)
    .sort((a, b) => a.localeCompare(b))
    .map((trackId) => {
      const history = historyByTrack[trackId] ?? [];
      const currentWire = frame.track_samples.find((s) => s.track_id === trackId);
      const det = currentWire?.detection_id ? detectionById.get(currentWire.detection_id) : undefined;
      const samples =
        history.length > 0
          ? history.map(wireSampleToOverlayInput)
          : currentWire
            ? [wireSampleToOverlayInput(currentWire)]
            : [];
      return {
        trackId,
        label: trackId,
        objectId: det?.object_id ?? frame.support.object_id ?? undefined,
        textureClass: det?.texture_class,
        samples,
      };
    });

  const spec: TextureOverlaySpec = {
    overlayId: `live:${frame.monitor_id}:${frame.frame_id}`,
    sourceId: `live:${frame.monitor_id}`,
    support: {
      plane: frame.support.plane,
      originM: frame.support.origin_m,
      uAxis: frame.support.u_axis,
      vAxis: frame.support.v_axis,
      normal: frame.support.normal,
      sliceOffsetM: frame.support.slice_offset_m,
      cellSizeUvM: frame.support.cell_size_m ?? null,
      cropBoundsUvM: options.cropBoundsUvM ?? null,
      periodicAxes: frame.support.periodic_axes,
      periodicBoundsUvM: frame.support.periodic_bounds_uv_m ?? null,
      worldCoordScale: options.worldCoordScale ?? 1,
    },
    tracks,
    activeTimeS: frame.source_time_s,
    selectedTrackIds: presentation.selectedTrackIds,
    focusedTrackId: presentation.focusedTrackId,
    maxTrailSamples: presentation.maxTrailSamples,
    showLabels: presentation.showLabels,
    showVelocityVectors: presentation.showVelocityVectors,
    showUncertainty: presentation.showUncertainty,
    showContours: presentation.showContours,
  };

  return buildTextureOverlayModel(spec);
}

/**
 * Synchronizes `sharedTextureLiveStreamCoordinator` with the active session scope,
 * WebSocket reconnect recovery (`session:status-changed`), and live monitor frames,
 * returning the active `TextureOverlayModel` when `Show texture tracks` is enabled.
 */
export function useActiveLiveTextureOverlay(options: {
  readonly active?: boolean;
  readonly planeFilter?: "xy" | "xz" | "yz" | null;
  readonly cropBoundsUvM?: readonly [number, number, number, number] | null;
  readonly worldCoordScale?: number;
  readonly coordinator?: TextureLiveStreamCoordinator;
  readonly presentationStore?: LiveTextureTracksStore;
} = {}): {
  readonly overlayModel: TextureOverlayModel | null;
  readonly presentation: LiveTextureTracksPresentationState;
  readonly streamSnapshot: TextureLiveStreamSnapshot;
} {
  const kernel = useKernel();
  const api = kernel?.api;
  const bus = kernel?.bus;
  const commands = kernel?.commands;
  const resources = kernel?.resources;

  const coordinator = options.coordinator ?? sharedTextureLiveStreamCoordinator;
  const presentationStore = options.presentationStore ?? liveTextureTracksStore;
  const presentation = useLiveTextureTracksPresentation(presentationStore);
  const streamSnapshot = useSyncExternalStore(
    coordinator.subscribe,
    coordinator.getSnapshot,
    () => EMPTY_STREAM_SNAPSHOT,
  );

  // Ensure `magnetic-textures.toggle-live-tracks` ("Show texture tracks") is always available in Live 2D & 3D
  useEffect(() => {
    if (!commands || typeof commands.get !== "function") return undefined;
    let didRegister = false;
    if (!commands.get(TOGGLE_LIVE_TEXTURE_TRACKS_COMMAND_ID)) {
      commands.register(createToggleLiveTextureTracksCommand(presentationStore));
      didRegister = true;
    }
    const unsubscribe = presentationStore.subscribe(() => {
      commands.refresh();
    });
    return () => {
      unsubscribe();
      if (didRegister && typeof commands.unregister === "function") {
        commands.unregister(TOGGLE_LIVE_TEXTURE_TRACKS_COMMAND_ID);
      }
    };
  }, [commands, presentationStore]);

  const rawCacheScope =
    (api as { readonly resourceCacheScope?: string | null } | undefined)?.resourceCacheScope ??
    null;
  const scopedStatusKey = rawCacheScope
    ? `${rawCacheScope}:${SESSION_TEXTURES_STATUS_PATH}`
    : SESSION_TEXTURES_STATUS_PATH;
  const enabled = options.active !== false && presentation.visible;

  useEffect(() => {
    coordinator.onSessionSwitch(scopedStatusKey);
  }, [coordinator, scopedStatusKey]);

  // Subscribe to realtime `/events/ws` invalidations on `SESSION_TEXTURES_STATUS_PATH`
  const subscribeInvalidation = useCallback(
    (onStoreChange: () => void) => {
      if (!enabled || !resources || typeof resources.subscribe !== "function") {
        return () => {};
      }
      return resources.subscribe(SESSION_TEXTURES_STATUS_PATH, onStoreChange);
    },
    [enabled, resources],
  );
  const getInvalidationRevision = useCallback(() => {
    if (!resources || typeof resources.getRevision !== "function") return 0;
    return resources.getRevision(SESSION_TEXTURES_STATUS_PATH);
  }, [resources]);
  const invalidationRevision = useSyncExternalStore(
    subscribeInvalidation,
    getInvalidationRevision,
    () => 0,
  );

  // Driven solely by initial enable + `/events/ws` resource invalidation revisions (zero timer loops)
  useEffect(() => {
    const texturesApi = api?.analysis?.textures;
    if (!enabled || !texturesApi || typeof texturesApi.liveStatus !== "function") return;

    const controller = new AbortController();
    void (async () => {
      const status = await texturesApi
        .liveStatus({
          sessionScopeKey: scopedStatusKey,
          signal: controller.signal,
        })
        .catch(ignoreNotFound<TextureLiveStatusResourceV2>);
      if (!status || controller.signal.aborted) return;
      const decision = coordinator.acceptStatus(status, scopedStatusKey);
      if (decision === "rejected_stale" || decision === "rejected_owner") return;

      const monitors = status.monitors;
      const targetMonitor = options.planeFilter
        ? (monitors.find((m) => m.plane === options.planeFilter) ?? monitors[0] ?? null)
        : (monitors[0] ?? null);
      if (!targetMonitor?.latest_frame_id || controller.signal.aborted) return;

      const frame = await texturesApi
        .liveFrame(targetMonitor.monitor_id, targetMonitor.latest_frame_id, {
          sessionScopeKey: scopedStatusKey,
          signal: controller.signal,
        })
        .catch(ignoreNotFound<TextureLiveFrameResourceV2>);
      if (!frame || controller.signal.aborted) return;
      coordinator.acceptFrame(frame, scopedStatusKey);
    })();

    return () => {
      controller.abort();
    };
  }, [api, coordinator, enabled, invalidationRevision, options.planeFilter, scopedStatusKey]);

  const primaryMonitor = useMemo(() => {
    const monitors = streamSnapshot.status?.monitors ?? [];
    if (options.planeFilter) {
      return monitors.find((m) => m.plane === options.planeFilter) ?? monitors[0] ?? null;
    }
    return monitors[0] ?? null;
  }, [options.planeFilter, streamSnapshot.status?.monitors]);

  // WebSocket disconnect & reconnect HTTP snapshot recovery (zero timer loops)
  useEffect(() => {
    const texturesApi = api?.analysis?.textures;
    if (!enabled || !bus || typeof bus.subscribe !== "function" || !texturesApi) return;
    let wasDisconnected = false;
    const controller = new AbortController();

    const unsub = bus.subscribe("session:status-changed", ({ status }) => {
      if (status === "disconnected" || status === "error") {
        wasDisconnected = true;
        coordinator.onDisconnected();
      } else if (status === "connected" && wasDisconnected) {
        wasDisconnected = false;
        void coordinator.recoverSnapshotViaHttp(
          {
            fetchStatus: ({ sessionScopeKey, signal }) =>
              texturesApi
                .liveStatus({ sessionScopeKey, signal })
                .catch(ignoreNotFound<TextureLiveStatusResourceV2>),
            fetchFrame: (monitorId, frameId, { sessionScopeKey, signal }) =>
              texturesApi
                .liveFrame(monitorId, frameId, { sessionScopeKey, signal })
                .catch(ignoreNotFound<TextureLiveFrameResourceV2>),
          },
          controller.signal,
        );
      }
    });

    return () => {
      controller.abort();
      unsub();
    };
  }, [api, bus, coordinator, enabled]);

  const activeFrame = primaryMonitor
    ? (streamSnapshot.framesByMonitor[primaryMonitor.monitor_id] ?? null)
    : null;

  const overlayModel = useMemo(() => {
    if (!enabled) return null;
    const activeHistory = primaryMonitor
      ? (streamSnapshot.historyByMonitor[primaryMonitor.monitor_id] ?? {})
      : {};
    return buildLiveFrameOverlayModel(activeFrame, activeHistory, presentation, {
      planeOverride: options.planeFilter,
      cropBoundsUvM: options.cropBoundsUvM,
      worldCoordScale: options.worldCoordScale,
    });
  }, [
    activeFrame,
    enabled,
    options.cropBoundsUvM,
    options.planeFilter,
    options.worldCoordScale,
    presentation,
    primaryMonitor,
    streamSnapshot.historyByMonitor,
  ]);

  return { overlayModel, presentation, streamSnapshot };
}
