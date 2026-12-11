"use client";

import {
  useEffect,
  useMemo,
  useState,
  type DragEvent as ReactDragEvent,
  type MouseEvent as ReactMouseEvent,
} from "react";
import {
  ArrowLeftRight,
  EyeOff,
  GripVertical,
  Maximize2,
  Minimize2,
} from "lucide-react";

import type { ChartDataPresentationState } from "@/shared/analysis-charts/chartPresentationState";
import type { ChartExportRequest } from "@/shared/analysis-charts/chartExport";
import type {
  ChartAxisDomain,
  ChartAxisRangeChangePayload,
  ChartAxisSlot,
  ChartDeltaCursors,
  ChartPointSelectionPayload,
  ChartReferenceLine,
  ChartRenderModel,
  ChartStageMarker,
  ChartTwinXAxis,
} from "@/shared/analysis-charts/chartRenderer";
import type { ChartColorName } from "@/shared/analysis-charts/fullmagChartTokens";
import type { InteractiveChartSurfaceIdentity } from "@/shared/analysis-charts/interactiveChartModel";
import { InteractiveChartSurface } from "@/shared/analysis-charts/InteractiveChartSurface";
import type { ChartSeries } from "@/shared/domain/analysis/chartSeries";
import { convertFieldOrFluxValue } from "@/shared/domain/analysis/chartUnits";

import {
  buildLiveChartColorMap,
  canonicalLiveChartColumnKey,
  formatLiveScientificNumber,
  liveChartPhysicsSymbol,
} from "../liveChartsPresentation";
import {
  getPaneUiState,
  liveChartsUiStore,
  useLiveChartsUiSelector,
  type LiveChartChannelDropZone,
  type LiveChartPaneKey,
  type LiveChartWindowId,
} from "../liveChartsUiStore";
import type { LiveChartPointDetails } from "../liveChartsViewTypes";
import { LiveChartAxesPopover } from "./LiveChartAxesPopover";
import {
  applyLiveChartTransforms,
  buildParametricXYSeries,
  measureLiveChartPane,
  liveChartTwinXSamples,
} from "./LiveChartSurface.model";

export interface LiveChartPaneCardProps {
  paneKey: LiveChartPaneKey;
  windowId?: LiveChartWindowId;
  paneCode?: string;
  title: string;
  hero?: boolean;
  span?: 1 | 2;
  isCustom?: boolean;
  splitPrimary?: boolean;
  subtitleBadge?: string | null;
  allSeries: readonly ChartSeries[];
  /** Full catalog of available scalar series for parametric X-Y, Twin X, and channel DnD lookup. */
  allAvailableSeries?: readonly ChartSeries[];
  visibleSeries: readonly ChartSeries[];
  selectedSeriesIds: readonly string[];
  dataExportModel: ChartRenderModel;
  surface: InteractiveChartSurfaceIdentity;
  presentation: ChartDataPresentationState;
  fitRequest: number;
  initialRange?: { fromValue: number; toValue: number } | null;
  requestedExportRequest?: ChartExportRequest | null;
  xAxisId: string;
  xAxisLabel: string;
  xExtent: readonly [number, number] | null;
  stageMarkers?: readonly ChartStageMarker[];
  deltaCursors?: ChartDeltaCursors | null;
  syncGroupId?: string;
  hideXLabels?: boolean;
  allowTwinY?: boolean;
  defaultRightKeys?: readonly string[];
  allowMagnitudeLock?: boolean;
  allowLogToggle?: boolean;
  unitCycleOptions?: readonly string[];
  staticUnitTag?: string | null;
  extraAction?: { label: string; title: string; onClick: () => void } | null;
  canExpand?: boolean;
  canDrag?: boolean;
  canHide?: boolean;
  canSpanToggle?: boolean;
  onChartSelected?: () => void;
  onPaneDragEnd?: () => void;
  onSeriesChange: (ids: string[]) => void;
  /** Optional overview-mode per-series toggle/solo callback. */
  onToggleSeries?: (seriesId: string, solo: boolean) => void;
  onPointSelected: (
    seriesId: string,
    pointIndex: number,
    revision: string | number,
    details?: LiveChartPointDetails,
  ) => void;
  onRangeSelected: (fromSI: number, toSI: number) => void;
  onFit: () => void;
  onRequestedExportHandled: () => void;
  onRequestedExportFailed?: () => void;
}

const EMPHASIZED_KEYS = new Set([
  "mz",
  "e_total",
  "total",
  "max_torque_apm",
  "max_torque",
]);

function defaultCodeForWindowId(id: LiveChartWindowId): string {
  switch (id) {
    case "mag":
      return "P1";
    case "energy":
      return "P2";
    case "conv":
      return "P3";
    case "dt":
      return "P4";
    case "hysteresis":
      return "HY";
    case "fmr":
      return "FM";
    default: {
      const match = /^custom:(p\d+)$/i.exec(id);
      return match?.[1] ? match[1].toUpperCase() : "P*";
    }
  }
}

function isInteractiveTarget(
  target: EventTarget | null,
  includePopovers = true,
): boolean {
  if (!(target instanceof Element)) return false;
  if (
    target.closest("button") ||
    target.closest("input") ||
    target.closest("select")
  ) {
    return true;
  }
  if (!includePopovers) return false;
  return Boolean(
    target.closest("a") ||
      target.closest('[role="button"]') ||
      target.closest('[data-slot="popover-content"]'),
  );
}

function findMatchingSeries(
  catalog: readonly ChartSeries[],
  targetId: string | null | undefined,
): ChartSeries | undefined {
  if (!targetId) return undefined;
  const normalized = targetId.trim().toLowerCase();
  return catalog.find(
    (entry) =>
      entry.id === targetId ||
      entry.columnId === targetId ||
      entry.quantity === targetId ||
      canonicalLiveChartColumnKey(entry) === normalized,
  );
}

function parseChannelTransferId(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (trimmed.startsWith("pane:")) return null;
  return trimmed.startsWith("channel:") ? trimmed.slice("channel:".length) : trimmed;
}

function computeSeriesRange(
  series: readonly ChartSeries[],
  isLog: boolean,
  axis: "x" | "y" = "y",
): readonly [number, number] | null {
  let min = Number.POSITIVE_INFINITY;
  let max = Number.NEGATIVE_INFINITY;
  for (const entry of series) {
    for (const pt of entry.points) {
      const value = pt[axis];
      if (!Number.isFinite(value) || (isLog && value <= 0)) continue;
      if (value < min) min = value;
      if (value > max) max = value;
    }
  }
  return Number.isFinite(min) && Number.isFinite(max) ? [min, max] : null;
}

function toAxisDomain(
  domain: readonly [number, number] | null,
): ChartAxisDomain | null {
  if (!domain) return null;
  return { min: domain[0], max: domain[1] };
}

/**
 * Glass Chart Window Card with full-header macOS Sequoia window drag,
 * click-to-select study-hue highlight, 4-zone channel Drag & Drop overlay,
 * active mode badges, and full Wave 1 transform/parametric/Twin-X wiring.
 */
export function LiveChartPaneCard({
  allAvailableSeries,
  allSeries,
  allowLogToggle = false,
  allowMagnitudeLock = false,
  allowTwinY = false,
  canDrag = false,
  canExpand = true,
  canHide = false,
  canSpanToggle = false,
  dataExportModel,
  defaultRightKeys = [],
  deltaCursors = null,
  extraAction = null,
  fitRequest,
  hero = false,
  hideXLabels = false,
  initialRange = null,
  isCustom = false,
  onChartSelected,
  onFit,
  onPaneDragEnd,
  onPointSelected,
  onRangeSelected,
  onRequestedExportFailed,
  onRequestedExportHandled,
  onSeriesChange,
  onToggleSeries,
  paneCode,
  paneKey,
  presentation,
  requestedExportRequest = null,
  selectedSeriesIds,
  span,
  splitPrimary = false,
  stageMarkers,
  staticUnitTag = null,
  subtitleBadge = null,
  surface,
  syncGroupId = "live-charts-sync",
  title,
  unitCycleOptions,
  visibleSeries,
  windowId,
  xAxisId,
  xAxisLabel,
  xExtent,
}: LiveChartPaneCardProps) {
  const resolvedWindowId: LiveChartWindowId = windowId ?? paneKey;
  const resolvedPaneCode = paneCode ?? defaultCodeForWindowId(resolvedWindowId);
  const effectiveSpan: 1 | 2 = span ?? (hero ? 2 : 1);
  const isSpecialStudyPane = paneKey === "hysteresis" || paneKey === "fmr";

  const paneUi = useLiveChartsUiSelector((state) =>
    getPaneUiState(state, resolvedWindowId),
  );
  const hoveredSeriesId = useLiveChartsUiSelector((state) => state.hoveredSeriesId);
  const focusedWindowId = useLiveChartsUiSelector(
    (state) => state.focusedWindowId ?? state.focusedPaneId,
  );
  const selectedPaneId = useLiveChartsUiSelector((state) => state.selectedPaneId);
  const draggingPaneId = useLiveChartsUiSelector((state) => state.draggingPaneId);
  const draggingChannelId = useLiveChartsUiSelector(
    (state) => state.draggingChannelId,
  );
  const measureOpen = useLiveChartsUiSelector((state) => state.rightTool === "measure" && state.rightToolActive);
  const toolMode = useLiveChartsUiSelector((state) => state.toolMode);
  const xDomain = useLiveChartsUiSelector((state) => state.xDomain);

  const [paramRange, setParamRange] = useState<{ channel: string; range: [number, number] } | null>(null);
  const [paramFit, setParamFit] = useState(0);
  const [activeDropZone, setActiveDropZone] =
    useState<LiveChartChannelDropZone | null>(null);

  const isExpanded = focusedWindowId === resolvedWindowId;
  const isSelected = selectedPaneId === resolvedWindowId;
  const isBeingDragged = draggingPaneId === resolvedWindowId;
  const showChannelDropOverlay =
    draggingChannelId !== null && !isSpecialStudyPane;
  const rightSeriesSetForToggle = useMemo(
    () => new Set(paneUi.rightSeriesIds),
    [paneUi.rightSeriesIds],
  );
  const hasRightSeriesInPane = useMemo(
    () =>
      allSeries.some(
        (entry) =>
          rightSeriesSetForToggle.has(entry.id) ||
          rightSeriesSetForToggle.has(canonicalLiveChartColumnKey(entry)),
      ),
    [allSeries, rightSeriesSetForToggle],
  );
  const effectiveTwinY =
    (allowTwinY || isCustom || paneUi.twinY) &&
    paneUi.twinY &&
    (paneKey !== "conv" || hasRightSeriesInPane);
  const y2UsesLogScale =
    effectiveTwinY && paneKey === "conv" && paneUi.yScale === "log";
  const activeUnitOverride = paneUi.displayUnitOverride;
  const catalog = useMemo(
    () =>
      allAvailableSeries && allAvailableSeries.length > 0
        ? allAvailableSeries
        : allSeries,
    [allAvailableSeries, allSeries],
  );

  // 1. Explicit B = μ₀ H conversion when user switches torque from A/m to mT/T.
  const unitConvertedSeries = useMemo(() => {
    if (!activeUnitOverride) return visibleSeries;
    const wantsFlux = activeUnitOverride === "mT" || activeUnitOverride === "T";
    if (!wantsFlux) return visibleSeries;
    return visibleSeries.map((entry) => {
      if (
        entry.unit !== "A/m" &&
        entry.unit !== "kA/m" &&
        entry.unit !== "mA/m"
      ) {
        return entry;
      }
      return {
        ...entry,
        points: entry.points.map((pt) => ({
          ...pt,
          y: convertFieldOrFluxValue(pt.y, entry.unit, "T"),
        })),
        unit: "T",
      };
    });
  }, [activeUnitOverride, visibleSeries]);

  // 2. Non-invasive signal view transforms (baseline Δy₀, EMA, dy/dt, normalize).
  const transformedSeries = useMemo(
    () => applyLiveChartTransforms(unitConvertedSeries, paneUi.transforms),
    [paneUi.transforms, unitConvertedSeries],
  );

  // 3. Optional parametric X-Y coordinate alignment (`xAxisMode === "param"`).
  const isParametricXY = !isSpecialStudyPane && paneUi.xAxisMode === "param";
  const xParamSeries = useMemo(() => {
    if (!isParametricXY) return undefined;
    if (paneUi.xParamSeriesId) return findMatchingSeries(catalog, paneUi.xParamSeriesId);
    return (
      catalog.find((s) => /b_?ext|field|h_?ext/i.test(s.columnId ?? s.id)) ??
      catalog.find((s) => !visibleSeries.some((v) => v.id === s.id)) ??
      catalog[0]
    );
  }, [catalog, isParametricXY, paneUi.xParamSeriesId, visibleSeries]);

  const displaySeries = useMemo(
    () =>
      isParametricXY
        ? buildParametricXYSeries(transformedSeries, xParamSeries)
        : transformedSeries,
    [isParametricXY, transformedSeries, xParamSeries],
  );

  const paneXDomain = isParametricXY
    ? paramRange && paramRange.channel === xParamSeries?.id ? paramRange.range : null
    : xDomain;
  const paneXExtent = useMemo(() => isParametricXY ? computeSeriesRange(displaySeries, false, "x") : xExtent,
    [displaySeries, isParametricXY, xExtent]);

  const effectiveXAxisLabel = useMemo(() => {
    if (isParametricXY && xParamSeries) {
      const sym = liveChartPhysicsSymbol(xParamSeries).plain;
      return xParamSeries.unit && xParamSeries.unit !== "1"
        ? `${sym} [${xParamSeries.unit}]`
        : sym;
    }
    return isParametricXY ? "X" : xAxisLabel;
  }, [isParametricXY, xAxisLabel, xParamSeries]);

  useEffect(() => {
    if (!isSelected || !measureOpen || isParametricXY || !deltaCursors?.enabled ||
        !displaySeries.some((item) => item.points.length)) return;
    return liveChartsUiStore.publishPaneMeasurement(measureLiveChartPane(
      resolvedWindowId, xAxisId, displaySeries, deltaCursors.a, deltaCursors.b,
    ));
  }, [deltaCursors, displaySeries, isParametricXY, isSelected, measureOpen, resolvedWindowId, xAxisId]);

  // 4. Optional top Twin X2 axis (`paneUi.twinX`).
  const twinXAxis = useMemo<ChartTwinXAxis | null>(() => {
    if (isSpecialStudyPane || !paneUi.twinX) return null;
    const mode = paneUi.x2Mode ?? "step";
    const secondary = findMatchingSeries(catalog, mode);
    const isStep = mode === "step";
    const primaryUnit = visibleSeries[0]?.xUnit;
    let points: readonly { x: number; y: number }[];
    if (isStep && xAxisId === "step") {
      const source = isParametricXY ? xParamSeries : visibleSeries[0];
      points = source?.points.map((point) => ({ x: isParametricXY ? point.y : point.x, y: point.x })) ?? [];
    } else if (secondary && secondary.xUnit === primaryUnit) {
      points = isParametricXY ? buildParametricXYSeries([secondary], xParamSeries)[0]!.points : secondary.points;
    } else {
      return null;
    }
    const samples = liveChartTwinXSamples(isStep ? points.filter((p) => Number.isSafeInteger(p.y)) : points);
    if (!samples.length) return null;
    return {
      label: isStep ? "Step" : liveChartPhysicsSymbol(secondary!).plain,
      unit: isStep ? "1" : secondary!.unit,
      samples,
    };
  }, [catalog, isParametricXY, isSpecialStudyPane, paneUi.twinX, paneUi.x2Mode, visibleSeries, xAxisId, xParamSeries]);

  // 5. Optional horizontal dashed reference/threshold line.
  const referenceLine = useMemo<ChartReferenceLine | null>(() => {
    if (
      !paneUi.referenceLine?.enabled ||
      !Number.isFinite(paneUi.referenceLine.value)
    ) {
      return null;
    }
    return {
      value: paneUi.referenceLine.value,
      ...(paneUi.referenceLine.label.trim().length > 0
        ? { label: paneUi.referenceLine.label.trim() }
        : {}),
    };
  }, [paneUi.referenceLine]);

  const effectiveSurface = useMemo<InteractiveChartSurfaceIdentity>(() => {
    if (!activeUnitOverride) return surface;
    const displayUnits: Record<string, string> = {
      ...(surface.provenance.displayUnits ?? {}),
    };
    for (const entry of displaySeries) {
      displayUnits[`y:${entry.id}`] = activeUnitOverride;
    }
    return {
      ...surface,
      provenance: {
        ...surface.provenance,
        displayUnits,
      },
    };
  }, [activeUnitOverride, displaySeries, surface]);

  const colorMap = useMemo(() => buildLiveChartColorMap(allSeries), [allSeries]);

  const { emphasizedIds, seriesAxisMap, seriesColorMap, seriesSymbolLabels } =
    useMemo(() => {
      const axisMap: Record<string, ChartAxisSlot> = {};
      const colors: Record<string, ChartColorName> = {};
      const symbols: Record<string, string> = {};
      const emphasized: string[] = [];
      const rightSeriesSet = new Set(paneUi.rightSeriesIds);

      allSeries.forEach((entry) => {
        const key = canonicalLiveChartColumnKey(entry);
        const styleOverride =
          paneUi.seriesStyles?.[entry.id] ??
          paneUi.seriesStyles?.[key] ??
          (entry.columnId ? paneUi.seriesStyles?.[entry.columnId] : undefined);
        const color =
          styleOverride?.colorName ?? colorMap.get(entry.id)?.colorName ?? "blue";
        colors[entry.id] = color;
        const sym = liveChartPhysicsSymbol(entry);
        symbols[entry.id] = sym.plain;
        if (EMPHASIZED_KEYS.has(key) || sym.emphasized) {
          emphasized.push(entry.id);
        }
        if (effectiveTwinY) {
          const onRight =
            rightSeriesSet.has(entry.id) || rightSeriesSet.has(key);
          axisMap[entry.id] = onRight ? 1 : 0;
        } else {
          axisMap[entry.id] = 0;
        }
      });
      return {
        emphasizedIds: emphasized,
        seriesAxisMap: effectiveTwinY ? axisMap : undefined,
        seriesColorMap: colors,
        seriesSymbolLabels: symbols,
      };
    }, [
      allSeries,
      colorMap,
      effectiveTwinY,
      paneUi.rightSeriesIds,
      paneUi.seriesStyles,
    ]);

  const y1Bounds = useMemo(() => {
    const leftSeries = effectiveTwinY
      ? displaySeries.filter((s) => (seriesAxisMap?.[s.id] ?? 0) === 0)
      : displaySeries;
    return computeSeriesRange(leftSeries, paneUi.yScale === "log");
  }, [displaySeries, effectiveTwinY, paneUi.yScale, seriesAxisMap]);

  const y2Bounds = useMemo(() => {
    if (!effectiveTwinY) return null;
    const rightSeries = displaySeries.filter((s) => seriesAxisMap?.[s.id] === 1);
    return computeSeriesRange(rightSeries, y2UsesLogScale);
  }, [displaySeries, effectiveTwinY, seriesAxisMap, y2UsesLogScale]);

  const isMagLocked =
    allowMagnitudeLock &&
    !paneUi.y1Auto &&
    paneUi.y1Domain !== null &&
    Math.abs(paneUi.y1Domain[0] - -1.08) < 0.05 &&
    Math.abs(paneUi.y1Domain[1] - 1.08) < 0.05;

  const paneHasHovered =
    hoveredSeriesId !== null &&
    allSeries.some((entry) => entry.id === hoveredSeriesId);

  const visibleSet = useMemo(
    () => new Set(visibleSeries.map((entry) => entry.id)),
    [visibleSeries],
  );
  const selectedSet = useMemo(
    () => new Set(selectedSeriesIds),
    [selectedSeriesIds],
  );
  const revision =
    displaySeries.find((item) => item.dataRevision != null)?.dataRevision ??
    presentationRevision(presentation);

  const modeBadges = useMemo(() => {
    const badges: string[] = [];
    if (isParametricXY) {
      badges.push(
        xParamSeries
          ? `X-Y · ${liveChartPhysicsSymbol(xParamSeries).plain}`
          : "X-Y",
      );
    }
    if (twinXAxis) badges.push("Twin X");
    if (effectiveTwinY && paneUi.legendPosition === "hidden") {
      badges.push("Twin Y");
    }
    if (paneUi.yScale === "log" && (!allowLogToggle || isCustom)) {
      badges.push("Log₁₀");
    }
    if (paneUi.transforms?.baselineDelta) badges.push("Δy₀");
    if (paneUi.transforms?.derivative) {
      badges.push(isParametricXY ? "dy/dx" : xAxisId === "step" ? "dy/dstep" : "dy/dt");
    }
    if (paneUi.transforms?.normalize) badges.push("Norm");
    if ((paneUi.transforms?.emaWindow ?? 0) > 0) {
      badges.push(`EMA ${paneUi.transforms?.emaWindow}`);
    }
    return badges;
  }, [
    effectiveTwinY,
    allowLogToggle,
    isCustom,
    isParametricXY,
    paneUi.legendPosition,
    paneUi.transforms,
    twinXAxis,
    paneUi.yScale,
    xParamSeries,
    xAxisId,
  ]);

  const handleCardClick = (event: ReactMouseEvent<HTMLElement>) => {
    if (isInteractiveTarget(event.target, true)) {
      return;
    }
    liveChartsUiStore.selectPane(resolvedWindowId);
    onChartSelected?.();
  };

  const handleHeaderDragStart = (event: ReactDragEvent<HTMLDivElement>) => {
    if (!canDrag || isInteractiveTarget(event.target, false)) {
      event.preventDefault();
      return;
    }
    liveChartsUiStore.setDraggingPaneId(resolvedWindowId);
    event.dataTransfer.effectAllowed = "move";
    event.dataTransfer.setData("text/plain", `pane:${resolvedWindowId}`);
  };

  const handleHeaderDragEnd = () => {
    liveChartsUiStore.setDraggingPaneId(null);
    onPaneDragEnd?.();
  };

  const handleChannelZoneDragOver = (
    event: ReactDragEvent<HTMLDivElement>,
    zone: LiveChartChannelDropZone,
  ) => {
    if (!liveChartsUiStore.getSnapshot().draggingChannelId) return;
    event.preventDefault();
    event.stopPropagation();
    event.dataTransfer.dropEffect = "copy";
    if (activeDropZone !== zone) setActiveDropZone(zone);
  };

  const handleChannelZoneDragLeave = (
    event: ReactDragEvent<HTMLDivElement>,
    zone: LiveChartChannelDropZone,
  ) => {
    event.stopPropagation();
    if (activeDropZone === zone) setActiveDropZone(null);
  };

  const handleChannelZoneDrop = (
    event: ReactDragEvent<HTMLDivElement>,
    zone: LiveChartChannelDropZone,
  ) => {
    event.preventDefault();
    event.stopPropagation();
    setActiveDropZone(null);

    const storeDragging = liveChartsUiStore.getSnapshot().draggingChannelId;
    const transferId = parseChannelTransferId(
      event.dataTransfer.getData("text/plain"),
    );
    const channelId = storeDragging ?? transferId;
    liveChartsUiStore.setDraggingChannelId(null);
    if (!channelId) return;

    const matchedSeries = findMatchingSeries(catalog, channelId);
    const publishedMatch = liveChartsUiStore
      .getPublishedSnapshot()
      .items.find(
        (item) => item.id === channelId || item.columnKey === channelId,
      );
    const channelUnit = matchedSeries?.unit ?? publishedMatch?.unit ?? "";
    const existingUnits = [
      ...new Set(visibleSeries
        .filter((entry) => !effectiveTwinY || zone !== "y1" || seriesAxisMap?.[entry.id] !== 1)
        .map((entry) => entry.unit).filter(Boolean)),
    ];

    liveChartsUiStore.dropChannelOnPane(
      resolvedWindowId,
      channelId,
      channelUnit,
      existingUnits,
      zone,
      isCustom ? allSeries.map((entry) => entry.id) : undefined,
    );

    if (
      !onToggleSeries &&
      (zone === "y1" || zone === "y2") &&
      !selectedSet.has(channelId)
    ) {
      onSeriesChange([...selectedSeriesIds, channelId]);
    }
  };

  const handleChipClick = (entry: ChartSeries, shiftKey: boolean) => {
    const colKey = canonicalLiveChartColumnKey(entry);
    const isCurrentlyVisible = visibleSet.has(entry.id);
    if (effectiveTwinY && !shiftKey && isCurrentlyVisible) {
      liveChartsUiStore.updatePaneById(resolvedWindowId, (current) => {
        const exists =
          current.rightSeriesIds.includes(entry.id) ||
          current.rightSeriesIds.includes(colKey);
        const rightSeriesIds = exists
          ? current.rightSeriesIds.filter(
              (id) => id !== entry.id && id !== colKey,
            )
          : [...current.rightSeriesIds, colKey];
        return { rightSeriesIds };
      });
      return;
    }
    if (onToggleSeries) {
      onToggleSeries(entry.id, shiftKey);
      return;
    }
    if (shiftKey) {
      const next =
        selectedSet.size === 1 && selectedSet.has(entry.id)
          ? allSeries.map((item) => item.id)
          : [entry.id];
      onSeriesChange(next);
      return;
    }
    const next = selectedSet.has(entry.id)
      ? selectedSeriesIds.filter((id) => id !== entry.id)
      : [...selectedSeriesIds, entry.id];
    onSeriesChange(next);
  };

  const handleXRangeChange = (min: number, max: number) => {
    if (isParametricXY) {
      if (xParamSeries) setParamRange((current) =>
        current?.channel === xParamSeries.id && current.range[0] === min && current.range[1] === max
          ? current : { channel: xParamSeries.id, range: [min, max] });
    } else {
      liveChartsUiStore.setXDomain([min, max]);
      onRangeSelected(min, max);
    }
  };

  const handleAxisRangeChange = (payload: ChartAxisRangeChangePayload) => {
    if (payload.axis === "x") {
      handleXRangeChange(payload.min, payload.max);
    } else if (payload.axis === "y1") {
      liveChartsUiStore.updatePaneById(resolvedWindowId, () => ({
        y1Auto: false,
        y1Domain: [payload.min, payload.max],
      }));
    } else if (payload.axis === "y2") {
      liveChartsUiStore.updatePaneById(resolvedWindowId, () => ({
        y2Auto: false,
        y2Domain: [payload.min, payload.max],
      }));
    }
  };

  const handleResetZoom = (axis: "all" | "x" | "y1" | "y2") => {
    if (axis === "y1") {
      liveChartsUiStore.updatePaneById(resolvedWindowId, () => ({
        y1Auto: true,
        y1Domain: null,
      }));
    } else if (axis === "y2") {
      liveChartsUiStore.updatePaneById(resolvedWindowId, () => ({
        y2Auto: true,
        y2Domain: null,
      }));
    } else if (isParametricXY) {
      setParamRange(null);
      setParamFit((count) => count + 1);
    } else {
      liveChartsUiStore.setXDomain(null);
      onFit();
    }
  };

  const handleCursorChange = (cursor: "a" | "b", xSI: number) => {
    if (!xExtent || xExtent[1] <= xExtent[0]) return;
    const frac = Math.max(
      0,
      Math.min(1, (xSI - xExtent[0]) / (xExtent[1] - xExtent[0])),
    );
    const cur = liveChartsUiStore.getSnapshot();
    if (cursor === "a") {
      liveChartsUiStore.setDeltaCursors(frac, cur.cursorBFrac);
    } else {
      liveChartsUiStore.setDeltaCursors(cur.cursorAFrac, frac);
    }
  };

  const handlePointClick = (pt: ChartPointSelectionPayload) => {
    liveChartsUiStore.selectPane(resolvedWindowId);
    const rev = revision ?? 0;
    onPointSelected(pt.seriesId, pt.pointIndex, rev, {
      seriesLabel: pt.seriesLabel,
      stageLabel: pt.stageLabel ?? null,
      unit: pt.unit,
      xSI: pt.xSI,
      xUnit: pt.xUnit,
      ySI: pt.ySI,
    });
  };

  const handleCycleUnit = () => {
    if (!unitCycleOptions || unitCycleOptions.length < 2) return;
    const current = activeUnitOverride ?? unitCycleOptions[0]!;
    const idx = unitCycleOptions.indexOf(current);
    const next = unitCycleOptions[(idx + 1) % unitCycleOptions.length]!;
    liveChartsUiStore.updatePaneById(resolvedWindowId, () => ({
      displayUnitOverride: next,
    }));
  };

  const activeUnitLabel =
    activeUnitOverride ?? (unitCycleOptions ? unitCycleOptions[0] : null);

  return (
    <article
      aria-label={title}
      className="fm-lc-pane"
      data-dragging-card={isBeingDragged ? "true" : undefined}
      data-hero={hero ? "true" : undefined}
      data-pane-code={resolvedPaneCode}
      data-pane-id={resolvedWindowId}
      data-pane-key={paneKey}
      data-pane-title={title}
      data-selected={isSelected ? "true" : "false"}
      data-span={String(effectiveSpan)}
      data-split-primary={splitPrimary ? "true" : undefined}
      data-tool-mode={toolMode}
      onClick={handleCardClick}
    >
      <div
        className="fm-lc-pane__head fm-lc-pane__hdr"
        data-draggable={canDrag ? "true" : undefined}
        draggable={canDrag}
        title={
          canDrag
            ? "Drag header to screen edges, corners, or another window to tile"
            : undefined
        }
        onDragEnd={handleHeaderDragEnd}
        onDragStart={handleHeaderDragStart}
      >
        <div className="fm-lc-pane__title-wrap">
          {canDrag ? (
            <span aria-hidden="true" className="fm-lc-pane__grip">
              <GripVertical size={13} />
            </span>
          ) : null}

          <span
            className="fm-lc-pane__code tabular-nums"
            data-selected={isSelected ? "true" : undefined}
          >
            {resolvedPaneCode}
          </span>

          <h3 className="fm-lc-pane__title">{title}</h3>

          {subtitleBadge ? (
            <span className="fm-lc-pane__badge tabular-nums">{subtitleBadge}</span>
          ) : null}

          {modeBadges.map((badge) => (
            <span
              key={badge}
              className="fm-lc-pane__badge fm-lc-pane__mode-badge tabular-nums"
            >
              {badge}
            </span>
          ))}
        </div>

        <div
          className="fm-lc-pane__actions"
          onClick={(event) => event.stopPropagation()}
        >
          {allowMagnitudeLock ? (
            <button
              aria-pressed={isMagLocked}
              className="fm-lc-mini-pill"
              title="Toggle fixed ±1 range vs Auto Y"
              type="button"
              onClick={() =>
                liveChartsUiStore.updatePaneById(resolvedWindowId, () =>
                  isMagLocked
                    ? { y1Auto: true, y1Domain: null }
                    : { y1Auto: false, y1Domain: [-1.08, 1.08] },
                )
              }
            >
              ±1
            </button>
          ) : null}

          {allowLogToggle && !isCustom ? (
            <button
              aria-pressed={paneUi.yScale === "log"}
              className="fm-lc-mini-pill"
              title="Toggle logarithmic Y axis"
              type="button"
              onClick={() =>
                liveChartsUiStore.updatePaneById(resolvedWindowId, (current) => ({
                  yScale: current.yScale === "log" ? "linear" : "log",
                }))
              }
            >
              Log
            </button>
          ) : null}

          {unitCycleOptions && activeUnitLabel ? (
            <button
              aria-label={`Switch ${title} display unit`}
              className="fm-lc-mini-pill"
              title={`Switch display unit (${unitCycleOptions.join(" / ")})`}
              type="button"
              onClick={handleCycleUnit}
            >
              [{activeUnitLabel}]
            </button>
          ) : staticUnitTag ? (
            <span className="fm-lc-mini-pill fm-lc-mini-pill--static">
              [{staticUnitTag}]
            </span>
          ) : null}

          {extraAction ? (
            <button
              className="fm-lc-mini-pill"
              title={extraAction.title}
              type="button"
              onClick={extraAction.onClick}
            >
              {extraAction.label}
            </button>
          ) : null}

          <LiveChartAxesPopover
            allowTwinY={allowTwinY || isCustom}
            defaultRightKeys={defaultRightKeys}
            paneKey={paneKey}
            paneTitle={title}
            xAxisId={isParametricXY ? xParamSeries?.unit || "X" : xAxisId}
            xDomain={paneXDomain}
            xExtent={paneXExtent}
            y1CurrentBounds={y1Bounds}
            y2CurrentBounds={y2Bounds}
            onApplyXRange={handleXRangeChange}
            onResetXRange={() => handleResetZoom("x")}
          />

          {canSpanToggle && !isExpanded ? (
            <button
              aria-label={
                effectiveSpan === 2
                  ? `Reset ${title} to 1 column width`
                  : `Expand ${title} to 2×1 Hero width`
              }
              aria-pressed={effectiveSpan === 2}
              className="fm-lc-mini-pill fm-lc-pane__span-btn"
              title={
                effectiveSpan === 2
                  ? "Shrink to 1 column (1×1)"
                  : "Expand to full width (Hero 2×1)"
              }
              type="button"
              onClick={() =>
                liveChartsUiStore.setPaneSpan(
                  resolvedWindowId,
                  effectiveSpan === 2 ? 1 : 2,
                )
              }
            >
              <ArrowLeftRight aria-hidden="true" data-icon="" size={11} />
              <span className="fm-lc-pane__span-label">
                {effectiveSpan === 2 ? "2×1" : "1×1"}
              </span>
            </button>
          ) : null}

          {canExpand ? (
            <button
              aria-label={
                isExpanded ? `Restore ${title} pane` : `Expand ${title} pane`
              }
              aria-pressed={isExpanded}
              className="fm-lc-mini-pill fm-lc-mini-pill--icon"
              title={isExpanded ? "Restore multi-pane layout" : "Maximize window"}
              type="button"
              onClick={() => liveChartsUiStore.toggleFocusedPane(resolvedWindowId)}
            >
              {isExpanded ? (
                <Minimize2 aria-hidden="true" data-icon="" size={12} />
              ) : (
                <Maximize2 aria-hidden="true" data-icon="" size={12} />
              )}
            </button>
          ) : null}

          {canHide ? (
            <button
              aria-label={`Hide ${title} window`}
              className="fm-lc-mini-pill fm-lc-mini-pill--icon"
              title="Hide window (re-enable anytime in Windows menu)"
              type="button"
              onClick={() => liveChartsUiStore.togglePaneVisible(resolvedWindowId)}
            >
              <EyeOff aria-hidden="true" data-icon="" size={12} />
            </button>
          ) : null}
        </div>

        {paneUi.legendPosition !== "hidden" && allSeries.length > 0 ? (
          <div
            aria-label={`${title} series`}
            className="fm-lc-pane__legend"
            data-series-count={allSeries.length}
            role="group"
            onClick={(event) => event.stopPropagation()}
          >
            {allSeries.map((entry) => {
              const visible = visibleSet.has(entry.id);
              const sym = liveChartPhysicsSymbol(entry);
              const colorName = seriesColorMap[entry.id] ?? "blue";
              const onY2 = effectiveTwinY && seriesAxisMap?.[entry.id] === 1;
              const isDimmed = paneHasHovered && hoveredSeriesId !== entry.id;
              const displayMatch =
                displaySeries.find((s) => s.id === entry.id) ?? entry;
              const latestY = displayMatch.points.at(-1)?.y ?? Number.NaN;
              const formattedLatest = formatLiveScientificNumber(
                latestY,
                displayMatch.unit,
                activeUnitOverride,
              );
              const chipTitle = effectiveTwinY
                ? `Click to move ${sym.plain} between Y1 and Y2 · Shift+click to solo`
                : `Hover to isolate · Click to toggle ${sym.plain} · Shift+click to solo`;
              return (
                <button
                  key={entry.id}
                  aria-label={`${entry.label || sym.plain}, unit ${entry.unit || "dimensionless"}, latest ${formattedLatest}. ${visible ? "Selected" : "Hidden"}.`}
                  aria-pressed={visible}
                  className="fm-lc-leg-chip tabular-nums"
                  data-dim={isDimmed ? "true" : undefined}
                  data-hidden={!visible ? "true" : undefined}
                  title={chipTitle}
                  type="button"
                  onClick={(event) => {
                    event.stopPropagation();
                    handleChipClick(entry, event.shiftKey);
                  }}
                  onMouseEnter={() =>
                    liveChartsUiStore.setHoveredSeriesId(entry.id)
                  }
                  onMouseLeave={() => liveChartsUiStore.setHoveredSeriesId(null)}
                >
                  <span
                    aria-hidden="true"
                    className={`fm-lc-swatch fm-lc-swatch--${colorName}`}
                  />
                  <span className="fm-live-charts__sym">
                    {sym.prefix ?? ""}
                    {sym.base}
                    {sym.sub ? <sub>{sym.sub}</sub> : null}
                    {sym.suffix ?? ""}
                  </span>
                  <span className="fm-lc-leg-val">{formattedLatest}</span>
                  {effectiveTwinY && visible ? (
                    <span
                      className="fm-lc-axis-badge"
                      data-axis={onY2 ? "R" : "L"}
                    >
                      {onY2 ? "Y2" : "Y1"}
                    </span>
                  ) : null}
                </button>
              );
            })}
          </div>
        ) : null}
      </div>

      <div className="fm-lc-pane__body">
        {isCustom && allSeries.length === 0 ? (
          <div className="fm-live-charts__empty" role="status">
            <strong>Empty chart window ({resolvedPaneCode})</strong>
            <span>
              Drag any scalar channel from the Data Explorer onto this window to plot.
            </span>
          </div>
        ) : (
          <InteractiveChartSurface
            key={isParametricXY ? `xy:${xParamSeries?.id ?? ""}` : xAxisId}
            allSeries={allSeries}
            dataExportModel={dataExportModel}
            deltaCursors={isParametricXY ? null : deltaCursors}
            emphasizedSeriesIds={emphasizedIds}
            enableBoxZoom={true}
            fitRequest={isParametricXY ? paramFit : fitRequest}
            gridStyle={paneUi.gridStyle ?? "subtle"}
            hideExportControls={true}
            hideXLabels={hideXLabels}
            highlightedSeriesId={hoveredSeriesId}
            initialRange={isParametricXY ? null : initialRange}
            presentation={presentation}
            referenceLine={referenceLine}
            requestedExportRequest={requestedExportRequest}
            series={displaySeries}
            seriesAxisMap={seriesAxisMap}
            seriesColorMap={seriesColorMap}
            seriesStyles={paneUi.seriesStyles}
            seriesSymbolLabels={seriesSymbolLabels}
            singleSeriesAreaFill={true}
            stageMarkers={isParametricXY ? undefined : stageMarkers}
            surface={effectiveSurface}
            syncGroupId={isParametricXY ? undefined : syncGroupId}
            twinXAxis={twinXAxis}
            twinY={effectiveTwinY}
            xAxisLabel={effectiveXAxisLabel}
            xDomain={toAxisDomain(paneXDomain)}
            y1Domain={paneUi.y1Auto ? null : toAxisDomain(paneUi.y1Domain)}
            y1Label={paneKey === "conv" ? "τ" : undefined}
            y2Domain={
              !effectiveTwinY || paneUi.y2Auto
                ? null
                : toAxisDomain(paneUi.y2Domain)
            }
            y2Label={paneKey === "conv" && effectiveTwinY ? "|∂m/∂t|" : undefined}
            yAxisScales={y2UsesLogScale ? ["log", "log"] : undefined}
            yScale={paneUi.yScale}
            onAxisRangeChange={handleAxisRangeChange}
            onCursorChange={handleCursorChange}
            onPointClick={handlePointClick}
            onRangeSelected={handleXRangeChange}
            onRequestedExportFailed={onRequestedExportFailed}
            onRequestedExportHandled={onRequestedExportHandled}
            onResetZoom={handleResetZoom}
          />
        )}
      </div>

      {/* 4-Zone Interactive Channel Drag & Drop Overlay (Y1 / Twin Y2 / X1 / Twin X2) */}
      {showChannelDropOverlay ? (
        <div
          aria-label={`Drop channel onto ${title}`}
          className="fm-lc-drop-overlay"
          data-testid={`live-chart-drop-overlay-${resolvedWindowId}`}
          onClick={(event) => event.stopPropagation()}
        >
          <div
            className="fm-lc-drop-zone"
            data-active={activeDropZone === "x2" ? "true" : "false"}
            data-zone="x2"
            onDragLeave={(event) => handleChannelZoneDragLeave(event, "x2")}
            onDragOver={(event) => handleChannelZoneDragOver(event, "x2")}
            onDrop={(event) => handleChannelZoneDrop(event, "x2")}
          >
            <span>+ Top Twin X2 Axis</span>
          </div>
          <div
            className="fm-lc-drop-zone"
            data-active={activeDropZone === "y1" ? "true" : "false"}
            data-zone="y1"
            onDragLeave={(event) => handleChannelZoneDragLeave(event, "y1")}
            onDragOver={(event) => handleChannelZoneDragOver(event, "y1")}
            onDrop={(event) => handleChannelZoneDrop(event, "y1")}
          >
            <span>
              + Add curve to <strong>Y1</strong> ({resolvedPaneCode})
            </span>
          </div>
          <div
            className="fm-lc-drop-zone"
            data-active={activeDropZone === "y2" ? "true" : "false"}
            data-zone="y2"
            onDragLeave={(event) => handleChannelZoneDragLeave(event, "y2")}
            onDragOver={(event) => handleChannelZoneDragOver(event, "y2")}
            onDrop={(event) => handleChannelZoneDrop(event, "y2")}
          >
            <span>
              + <strong>Y2</strong>
            </span>
            <span className="fm-lc-drop-zone__sub">Twin Y</span>
          </div>
          <div
            className="fm-lc-drop-zone"
            data-active={activeDropZone === "x1" ? "true" : "false"}
            data-zone="x1"
            onDragLeave={(event) => handleChannelZoneDragLeave(event, "x1")}
            onDragOver={(event) => handleChannelZoneDragOver(event, "x1")}
            onDrop={(event) => handleChannelZoneDrop(event, "x1")}
          >
            <span>
              ⇄ Set as <strong>X-Axis</strong> (Parametric X-Y)
            </span>
          </div>
        </div>
      ) : null}
    </article>
  );
}

function presentationRevision(
  presentation: ChartDataPresentationState,
): string | number | null {
  switch (presentation.kind) {
    case "ready":
      return presentation.revision;
    case "refreshing":
    case "stale":
    case "paused":
      return presentation.visibleRevision;
    case "empty":
      return presentation.revision;
    default:
      return null;
  }
}
