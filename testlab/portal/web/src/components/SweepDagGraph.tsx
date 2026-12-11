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
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type {
  CampaignDagNodeRecord,
  ComparisonCampaignRecord,
  ProvisionerCheckoutInfo,
  ScenarioDetailRecord,
  ScenarioVersionRecord,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";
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
  resolveDagNodeBadge,
} from "../model/v3Helpers";

export interface SweepDagGraphProps {
  readonly scenario: ScenarioDetailRecord;
  readonly version: ScenarioVersionRecord;
  readonly selectedCampaignId: string | null;
  readonly onSelectCampaignId: (campaignId: string | null) => void;
  readonly selectedNodeIdOverride?: string | null;
  readonly onSelectNode?: (node: CampaignDagNodeRecord | null) => void;
  readonly onCampaignsLoaded?: (campaigns: readonly ComparisonCampaignRecord[]) => void;
  readonly targetRevision: TargetRevisionSelection;
  readonly checkouts: readonly ProvisionerCheckoutInfo[];
  readonly refreshNonce?: number;
  readonly onOpenRun: (labRunId: string) => void;
  readonly onConfigureCampaign?: () => void;
  readonly onOpenDefinition?: () => void;
}

function nodeStatusStroke(node: CampaignDagNodeRecord): string {
  if (node.execution_status === "unsupported_combination") {
    return "var(--fm-text-disabled, #6c7086)";
  }
  if (node.fidelity_status === "diverged" || node.physics_verdict === "blocked_by_fidelity") {
    return "var(--fm-danger, #f38ba8)";
  }
  if (node.status === "failed" || node.physics_verdict === "failed") {
    return "var(--fm-danger, #f38ba8)";
  }
  if (node.status === "cancelled") {
    return "var(--fm-border-strong, #585b70)";
  }
  if (node.physics_verdict === "incomplete") {
    return "var(--fm-warning, #f9e2af)";
  }
  if (node.status === "running") {
    return "var(--fm-accent, #89b4fa)";
  }
  if (node.status === "completed") {
    if (node.kind === "oracle") return "var(--fm-warning, #f9e2af)";
    return "var(--fm-success, #a6e3a1)";
  }
  return "var(--fm-border-strong, #585b70)";
}

export function SweepDagGraph(props: SweepDagGraphProps) {
  const [campaigns, setCampaigns] = useState<ComparisonCampaignRecord[]>([]);
  const [loading, setLoading] = useState(true);
  const [launching, setLaunching] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selectedNodeId, setSelectedNodeId] = useState<string | null>(null);

  const onSelectCampaignIdRef = useRef(props.onSelectCampaignId);
  onSelectCampaignIdRef.current = props.onSelectCampaignId;
  const onCampaignsLoadedRef = useRef(props.onCampaignsLoaded);
  onCampaignsLoadedRef.current = props.onCampaignsLoaded;
  const onSelectNodeRef = useRef(props.onSelectNode);
  onSelectNodeRef.current = props.onSelectNode;
  const selectedCampaignIdRef = useRef(props.selectedCampaignId);
  selectedCampaignIdRef.current = props.selectedCampaignId;
  const loadSeqRef = useRef(0);
  const lastScenarioIdRef = useRef<string | null>(null);

  const loadCampaigns = useCallback(async () => {
    const seq = ++loadSeqRef.current;
    const isScenarioChange = lastScenarioIdRef.current !== props.scenario.scenario_id;
    lastScenarioIdRef.current = props.scenario.scenario_id;
    if (isScenarioChange) {
      setCampaigns([]);
      setSelectedNodeId(null);
    }
    setLoading(true);
    setError(null);
    try {
      const list = await testlabApi.listStudyCampaigns(props.scenario.scenario_id, 20);
      if (seq !== loadSeqRef.current) return;
      setCampaigns(list);
      onCampaignsLoadedRef.current?.(list);
      const currentSelectedId = selectedCampaignIdRef.current;
      if (
        list.length > 0 &&
        (!currentSelectedId || !list.some((c) => c.campaign_id === currentSelectedId))
      ) {
        onSelectCampaignIdRef.current(list[0]!.campaign_id);
      } else if (list.length === 0 && currentSelectedId !== null) {
        onSelectCampaignIdRef.current(null);
      }
    } catch (err) {
      if (seq !== loadSeqRef.current) return;
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      if (seq === loadSeqRef.current) {
        setLoading(false);
      }
    }
  }, [props.scenario.scenario_id]);

  useEffect(() => {
    void loadCampaigns();
    return () => {
      loadSeqRef.current += 1;
    };
  }, [loadCampaigns, props.refreshNonce]);

  useEffect(() => {
    setSelectedNodeId(props.selectedNodeIdOverride ?? null);
  }, [props.selectedCampaignId, props.selectedNodeIdOverride]);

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

  const selectedNode = useMemo(
    () =>
      activeCampaign?.nodes.find((n) => n.node_id === selectedNodeId) ??
      activeCampaign?.nodes.find((n) => n.kind === "variant_run" || n.kind === "oracle") ??
      null,
    [activeCampaign, selectedNodeId],
  );

  useEffect(() => {
    onSelectNodeRef.current?.(selectedNode);
  }, [selectedNode]);

  const handleSelectDagNode = (node: CampaignDagNodeRecord) => {
    setSelectedNodeId(node.node_id);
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
      setCampaigns((prev) => [created, ...prev.filter((c) => c.campaign_id !== created.campaign_id)]);
      props.onSelectCampaignId(created.campaign_id);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLaunching(false);
    }
  };

  if (loading && campaigns.length === 0) {
    return (
      <div className="tl-surface-card" style={{ padding: 20 }}>
        <p style={{ margin: 0, fontSize: 12.5, color: "var(--fm-text-secondary)" }}>
          Ładowanie kampanii i drzewa sweepów…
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
              Graf sweepów i postęp wykonania (Live DAG)
            </h3>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 4 }}>
              To badanie nie ma jeszcze uruchomionej kampanii wielowariantowej. Wybierz warianty
              FDM / FEM / MuMax3, podejrzyj wygenerowane skrypty i uruchom kolejkę z zakładki
              „2. Warianty FDM/FEM i start”.
            </p>
          </div>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            {props.onConfigureCampaign ? (
              <button
                type="button"
                className="fm-button fm-button--primary"
                onClick={props.onConfigureCampaign}
                data-testid="dag-configure-campaign-btn"
              >
                <SlidersHorizontal size={14} aria-hidden="true" />
                <span>Skonfiguruj warianty FDM/FEM i uruchom</span>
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
                <span>Edytuj skrypt i translację</span>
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
  const activeWorkers = Array.from(
    new Set(
      activeCampaign.nodes
        .map((n) => n.worker_id)
        .filter((w): w is string => Boolean(w)),
    ),
  );

  return (
    <div className="tl-dag-workspace" data-testid="sweep-dag-graph">
      {/* Campaign Header + 3-Part Orthogonal Verdict Strip */}
      <div className="tl-surface-card">
        <div className="tl-dag-toolbar">
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap", minWidth: 0, flex: "1 1 320px" }}>
            <GitBranch size={15} style={{ color: "var(--fm-hue-physics)", flex: "none" }} aria-hidden="true" />
            <label className="sr-only" htmlFor="dag-campaign-select">Wybierz kampanię</label>
            <select
              id="dag-campaign-select"
              className="tl-select"
              style={{ width: "auto", minWidth: 240, maxWidth: "min(520px, 100%)", flex: "0 1 auto", height: 30, fontSize: 12 }}
              value={activeCampaign.campaign_id}
              onChange={(e) => props.onSelectCampaignId(e.target.value)}
            >
              {campaigns.map((c) => (
                <option key={c.campaign_id} value={c.campaign_id}>
                  {c.title} ({c.status} · {c.execution_summary.completed}/{c.execution_summary.total})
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
              style={{ fontSize: 12, paddingInline: 10 }}
              onClick={() => void loadCampaigns()}
            >
              <RefreshCw size={12} aria-hidden="true" />
              <span>Odśwież</span>
            </button>
            {props.onConfigureCampaign ? (
              <button
                type="button"
                className="fm-button fm-button--primary"
                style={{ fontSize: 12, paddingInline: 12 }}
                onClick={props.onConfigureCampaign}
                data-testid="dag-configure-new-campaign-btn"
              >
                <SlidersHorizontal size={13} aria-hidden="true" />
                <span>Nowa kampania (wybierz warianty)</span>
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

        {/* 3-Dimensional Orthogonal Verdict Strip */}
        <div className="tl-verdict-triad" data-testid="three-part-verdict-strip">
          <div className="tl-verdict-card">
            <span className="tl-verdict-card__kicker">1. Wykonanie (Execution)</span>
            <div className="tl-verdict-card__val">
              <CheckCircle2
                size={15}
                style={{
                  color: ex.failed > 0 ? "var(--fm-danger, #f38ba8)" : "var(--fm-success, #a6e3a1)",
                }}
                aria-hidden="true"
              />
              <strong>
                {ex.completed}/{ex.total} ukończonych
              </strong>
            </div>
            <span className="tl-verdict-card__sub">
              W trakcie: {ex.running} · W kolejce: {ex.queued} · Błędy: {ex.failed} · Locked:{" "}
              {ex.unsupported}
            </span>
          </div>

          <div className={`tl-verdict-card tl-verdict-card--${fidMeta.tone}`}>
            <span className="tl-verdict-card__kicker">2. Wierność eksperymentu (Fidelity)</span>
            <div className="tl-verdict-card__val">
              {fidMeta.tone === "danger" ? (
                <ShieldAlert size={15} aria-hidden="true" />
              ) : fidMeta.tone === "warn" ? (
                <AlertTriangle size={15} aria-hidden="true" />
              ) : (
                <ShieldCheck size={15} aria-hidden="true" />
              )}
              <strong>{fidMeta.label}</strong>
            </div>
            <span className="tl-verdict-card__sub">
              {activeCampaign.fidelity_status === "diverged"
                ? "Rozbieżne warunki początkowe/parametry — parytet zablokowany."
                : "Warunki początkowe, etapy i parametry zgodne między realizacjami."}
            </span>
          </div>

          <div className={`tl-verdict-card tl-verdict-card--${physicsTone}`}>
            <span className="tl-verdict-card__kicker">3. Fizyka i zbieżność (Physics)</span>
            <div className="tl-verdict-card__val">
              {physicsTone === "danger" ? (
                <XCircle size={15} aria-hidden="true" />
              ) : physicsTone === "warn" ? (
                <AlertTriangle size={15} aria-hidden="true" />
              ) : (
                <Zap size={15} aria-hidden="true" />
              )}
              <strong>
                PASS: {ph.passed} · WARN: {ph.warn} · FAIL/BLOCK: {ph.failed + ph.blocked}
              </strong>
            </div>
            <span className="tl-verdict-card__sub">
              Baseline: <code>{activeCampaign.baseline_mode}</code>
              {ex.failed > 0 && ph.failed + ph.blocked === 0
                ? ` · ${ex.failed} nieocenione (błąd wykonania)`
                : ""}
            </span>
          </div>
        </div>

        {/* Multi-segment progress bar + active workers */}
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
            <span style={{ fontSize: 11, color: "var(--fm-text-secondary)" }}>
              <Layers size={11} style={{ verticalAlign: "-1px", marginRight: 4 }} aria-hidden="true" />
              Węzły w grafie: {activeCampaign.nodes.length}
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

      {/* Graphical Interactive SVG Sweep Tree */}
      <div className="tl-surface-card tl-dag-canvas-card">
        <div className="tl-dag-scroll" tabIndex={0} role="region" aria-label="Graficzne drzewo sweepów i wariantów">
          <svg
            className="tl-dag-svg"
            width={layout.width}
            height={layout.height}
            viewBox={`0 0 ${layout.width} ${layout.height}`}
            role="img"
            aria-label={`Graf wykonania kampanii ${activeCampaign.title}`}
          >
            {/* Bezier edges */}
            {layout.edges.map((edge) => {
              const x1 = edge.from.x + edge.from.width;
              const y1 = edge.from.y + edge.from.height / 2;
              const x2 = edge.to.x;
              const y2 = edge.to.y + edge.to.height / 2;
              const cx = (x1 + x2) / 2;
              const d = `M ${x1} ${y1} C ${cx} ${y1}, ${cx} ${y2}, ${x2} ${y2}`;
              return (
                <path
                  key={edge.id}
                  d={d}
                  fill="none"
                  stroke={
                    edge.style === "reference_dashed"
                      ? "var(--fm-warning, #f9e2af)"
                      : "var(--fm-border-strong, #585b70)"
                  }
                  strokeWidth={edge.style === "reference_dashed" ? 2 : 1.75}
                  strokeDasharray={edge.style === "reference_dashed" ? "6 4" : undefined}
                  opacity={0.85}
                />
              );
            })}

            {/* Interactive DAG Nodes */}
            {layout.positionedNodes.map((pos) => {
              const { node } = pos;
              const stroke = nodeStatusStroke(node);
              const isSelected = selectedNode?.node_id === node.node_id;
              const badge = resolveDagNodeBadge(node);
              return (
                <g
                  key={node.node_id}
                  transform={`translate(${pos.x}, ${pos.y})`}
                  className="tl-dag-node"
                  role="button"
                  tabIndex={0}
                  style={{ cursor: "pointer", pointerEvents: "all" }}
                  aria-label={`${node.title} — ${badge}`}
                  aria-pressed={isSelected}
                  data-selected={isSelected ? "true" : "false"}
                  data-testid={`dag-node-${node.node_id}`}
                  onClick={() => handleSelectDagNode(node)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      handleSelectDagNode(node);
                    }
                  }}
                >
                  <rect
                    width={pos.width}
                    height={pos.height}
                    rx={10}
                    fill="var(--fm-bg-elevated, #262638)"
                    stroke={stroke}
                    strokeWidth={isSelected ? 2.6 : 1.4}
                    className={node.status === "running" ? "tl-dag-node-running" : undefined}
                  />
                  {/* Left status accent bar */}
                  <rect x={0} y={0} width={5} height={pos.height} rx={2} fill={stroke} />
                  {/* Badge pill */}
                  <rect
                    x={pos.width - 78}
                    y={9}
                    width={70}
                    height={18}
                    rx={9}
                    fill={stroke}
                    fillOpacity={0.18}
                  />
                  <text
                    x={pos.width - 43}
                    y={21}
                    textAnchor="middle"
                    fontSize={9}
                    fontWeight={700}
                    fill={stroke}
                    fontFamily="var(--fm-font-mono)"
                  >
                    {badge}
                  </text>
                  {/* Title */}
                  <text
                    x={14}
                    y={23}
                    fontSize={12}
                    fontWeight={600}
                    fill="var(--fm-text-primary, #cdd6f4)"
                  >
                    {node.title.length > 23 ? `${node.title.slice(0, 22)}…` : node.title}
                  </text>
                  {/* Metric / Subtitle */}
                  <text
                    x={14}
                    y={46}
                    fontSize={10.5}
                    fill="var(--fm-text-secondary, #a6adc8)"
                    fontFamily="var(--fm-font-mono)"
                  >
                    {node.primary_metric_value !== null
                      ? `${node.primary_metric_label}: ${formatScientific(node.primary_metric_value, 3)}${formatObservableUnitSuffix(node.primary_metric_unit)}`
                      : node.subtitle.length > 32
                        ? `${node.subtitle.slice(0, 31)}…`
                        : node.subtitle}
                  </text>
                  {/* Bottom progress bar inside node */}
                  <rect
                    x={14}
                    y={62}
                    width={pos.width - 24}
                    height={5}
                    rx={2.5}
                    fill="var(--fm-border-subtle, #313244)"
                  />
                  <rect
                    x={14}
                    y={62}
                    width={Math.max(4, ((pos.width - 24) * Math.min(100, node.progress_pct)) / 100)}
                    height={5}
                    rx={2.5}
                    fill={stroke}
                  />
                  {/* Transparent full-node hit overlay so clicking text never misses */}
                  <rect width={pos.width} height={pos.height} rx={10} fill="transparent" />
                </g>
              );
            })}
          </svg>
        </div>
      </div>

      {/* Contextual Selected Node Drawer */}
      {selectedNode ? (
        <div className="tl-surface-card" data-testid="dag-node-inspector">
          <div className="tl-surface-card__header" style={{ marginBottom: 10 }}>
            <div>
              <h4 style={{ margin: 0, fontSize: 13.5, fontWeight: 600 }}>{selectedNode.title}</h4>
              <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
                {selectedNode.subtitle}
                {selectedNode.lab_run_id ? ` · Run ID: ${selectedNode.lab_run_id}` : ""}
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
                <span>Otwórz logi i artefakty w Kolejce</span>
              </button>
            ) : null}
          </div>

          <div className="tl-card-meta-grid" style={{ marginTop: 0 }}>
            <div className="tl-fact-tile">
              <span className="tl-fact-tile__label">Wykonanie / Fizyka / Wierność</span>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 4, marginTop: 4 }}>
                <span className={`tl-pill tl-pill--${executionStatusLabel(selectedNode.execution_status).tone}`}>
                  {executionStatusLabel(selectedNode.execution_status).label}
                </span>
                <span className={`tl-pill tl-pill--${fidelityStatusLabel(selectedNode.fidelity_status).tone}`}>
                  {fidelityStatusLabel(selectedNode.fidelity_status).label}
                </span>
                <span className={`tl-pill tl-pill--${physicsVerdictLabel(selectedNode.physics_verdict).tone}`}>
                  {physicsVerdictLabel(selectedNode.physics_verdict).label}
                </span>
              </div>
            </div>

            <div className="tl-fact-tile">
              <span className="tl-fact-tile__label">Żądany vs potwierdzony solver</span>
              <span className="tl-fact-tile__value tl-mono" style={{ fontSize: 11.5 }}>
                Żądany:{" "}
                {selectedNode.spec
                  ? `${selectedNode.spec.engine}/${selectedNode.spec.discretization ?? "fdm"}/${selectedNode.spec.device}/${selectedNode.spec.precision}`
                  : "—"}
              </span>
              <span style={{ fontSize: 11, fontFamily: "var(--fm-font-mono)", color: "var(--fm-text-secondary)" }}>
                Runtime:{" "}
                {selectedNode.resolved_spec
                  ? `${selectedNode.resolved_spec.engine}/${selectedNode.resolved_spec.discretization ?? "fdm"}/${selectedNode.resolved_spec.device}/${selectedNode.resolved_spec.precision}${selectedNode.resolved_spec.oracle_version ? ` (${selectedNode.resolved_spec.oracle_version})` : ""}`
                  : "oczekuje na raport runtime"}
              </span>
            </div>

            <div className="tl-fact-tile">
              <span className="tl-fact-tile__label">Główna obserwabla &amp; tolerancja</span>
              <span className="tl-fact-tile__value tl-mono">
                {selectedNode.primary_metric_value !== null
                  ? `${selectedNode.primary_metric_label} = ${formatScientific(selectedNode.primary_metric_value, 4)}${formatObservableUnitSuffix(selectedNode.primary_metric_unit)}`
                  : "Brak danych liczbowych"}
              </span>
              {selectedNode.tolerance_budget_pct !== null ? (
                <span style={{ fontSize: 11, color: "var(--fm-text-secondary)" }}>
                  Zużycie budżetu tolerancji: {selectedNode.tolerance_budget_pct.toFixed(1)}%
                </span>
              ) : null}
            </div>

            <div className="tl-fact-tile">
              <span className="tl-fact-tile__label">Czas, zasoby, host i GPU</span>
              <span className="tl-fact-tile__value tl-mono">
                <Clock size={11} style={{ verticalAlign: "-1px", marginRight: 4 }} aria-hidden="true" />
                {formatDurationMs(selectedNode.duration_ms)} · VRAM: {formatBytes(selectedNode.vram_peak_bytes)} · RAM:{" "}
                {formatBytes(selectedNode.ram_peak_bytes)}
              </span>
              <div className="tl-node-meta-chips">
                <span className="tl-pill tl-pill--mono">
                  Host: {selectedNode.host_node_id ?? "—"}
                </span>
                <span className="tl-pill tl-pill--mono" title={selectedNode.worker_id ?? undefined}>
                  Worker: {formatWorkerDisplayName(selectedNode.worker_id)}
                </span>
                {(selectedNode.commit_sha ?? activeCampaign.target_commit_sha) ? (
                  <span className="tl-pill tl-pill--mono">
                    SHA: {(selectedNode.commit_sha ?? activeCampaign.target_commit_sha)!.slice(0, 8)}
                  </span>
                ) : null}
              </div>
              {selectedNode.gpu_model || selectedNode.gpu_uuid ? (
                <div
                  style={{ fontSize: 10.5, color: "var(--fm-text-muted)", fontFamily: "var(--fm-font-mono)", marginTop: 3 }}
                  title={selectedNode.gpu_uuid ?? undefined}
                >
                  GPU: {selectedNode.gpu_model ?? "CUDA"} ({selectedNode.gpu_uuid ?? "—"})
                </div>
              ) : null}
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
