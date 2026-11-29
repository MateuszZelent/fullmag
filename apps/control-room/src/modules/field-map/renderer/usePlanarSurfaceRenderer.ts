import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

import { fieldMapSurfaceStore } from "@/kernel/visualization/fieldMapSurfaceStore";
import { resolveEffectiveRasterSmoothing } from "@/kernel/visualization/planarSectionModel";

import { fieldMapDisplayStore, useFieldMapDisplayOptions } from "../model/fieldMapDisplayStore";
import {
  planarRasterChecksum,
  planarModelRenderKey,
  type PlanarRasterEvidence,
  type PlanarRenderEvidence,
} from "../model/fieldMapEvidence";
import type { FieldMapRenderModel } from "../model/fieldMapRenderModel";
import { computeContourLevels, type ContourSegment } from "./marchingSquares";
import { decodePlanarMeshOverlayForDescriptor } from "./meshOverlay";
import { createPlanarColorizer } from "./planarColorizer";
import {
  createPlanarRenderer,
  drawPlanarOverlays,
  partitionPlanarMeshSegments,
  type PlanarRenderer,
} from "./planarRenderer";
import type { PlanarStreamlines } from "./planarStreamlines";
import { usePlanarStreamlines } from "./usePlanarStreamlines";

export interface UsePlanarSurfaceRendererOptions {
  discretization?: string | null;
  reportMeshTruncation?: boolean;
  verticalExaggeration?: number;
}

const FEM_MESH_SEGMENT_CAP = 200_000;

export function usePlanarSurfaceRenderer(
  model: FieldMapRenderModel,
  onRenderEvidence?: (evidence: PlanarRenderEvidence) => void,
  optionsOrVerticalExaggeration?: UsePlanarSurfaceRendererOptions | number,
) {
  const options = typeof optionsOrVerticalExaggeration === "number"
    ? { verticalExaggeration: optionsOrVerticalExaggeration }
    : optionsOrVerticalExaggeration;
  const verticalExaggeration = options?.verticalExaggeration ?? 1;
  const displayOptions = useFieldMapDisplayOptions();
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const overlayRef = useRef<HTMLCanvasElement>(null);
  const valuesRef = useRef<Float32Array | Float64Array | null>(null);
  const maskRef = useRef<Uint8Array | null>(null);
  const rendererRef = useRef<PlanarRenderer | null>(null);
  const overlayContextRef = useRef<CanvasRenderingContext2D | null>(null);
  const observedSizeRef = useRef({ height: -1, width: -1 });
  const colorizerRef = useRef<ReturnType<typeof createPlanarColorizer> | null>(null);
  // Inputs and raster evidence of the last colorization. Presentation-only
  // re-renders (pending patches, overlay styles) rebuild the model with equal
  // values; they must not post the same raster to the worker again (D2D-12).
  const lastColorizeRef = useRef<{
    contours: readonly ContourSegment[];
    inputs: readonly unknown[];
    raster: PlanarRasterEvidence | null;
  } | null>(null);
  const drawOverlayRef = useRef<(contours?: readonly ContourSegment[]) => void>(() => undefined);
  const modelRef = useRef(model);
  const renderStateRef = useRef<{
    axisPointer: { u: number; v: number } | null;
    contours: readonly ContourSegment[];
    glyphCount: number;
    mesh: ReturnType<typeof decodePlanarMeshOverlayForDescriptor> | null;
  }>({ axisPointer: null, contours: [], glyphCount: 0, mesh: null });
  const streamlinesRef = useRef<PlanarStreamlines | null>(null);
  const [plotSize, setPlotSize] = useState({ height: 0, width: 0 });
  const renderKey = planarModelRenderKey(model);
  const renderKeyRef = useRef(renderKey);
  const evidenceCallbackRef = useRef(onRenderEvidence);
  const completedEvidenceRef = useRef<PlanarRenderEvidence | null>(null);
  const workerInputRef = useRef<{ model: FieldMapRenderModel; renderKey: string } | null>(null);
  const replayCompletedEvidence = useCallback(() => {
    const evidence = completedEvidenceRef.current;
    const size = observedSizeRef.current;
    if (evidence?.renderKey === renderKeyRef.current && size.width > 0 && size.height > 0) {
      evidenceCallbackRef.current?.(evidence);
    }
  }, []);
  const reportEvidence = useCallback((evidence: PlanarRenderEvidence) => {
    completedEvidenceRef.current = evidence;
    replayCompletedEvidence();
  }, [replayCompletedEvidence]);
  const rangeMin = model.range?.min;
  const rangeMax = model.range?.max;
  const inferredDiscretization = options?.discretization
    ?? (model.meshOverlayDescriptor?.codec === "fmcs.v4" || model.meshOverlayDescriptor?.codec === "fmcs.v3"
      ? "fem"
      : model.meshOverlayDescriptor?.codec === "fmfg.v1"
        ? "fdm"
        : fieldMapSurfaceStore.get().sectionGeometry?.layerCount !== null &&
            fieldMapSurfaceStore.get().sectionGeometry !== null
          ? "fdm"
          : null);
  const effectiveSmooth = resolveEffectiveRasterSmoothing(
    displayOptions.rasterSmoothing,
    inferredDiscretization,
  ) === "smooth";
  const contourLevelCount = displayOptions.contourLevels;
  const reportMeshTruncation = options?.reportMeshTruncation === true;

  // Invalidate obsolete worker replies at commit, before passive effects can
  // dispatch the next presentation. Replies must acknowledge completed inputs.
  useLayoutEffect(() => {
    modelRef.current = model;
    evidenceCallbackRef.current = onRenderEvidence;
    if (renderKeyRef.current !== renderKey) {
      renderKeyRef.current = renderKey;
      completedEvidenceRef.current = null;
      colorizerRef.current?.invalidate();
    }
  }, [model, onRenderEvidence, renderKey]);

  usePlanarStreamlines(model, useCallback((result: PlanarStreamlines | null) => {
    streamlinesRef.current = result;
    const overlayCanvas = overlayRef.current;
    if (overlayCanvas) {
      // Smoke evidence: how many lines the overlay holds and whether a budget cut them.
      overlayCanvas.dataset.streamlineCount = String(result?.lineCount ?? 0);
      overlayCanvas.dataset.streamlineTruncated = String(result?.truncated ?? false);
    }
    drawOverlayRef.current();
  }, []));

  useEffect(() => {
    const canvas = canvasRef.current;
    const overlayCanvas = overlayRef.current;
    if (!canvas || !overlayCanvas) return;
    const renderer = createPlanarRenderer(canvas);
    rendererRef.current = renderer;
    const overlayContext = overlayCanvas.getContext("2d");
    if (!overlayContext) {
      renderer.dispose();
      rendererRef.current = null;
      return;
    }
    overlayContextRef.current = overlayContext;
    const observer = new ResizeObserver(([entry]) => {
      if (!entry) return;
      const width = Math.max(0, entry.contentRect.width);
      const height = Math.max(0, entry.contentRect.height);
      if (
        observedSizeRef.current.width === width &&
        observedSizeRef.current.height === height
      ) return;
      observedSizeRef.current = { height, width };
      setPlotSize({ height, width });
      renderer.resize(width, height, window.devicePixelRatio || 1);
      overlayCanvas.width = canvas.width;
      overlayCanvas.height = canvas.height;
      drawOverlayRef.current();
      replayCompletedEvidence();
    });
    const htmlElement = canvas.ownerDocument?.documentElement;
    let themeObserver: MutationObserver | null = null;
    if (htmlElement && typeof MutationObserver !== "undefined") {
      themeObserver = new MutationObserver(() => {
        drawOverlayRef.current();
      });
      themeObserver.observe(htmlElement, {
        attributeFilter: ["data-theme"],
        attributes: true,
      });
    }
    observer.observe(canvas);
    return () => {
      themeObserver?.disconnect();
      observer.disconnect();
      observedSizeRef.current = { height: -1, width: -1 };
      colorizerRef.current?.dispose();
      colorizerRef.current = null;
      renderer.dispose();
      rendererRef.current = null;
      overlayContextRef.current = null;
      valuesRef.current = null;
      maskRef.current = null;
    };
  }, [replayCompletedEvidence]);

  useEffect(() => {
    rendererRef.current?.setSmoothing?.(effectiveSmooth);
  }, [effectiveSmooth]);

  useEffect(() => {
    const renderer = rendererRef.current;
    const overlayContext = overlayContextRef.current;
    const overlayCanvas = overlayRef.current;
    if (!renderer || !overlayContext || !overlayCanvas) return;
    renderer.setSmoothing?.(effectiveSmooth);
    valuesRef.current = model.layers.probes ? model.scalar : null;
    maskRef.current = model.layers.probes ? model.mask : null;
    const mesh = (model.layers.mesh || model.layers.boundaries) && model.meshOverlay
      ? decodePlanarMeshOverlayForDescriptor(
          model.meshOverlay,
          model.meshOverlayDescriptor ?? {},
          FEM_MESH_SEGMENT_CAP,
        )
      : null;
    if (reportMeshTruncation) {
      fieldMapDisplayStore.setMeshTruncated(
        mesh?.truncated
          ? { cap: FEM_MESH_SEGMENT_CAP, segmentCount: mesh.segmentCount }
          : null,
      );
    }
    renderStateRef.current = {
      axisPointer: model.layers.probes ? renderStateRef.current.axisPointer : null,
      contours: [],
      glyphCount: 0,
      mesh,
    };
    drawOverlayRef.current = (contours) => {
      if (contours) renderStateRef.current.contours = contours;
      const current = modelRef.current;
      const state = renderStateRef.current;
      const currentMeshSegments = state.mesh ? partitionPlanarMeshSegments(state.mesh) : null;
      const drawn = drawPlanarOverlays(overlayContext, overlayCanvas.width, overlayCanvas.height, {
        axisPointer: state.axisPointer,
        boundsOutline: current.boundsOutline,
        contourHalo: true,
        contours: state.contours,
        boundarySegments: currentMeshSegments?.boundarySegments,
        interiorSegments: currentMeshSegments?.interiorSegments,
        vectorField: current.layers.vectors && current.vectors
          ? {
              budget: current.vectorBudget,
              verticalExaggeration,
              lengthMode: current.vectorStyle.lengthMode,
              mask: current.mask,
              sampleBounds: current.bounds,
              scale: current.vectorScale,
              values: current.vectors,
            }
          : null,
        gridHeight: current.resolution[1],
        gridWidth: current.resolution[0],
        layers: current.layers,
        meshBounds: state.mesh?.bounds as [number, number, number, number] | undefined,
        meshSegments: currentMeshSegments?.meshSegments,
        meshViewport: current.viewport,
        samplePoints: current.samplePoints,
        pointStyle: current.pointStyle,
        streamlines: current.layers.streamlines ? streamlinesRef.current : null,
        // Over a direction-coloured raster, orientation-coloured arrows would
        // repeat the raster colour; draw them dark instead, as mumax3 does.
        vectorColorMode: current.directionVectors && current.vectorStyle.colorMode === "orientation"
          ? "contrast"
          : current.vectorStyle.colorMode,
        vectorStyle: current.vectorStyle,
        wireframeStyle: current.wireframeStyle,
        viewport: [
          ((current.viewport[0] - current.bounds[0]) / (current.bounds[1] - current.bounds[0])) * (current.resolution[0] - 1),
          ((current.viewport[1] - current.bounds[0]) / (current.bounds[1] - current.bounds[0])) * (current.resolution[0] - 1),
          ((current.viewport[2] - current.bounds[2]) / (current.bounds[3] - current.bounds[2])) * (current.resolution[1] - 1),
          ((current.viewport[3] - current.bounds[2]) / (current.bounds[3] - current.bounds[2])) * (current.resolution[1] - 1),
        ],
      });
      state.glyphCount = drawn.glyphCount;
    };
    const range = rangeMin === undefined || rangeMax === undefined
      ? null
      : { min: rangeMin, max: rangeMax };
    const needsColorizer = range !== null && (model.layers.raster || model.layers.contours);
    if (!model.layers.raster || !needsColorizer) renderer.clearBase();
    renderer.setViewport(model.bounds, model.viewport);
    const colorizeInputs = needsColorizer
      ? [
          model.scalar, model.mask, model.directionVectors, range.min, range.max,
          model.colormap, model.layers.contours, model.layers.contours ? contourLevelCount : 0,
          model.layers.raster, model.rasterOpacity ?? 1, model.resolution[0], model.resolution[1],
        ]
      : null;
    const lastColorize = lastColorizeRef.current;
    if (
      colorizeInputs &&
      colorizerRef.current &&
      lastColorize?.raster &&
      sameColorizeInputs(colorizeInputs, lastColorize.inputs)
    ) {
      // Same raster: redraw overlays only and keep the evidence current.
      drawOverlayRef.current(lastColorize.contours);
      const current = modelRef.current;
      const state = renderStateRef.current;
      reportEvidence({
        glyphCount: state.glyphCount,
        overlayCounts: {
          boundsSegments: current.layers.bounds ? 4 : 0,
          contours: state.contours.length,
          meshSegments: state.mesh?.segmentCount ?? 0,
          pointMarkers: current.samplePoints.length,
        },
        raster: current.layers.raster ? lastColorize.raster : null,
        sampleIdentity: current.sampleIdentity,
        renderKey: renderKeyRef.current,
      });
      return;
    }
    if (needsColorizer) {
      colorizerRef.current ??= createPlanarColorizer(
        new Worker(new URL("./planarRendererWorker.ts", import.meta.url), { type: "module" }),
        ({ contours, pixels }) => {
          const completed = workerInputRef.current;
          if (!completed || completed.renderKey !== renderKeyRef.current) return;
          const current = completed.model;
          const state = renderStateRef.current;
          if (current.layers.raster) {
            rendererRef.current?.draw(pixels, current.resolution[0], current.resolution[1]);
          }
          drawOverlayRef.current(contours);
          if (!current.range) return;
          const rasterEvidence: PlanarRasterEvidence = {
            checksum: planarRasterChecksum(pixels),
            max: current.range.max,
            min: current.range.min,
            sampleCount: current.scalar.length,
          };
          if (lastColorizeRef.current) {
            lastColorizeRef.current.raster = rasterEvidence;
            lastColorizeRef.current.contours = contours;
          }
          reportEvidence({
            glyphCount: state.glyphCount,
            overlayCounts: {
              boundsSegments: current.layers.bounds ? 4 : 0,
              contours: contours.length,
              meshSegments: state.mesh?.segmentCount ?? 0,
              pointMarkers: current.samplePoints.length,
            },
            raster: current.layers.raster ? rasterEvidence : null,
            sampleIdentity: current.sampleIdentity,
            renderKey: completed.renderKey,
          });
        },
      );
      lastColorizeRef.current = { contours: [], inputs: colorizeInputs!, raster: null };
      workerInputRef.current = { model: modelRef.current, renderKey: renderKeyRef.current };
      const contourLevels = model.layers.contours
        ? computeContourLevels(range.min, range.max, contourLevelCount)
        : undefined;
      colorizerRef.current.colorize(model.scalar, range, model.mask ?? undefined, {
        colormap: model.colormap,
        contours: model.layers.contours,
        directionVectors: model.directionVectors,
        height: model.resolution[1],
        level: (range.min + range.max) / 2,
        levels: contourLevels,
        opacity: model.rasterOpacity ?? 1,
        width: model.resolution[0],
      });
    } else {
      colorizerRef.current?.dispose();
      colorizerRef.current = null;
      lastColorizeRef.current = null;
      drawOverlayRef.current();
      const current = modelRef.current;
      const state = renderStateRef.current;
      {
        reportEvidence({
          glyphCount: state.glyphCount,
          overlayCounts: {
            boundsSegments: current.layers.bounds ? 4 : 0,
            contours: 0,
            meshSegments: current.layers.mesh ? state.mesh?.segmentCount ?? 0 : 0,
            pointMarkers: current.samplePoints.length,
          },
          raster: null,
          sampleIdentity: current.sampleIdentity,
          renderKey: renderKeyRef.current,
        });
      }
    }
  }, [
    contourLevelCount,
    effectiveSmooth,
    renderKey,
    reportEvidence,
    reportMeshTruncation,
    model.bounds,
    model.viewport,
    model.colormap,
    model.directionVectors,
    model.layers.boundaries,
    model.layers.bounds,
    model.layers.contours,
    model.layers.mesh,
    model.layers.points,
    model.layers.probes,
    model.layers.raster,
    model.layers.vectors,
    model.mask,
    model.meshOverlay,
    model.meshOverlayDescriptor,
    rangeMax,
    rangeMin,
    model.rasterOpacity,
    model.resolution,
    model.scalar,
    model.vectorBudget,
    verticalExaggeration,
    model.vectorScale,
    model.vectorStyle.colorMode,
    model.vectorStyle.color,
    model.vectorStyle.lengthMode,
    model.vectorStyle.opacity,
    model.vectorStyle.thickness,
    model.wireframeStyle,
    model.pointStyle,
    model.vectors,
    onRenderEvidence,
  ]);

  useEffect(() => {
    rendererRef.current?.setViewport(model.bounds, model.viewport);
    drawOverlayRef.current();
  }, [model.bounds, model.viewport]);

  return {
    replayCompletedEvidence,
    canvasRef,
    drawOverlayRef,
    maskRef,
    modelRef,
    overlayRef,
    plotSize,
    renderStateRef,
    valuesRef,
  };
}

function sameColorizeInputs(next: readonly unknown[], previous: readonly unknown[]): boolean {
  return next.length === previous.length && next.every((value, index) => Object.is(value, previous[index]));
}
