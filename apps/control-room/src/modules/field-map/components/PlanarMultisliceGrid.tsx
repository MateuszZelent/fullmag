"use client";

import { useEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";

import { decodeFieldVector } from "@/kernel/api/codecs";
import {
  planarFieldQueryFromMeta,
  usePlanarFieldMetaResource,
  usePlanarMaskResource,
  usePlanarScalarResource,
  usePlanarVectorResource,
} from "@/kernel/resources/planarFieldResources";
import {
  formatSectionLength,
  resolveEffectiveRasterSmoothing,
  resolvePlanarAspectFactor,
} from "@/kernel/visualization/planarSectionModel";

import { useFieldMapDisplayOptions } from "../model/fieldMapDisplayStore";
import {
  derivePlanarComponentScalar,
  isClientDerivablePlanarComponent,
} from "../model/planarComponentDerivation";
import { resolvePlanarDisplayRange } from "../model/fieldMapRenderModel";
import { clonePlanarMaskForWorker, clonePlanarValuesForWorker } from "../renderer/planarColorizer";
import { createPlanarRenderer, type PlanarRenderer } from "../renderer/planarRenderer";
import type { PlanarColorizeRequest, PlanarColorizeResponse } from "../renderer/planarRendererProtocol";
import { resolveMultisliceRange } from "../model/planarMultislice";
import { useRetainedPlanarFrame } from "../hooks/useRetainedPlanarFrame";
import { describePlanarError, isSupersededPlanarError } from "../model/planarErrorCopy";
import {
  createMultisliceExtents,
  multisliceLayerProps,
  type PlanarMultisliceGridProps,
} from "./PlanarMultisliceGrid.model";

interface SharedMultisliceColorizer {
  colorize(
    panelKey: string,
    values: Float32Array | Float64Array,
    range: { max: number; min: number },
    mask: Uint8Array | undefined,
    options: {
      colormap: string;
      directionVectors?: Float32Array | Float64Array | null;
      height: number;
      opacity: number;
      width: number;
    },
    onResult: (response: PlanarColorizeResponse) => void,
  ): void;
  cancelPanel(panelKey: string): void;
  dispose(): void;
}

/**
 * Multiplexes all multislice panels onto ONE Web Worker instead of spawning a
 * dedicated worker per panel (2D-11), dropping stale replies per panel key.
 */
function createSharedMultisliceColorizer(): SharedMultisliceColorizer {
  let worker: Worker | null = null;
  let nextId = 0;
  const latestByPanel = new Map<string, number>();
  const pending = new Map<number, { panelKey: string; callback: (response: PlanarColorizeResponse) => void }>();

  const ensureWorker = () => {
    if (worker) return worker;
    const instance = new Worker(new URL("../renderer/planarRendererWorker.ts", import.meta.url), {
      type: "module",
    });
    instance.onmessage = (event: MessageEvent<PlanarColorizeResponse>) => {
      const entry = pending.get(event.data.id);
      if (!entry) return;
      pending.delete(event.data.id);
      if (latestByPanel.get(entry.panelKey) !== event.data.id) return;
      entry.callback(event.data);
    };
    worker = instance;
    return instance;
  };

  return {
    colorize(panelKey, values, range, mask, options, onResult) {
      const id = ++nextId;
      latestByPanel.set(panelKey, id);
      pending.set(id, { callback: onResult, panelKey });
      const workerValues = clonePlanarValuesForWorker(values);
      const workerMask = clonePlanarMaskForWorker(mask);
      const workerDirection = options.directionVectors
        ? clonePlanarValuesForWorker(options.directionVectors)
        : undefined;
      const request: PlanarColorizeRequest = {
        colormap: options.colormap,
        contours: { enabled: false, level: (range.min + range.max) / 2 },
        directionVectors: workerDirection,
        height: options.height,
        id,
        kind: "colorize",
        mask: workerMask,
        opacity: options.opacity,
        range,
        values: workerValues,
        width: options.width,
      };
      const transfers: Transferable[] = [workerValues.buffer];
      if (workerMask) transfers.push(workerMask.buffer);
      if (workerDirection) transfers.push(workerDirection.buffer);
      ensureWorker().postMessage(request, transfers);
    },
    cancelPanel(panelKey) {
      latestByPanel.delete(panelKey);
    },
    dispose() {
      latestByPanel.clear();
      pending.clear();
      if (worker) {
        worker.onmessage = null;
        worker.terminate();
        worker = null;
      }
    },
  };
}

/**
 * Interactive Multislice comparison grid (2D-11): shares one colorizer worker
 * across panels, formats coordinates with adaptive SI (`nm / µm / mm / m`),
 * respects thin-film Aspect & raster smoothing, and lets users click any tile
 * to jump directly to that slice.
 */
export function PlanarMultisliceGrid(props: PlanarMultisliceGridProps) {
  if (props.fieldLayer === null) {
    return (
      <div className="fm-field-map__multislice" data-multislice-panels={0}>
        <p className="fm-field-map__diagnostic" role="status">No visible field layer. Show a layer to draw slice panels.</p>
      </div>
    );
  }
  return <PlanarMultislicePanels {...(props.fieldLayer ? multisliceLayerProps(props, props.fieldLayer) : props)} />;
}

function PlanarMultislicePanels(props: PlanarMultisliceGridProps) {
  const [extentStore] = useState(createMultisliceExtents);
  const [sharedColorizer] = useState(createSharedMultisliceColorizer);
  const extents = useSyncExternalStore(extentStore.subscribe, extentStore.getSnapshot, extentStore.getServerSnapshot);
  useEffect(() => () => sharedColorizer.dispose(), [sharedColorizer]);

  const fractions = useMemo(() => [...new Set(props.positionFractions)], [props.positionFractions]);
  const count = fractions.length;
  const firstQuery = useMemo(
    () => ({ ...props.baseQuery, position_fraction: fractions[0] }),
    [fractions, props.baseQuery],
  );
  const firstMeta = usePlanarFieldMetaResource(props.quantityId, props.source, firstQuery, { enabled: count > 0 });
  const panelUnit = firstMeta.data?.canonical_unit ?? null;
  const sharedRange = useMemo(
    () => resolveMultisliceRange(props.range, fractions.map((fraction) => extents.get(fraction) ?? null)),
    [extents, fractions, props.range],
  );
  return (
    <div className="fm-field-map__multislice" data-multislice-panels={count}>
      <div
        className="fm-field-map__multislice-grid"
        style={{ gridTemplateColumns: `repeat(${count <= 2 ? count : 2}, minmax(0, 1fr))` }}
      >
        {fractions.map((fraction) => (
          <PlanarMultislicePanel
            key={fraction}
            fraction={fraction}
            extentStore={extentStore}
            sharedColorizer={sharedColorizer}
            sharedRange={sharedRange}
            {...props}
          />
        ))}
      </div>
      {props.renderLegend(sharedRange, panelUnit)}
    </div>
  );
}

function PlanarMultislicePanel({
  activeFraction,
  baseQuery,
  clientComponent,
  colorByDirection,
  colormap,
  discretization,
  fraction,
  extentStore,
  onSelectSlice,
  quantityId,
  rasterOpacity,
  requestVectors,
  sharedColorizer,
  sharedRange,
  source,
}: PlanarMultisliceGridProps & {
  fraction: number;
  extentStore: ReturnType<typeof createMultisliceExtents>;
  sharedColorizer: SharedMultisliceColorizer;
  sharedRange: { max: number; min: number } | null;
}) {
  const displayOptions = useFieldMapDisplayOptions();
  const query = useMemo(() => ({ ...baseQuery, position_fraction: fraction }), [baseQuery, fraction]);
  const metadata = usePlanarFieldMetaResource(quantityId, source, query, { enabled: true });
  const canonical = useMemo(
    () => (metadata.status === "ready" && metadata.data ? planarFieldQueryFromMeta(quantityId, source, metadata.data) : null),
    [metadata.data, metadata.status, quantityId, source],
  );
  const dataQuery = canonical?.ok ? canonical.query : null;
  const ready = dataQuery !== null;
  const scalar = usePlanarScalarResource(quantityId, source, dataQuery ?? query, { enabled: ready });
  const mask = usePlanarMaskResource(quantityId, source, dataQuery ?? query, { enabled: ready });
  const vectors = usePlanarVectorResource(quantityId, source, dataQuery ?? query, {
    enabled: ready && requestVectors,
  });
  const worldVectors = useMemo(
    () => (vectors.data ? decodeFieldVector(vectors.data).values : null),
    [vectors.data],
  );
  const values = useMemo(
    () => clientComponent && worldVectors && isClientDerivablePlanarComponent(clientComponent)
      ? derivePlanarComponentScalar(worldVectors, clientComponent)
      : scalar.data ? decodeFieldVector(scalar.data.data).values : null,
    [clientComponent, scalar.data, worldVectors],
  );
  const maskValues = useMemo(() => (mask.data ? new Uint8Array(mask.data) : null), [mask.data]);
  const layersSettled =
    ["ready", "stale", "error"].includes(mask.status) &&
    (!requestVectors || ["ready", "stale", "error"].includes(vectors.status));
  const resolution = metadata.data?.resolution;
  const width = resolution?.[0] ?? 0;
  const height = resolution?.[1] ?? 0;
  const bounds = useRetainedPlanarFrame(String(fraction), metadata.data?.frame.bounds_uv_m ?? null);
  const [uMin, uMax, vMin, vMax] = (bounds ?? []) as (number | undefined)[];
  const effectiveSmooth = resolveEffectiveRasterSmoothing(
    displayOptions.rasterSmoothing,
    discretization ?? metadata.data?.field_backend ?? null,
  ) === "smooth";

  useEffect(() => {
    if (!values) return;
    extentStore.update(fraction, resolvePlanarDisplayRange(values, maskValues ?? undefined, { mode: "auto" }));
  }, [extentStore, fraction, maskValues, values]);
  useEffect(() => () => extentStore.update(fraction, null), [extentStore, fraction]);

  const canvasRef = useRef<HTMLCanvasElement>(null);
  const rendererRef = useRef<PlanarRenderer | null>(null);
  const sizeRef = useRef({ height: 0, width: 0 });
  const panelKey = String(fraction);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const renderer = createPlanarRenderer(canvas);
    rendererRef.current = renderer;
    const observer = new ResizeObserver(([entry]) => {
      if (!entry) return;
      renderer.resize(entry.contentRect.width, entry.contentRect.height, window.devicePixelRatio || 1);
    });
    observer.observe(canvas);
    return () => {
      observer.disconnect();
      sharedColorizer.cancelPanel(panelKey);
      renderer.dispose();
      rendererRef.current = null;
    };
  }, [panelKey, sharedColorizer]);

  useEffect(() => {
    rendererRef.current?.setSmoothing?.(effectiveSmooth);
  }, [effectiveSmooth]);

  const rangeMin = sharedRange?.min;
  const rangeMax = sharedRange?.max;
  useEffect(() => {
    if (!values || !layersSettled || width < 1 || height < 1) return;
    if (rangeMin === undefined || rangeMax === undefined) return;
    if (uMin === undefined || uMax === undefined || vMin === undefined || vMax === undefined) return;
    sizeRef.current = { height, width };
    const panelBounds = [uMin, uMax, vMin, vMax] as const;
    rendererRef.current?.setSmoothing?.(effectiveSmooth);
    rendererRef.current?.setViewport(panelBounds, panelBounds);
    sharedColorizer.colorize(
      panelKey,
      values,
      { max: rangeMax, min: rangeMin },
      maskValues ?? undefined,
      {
        colormap,
        directionVectors: colorByDirection ? worldVectors : null,
        height,
        opacity: rasterOpacity,
        width,
      },
      ({ pixels }) => rendererRef.current?.draw(pixels, sizeRef.current.width, sizeRef.current.height),
    );
  }, [
    colorByDirection,
    colormap,
    effectiveSmooth,
    height,
    layersSettled,
    maskValues,
    panelKey,
    rangeMax,
    rangeMin,
    rasterOpacity,
    sharedColorizer,
    uMax,
    uMin,
    vMax,
    vMin,
    values,
    width,
    worldVectors,
  ]);

  const coordinate = useRetainedPlanarFrame(
    String(fraction),
    metadata.data?.section?.resolved_coordinate_m ?? null,
  ) ?? undefined;
  const failure = metadata.status === "error"
    ? metadata.error
    : canonical && !canonical.ok
      ? canonical.error
      : scalar.status === "error" ? scalar.error : null;
  const error = failure && !isSupersededPlanarError(failure) ? describePlanarError(failure) : null;
  const state = error ? "error" : values && sharedRange ? "ready" : "loading";
  const isActive = typeof activeFraction === "number" && Math.abs(activeFraction - fraction) < 1e-4;
  const naturalAspect =
    uMin !== undefined && uMax !== undefined && vMin !== undefined && vMax !== undefined && vMax > vMin
      ? (uMax - uMin) / (vMax - vMin)
      : null;
  const effectiveAspect = naturalAspect !== null
    ? resolvePlanarAspectFactor(displayOptions.aspectMode, naturalAspect)
    : null;
  const axisName = metadata.data?.section?.normal_axis ?? "n";
  const coordLabel = coordinate === undefined ? "…" : formatSectionLength(coordinate);

  return (
    <figure
      className={[
        "fm-field-map__multislice-panel",
        onSelectSlice ? "fm-field-map__multislice-panel--interactive" : null,
        isActive ? "fm-field-map__multislice-panel--active" : null,
      ].filter(Boolean).join(" ")}
      data-multislice-active={isActive ? "true" : undefined}
      data-multislice-fraction={fraction}
      data-multislice-sample-token={metadata.data?.sample_token ?? ""}
      data-multislice-state={state}
      role={onSelectSlice ? "button" : undefined}
      tabIndex={onSelectSlice ? 0 : undefined}
      title={onSelectSlice ? `Click to focus slice ${axisName} = ${coordLabel}` : undefined}
      onClick={onSelectSlice ? () => onSelectSlice(fraction) : undefined}
      onKeyDown={onSelectSlice ? (event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          onSelectSlice(fraction);
        }
      } : undefined}
    >
      <figcaption className="fm-field-map__multislice-caption">
        <span className="fm-field-map__multislice-coord">
          <span className="fm-sym">{axisName}</span> = {coordLabel}
        </span>
        <span className="fm-field-map__multislice-pct">
          {`${Math.round(fraction * 100)}%`}
        </span>
        {error ? (
          <span className="fm-field-map__multislice-error" title={error.technical}> — {error.message}</span>
        ) : null}
      </figcaption>
      <div className="fm-field-map__multislice-plot">
        <div
          className={displayOptions.aspectMode === "fill"
            ? "fm-field-map__multislice-stack fm-field-map__multislice-stack--fill"
            : "fm-field-map__multislice-stack"}
          style={displayOptions.aspectMode === "fill" || effectiveAspect === null
            ? undefined
            : ({ "--fm-planar-aspect": String(effectiveAspect) } as CSSProperties)}
        >
          <canvas
            aria-label={`Slice at ${(fraction * 100).toFixed(1)}% of the domain (${axisName} = ${coordLabel})`}
            className="fm-field-map__multislice-canvas"
            ref={canvasRef}
            role="img"
          />
        </div>
      </div>
    </figure>
  );
}
