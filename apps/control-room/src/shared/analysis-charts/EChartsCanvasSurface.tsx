"use client";

import {
  useCallback,
  useEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type MutableRefObject,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
  type WheelEvent as ReactWheelEvent,
} from "react";

import type { ECharts } from "echarts";

import {
  createChartRendererOwner,
  type ChartAxisDomain,
  type ChartAxisRangeChangePayload,
  type ChartDeltaCursors,
  type ChartPointSelectionPayload,
  type ChartRenderModel,
  type ChartRendererInstance,
  type ChartRendererListeners,
  type ChartRendererOwner,
  type ChartStageMarker,
  type ChartYScaleMode,
} from "./chartRenderer";
import {
  resolveChartTokens,
  type FullmagChartTokens,
} from "./fullmagChartTokens";
import { parseLabelAndUnit } from "./scientificChartFormatting";
import type { ChartDataPresentationState } from "./chartPresentationState";
import {
  computeAxisPan,
  computeAxisZoom,
  computeSeriesDataBounds,
  estimateChartPlotGeometry,
  hitChartInteractionZone,
  resolveEffectiveDomain,
  resolvePointSelectionFromEvent,
  type ChartInteractionZone,
} from "./chartAxisInteraction";

interface ChartAuditRuntime {
  scheduleChartAnimationFrame?: (callback: FrameRequestCallback) => number;
}

interface EChartsModuleLike {
  init: typeof import("echarts").init;
  connect?: (group: string) => void;
  disconnect?: (group: string) => void;
}

interface BoxZoomSelection {
  leftPx: number;
  widthPx: number;
  topPx: number;
  heightPx: number;
}

interface ActivePointerDrag {
  mode: "y1" | "y2" | "x" | "pan2d" | "cursor-a" | "cursor-b" | "box-zoom";
  startX: number;
  startY: number;
  startLocalX: number;
  xBounds: [number, number] | null;
  y1Bounds: [number, number] | null;
  y2Bounds: [number, number] | null;
  geom: ReturnType<typeof estimateChartPlotGeometry>;
}

export interface EChartsCanvasSurfaceProps {
  children?: ReactNode;
  diagnostics?: {
    instanceCreated?: (instance: ChartRendererInstance) => void | (() => void);
    instanceDisposed?: () => void;
    modelUpdated?: (model: ChartRenderModel) => void;
    setOption?: () => void;
    resized?: () => void;
  };
  className?: string;
  exportRef?: MutableRefObject<ChartRendererOwner | null>;
  fitRequest?: number;
  initialRange?: { fromValue: number; toValue: number } | null;
  model: ChartRenderModel;
  /** Synchronized ECharts connection group id (`echarts.connect(syncGroupId)`). */
  syncGroupId?: string;
  /** Convenience overrides merged onto `model` when supplied directly on the surface. */
  yScale?: ChartYScaleMode;
  twinY?: boolean;
  xDomain?: ChartAxisDomain | null;
  y1Domain?: ChartAxisDomain | null;
  y2Domain?: ChartAxisDomain | null;
  stageMarkers?: readonly ChartStageMarker[];
  deltaCursors?: ChartDeltaCursors | null;
  highlightedSeriesId?: string | null;
  singleSeriesAreaFill?: boolean;
  hideXLabels?: boolean;
  /** Enable click-drag horizontal box-zoom on plot area (emits `onAxisRangeChange`). */
  enableBoxZoom?: boolean;
  onClick?: (event: unknown) => void;
  onDataZoom?: (event: unknown) => void;
  onDoubleClick?: (event: unknown) => void;
  /** Emits real physical `{ xSI, ySI, unit, xUnit, seriesId, seriesLabel, pointIndex, rowIndex, stageLabel }`. */
  onPointClick?: (point: ChartPointSelectionPayload) => void;
  /** Alias of `onPointClick` emitting the same real physical point payload. */
  onPointSelect?: (point: ChartPointSelectionPayload) => void;
  /** Emitted when dragging/wheeling X, Y1, or Y2 axes or completing a box-zoom. */
  onAxisRangeChange?: (range: ChartAxisRangeChangePayload) => void;
  /** Emitted on double-click of Y1, Y2, X axis gutter, or plot area. */
  onResetZoom?: (axis: "all" | "x" | "y1" | "y2") => void;
  /** Emitted when dragging A or B delta cursor across the plot area. */
  onCursorChange?: (cursor: "a" | "b", xSI: number) => void;
  onRendererReady?: () => void;
  onRendererError?: () => void;
  presentation?: ChartDataPresentationState;
  ownerStatus?: string;
}

export function EChartsCanvasSurface({
  children,
  className = "fm-analysis-plots__echarts",
  deltaCursors,
  enableBoxZoom = false,
  fitRequest = 0,
  hideXLabels,
  highlightedSeriesId,
  initialRange,
  model,
  onAxisRangeChange,
  onClick,
  onCursorChange,
  onDataZoom,
  onDoubleClick,
  onPointClick,
  onPointSelect,
  onRendererReady,
  onRendererError,
  onResetZoom,
  presentation,
  ownerStatus,
  singleSeriesAreaFill,
  stageMarkers,
  syncGroupId,
  twinY,
  xDomain,
  y1Domain,
  y2Domain,
  yScale,
  diagnostics,
  exportRef,
}: EChartsCanvasSurfaceProps) {
  const effectiveModel = useMemo<ChartRenderModel>(() => {
    const hasOverrides =
      yScale !== undefined ||
      twinY !== undefined ||
      xDomain !== undefined ||
      y1Domain !== undefined ||
      y2Domain !== undefined ||
      stageMarkers !== undefined ||
      deltaCursors !== undefined ||
      highlightedSeriesId !== undefined ||
      singleSeriesAreaFill !== undefined ||
      hideXLabels !== undefined;
    if (!hasOverrides) return model;
    return {
      ...model,
      ...(yScale !== undefined ? { yScale } : {}),
      ...(twinY !== undefined ? { twinY } : {}),
      ...(xDomain !== undefined ? { xDomain } : {}),
      ...(y1Domain !== undefined ? { y1Domain } : {}),
      ...(y2Domain !== undefined ? { y2Domain } : {}),
      ...(stageMarkers !== undefined ? { stageMarkers } : {}),
      ...(deltaCursors !== undefined ? { deltaCursors } : {}),
      ...(highlightedSeriesId !== undefined ? { highlightedSeriesId } : {}),
      ...(singleSeriesAreaFill !== undefined ? { singleSeriesAreaFill } : {}),
      ...(hideXLabels !== undefined ? { hideXLabels } : {}),
    };
  }, [
    deltaCursors,
    hideXLabels,
    highlightedSeriesId,
    model,
    singleSeriesAreaFill,
    stageMarkers,
    twinY,
    xDomain,
    y1Domain,
    y2Domain,
    yScale,
  ]);

  const elementRef = useRef<HTMLDivElement | null>(null);
  const modelRef = useRef(effectiveModel);
  const initialRangeRef = useRef(initialRange);
  const previousInitialRangeRef = useRef(initialRange);
  const syncGroupIdRef = useRef(syncGroupId);
  const ownerRef = useRef<ChartRendererOwner | null>(null);
  const instanceRef = useRef<ChartRendererInstance | null>(null);
  const echartsModuleRef = useRef<EChartsModuleLike | null>(null);
  const tokensRef = useRef<FullmagChartTokens | null>(null);
  const dragRef = useRef<ActivePointerDrag | null>(null);
  const [boxZoomOverlay, setBoxZoomOverlay] = useState<BoxZoomSelection | null>(null);
  const [hoverZone, setHoverZone] = useState<ChartInteractionZone>("plot");
  const callbacksRef = useRef({
    diagnostics,
    onAxisRangeChange,
    onClick,
    onCursorChange,
    onDataZoom,
    onDoubleClick,
    onPointClick,
    onPointSelect,
    onRendererReady,
    onRendererError,
    onResetZoom,
  });
  const [rendererStatus, setRendererStatus] = useReducer(
    (_: "loading" | "ready" | "error", next: "loading" | "ready" | "error") =>
      next,
    "loading",
  );

  useEffect(() => {
    modelRef.current = effectiveModel;
  }, [effectiveModel]);
  useEffect(() => {
    initialRangeRef.current = initialRange;
  }, [initialRange]);
  useEffect(() => {
    syncGroupIdRef.current = syncGroupId;
  }, [syncGroupId]);
  useEffect(() => {
    callbacksRef.current = {
      diagnostics,
      onAxisRangeChange,
      onClick,
      onCursorChange,
      onDataZoom,
      onDoubleClick,
      onPointClick,
      onPointSelect,
      onRendererReady,
      onRendererError,
      onResetZoom,
    };
  }, [
    diagnostics,
    onAxisRangeChange,
    onClick,
    onCursorChange,
    onDataZoom,
    onDoubleClick,
    onPointClick,
    onPointSelect,
    onRendererReady,
    onRendererError,
    onResetZoom,
  ]);

  useEffect(() => {
    const element = elementRef.current;
    if (!element) return;
    let cancelled = false;
    let frame = 0;
    let observer: ResizeObserver | null = null;
    const listeners: ChartRendererListeners = {
      click: (event) => {
        callbacksRef.current.onClick?.(event);
        if (callbacksRef.current.onPointClick || callbacksRef.current.onPointSelect) {
          const payload = resolvePointSelectionFromEvent(event, modelRef.current);
          if (payload) {
            callbacksRef.current.onPointClick?.(payload);
            callbacksRef.current.onPointSelect?.(payload);
          }
        }
      },
      dataZoom: (event) => callbacksRef.current.onDataZoom?.(event),
      dblclick: (event) => {
        callbacksRef.current.onDoubleClick?.(event);
      },
    };

    void import("echarts")
      .then((echarts) => {
        if (cancelled) return;
        const echartsMod = echarts as unknown as EChartsModuleLike;
        echartsModuleRef.current = echartsMod;
        let disposeInstanceDiagnostics: (() => void) | null = null;
        const owner = createChartRendererOwner(
          {
            init: (target) => {
              const instance = echarts.init(target, undefined, {
                renderer: "canvas",
              }) as ECharts;
              instanceRef.current = instance;
              if (syncGroupIdRef.current) {
                instance.group = syncGroupIdRef.current;
                if (typeof echartsMod.connect === "function") {
                  echartsMod.connect(syncGroupIdRef.current);
                }
              }
              const diagnosticCleanup =
                callbacksRef.current.diagnostics?.instanceCreated?.(instance);
              disposeInstanceDiagnostics =
                typeof diagnosticCleanup === "function" ? diagnosticCleanup : null;
              return instance;
            },
          },
          listeners,
        );
        ownerRef.current = owner;
        if (exportRef) exportRef.current = owner;

        // Resolve tokens once at mount
        tokensRef.current = resolveChartTokens(element);

        owner.mount(element);
        owner.update(modelRef.current, tokensRef.current ?? undefined);
        if (initialRangeRef.current) {
          owner.setRange(initialRangeRef.current.fromValue, initialRangeRef.current.toValue);
        }
        callbacksRef.current.diagnostics?.modelUpdated?.(modelRef.current);
        callbacksRef.current.diagnostics?.setOption?.();
        callbacksRef.current.onRendererReady?.();

        // Track theme changes via MutationObserver on <html data-theme>
        const htmlElement = element.ownerDocument?.documentElement;
        let themeObserver: MutationObserver | null = null;
        if (htmlElement) {
          themeObserver = new MutationObserver(() => {
            tokensRef.current = resolveChartTokens(element);
            owner.update(modelRef.current, tokensRef.current);
            callbacksRef.current.diagnostics?.modelUpdated?.(modelRef.current);
            callbacksRef.current.diagnostics?.setOption?.();
          });
          themeObserver.observe(htmlElement, {
            attributeFilter: ["data-theme"],
            attributes: true,
          });
        }

        observer = new ResizeObserver(() => {
          cancelAnimationFrame(frame);
          frame = scheduleChartAnimationFrame(() => {
            callbacksRef.current.diagnostics?.resized?.();
            owner.resize();
          });
        });
        observer.observe(element);
        setRendererStatus("ready");

        // Extend cleanup to include theme observer & sync group detach
        const origDispose = owner.dispose.bind(owner);
        owner.dispose = () => {
          themeObserver?.disconnect();
          disposeInstanceDiagnostics?.();
          disposeInstanceDiagnostics = null;
          if (instanceRef.current) {
            instanceRef.current.group = "";
          }
          instanceRef.current = null;
          origDispose();
          callbacksRef.current.diagnostics?.instanceDisposed?.();
        };
      })
      .catch(() => {
        if (!cancelled) {
          setRendererStatus("error");
          callbacksRef.current.onRendererError?.();
        }
      });

    return () => {
      cancelled = true;
      observer?.disconnect();
      cancelAnimationFrame(frame);
      ownerRef.current?.dispose();
      ownerRef.current = null;
      if (exportRef) exportRef.current = null;
    };
  }, [exportRef]);

  // Dynamically sync `echarts.connect(syncGroupId)` when `syncGroupId` changes after mount
  useEffect(() => {
    const instance = instanceRef.current;
    const echartsMod = echartsModuleRef.current;
    if (!instance) return;
    if (syncGroupId) {
      instance.group = syncGroupId;
      if (typeof echartsMod?.connect === "function") {
        echartsMod.connect(syncGroupId);
      }
    } else {
      instance.group = "";
    }
  }, [syncGroupId]);

  useEffect(() => {
    ownerRef.current?.update(effectiveModel, tokensRef.current ?? undefined);
    if (ownerRef.current) {
      callbacksRef.current.diagnostics?.modelUpdated?.(effectiveModel);
      callbacksRef.current.diagnostics?.setOption?.();
    }
  }, [effectiveModel]);

  useEffect(() => {
    if (fitRequest > 0) ownerRef.current?.fitView();
  }, [fitRequest]);
  useEffect(() => {
    const previousRange = previousInitialRangeRef.current;
    if (initialRange) {
      ownerRef.current?.setRange(initialRange.fromValue, initialRange.toValue);
    } else if (previousRange) {
      ownerRef.current?.fitView();
    }
    previousInitialRangeRef.current = initialRange;
  }, [initialRange]);

  const pixelToXSI = useCallback(
    (localX: number, geom: ReturnType<typeof estimateChartPlotGeometry>, xBounds: [number, number] | null): number | null => {
      const instance = instanceRef.current;
      if (typeof instance?.convertFromPixel === "function") {
        const converted = instance.convertFromPixel({ gridIndex: 0 }, [localX, geom.padT + 1]);
        if (Array.isArray(converted) && typeof converted[0] === "number" && Number.isFinite(converted[0])) {
          return converted[0];
        }
      }
      if (!xBounds) return null;
      const plotW = Math.max(1, geom.width - geom.padL - geom.padR);
      const frac = Math.max(0, Math.min(1, (localX - geom.padL) / plotW));
      return xBounds[0] + frac * (xBounds[1] - xBounds[0]);
    },
    [],
  );

  const hasDirectInteractions = Boolean(
    onAxisRangeChange || onResetZoom || onCursorChange || enableBoxZoom,
  );

  const handlePointerDown = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      if (!hasDirectInteractions || event.button !== 0) return;
      const target = elementRef.current;
      if (!target) return;
      const rect = target.getBoundingClientRect();
      if (rect.width < 20 || rect.height < 20) return;
      const localX = event.clientX - rect.left;
      const localY = event.clientY - rect.top;
      const currentModel = modelRef.current;
      const geom = estimateChartPlotGeometry(rect.width, rect.height, currentModel);
      const zone = hitChartInteractionZone(localX, localY, geom);
      const dataBounds = computeSeriesDataBounds(currentModel);
      const y1Log = (currentModel.yAxes[0]?.scale ?? currentModel.yScale) === "log";
      const y2Log = currentModel.yAxes[1]?.scale === "log";
      const xBounds = resolveEffectiveDomain(
        currentModel.xDomain ?? currentModel.xAxis.domain,
        initialRangeRef.current
          ? [initialRangeRef.current.fromValue, initialRangeRef.current.toValue]
          : dataBounds.x,
        false,
      );
      const y1Bounds = resolveEffectiveDomain(
        currentModel.y1Domain ?? currentModel.yAxes[0]?.domain,
        dataBounds.y1,
        y1Log,
      );
      const y2Bounds = resolveEffectiveDomain(
        currentModel.y2Domain ?? currentModel.yAxes[1]?.domain,
        dataBounds.y2,
        y2Log,
      );

      let mode: ActivePointerDrag["mode"] | null = null;
      if (zone === "y1" && onAxisRangeChange && y1Bounds) {
        mode = "y1";
      } else if (zone === "y2" && onAxisRangeChange && y2Bounds) {
        mode = "y2";
      } else if (zone === "x" && onAxisRangeChange && xBounds) {
        mode = "x";
      } else if (zone === "plot" && event.shiftKey && onAxisRangeChange && xBounds) {
        mode = "pan2d";
      } else if (
        zone === "plot" &&
        currentModel.deltaCursors?.enabled &&
        onCursorChange &&
        xBounds
      ) {
        const clickedX = pixelToXSI(localX, geom, xBounds);
        if (clickedX !== null) {
          const distA = Math.abs(clickedX - currentModel.deltaCursors.a);
          const distB = Math.abs(clickedX - currentModel.deltaCursors.b);
          mode = distA <= distB ? "cursor-a" : "cursor-b";
          onCursorChange(mode === "cursor-a" ? "a" : "b", clickedX);
        }
      } else if (zone === "plot" && enableBoxZoom && onAxisRangeChange && xBounds) {
        mode = "box-zoom";
      }

      if (!mode) return;
      event.currentTarget.setPointerCapture?.(event.pointerId);
      dragRef.current = {
        mode,
        startX: event.clientX,
        startY: event.clientY,
        startLocalX: localX,
        xBounds,
        y1Bounds,
        y2Bounds,
        geom,
      };
    },
    [enableBoxZoom, hasDirectInteractions, onAxisRangeChange, onCursorChange, pixelToXSI],
  );

  const handlePointerMove = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      if (!hasDirectInteractions) return;
      const target = elementRef.current;
      if (!target) return;
      const rect = target.getBoundingClientRect();
      if (rect.width < 20 || rect.height < 20) return;
      const localX = event.clientX - rect.left;
      const localY = event.clientY - rect.top;
      const currentModel = modelRef.current;

      const drag = dragRef.current;
      if (!drag) {
        const geom = estimateChartPlotGeometry(rect.width, rect.height, currentModel);
        const zone = hitChartInteractionZone(localX, localY, geom);
        setHoverZone((prev) => (prev === zone ? prev : zone));
        return;
      }

      const dx = event.clientX - drag.startX;
      const dy = event.clientY - drag.startY;
      const plotW = Math.max(24, drag.geom.width - drag.geom.padL - drag.geom.padR);
      const plotH = Math.max(24, drag.geom.height - drag.geom.padT - drag.geom.padB);
      const y1Log = (currentModel.yAxes[0]?.scale ?? currentModel.yScale) === "log";
      const y2Log = currentModel.yAxes[1]?.scale === "log";

      if ((drag.mode === "y1" || drag.mode === "pan2d") && drag.y1Bounds) {
        const nextY1 = computeAxisPan(drag.y1Bounds[0], drag.y1Bounds[1], dy, plotH, {
          isLog: y1Log,
        });
        callbacksRef.current.onAxisRangeChange?.({ axis: "y1", min: nextY1.min, max: nextY1.max });
      }
      if (drag.mode === "y2" && drag.y2Bounds) {
        const nextY2 = computeAxisPan(drag.y2Bounds[0], drag.y2Bounds[1], dy, plotH, {
          isLog: y2Log,
        });
        callbacksRef.current.onAxisRangeChange?.({ axis: "y2", min: nextY2.min, max: nextY2.max });
      }
      if ((drag.mode === "x" || drag.mode === "pan2d") && drag.xBounds) {
        const nextX = computeAxisPan(drag.xBounds[0], drag.xBounds[1], dx, plotW, {
          invert: true,
        });
        callbacksRef.current.onAxisRangeChange?.({ axis: "x", min: nextX.min, max: nextX.max });
      }
      if (drag.mode === "cursor-a" || drag.mode === "cursor-b") {
        const nextX = pixelToXSI(localX, drag.geom, drag.xBounds);
        if (nextX !== null) {
          callbacksRef.current.onCursorChange?.(
            drag.mode === "cursor-a" ? "a" : "b",
            nextX,
          );
        }
      }
      if (drag.mode === "box-zoom") {
        const clampedStart = Math.max(drag.geom.padL, Math.min(drag.geom.width - drag.geom.padR, drag.startLocalX));
        const clampedCur = Math.max(drag.geom.padL, Math.min(drag.geom.width - drag.geom.padR, localX));
        const leftPx = Math.min(clampedStart, clampedCur);
        const widthPx = Math.abs(clampedCur - clampedStart);
        if (widthPx > 4) {
          setBoxZoomOverlay({
            leftPx,
            widthPx,
            topPx: drag.geom.padT,
            heightPx: plotH,
          });
        } else {
          setBoxZoomOverlay(null);
        }
      }
    },
    [hasDirectInteractions, pixelToXSI],
  );

  const handlePointerUp = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      const drag = dragRef.current;
      dragRef.current = null;
      if (!drag) return;
      if (drag.mode === "box-zoom") {
        const target = elementRef.current;
        setBoxZoomOverlay(null);
        if (target && drag.xBounds) {
          const rect = target.getBoundingClientRect();
          const endLocalX = event.clientX - rect.left;
          if (Math.abs(endLocalX - drag.startLocalX) > 10) {
            const x0 = pixelToXSI(drag.startLocalX, drag.geom, drag.xBounds);
            const x1 = pixelToXSI(endLocalX, drag.geom, drag.xBounds);
            if (x0 !== null && x1 !== null && Math.abs(x1 - x0) > 0) {
              callbacksRef.current.onAxisRangeChange?.({
                axis: "x",
                min: Math.min(x0, x1),
                max: Math.max(x0, x1),
              });
            }
          }
        }
      }
    },
    [pixelToXSI],
  );

  const handleWheel = useCallback(
    (event: ReactWheelEvent<HTMLDivElement>) => {
      if (!onAxisRangeChange) return;
      const target = elementRef.current;
      if (!target) return;
      const rect = target.getBoundingClientRect();
      if (rect.width < 20 || rect.height < 20) return;
      const localX = event.clientX - rect.left;
      const localY = event.clientY - rect.top;
      const currentModel = modelRef.current;
      const geom = estimateChartPlotGeometry(rect.width, rect.height, currentModel);
      const zone = hitChartInteractionZone(localX, localY, geom);
      const isAltPlotZoom = zone === "plot" && event.altKey;
      if (zone === "plot" && !isAltPlotZoom) return;

      const dataBounds = computeSeriesDataBounds(currentModel);
      const zoomFactor = event.deltaY < 0 ? 0.82 : 1.22;
      const plotW = Math.max(24, geom.width - geom.padL - geom.padR);
      const plotH = Math.max(24, geom.height - geom.padT - geom.padB);

      if (zone === "y1" || isAltPlotZoom) {
        const y1Log = (currentModel.yAxes[0]?.scale ?? currentModel.yScale) === "log";
        const y1Bounds = resolveEffectiveDomain(
          currentModel.y1Domain ?? currentModel.yAxes[0]?.domain,
          dataBounds.y1,
          y1Log,
        );
        if (!y1Bounds) return;
        event.preventDefault();
        const anchorFrac = 1 - Math.max(0, Math.min(1, (localY - geom.padT) / plotH));
        const nextY1 = computeAxisZoom(y1Bounds[0], y1Bounds[1], anchorFrac, zoomFactor, {
          isLog: y1Log,
        });
        onAxisRangeChange({ axis: "y1", min: nextY1.min, max: nextY1.max });
      } else if (zone === "y2") {
        const y2Log = currentModel.yAxes[1]?.scale === "log";
        const y2Bounds = resolveEffectiveDomain(
          currentModel.y2Domain ?? currentModel.yAxes[1]?.domain,
          dataBounds.y2,
          y2Log,
        );
        if (!y2Bounds) return;
        event.preventDefault();
        const anchorFrac = 1 - Math.max(0, Math.min(1, (localY - geom.padT) / plotH));
        const nextY2 = computeAxisZoom(y2Bounds[0], y2Bounds[1], anchorFrac, zoomFactor, {
          isLog: y2Log,
        });
        onAxisRangeChange({ axis: "y2", min: nextY2.min, max: nextY2.max });
      } else if (zone === "x") {
        const xBounds = resolveEffectiveDomain(
          currentModel.xDomain ?? currentModel.xAxis.domain,
          initialRangeRef.current
            ? [initialRangeRef.current.fromValue, initialRangeRef.current.toValue]
            : dataBounds.x,
          false,
        );
        if (!xBounds) return;
        event.preventDefault();
        const anchorFrac = Math.max(0, Math.min(1, (localX - geom.padL) / plotW));
        const nextX = computeAxisZoom(xBounds[0], xBounds[1], anchorFrac, zoomFactor);
        onAxisRangeChange({ axis: "x", min: nextX.min, max: nextX.max });
      }
    },
    [onAxisRangeChange],
  );

  const handleDoubleClick = useCallback(
    (event: ReactMouseEvent<HTMLDivElement>) => {
      if (!onResetZoom) return;
      const target = elementRef.current;
      if (!target) return;
      const rect = target.getBoundingClientRect();
      const geom = estimateChartPlotGeometry(rect.width, rect.height, modelRef.current);
      const zone = hitChartInteractionZone(
        event.clientX - rect.left,
        event.clientY - rect.top,
        geom,
      );
      if (zone === "y1" || zone === "y2") {
        onResetZoom(zone);
      } else {
        ownerRef.current?.fitView();
        onResetZoom("all");
      }
    },
    [onResetZoom],
  );

  const hasRenderableData = effectiveModel.series.some((series) => series.points.length > 0);
  const blocksPlot =
    presentation?.kind === "initial-loading" ||
    presentation?.kind === "error" ||
    presentation?.kind === "unsupported";
  const keepCanvas = hasRenderableData && !blocksPlot;
  const status = surfaceStatus(effectiveModel, rendererStatus, presentation);
  const accessibleLabel = `${effectiveModel.ariaLabel}. X axis ${accessibleAxisLabel(effectiveModel.xAxis)}. Y axes ${effectiveModel.yAxes.map(accessibleAxisLabel).join(", ")}.`;
  const cursorStyle = hasDirectInteractions
    ? hoverZone === "y1" || hoverZone === "y2"
      ? "ns-resize"
      : hoverZone === "x"
        ? "ew-resize"
        : undefined
    : undefined;

  return (
    <div
      aria-describedby={`${effectiveModel.key}-summary`}
      aria-label={accessibleLabel}
      className="fm-analysis-chart-surface"
      data-axis-hover={hasDirectInteractions && hoverZone !== "plot" ? hoverZone : undefined}
      data-status={ownerStatus}
      onDoubleClick={hasDirectInteractions ? handleDoubleClick : undefined}
      onPointerDown={hasDirectInteractions ? handlePointerDown : undefined}
      onPointerLeave={hasDirectInteractions ? () => {
        if (!dragRef.current) setHoverZone("plot");
      } : undefined}
      onPointerMove={hasDirectInteractions ? handlePointerMove : undefined}
      onPointerUp={hasDirectInteractions ? handlePointerUp : undefined}
      onWheel={hasDirectInteractions ? handleWheel : undefined}
      role="img"
      style={cursorStyle ? { cursor: cursorStyle } : undefined}
    >
      <div
        ref={elementRef}
        className={className}
        data-chart-model-key={effectiveModel.key}
        data-retained={keepCanvas ? "true" : undefined}
      />
      {boxZoomOverlay ? (
        <div
          aria-hidden="true"
          className="fm-chart-axis-box-zoom"
          style={{
            left: `${boxZoomOverlay.leftPx}px`,
            top: `${boxZoomOverlay.topPx}px`,
            width: `${boxZoomOverlay.widthPx}px`,
            height: `${boxZoomOverlay.heightPx}px`,
          }}
        />
      ) : null}
      <p className="fm-visually-hidden" id={`${effectiveModel.key}-summary`}>
        {effectiveModel.ariaLabel}. {effectiveModel.series.length} series and {effectiveModel.series.reduce((count, series) => count + series.points.length, 0)} plotted points.
        {effectiveModel.statusMessage ? ` ${effectiveModel.statusMessage}.` : ""}
      </p>
      {status ? (
        <div className="fm-analysis-plots__chart-empty" role={status.role}>
          {status.label}
        </div>
      ) : null}
      {children}
    </div>
  );
}

function scheduleChartAnimationFrame(callback: FrameRequestCallback): number {
  const runtime = (
    globalThis as typeof globalThis & {
      __FULLMAG_CHART_AUDIT_RUNTIME__?: ChartAuditRuntime;
    }
  ).__FULLMAG_CHART_AUDIT_RUNTIME__;
  return runtime?.scheduleChartAnimationFrame?.(callback) ?? requestAnimationFrame(callback);
}

function accessibleAxisLabel(axis: { label: string; unit: string }): string {
  const baseLabel = parseLabelAndUnit(axis.label, axis.unit).baseLabel;
  return axis.unit ? `${baseLabel} [${axis.unit}]` : baseLabel;
}

function surfaceStatus(
  model: ChartRenderModel,
  rendererStatus: "loading" | "ready" | "error",
  presentation?: ChartDataPresentationState,
): { label: string; role: "alert" | "status" } | null {
  if (presentation) {
    if (rendererStatus === "error") {
      return { label: "Chart renderer unavailable", role: "alert" };
    }
    if (presentation.kind === "error") {
      return { label: presentation.error.message, role: "alert" };
    }
    if (presentation.kind === "unsupported") {
      return { label: presentation.reason, role: "status" };
    }
    if (presentation.kind === "initial-loading") {
      return { label: model.statusMessage ?? "Loading chart samples", role: "status" };
    }
    if (presentation.kind === "empty") {
      return { label: model.statusMessage ?? "No chart samples", role: "status" };
    }
    return null;
  }
  if (model.status === "error" || rendererStatus === "error") {
    return {
      label: model.statusMessage ?? "Chart renderer unavailable",
      role: "alert",
    };
  }
  if (model.status === "unsupported") {
    return { label: model.statusMessage ?? "Chart unsupported", role: "status" };
  }
  if (
    model.status === "empty" ||
    model.series.every((series) => series.points.length === 0)
  ) {
    return { label: model.statusMessage ?? "No chart samples", role: "status" };
  }
  if (
    rendererStatus === "loading" &&
    model.status === "ready" &&
    model.series.some((series) => series.points.length > 0)
  ) {
    return null;
  }
  if (model.status === "loading" || rendererStatus === "loading") {
    return {
      label: model.statusMessage ?? "Loading chart renderer",
      role: "status",
    };
  }
  if (model.status === "stale" || model.status === "degraded") {
    return {
      label: model.statusMessage ?? "Chart data is degraded",
      role: "status",
    };
  }
  return null;
}
