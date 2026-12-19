"use client";

import {
  Activity,
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  Flame,
  Gauge,
  GitCompare,
  Play,
  RotateCcw,
  ShieldCheck,
  Sparkles,
  TrendingUp,
} from "lucide-react";
import { useCallback, useMemo, useState } from "react";

import {
  analysisContextStore,
  openAnalyzeForSource,
  type AnalysisContextStore,
  type AnalysisSource,
  type OpenAnalyzeForSourceInput,
} from "@/kernel/analysis";
import type {
  HysteresisSupervisorComparisonVariantRequest,
  HysteresisSupervisorEventSchema,
  HysteresisSupervisorLogResource,
  HysteresisSupervisorSummarySchema,
} from "@/kernel/api/apiTypes";
import { useHysteresisSupervisorLogResource } from "@/kernel/resources/studyRuntimeResources";
import type { KernelApi } from "@/kernel/types";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

export type SupervisorEventFilter =
  | "all"
  | "rollbacks"
  | "saddle"
  | "escalations"
  | "plateau"
  | "advisories";

export interface HysteresisSupervisorInspectorProps {
  readonly stageId: string;
  readonly kernel?: KernelApi | null;
  readonly analysisContext?: AnalysisContextStore | null;
  /** Optional externally-loaded log (e.g. from Analyze -> Hysteresis sessionless run). */
  readonly supervisorLog?: HysteresisSupervisorLogResource | null;
  /** Disable internal live-session resource hook when `supervisorLog` is supplied externally. */
  readonly useLiveResource?: boolean;
  /** Optional callback to focus a field point H [mT] on the M(H) plot. */
  readonly onSelectFieldMt?: (fieldMt: number) => void;
  /** Optional callback invoked after a comparison variant is launched. */
  readonly onComparisonVariantLaunched?: (variant: {
    readonly variantRunId: string;
    readonly folderPath: string;
    readonly stageId: string;
    readonly label: string;
    readonly recommendedTool: string;
  }) => void;
}

interface EventCategoryStyle {
  readonly label: string;
  readonly borderClass: string;
  readonly badgeClass: string;
  readonly accentColor: string;
  readonly category: Exclude<SupervisorEventFilter, "all">;
}

export function classifySupervisorEvent(
  event: HysteresisSupervisorEventSchema,
): EventCategoryStyle {
  if (
    event.action === "advise" ||
    event.outcome === "advisory" ||
    event.detector === "preflight"
  ) {
    return {
      label: event.detector === "preflight" ? "Preflight Advisory" : "Advisory",
      borderClass: "border-l-[var(--fm-warn-border,var(--fm-warning-text))]",
      badgeClass:
        "bg-[var(--fm-warn-surface,var(--fm-bg-surface))] text-[var(--fm-warn-text,var(--fm-warning-text))]",
      accentColor: "var(--fm-warn-text, var(--fm-warning-text))",
      category: "advisories",
    };
  }
  if (event.outcome === "saddle_escaped") {
    return {
      label: "Saddle Escape",
      borderClass: "border-l-[var(--fm-error-border,var(--fm-danger-text))]",
      badgeClass:
        "bg-[var(--fm-error-surface,var(--fm-bg-surface))] text-[var(--fm-error-text,var(--fm-danger-text))]",
      accentColor: "var(--fm-error-text, var(--fm-danger-text))",
      category: "saddle",
    };
  }
  if (event.outcome === "minimum_certified") {
    return {
      label: "Minimum Certified",
      borderClass: "border-l-[var(--fm-ok-border,var(--fm-success-text))]",
      badgeClass:
        "bg-[var(--fm-ok-surface,var(--fm-bg-surface))] text-[var(--fm-ok-text,var(--fm-success-text))]",
      accentColor: "var(--fm-ok-text, var(--fm-success-text))",
      category: "saddle",
    };
  }
  if (
    event.action === "perturbation_probe" ||
    event.action === "thermal_kick_quench" ||
    event.detector === "saddle_lock_in"
  ) {
    return {
      label:
        event.action === "thermal_kick_quench"
          ? "Thermal Kick + Quench"
          : "Saddle Probe",
      borderClass: "border-l-[var(--fm-accent-border,var(--fm-mauve-text))]",
      badgeClass:
        "bg-[var(--fm-bg-surface)] text-[var(--fm-accent-text,var(--fm-mauve-text))]",
      accentColor: "var(--fm-accent-text, var(--fm-mauve-text))",
      category: "saddle",
    };
  }
  if (
    event.action === "rollback_and_shrink" ||
    event.outcome === "step_shrunk" ||
    event.detector === "overshoot_jump"
  ) {
    return {
      label: "Rollback / Refine",
      borderClass: "border-l-[var(--fm-info-border,var(--fm-blue-text))]",
      badgeClass:
        "bg-[var(--fm-info-surface,var(--fm-bg-surface))] text-[var(--fm-info-text,var(--fm-blue-text))]",
      accentColor: "var(--fm-info-text, var(--fm-blue-text))",
      category: "rollbacks",
    };
  }
  if (
    event.action === "escalate_solver" ||
    event.outcome === "escalated" ||
    event.detector === "stall_non_convergence" ||
    event.detector === "energy_monotonicity"
  ) {
    return {
      label: "Solver Escalate",
      borderClass: "border-l-[var(--fm-warn-border,var(--fm-warning-text))]",
      badgeClass:
        "bg-[var(--fm-warn-surface,var(--fm-bg-surface))] text-[var(--fm-warn-text,var(--fm-warning-text))]",
      accentColor: "var(--fm-warn-text, var(--fm-warning-text))",
      category: "escalations",
    };
  }
  if (
    event.action === "accelerate_step" ||
    event.outcome === "step_grown" ||
    event.detector === "plateau_accelerator"
  ) {
    return {
      label: "Plateau Accelerate",
      borderClass: "border-l-[var(--fm-ok-border,var(--fm-success-text))]",
      badgeClass:
        "bg-[var(--fm-ok-surface,var(--fm-bg-surface))] text-[var(--fm-ok-text,var(--fm-success-text))]",
      accentColor: "var(--fm-ok-text, var(--fm-success-text))",
      category: "plateau",
    };
  }
  return {
    label: event.action.replace(/_/g, " "),
    borderClass: "border-l-[var(--fm-border-strong)]",
    badgeClass: "bg-[var(--fm-bg-surface)] text-[var(--fm-text-secondary)]",
    accentColor: "var(--fm-text-muted)",
    category: "rollbacks",
  };
}

function formatEnergyJ(value: number | null | undefined): string {
  if (typeof value !== "number" || !Number.isFinite(value)) return "—";
  if (value === 0) return "0 J";
  return `${value.toExponential(2)} J`;
}

function formatStepMt(value: number | null | undefined): string {
  if (typeof value !== "number" || !Number.isFinite(value)) return "—";
  return `${value.toFixed(value < 1 ? 3 : 2)} mT`;
}

function formatRegimeLabel(regime: string | undefined): string {
  if (regime === "finite_temperature_isothermal") return "Isothermal (T > 0)";
  if (
    regime === "non_conservative_spin_torque" ||
    regime === "non_conservative_driven"
  ) {
    return "Non-conservative (STT/SOT)";
  }
  return "Deterministic (T = 0)";
}

interface ParsedAdvisoryPayload {
  readonly recommendedTool: string;
  readonly reasons: readonly string[];
  readonly grainsPreset?: Record<string, unknown>;
  readonly nucleationSpot?: Record<string, unknown>;
  readonly biasFieldMt?: [number, number, number];
}

function parseAdvisoryPayload(
  event: HysteresisSupervisorEventSchema,
): ParsedAdvisoryPayload | null {
  const raw = event.advisory_payload;
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    if (event.action === "advise" || event.outcome === "advisory") {
      return {
        recommendedTool: "voronoi_grains",
        reasons: event.message ? [event.message] : [],
      };
    }
    return null;
  }
  const rec = raw as Record<string, unknown>;
  const recommendedTool =
    typeof rec.recommended_tool === "string" && rec.recommended_tool.trim()
      ? rec.recommended_tool.trim()
      : "voronoi_grains";
  const reasons = Array.isArray(rec.reasons)
    ? rec.reasons.filter((item): item is string => typeof item === "string")
    : event.message
      ? [event.message]
      : [];
  const grainsPreset =
    rec.grains_preset &&
    typeof rec.grains_preset === "object" &&
    !Array.isArray(rec.grains_preset)
      ? (rec.grains_preset as Record<string, unknown>)
      : undefined;
  const nucleationSpot =
    rec.nucleation_spot &&
    typeof rec.nucleation_spot === "object" &&
    !Array.isArray(rec.nucleation_spot)
      ? (rec.nucleation_spot as Record<string, unknown>)
      : undefined;
  const biasFieldMt =
    Array.isArray(rec.bias_field_mT) &&
    rec.bias_field_mT.length === 3 &&
    rec.bias_field_mT.every((n) => typeof n === "number" && Number.isFinite(n))
      ? ([rec.bias_field_mT[0], rec.bias_field_mT[1], rec.bias_field_mT[2]] as [
          number,
          number,
          number,
        ])
      : undefined;
  return {
    recommendedTool,
    reasons,
    grainsPreset,
    nucleationSpot,
    biasFieldMt,
  };
}

function StepAndEnergySparkline({
  events,
}: {
  readonly events: readonly HysteresisSupervisorEventSchema[];
}) {
  const stepSeries = useMemo(() => {
    const pts: Array<{
      readonly seq: number;
      readonly fieldMt: number;
      readonly stepMt: number;
      readonly deltaEJ: number | null;
      readonly dm: number | null;
      readonly accent: string;
    }> = [];
    for (const ev of events) {
      const stepVal = ev.step_mT_after ?? ev.step_mT_before ?? null;
      const deltaE = ev.metrics?.delta_e_tot_j ?? null;
      const dm = ev.metrics?.dm ?? null;
      if (stepVal == null && deltaE == null && dm == null) continue;
      pts.push({
        seq: ev.seq,
        fieldMt: ev.field_mT,
        stepMt: typeof stepVal === "number" && Number.isFinite(stepVal) ? stepVal : 0,
        deltaEJ: typeof deltaE === "number" && Number.isFinite(deltaE) ? deltaE : null,
        dm: typeof dm === "number" && Number.isFinite(dm) ? dm : null,
        accent: classifySupervisorEvent(ev).accentColor,
      });
    }
    return pts.slice(-80);
  }, [events]);

  if (stepSeries.length === 0) return null;

  const width = 280;
  const stepHeight = 46;
  const energyHeight = 32;
  const maxStep = stepSeries.reduce((acc, item) => Math.max(acc, item.stepMt), 0.1);
  const maxAbsJump = stepSeries.reduce((acc, item) => {
    const mag = item.deltaEJ != null ? Math.abs(item.deltaEJ) : item.dm ?? 0;
    return Math.max(acc, mag);
  }, 1e-30);
  const hasEnergyDeltas = stepSeries.some((item) => item.deltaEJ != null);

  const stepPoints = stepSeries
    .map((pt, idx) => {
      const x =
        stepSeries.length === 1
          ? width / 2
          : (idx / (stepSeries.length - 1)) * (width - 12) + 6;
      const y = stepHeight - 6 - (pt.stepMt / maxStep) * (stepHeight - 12);
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");

  return (
    <div
      className="grid gap-1.5 rounded-[var(--fm-radius-field,10px)] border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5"
      data-testid="supervisor-sparkline"
    >
      <div className="flex items-center justify-between gap-2 text-[11px]">
        <span className="font-medium text-[var(--fm-text-secondary)]">
          ΔH(i) Step Adaptation &amp; {hasEnergyDeltas ? "ΔE_tot Jump" : "|Δm| Jump"}
        </span>
        <span className="font-mono tabular-nums text-[var(--fm-text-muted)]">
          max ΔH = {formatStepMt(maxStep)}
        </span>
      </div>
      <svg
        aria-label="Supervisor field step adaptation and energy jump sparkline"
        className="h-auto w-full overflow-visible"
        role="img"
        viewBox={`0 0 ${width} ${stepHeight + energyHeight + 8}`}
      >
        <line
          stroke="var(--fm-border-subtle)"
          strokeDasharray="2 2"
          x1={4}
          x2={width - 4}
          y1={stepHeight}
          y2={stepHeight}
        />
        <polyline
          fill="none"
          points={stepPoints}
          stroke="var(--fm-info-text, var(--fm-accent))"
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth={1.6}
        />
        {stepSeries.map((pt, idx) => {
          const x =
            stepSeries.length === 1
              ? width / 2
              : (idx / (stepSeries.length - 1)) * (width - 12) + 6;
          const yStep = stepHeight - 6 - (pt.stepMt / maxStep) * (stepHeight - 12);
          const rawVal = hasEnergyDeltas ? (pt.deltaEJ ?? 0) : (pt.dm ?? 0);
          const normH = Math.min(1, Math.abs(rawVal) / maxAbsJump);
          const barH = Math.max(1.5, normH * (energyHeight - 8));
          const barY = stepHeight + 6 + (energyHeight - 8 - barH);
          return (
            <g key={pt.seq}>
              <circle cx={x} cy={yStep} fill={pt.accent} r={2.1}>
                <title>
                  {`#${pt.seq} H=${pt.fieldMt.toFixed(2)} mT · ΔH=${formatStepMt(pt.stepMt)}${pt.deltaEJ != null ? ` · ΔE=${formatEnergyJ(pt.deltaEJ)}` : ""}`}
                </title>
              </circle>
              <rect
                fill={pt.accent}
                height={barH}
                opacity={0.78}
                rx={1}
                width={Math.max(2, Math.min(5, (width - 16) / Math.max(stepSeries.length, 1) - 1))}
                x={x - 1.5}
                y={barY}
              />
            </g>
          );
        })}
      </svg>
    </div>
  );
}

interface HysteresisSupervisorInspectorBodyProps
  extends HysteresisSupervisorInspectorProps {
  readonly resolvedLog: HysteresisSupervisorLogResource | null;
}

function LiveHysteresisSupervisorInspector(
  props: HysteresisSupervisorInspectorProps,
) {
  const liveResource = useHysteresisSupervisorLogResource(props.stageId, {
    enabled: Boolean(props.stageId),
  });
  return (
    <HysteresisSupervisorInspectorBody
      {...props}
      resolvedLog={liveResource.data ?? null}
    />
  );
}

export function HysteresisSupervisorInspector(
  props: HysteresisSupervisorInspectorProps,
) {
  const useLive = props.useLiveResource ?? props.supervisorLog === undefined;
  if (useLive && props.supervisorLog === undefined) {
    return <LiveHysteresisSupervisorInspector {...props} />;
  }
  return (
    <HysteresisSupervisorInspectorBody
      {...props}
      resolvedLog={props.supervisorLog ?? null}
    />
  );
}

function HysteresisSupervisorInspectorBody({
  stageId,
  kernel = null,
  analysisContext = null,
  resolvedLog: log,
  onSelectFieldMt,
  onComparisonVariantLaunched,
}: HysteresisSupervisorInspectorBodyProps) {
  const summary: HysteresisSupervisorSummarySchema | null = log?.summary ?? null;
  const events: readonly HysteresisSupervisorEventSchema[] = useMemo(
    () => (Array.isArray(log?.events) ? log.events : []),
    [log],
  );

  const [filter, setFilter] = useState<SupervisorEventFilter>("all");
  const [launchingSeq, setLaunchingSeq] = useState<number | null>(null);
  const [variantFeedback, setVariantFeedback] = useState<{
    readonly seq: number;
    readonly tone: "ok" | "err";
    readonly message: string;
  } | null>(null);

  const advisoryEvents = useMemo(
    () =>
      events.filter(
        (ev) =>
          ev.action === "advise" ||
          ev.outcome === "advisory" ||
          (ev.detector === "preflight" && Boolean(ev.advisory_payload)),
      ),
    [events],
  );

  const filteredEvents = useMemo(() => {
    if (filter === "all") return events;
    return events.filter((ev) => classifySupervisorEvent(ev).category === filter);
  }, [events, filter]);

  const handleRunComparisonVariant = useCallback(
    async (event: HysteresisSupervisorEventSchema, advisory: ParsedAdvisoryPayload) => {
      const api = kernel?.api?.analysis?.hysteresis;
      if (!api || typeof api.launchSupervisorComparisonVariant !== "function") {
        setVariantFeedback({
          seq: event.seq,
          tone: "err",
          message:
            "Active session API is unavailable to launch a comparison variant.",
        });
        return;
      }
      setLaunchingSeq(event.seq);
      setVariantFeedback(null);
      try {
        const req: HysteresisSupervisorComparisonVariantRequest = {
          recommended_tool: advisory.recommendedTool,
          label: `Comparison (${advisory.recommendedTool.replace(/_/g, " ")})`,
          ...(advisory.grainsPreset ? { grains_preset: advisory.grainsPreset } : {}),
          ...(advisory.nucleationSpot
            ? { nucleation_spot: advisory.nucleationSpot }
            : {}),
          ...(advisory.biasFieldMt ? { bias_field_mT: advisory.biasFieldMt } : {}),
        };
        const response = await api.launchSupervisorComparisonVariant(stageId, req);
        const ctxStore =
          analysisContext ?? kernel?.analysisContext ?? analysisContextStore;
        const variantSource: AnalysisSource = {
          kind: "saved-run",
          id: `supervisor-variant:${response.variant_run_id}`,
          runId: response.variant_run_id,
          folderPath: response.folder_path,
          label: response.label,
        };
        ctxStore.pinCompareSource(variantSource);
        ctxStore.setSplitMode("compare-ab");
        if (kernel?.layout) {
          const openInput: OpenAnalyzeForSourceInput = {
            source: variantSource,
            moduleId: "analysis.hysteresis",
            focus: { stageId: response.stage_id },
          };
          void openAnalyzeForSource(openInput, {
            analysisContext: ctxStore,
            api: kernel.api,
            layout: kernel.layout,
          });
        }
        onComparisonVariantLaunched?.({
          variantRunId: response.variant_run_id,
          folderPath: response.folder_path,
          stageId: response.stage_id,
          label: response.label,
          recommendedTool: response.recommended_tool,
        });
        setVariantFeedback({
          seq: event.seq,
          tone: "ok",
          message: `Pinned "${response.label}" to Analyze → Hysteresis A/B compare (baseline untouched).`,
        });
      } catch (cause) {
        setVariantFeedback({
          seq: event.seq,
          tone: "err",
          message:
            cause instanceof Error
              ? cause.message
              : "Failed to launch comparison variant.",
        });
      } finally {
        setLaunchingSeq(null);
      }
    },
    [analysisContext, kernel, onComparisonVariantLaunched, stageId],
  );

  const isEmpty = !summary && events.length === 0;
  const isLive = Boolean(log?.live);

  return (
    <div
      className="grid min-w-0 gap-3 text-xs"
      data-testid="hysteresis-supervisor-inspector"
    >
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-[var(--fm-radius-field,10px)] border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5">
        <div className="flex min-w-0 items-center gap-1.5">
          <ShieldCheck
            aria-hidden="true"
            className="h-4 w-4 shrink-0 text-[var(--fm-study-accent,var(--fm-accent))]"
          />
          <span className="font-semibold text-[var(--fm-text-primary)]">
            Hysteresis Supervisor
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          {isLive ? (
            <Badge className="animate-pulse" variant="secondary">
              Live
            </Badge>
          ) : null}
          {summary ? (
            <>
              {!(isLive && summary.mode.trim().toLowerCase() === "live") ? (
                <Badge variant="secondary">{summary.mode}</Badge>
              ) : null}
              <Badge variant="secondary">{formatRegimeLabel(summary.regime)}</Badge>
            </>
          ) : null}
        </div>
      </div>

      {summary ? (
        <div className="grid grid-cols-3 gap-1.5 rounded-[var(--fm-radius-field,10px)] border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2.5 tabular-nums">
          <div>
            <span className="block text-[10px] text-[var(--fm-text-muted)]">
              Rollbacks
            </span>
            <span className="font-mono font-medium text-[var(--fm-text-primary)]">
              {summary.rollbacks}
            </span>
          </div>
          <div>
            <span className="block text-[10px] text-[var(--fm-text-muted)]">
              Saddle escapes
            </span>
            <span className="font-mono font-medium text-[var(--fm-text-primary)]">
              {summary.saddle_escapes} / {summary.saddle_probes}
            </span>
          </div>
          <div>
            <span className="block text-[10px] text-[var(--fm-text-muted)]">
              Minima certified
            </span>
            <span className="font-mono font-medium text-[var(--fm-text-primary)]">
              {summary.minima_certified}
            </span>
          </div>
          <div>
            <span className="block text-[10px] text-[var(--fm-text-muted)]">
              Escalations
            </span>
            <span className="font-mono font-medium text-[var(--fm-text-primary)]">
              {summary.solver_escalations}
            </span>
          </div>
          <div>
            <span className="block text-[10px] text-[var(--fm-text-muted)]">
              Thermal kicks
            </span>
            <span className="font-mono font-medium text-[var(--fm-text-primary)]">
              {summary.thermal_kicks}
            </span>
          </div>
          <div>
            <span className="block text-[10px] text-[var(--fm-text-muted)]">
              Est. pts saved
            </span>
            <span className="font-mono font-medium text-[var(--fm-text-primary)]">
              {(summary.estimated_points_saved ?? 0) >= 0
                ? `+${summary.estimated_points_saved ?? 0}`
                : String(summary.estimated_points_saved ?? 0)}
            </span>
          </div>
        </div>
      ) : null}

      {events.length > 0 ? <StepAndEnergySparkline events={events} /> : null}

      {advisoryEvents.length > 0 ? (
        <div className="grid gap-2" data-testid="supervisor-advisory-cards">
          {advisoryEvents.map((event) => {
            const advisory = parseAdvisoryPayload(event);
            if (!advisory) return null;
            const busy = launchingSeq === event.seq;
            const feedback =
              variantFeedback && variantFeedback.seq === event.seq
                ? variantFeedback
                : null;
            return (
              <article
                key={`adv-${event.seq}`}
                className="grid gap-2 rounded-[var(--fm-radius-field,10px)] border border-[var(--fm-warn-border,var(--fm-border-default))] bg-[var(--fm-bg-surface)] p-2.5"
              >
                <div className="flex items-start justify-between gap-2">
                  <div className="flex items-center gap-1.5 font-medium text-[var(--fm-warn-text,var(--fm-warning-text))]">
                    <AlertTriangle aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
                    <span>Supervisor Advisory</span>
                  </div>
                  <Badge variant="secondary">
                    {advisory.recommendedTool.replace(/_/g, " ")}
                  </Badge>
                </div>
                <p className="m-0 text-[11px] text-[var(--fm-text-primary)]">
                  {event.message}
                </p>
                {advisory.reasons.length > 1 ? (
                  <ul className="m-0 grid list-disc gap-0.5 pl-4 text-[11px] text-[var(--fm-text-secondary)]">
                    {advisory.reasons.map((reason) => (
                      <li key={`${event.seq}:${reason}`}>{reason}</li>
                    ))}
                  </ul>
                ) : null}
                <div className="flex flex-wrap items-center gap-2 pt-0.5">
                  <Button
                    disabled={busy}
                    size="sm"
                    type="button"
                    variant="primary"
                    onClick={() => void handleRunComparisonVariant(event, advisory)}
                  >
                    <GitCompare aria-hidden="true" className="h-3.5 w-3.5" data-icon="" />
                    <span>
                      {busy ? "Launching variant…" : "Run Comparison Variant"}
                    </span>
                  </Button>
                </div>
                {feedback ? (
                  <p
                    className={`m-0 text-[11px] ${
                      feedback.tone === "ok"
                        ? "text-[var(--fm-ok-text,var(--fm-success-text))]"
                        : "text-[var(--fm-error-text,var(--fm-danger-text))]"
                    }`}
                    role="status"
                  >
                    {feedback.message}
                  </p>
                ) : null}
              </article>
            );
          })}
        </div>
      ) : null}

      {isEmpty ? (
        <EmptyState
          description="Enable Hysteresis Supervisor (Conservative, Auto, PBC Realistic, or Custom) and run the sweep to inspect live adaptive stepping, rollback refinements, saddle probes, and advisories."
          heading="No supervisor events recorded"
          icon={<Sparkles aria-hidden="true" className="h-5 w-5" />}
        />
      ) : (
        <div className="grid gap-2">
          <div className="flex flex-wrap items-center gap-1" role="tablist">
            {(
              [
                { id: "all", label: `All (${events.length})` },
                { id: "rollbacks", label: "Rollbacks" },
                { id: "saddle", label: "Saddle" },
                { id: "escalations", label: "Escalations" },
                { id: "plateau", label: "Plateau" },
                { id: "advisories", label: "Advisories" },
              ] as const
            ).map((tab) => (
              <button
                key={tab.id}
                aria-selected={filter === tab.id}
                className={`rounded-full border px-2 py-0.5 text-[11px] transition-colors ${
                  filter === tab.id
                    ? "border-[var(--fm-accent-border,var(--fm-border-strong))] bg-[var(--fm-bg-raised,var(--fm-bg-surface))] font-medium text-[var(--fm-text-primary)]"
                    : "border-[var(--fm-border-subtle)] bg-transparent text-[var(--fm-text-muted)] hover:text-[var(--fm-text-primary)]"
                }`}
                role="tab"
                type="button"
                onClick={() => setFilter(tab.id)}
              >
                {tab.label}
              </button>
            ))}
          </div>

          <ul
            className="m-0 grid max-h-[420px] min-w-0 list-none gap-1.5 overflow-y-auto p-0 pr-0.5"
            data-testid="supervisor-decision-timeline"
          >
            {filteredEvents.map((event) => {
              const style = classifySupervisorEvent(event);
              const metrics = event.metrics ?? {};
              const hasStepTransition =
                event.step_mT_before != null || event.step_mT_after != null;
              const energyEntries: Array<readonly [string, number]> = [];
              if (typeof metrics.delta_e_tot_j === "number") {
                energyEntries.push(["ΔE_tot", metrics.delta_e_tot_j]);
              }
              if (typeof metrics.delta_e_ex_j === "number") {
                energyEntries.push(["ΔE_ex", metrics.delta_e_ex_j]);
              }
              if (typeof metrics.delta_e_demag_j === "number") {
                energyEntries.push(["ΔE_demag", metrics.delta_e_demag_j]);
              }
              if (typeof metrics.delta_e_ani_j === "number") {
                energyEntries.push(["ΔE_ani", metrics.delta_e_ani_j]);
              }
              if (typeof metrics.delta_e_zeeman_j === "number") {
                energyEntries.push(["ΔE_Z", metrics.delta_e_zeeman_j]);
              }

              return (
                <li
                  key={event.seq}
                  className={`grid min-w-0 gap-1 rounded-[var(--fm-radius-field,10px)] border border-l-[3px] border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] p-2 ${style.borderClass}`}
                >
                  <div className="flex flex-wrap items-center justify-between gap-1.5">
                    <div className="flex min-w-0 items-center gap-1.5">
                      <span
                        className={`inline-flex items-center gap-1 rounded-full px-1.5 py-0.5 text-[10px] font-medium ${style.badgeClass}`}
                      >
                        {style.category === "rollbacks" ? (
                          <RotateCcw aria-hidden="true" className="h-2.5 w-2.5" />
                        ) : style.category === "plateau" ? (
                          <TrendingUp aria-hidden="true" className="h-2.5 w-2.5" />
                        ) : style.category === "saddle" ? (
                          event.outcome === "minimum_certified" ? (
                            <CheckCircle2 aria-hidden="true" className="h-2.5 w-2.5" />
                          ) : (
                            <Flame aria-hidden="true" className="h-2.5 w-2.5" />
                          )
                        ) : style.category === "escalations" ? (
                          <Gauge aria-hidden="true" className="h-2.5 w-2.5" />
                        ) : (
                          <Activity aria-hidden="true" className="h-2.5 w-2.5" />
                        )}
                        {style.label}
                      </span>
                      <span className="font-mono text-[10px] text-[var(--fm-text-muted)]">
                        #{event.seq}
                      </span>
                    </div>
                    <button
                      className="inline-flex items-center gap-1 rounded px-1 py-0.5 font-mono text-[11px] tabular-nums text-[var(--fm-text-primary)] hover:bg-[var(--fm-bg-raised,var(--fm-bg-subtle))]"
                      disabled={!onSelectFieldMt}
                      title="Focus this field on the M(H) curve"
                      type="button"
                      onClick={() => onSelectFieldMt?.(event.field_mT)}
                    >
                      <span>H = {event.field_mT.toFixed(2)} mT</span>
                      {onSelectFieldMt ? (
                        <Play aria-hidden="true" className="h-2.5 w-2.5" />
                      ) : null}
                    </button>
                  </div>

                  {event.message ? (
                    <p className="m-0 text-[11px] text-[var(--fm-text-secondary)]">
                      {event.message}
                    </p>
                  ) : null}

                  <div className="flex flex-wrap gap-x-3 gap-y-1 font-mono text-[10px] tabular-nums text-[var(--fm-text-muted)]">
                    {hasStepTransition ? (
                      <span className="inline-flex items-center gap-0.5 text-[var(--fm-text-secondary)]">
                        ΔH: {formatStepMt(event.step_mT_before)}
                        <ArrowRight aria-hidden="true" className="h-2.5 w-2.5" />
                        {formatStepMt(event.step_mT_after)}
                      </span>
                    ) : null}
                    {typeof metrics.dm === "number" ? (
                      <span>|Δm| = {metrics.dm.toFixed(4)}</span>
                    ) : null}
                    {typeof metrics.angle_deg === "number" ? (
                      <span>Δθ = {metrics.angle_deg.toFixed(1)}°</span>
                    ) : null}
                    {typeof metrics.max_torque === "number" ? (
                      <span>τ_max = {metrics.max_torque.toExponential(2)} A/m</span>
                    ) : null}
                    {typeof metrics.e_base_j === "number" &&
                    typeof metrics.e_probe_j === "number" ? (
                      <span className="text-[var(--fm-text-primary)]">
                        E: {formatEnergyJ(metrics.e_base_j)} →{" "}
                        {formatEnergyJ(metrics.e_probe_j)}
                      </span>
                    ) : null}
                    {energyEntries.map(([label, val]) => (
                      <span key={label}>
                        {label} = {formatEnergyJ(val)}
                      </span>
                    ))}
                  </div>
                </li>
              );
            })}
          </ul>
        </div>
      )}
    </div>
  );
}
