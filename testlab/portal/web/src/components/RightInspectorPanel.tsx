import {
  Activity,
  Box,
  Check,
  ChevronRight,
  Clock,
  Copy,
  Cpu,
  ExternalLink,
  FileCode2,
  FlaskConical,
  GitBranch,
  GitCommitHorizontal,
  ListChecks,
  MonitorPlay,
  Network,
  Play,
  Server,
  SlidersHorizontal,
} from "lucide-react";
import { useEffect, useState } from "react";

import type {
  CampaignDagNodeRecord,
  EnvironmentRecord,
  LabRunRecord,
  NodeBuildInventorySnapshot,
  ProvisionerCheckoutInfo,
  ProvisionSlotRecord,
  RunnerNodeRecord,
  ScenarioDetailRecord,
  ScenarioVersionRecord,
  WorkerRegistrationRecord,
} from "@testlab/contracts";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { testlabApi, type RemoteStatusResponse } from "../api/client";
import { definitionAssertionCounts, type StudyLiveScriptDraft } from "../model/studyDefinitionDraft";
import { queueStatus } from "../model/runQueue";
import {
  formatObservableUnitSuffix,
  formatWorkerDisplayName,
  studyFocusTitle,
  type StudyNodeFocus,
} from "../model/studyStudioModel";
import {
  evidenceTierLabel,
  formatCompactRevisionLabel,
  laneLabel,
  productAreaLabel,
  qualificationLabel,
  testLevelLabel,
  type TargetRevisionSelection,
} from "../model/v2Helpers";
import {
  executionStatusLabel,
  fidelityStatusLabel,
  formatBytes,
  formatDurationMs,
  formatScientific,
  isPhysicalSolverStudy,
  physicsVerdictLabel,
} from "../model/v3Helpers";
import type { RightSectionId } from "./SideRail";
import { TargetRevisionBar } from "./TargetRevisionBar";

export interface RightInspectorPanelProps {
  readonly activeTab: RightSectionId;
  readonly scenario: ScenarioDetailRecord | null;
  readonly selectedVersionId: string | null;
  readonly selectedRun: LabRunRecord | null;
  readonly environments: readonly EnvironmentRecord[];
  readonly onSelectVersion: (versionId: string) => void;
  readonly onSelectTab?: (tab: RightSectionId) => void;
  readonly studioMode?: boolean;
  readonly studyFocus?: StudyNodeFocus;
  readonly onSelectStudyFocus?: (focus: StudyNodeFocus) => void;
  readonly selectedDagNode?: CampaignDagNodeRecord | null;
  readonly liveDraft?: StudyLiveScriptDraft | null;
  readonly targetRevision?: TargetRevisionSelection;
  readonly onChangeTargetRevision?: (next: TargetRevisionSelection) => void;
  readonly remoteStatus?: RemoteStatusResponse | null;
  readonly syncingRemote?: boolean;
  readonly onSyncRemote?: () => void;
  readonly nodes?: readonly RunnerNodeRecord[];
  readonly workers?: readonly WorkerRegistrationRecord[];
  readonly checkouts?: readonly ProvisionerCheckoutInfo[];
  readonly provisionSlots?: readonly ProvisionSlotRecord[];
  readonly buildInventories?: readonly NodeBuildInventorySnapshot[];
  readonly selectedEnvironmentId?: string;
  readonly onSelectEnvironment?: (envId: string) => void;
  readonly provisionMode?: "reuse_or_build" | "rebuild";
  readonly onSelectProvisionMode?: (mode: "reuse_or_build" | "rebuild") => void;
  readonly onOpenRun?: (labRunId: string) => void;
  readonly onOpenYamlTab?: () => void;
}

// Fetch the pinned manifest only when its inspector is actually visible.
function useRunVersion(versionId?: string) {
  const [version, setVersion] = useState<ScenarioVersionRecord | null>(null);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    if (!versionId) return;
    let active = true;
    setFailed(false);
    void testlabApi.getVersion(versionId).then(value => {
      if (!active) return;
      if (value.version_id === versionId) setVersion(value);
      else setFailed(true);
    }).catch(() => {
      if (active) setFailed(true);
    });
    return () => { active = false; };
  }, [versionId, attempt]);
  return { version: version?.version_id === versionId ? version : null, failed, retry: () => setAttempt(n => n + 1) };
}

export function RightInspectorPanel(props: RightInspectorPanelProps) {
  const readOnly = usePortalReadOnly();
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">("idle");
  useEffect(() => {
    if (copyState === "idle") return;
    const timer = window.setTimeout(() => setCopyState("idle"), copyState === "failed" ? 6000 : 1800);
    return () => window.clearTimeout(timer);
  }, [copyState]);
  const focusRun = props.selectedRun;
  const pinned = useRunVersion(focusRun?.version_id);
  const version = focusRun ? pinned.version : props.scenario?.versions.find(
    v => v.version_id === props.selectedVersionId,
  ) ?? props.scenario?.latest_version ?? null;
  const domain =
    (props.selectedRun?.mode ?? props.scenario?.mode) === "solver_headless"
      ? "physics"
      : "geometry";

  const copyId = async (value: string) => {
    try {
      await navigator.clipboard.writeText(value);
      setCopyState("copied");
    } catch {
      setCopyState("failed");
    }
  };

  if (!props.scenario && !props.selectedRun) {
    return (
      <div className="fm-inspector fm-inspector--empty" data-slot="inspector-root" data-domain="geometry">
        <div className="fm-inspector__header" data-slot="inspector-header">
          <div className="fm-inspector__path-bar">
            <span style={{ fontSize: 12, color: "var(--fm-text-muted)" }}>
              FullMagValid / Inspektor
            </span>
          </div>
          <div className="tl-inspector-identity">
            <span className="tl-inspector-icon" aria-hidden="true">
              <FileCode2 size={16} />
            </span>
            <div>
              <strong style={{ fontSize: 13 }}>Brak zaznaczonego obiektu</strong>
              <div style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                Wybierz badanie lub uruchomienie, aby zobaczyć inspektor, cel rewizji i kontrakt.
              </div>
            </div>
          </div>
        </div>
      </div>
    );
  }

  const focusAttempt = focusRun?.attempts[focusRun.attempts.length - 1] ?? null;
  const focusEnv = props.environments.find(
    (e) => e.environment_id === (focusRun?.environment_id ?? props.selectedEnvironmentId ?? ""),
  );
  const isPhysical = props.scenario ? isPhysicalSolverStudy(props.scenario) : false;
  const dagNode = props.studioMode && props.studyFocus?.kind === "dag" ? props.selectedDagNode ?? null : null;

  const entityId = dagNode?.lab_run_id
    ? dagNode.lab_run_id
    : focusRun
      ? focusRun.lab_run_id
      : (version?.version_id ?? props.scenario!.scenario_id);
  const entityTitle = dagNode
    ? dagNode.title
    : focusRun
      ? `Uruchomienie ${focusRun.scenario_id}`
      : props.studioMode && props.studyFocus
        ? studyFocusTitle(props.studyFocus, version?.entrypoint)
        : props.scenario!.title;
  const entityStatus = dagNode
    ? executionStatusLabel(dagNode.execution_status).label
    : focusRun
      ? queueStatus(focusRun).label
      : version && props.scenario?.active_version_id === version.version_id
        ? "Aktywna"
        : version ? qualificationLabel(version.qualification_status) : "Brak wersji";
  const revision = formatCompactRevisionLabel(props.targetRevision, props.remoteStatus?.master?.commit_sha);
  const criteria = version ? definitionAssertionCounts(
    version.version_id, version.manifest.assertions, props.liveDraft,
  ) : null;
  const enabledVariants = (version?.default_variants ?? []).filter((v) => v.enabled);
  const draftMatches = Boolean(version && props.liveDraft?.versionId === version.version_id);
  const onlineWorkers = (props.workers ?? []).filter((w) => w.status === "online" || w.status === "busy");
  const mumaxOnline = onlineWorkers.some((w) => w.capabilities.includes("mumax3"));
  const totalVisibleGpus = (props.nodes ?? []).reduce((acc, n) => acc + (n.gpu_devices?.length ?? 0), 0);

  return (
    <div
      className="fm-inspector"
      data-slot="inspector-root"
      data-domain={domain}
      data-testid="right-inspector-panel"
    >
      {/* Sticky Contextual Inspector Header */}
      <div className="fm-inspector__header" data-slot="inspector-header">
        <div className="fm-inspector__path-bar">
          <nav className="fm-inspector__breadcrumbs" aria-label="Ścieżka inspektora">
            <ol className="fm-inspector__breadcrumb-list">
              <li className="fm-inspector__breadcrumb-item">
                {focusRun ? "Próba" : isPhysical ? "Badanie" : "Test"}
              </li>
              <li className="fm-inspector__breadcrumb-separator" aria-hidden="true">
                <ChevronRight size={12} />
              </li>
              <li className="fm-inspector__breadcrumb-item" style={{ fontFamily: "var(--fm-font-mono)" }}>
                {entityId}
              </li>
            </ol>
          </nav>

          <button
            type="button"
            className="fm-button fm-button--ghost"
            style={{ minWidth: 26, minHeight: 26, padding: 0 }}
            title="Kopiuj identyfikator"
            aria-label="Kopiuj identyfikator"
            onClick={() => copyId(entityId)}
          >
            {copyState === "copied" ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}
          </button>
        </div>

        {copyState !== "idle" && (
          <span role="status" className="tl-inspector-copy">
            {copyState === "copied" ? "Skopiowano identyfikator" : "Brak dostępu do schowka. Zaznacz i skopiuj identyfikator powyżej."}
          </span>
        )}
        <div className="tl-inspector-identity">
          <span className="tl-inspector-icon" aria-hidden="true">
            {dagNode ? (
              <Network size={16} />
            ) : props.studyFocus?.kind === "oracle" ? (
              <FlaskConical size={16} />
            ) : props.studyFocus?.kind === "script_fem" ? (
              <Box size={16} />
            ) : props.studyFocus?.kind === "criteria" ? (
              <ListChecks size={16} />
            ) : props.studyFocus?.kind === "variants" ? (
              <SlidersHorizontal size={16} />
            ) : domain === "physics" ? (
              <Cpu size={16} />
            ) : (
              <MonitorPlay size={16} />
            )}
          </span>
          <div style={{ minWidth: 0, flex: 1 }}>
            <div className="tl-inspector-identity__title" title={entityTitle}>
              {entityTitle}
            </div>
            <span className="tl-pill">{entityStatus}</span>
          </div>
        </div>

        {/* Key Facts (compact 2x2 grid) */}
        <div className="tl-inspector-facts">
          <div className="tl-fact-tile">
            <span className="tl-fact-tile__label">Wersja</span>
            <span className="tl-fact-tile__value tl-mono">
              {version ? `v${version.version_number}` : focusRun?.version_id.split("@")[1] ?? "—"}
            </span>
          </div>
          <div className="tl-fact-tile">
            <span className="tl-fact-tile__label">{isPhysical ? "Kryteria" : "Tryb"}</span>
            <span className="tl-fact-tile__value">
              {isPhysical ? criteria?.total ?? "—" : domain === "physics" ? "Solver" : "Interfejs"}
            </span>
          </div>
          <div className="tl-fact-tile">
            <span className="tl-fact-tile__label">{isPhysical ? "Zapisane warianty" : focusRun ? "Żądany profil" : "Profil"}</span>
            <span className="tl-fact-tile__value tl-mono">
              {isPhysical ? enabledVariants.length : (focusRun?.requested_profile ?? version?.profile ?? "—")}
            </span>
          </div>
          <div className="tl-fact-tile">
            <span className="tl-fact-tile__label">{focusRun ? "Środowisko" : "Cel rewizji"}</span>
            <span className="tl-fact-tile__value tl-mono">
              {focusRun ? focusEnv?.name ?? focusRun.environment_id : revision}
            </span>
          </div>
        </div>
      </div>

      {focusRun && !version && (props.activeTab === "contract" || props.activeTab === "details") && (
        pinned.failed ? (
          <div role="alert" className="tl-inspector-notice">
            Nie udało się pobrać wersji {focusRun.version_id}.
            <button type="button" className="fm-button fm-button--secondary" onClick={pinned.retry}>Spróbuj ponownie</button>
          </div>
        ) : <div role="status" className="tl-inspector-notice">Pobieranie wersji…</div>
      )}
      {/* Scrollable Inspector Body */}
      <div className="tl-inspector-body" data-slot="inspector-body">
        {props.activeTab === "revision" && props.targetRevision && props.onChangeTargetRevision ? (
          /* Dedicated Revision & Execution Target Inspector */
          <>
            <details className="tl-inspector-section" open>
              <summary>
                <span>
                  <GitCommitHorizontal size={12} style={{ verticalAlign: "-1px", marginRight: 5 }} aria-hidden="true" />
                  Cel rewizji Fullmaga
                </span>
              </summary>
              <div className="tl-inspector-section__content">
                {readOnly ? <code>{revision}</code> : <TargetRevisionBar
                  value={props.targetRevision}
                  onChange={props.onChangeTargetRevision}
                  remoteStatus={props.remoteStatus ?? null}
                  syncingRemote={props.syncingRemote}
                  onSyncRemote={props.onSyncRemote}
                  nodes={props.nodes ?? []}
                  checkouts={props.checkouts ?? []}
                  provisionSlots={props.provisionSlots}
                  buildInventories={props.buildInventories}
                  environments={props.environments}
                  selectedEnvironmentId={props.selectedEnvironmentId}
                  onSelectEnvironment={props.onSelectEnvironment}
                  filterMode={props.scenario?.mode}
                  provisionMode={props.provisionMode}
                  onSelectProvisionMode={props.onSelectProvisionMode}
                  compact
                />}
              </div>
            </details>

            <details className="tl-inspector-section" open>
              <summary>
                <span>
                  <Server size={12} style={{ verticalAlign: "-1px", marginRight: 5 }} aria-hidden="true" />
                  Wykonawcy i GPU
                </span>
                <span className={`tl-pill ${onlineWorkers.length > 0 ? "tl-pill--ok" : "tl-pill--warn"}`}>
                  {onlineWorkers.length} online
                </span>
              </summary>
              <dl className="tl-inspector-section__content" style={{ margin: 0 }}>
                <div className="tl-kv-row">
                  <dt>MuMax3 Oracle</dt>
                  <dd>{mumaxOnline ? "Dostępny" : "Niedostępny"}</dd>
                </div>
                <div className="tl-kv-row">
                  <dt>Widoczne GPU</dt>
                  <dd>{totalVisibleGpus > 0 ? totalVisibleGpus : "Brak danych"}</dd>
                </div>
                {onlineWorkers.map((w) => (
                  <div key={w.worker_id} className="tl-kv-row">
                    <dt title={w.worker_id}>{formatWorkerDisplayName(w.worker_id)}</dt>
                    <dd>{w.status === "busy" ? "Zajęty" : "Online"}</dd>
                  </div>
                ))}
              </dl>
            </details>
          </>
        ) : props.activeTab === "details" ? (
          <>
            {/* Context A: Active DAG Node Inspector */}
            {dagNode ? (
              <details className="tl-inspector-section" open data-testid="right-inspector-dag-node">
                <summary>
                  <span>Węzeł grafu: {dagNode.title}</span>
                  <span className={`tl-pill tl-pill--${executionStatusLabel(dagNode.execution_status).tone}`}>
                    {executionStatusLabel(dagNode.execution_status).label}
                  </span>
                </summary>
                <div className="tl-inspector-section__content">
                  <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
                    <span className={`tl-pill tl-pill--${executionStatusLabel(dagNode.execution_status).tone}`}>
                      {executionStatusLabel(dagNode.execution_status).label}
                    </span>
                    <span className={`tl-pill tl-pill--${fidelityStatusLabel(dagNode.fidelity_status).tone}`}>
                      {fidelityStatusLabel(dagNode.fidelity_status).label}
                    </span>
                    <span className={`tl-pill tl-pill--${physicsVerdictLabel(dagNode.physics_verdict).tone}`}>
                      {physicsVerdictLabel(dagNode.physics_verdict).label}
                    </span>
                  </div>

                  <dl style={{ margin: 0 }}>
                    <div className="tl-kv-row">
                      <dt>Obserwabla</dt>
                      <dd>
                        {dagNode.primary_metric_value !== null
                          ? `${dagNode.primary_metric_label} = ${formatScientific(dagNode.primary_metric_value, 4)}${formatObservableUnitSuffix(dagNode.primary_metric_unit)}`
                          : "Brak danych"}
                      </dd>
                    </div>
                    {dagNode.tolerance_budget_pct !== null ? (
                      <div className="tl-kv-row">
                        <dt>Budżet tol.</dt>
                        <dd>{dagNode.tolerance_budget_pct.toFixed(1)}%</dd>
                      </div>
                    ) : null}
                    <div className="tl-kv-row">
                      <dt>Żądany solver</dt>
                      <dd>
                        {dagNode.spec
                          ? `${dagNode.spec.engine}/${dagNode.spec.discretization ?? "fdm"}/${dagNode.spec.device}/${dagNode.spec.precision}`
                          : "—"}
                      </dd>
                    </div>
                    <div className="tl-kv-row">
                      <dt>Potwierdzony</dt>
                      <dd>
                        {dagNode.resolved_spec
                          ? `${dagNode.resolved_spec.engine}/${dagNode.resolved_spec.discretization ?? "fdm"}/${dagNode.resolved_spec.device}/${dagNode.resolved_spec.precision}`
                          : "oczekuje"}
                      </dd>
                    </div>
                    <div className="tl-kv-row">
                      <dt>Czas / VRAM</dt>
                      <dd>
                        <Clock size={11} style={{ verticalAlign: "-1px", marginRight: 3 }} aria-hidden="true" />
                        {formatDurationMs(dagNode.duration_ms)} · {formatBytes(dagNode.vram_peak_bytes)}
                      </dd>
                    </div>
                    <div className="tl-kv-row">
                      <dt>Worker / Host</dt>
                      <dd title={dagNode.worker_id ?? undefined}>
                        {formatWorkerDisplayName(dagNode.worker_id)} · {dagNode.host_node_id ?? "—"}
                      </dd>
                    </div>
                    {dagNode.gpu_model || dagNode.gpu_uuid ? (
                      <div className="tl-kv-row">
                        <dt>GPU</dt>
                        <dd title={dagNode.gpu_uuid ?? undefined}>
                          {dagNode.gpu_model ?? "CUDA"}
                        </dd>
                      </div>
                    ) : null}
                  </dl>

                  {dagNode.lab_run_id && props.onOpenRun ? (
                    <button
                      type="button"
                      className="fm-button fm-button--primary"
                      style={{ width: "100%", justifyContent: "center", fontSize: 12, marginTop: 4 }}
                      onClick={() => props.onOpenRun?.(dagNode.lab_run_id!)}
                      data-testid="inspector-open-node-logs-btn"
                    >
                      <ExternalLink size={12} aria-hidden="true" />
                      <span>Otwórz logi i artefakty</span>
                    </button>
                  ) : null}
                </div>
              </details>
            ) : null}

            {/* Context B: Study Studio Contextual Actions & Summary */}
            {props.studioMode && isPhysical && !dagNode && version ? (
              <>
                <details className="tl-inspector-section" open data-testid="right-inspector-context-card">
                  <summary>
                    <span>Definicja badania</span>
                    {draftMatches &&
                    (props.liveDraft?.assertionsDirty ||
                      Object.values(props.liveDraft?.dirtyFiles ?? {}).some(Boolean)) ? (
                      <span className="tl-pill tl-pill--warn">szkic</span>
                    ) : null}
                  </summary>
                  <div className="tl-inspector-section__content">
                    <dl style={{ margin: 0 }}>
                      <div className="tl-kv-row">
                        <dt>Źródło</dt>
                        <dd>{version.source_kind === "mx3" ? "MuMax3 (.mx3)" : "Python Fullmag"}</dd>
                      </div>
                      <div className="tl-kv-row">
                        <dt>Plik bazowy</dt>
                        <dd>{version.entrypoint}</dd>
                      </div>
                      {criteria && criteria.completion > 0 && (
                        <div className="tl-kv-row"><dt>Ukończenie obliczeń</dt><dd>{criteria.completion}</dd></div>
                      )}
                      {criteria && criteria.numeric > 0 && (
                        <div className="tl-kv-row"><dt>Kryteria liczbowe</dt><dd>{criteria.numeric}</dd></div>
                      )}
                      {criteria && criteria.parity > 0 && (
                        <div className="tl-kv-row">
                          <dt>Parytet</dt>
                          <dd>{criteria.parity}{criteria.oracle > 0 && ` (MuMax3 · ${criteria.oracle})`}</dd>
                        </div>
                      )}
                    </dl>

                    <div className="tl-inspector-quick-actions">
                      {!readOnly && props.onSelectTab ? (
                        <button
                          type="button"
                          className="fm-button fm-button--secondary"
                          style={{ width: "100%", justifyContent: "space-between", fontSize: 11.5 }}
                          onClick={() => props.onSelectTab?.("revision")}
                          data-testid="inspector-edit-revision-btn"
                        >
                          <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                            <GitCommitHorizontal size={13} aria-hidden="true" />
                            <span>Zmień cel uruchomienia</span>
                          </span>
                          <ChevronRight size={13} aria-hidden="true" />
                        </button>
                      ) : null}

                      {!readOnly && props.onSelectStudyFocus && props.studyFocus?.kind !== "variants" ? (
                        <button
                          type="button"
                          className="fm-button fm-button--primary"
                          style={{ width: "100%", justifyContent: "center", fontSize: 11.5 }}
                          onClick={() => props.onSelectStudyFocus?.({ kind: "variants" })}
                          data-testid="inspector-jump-variants-btn"
                        >
                          <Play size={12} aria-hidden="true" />
                          <span>Przejdź do wariantów i startu</span>
                        </button>
                      ) : null}

                      {props.onOpenYamlTab ? (
                        <button
                          type="button"
                          className="fm-button fm-button--ghost"
                          style={{ width: "100%", justifyContent: "center", fontSize: 11.5 }}
                          onClick={props.onOpenYamlTab}
                        >
                          <FileCode2 size={12} aria-hidden="true" />
                          <span>Podgląd manifestu scenario.yaml</span>
                        </button>
                      ) : null}
                    </div>
                  </div>
                </details>
              </>
            ) : null}

            {/* Context C: Selected Run Execution Details */}
            {focusRun ? (
              <details className="tl-inspector-section" open>
                <summary>
                  <span>Wykonanie i środowisko</span>
                  <span className="tl-pill">{queueStatus(focusRun).label}</span>
                </summary>
                <dl className="tl-inspector-section__content" style={{ margin: 0 }}>
                  <div className="tl-kv-row">
                    <dt>Uruchomienie</dt>
                    <dd>{focusRun.lab_run_id}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Próba</dt>
                    <dd>{focusAttempt?.attempt_id ?? "—"}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Przypięta wersja</dt>
                    <dd>{focusRun.version_id}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Środowisko</dt>
                    <dd>{focusEnv?.name ?? focusRun.environment_id}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Żądana rewizja</dt>
                    <dd>
                      {focusRun.requested_ref ?? focusRun.target_checkout ?? "—"}
                      {focusRun.requested_commit_sha ? ` (${focusRun.requested_commit_sha.slice(0, 8)})` : ""}
                    </dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Docelowy SHA</dt>
                    <dd>{focusRun.target_commit?.slice(0, 12) ?? "—"}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Wykonany SHA</dt>
                    <dd>
                      {focusRun.executed_commit_sha?.slice(0, 12) ?? "Brak potwierdzenia"}
                      {focusRun.commit_mismatch && <span className="tl-pill tl-pill--danger">Niezgodność</span>}
                    </dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Żądany tor</dt><dd>{laneLabel(focusRun.requested_lane)}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Wybrany tor</dt>
                    <dd>{focusRun.resolved_lane ? laneLabel(focusRun.resolved_lane) : "Brak potwierdzenia"}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Proweniencja</dt>
                    <dd>{focusRun.provenance_completeness ?? "legacy"}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Wersja programu</dt>
                    <dd>{focusAttempt?.target_software_version ?? "—"}</dd>
                  </div>
                </dl>
              </details>
            ) : null}

            {/* Scenario Contract Metadata (collapsed by default in Study Studio so contextual section leads) */}
            {version ? (
              <details className="tl-inspector-section" open={!props.studioMode || !isPhysical}>
                <summary>
                  <span>Wymagania scenariusza</span>
                  <span className="tl-pill tl-pill--mono">v{version.version_number}</span>
                </summary>
                <dl className="tl-inspector-section__content" style={{ margin: 0 }}>
                  <div className="tl-kv-row">
                    <dt>Cel</dt>
                    <dd>{version.target}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Profil</dt>
                    <dd>{version.profile}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Plik startowy</dt>
                    <dd>{version.entrypoint}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Poziom / Obszar</dt>
                    <dd>
                      {testLevelLabel(version.test_level)} · {productAreaLabel(version.product_area)}
                    </dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Poziom dowodu</dt>
                    <dd>{evidenceTierLabel(version.evidence_tier)}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Adapter / Tor</dt>
                    <dd>
                      {version.execution_adapter}
                      {version.requested_lane ? ` · ${laneLabel(version.requested_lane)}` : ""}
                    </dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Kroki / Asercje</dt>
                    <dd>
                      {version.manifest.steps.length} / {version.manifest.assertions.length}
                    </dd>
                  </div>
                </dl>
              </details>
            ) : null}
          </>
        ) : props.activeTab === "versions" && props.scenario ? (
          <details className="tl-inspector-section" open>
            <summary>
              <span>
                <GitBranch size={12} style={{ verticalAlign: "-1px", marginRight: 5 }} aria-hidden="true" />
                Historia wersji ({props.scenario.versions.length})
              </span>
            </summary>
            <div className="tl-inspector-section__content">
              {props.scenario.versions.map((v) => (
                <button
                  key={v.version_id}
                  type="button"
                  className="tl-nav-card"
                  data-selected={v.version_id === version?.version_id ? "true" : "false"}
                  onClick={() => props.onSelectVersion(v.version_id)}
                >
                  <div className="tl-nav-card__top">
                    <span className="tl-nav-card__title tl-mono">{v.version_id}</span>
                    <span className="tl-pill">{qualificationLabel(v.qualification_status)}</span>
                  </div>
                  <span className="tl-nav-card__id">sha256: {v.package_sha256.slice(0, 20)}…</span>
                  <span className="tl-nav-card__id">
                    {v.created_by} · {new Date(v.created_at).toLocaleString("pl-PL")}
                  </span>
                </button>
              ))}
            </div>
          </details>
        ) : props.activeTab === "contract" && !version ? null : props.activeTab === "contract" && version ? (
          <details className="tl-inspector-section" open>
            <summary>
              <span>Kontrakt scenariusza</span>
            </summary>
            <dl className="tl-inspector-section__content" style={{ margin: 0 }}>
              <div className="tl-kv-row">
                <dt>Schemat</dt>
                <dd>{version.schema_version}</dd>
              </div>
              <div className="tl-kv-row">
                <dt>Manifest</dt>
                <dd>{version.layout.manifest_path}</dd>
              </div>
              <div className="tl-kv-row">
                <dt>Kod testu</dt>
                <dd>{version.layout.entrypoint_path}</dd>
              </div>
              <div className="tl-kv-row">
                <dt>Dane testowe</dt>
                <dd>{version.layout.fixtures_dir}</dd>
              </div>
              <div className="tl-kv-row">
                <dt>Usługa wykonawcy</dt>
                <dd>{version.layout.runner_service}</dd>
              </div>
              <div className="tl-kv-row">
                <dt>SHA-256 pakietu</dt>
                <dd>{version.package_sha256}</dd>
              </div>
            </dl>
          </details>
        ) : (
          <details className="tl-inspector-section" open>
            <summary>
              <span>
                <Activity size={12} style={{ verticalAlign: "-1px", marginRight: 5 }} aria-hidden="true" />
                Telemetria CPU/GPU i wzorce
              </span>
            </summary>
            <div className="tl-inspector-section__content">
              {focusAttempt?.telemetry ? (
                <dl style={{ margin: 0 }}>
                  <div className="tl-kv-row">
                    <dt>Profil telemetrii</dt>
                    <dd>{focusAttempt.telemetry.telemetry_profile_version}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Kompletność</dt>
                    <dd>{focusAttempt.telemetry.telemetry_complete ? "kompletna" : "niekompletna"}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>CPU czas / szczyt</dt>
                    <dd>
                      {focusAttempt.telemetry.cpu_time_s ?? "—"} s /{" "}
                      {focusAttempt.telemetry.cpu_peak_pct ?? "—"}%
                    </dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>RAM szczyt</dt>
                    <dd>{formatBytes(focusAttempt.telemetry.ram_peak_bytes)}</dd>
                  </div>
                  {focusAttempt.telemetry.gpu_device_id ||
                  focusAttempt.telemetry.missing_required_metrics.length > 0 ? (
                    <>
                      <div className="tl-kv-row">
                        <dt>GPU / VRAM</dt>
                        <dd>
                          {focusAttempt.telemetry.gpu_avg_util_pct !== null
                            ? `${focusAttempt.telemetry.gpu_avg_util_pct}% / ${formatBytes(focusAttempt.telemetry.vram_peak_bytes)}`
                            : "brak odczytu"}
                        </dd>
                      </div>
                      {focusAttempt.telemetry.missing_required_metrics.length > 0 ? (
                        <div className="tl-kv-row">
                          <dt>Brakujące metryki</dt>
                          <dd>{focusAttempt.telemetry.missing_required_metrics.join(", ")}</dd>
                        </div>
                      ) : null}
                    </>
                  ) : null}
                </dl>
              ) : (
                <p style={{ margin: 0, color: "var(--fm-text-muted)", lineHeight: 1.45 }}>
                  Wybierz zakończone uruchomienie lub węzeł w grafie kampanii, aby wyświetlić próbki CPU/RAM/GPU i <code>telemetry.jsonl</code>.
                </p>
              )}
            </div>
          </details>
        )}
      </div>
    </div>
  );
}
