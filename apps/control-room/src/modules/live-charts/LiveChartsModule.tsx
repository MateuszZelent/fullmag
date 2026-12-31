"use client";

import { useCallback, useEffect, useMemo, useState } from "react";

import { analysisContextStore, buildActiveStudySourceId } from "@/kernel/analysis";
import { createCommandContext } from "@/kernel/commands/commandContext";
import {
  useFrequencyDomainManifestResource,
  useFrequencyDomainResponseSweepResource,
  useHysteresisMetricsResource,
  useHysteresisPointsResource,
  useStageExecutionResource,
} from "@/kernel/resources/studyRuntimeResources";
import { useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";
import type { ModuleProps } from "@/kernel/types";
import { analysisWorkspaceStore } from "@/kernel/workspace/analysisWorkspace";
import { liveChartPreferencesStore } from "@/kernel/workspace/liveChartPreferences";
import { quickChartWorkspaceStore } from "@/kernel/workspace/quickChartWorkspace";
import { useLiveChartPreferencesHydration } from "@/kernel/workspace/useLiveChartPreferencesHydration";
import { useLiveChartsWorkspaceSelector } from "@/kernel/workspace/useLiveChartsWorkspace";

import { LiveChartsView } from "./LiveChartsView";
import {
  buildLiveFmrSeries,
  buildLiveHysteresisSeries,
  detectActiveLiveStudyModules,
  formatHysteresisMetricsSummary,
} from "./liveChartsStudyModules";
import {
  LIVE_CHARTS_QUICK_CHART_PREFIX,
  liveChartsUiStore,
  useLiveChartsUiSelector,
  type LiveChartPaneKey,
} from "./liveChartsUiStore";
import { useLiveChartsController } from "./useLiveChartsController";

export { LiveChartsView } from "./LiveChartsView";
export { LiveChartSignalBrowser } from "./components/LiveChartSignalBrowser";

/**
 * LiveChartsModule — Viewport surface for synchronized live simulation telemetry.
 *
 * LC-02: Never auto-hijacks the right Inspector or overwrites user selection on
 * mount or preset change. Inspector updates strictly on explicit user point clicks.
 */
export default function LiveChartsModule({ kernel }: ModuleProps) {
  const viewTab = useLiveChartsUiSelector((state) => state.viewTab);
  const selectedDescriptorId = useLiveChartsWorkspaceSelector(
    (state) => state.selectedDescriptorId,
  );
  const activeDescriptorId = selectedDescriptorId ?? "magnetization";
  const preferences = useLiveChartPreferencesHydration(activeDescriptorId);
  const paused = preferences.descriptor?.liveMode === "paused";

  // Thin status revision for paused "+N new · Resume" badge (zero heavy payload fetches).
  const scalarsRevision = useSessionStatusSelector(
    (status) => status.data?.resources.scalars_revision ?? null,
    { enabled: Boolean(kernel.api) },
  );
  const [pausedBaseline, setPausedBaseline] = useState<number | null>(null);
  if (!paused && pausedBaseline !== null) {
    setPausedBaseline(null);
  } else if (paused && pausedBaseline === null && typeof scalarsRevision === "number") {
    setPausedBaseline(scalarsRevision);
  }
  const pausedNewCount =
    paused &&
    typeof scalarsRevision === "number" &&
    pausedBaseline !== null
      ? Math.max(0, scalarsRevision - pausedBaseline)
      : 0;

  // Stage execution & frequency manifest drive clickable Stage Ribbon AND dynamic study modules.
  const stageExecution = useStageExecutionResource({ enabled: !paused });
  const frequencyManifest = useFrequencyDomainManifestResource({ enabled: !paused });

  const activeStudyModules = useMemo(
    () =>
      detectActiveLiveStudyModules(stageExecution.data, frequencyManifest.data),
    [frequencyManifest.data, stageExecution.data],
  );

  // If a previously active dynamic study module becomes inactive, fall back cleanly to Overview.
  useEffect(() => {
    if (viewTab === "hysteresis" && !activeStudyModules.hysteresis) {
      liveChartsUiStore.setViewTab("overview");
    } else if (viewTab === "fmr" && !activeStudyModules.fmr) {
      liveChartsUiStore.setViewTab("overview");
    }
  }, [activeStudyModules.fmr, activeStudyModules.hysteresis, viewTab]);

  // Dynamic study module payloads load ONLY when their contextual module is active AND selected.
  const hysteresisStageId = activeStudyModules.hysteresis?.stageId ?? null;
  const loadHysteresis = !paused && viewTab === "hysteresis" && Boolean(hysteresisStageId);
  const hysteresisPoints = useHysteresisPointsResource(hysteresisStageId, {
    enabled: loadHysteresis,
  });
  const hysteresisMetrics = useHysteresisMetricsResource(hysteresisStageId, {
    enabled: loadHysteresis,
  });
  const hysteresisSeries = useMemo(
    () => buildLiveHysteresisSeries(hysteresisPoints.data),
    [hysteresisPoints.data],
  );
  const hysteresisMetricsLabel = useMemo(
    () => formatHysteresisMetricsSummary(hysteresisMetrics.data),
    [hysteresisMetrics.data],
  );

  const loadFmr = !paused && viewTab === "fmr" && Boolean(activeStudyModules.fmr);
  const fmrSweep = useFrequencyDomainResponseSweepResource({ enabled: loadFmr });
  const fmrSeries = useMemo(
    () => buildLiveFmrSeries(fmrSweep.data, frequencyManifest.data),
    [fmrSweep.data, frequencyManifest.data],
  );

  const handlePinToQuickChart = useCallback(
    (paneKey: LiveChartPaneKey, paneSeriesIds: readonly string[]) => {
      const currentPrefs =
        liveChartPreferencesStore.getSnapshot().descriptors[activeDescriptorId];
      const xAxisId = currentPrefs?.xAxisId ?? "t";
      const prefix = `data.table:default:${xAxisId}:`;
      const normalizedIds = paneSeriesIds
        .map((id) => {
          if (id.startsWith(prefix)) return id;
          const column = id.split(":").at(-1);
          return column ? `${prefix}${column}` : null;
        })
        .filter((id): id is string => id !== null);
      if (normalizedIds.length === 0) return;

      const fixedRange =
        currentPrefs?.range.mode === "fixed"
          ? { fromSI: currentPrefs.range.fromSI, toSI: currentPrefs.range.toSI }
          : null;

      quickChartWorkspaceStore.pin({
        chartId: `${LIVE_CHARTS_QUICK_CHART_PREFIX}${paneKey}:${xAxisId}`,
        displayUnits: currentPrefs?.displayUnits ?? {},
        range: fixedRange,
        selectedSeriesIds: normalizedIds,
        tableId: "default",
        xAxisId,
      });
      kernel.layout.openBottomPanel("quick-chart");
    },
    [activeDescriptorId, kernel.layout],
  );

  const handleSendWindowToFft = useCallback(
    (fromSI: number, toSI: number) => {
      if (!Number.isFinite(fromSI) || !Number.isFinite(toSI) || fromSI === toSI) return;
      const lo = Math.min(fromSI, toSI);
      const hi = Math.max(fromSI, toSI);
      analysisWorkspaceStore.setActiveSurface("dynamics");
      analysisWorkspaceStore.setSelectedDatasetRef("default");
      analysisWorkspaceStore.setActiveDescriptorId("dynamics:default");
      analysisWorkspaceStore.setActiveDescriptorView({
        descriptorId: "dynamics:default",
        displayUnits: {},
        range: { fromSI: lo, toSI: hi },
        selectedSeriesIds: [],
      });
      const activeStage =
        stageExecution.data?.stages?.find(
          (stage) => stage.index === stageExecution.data?.active_stage_index,
        )?.stage_id ?? undefined;
      const ctxStore = kernel.analysisContext ?? analysisContextStore;
      const currentSource = ctxStore.get().activeSource;
      const sessionId = kernel.api?.getActiveSessionId?.() ?? "current";
      const apiBaseUrl =
        typeof kernel.api?.getBaseUrl === "function" ? kernel.api.getBaseUrl() : null;
      const sessionScopeKey = kernel.api?.getSessionScopeKey?.() ?? null;
      const targetSource = currentSource ?? {
        kind: "active-study" as const,
        id: buildActiveStudySourceId({
          apiBaseUrl,
          sessionId,
          sessionScopeKey,
          runId: "current",
        }),
        sessionId,
        runId: "current",
        status: "running" as const,
        label: "Active Study",
      };
      ctxStore.applyOpenTarget({
        source: targetSource,
        moduleId: "analysis.fft-spectrum",
        viewSurface: "charts",
        focus: {
          datasetId: "table:default",
          ...(activeStage ? { stageId: activeStage } : {}),
          timeWindowS: [lo, hi],
          timeWindowSeriesId: activeDescriptorId,
        },
      });
      void kernel.commands.execute(
        "analysis-plots.open",
        createCommandContext("live-charts", kernel, {
          input: {
            datasetRef: "table:default",
            surface: "dynamics",
            tableId: "default",
          },
          sourceDetail: "live-charts-fft-handoff",
        }),
      );
    },
    [activeDescriptorId, kernel, stageExecution.data],
  );

  const handleOpen2dSplit = useCallback(() => {
    kernel.layout.setActiveViewportMainModule("field-map");
    kernel.layout.setFocusedSlot("viewport-main");
  }, [kernel.layout]);

  const controller = useLiveChartsController(kernel.selection, {
    activeStudyModules,
    fmrSeries,
    hysteresisMetricsLabel,
    hysteresisSeries,
    onOpen2dSplit: handleOpen2dSplit,
    onPinToQuickChart: handlePinToQuickChart,
    onSendWindowToFft: handleSendWindowToFft,
    pausedNewCount,
    stageExecution: stageExecution.data,
  });

  return <LiveChartsView {...controller} />;
}
