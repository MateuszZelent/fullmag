import {
  Activity,
  Check,
  CheckCircle2,
  Copy,
  FileCode2,
  FileDiff,
  FilePlus2,
  FlaskConical,
  FolderGit2,
  GitBranch,
  GitCommitHorizontal,
  History,
  ListChecks,
  Network,
  Play,
  RotateCcw,
  ShieldCheck,
  SlidersHorizontal,
  Trash2,
} from "lucide-react";
import { useEffect, useState } from "react";

import type {
  CampaignDagNodeRecord,
  ComparisonCampaignRecord,
  EnvironmentRecord,
  LabRunRecord,
  ProvisionerCheckoutInfo,
  RunnerNodeRecord,
  ScenarioAssertion,
  ScenarioDetailRecord,
  ScenarioVersionDiffRecord,
  ScenarioVersionRecord,
} from "@testlab/contracts";
import { testlabApi, type RemoteStatusResponse } from "../api/client";
import type { StudyLiveScriptDraft } from "../model/studyDefinitionDraft";
import {
  defaultStudyFocusForSubTab,
  studyFocusToDefinitionSection,
  type StudyNodeFocus,
} from "../model/studyStudioModel";
import {
  evidenceTierLabel,
  isValidCommitSha,
  laneLabel,
  productAreaLabel,
  purposeLabel,
  testLevelLabel,
  type TargetRevisionSelection,
} from "../model/v2Helpers";
import { isPhysicalSolverStudy } from "../model/v3Helpers";
import { CheckoutHistoryTab } from "./CheckoutHistoryTab";
import { ConfirmDialog } from "./ConfirmDialog";
import { ConvergenceChartsView } from "./ConvergenceChartsView";
import { FreshnessBadge } from "./FreshnessBadge";
import { ScenarioHistoryTab } from "./ScenarioHistoryTab";
import { StudyDefinitionTab } from "./StudyDefinitionTab";
import { StudyVariantsCampaignTab } from "./StudyVariantsCampaignTab";
import { SweepDagGraph } from "./SweepDagGraph";
import { TargetRevisionBar } from "./TargetRevisionBar";

export type ScenarioCardSubTab =
  | "definition"
  | "variants"
  | "dag"
  | "results"
  | "history"
  | "overview"
  | "assertions"
  | "yaml";

export interface ScenarioCardProps {
  readonly scenario: ScenarioDetailRecord;
  readonly selectedVersionId: string | null;
  readonly activeSubTab: ScenarioCardSubTab;
  readonly onSelectSubTab: (tab: ScenarioCardSubTab) => void;
  readonly studyFocus?: StudyNodeFocus;
  readonly onSelectStudyFocus?: (focus: StudyNodeFocus) => void;
  readonly onSelectVersion: (versionId: string) => void;
  readonly onEditAsNewVersion: () => void;
  readonly onEnqueueRun: (versionId: string) => void;
  readonly onRepeatCommit: (commitSha: string, versionId?: string) => void;
  readonly onRunCurrentBranch: (versionId?: string) => void;
  readonly onOpenRun: (labRunId: string) => void;
  readonly onVerifyVersion?: (versionId: string) => void;
  readonly onActivateVersion?: (versionId: string, criteriaApproved: boolean) => void;
  readonly onRollbackVersion?: () => void;
  readonly onDeleteScenario?: (scenarioId: string) => void;
  readonly onOpenYamlTab: () => void;
  readonly onOpenRevisionInspector?: () => void;
  readonly onLiveDraftChange?: (draft: StudyLiveScriptDraft | null) => void;
  readonly onOracleStatusChange?: (status: "ready" | "running" | "missing" | null) => void;
  readonly campaigns: readonly ComparisonCampaignRecord[];
  readonly campaignsLoading: boolean;
  readonly campaignsError: string | null;
  readonly onRefreshCampaigns: () => void;
  readonly onSelectDagNode?: (node: CampaignDagNodeRecord | null) => void;
  readonly queueing: boolean;
  readonly historyRefreshNonce?: number;
  readonly campaignRefreshNonce?: number;
  readonly recentRuns?: readonly LabRunRecord[];
  readonly selectedCampaignId?: string | null;
  readonly onSelectCampaignId?: (campaignId: string | null) => void;
  readonly onCampaignCreated?: (campaign: ComparisonCampaignRecord) => void;
  readonly onScenarioUpdated?: (updated: ScenarioDetailRecord, newVersionId: string) => void;
  readonly onRerunCampaignOnCommit?: (commitSha: string) => void;
  readonly targetRevision: TargetRevisionSelection;
  readonly onChangeTargetRevision: (next: TargetRevisionSelection) => void;
  readonly remoteStatus: RemoteStatusResponse | null;
  readonly syncingRemote?: boolean;
  readonly onSyncRemote?: () => void;
  readonly nodes: readonly RunnerNodeRecord[];
  readonly environments?: readonly EnvironmentRecord[];
  readonly selectedEnvironmentId?: string;
  readonly onSelectEnvironment?: (envId: string) => void;
  readonly checkouts?: readonly ProvisionerCheckoutInfo[];
  readonly provisionMode?: "reuse_or_build" | "rebuild";
  readonly onSelectProvisionMode?: (mode: "reuse_or_build" | "rebuild") => void;
}

const NOOP_SELECT_CAMPAIGN = (_campaignId: string | null): void => {};

function qualificationLabel(status: ScenarioVersionRecord["qualification_status"]): string {
  switch (status) {
    case "qualified":
      return "Zakwalifikowana";
    case "pending_verification":
      return "Do weryfikacji";
    case "rejected":
      return "Odrzucona";
    default:
      return "Szkic";
  }
}

function formatCompactRevisionLabel(
  rev: TargetRevisionSelection,
  remoteStatus: RemoteStatusResponse | null,
): string {
  if (rev.kind === "latest_remote_master") {
    const sha = remoteStatus?.master?.commit_sha?.slice(0, 7);
    return sha ? `origin/master@${sha}` : "origin/master";
  }
  if (rev.kind === "branch") {
    return rev.refName || "master";
  }
  if (rev.kind === "commit_sha") {
    return rev.commitSha ? `SHA ${rev.commitSha.slice(0, 8)}` : "SHA (brak)";
  }
  return rev.checkoutId ? `Worktree: ${rev.checkoutId}` : "Worktree";
}

function summarizeAssertion(a: ScenarioAssertion): string {
  switch (a.kind) {
    case "ui.visible":
      return `${"test_id" in a.locator ? `test_id=${a.locator.test_id}` : `role=${a.locator.role}`} → widoczny: ${String(a.expected)}`;
    case "ui.text":
      return `${"test_id" in a.locator ? `test_id=${a.locator.test_id}` : `role=${a.locator.role}`} → tekst: "${a.expected}"`;
    case "ui.value":
      return `${"test_id" in a.locator ? `test_id=${a.locator.test_id}` : `role=${a.locator.role}`} → wartość: ${String(a.expected)}`;
    case "solver.completed":
      return `Wymagane potwierdzenie wykonania solvera${a.expected_profile ? ` (${a.expected_profile})` : ""}`;
    case "numeric.close":
      return `${a.actual.artifact}:${a.actual.field} vs ${a.reference.field} [${a.unit}] (atol=${a.atol}, rtol=${a.rtol})`;
    case "parity.close":
      return `${a.actual.artifact}:${a.actual.field} vs ${a.baseline.source}:${a.baseline.field} [${a.unit}] (atol=${a.atol}, rtol=${a.rtol})`;
    case "series.close":
      return `${a.metric} vs ${a.baseline_source} [${a.unit}] (rel_L2<=${a.max_rel_l2}, Linf<=${a.max_linf})`;
    case "field3d.close":
      return `3D ${a.quantity} vs ${a.baseline_source} (invariance=${a.invariance})`;
    case "convergence.order":
      return `${a.metric}: p >= ${a.min_order_p}${a.min_r2 !== undefined ? `, R² >= ${a.min_r2}` : ""}`;
    case "spectrum.peaks":
      return `${a.artifact}: Δf <= ${a.max_freq_err_ghz} GHz`;
    case "hysteresis.metrics":
      return `${a.artifact}: metryki pętli histerezy`;
    case "stochastic.ensemble":
      return `${a.artifact}: zespół termiczny (CL=${a.confidence_level})`;
    case "perf.regression":
      return `Budżet wydajności (krok<=${a.ms_per_step_max_ratio ?? "—"}x, VRAM<=${a.vram_max_ratio ?? "—"}x)`;
  }
}

export function ScenarioCard(props: ScenarioCardProps) {
  const { scenario } = props;
  const version: ScenarioVersionRecord =
    scenario.versions.find((v) => v.version_id === props.selectedVersionId) ??
    scenario.latest_version;
  const [copiedYaml, setCopiedYaml] = useState(false);
  const [oracleRefresh, setOracleRefresh] = useState<{ versionId: string; sequence: number } | null>(null);
  const [showDiff, setShowDiff] = useState(false);
  const [diff, setDiff] = useState<ScenarioVersionDiffRecord | null>(null);
  const [criteriaApproved, setCriteriaApproved] = useState(false);
  const [deleteConfirmOpen, setDeleteConfirmOpen] = useState(false);
  const [liveScriptDraft, setLiveScriptDraft] = useState<StudyLiveScriptDraft | null>(null);

  useEffect(() => {
    setLiveScriptDraft(null);
    props.onLiveDraftChange?.(null);
  }, [scenario.scenario_id, version.version_id]);

  useEffect(() => {
    setDiff(null);
    setCriteriaApproved(false);
    if (!showDiff) return;
    let cancelled = false;
    void testlabApi
      .getVersionDiff(version.version_id)
      .then((res) => {
        if (!cancelled) setDiff(res);
      })
      .catch(() => {
        if (!cancelled) setDiff(null);
      });
    return () => {
      cancelled = true;
    };
  }, [showDiff, version.version_id]);

  const isPhysical = isPhysicalSolverStudy(scenario);
  const effectiveSubTab: ScenarioCardSubTab = isPhysical
    ? props.activeSubTab === "definition" ||
      props.activeSubTab === "variants" ||
      props.activeSubTab === "dag" ||
      props.activeSubTab === "results" ||
      props.activeSubTab === "history"
      ? props.activeSubTab
      : props.activeSubTab === "assertions" || props.activeSubTab === "yaml"
        ? "definition"
        : "definition"
    : props.activeSubTab === "dag" ||
        props.activeSubTab === "results" ||
        props.activeSubTab === "variants"
      ? "overview"
      : props.activeSubTab;

  const isActiveVersion = scenario.active_version_id === version.version_id;
  const hasMx3InStudy =
    version.source_kind === "mx3" ||
    (version.package_files ?? []).includes("reference.mx3") ||
    (liveScriptDraft?.versionId === version.version_id &&
      Boolean(liveScriptDraft.mx3Source && liveScriptDraft.mx3Source.trim().length > 0));
  const hasExecutablePackage = (version.package_files ?? []).includes(version.entrypoint);
  const canRollback =
    scenario.active_version_id !== null &&
    scenario.versions.some(
      (v) =>
        v.version_id !== scenario.active_version_id && v.qualification_status === "qualified",
    );

  const shaBlocked =
    props.targetRevision.kind === "commit_sha" &&
    !isValidCommitSha(props.targetRevision.commitSha);

  const showLaneSelector =
    scenario.mode === "solver_headless" &&
    (version.execution_adapter === "fullmag_solver" ||
      version.evidence_tier === "runtime_solver" ||
      Boolean(version.requested_lane));

  const activeBranchLabel =
    props.targetRevision.kind === "branch"
      ? props.targetRevision.refName || "master"
      : "origin/master";

  const activeFocus: StudyNodeFocus =
    props.studyFocus ?? defaultStudyFocusForSubTab(effectiveSubTab, isPhysical, hasMx3InStudy);

  const handleSelectFocus = (nextFocus: StudyNodeFocus) => {
    if (props.onSelectStudyFocus) {
      props.onSelectStudyFocus(nextFocus);
    } else if (nextFocus.kind === "variants") {
      props.onSelectSubTab("variants");
    } else if (nextFocus.kind === "dag") {
      props.onSelectSubTab("dag");
    } else if (nextFocus.kind === "results") {
      props.onSelectSubTab("results");
    } else if (nextFocus.kind === "history") {
      props.onSelectSubTab("history");
    } else {
      props.onSelectSubTab("definition");
    }
  };

  const handleDraftChange = (draft: StudyLiveScriptDraft | null) => {
    setLiveScriptDraft(draft);
    props.onLiveDraftChange?.(draft);
  };

  const handleCopyYaml = async () => {
    try {
      await navigator.clipboard.writeText(version.manifest_yaml);
      setCopiedYaml(true);
      setTimeout(() => setCopiedYaml(false), 1800);
    } catch {
      // Clipboard API may be unavailable in non-secure contexts.
    }
  };

  const definitionSectionMode = isPhysical
    ? studyFocusToDefinitionSection(activeFocus)
    : "all";

  return (
    <div
      className="tl-study-stage"
      data-testid="scenario-card"
      data-scenario-id={scenario.scenario_id}
    >
      {isPhysical ? (
        /* Sleek Single-Band Study Studio Header (TargetRevisionBar lives in Right Inspector!) */
        <div className="tl-studio-header" data-testid="physical-study-header">
          <div className="tl-studio-header__row">
            <div className="tl-studio-header__identity">
              <span className="tl-pill tl-pill--solver tl-pill--mono">
                {hasMx3InStudy ? "MuMax3 (.mx3)" : "Python Fullmag"}
              </span>
              <h2 className="tl-studio-header__title" title={version.manifest.title}>
                {version.manifest.title}
              </h2>
              <select
                className="tl-select tl-input--mono tl-studio-header__ver"
                aria-label="Wybierz wersję badania"
                data-testid="scenario-card-version"
                value={version.version_id}
                onChange={(e) => props.onSelectVersion(e.target.value)}
              >
                {scenario.versions.map((v) => (
                  <option key={v.version_id} value={v.version_id}>
                    v{v.version_number}
                    {scenario.active_version_id === v.version_id ? " · Aktywna" : ""}
                  </option>
                ))}
              </select>
              <span
                className={`tl-pill ${
                  version.qualification_status === "qualified"
                    ? "tl-pill--ok"
                    : version.qualification_status === "rejected"
                      ? "tl-pill--danger"
                      : version.qualification_status === "pending_verification"
                        ? "tl-pill--warn"
                        : ""
                }`}
                data-testid="scenario-qualification-badge"
              >
                {qualificationLabel(version.qualification_status)}
              </span>
              {isActiveVersion ? (
                <span className="tl-pill tl-pill--ok" data-testid="scenario-active-badge">
                  Aktywna
                </span>
              ) : null}
            </div>

            <div className="tl-studio-header__actions">
              <button
                type="button"
                className="tl-revision-chip"
                title="Zmień cel rewizji (origin/master, gałąź, SHA lub worktree) w Prawym Inspektorze"
                onClick={() => props.onOpenRevisionInspector?.()}
                data-testid="study-header-revision-chip"
              >
                <GitCommitHorizontal size={12} aria-hidden="true" />
                <span className="tl-mono">
                  {formatCompactRevisionLabel(props.targetRevision, props.remoteStatus)}
                </span>
                {props.targetRevision.forceRerun ? (
                  <span className="tl-pill tl-pill--warn" style={{ height: 16, fontSize: 9.5 }}>
                    bez cache
                  </span>
                ) : null}
              </button>

              <button
                type="button"
                className="fm-button fm-button--ghost"
                style={{ minHeight: 26, paddingInline: 8, fontSize: 11.5 }}
                onClick={() => setShowDiff((prev) => !prev)}
                data-testid="card-toggle-diff-btn"
              >
                <FileDiff size={12} aria-hidden="true" />
                <span>{showDiff ? "Ukryj Diff" : "Diff"}</span>
              </button>
              <button
                type="button"
                className="fm-button fm-button--ghost"
                style={{ minHeight: 26, paddingInline: 8, fontSize: 11.5 }}
                onClick={props.onOpenYamlTab}
              >
                <FileCode2 size={12} aria-hidden="true" />
                <span>YAML</span>
              </button>
              {props.onActivateVersion &&
              version.qualification_status === "qualified" &&
              !isActiveVersion ? (
                <button
                  type="button"
                  className="fm-button fm-button--primary"
                  style={{ minHeight: 26, paddingInline: 10, fontSize: 11.5 }}
                  disabled={props.queueing}
                  onClick={() => props.onActivateVersion?.(version.version_id, criteriaApproved)}
                  data-testid="card-activate-version-btn"
                >
                  <CheckCircle2 size={12} aria-hidden="true" />
                  <span>Aktywuj</span>
                </button>
              ) : null}
              {props.onRollbackVersion && canRollback ? (
                <button
                  type="button"
                  className="fm-button fm-button--ghost"
                  style={{ minHeight: 26, paddingInline: 8, fontSize: 11.5 }}
                  disabled={props.queueing}
                  onClick={() => props.onRollbackVersion?.()}
                  data-testid="card-rollback-version-btn"
                >
                  <RotateCcw size={12} aria-hidden="true" />
                  <span>Cofnij</span>
                </button>
              ) : null}
              {props.onDeleteScenario ? (
                <button
                  type="button"
                  className="fm-button fm-button--ghost"
                  style={{ minHeight: 26, paddingInline: 8, fontSize: 11.5, color: "var(--fm-danger-text, #ef4444)" }}
                  disabled={props.queueing}
                  title="Usuń badanie i jego historię uruchomień"
                  data-testid="card-delete-scenario-btn"
                  onClick={() => setDeleteConfirmOpen(true)}
                >
                  <Trash2 size={12} aria-hidden="true" />
                  <span>Usuń</span>
                </button>
              ) : null}
            </div>
          </div>

          {scenario.freshness &&
          (scenario.freshness.status === "needs_rerun" ||
            scenario.freshness.status === "stale_unrelated") ? (
            <div style={{ marginTop: 6 }}>
              <FreshnessBadge
                freshness={scenario.freshness}
                variant="banner"
                busy={props.queueing}
                onRerunCurrentHead={() => handleSelectFocus({ kind: "variants" })}
              />
            </div>
          ) : null}

          {/* Slim Study Quick-Strip (synchronized with Left Study Tree; smooth scroll fade on narrow containers) */}
          <div
            className="tl-subtabs-bar tl-subtabs-bar--slim"
            role="tablist"
            aria-label="Sekcje robocze badania"
          >
            <button
              type="button"
              role="tab"
              className="tl-center-tab"
              aria-selected={
                effectiveSubTab === "definition" && definitionSectionMode === "scripts"
              }
              onClick={() =>
                handleSelectFocus(hasMx3InStudy ? { kind: "source_mx3" } : { kind: "script_base" })
              }
              data-testid="scenario-subtab-definition"
            >
              <FileCode2 size={13} aria-hidden="true" />
              <span>Skrypty</span>
            </button>
            {hasMx3InStudy ? (
              <button
                type="button"
                role="tab"
                className="tl-center-tab"
                aria-selected={
                  effectiveSubTab === "definition" && definitionSectionMode === "oracle"
                }
                onClick={() => handleSelectFocus({ kind: "oracle" })}
                data-testid="scenario-subtab-oracle"
              >
                <FlaskConical size={13} aria-hidden="true" />
                <span>MuMax3</span>
              </button>
            ) : null}
            <button
              type="button"
              role="tab"
              className="tl-center-tab"
              aria-selected={
                effectiveSubTab === "definition" && definitionSectionMode === "criteria"
              }
              onClick={() => handleSelectFocus({ kind: "criteria" })}
              data-testid="scenario-subtab-criteria"
            >
              <ListChecks size={13} aria-hidden="true" />
              <span>
                Kryteria (
                {liveScriptDraft?.versionId === version.version_id
                  ? liveScriptDraft.assertionRows.length
                  : version.manifest.assertions.length}
                )
              </span>
            </button>
            <button
              type="button"
              role="tab"
              className="tl-center-tab"
              aria-selected={effectiveSubTab === "variants"}
              onClick={() => handleSelectFocus({ kind: "variants" })}
              data-testid="scenario-subtab-variants"
            >
              <SlidersHorizontal size={13} aria-hidden="true" />
              <span>Warianty</span>
            </button>
            <button
              type="button"
              role="tab"
              className="tl-center-tab"
              aria-selected={effectiveSubTab === "dag"}
              onClick={() => handleSelectFocus({ kind: "dag", nodeId: null })}
              data-testid="scenario-subtab-dag"
            >
              <Network size={13} aria-hidden="true" />
              <span>Graf</span>
            </button>
            <button
              type="button"
              role="tab"
              className="tl-center-tab"
              aria-selected={effectiveSubTab === "results"}
              onClick={() => handleSelectFocus({ kind: "results", subView: "trajectories" })}
              data-testid="scenario-subtab-results"
            >
              <Activity size={13} aria-hidden="true" />
              <span>Wyniki</span>
            </button>
            <button
              type="button"
              role="tab"
              className="tl-center-tab"
              aria-selected={effectiveSubTab === "history"}
              onClick={() => handleSelectFocus({ kind: "history" })}
              data-testid="scenario-subtab-history"
            >
              <GitBranch size={13} aria-hidden="true" />
              <span>Historia</span>
            </button>
          </div>
        </div>
      ) : (
        <div className="tl-surface-card">
          <div className="tl-surface-card__header">
            <div style={{ minWidth: 0 }}>
              <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
                <span
                  className={`tl-pill ${
                    scenario.mode === "solver_headless" ? "tl-pill--solver" : "tl-pill--ui"
                  }`}
                >
                  {testLevelLabel(version.test_level ?? scenario.test_level)}
                </span>
                <span className="tl-pill">
                  {productAreaLabel(version.product_area ?? scenario.product_area)}
                </span>
                {(version.purposes ?? scenario.purposes ?? []).map((p) => (
                  <span key={p} className="tl-pill">
                    {purposeLabel(p)}
                  </span>
                ))}
                {version.requested_lane ? (
                  <span className="tl-pill tl-pill--solver tl-pill--mono">
                    {laneLabel(version.requested_lane)}
                  </span>
                ) : null}
                <span className="tl-pill tl-pill--mono" data-testid="scenario-card-version">
                  {version.version_id}
                </span>
                <span
                  className={`tl-pill ${
                    version.qualification_status === "qualified"
                      ? "tl-pill--ok"
                      : version.qualification_status === "rejected"
                        ? "tl-pill--danger"
                        : version.qualification_status === "pending_verification"
                          ? "tl-pill--warn"
                          : ""
                  }`}
                  data-testid="scenario-qualification-badge"
                >
                  {qualificationLabel(version.qualification_status)}
                </span>
                {isActiveVersion ? (
                  <span className="tl-pill tl-pill--ok" data-testid="scenario-active-badge">
                    Aktywna
                  </span>
                ) : null}
              </div>

              <h2 className="tl-surface-card__title" style={{ marginTop: 8 }}>
                {version.manifest.title}
              </h2>
              <p className="tl-surface-card__subtitle">{version.goal}</p>
            </div>

            <FreshnessBadge
              freshness={scenario.freshness}
              variant="banner"
              busy={props.queueing}
              onRerunCurrentHead={() => props.onRunCurrentBranch(version.version_id)}
            />

            <div className="tl-card-toolbar">
              <TargetRevisionBar
                value={props.targetRevision}
                onChange={props.onChangeTargetRevision}
                remoteStatus={props.remoteStatus}
                syncingRemote={props.syncingRemote}
                onSyncRemote={props.onSyncRemote}
                nodes={props.nodes}
                checkouts={props.checkouts ?? []}
                environments={props.environments}
                selectedEnvironmentId={props.selectedEnvironmentId}
                onSelectEnvironment={props.onSelectEnvironment}
                filterMode={scenario.mode}
                showLaneSelector={showLaneSelector}
                provisionMode={props.provisionMode}
                onSelectProvisionMode={props.onSelectProvisionMode}
              />

              <div className="tl-card-actions-row">
                <button
                  type="button"
                  className="fm-button fm-button--primary"
                  style={{ paddingInline: 14 }}
                  disabled={props.queueing || shaBlocked}
                  onClick={() => props.onEnqueueRun(version.version_id)}
                  data-testid="card-enqueue-run-btn"
                >
                  <Play size={14} aria-hidden="true" />
                  <span>{props.queueing ? "Kolejkowanie…" : "Uruchom test (RUN)"}</span>
                </button>
                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  style={{ paddingInline: 12 }}
                  onClick={props.onEditAsNewVersion}
                  data-testid="card-new-version-btn"
                >
                  <FilePlus2 size={14} aria-hidden="true" />
                  <span>Nowa wersja</span>
                </button>
                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  style={{ paddingInline: 10, fontSize: 12 }}
                  onClick={() => setShowDiff((prev) => !prev)}
                  data-testid="card-toggle-diff-btn"
                >
                  <FileDiff size={13} aria-hidden="true" />
                  <span>{showDiff ? "Ukryj Diff" : "Diff wersji"}</span>
                </button>
                {props.onVerifyVersion && hasExecutablePackage ? (
                  <button
                    type="button"
                    className="fm-button fm-button--secondary"
                    style={{ paddingInline: 10, fontSize: 12 }}
                    disabled={props.queueing}
                    onClick={() => props.onVerifyVersion?.(version.version_id)}
                    data-testid="card-verify-version-btn"
                  >
                    <ShieldCheck size={13} aria-hidden="true" />
                    <span>Kwalifikuj (3×)</span>
                  </button>
                ) : null}
                {props.onActivateVersion &&
                version.qualification_status === "qualified" &&
                !isActiveVersion ? (
                  <button
                    type="button"
                    className="fm-button fm-button--primary"
                    style={{ paddingInline: 12, fontSize: 12 }}
                    disabled={props.queueing}
                    onClick={() => props.onActivateVersion?.(version.version_id, criteriaApproved)}
                    data-testid="card-activate-version-btn"
                  >
                    <CheckCircle2 size={13} aria-hidden="true" />
                    <span>Aktywuj wersję</span>
                  </button>
                ) : null}
                {props.onRollbackVersion && canRollback ? (
                  <button
                    type="button"
                    className="fm-button fm-button--ghost"
                    style={{ paddingInline: 10, fontSize: 12 }}
                    disabled={props.queueing}
                    onClick={() => props.onRollbackVersion?.()}
                    data-testid="card-rollback-version-btn"
                  >
                    <RotateCcw size={13} aria-hidden="true" />
                    <span>Cofnij</span>
                  </button>
                ) : null}
                {props.onDeleteScenario ? (
                  <button
                    type="button"
                    className="fm-button fm-button--ghost"
                    style={{
                      marginLeft: "auto",
                      paddingInline: 10,
                      color: "var(--fm-danger-text, #ef4444)",
                    }}
                    disabled={props.queueing}
                    title="Usuń scenariusz i jego historię uruchomień"
                    data-testid="card-delete-scenario-btn"
                    onClick={() => setDeleteConfirmOpen(true)}
                  >
                    <Trash2 size={14} aria-hidden="true" />
                    <span>Usuń</span>
                  </button>
                ) : null}
              </div>
            </div>
          </div>

          <div className="tl-subtabs-bar" role="tablist" aria-label="Zakładki karty scenariusza">
            <button
              type="button"
              role="tab"
              className="tl-center-tab"
              aria-selected={effectiveSubTab === "overview"}
              onClick={() => props.onSelectSubTab("overview")}
              data-testid="scenario-subtab-overview"
            >
              <FolderGit2 size={13} aria-hidden="true" />
              <span>Przegląd</span>
            </button>
            <button
              type="button"
              role="tab"
              className="tl-center-tab"
              aria-selected={effectiveSubTab === "history"}
              onClick={() => props.onSelectSubTab("history")}
              data-testid="scenario-subtab-history"
            >
              <History size={13} aria-hidden="true" />
              <span>Historia wyników i regresje</span>
            </button>
            <button
              type="button"
              role="tab"
              className="tl-center-tab"
              aria-selected={effectiveSubTab === "definition"}
              onClick={() => props.onSelectSubTab("definition")}
              data-testid="scenario-subtab-definition"
            >
              <FileCode2 size={13} aria-hidden="true" />
              <span>Skrypty i wzorce</span>
            </button>
            <button
              type="button"
              role="tab"
              className="tl-center-tab"
              aria-selected={effectiveSubTab === "assertions"}
              onClick={() => props.onSelectSubTab("assertions")}
              data-testid="scenario-subtab-assertions"
            >
              <ListChecks size={13} aria-hidden="true" />
              <span>
                Kroki i asercje ({version.manifest.steps.length}/{version.manifest.assertions.length})
              </span>
            </button>
            <button
              type="button"
              role="tab"
              className="tl-center-tab"
              aria-selected={effectiveSubTab === "yaml"}
              onClick={() => props.onSelectSubTab("yaml")}
              data-testid="scenario-subtab-yaml"
            >
              <FileCode2 size={13} aria-hidden="true" />
              <span>Manifest YAML</span>
            </button>
          </div>
        </div>
      )}

      {showDiff && diff ? (
        <div className="tl-surface-card" data-testid="version-diff-panel">
          <div className="tl-surface-card__header" style={{ marginBottom: 8 }}>
            <div>
              <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
                Przegląd różnic: <code>{diff.base_version_id ?? "brak wersji bazowej"}</code> →{" "}
                <code>{diff.target_version_id}</code>
              </h3>
            </div>
            {diff.criteria_changed ? (
              <span className="tl-pill tl-pill--warn">Zmiana kryteriów / tolerancji</span>
            ) : (
              <span className="tl-pill tl-pill--ok">Kryteria bez zmian</span>
            )}
          </div>

          {diff.criteria_changed ? (
            <label
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                fontSize: 12,
                marginBottom: 10,
                padding: "8px 10px",
                borderRadius: 8,
                background: "var(--fm-bg-subtle)",
              }}
            >
              <input
                type="checkbox"
                checked={criteriaApproved}
                onChange={(e) => setCriteriaApproved(e.target.checked)}
                data-testid="diff-criteria-approve-checkbox"
              />
              <span>Zatwierdzam przegląd merytoryczny zmian kryteriów / wzorca przed aktywacją.</span>
            </label>
          ) : null}

          <pre className="tl-code-block" style={{ maxHeight: 240, overflowY: "auto" }}>
            {diff.yaml_diff
              .map((l) => `${l.type === "add" ? "+" : l.type === "remove" ? "-" : " "} ${l.line}`)
              .join("\n")}
          </pre>
        </div>
      ) : null}

      {effectiveSubTab === "variants" && isPhysical ? (
        <StudyVariantsCampaignTab
          scenario={scenario}
          version={version}
          liveDraft={liveScriptDraft}
          targetRevision={props.targetRevision}
          checkouts={props.checkouts ?? []}
          onCampaignLaunched={(campaign) => {
            props.onSelectCampaignId?.(campaign.campaign_id);
            props.onCampaignCreated?.(campaign);
            handleSelectFocus({ kind: "dag", nodeId: null });
          }}
          onVersionCreated={(updated, newVersionId) => {
            handleDraftChange(null);
            props.onScenarioUpdated?.(updated, newVersionId);
          }}
          onOpenDefinition={() =>
            handleSelectFocus(hasMx3InStudy ? { kind: "source_mx3" } : { kind: "script_base" })
          }
        />
      ) : (effectiveSubTab === "dag" || effectiveSubTab === "results") && props.campaignsError ? (
        <div className="tl-surface-card">
          <div className="tl-alert tl-alert--danger" role="alert">{props.campaignsError}</div>
          <button type="button" className="fm-button fm-button--secondary" onClick={props.onRefreshCampaigns}>
            Ponów pobieranie kampanii
          </button>
        </div>
      ) : effectiveSubTab === "dag" ? (
        <SweepDagGraph
          key={version.version_id}
          scenario={scenario}
          version={version}
          selectedCampaignId={props.selectedCampaignId ?? null}
          onSelectCampaignId={props.onSelectCampaignId ?? NOOP_SELECT_CAMPAIGN}
          selectedNodeIdOverride={activeFocus.kind === "dag" ? (activeFocus.nodeId ?? null) : null}
          onSelectNode={(node) => {
            props.onSelectDagNode?.(node);
            if (node && activeFocus.kind === "dag" && activeFocus.nodeId !== node.node_id) {
              props.onSelectStudyFocus?.({ kind: "dag", nodeId: node.node_id });
            }
          }}
          campaigns={props.campaigns}
          loading={props.campaignsLoading}
          onRefresh={props.onRefreshCampaigns}
          targetRevision={props.targetRevision}
          checkouts={props.checkouts ?? []}
          onOpenRun={props.onOpenRun}
          onConfigureCampaign={() => handleSelectFocus({ kind: "variants" })}
          onOpenDefinition={() =>
            handleSelectFocus(hasMx3InStudy ? { kind: "source_mx3" } : { kind: "script_base" })
          }
        />
      ) : effectiveSubTab === "results" && !props.selectedCampaignId ? (
        <div className="tl-surface-card" role="status">
          {props.campaignsLoading ? "Ładowanie kampanii…" : (
            <>
              <p>Wersja v{version.version_number} nie ma kampanii. Pojedyncze próby znajdziesz w historii.</p>
              <button type="button" className="fm-button fm-button--secondary" onClick={props.onRefreshCampaigns}>
                Odśwież kampanie
              </button>
            </>
          )}
        </div>
      ) : effectiveSubTab === "results" && props.selectedCampaignId ? (
        <ConvergenceChartsView
          key={props.selectedCampaignId}
          scenarioId={scenario.scenario_id}
          campaignId={props.selectedCampaignId}
          initialSubView={activeFocus.kind === "results" ? activeFocus.subView : undefined}
          onSubViewChange={(next) => props.onSelectStudyFocus?.({ kind: "results", subView: next })}
          refreshNonce={(props.campaignRefreshNonce ?? 0) + (props.historyRefreshNonce ?? 0)}
        />
      ) : effectiveSubTab === "definition" ? (
        <StudyDefinitionTab
          key={version.version_id}
          oracleRefresh={oracleRefresh?.versionId === version.version_id ? oracleRefresh.sequence : 0}
          onOracleCalibrationStarted={(versionId) =>
            setOracleRefresh((previous) => ({
              versionId,
              sequence: (previous?.sequence ?? 0) + 1,
            }))
          }
          scenario={scenario}
          version={version}
          recentRuns={props.recentRuns ?? []}
          liveDraft={isPhysical ? liveScriptDraft : null}
          studyFocus={isPhysical ? activeFocus : undefined}
          sectionMode={definitionSectionMode}
          onSelectStudyFocus={isPhysical ? handleSelectFocus : undefined}
          onOracleStatusChange={props.onOracleStatusChange}
          onDraftScriptsChange={isPhysical ? handleDraftChange : undefined}
          onProceedToVariants={isPhysical ? () => handleSelectFocus({ kind: "variants" }) : undefined}
          onVersionCreated={(updated, newVersionId) => {
            handleDraftChange(null);
            props.onScenarioUpdated?.(updated, newVersionId);
          }}
        />
      ) : effectiveSubTab === "history" ? (
        <>
          {isPhysical ? (
            <CheckoutHistoryTab
              key={scenario.scenario_id}
              scenarioId={scenario.scenario_id}
              refreshNonce={(props.campaignRefreshNonce ?? 0) + (props.historyRefreshNonce ?? 0)}
              onOpenRun={props.onOpenRun}
              onRerunCampaignOnCommit={(sha) => {
                if (props.onRerunCampaignOnCommit) {
                  props.onRerunCampaignOnCommit(sha);
                } else {
                  props.onRepeatCommit(sha, version.version_id);
                }
              }}
            />
          ) : null}
          <ScenarioHistoryTab
            scenarioId={scenario.scenario_id}
            activeBranchLabel={activeBranchLabel}
            refreshNonce={props.historyRefreshNonce}
            busy={props.queueing}
            onOpenRun={props.onOpenRun}
            onRepeatCommit={props.onRepeatCommit}
            onRunCurrentBranch={() => props.onRunCurrentBranch(version.version_id)}
          />
        </>
      ) : effectiveSubTab === "assertions" ? (
        <>
          <div className="tl-surface-card">
            <h3 style={{ margin: "0 0 10px", fontSize: 14, fontWeight: 600 }}>
              Kroki procedury ({version.manifest.steps.length})
            </h3>
            <table className="tl-table">
              <thead>
                <tr>
                  <th scope="col" style={{ width: 96 }}>step_id</th>
                  <th scope="col">Działanie</th>
                </tr>
              </thead>
              <tbody>
                {version.manifest.steps.map((step) => (
                  <tr key={step.step_id}>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontWeight: 600 }}>
                      {step.step_id}
                    </td>
                    <td>{step.action}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>

          <div className="tl-surface-card">
            <h3 style={{ margin: "0 0 10px", fontSize: 14, fontWeight: 600 }}>
              Oczekiwane wyniki / Asercje ({version.manifest.assertions.length})
            </h3>
            <table className="tl-table">
              <thead>
                <tr>
                  <th scope="col" style={{ width: 90 }}>assertion_id</th>
                  <th scope="col" style={{ width: 80 }}>step_id</th>
                  <th scope="col" style={{ width: 150 }}>Rodzaj</th>
                  <th scope="col">Kryterium</th>
                </tr>
              </thead>
              <tbody>
                {version.manifest.assertions.map((assertion) => (
                  <tr key={assertion.assertion_id}>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontWeight: 600 }}>
                      {assertion.assertion_id}
                    </td>
                    <td style={{ fontFamily: "var(--fm-font-mono)" }}>{assertion.step_id}</td>
                    <td>
                      <span className="tl-pill tl-pill--mono">{assertion.kind}</span>
                    </td>
                    <td>{summarizeAssertion(assertion)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </>
      ) : effectiveSubTab === "yaml" ? (
        <div className="tl-surface-card">
          <div className="tl-surface-card__header" style={{ marginBottom: 8 }}>
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <FileCode2 size={15} aria-hidden="true" />
              <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
                Manifest <code>{version.layout.manifest_path}</code>
              </h3>
            </div>
            <div style={{ display: "flex", gap: 8 }}>
              <button
                type="button"
                className="fm-button fm-button--secondary"
                style={{ paddingInline: 10 }}
                onClick={handleCopyYaml}
              >
                {copiedYaml ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}
                <span>{copiedYaml ? "Skopiowano" : "Kopiuj YAML"}</span>
              </button>
              <button
                type="button"
                className="fm-button fm-button--ghost"
                style={{ paddingInline: 10 }}
                onClick={props.onOpenYamlTab}
              >
                Pełny podgląd YAML
              </button>
            </div>
          </div>
          <pre className="tl-code-block">{version.manifest_yaml}</pre>
        </div>
      ) : (
        <>
          <div className="tl-surface-card">
            <div className="tl-card-meta-grid" style={{ marginTop: 0 }}>
              <div className="tl-fact-tile">
                <span className="tl-fact-tile__label">Wersja scenariusza</span>
                <select
                  className="tl-select tl-input--mono"
                  style={{ marginTop: 4, height: 28, fontSize: 12 }}
                  aria-label="Wybierz wersję scenariusza"
                  title={version.version_id}
                  value={version.version_id}
                  onChange={(e) => props.onSelectVersion(e.target.value)}
                >
                  {scenario.versions.map((v) => (
                    <option key={v.version_id} value={v.version_id}>
                      {v.version_id} ({v.qualification_status}
                      {scenario.active_version_id === v.version_id ? " · AKTYWNA" : ""})
                    </option>
                  ))}
                </select>
              </div>

              <div className="tl-fact-tile">
                <span className="tl-fact-tile__label">Poziom dowodu i adapter</span>
                <span className="tl-fact-tile__value" title={evidenceTierLabel(version.evidence_tier)}>
                  {evidenceTierLabel(version.evidence_tier)}
                </span>
                <span style={{ fontSize: 10, fontFamily: "var(--fm-font-mono)", color: "var(--fm-text-muted)" }}>
                  adapter: {version.execution_adapter}
                  {version.repo_suite_key ? ` · ${version.repo_suite_key}` : ""}
                </span>
              </div>

              <div className="tl-fact-tile">
                <span className="tl-fact-tile__label">
                  <FolderGit2 size={11} style={{ verticalAlign: "-1px", marginRight: 4 }} aria-hidden="true" />
                  Katalog testu (Git · testlab/v1)
                </span>
                <span
                  className="tl-fact-tile__value"
                  style={{ fontFamily: "var(--fm-font-mono)" }}
                  title={`${version.layout.manifest_path} + ${version.layout.entrypoint_path}`}
                >
                  {version.layout.directory}
                </span>
              </div>

              <div className="tl-fact-tile">
                <span className="tl-fact-tile__label">Autor i skrót pakietu SHA-256</span>
                <span className="tl-fact-tile__value" style={{ fontFamily: "var(--fm-font-mono)" }}>
                  {version.created_by} · {version.package_sha256.slice(0, 16)}…
                </span>
              </div>
            </div>

            {version.watch_paths && version.watch_paths.length > 0 ? (
              <div className="tl-watch-paths-box">
                <span className="tl-fact-tile__label">
                  Monitorowane ścieżki kodu (wykrywanie zmian wymagających powtórzenia):
                </span>
                <div className="tl-freshness-files__list" style={{ marginTop: 4 }}>
                  {version.watch_paths.map((wp) => (
                    <code key={wp} className="tl-pill tl-pill--mono">
                      {wp}
                    </code>
                  ))}
                </div>
              </div>
            ) : null}
          </div>

          <ScenarioHistoryTab
            scenarioId={scenario.scenario_id}
            activeBranchLabel={activeBranchLabel}
            refreshNonce={props.historyRefreshNonce}
            busy={props.queueing}
            onOpenRun={props.onOpenRun}
            onRepeatCommit={props.onRepeatCommit}
            onRunCurrentBranch={() => props.onRunCurrentBranch(version.version_id)}
          />
        </>
      )}

      <ConfirmDialog
        open={deleteConfirmOpen}
        title={`Usunąć scenariusz „${scenario.scenario_id}”?`}
        message={`Ta operacja trwale usunie scenariusz '${scenario.scenario_id}' wraz ze wszystkimi jego wersjami i historią uruchomień z bazy SQLite.`}
        confirmLabel="Usuń scenariusz"
        cancelLabel="Anuluj"
        destructive
        onConfirm={() => {
          setDeleteConfirmOpen(false);
          props.onDeleteScenario?.(scenario.scenario_id);
        }}
        onCancel={() => setDeleteConfirmOpen(false)}
      />
    </div>
  );
}
