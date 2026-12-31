"use client";

import {
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
  type KeyboardEvent,
} from "react";
import {
  ChevronLeft,
  ChevronRight,
  Layers,
  Magnet,
  RefreshCw,
} from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  buildDerivedDatasetOwnerKey,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalysisContextStore,
  type AnalyzeModuleWorkspaceProps,
  type FolderBatchOverlayBundlePayload,
} from "@/kernel/analysis";
import type { HysteresisPointSchema } from "@/kernel/api/apiTypes";
import {
  ScientificEChart,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import type { TableRowsLike } from "@/shared/domain/analysis/scalarTableChart";
import type { TrajectoryPostprocessingClient } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import {
  adjacentHysteresisPointIndex,
  HYSTERESIS_Y_AXIS_OPTIONS,
  resolveHysteresisChartPointById,
  resolveHysteresisKeyboardNavigationIndex,
  resolveHysteresisScrubberPointIndex,
  type YAxisKey,
} from "@/shared/domain/study/HysteresisChart";
import { MtjIvSweepCard } from "./MtjIvSweepCard";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { Slider } from "@/shared/ui/Slider";

import {
  buildArchivedScalarTraceOption,
  buildArchivedScalarTracesFromHysteresis,
  buildHysteresisLoopChartOption,
  computeExtendedHysteresisPhysics,
  computeLoopMetricsSummary,
  formatFieldWithUnit,
  formatMomentValue,
  formatSignedNumber,
  getHysteresisPointYValue,
  loadSessionlessHysteresisStage,
  resolveHysteresisTargetFromSource,
  resolvePreferredStageIdForSource,
  selectHysteresisPointIntoContext,
  type ArchivedTraceMode,
  type HysteresisFieldUnit,
  type HysteresisOverlayRun,
  type HysteresisSessionlessLoadDeps,
  type HysteresisStageData,
  type HysteresisViewMode,
  type HysteresisViewStore,
} from "../hysteresisAnalysisModel";
import { useActiveHysteresisViewStore } from "./useActiveHysteresisViewStore";

export interface HysteresisCenterWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly store?: AnalysisContextStore;
  readonly viewStore?: HysteresisViewStore;
  readonly client?: TrajectoryPostprocessingClient;
  readonly loadDeps?: HysteresisSessionlessLoadDeps;
  readonly initialStageData?: HysteresisStageData | null;
  readonly initialArchivedTable?: TableRowsLike | null;
}

export function HysteresisCenterWorkspace({
  splitMode,
  store: explicitStore,
  viewStore: explicitViewStore,
  client,
  loadDeps,
  initialStageData,
  initialArchivedTable = null,
}: HysteresisCenterWorkspaceProps) {
  const store = useAnalysisContextStore(explicitStore);
  const viewStore = useActiveHysteresisViewStore(explicitViewStore);
  const kernel = useContext(KernelContext);
  const activeSource = useAnalysisContextSelector((s) => s.activeSource, { store });
  const pinnedCompareSources = useAnalysisContextSelector((s) => s.pinnedCompareSources, { store });
  const focus = useAnalysisContextSelector((s) => s.focus, { store });
  const activeDerivedDatasetId = useAnalysisContextSelector(
    (s) => s.activeDerivedDatasetId,
    { store },
  );

  const settings = useSyncExternalStore(
    useCallback((cb) => viewStore.subscribe(cb), [viewStore]),
    useCallback(() => viewStore.get(), [viewStore]),
    useCallback(() => viewStore.get(), [viewStore]),
  );

  const [loadedStageState, setLoadedStageState] = useState<{
    readonly key: string;
    readonly data: HysteresisStageData | null;
    readonly error: string | null;
  } | null>(null);
  const [loadedOverlaysState, setLoadedOverlaysState] = useState<{
    readonly key: string;
    readonly items: readonly HysteresisOverlayRun[];
  } | null>(null);
  const [reloadToken, setReloadToken] = useState(0);

  const preferredStageId = useMemo(
    () => resolvePreferredStageIdForSource(settings, activeSource),
    [activeSource, settings],
  );
  const target = useMemo(
    () => resolveHysteresisTargetFromSource(activeSource, focus, preferredStageId),
    [activeSource, focus, preferredStageId],
  );
  const targetKey = target
    ? `${target.sourceId}:${target.runId}:${target.projectId ?? ""}:${target.folderPath ?? ""}:${target.stageId}:${reloadToken}`
    : null;

  const effectiveLoadDeps = useMemo<HysteresisSessionlessLoadDeps>(
    () => ({
      ...loadDeps,
      client: loadDeps?.client ?? client,
      clientOptions: { api: kernel?.api, sessionless: true, ...loadDeps?.clientOptions },
    }),
    [client, kernel?.api, loadDeps],
  );

  const stageData =
    initialStageData !== undefined
      ? initialStageData
      : targetKey !== null && loadedStageState?.key === targetKey
        ? loadedStageState.data
        : null;
  const loading =
    initialStageData === undefined &&
    targetKey !== null &&
    loadedStageState?.key !== targetKey;
  const error =
    initialStageData === undefined &&
    targetKey !== null &&
    loadedStageState?.key === targetKey
      ? loadedStageState.error
      : null;

  // Load primary hysteresis stage sessionlessly whenever activeSource or stageId changes.
  useEffect(() => {
    if (initialStageData !== undefined) {
      viewStore.setStageData(initialStageData);
      return;
    }
    if (!target || targetKey === null) {
      viewStore.setStageData(null);
      return;
    }

    let cancelled = false;
    const controller = new AbortController();

    void loadSessionlessHysteresisStage(target, effectiveLoadDeps, controller.signal)
      .then((loaded) => {
        if (cancelled) return;
        setLoadedStageState({ key: targetKey, data: loaded, error: null });
        viewStore.setStageData(loaded);
      })
      .catch((cause) => {
        if (cancelled || controller.signal.aborted) return;
        setLoadedStageState({
          key: targetKey,
          data: null,
          error:
            cause instanceof Error
              ? cause.message
              : "Could not load hysteresis loop for the active source.",
        });
        viewStore.setStageData(null);
      });

    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [effectiveLoadDeps, initialStageData, target, targetKey, viewStore]);

  const compareTargets = useMemo(() => {
    const items: Array<{
      readonly source: (typeof pinnedCompareSources)[number];
      readonly target: NonNullable<ReturnType<typeof resolveHysteresisTargetFromSource>>;
    }> = [];
    for (const src of pinnedCompareSources) {
      if (src.id === activeSource?.id) continue;
      const compareTarget = resolveHysteresisTargetFromSource(src, null, preferredStageId);
      if (compareTarget) {
        items.push({ source: src, target: compareTarget });
      }
    }
    return items;
  }, [activeSource?.id, pinnedCompareSources, preferredStageId]);
  const compareKey = useMemo(
    () =>
      compareTargets
        .map(({ source, target: compareTarget }) => `${source.id}:${compareTarget.stageId}`)
        .join("|"),
    [compareTargets],
  );
  const overlays = useMemo(
    () =>
      compareTargets.length === 0
        ? []
        : loadedOverlaysState?.key === compareKey
          ? loadedOverlaysState.items
          : [],
    [compareKey, compareTargets.length, loadedOverlaysState],
  );

  // Load pinned comparison runs sessionlessly in parallel.
  useEffect(() => {
    if (compareTargets.length === 0) {
      viewStore.setOverlays([]);
      return;
    }

    let cancelled = false;
    const controller = new AbortController();

    void Promise.all(
      compareTargets.map(async ({ source, target: compareTarget }) => {
        try {
          const loaded = await loadSessionlessHysteresisStage(
            compareTarget,
            effectiveLoadDeps,
            controller.signal,
          );
          return {
            source,
            label: source.label,
            stageId: loaded.stageId,
            points: loaded.points,
            metrics: loaded.metrics,
          } satisfies HysteresisOverlayRun;
        } catch (cause) {
          return {
            source,
            label: source.label,
            stageId: compareTarget.stageId,
            points: [],
            metrics: null,
            error: cause instanceof Error ? cause.message : "Unavailable",
          } satisfies HysteresisOverlayRun;
        }
      }),
    ).then((loadedOverlays) => {
      if (cancelled) return;
      setLoadedOverlaysState({ key: compareKey, items: loadedOverlays });
      viewStore.setOverlays(loadedOverlays);
    });

    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [compareKey, compareTargets, effectiveLoadDeps, viewStore]);

  const derivedRegistry = useDerivedDatasetRegistry();
  const derivedOwnerKey = buildDerivedDatasetOwnerKey({ api: kernel?.api });
  const derivedOverlayBundle = useMemo<FolderBatchOverlayBundlePayload | null>(() => {
    if (!activeDerivedDatasetId) return null;
    const payload = derivedRegistry.getPayloadForDataset<{ kind?: string }>(
      activeDerivedDatasetId,
      derivedOwnerKey,
    );
    if (payload && payload.kind === "folder_overlay_bundle") {
      return payload as FolderBatchOverlayBundlePayload;
    }
    return null;
  }, [activeDerivedDatasetId, derivedOwnerKey, derivedRegistry]);

  const points = useMemo(() => stageData?.points ?? [], [stageData?.points]);
  const activePointIndex = useMemo(() => {
    if (settings.activePointId == null) return points.length > 0 ? 0 : -1;
    const idx = points.findIndex((pt) => pt.point_id === settings.activePointId);
    return idx >= 0 ? idx : points.length > 0 ? 0 : -1;
  }, [points, settings.activePointId]);

  const activePoint: HysteresisPointSchema | null =
    activePointIndex >= 0 ? (points[activePointIndex] ?? null) : null;

  const selectPoint = useCallback(
    (point: HysteresisPointSchema | null) => {
      if (!point || !activeSource || !target) return;
      selectHysteresisPointIntoContext({
        point,
        source: activeSource,
        stageId: stageData?.stageId ?? target.stageId,
        settings,
        revision: stageData?.revision ?? null,
        store,
        viewStore,
      });
    },
    [activeSource, settings, stageData?.revision, stageData?.stageId, store, target, viewStore],
  );

  const handleChartPointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      if (!stageData) return;
      // When the user clicks a pinned comparison overlay series (`compare:<sourceId>`),
      // resolve the point strictly inside THAT overlay's run — never hijack Active Run A!
      const compareOverlay =
        typeof params.seriesId === "string" && params.seriesId.startsWith("compare:")
          ? overlays.find((ov) => `compare:${ov.source.id}` === params.seriesId) ?? null
          : typeof params.seriesName === "string" && params.seriesName.endsWith(" (compare)")
            ? overlays.find((ov) => `${ov.label} (compare)` === params.seriesName) ?? null
            : null;
      if (compareOverlay) {
        const clickedPointId =
          Array.isArray(params.value) && typeof params.value[2] === "number"
            ? params.value[2]
            : null;
        const overlayPoint =
          (clickedPointId !== null
            ? compareOverlay.points.find((pt) => pt.point_id === clickedPointId)
            : null) ??
          compareOverlay.points[params.dataIndex] ??
          null;
        if (overlayPoint) {
          selectHysteresisPointIntoContext({
            point: overlayPoint,
            source: compareOverlay.source,
            stageId: compareOverlay.stageId,
            settings,
            revision: null,
            store,
            viewStore,
          });
        }
        return;
      }

      if (
        params.seriesId === "supervisor:events" &&
        Array.isArray(params.value) &&
        typeof params.value[2] === "number"
      ) {
        const matched = resolveHysteresisChartPointById(
          stageData.points,
          [...stageData.branches],
          [...stageData.minorLoops],
          params.value[2],
        );
        if (matched) {
          selectPoint(matched);
          return;
        }
      }

      if (Array.isArray(params.value) && typeof params.value[2] === "number") {
        const matched = resolveHysteresisChartPointById(
          stageData.points,
          [...stageData.branches],
          [...stageData.minorLoops],
          params.value[2],
        );
        if (matched) {
          selectPoint(matched);
          return;
        }
      }
      const fallbackPoint = stageData.points[params.dataIndex] ?? null;
      if (fallbackPoint) selectPoint(fallbackPoint);
    },
    [overlays, selectPoint, settings, stageData, store, viewStore],
  );

  const handleKeyDown = useCallback(
    (event: KeyboardEvent<HTMLDivElement>) => {
      if (points.length === 0) return;
      const nextIdx = resolveHysteresisKeyboardNavigationIndex(
        event.key,
        activePointIndex,
        null,
        points.length,
      );
      if (nextIdx == null) return;
      event.preventDefault();
      selectPoint(points[nextIdx] ?? null);
    },
    [activePointIndex, points, selectPoint],
  );

  const loopOptionBuilder = useCallback(
    (palette: Parameters<typeof buildHysteresisLoopChartOption>[0]["palette"]) => {
      if (!stageData) return { series: [] };
      return buildHysteresisLoopChartOption({
        stageData,
        settings,
        palette,
        overlays,
        overlayBundle: derivedOverlayBundle,
      });
    },
    [derivedOverlayBundle, overlays, settings, stageData],
  );

  const archivedTraces = useMemo(
    () =>
      buildArchivedScalarTracesFromHysteresis(
        points,
        activeSource?.label ?? "Archived run",
        initialArchivedTable,
      ),
    [activeSource?.label, initialArchivedTable, points],
  );

  const archivedTraceOptionBuilder = useCallback(
    (palette: Parameters<typeof buildArchivedScalarTraceOption>[2]) =>
      buildArchivedScalarTraceOption(archivedTraces, settings.archivedTraceMode, palette),
    [archivedTraces, settings.archivedTraceMode],
  );

  const metricCards = useMemo(
    () => computeLoopMetricsSummary(stageData?.metrics ?? null, points, settings.fieldUnit),
    [points, settings.fieldUnit, stageData?.metrics],
  );

  const extendedPhysics = useMemo(
    () => computeExtendedHysteresisPhysics(stageData?.metrics ?? null, points),
    [points, stageData?.metrics],
  );

  if (!activeSource) {
    return (
      <div className="flex h-full min-h-0 min-w-0 items-center justify-center p-6">
        <EmptyState
          description="Select an active study, saved project run, or simulation folder in Runs & Sweeps to analyze hysteresis loops sessionlessly."
          heading="No Hysteresis Source Active"
          icon={<Magnet aria-hidden="true" className="h-6 w-6 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]" />}
        />
      </div>
    );
  }

  if (activeSource.kind === "standalone-file") {
    return (
      <div className="flex h-full min-h-0 min-w-0 items-center justify-center p-6">
        <EmptyState
          action={
            <Button
              size="sm"
              variant="primary"
              onClick={() => store.setActiveModuleId("analysis.fft-spectrum")}
            >
              Open in FFT Spectrum
            </Button>
          }
          description="Standalone .zarr / .h5 files are time-domain trajectories. Open a saved run or study folder containing hysteresis outputs to inspect M(H) loops."
          heading="Hysteresis Unavailable for Raw Trajectory File"
          icon={<Magnet aria-hidden="true" className="h-6 w-6 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]" />}
        />
      </div>
    );
  }

  return (
    <div
      aria-label="Hysteresis analysis workspace"
      className="grid h-full min-h-0 min-w-0 content-start gap-4 overflow-y-auto overscroll-contain p-4 [scrollbar-gutter:stable]"
      tabIndex={0}
      onKeyDown={handleKeyDown}
    >
      {/* Key Loop Metrics Strip */}
      <section
        aria-label="Hysteresis loop metrics"
        className="grid min-w-0 gap-2"
        style={{
          gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 118px), 1fr))",
        }}
      >
        {metricCards.map((card) => (
          <div
            key={card.id}
            className="grid min-w-0 gap-1 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] px-3 py-2 shadow-none"
          >
            <div className="flex items-center justify-between gap-1 text-[11px] text-[var(--fm-text-muted)]">
              <span>
                <span className="font-[var(--fm-font-symbol)] italic">{card.symbol}</span>
                {card.subscript ? <sub>{card.subscript}</sub> : null}
                {card.superscript ? <sup>{card.superscript}</sup> : null}
              </span>
              {card.estimated ? <Badge variant="secondary">Est.</Badge> : null}
            </div>
            <div className="truncate font-mono text-fm-sm font-semibold tabular-nums text-[var(--fm-text-primary)]">
              {card.formattedValue}
            </div>
          </div>
        ))}
      </section>

      {points.length >= 2 ? (
        <div
          aria-label="Extended hysteresis observables"
          className="flex flex-wrap items-center gap-x-4 gap-y-1 rounded border border-[var(--fm-border-subtle)] bg-[var(--fm-bg-surface)] px-3 py-1.5 font-mono text-[11px] tabular-nums text-[var(--fm-text-secondary)]"
        >
          <span>
            Squareness <em>S</em> = M<sub>r</sub>/M<sub>s</sub>:{" "}
            <strong className="text-[var(--fm-text-primary)]">
              {extendedPhysics.squareness != null ? formatSignedNumber(extendedPhysics.squareness, 3) : "—"}
            </strong>
          </span>
          <span>
            <em>H</em><sub>c</sub>:{" "}
            <strong className="text-[var(--fm-text-primary)]">
              {formatFieldWithUnit(extendedPhysics.intrinsicCoercivityMt, settings.fieldUnit, 2)}
            </strong>
          </span>
          <span>
            Exchange Bias <em>H</em><sub>eb</sub>:{" "}
            <strong className="text-[var(--fm-text-primary)]">
              {formatFieldWithUnit(extendedPhysics.exchangeBiasMt, settings.fieldUnit, 2)}
            </strong>
          </span>
          <span>
            Loop Integral |∮(μ₀<em>H</em>) d(<em>M</em>/<em>M</em><sub>s</sub>)|:{" "}
            <strong className="text-[var(--fm-text-primary)]">
              {extendedPhysics.isClosedLoop
                ? formatFieldWithUnit(extendedPhysics.loopAreaMt, settings.fieldUnit, 1)
                : "— (open path)"}
            </strong>
          </span>
          <span>
            max |Δ<em>m</em>/Δ(μ₀<em>H</em>)| (secant):{" "}
            <strong className="text-[var(--fm-text-primary)]">
              {extendedPhysics.maxDiffSusceptibilityPerT != null
                ? `${formatSignedNumber(extendedPhysics.maxDiffSusceptibilityPerT, 1)} T⁻¹`
                : "—"}
            </strong>
          </span>
        </div>
      ) : null}

      {/* Primary M(H) Loop Card */}
      <section
        aria-label="M(H) hysteresis loop"
        className="grid min-w-0 gap-3 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-3.5 shadow-none"
      >
        <header className="flex min-w-0 flex-wrap items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            <h2 className="m-0 truncate text-fm-sm font-semibold text-[var(--fm-text-primary)]">
              Hysteresis Loop{" "}
              <span className="font-[var(--fm-font-symbol)] italic">M</span>(
              <span className="font-[var(--fm-font-symbol)] italic">H</span>)
            </h2>
            {stageData ? (
              <Badge variant="accent">
                {stageData.stageId} · {points.length} pts
              </Badge>
            ) : null}
            {overlays.filter((o) => o.points.length > 0).length > 0 ? (
              <Badge variant="secondary">
                +{overlays.filter((o) => o.points.length > 0).length} compare
              </Badge>
            ) : null}
            {stageData?.supervisorLog?.events?.length ? (
              <Badge variant="secondary">
                Supervisor · {stageData.supervisorLog.events.length} events
              </Badge>
            ) : null}
          </div>

          <div className="flex min-w-0 flex-wrap items-center gap-1.5">
            <Select
              value={settings.yAxisKey}
              onValueChange={(value) => viewStore.patch({ yAxisKey: value as YAxisKey })}
            >
              <SelectTrigger aria-label="Magnetization component" className="w-32" density="compact">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {HYSTERESIS_Y_AXIS_OPTIONS.map((option) => (
                  <SelectItem key={option.key} value={option.key}>
                    {option.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>

            <Select
              value={settings.viewMode}
              onValueChange={(value) => viewStore.patch({ viewMode: value as HysteresisViewMode })}
            >
              <SelectTrigger aria-label="Hysteresis branch mode" className="w-36" density="compact">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="full">Full Loop</SelectItem>
                <SelectItem value="virgin">Virgin Curve</SelectItem>
                <SelectItem value="forward">Forward Branch</SelectItem>
                <SelectItem value="return">Return Branch</SelectItem>
                <SelectItem value="minor">Minor Loops</SelectItem>
                <SelectItem value="oop-ip-overlay">OOP / IP Overlay</SelectItem>
                <SelectItem value="rgb-overlay">RGB (mx, my, mz)</SelectItem>
              </SelectContent>
            </Select>

            <SegmentedControl<HysteresisFieldUnit>
              aria-label="Applied field unit"
              columns={2}
              options={[
                { value: "mT", label: "mT" },
                { value: "kA/m", label: "kA/m" },
              ]}
              value={settings.fieldUnit}
              onValueChange={(unit) => viewStore.patch({ fieldUnit: unit })}
            />

            <Button
              aria-label="Inspect field state in Analyze 2D split"
              aria-pressed={splitMode === "split-2d"}
              size="sm"
              variant={splitMode === "split-2d" ? "primary" : "secondary"}
              onClick={() =>
                store.setSplitMode(splitMode === "split-2d" ? "solo" : "split-2d")
              }
            >
              <Layers aria-hidden="true" className="mr-1 h-3.5 w-3.5" />
              + 2D State
            </Button>

            <Button
              aria-label="Reload hysteresis dataset"
              size="sm"
              variant="ghost"
              onClick={() => setReloadToken((n) => n + 1)}
            >
              <RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />
            </Button>
          </div>
        </header>

        {error ? (
          <div
            className="rounded border border-[var(--fm-danger)] px-3 py-2 text-fm-xs text-[var(--fm-danger-text)]"
            role="alert"
          >
            Could not load sessionless hysteresis data: {error}
          </div>
        ) : loading && !stageData ? (
          <p className="m-0 py-10 text-center text-fm-xs text-[var(--fm-text-muted)]" role="status">
            Loading hysteresis loop from {activeSource.label}…
          </p>
        ) : stageData && points.length > 0 ? (
          <>
            <ScientificEChart
              ariaLabel={`Hysteresis loop M(H) for ${activeSource.label}`}
              height={340}
              optionBuilder={loopOptionBuilder}
              onPointSelect={handleChartPointSelect}
            />

            {/* Field Point Scrubber — updates Analyze Spatial Field State without leaving Analyze */}
            <div className="grid min-w-0 gap-2 rounded border border-[var(--fm-border-subtle)] bg-[var(--fm-bg-panel)] p-2.5">
              <div className="flex min-w-0 flex-wrap items-center justify-between gap-2 text-fm-xs tabular-nums">
                <div className="flex items-center gap-1.5">
                  <Button
                    aria-label="Previous field point"
                    disabled={activePointIndex <= 0}
                    size="sm"
                    variant="secondary"
                    onClick={() => {
                      const prev = adjacentHysteresisPointIndex(
                        activePointIndex,
                        null,
                        points.length,
                        -1,
                      );
                      if (prev >= 0) selectPoint(points[prev] ?? null);
                    }}
                  >
                    <ChevronLeft aria-hidden="true" className="h-3.5 w-3.5" />
                  </Button>
                  <Button
                    aria-label="Next field point"
                    disabled={activePointIndex >= points.length - 1}
                    size="sm"
                    variant="secondary"
                    onClick={() => {
                      const next = adjacentHysteresisPointIndex(
                        activePointIndex,
                        null,
                        points.length,
                        1,
                      );
                      if (next >= 0) selectPoint(points[next] ?? null);
                    }}
                  >
                    <ChevronRight aria-hidden="true" className="h-3.5 w-3.5" />
                  </Button>
                  <span className="text-[var(--fm-text-muted)]">
                    Point {activePointIndex >= 0 ? activePointIndex + 1 : 0} / {points.length}
                  </span>
                </div>

                {activePoint ? (
                  <div className="flex flex-wrap items-center gap-2 font-mono text-[11px]">
                    <span className="text-[var(--fm-text-primary)]">
                      H = {formatFieldWithUnit(activePoint.field_value_mT, settings.fieldUnit, 2)}
                    </span>
                    <span className="text-[var(--fm-text-secondary)]">
                      M = {formatMomentValue(getHysteresisPointYValue(activePoint, settings.yAxisKey), 5)}
                    </span>
                    <Badge variant={activePoint.snapshot_id ? "accent" : "secondary"}>
                      {activePoint.snapshot_id ? "Field snapshot ready" : "Scalar point"}
                    </Badge>
                  </div>
                ) : null}
              </div>

              <Slider
                aria-label="Hysteresis field step scrubber"
                max={Math.max(0, points.length - 1)}
                min={0}
                step={1}
                value={[Math.max(0, activePointIndex)]}
                onValueChange={(vals) => {
                  const idx = resolveHysteresisScrubberPointIndex(vals[0] ?? 0, points.length);
                  if (idx != null) selectPoint(points[idx] ?? null);
                }}
              />
            </div>
          </>
        ) : (
          <p className="m-0 py-8 text-center text-fm-xs text-[var(--fm-text-muted)]">
            No hysteresis points found in this source.
          </p>
        )}

        {stageData && stageData.warnings.length > 0 ? (
          <ul className="m-0 grid list-none gap-1 p-0 text-[11px] text-[var(--fm-warning-text)]">
            {stageData.warnings.map((warning) => (
              <li key={warning}>{warning}</li>
            ))}
          </ul>
        ) : null}
      </section>

      <MtjIvSweepCard
        stageId={stageData?.stageId ?? target?.stageId ?? null}
        enabled={
          activeSource.kind === "active-study" &&
          (points.some(
            (pt) =>
              pt.mtj_resistance_ohm != null ||
              pt.mtj_voltage_v != null ||
              pt.mtj_current_a != null ||
              pt.mtj_conductance_s != null ||
              pt.mtj_tmr != null,
          ) ||
            /mtj|iv|bias/i.test(stageData?.stageId ?? target?.stageId ?? ""))
        }
      />

      {/* Non-live Archived Run Scalar Traces (strictly separated from Live Charts) */}
      <section
        aria-label="Archived scalar traces"
        className="grid min-w-0 gap-3 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-3.5 shadow-none"
      >
        <header className="flex min-w-0 flex-wrap items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            <h3 className="m-0 text-fm-sm font-semibold text-[var(--fm-text-primary)]">
              Archived Scalar Traces
            </h3>
            <Badge variant="secondary">Archived · Non-live</Badge>
          </div>

          <SegmentedControl<ArchivedTraceMode>
            aria-label="Archived scalar trace group"
            columns={2}
            options={[
              { value: "magnetization", label: "⟨m(t)⟩" },
              {
                value: "energies",
                label: "E(t)",
                disabled: archivedTraces.energySeries.length === 0,
              },
            ]}
            value={settings.archivedTraceMode}
            onValueChange={(mode) => viewStore.patch({ archivedTraceMode: mode })}
          />
        </header>

        {(settings.archivedTraceMode === "energies"
          ? archivedTraces.energySeries
          : archivedTraces.magnetizationSeries
        ).length > 0 ? (
          <ScientificEChart
            ariaLabel={`Archived ${settings.archivedTraceMode} trace for ${activeSource.label}`}
            height={220}
            optionBuilder={archivedTraceOptionBuilder}
          />
        ) : (
          <p className="m-0 py-6 text-center text-fm-xs text-[var(--fm-text-muted)]">
            No archived {settings.archivedTraceMode === "energies" ? "energy E(t)" : "magnetization ⟨m(t)⟩"} series saved for this run.
          </p>
        )}
      </section>
    </div>
  );
}
