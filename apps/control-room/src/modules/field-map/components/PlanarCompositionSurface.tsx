"use client";

import { useCallback, useEffect, useLayoutEffect, useMemo, useState, useSyncExternalStore, type ComponentProps, type ReactNode } from "react";
import type { PlanarFieldMetaResource, PlanarFieldQuery, PlanarFieldSource } from "@/kernel/api/apiTypes";
import { decodeFieldVector } from "@/kernel/api/codecs";
import {
  planarFieldQueryFromMeta, planarWindowFromQuery, usePlanarFieldMetaResource, usePlanarMaskResource,
  usePlanarMeshOverlayResource, usePlanarScalarResource, usePlanarVectorResource,
} from "@/kernel/resources/planarFieldResources";
import { useSessionScopedResourceKey } from "@/kernel/resources/useSessionScopedResourceKey";
import { useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";
import { isDirectionColormap } from "@/shared/visualization/directionColor";
import { type PlanarLayerState } from "@/modules/inspector/public";
import { buildFieldMapRenderModel, normalizePlanarColorRange, projectPlanarVectors, type FieldMapRenderModel } from "../model/fieldMapRenderModel";
import { createPlanarCompositionFrameStore, type PlanarCompositionFrameStore, type PlanarLayerFrame } from "../model/planarCompositionFrame";
import { alignPlanarFieldFrames, isPlanarWindowMissError, overlayPlanarWindow, planarMetaFrame, planarPhysicalPosition, type PlanarFieldOverlay } from "../model/planarFieldComposition";
import { planarScopeQuery } from "../model/fieldMapDataPlan";
import { PlanarSurface } from "../renderer/PlanarSurface";
import { PlanarCompositionBuffers } from "./PlanarCompositionBuffers";
import type { PlanarColorRangeMode, PlanarColorRangeUpdate } from "./PlanarColorLegend";
import { planarCompositionLayers, type LayerPasses } from "./PlanarCompositionSurface.model";

type Props = Omit<ComponentProps<typeof PlanarSurface>, "fieldOverlayContent"> & {
  active: boolean;
  baseMeta: PlanarFieldMetaResource;
  baseQuery: PlanarFieldQuery;
  source: PlanarFieldSource;
  profiles: readonly PlanarFieldOverlay[];
  vectorBudget?: number;
  targetLabels?: Readonly<Record<string, string>>;
  renderBaseLegend?: (model: FieldMapRenderModel, meta: PlanarFieldMetaResource) => ReactNode;
  onLayerRangeChange?: (layerId: string, next: PlanarColorRangeUpdate) => void;
  onLayerColormapChange?: (layerId: string, colormap: string) => void;
  extraFieldOverlayContent?: ReactNode;
  /**
   * Whole-view masks (`planar.layers`, ADR 0080 W5). A pass is drawn when the
   * mask AND the layer flag are on; omitted, every layer flag applies as is.
   */
  viewMasks?: PlanarLayerState;
};

const ALL_MASKS_ON: PlanarLayerState = {
  boundaries: true, bounds: true, contours: true, mesh: true, points: true,
  probes: true, raster: true, streamlines: true, vectors: true,
};

/** One surface and one bounded atomic frame for independently requested fields. */
export function PlanarCompositionSurface({
  active, baseMeta, baseQuery, source, profiles, renderBaseLegend, vectorBudget = 2000, targetLabels,
  onLayerRangeChange, onLayerColormapChange, extraFieldOverlayContent,
  viewMasks = ALL_MASKS_ON, ...surface
}: Props) {
  const store = useMemo(() => createPlanarCompositionFrameStore(), []);
  const snapshot = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getServerSnapshot);
  const { resourceKey: sessionKey } = useSessionScopedResourceKey("planar-composition");
  const terminal = useSessionStatusSelector((status) => status.data?.lifecycle.solver === "completed", { enabled: active });
  const drawn = useMemo(() => planarCompositionLayers(profiles, viewMasks), [profiles, viewMasks]);
  const enabledProfiles = useMemo(() => drawn.map(({ profile }) => profile), [drawn]);
  const layerRangeModes = useMemo(() => {
    const map: Record<string, PlanarColorRangeMode> = {};
    for (const profile of profiles) {
      const mode = profile.range?.mode;
      map[profile.id] = mode === "manual" || mode === "symmetric" ? mode : "auto";
    }
    return map;
  }, [profiles]);
  const key = useMemo(() => JSON.stringify([
    sessionKey, source, baseQuery.snapshot_id, baseQuery.stage_id, baseMeta.scene_revision,
    baseMeta.generation_id, baseMeta.quantity_id, baseMeta.component,
    baseMeta.frame, baseMeta.operator,
    enabledProfiles.map((profile) => [profile.id, profile.quantity_id, profile.component, profile.view_scope]),
  ]), [sessionKey, source, baseQuery.snapshot_id, baseQuery.stage_id, baseMeta, enabledProfiles]);
  const base = useMemo(() => ({ meta: baseMeta, model: surface.model }), [baseMeta, surface.model]);
  useLayoutEffect(() => {
    store.configure(key, base, enabledProfiles.map((profile) => profile.id), terminal || Boolean(baseQuery.snapshot_id));
  }, [store, key, base, enabledProfiles, terminal, baseQuery.snapshot_id]);
  useEffect(() => () => store.dispose(), [store]);
  const frame = snapshot.key === key ? snapshot.frame : null;
  const pending = !frame || snapshot.pending;
  const status = snapshot.key === key ? snapshot.reason : "Loading the requested field layers.";
  return <>
    {drawn.map(({ profile, passes }) => <PlanarOverlayLoader
      active={active}
      baseMeta={baseMeta}
      baseQuery={baseQuery}
      boundariesEnabled={viewMasks.boundaries}
      key={profile.id}
      passes={passes}
      profile={profile}
      requestKey={key}
      source={source}
      store={store}
      vectorBudget={vectorBudget}
    />)}
    <PlanarCompositionBuffers
      extraFieldOverlayContent={extraFieldOverlayContent}
      frame={frame}
      layerRangeModes={layerRangeModes}
      onLayerColormapChange={onLayerColormapChange}
      onLayerRangeChange={onLayerRangeChange}
      scopeKey={JSON.stringify([sessionKey, baseMeta.generation_id, baseMeta.scene_revision])}
      payloadPending={pending}
      surfaceProps={surface}
      renderBaseLegend={renderBaseLegend}
      statusReason={status}
      targetLabels={targetLabels}
    />
  </>;
}

/**
 * The parent rebuilds the layer list and pass objects on every render. A new
 * object with equal content must not rebuild the layer model: that publishes
 * a new composite frame, which re-renders the parent, which rebuilds the
 * objects again (an idle 2D view regenerated its frame ~12 times a second).
 */
function useValueStable<T>(value: T): T {
  const key = JSON.stringify(value);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- keyed by value on purpose
  return useMemo(() => value, [key]);
}

function PlanarOverlayLoader({
  active, baseMeta: baseMetaInput, baseQuery: baseQueryInput, boundariesEnabled, source: sourceInput,
  passes: passesInput, profile: profileInput, requestKey, store, vectorBudget,
}: {
  active: boolean; baseMeta: PlanarFieldMetaResource; baseQuery: PlanarFieldQuery; boundariesEnabled: boolean; passes: LayerPasses;
  source: PlanarFieldSource; profile: PlanarFieldOverlay; requestKey: string; store: PlanarCompositionFrameStore; vectorBudget: number;
}) {
  const passes = useValueStable(passesInput);
  const profile = useValueStable(profileInput);
  const source = useValueStable(sourceInput);
  const baseQuery = useValueStable(baseQueryInput);
  const baseMeta = useValueStable(baseMetaInput);
  const needsVectors = passes.vectors || passes.streamlines || (passes.raster && isDirectionColormap(profile.colormap));
  // 2D-11: subdomain/airbox layers request their own mesh overlay when mesh is
  // enabled for them (`monitor_target` already gets whole-domain mesh on base).
  const needsOverlayMesh = passes.mesh && profile.view_scope.kind !== "monitor_target";
  // The crop window is sampled at crop resolution for every layer, in the
  // layer's own frame. Until that frame's offset to the base is known, the
  // layer is requested without a window to learn it (the frame origin does
  // not depend on the window).
  const baseWindow = useMemo(() => planarWindowFromQuery(baseQuery), [baseQuery]);
  const windowed = baseWindow.window_u_min_m !== undefined;
  const shiftIdentity = JSON.stringify([
    source, profile.quantity_id, profile.view_scope,
    baseMeta.frame.origin_m, baseMeta.frame.u_axis, baseMeta.frame.v_axis,
  ]);
  const [learnedShift, setLearnedShift] = useState<{ identity: string; shift: readonly [number, number] } | null>(null);
  const shift = learnedShift?.identity === shiftIdentity ? learnedShift.shift : null;
  const overlayWindow = useMemo(
    () => (windowed && shift ? overlayPlanarWindow(baseWindow, shift) : {}),
    [baseWindow, shift, windowed],
  );
  const learning = windowed && shift === null;
  const query = useMemo<PlanarFieldQuery>(() => ({
    component: profile.component,
    ...planarScopeQuery(profile.view_scope),
    ...(source.kind === "default" ? { position_m: planarPhysicalPosition(baseMeta) } : {}),
    quality: baseQuery.quality, resolution_x: baseQuery.resolution_x, resolution_y: baseQuery.resolution_y,
    snapshot_id: baseQuery.snapshot_id, stage_id: baseQuery.stage_id,
    include_mesh: needsOverlayMesh, vector_budget: needsVectors ? Math.max(1, vectorBudget) : 0,
    ...overlayWindow,
  }), [profile.component, profile.view_scope, source.kind, baseMeta, baseQuery, needsOverlayMesh, needsVectors, vectorBudget, overlayWindow]);
  const meta = usePlanarFieldMetaResource(profile.quantity_id, source, query, { enabled: active });
  // The layer frame offset is learned from the layer's own metadata (render-
  // time state adjustment: the next query depends on it, no effect needed).
  const alignedShift = useMemo(() => {
    if (!meta.data) return null;
    const alignment = alignPlanarFieldFrames(baseMeta, meta.data);
    return alignment.ok ? alignment.shift : null;
  }, [baseMeta, meta.data]);
  if (alignedShift && (shift?.[0] !== alignedShift[0] || shift?.[1] !== alignedShift[1])) {
    setLearnedShift({ identity: shiftIdentity, shift: alignedShift });
  }
  const parsed = useMemo(() => meta.status === "ready" && meta.data
    ? planarFieldQueryFromMeta(profile.quantity_id, source, meta.data) : null,
  [meta.data, meta.status, profile.quantity_id, source]);
  const canonical = parsed?.ok ? parsed.query : null;
  const payloadEnabled = active && canonical !== null && !learning;
  const scalar = usePlanarScalarResource(profile.quantity_id, source, canonical ?? query, { enabled: payloadEnabled });
  const mask = usePlanarMaskResource(profile.quantity_id, source, canonical ?? query, { enabled: payloadEnabled });
  const vectors = usePlanarVectorResource(profile.quantity_id, source, canonical ?? query, { enabled: payloadEnabled && needsVectors });
  const meshOverlay = usePlanarMeshOverlayResource(profile.quantity_id, source, canonical ?? query, { enabled: payloadEnabled && needsOverlayMesh });
  const candidate = useMemo<{ frame: PlanarLayerFrame | null; error: string | null; empty?: true }>(() => {
    if (parsed && !parsed.ok) return { frame: null, error: parsed.error.message };
    const failure = meta.error ?? scalar.error ?? mask.error ?? (needsVectors ? vectors.error : null);
    if (windowed && isPlanarWindowMissError(failure)) return { frame: null, error: null, empty: true };
    if (failure) return { frame: null, error: `Field layer ${profile.quantity_id}: ${failure.message}` };
    // The full-frame sample only teaches the frame offset; it is not drawn.
    if (learning) return { frame: null, error: null };
    const meshSettled = !needsOverlayMesh || meshOverlay.status === "ready" || meshOverlay.status === "stale" || meshOverlay.status === "error";
    if (!meta.data || meta.status !== "ready" || scalar.status !== "ready" || !scalar.data ||
        mask.status !== "ready" || !mask.data || !meshSettled || (needsVectors && (vectors.status !== "ready" || !vectors.data))) {
      return { frame: null, error: null };
    }
    try {
      const values = decodeFieldVector(scalar.data.data).values;
      const occupancy = new Uint8Array(mask.data);
      const worldVectors = needsVectors && vectors.data ? decodeFieldVector(vectors.data).values : null;
      const count = meta.data.resolution[0]! * meta.data.resolution[1]!;
      if (values.length !== count || occupancy.length !== count || (worldVectors && worldVectors.length !== count * 3)) {
        return { frame: null, error: "Field layer payload does not match its canonical sample resolution." };
      }
      const frame = planarMetaFrame(meta.data);
      const overlayMeshDescriptor = meta.data.mesh_overlay_descriptor
        ? {
            available: meta.data.mesh_overlay_descriptor.available,
            boundaryClassification: meta.data.mesh_overlay_descriptor.boundary_classification,
            codec: meta.data.mesh_overlay_descriptor.codec,
            geometrySource: meta.data.mesh_overlay_descriptor.geometry_source,
          }
        : undefined;
      const model = buildFieldMapRenderModel({
        bounds: meta.data.frame.bounds_uv_m as [number, number, number, number],
        canonicalUnit: meta.data.canonical_unit, colormap: profile.colormap, component: profile.component,
        frame, layers: {
          boundaries: needsOverlayMesh && boundariesEnabled,
          contours: passes.contours,
          mesh: needsOverlayMesh && Boolean(meshOverlay.data),
          points: passes.points,
          probes: false,
          raster: passes.raster,
          streamlines: passes.streamlines,
          vectors: passes.vectors,
        },
        mask: occupancy,
        meshOverlay: needsOverlayMesh ? meshOverlay.data : null,
        meshOverlayDescriptor: overlayMeshDescriptor,
        range: normalizePlanarColorRange(profile.range), rasterOpacity: profile.raster_opacity,
        resolution: meta.data.resolution as [number, number], sampleIdentity: meta.data.etag, scalar: values,
        vectors: worldVectors ? projectPlanarVectors(worldVectors, frame) : null, worldVectors,
        vectorBudget, vectorScale: profile.vector_style.scale,
        vectorStyle: { color: profile.vector_style.monochrome_color, colorMode: profile.vector_style.color_mode,
          lengthMode: profile.vector_style.length_mode, opacity: profile.vector_style.opacity, thickness: profile.vector_style.thickness },
      });
      return { frame: model ? { meta: meta.data, model } : null, error: model ? null : "Field layer cannot be rendered." };
    } catch (error) {
      return { frame: null, error: error instanceof Error ? error.message : "Field layer payload is invalid." };
    }
  }, [parsed, meta.data, meta.status, meta.error, scalar.data, scalar.status, scalar.error,
    mask.data, mask.status, mask.error, vectors.data, vectors.status, vectors.error,
    meshOverlay.data, meshOverlay.status, boundariesEnabled, needsOverlayMesh,
    needsVectors, passes, profile, vectorBudget, windowed, learning]);
  const publish = useCallback(() => candidate.empty
    ? store.acceptEmpty(requestKey, profile.id)
    : store.accept(requestKey, profile.id, candidate.frame, candidate.error),
  [store, requestKey, profile.id, candidate]);
  useEffect(publish, [publish]);
  return null;
}
