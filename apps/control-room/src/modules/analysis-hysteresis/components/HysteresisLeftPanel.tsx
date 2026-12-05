"use client";

import { useCallback, useContext, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { Camera, Magnet, Search } from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  getAnalysisSourceAdapterRegistryForApi,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalysisContextStore,
  type AnalyzeModulePanelProps,
} from "@/kernel/analysis";
import type { HysteresisPointSchema } from "@/kernel/api/apiTypes";
import { Badge } from "@/shared/ui/Badge";
import { Input } from "@/shared/ui/Input";
import { cn } from "@/shared/utils/className";

import {
  computeLoopMetricsSummary,
  discoverHysteresisStagesFromDatasets,
  formatFieldWithUnit,
  formatMomentValue,
  getHysteresisPointYValue,
  resolveHysteresisTargetFromSource,
  resolvePreferredStageIdForSource,
  selectHysteresisPointIntoContext,
  type HysteresisStageOption,
  type HysteresisViewMode,
  type HysteresisViewStore,
} from "../hysteresisAnalysisModel";
import { useActiveHysteresisViewStore } from "./useActiveHysteresisViewStore";

export interface HysteresisLeftPanelProps extends AnalyzeModulePanelProps {
  readonly store?: AnalysisContextStore;
  readonly viewStore?: HysteresisViewStore;
}

const BRANCH_PILLS: readonly { readonly id: HysteresisViewMode; readonly label: string }[] = [
  { id: "full", label: "Full" },
  { id: "virgin", label: "Virgin" },
  { id: "forward", label: "Forward" },
  { id: "return", label: "Return" },
  { id: "minor", label: "Minor" },
];

export function HysteresisLeftPanel({
  store: explicitStore,
  viewStore: explicitViewStore,
}: HysteresisLeftPanelProps) {
  const store = useAnalysisContextStore(explicitStore);
  const derivedRegistry = useDerivedDatasetRegistry();
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const adapterRegistry = useMemo(
    () => getAnalysisSourceAdapterRegistryForApi(kernelApi, undefined, derivedRegistry),
    [derivedRegistry, kernelApi],
  );
  const viewStore = useActiveHysteresisViewStore(explicitViewStore);
  const activeSource = useAnalysisContextSelector((s) => s.activeSource, { store });
  const focus = useAnalysisContextSelector((s) => s.focus, { store });

  const settings = useSyncExternalStore(
    useCallback((cb) => viewStore.subscribe(cb), [viewStore]),
    useCallback(() => viewStore.get(), [viewStore]),
    useCallback(() => viewStore.get(), [viewStore]),
  );
  const stageData = useSyncExternalStore(
    useCallback((cb) => viewStore.subscribe(cb), [viewStore]),
    useCallback(() => viewStore.getStageData(), [viewStore]),
    useCallback(() => viewStore.getStageData(), [viewStore]),
  );

  const [stagesState, setStagesState] = useState<{
    readonly sourceId: string;
    readonly stages: readonly HysteresisStageOption[];
  } | null>(null);
  const [pointSearch, setPointSearch] = useState("");
  const stages = useMemo(
    () => (activeSource && stagesState?.sourceId === activeSource.id ? stagesState.stages : []),
    [activeSource, stagesState],
  );

  useEffect(() => {
    if (!activeSource) {
      return;
    }
    let cancelled = false;
    const controller = new AbortController();
    void adapterRegistry
      .listDatasets(activeSource, controller.signal)
      .then((datasets) => {
        if (cancelled) return;
        const discovered = discoverHysteresisStagesFromDatasets(datasets);
        setStagesState({ sourceId: activeSource.id, stages: discovered });
        const existingStageId = resolvePreferredStageIdForSource(
          viewStore.get(),
          activeSource,
        );
        if (discovered.length > 0 && !existingStageId && !focus?.stageId?.trim()) {
          viewStore.patch({
            stageId: discovered[0]?.stageId ?? null,
            stageSourceId: activeSource.id,
          });
        }
      })
      .catch(() => {
        if (!cancelled) setStagesState({ sourceId: activeSource.id, stages: [] });
      });
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [activeSource, adapterRegistry, focus?.stageId, viewStore]);

  const preferredStageId = useMemo(
    () => resolvePreferredStageIdForSource(settings, activeSource),
    [activeSource, settings],
  );

  const target = useMemo(
    () => resolveHysteresisTargetFromSource(activeSource, focus, preferredStageId),
    [activeSource, focus, preferredStageId],
  );

  const points = useMemo(() => stageData?.points ?? [], [stageData?.points]);
  const metricCards = useMemo(
    () => computeLoopMetricsSummary(stageData?.metrics ?? null, points, settings.fieldUnit),
    [points, settings.fieldUnit, stageData?.metrics],
  );

  const filteredPoints = useMemo(() => {
    const q = pointSearch.trim().toLowerCase();
    if (!q) return points;
    return points.filter((pt) => {
      const hay = `${pt.point_id} ${pt.field_value_mT.toFixed(2)} ${pt.branch_id ?? ""}`.toLowerCase();
      return hay.includes(q);
    });
  }, [pointSearch, points]);

  const handleSelectPoint = useCallback(
    (point: HysteresisPointSchema) => {
      if (!activeSource || !target) return;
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

  return (
    <aside
      aria-label="Hysteresis navigation"
      className="flex h-full min-h-0 min-w-0 flex-col bg-[var(--fm-bg-panel)] text-[var(--fm-text-primary)]"
    >
      <div className="grid min-w-0 gap-2 border-b border-[var(--fm-border-subtle)] p-2.5">
        <div className="flex min-w-0 items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-1.5">
            <Magnet
              aria-hidden="true"
              className="h-3.5 w-3.5 shrink-0 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]"
            />
            <span className="truncate text-fm-xs font-semibold">
              {activeSource?.label ?? "No source selected"}
            </span>
          </div>
          <Badge variant="secondary">{points.length} pts</Badge>
        </div>

        {stages.length > 1 ? (
          <div className="grid min-w-0 gap-1">
            <span className="text-[11px] text-[var(--fm-text-muted)]">Hysteresis Stage</span>
            <div className="flex flex-wrap gap-1" role="toolbar" aria-label="Hysteresis stages">
              {stages.map((stage) => {
                const pressed = (preferredStageId ?? target?.stageId) === stage.stageId;
                return (
                  <button
                    key={stage.stageId}
                    aria-pressed={pressed}
                    className={cn(
                      "rounded border px-2 py-0.5 text-[11px] font-medium",
                      pressed
                        ? "border-[var(--fm-analyze-accent,var(--fm-chart-mauve))] bg-[var(--fm-analyze-accent-soft,var(--fm-bg-selected))] text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]"
                        : "border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] text-[var(--fm-text-secondary)]",
                    )}
                    type="button"
                    onClick={() =>
                      viewStore.patch({
                        stageId: stage.stageId,
                        stageSourceId: activeSource?.id ?? null,
                        activePointId: null,
                      })
                    }
                  >
                    {stage.label}
                  </button>
                );
              })}
            </div>
          </div>
        ) : null}

        <div className="flex min-w-0 flex-wrap gap-1" role="toolbar" aria-label="Branch filter">
          {BRANCH_PILLS.map((pill) => {
            const pressed = settings.viewMode === pill.id;
            return (
              <button
                key={pill.id}
                aria-pressed={pressed}
                className={cn(
                  "rounded-full border px-2 py-0.5 text-[11px] font-medium",
                  pressed
                    ? "border-[var(--fm-analyze-accent,var(--fm-chart-mauve))] bg-[var(--fm-analyze-accent-soft,var(--fm-bg-selected))] text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]"
                    : "border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] text-[var(--fm-text-secondary)] hover:bg-[var(--fm-bg-hover)]",
                )}
                type="button"
                onClick={() => viewStore.patch({ viewMode: pill.id })}
              >
                {pill.label}
              </button>
            );
          })}
        </div>

        <dl className="m-0 grid grid-cols-2 gap-1.5 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2 text-[11px]">
          {metricCards.slice(0, 4).map((metric) => (
            <div key={metric.id} className="grid min-w-0 gap-0.5">
              <dt className="text-[var(--fm-text-muted)]">
                <span className="font-[var(--fm-font-symbol)] italic">{metric.symbol}</span>
                {metric.subscript ? <sub>{metric.subscript}</sub> : null}
                {metric.superscript ? <sup>{metric.superscript}</sup> : null}
              </dt>
              <dd className="m-0 truncate font-mono tabular-nums text-[var(--fm-text-primary)]">
                {metric.formattedValue}
              </dd>
            </div>
          ))}
        </dl>

        <div className="relative min-w-0">
          <Search
            aria-hidden="true"
            className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--fm-text-muted)]"
          />
          <Input
            aria-label="Filter hysteresis field points"
            className="w-full pl-7 text-fm-xs"
            placeholder="Filter field points (mT, branch)…"
            value={pointSearch}
            onChange={(event) => setPointSearch(event.target.value)}
          />
        </div>
      </div>

      <ul
        aria-label="Hysteresis field points"
        className="m-0 grid min-h-0 min-w-0 flex-1 list-none content-start gap-1 overflow-y-auto overscroll-contain p-2 [scrollbar-gutter:stable]"
      >
        {filteredPoints.length === 0 ? (
          <li className="p-2 text-fm-xs text-[var(--fm-text-muted)]">
            {activeSource
              ? "No field points loaded for this source."
              : "Open a run in Runs & Sweeps to inspect hysteresis points."}
          </li>
        ) : (
          filteredPoints.map((pt) => {
            const isSelected = settings.activePointId === pt.point_id;
            const hasSnapshot = Boolean(pt.snapshot_id);
            return (
              <li key={pt.point_id} className="min-w-0">
                <button
                  aria-current={isSelected ? "true" : undefined}
                  aria-pressed={isSelected}
                  className={cn(
                    "flex w-full min-w-0 items-center justify-between gap-2 rounded border px-2 py-1.5 text-left text-fm-xs tabular-nums transition-colors",
                    isSelected
                      ? "border-[var(--fm-analyze-accent,var(--fm-chart-mauve))] bg-[var(--fm-analyze-accent-soft,var(--fm-bg-selected))] text-[var(--fm-text-primary)]"
                      : "border-[var(--fm-border-subtle)] bg-[var(--fm-bg-surface)] text-[var(--fm-text-secondary)] hover:bg-[var(--fm-bg-hover)]",
                  )}
                  type="button"
                  onClick={() => handleSelectPoint(pt)}
                >
                  <div className="grid min-w-0">
                    <span className="truncate font-mono text-[11px] font-medium text-[var(--fm-text-primary)]">
                      #{pt.point_id} · {formatFieldWithUnit(pt.field_value_mT, settings.fieldUnit, 2)}
                    </span>
                    <span className="truncate text-[11px] text-[var(--fm-text-muted)]">
                      M = {formatMomentValue(getHysteresisPointYValue(pt, settings.yAxisKey), 4)}
                      {pt.branch_id ? ` · ${pt.branch_id}` : ""}
                    </span>
                  </div>
                  {hasSnapshot ? (
                    <Camera
                      aria-label="Field snapshot available"
                      className="h-3.5 w-3.5 shrink-0 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]"
                    />
                  ) : null}
                </button>
              </li>
            );
          })
        )}
      </ul>
    </aside>
  );
}
