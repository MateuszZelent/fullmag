import {
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  Clock,
  ExternalLink,
  FileCode2,
  GitBranch,
  Layers,
  Play,
  RefreshCw,
  Server,
  ShieldAlert,
  ShieldCheck,
  SlidersHorizontal,
  XCircle,
  Zap,
} from "lucide-react";
import { useCallback, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";

import type {
  CampaignDagNodeRecord,
  ComparisonCampaignRecord,
  ProvisionerCheckoutInfo,
  ScenarioDetailRecord,
  ScenarioVersionRecord,
} from "@testlab/contracts";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { testlabApi } from "../api/client";
import { formatCommitOrRunKey, isFailedNode, nearestDagNode } from "../model/resultPresentation";
import { useResultRequest } from "../model/useResultRequest";
import { buildTargetRevisionPayload, type TargetRevisionSelection } from "../model/v2Helpers";
import {
  formatObservableUnitSuffix,
  formatWorkerDisplayName,
} from "../model/studyStudioModel";
import {
  computeCampaignProgressSegments,
  computeDagLayout,
  createDefaultStudyVariants,
  executionStatusLabel,
  fidelityStatusLabel,
  formatBytes,
  formatDurationMs,
  formatScientific,
  physicsVerdictLabel,
  resolveCampaignPhysicsTone,
} from "../model/v3Helpers";

export interface SweepDagGraphProps {
  readonly scenario: ScenarioDetailRecord;
  readonly version: ScenarioVersionRecord;
  readonly selectedCampaignId: string | null;
  readonly onSelectCampaignId: (campaignId: string | null) => void;
  readonly selectedNodeIdOverride?: string | null;
  readonly onSelectNode?: (node: CampaignDagNodeRecord | null) => void;
  readonly campaigns: readonly ComparisonCampaignRecord[];
  readonly loading: boolean;
  readonly onRefresh: () => void;
  readonly targetRevision: TargetRevisionSelection;
  readonly checkouts: readonly ProvisionerCheckoutInfo[];
  readonly onOpenRun: (labRunId: string) => void;
  readonly onConfigureCampaign?: () => void;
  readonly onOpenDefinition?: () => void;
}

const campaignStatus = {
  queued: "w kolejce", running: "w toku", completed: "ukończona", cancelled: "anulowana",
};
const baselineLabel = {
  oracle_mumax3: "Wzorzec MuMax3", baseline_variant: "Wariant bazowy", analytical: "Wzorzec analityczny",
};
const fidelityHelp = {
  verified: "Wykonawca potwierdził zgodność warunków eksperymentu.",
  warning: "W raporcie są ostrzeżenia. Sprawdź warunki wykonania prób.",
  diverged: "Warunki eksperymentu różnią się. Porównanie jest zablokowane.",
  blocked_by_fidelity: "Porównanie fizyki zablokowane przez brak zgodności warunków eksperymentu.",
  not_applicable: "Dla tej kampanii nie oceniono zgodności warunków.",
};

function nodeStatus(node: CampaignDagNodeRecord) {
  if (node.kind === "root") return { label: "Źródło", color: "var(--fm-info-text)" };
  if (node.execution_status === "unsupported_combination") return { label: "Blokada", color: "var(--fm-text-muted)" };
  if (node.status === "cancelled") return { label: "Anulowano", color: "var(--fm-text-muted)" };
  if (isFailedNode(node)) return { label: "Błąd", color: "var(--fm-danger-text)" };
  if (node.kind === "aggregation") return { label: "Wyniki", color: "var(--fm-info-text)" };
  if (node.status === "running") return { label: `${Math.round(node.progress_pct)}%`, color: "var(--fm-accent-text)" };
  if (node.status === "queued") return { label: "W kolejce", color: "var(--fm-text-muted)" };
  if (node.physics_verdict === "incomplete") return { label: "Niepełne", color: "var(--fm-warning-text)" };
  if (node.fidelity_status === "warning" || (node.tolerance_budget_pct ?? 0) > 70) {
    return { label: "Uwaga", color: "var(--fm-warning-text)" };
  }
  if (node.cache_hit) return { label: "Z pamięci", color: "var(--fm-info-text)" };
  return node.physics_verdict === "passed"
    ? { label: "Zaliczono", color: "var(--fm-success-text)" }
    : { label: "Gotowe", color: "var(--fm-info-text)" };
}

function solverLabel(spec: CampaignDagNodeRecord["spec"] | CampaignDagNodeRecord["resolved_spec"]) {
  if (!spec) return "Brak potwierdzenia";
  const method = spec.discretization === "fdm_multilayer" ? "FDM wielowarstwowy" : spec.discretization?.toUpperCase();
  return [
    spec.engine === "mumax3" ? "MuMax3" : "Fullmag", method, spec.device?.toUpperCase(),
    spec.precision === "single" ? "FP32" : spec.precision === "double" ? "FP64" : null,
    "oracle_version" in spec ? spec.oracle_version : null,
  ].filter(Boolean).join(" ");
}

function reportedExecution(node: CampaignDagNodeRecord) {
  switch (node.execution_status) {
    case "unsupported_combination": return "Niedostępna kombinacja";
    case "timed_out": return "Przekroczono czas";
    case "infra_error": return "Błąd środowiska";
    case null: return node.status === "running" ? "W toku" : node.status === "queued" ? "W kolejce" : "Brak raportu wykonania";
    default: return executionStatusLabel(node.execution_status).label;
  }
}

function nodeDetail(node: CampaignDagNodeRecord) {
  if (node.primary_metric_value !== null) {
    const value = formatScientific(node.primary_metric_value, 3) + formatObservableUnitSuffix(node.primary_metric_unit);
    return node.primary_metric_label ? `${node.primary_metric_label} = ${value}` : value;
  }
  if (node.execution_status === "unsupported_combination") {
    return node.subtitle.replace("Zablokowane przez planner", "Niedostępna kombinacja parametrów");
  }
  if (node.resolved_spec) return solverLabel(node.resolved_spec);
  return node.spec ? `Żądano ${solverLabel(node.spec)}` : node.subtitle;
}

function diagnosticValue(value: unknown): string {
  if (value === undefined || value === null) return "—";
  return typeof value === "string" ? value : JSON.stringify(value);
}

function NodeDiagnostics({ runId, attemptId, revision }: {
  runId: string; attemptId: string | null; revision: number;
}) {
  const request = useCallback(async () => {
    const run = await testlabApi.getRun(runId);
    const attempt = attemptId ? run.attempts.find(a => a.attempt_id === attemptId) :
      run.attempts.length === 1 ? run.attempts[0] : null;
    if (!attempt || attempt.lab_run_id !== runId) throw new Error("Nie znaleziono raportu wybranej próby.");
    return attempt;
  }, [runId, attemptId]);
  const [retry, setRetry] = useState(0);
  const nonce = `${revision}/${retry}`;
  const report = useResultRequest(request, nonce);
  const attempt = report.data;
  const id = attemptId ?? attempt?.attempt_id;
  const requestLogs = useCallback(async () => {
    if (!id) return [];
    const lines = await testlabApi.listAttemptLogs(id, { tailStderr: true, limit: 8 });
    return lines.filter(line => line.attempt_id === id && line.stream === "stderr")
      .flatMap(line => line.line.split(/\r?\n/)).slice(-8);
  }, [id]);
  const logs = useResultRequest(requestLogs, nonce, Boolean(id));
  const evidence = attempt?.evidence.length ? attempt.evidence : attempt?.result?.assertions ?? [];
  const failures = evidence.filter(e => !e.passed);
  const mismatches = attempt?.fidelity_checks?.filter(check => !check.passed) ?? [];
  const stages = attempt?.stages.filter(stage => stage.status === "failed") ?? [];
  const reasons = attempt?.result?.verification_reasons ?? [];

  return (
    <section className="tl-dag-diagnostics" aria-label="Diagnoza próby" data-testid="dag-node-diagnostics">
      <h5><AlertTriangle size={15} aria-hidden="true" /> Przyczyna niepowodzenia</h5>
      {report.loading && !attempt ? <span role="status">Wczytywanie raportu…</span> : null}
      {stages.map(stage => (
        <p key={stage.stage_id}><strong>{stage.title}</strong> {stage.summary}</p>
      ))}
      {failures.length > 0 ? (
        <div data-testid="dag-failed-assertions">
          <strong>Niespełnione asercje ({failures.length})</strong>
          <ul className="tl-dag-failures">
            {failures.map(e => (
              <li key={e.evidence_id}>
                <code>{e.assertion_id}</code>
                <span>Oczekiwano <code>{diagnosticValue(e.expected)}</code></span>
                <span>Otrzymano <code>{diagnosticValue(e.observed)}</code></span>
                {e.deviation ? <span>Odchylenie <code>{diagnosticValue(e.deviation)}</code></span> : null}
              </li>
            ))}
          </ul>
        </div>
      ) : null}
      {mismatches.map(check => (
        <div key={check.check_id}>
          <strong>{check.label}</strong> {check.detail}
          <div>Oczekiwano <code>{diagnosticValue(check.expected)}</code>, otrzymano <code>{diagnosticValue(check.observed)}</code></div>
        </div>
      ))}
      {reasons.length ? <div>Kody weryfikacji <code>{reasons.join(", ")}</code></div> : null}
      {attempt && !failures.length && !mismatches.length && !stages.length && !reasons.length ? (
        <p>Raport nie podaje przyczyny. Sprawdź komunikaty wykonawcy i pełny dziennik próby.</p>
      ) : null}
      {logs.loading && !logs.data ? <span role="status">Wczytywanie końca dziennika błędów…</span> : null}
      {logs.data?.length ? (
        <div>
          <strong>Ostatnie komunikaty błędów (stderr)</strong>
          <pre tabIndex={0} role="region" aria-label="Ostatnie wpisy stderr" data-testid="dag-stderr-tail">{logs.data.join("\n")}</pre>
        </div>
      ) : logs.data ? <p className="tl-result-detail">Dziennik stderr jest pusty.</p> : null}
      {report.error || logs.error ? (
        <div className="tl-results-notice" role="alert">
          {report.error ? <span>Brak raportu. {report.error}</span> : null}
          {logs.error ? <span>Nie udało się odczytać stderr. {logs.error}</span> : null}
          <button type="button" className="fm-button fm-button--secondary" onClick={() => setRetry(n => n + 1)}>
            Spróbuj ponownie
          </button>
        </div>
      ) : null}
    </section>
  );
}

function CampaignMap({ layout, selectedId, title, onSelect, inspectorId }: {
  layout: ReturnType<typeof computeDagLayout>;
  selectedId?: string;
  title: string;
  onSelect: (node: CampaignDagNodeRecord) => void;
  inspectorId: string;
}) {
  const [list, setList] = useState(false);
  const [fitToWidth, setFitToWidth] = useState(true);
  const [focusId, setFocusId] = useState(selectedId);
  const scroller = useRef<HTMLDivElement>(null);
  const controls = useRef(new Map<string, SVGGElement | HTMLButtonElement>());
  const nodes = layout.positionedNodes;
  const failures = nodes.filter(({ node }) => Boolean(node.lab_run_id) && isFailedNode(node));
  const failureIndex = failures.findIndex(({ node }) => node.node_id === selectedId);
  const nextFailure = failures[failureIndex + 1] ?? failures[0];
  const tabStop = nodes.some(({ node }) => node.node_id === focusId)
    ? focusId : selectedId ?? nodes[0]?.node.node_id;
  const reveal = (id: string) => {
    const parent = scroller.current;
    const element = controls.current.get(id);
    if (!parent || !element) return;
    const rect = element.getBoundingClientRect();
    const view = parent.getBoundingClientRect();
    // Pan only the graph, never the outer workspace on a live update.
    if (rect.left < view.left) parent.scrollLeft -= view.left - rect.left + 12;
    else if (rect.right > view.right) parent.scrollLeft += rect.right - view.right + 12;
    if (rect.top < view.top) parent.scrollTop -= view.top - rect.top + 10;
    else if (rect.bottom > view.bottom) parent.scrollTop += rect.bottom - view.bottom + 10;
  };
  useEffect(() => {
    setFocusId(selectedId);
    if (selectedId) reveal(selectedId);
  }, [selectedId, list]);

  const nodeProps = (node: CampaignDagNodeRecord, index: number) => ({
    ref: (element: SVGGElement | HTMLButtonElement | null) => {
      if (element) controls.current.set(node.node_id, element);
      else controls.current.delete(node.node_id);
    },
    tabIndex: tabStop === node.node_id ? 0 : -1,
    "aria-label": `${node.title}, ${nodeStatus(node).label}. ${nodeDetail(node)}`,
    "aria-pressed": selectedId === node.node_id,
    "aria-controls": inspectorId,
    "data-selected": selectedId === node.node_id,
    "data-testid": `dag-node-${node.node_id}`,
    onClick: () => onSelect(node),
    onFocus: () => {
      setFocusId(node.node_id);
      reveal(node.node_id);
    },
    onKeyDown: (event: KeyboardEvent<SVGGElement | HTMLButtonElement>) => {
      if (!list && (event.key === "Enter" || event.key === " ")) {
        event.preventDefault();
        onSelect(node);
        return;
      }
      if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
      event.preventDefault();
      const direction = event.key === "ArrowDown" || event.key === "ArrowRight" ? 1 : -1;
      const next = list && event.key.startsWith("Arrow")
        ? index + direction : nearestDagNode(nodes, index, event.key);
      const target = nodes[next];
      if (target) controls.current.get(target.node.node_id)?.focus({ preventScroll: true });
    },
  });

  return (
    <div className="tl-surface-card tl-dag-canvas-card">
      <div className="tl-dag-toolbar">
        <h4>Przebieg kampanii</h4>
        <div className="tl-card-actions-row">
          {nextFailure ? (
            <button type="button" className="fm-button fm-button--secondary tl-dag-next-failure"
              onClick={() => {
                onSelect(nextFailure.node);
                document.getElementById(inspectorId)?.focus();
              }}>
              <AlertTriangle size={14} aria-hidden="true" />
              {failures.length > 1 ? `Następny błąd (${failures.length})` : "Pokaż błąd"}
            </button>
          ) : null}
          {!list ? (
            <button
              type="button"
              className="fm-button fm-button--ghost"
              aria-pressed={fitToWidth}
              onClick={() => setFitToWidth((prev) => !prev)}
              data-testid="dag-fit-toggle-btn"
            >
              {fitToWidth ? "100%" : "Dopasuj"}
            </button>
          ) : null}
          <div className="tl-segmented" role="group" aria-label="Widok kampanii">
            <button type="button" className="tl-segmented__btn" aria-pressed={!list} onClick={() => setList(false)}>Graf</button>
            <button type="button" className="tl-segmented__btn" aria-pressed={list} onClick={() => setList(true)}>Lista</button>
          </div>
        </div>
      </div>
      <p className="tl-result-detail">Użyj strzałek, żeby przejść między węzłami. Enter otwiera szczegóły.</p>
      <div ref={scroller} className="tl-dag-scroll" role="region" aria-label="Węzły kampanii">
        {list ? (
          <div className="tl-dag-list" role="group" aria-label={`Lista węzłów kampanii ${title}`}>
            {nodes.map(({ node }, index) => {
              const status = nodeStatus(node);
              return (
                <button key={node.node_id} type="button" className="tl-dag-list-node" {...nodeProps(node, index)}>
                  <strong>{node.title}</strong>
                  <span className="tl-result-detail">{nodeDetail(node)}</span>
                  <span className="tl-dag-badge" style={{ color: status.color }}>{status.label}</span>
                </button>
              );
            })}
          </div>
        ) : (
          <svg
            className="tl-dag-svg"
            width={fitToWidth ? undefined : layout.width}
            height={fitToWidth ? undefined : layout.height}
            style={fitToWidth ? { width: "100%", height: "auto" } : undefined}
            viewBox={`0 0 ${layout.width} ${layout.height}`}
            role="group"
            aria-label={`Graf wykonania kampanii ${title}`}
          >
            {layout.edges.map(edge => {
              const x1 = edge.from.x + edge.from.width;
              const y1 = edge.from.y + edge.from.height / 2;
              const x2 = edge.to.x;
              const y2 = edge.to.y + edge.to.height / 2;
              const center = (x1 + x2) / 2;
              const reference = edge.style === "reference_dashed";
              return (
                <path key={edge.id} aria-hidden="true" fill="none"
                  d={`M ${x1} ${y1} C ${center} ${y1}, ${center} ${y2}, ${x2} ${y2}`}
                  stroke={reference ? "var(--fm-warning-text)" : "var(--fm-border-strong)"}
                  strokeWidth={reference ? 2 : 1.75} strokeDasharray={reference ? "6 4" : undefined} />
              );
            })}
            {nodes.map((pos, index) => {
              const { node, width, height } = pos;
              const status = nodeStatus(node);
              const detail = nodeDetail(node);
              return (
                <g key={node.node_id} transform={`translate(${pos.x}, ${pos.y})`}
                  className="tl-dag-node" role="button" {...nodeProps(node, index)}>
                  <title>{node.title} · {status.label} · {detail}</title>
                  <rect className="tl-dag-focus" x={-4} y={-4} width={width + 8} height={height + 8} rx={11} />
                  <rect className="tl-dag-node-box" width={width} height={height} rx={8}
                    fill="var(--fm-bg-elevated)" stroke={status.color} strokeWidth={1.4} />
                  <rect x={0} y={8} width={4} height={height - 16} rx={2} fill={status.color} />
                  <foreignObject x={13} y={8} width={width - 24} height={49} aria-hidden="true" pointerEvents="none">
                    <div className="tl-dag-node-copy">
                      <strong>{node.title}</strong>
                      <span className="tl-dag-badge" style={{ color: status.color }}>{status.label}</span>
                      <span className="tl-dag-node-detail">{detail}</span>
                    </div>
                  </foreignObject>
                  <rect x={13} y={height - 17} width={width - 24} height={5} rx={2.5} fill="var(--fm-border-subtle)" />
                  <rect x={13} y={height - 17} height={5} rx={2.5} fill={status.color}
                    width={(width - 24) * Math.max(0, Math.min(100, node.progress_pct)) / 100} />
                </g>
              );
            })}
          </svg>
        )}
      </div>
    </div>
  );
}

export function SweepDagGraph(props: SweepDagGraphProps) {
  const readOnly = usePortalReadOnly();
  const { campaigns, loading } = props;
  const [launching, setLaunching] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [localSelection, setLocalSelection] = useState<{ campaignId: string; nodeId: string } | null>(null);
  const [diagnosticRevision, setDiagnosticRevision] = useState(0);
  const inspectorId = useId();

  const onSelectNodeRef = useRef(props.onSelectNode);
  onSelectNodeRef.current = props.onSelectNode;

  const activeCampaign = useMemo(
    () =>
      campaigns.find((c) => c.campaign_id === props.selectedCampaignId) ??
      campaigns[0] ??
      null,
    [campaigns, props.selectedCampaignId],
  );

  const layout = useMemo(
    () =>
      activeCampaign
        ? computeDagLayout(activeCampaign.nodes, activeCampaign.edges)
        : null,
    [activeCampaign],
  );

  const selectedNodeId = props.selectedNodeIdOverride ??
    (localSelection && localSelection.campaignId === activeCampaign?.campaign_id ? localSelection.nodeId : null);
  const selectedNode = useMemo(
    () =>
      activeCampaign?.nodes.find((n) => n.node_id === selectedNodeId) ??
      activeCampaign?.nodes.find(n => n.lab_run_id && isFailedNode(n)) ??
      activeCampaign?.nodes.find((n) => n.kind === "variant_run" || n.kind === "oracle") ??
      activeCampaign?.nodes[0] ?? null,
    [activeCampaign, selectedNodeId],
  );

  // Honor a deep link on the first render. Announce both user selections and
  // incoming worker updates once, without echoing the parent's selection.
  const reportedNode = useRef<CampaignDagNodeRecord | null>(null);
  useEffect(() => {
    if (reportedNode.current !== selectedNode) {
      reportedNode.current = selectedNode;
      onSelectNodeRef.current?.(selectedNode);
    }
  }, [selectedNode]);

  const handleSelectDagNode = (node: CampaignDagNodeRecord) => {
    if (!activeCampaign) return;
    setLocalSelection({ campaignId: activeCampaign.campaign_id, nodeId: node.node_id });
    reportedNode.current = node;
    onSelectNodeRef.current?.(node);
  };

  const handleLaunchCampaign = async () => {
    setLaunching(true);
    setError(null);
    try {
      const rev = buildTargetRevisionPayload(props.targetRevision, props.checkouts);
      const variants =
        props.version.default_variants && props.version.default_variants.length > 0
          ? props.version.default_variants
          : createDefaultStudyVariants().slice(0, 3);
      const hasMx3 = (props.version.package_files ?? []).includes("reference.mx3");
      const created = await testlabApi.createStudyCampaign(props.scenario.scenario_id, {
        version_id: props.version.version_id,
        title: `${props.scenario.title} — seria ${rev.target_ref ?? "master"}`,
        target_ref_kind: rev.target_ref_kind,
        target_ref: rev.target_ref,
        target_checkout: rev.target_checkout,
        target_commit: rev.target_commit,
        target_node_id: rev.target_node_id,
        force_rerun: rev.force_rerun,
        include_mumax3_oracle: hasMx3,
        baseline_mode: hasMx3 ? "oracle_mumax3" : "baseline_variant",
        variants,
      });
      props.onSelectCampaignId(created.campaign_id);
      props.onRefresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLaunching(false);
    }
  };

  if (loading && campaigns.length === 0) {
    return (
      <div className="tl-surface-card" style={{ padding: 20 }}>
        <p role="status" style={{ margin: 0, fontSize: 12.5, color: "var(--fm-text-secondary)" }}>
          Wczytywanie kampanii i grafu wykonania…
        </p>
      </div>
    );
  }

  if (!activeCampaign || !layout) {
    return (
      <div className="tl-surface-card" data-testid="dag-empty-state">
        <div className="tl-surface-card__header">
          <div>
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Graf i postęp kampanii
            </h3>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 4 }}>
              Wersja v{props.version.version_number} nie ma jeszcze kampanii.
              {!readOnly && " Wybierz warianty FDM, FEM lub MuMax3 i sprawdź wygenerowane skrypty przed uruchomieniem."}
            </p>
          </div>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            {readOnly ? null : props.onConfigureCampaign ? (
              <button
                type="button"
                className="fm-button fm-button--primary"
                onClick={props.onConfigureCampaign}
                data-testid="dag-configure-campaign-btn"
              >
                <SlidersHorizontal size={14} aria-hidden="true" />
                <span>Skonfiguruj warianty</span>
                <ArrowRight size={13} aria-hidden="true" />
              </button>
            ) : (
              <button
                type="button"
                className="fm-button fm-button--primary"
                disabled={launching}
                onClick={() => void handleLaunchCampaign()}
                data-testid="dag-launch-first-campaign"
              >
                <Play size={14} aria-hidden="true" />
                <span>{launching ? "Kolejkowanie…" : "Uruchom kampanię wariantów"}</span>
              </button>
            )}
            {props.onOpenDefinition ? (
              <button
                type="button"
                className="fm-button fm-button--secondary"
                onClick={props.onOpenDefinition}
              >
                <FileCode2 size={13} aria-hidden="true" />
                <span>{readOnly ? "Zobacz skrypty" : "Edytuj skrypt i translację"}</span>
              </button>
            ) : null}
          </div>
        </div>
        {error ? (
          <div className="tl-alert tl-alert--danger" role="alert" style={{ marginTop: 10 }}>
            {error}
          </div>
        ) : null}
      </div>
    );
  }

  const ex = activeCampaign.execution_summary;
  const ph = activeCampaign.physics_summary;
  const progressSegments = computeCampaignProgressSegments(activeCampaign.nodes);
  const physicsTone = resolveCampaignPhysicsTone(activeCampaign);

  const fidMeta = fidelityStatusLabel(activeCampaign.fidelity_status);
  const executionTone = ex.failed ? "danger" : ex.unsupported ? "warn" :
    ex.total > 0 && ex.completed === ex.total ? "ok" : "muted";
  const activeWorkers = Array.from(
    new Set(
      activeCampaign.nodes
        .map((n) => n.worker_id)
        .filter((w): w is string => Boolean(w)),
    ),
  );

  return (
    <div className="tl-results-stack tl-dag-workspace" data-testid="sweep-dag-graph">
      {/* Campaign Header + 3-Part Orthogonal Verdict Strip */}
      <div className="tl-surface-card">
        <div className="tl-dag-toolbar">
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", minWidth: 0, flex: "1 1 320px" }}>
            <GitBranch size={15} style={{ color: "var(--fm-accent-text)", flex: "none" }} aria-hidden="true" />
            <label className="tl-sr-only" htmlFor="dag-campaign-select">Wybierz kampanię</label>
            <select
              id="dag-campaign-select"
              className="tl-select"
              style={{ width: "min(520px, 100%)", flex: "1 1 240px" }}
              value={activeCampaign.campaign_id}
              onChange={(e) => props.onSelectCampaignId(e.target.value)}
            >
              {campaigns.map((c) => (
                <option key={c.campaign_id} value={c.campaign_id}>
                  {c.title} ({campaignStatus[c.status]} · {c.execution_summary.completed}/{c.execution_summary.total})
                </option>
              ))}
            </select>
            {activeCampaign.target_commit_sha ? (
              <span className="tl-pill tl-pill--mono">
                {activeCampaign.target_ref ?? "SHA"}@{activeCampaign.target_commit_sha.slice(0, 8)}
              </span>
            ) : null}
          </div>

          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              className="fm-button fm-button--secondary"
              disabled={loading}
              onClick={() => {
                setDiagnosticRevision(v => v + 1);
                props.onRefresh();
              }}
            >
              <RefreshCw size={14} className={loading ? "tl-spin" : undefined} aria-hidden="true" />
              <span>Odśwież</span>
            </button>
            {readOnly ? null : props.onConfigureCampaign ? (
              <button
                type="button"
                className="fm-button fm-button--primary"
                style={{ fontSize: 12, paddingInline: 12 }}
                onClick={props.onConfigureCampaign}
                data-testid="dag-configure-new-campaign-btn"
              >
                <SlidersHorizontal size={13} aria-hidden="true" />
                <span>Nowa kampania</span>
              </button>
            ) : (
              <button
                type="button"
                className="fm-button fm-button--primary"
                style={{ fontSize: 12, paddingInline: 12 }}
                disabled={launching}
                onClick={() => void handleLaunchCampaign()}
                data-testid="dag-rerun-campaign-btn"
              >
                <Play size={13} aria-hidden="true" />
                <span>{launching ? "Kolejkowanie…" : "Nowa kampania wariantów"}</span>
              </button>
            )}
          </div>
        </div>

        {error ? (
          <div className="tl-alert tl-alert--danger" role="alert" style={{ marginTop: 10 }}>
            {error}
          </div>
        ) : null}

        <div className="tl-verdict-triad" data-testid="three-part-verdict-strip">
          <div className={`tl-verdict-card tl-verdict-card--${executionTone}`}>
            <span className="tl-verdict-card__kicker">Wykonanie</span>
            <div className="tl-verdict-card__val">
              {executionTone === "danger" ? <XCircle size={16} aria-hidden="true" /> :
                executionTone === "ok" ? <CheckCircle2 size={16} aria-hidden="true" /> :
                  executionTone === "warn" ? <AlertTriangle size={16} aria-hidden="true" /> :
                    <Clock size={16} aria-hidden="true" />}
              <strong>Ukończono {ex.completed} z {ex.total}</strong>
            </div>
            <div className="tl-verdict-card__sub tl-dag-totals">
              <span>W toku {ex.running}</span><span>W kolejce {ex.queued}</span>
              <span>Błędy {ex.failed}</span><span>Blokady {ex.unsupported}</span>
            </div>
          </div>
          <div className={`tl-verdict-card tl-verdict-card--${fidMeta.tone}`}>
            <span className="tl-verdict-card__kicker">Warunki eksperymentu</span>
            <div className="tl-verdict-card__val">
              {fidMeta.tone === "danger" ? <ShieldAlert size={16} aria-hidden="true" /> :
                fidMeta.tone === "warn" ? <AlertTriangle size={16} aria-hidden="true" /> :
                  fidMeta.tone === "ok" ? <ShieldCheck size={16} aria-hidden="true" /> : null}
              <strong>{fidMeta.label}</strong>
            </div>
            <span className="tl-verdict-card__sub">{fidelityHelp[activeCampaign.fidelity_status]}</span>
          </div>
          <div className={`tl-verdict-card tl-verdict-card--${physicsTone}`}>
            <span className="tl-verdict-card__kicker">Wyniki fizyki</span>
            <div className="tl-verdict-card__val">
              {physicsTone === "danger" ? <XCircle size={16} aria-hidden="true" /> :
                physicsTone === "warn" ? <AlertTriangle size={16} aria-hidden="true" /> :
                  <Zap size={16} aria-hidden="true" />}
              <strong>Zaliczone {ph.passed}</strong>
            </div>
            <div className="tl-verdict-card__sub tl-dag-totals">
              <span>Ostrzeżenia {ph.warn}</span><span>Niezaliczone {ph.failed}</span><span>Blokady {ph.blocked}</span>
              <span>{baselineLabel[activeCampaign.baseline_mode]}</span>
            </div>
          </div>
        </div>

        <div className="tl-dag-progress-wrap">
          <div
            className="tl-segmented-bar"
            role="progressbar"
            aria-label="Postęp kampanii"
            aria-valuenow={progressSegments.terminalPct}
            aria-valuemin={0}
            aria-valuemax={100}
          >
            <span className="tl-seg tl-seg--ok" style={{ width: `${progressSegments.passedPct}%` }} />
            <span className="tl-seg tl-seg--warn" style={{ width: `${progressSegments.warnPct}%` }} />
            <span className="tl-seg tl-seg--running" style={{ width: `${progressSegments.runningPct}%` }} />
            <span className="tl-seg tl-seg--danger" style={{ width: `${progressSegments.failedPct}%` }} />
            <span className="tl-seg tl-seg--queued" style={{ width: `${progressSegments.queuedPct}%` }} />
          </div>
          <div className="tl-dag-workers-row">
            <span className="tl-result-detail">
              <Layers size={13} style={{ verticalAlign: "-1px", marginRight: 4 }} aria-hidden="true" />
              Węzły grafu ({activeCampaign.nodes.length})
            </span>
            {activeWorkers.map((w) => (
              <span key={w} className="tl-pill tl-pill--mono" title={w}>
                <Server size={11} aria-hidden="true" />
                {formatWorkerDisplayName(w)}
              </span>
            ))}
          </div>
        </div>
      </div>

      <CampaignMap
        key={activeCampaign.campaign_id}
        layout={layout}
        title={activeCampaign.title}
        selectedId={selectedNode?.node_id}
        onSelect={handleSelectDagNode}
        inspectorId={inspectorId}
      />

      {/* Contextual Selected Node Drawer */}
      {selectedNode ? (
        <div id={inspectorId} tabIndex={-1} role="region" aria-label="Szczegóły węzła"
          className="tl-surface-card tl-dag-inspector" data-testid="dag-node-inspector">
          <div className="tl-surface-card__header">
            <div>
              <h4>{selectedNode.title}</h4>
              <p className="tl-surface-card__subtitle">
                {selectedNode.subtitle}
                {selectedNode.lab_run_id ? <code> {selectedNode.lab_run_id}</code> : null}
              </p>
            </div>
            {selectedNode.lab_run_id ? (
              <button
                type="button"
                className="fm-button fm-button--secondary"
                style={{ fontSize: 12, paddingInline: 10 }}
                onClick={() => props.onOpenRun(selectedNode.lab_run_id!)}
              >
                <ExternalLink size={12} aria-hidden="true" />
                <span>Otwórz dziennik i artefakty</span>
              </button>
            ) : null}
          </div>

          {selectedNode.lab_run_id && isFailedNode(selectedNode) ? (
            <NodeDiagnostics key={selectedNode.attempt_id ?? selectedNode.lab_run_id}
              runId={selectedNode.lab_run_id} attemptId={selectedNode.attempt_id} revision={diagnosticRevision} />
          ) : null}

          {selectedNode.kind === "root" || selectedNode.kind === "aggregation" ? null : (
          <div className="tl-card-meta-grid tl-dag-facts">
            <div className="tl-fact-tile">
              <span className="tl-fact-tile__label">Wykonanie, wierność i fizyka</span>
              <div className="tl-node-meta-chips">
                <span className={`tl-pill tl-pill--${executionStatusLabel(selectedNode.execution_status).tone}`}>
                  {reportedExecution(selectedNode)}
                </span>
                <span className={`tl-pill tl-pill--${fidelityStatusLabel(selectedNode.fidelity_status).tone}`}>
                  {selectedNode.fidelity_status ? fidelityStatusLabel(selectedNode.fidelity_status).label : "Brak oceny wierności"}
                </span>
                <span className={`tl-pill tl-pill--${physicsVerdictLabel(selectedNode.physics_verdict).tone}`}>
                  {physicsVerdictLabel(selectedNode.physics_verdict).label}
                </span>
              </div>
            </div>

            <div className="tl-fact-tile">
              <span className="tl-fact-tile__label">Konfiguracja solvera</span>
              <span>Żądano <strong>{selectedNode.spec ? solverLabel(selectedNode.spec) : "—"}</strong></span>
              <span>Wykonanie <strong>{solverLabel(selectedNode.resolved_spec)}</strong></span>
            </div>

            <div className="tl-fact-tile">
              <span className="tl-fact-tile__label">Wynik i tolerancja</span>
              <span className="tl-fact-tile__value tl-mono">
                {selectedNode.primary_metric_value !== null
                  ? nodeDetail(selectedNode)
                  : "Brak danych liczbowych"}
              </span>
              {selectedNode.tolerance_budget_pct !== null ? (
                <span className="tl-result-detail">
                  Zużycie tolerancji {selectedNode.tolerance_budget_pct.toFixed(1)}%
                </span>
              ) : null}
            </div>

            <div className="tl-fact-tile">
              <span className="tl-fact-tile__label">Czas i zasoby</span>
              <div className="tl-dag-totals tl-mono">
                <span>{formatDurationMs(selectedNode.duration_ms)}</span>
                <span>VRAM {formatBytes(selectedNode.vram_peak_bytes)}</span>
                <span>RAM {formatBytes(selectedNode.ram_peak_bytes)}</span>
              </div>
              <div className="tl-node-meta-chips">
                <span className="tl-pill">Węzeł {selectedNode.host_node_id ?? "—"}</span>
                <span className="tl-pill" title={selectedNode.worker_id ?? undefined}>
                  Wykonawca {formatWorkerDisplayName(selectedNode.worker_id)}
                </span>
                {selectedNode.commit_sha ? (
                  <code title={selectedNode.commit_sha}>{formatCommitOrRunKey(selectedNode.commit_sha)}</code>
                ) : null}
              </div>
              {selectedNode.gpu_model || selectedNode.gpu_uuid ? (
                <div className="tl-result-detail tl-mono">
                  GPU {selectedNode.gpu_model} {selectedNode.gpu_uuid}
                </div>
              ) : null}
            </div>
          </div>
          )}
        </div>
      ) : null}
    </div>
  );
}
