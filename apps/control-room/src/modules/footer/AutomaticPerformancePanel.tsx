"use client";

import {
  Activity,
  AlertTriangle,
  ChartSpline,
  Clipboard,
  ClipboardCheck,
  Info,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { DIAGNOSTICS_RUN_PERFORMANCE_PATH } from "@/kernel/api/apiPaths";
import {
  isRunPerformanceObservationBusyError,
  useRunPerformanceResource,
} from "@/kernel/resources/studyRuntimeResources";
import { InteractiveChartSurface } from "@/shared/analysis-charts/InteractiveChartSurface";
import { copyTextToClipboard } from "@/shared/browser/copyTextToClipboard";
import { Button } from "@/shared/ui/Button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";

import {
  AUTOMATIC_PERFORMANCE_CHART_SAMPLE_LIMIT,
  AUTOMATIC_PERFORMANCE_METRICS,
  buildAutomaticPerformanceChartSeries,
  buildAutomaticPerformancePanelModel,
  resolveAutomaticPerformanceStatusTone,
  serializeAutomaticPerformanceSnapshot,
  type AutomaticPerformanceMetricId,
} from "./automaticPerformanceModel";

type CopyFeedbackState = "copied" | "failed" | "idle";

export type RunPerformanceResourceState = ReturnType<
  typeof useRunPerformanceResource
>;

export interface AutomaticPerformancePanelProps {
  isTallDock?: boolean;
  onAnnounce?: (message: string) => void;
  resource?: RunPerformanceResourceState;
}

export function AutomaticPerformancePanel(
  props: AutomaticPerformancePanelProps = {},
) {
  if (props.resource) {
    return (
      <AutomaticPerformancePanelView
        isTallDock={props.isTallDock}
        onAnnounce={props.onAnnounce}
        resource={props.resource}
      />
    );
  }
  return <StandaloneAutomaticPerformancePanel {...props} />;
}

function StandaloneAutomaticPerformancePanel({
  isTallDock,
  onAnnounce,
}: Omit<AutomaticPerformancePanelProps, "resource">) {
  const resource = useRunPerformanceResource();
  return (
    <AutomaticPerformancePanelView
      isTallDock={isTallDock}
      onAnnounce={onAnnounce}
      resource={resource}
    />
  );
}

export function AutomaticPerformancePanelView({
  isTallDock = false,
  onAnnounce,
  resource,
}: {
  isTallDock?: boolean;
  onAnnounce?: (message: string) => void;
  resource: RunPerformanceResourceState;
}) {
  const [metricId, setMetricId] =
    useState<AutomaticPerformanceMetricId>("cpu_percent");
  const [showHistory, setShowHistory] = useState(false);
  const [copyStatus, setCopyStatus] = useState<CopyFeedbackState>("idle");
  const [localAnnouncement, setLocalAnnouncement] = useState("");
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const model = useMemo(
    () => buildAutomaticPerformancePanelModel(resource.data),
    [resource.data],
  );
  const metric = AUTOMATIC_PERFORMANCE_METRICS.find(({ id }) => id === metricId)!;
  const series = useMemo(
    () => buildAutomaticPerformanceChartSeries(resource.data, metricId),
    [metricId, resource.data],
  );
  const surface = useMemo(
    () => ({
      ariaLabel: `Automatic performance history: ${metric.label}`,
      chartId: `automatic-performance:${resource.data?.run_id ?? "unverified"}:${metricId}`,
      presentationCopy: {
        empty: `No ${metric.label.toLowerCase()} samples`,
        error: `${metric.label} history unavailable`,
        hidden: "No performance series is visible",
        loading: `Loading ${metric.label.toLowerCase()} history`,
      },
      provenance: {
        dataRevision: resource.data?.revision ?? null,
        decimation: `bounded source history (up to ${AUTOMATIC_PERFORMANCE_CHART_SAMPLE_LIMIT} samples)`,
        descriptorId: `diagnostics:run-performance:${metricId}`,
        query: metric.label,
        resourceKey: DIAGNOSTICS_RUN_PERFORMANCE_PATH,
        runId: resource.data?.run_id ?? null,
      },
    }),
    [metric.label, metricId, resource.data?.revision, resource.data?.run_id],
  );

  const summaryMetrics = [
    { label: "Elapsed", value: model.elapsed },
    { label: "Stage rate", value: model.stageRate },
    { label: "CPU/core", value: model.cpu },
    { label: "GPU/device", value: model.gpu },
  ];
  const primaryDetailMetrics = [
    { label: "Wall / step", value: model.latestStepWall },
    { label: "Line search", value: model.latestEvaluateWall },
    { label: "Process RSS", value: model.residentMemory },
    { label: "GPU memory", value: model.gpuMemory },
    { label: "GPU power", value: model.gpuPower },
    { label: "Rejected", value: model.latestRejectedAttempts },
    { label: "Step records", value: model.stepCallbacks },
    { label: "Samples", value: model.observedRows },
  ];
  const extraDetailMetrics = [
    { label: "Dropped rows", value: model.droppedRows },
    { label: "Overhead", value: model.collectionOverhead },
    { label: "Sequence", value: model.sampleSequence },
  ];

  const observationBusy = isRunPerformanceObservationBusyError(
    resource.error ?? resource.refreshError,
  );
  const chartResourceStatus = observationBusy
    ? resource.data
      ? "stale"
      : "loading"
    : resource.status;
  const statusLabel = resourceStatusLabel(
    resource.status,
    resource.data?.state,
    observationBusy,
  );
  const statusTone = resolveAutomaticPerformanceStatusTone(
    resource.status,
    resource.data?.state,
    observationBusy,
  );
  const refreshStatus = observationBusy
    ? resource.data
      ? "Updating; keeping the last verified performance snapshot visible."
      : "Updating; waiting for the first verified performance snapshot."
    : refreshNotice(
        resource.status,
        resource.error,
        resource.refreshError,
        resource.data !== null,
      );

  const announceFeedback = (message: string) => {
    if (onAnnounce) {
      onAnnounce(message);
    } else {
      setLocalAnnouncement(message);
    }
  };

  const copyPerformanceSnapshot = async () => {
    const text = serializeAutomaticPerformanceSnapshot(
      resource.data,
      model,
      statusLabel,
    );
    try {
      await copyTextToClipboard(text);
      setCopyStatus("copied");
      announceFeedback("Automatic performance snapshot copied to clipboard.");
    } catch {
      setCopyStatus("failed");
      announceFeedback("Failed to copy automatic performance snapshot.");
    }
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = window.setTimeout(() => {
      setCopyStatus("idle");
      copyTimerRef.current = null;
    }, 2000);
  };

  const renderMetrics = isTallDock || !showHistory;
  const renderHistory = isTallDock || showHistory;

  return (
    <section
      aria-label="Automatic performance"
      className="fm-footer-card fm-auto-performance"
      data-category="runtime"
    >
      {!onAnnounce ? (
        <div
          className="fm-footer-live-region"
          role="status"
          aria-live="polite"
          aria-atomic="true"
        >
          {localAnnouncement}
        </div>
      ) : null}
      <div className="fm-footer-card__header fm-auto-performance__header">
        <span className="fm-footer-card__title">
          <span className="fm-footer-card__dot" aria-hidden="true" />
          <Activity size={13} aria-hidden="true" />
          <span>Automatic performance</span>
        </span>
        <div className="fm-footer-card__meta fm-auto-performance__header-meta">
          <span
            className="fm-footer-badge fm-auto-performance__status"
            data-tone={statusTone}
          >
            <span
              className="fm-footer-diagnostics__status-dot"
              data-tone={statusTone}
              aria-hidden="true"
            />
            {statusLabel}
          </span>
          <div
            className="fm-auto-performance__actions"
            role="group"
            aria-label="Automatic performance view actions"
          >
            {!isTallDock ? (
              <button
                type="button"
                className="fm-footer-chip fm-auto-performance__history-toggle"
                aria-pressed={showHistory}
                onClick={() => setShowHistory((current) => !current)}
              >
                <ChartSpline size={12} aria-hidden="true" />
                <span>{showHistory ? "Metrics" : "History"}</span>
              </button>
            ) : null}
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="fm-auto-performance__copy-btn"
              aria-label="Copy automatic performance snapshot"
              title="Copy automatic performance snapshot"
              onClick={copyPerformanceSnapshot}
            >
              {copyStatus === "copied" ? (
                <ClipboardCheck size={13} aria-hidden="true" />
              ) : (
                <Clipboard size={13} aria-hidden="true" />
              )}
            </Button>
          </div>
        </div>
      </div>

      <div className="fm-footer-card__body fm-footer-scroll fm-auto-performance__body">
        {resource.data?.reason ? (
          <p className="fm-auto-performance__notice" role="status">
            <AlertTriangle size={12} aria-hidden="true" />
            <span>{resource.data.reason}</span>
          </p>
        ) : null}
        {resource.data?.gpu_unavailable_reason ? (
          <p className="fm-auto-performance__notice" role="status">
            <Info size={12} aria-hidden="true" />
            <span>GPU telemetry: {resource.data.gpu_unavailable_reason}</span>
          </p>
        ) : null}
        {refreshStatus ? (
          <p className="fm-auto-performance__notice" role="status">
            <Info size={12} aria-hidden="true" />
            <span>{refreshStatus}</span>
          </p>
        ) : null}

        {renderMetrics ? (
          <>
            <dl
              className="fm-auto-performance__summary"
              aria-label="Run stage summary"
            >
              {summaryMetrics.map(({ label, value }) => (
                <div className="fm-auto-performance__stat" key={label}>
                  <dt>{label}</dt>
                  <dd tabIndex={0} title={value}>
                    {value}
                  </dd>
                </div>
              ))}
            </dl>
            <dl
              className="fm-auto-performance__details"
              aria-label="Collected performance statistics"
            >
              {primaryDetailMetrics.map(({ label, value }) => (
                <div className="fm-auto-performance__detail" key={label}>
                  <dt>{label}</dt>
                  <dd title={value}>{value}</dd>
                </div>
              ))}
            </dl>
            <div
              className="fm-auto-performance__identity"
              tabIndex={0}
              title={model.identity}
            >
              {model.identity}
            </div>
            <details className="fm-auto-performance__more">
              <summary className="fm-auto-performance__more-summary">
                <span>Collection counters &amp; scope notes</span>
              </summary>
              <dl
                className="fm-auto-performance__details fm-auto-performance__details--extra"
                aria-label="Additional performance counters"
              >
                {extraDetailMetrics.map(({ label, value }) => (
                  <div className="fm-auto-performance__detail" key={label}>
                    <dt>{label}</dt>
                    <dd>{value}</dd>
                  </div>
                ))}
              </dl>
              <p className="fm-auto-performance__scope-note">
                Stage rate uses the verified step-index span over runner-stage
                elapsed time. The interval includes stage initialization and
                finalization, but excludes admission and meshing preparation.
                Wall / step averages the observed callback interval over its
                step-index gap; batched steps share an average. Phase times can
                overlap.
              </p>
              <p className="fm-auto-performance__scope-note">
                GPU scope: {model.gpuScope}. Whole-device utilization is not
                kernel occupancy.
              </p>
            </details>
          </>
        ) : null}

        {renderHistory ? (
          <div className="fm-auto-performance__history">
            <div className="fm-auto-performance__chart-header">
              <span id="automatic-performance-metric-label">Recent history</span>
              <Select
                value={metricId}
                onValueChange={(value) =>
                  setMetricId(value as AutomaticPerformanceMetricId)
                }
              >
                <SelectTrigger
                  aria-labelledby="automatic-performance-metric-label"
                  className="fm-auto-performance__metric-select"
                  density="compact"
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {AUTOMATIC_PERFORMANCE_METRICS.map((option) => (
                    <SelectItem key={option.id} value={option.id}>
                      {option.label} ({option.unit})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            <p className="fm-auto-performance__metric-description">
              {metric.description} X axis: elapsed runner-stage time in seconds
              (latest {AUTOMATIC_PERFORMANCE_CHART_SAMPLE_LIMIT} samples max).
            </p>
            {series.length > 0 ? (
              <div className="fm-auto-performance__chart">
                <InteractiveChartSurface
                  allSeries={series}
                  dataStatus={chartResourceStatus}
                  series={series}
                  surface={surface}
                  ownerStatus={resource.data?.state}
                  xAxisLabel="Elapsed stage time"
                />
              </div>
            ) : (
              <div
                className="fm-footer-empty-strip fm-auto-performance__empty"
                role="status"
                aria-live="polite"
              >
                {emptyHistoryMessage({
                  metric: metric.label,
                  resourceError: observationBusy
                    ? undefined
                    : resource.error?.message,
                  resourceStatus: chartResourceStatus,
                  state: resource.data?.state,
                  reason: resource.data?.reason,
                  gpuReason: resource.data?.gpu_unavailable_reason,
                  sampleCount: model.sampleCount,
                })}
              </div>
            )}
          </div>
        ) : null}
      </div>
    </section>
  );
}

function emptyHistoryMessage({
  gpuReason,
  metric,
  reason,
  resourceError,
  resourceStatus,
  sampleCount,
  state,
}: {
  gpuReason: string | null | undefined;
  metric: string;
  reason: string | null | undefined;
  resourceError: string | undefined;
  resourceStatus: string;
  sampleCount: number;
  state: string | undefined;
}): string {
  if (resourceStatus === "loading") {
    return "Loading automatic performance samples.";
  }
  if (resourceStatus === "error") {
    return `Automatic performance is unavailable${resourceError ? `: ${resourceError}` : "."}`;
  }
  if (state === "unavailable") {
    return (
      reason ??
      "Automatic samples are unavailable because no verified run attempt was published."
    );
  }
  if (sampleCount === 0) {
    return (
      reason ??
      "No automatic performance samples have been published for this stage."
    );
  }
  if (metric.toLowerCase().startsWith("gpu") && gpuReason) return gpuReason;
  return `No ${metric.toLowerCase()} samples are available in the recent history.`;
}

function resourceStatusLabel(
  resourceStatus: string,
  runState: string | undefined,
  observationBusy: boolean,
): string {
  if (observationBusy) return "Updating";
  if (resourceStatus === "error") return "Error";
  if (resourceStatus === "stale") return "Updating";
  if (resourceStatus === "loading") return "Loading";
  if (resourceStatus === "idle") return "Idle";
  if (!runState) return "Pending";
  return runState
    .replaceAll("_", " ")
    .replace(/^\w/, (letter) => letter.toUpperCase());
}

function refreshNotice(
  resourceStatus: string,
  error: Error | null,
  refreshError: Error | null | undefined,
  hasCachedData: boolean,
): string | null {
  if (!hasCachedData) return null;
  const failure = refreshError ?? error;
  if (resourceStatus === "stale") {
    return failure
      ? `Updating with the last sample; a previous refresh failed: ${failure.message}`
      : "Updating; showing the last published sample.";
  }
  if (resourceStatus === "error") {
    return `Refresh failed; showing the last published sample${failure ? `: ${failure.message}` : "."}`;
  }
  return null;
}
