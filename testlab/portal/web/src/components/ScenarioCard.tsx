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
  Ellipsis,
  ChevronDown,
  type LucideIcon,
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
import { lazy, Suspense, useEffect, useId, useRef, useState } from "react";

import type {
  CampaignDagNodeRecord,
  ComparisonCampaignRecord,
  EnvironmentRecord,
  NodeBuildInventorySnapshot,
  ProvisionerCheckoutInfo,
  ProvisionSlotRecord,
  RunnerNodeRecord,
  ScenarioAssertion,
  ScenarioDetailRecord,
  ScenarioVersionDiffRecord,
  ScenarioVersionRecord,
} from "@testlab/contracts";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { useToolbarRovingFocus } from "../hooks/useToolbarRovingFocus";
import { testlabApi, type RemoteStatusResponse } from "../api/client";
import type { StudyLiveScriptDraft } from "../model/studyDefinitionDraft";
import {
  defaultStudyFocusForSubTab,
  studyFocusToDefinitionSection,
  type StudyNodeFocus,
} from "../model/studyStudioModel";
import {
  evidenceTierLabel,
  formatCompactRevisionLabel,
  qualificationLabel,
  targetRevisionIssue,
  laneLabel,
  productAreaLabel,
  purposeLabel,
  testLevelLabel,
  type TargetRevisionSelection,
} from "../model/v2Helpers";
import { isPhysicalSolverStudy } from "../model/v3Helpers";
import { evaluateBuildReadiness, resolveTargetCommitSha } from "../model/buildReadiness";
import { BuildReadinessPill } from "./BuildReadinessPill";
import { ConfirmDialog } from "./ConfirmDialog";
import type { StudyRuns } from "./StudyRunPages";
import { FreshnessBadge } from "./FreshnessBadge";
import { TargetRevisionBar } from "./TargetRevisionBar";

const CheckoutHistoryTab = lazy(() => import("./CheckoutHistoryTab").then(m => ({ default: m.CheckoutHistoryTab })));
const ScenarioHistoryTab = lazy(() => import("./ScenarioHistoryTab").then(m => ({ default: m.ScenarioHistoryTab })));
const ConvergenceChartsView = lazy(() => import("./ConvergenceChartsView").then(m => ({ default: m.ConvergenceChartsView })));
const StudyDefinitionTab = lazy(() => import("./StudyDefinitionTab").then(m => ({ default: m.StudyDefinitionTab })));
const UiStageStudioTab = lazy(() => import("./UiStageStudioTab").then(m => ({ default: m.UiStageStudioTab })));
const StudyVariantsCampaignTab = lazy(() => import("./StudyVariantsCampaignTab").then(m => ({ default: m.StudyVariantsCampaignTab })));
const SweepDagGraph = lazy(() => import("./SweepDagGraph").then(m => ({ default: m.SweepDagGraph })));
const FullmagCodeEditor = lazy(() => import("./FullmagCodeEditor").then(m => ({ default: m.FullmagCodeEditor })));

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
  readonly onRepeatRun: (runId: string) => void;
  readonly onRunCurrentBranch: (versionId: string) => void;
  readonly onOpenRun: (labRunId: string) => void;
  readonly onVerifyVersion?: (versionId: string) => void;
  readonly onActivateVersion?: (versionId: string, criteriaApproved: boolean) => void;
  readonly onRollbackVersion?: () => void;
  readonly onDeleteScenario?: (scenarioId: string) => void;
  readonly onOpenYamlTab: () => void;
  readonly onOpenRevisionInspector?: () => void;
  readonly onDirtyChange: (dirty: boolean) => void;
  readonly onBusyChange: (busy: boolean) => void;
  readonly onPlanDirtyChange: (dirty: boolean) => void;
  readonly onPlanBusyChange: (busy: boolean) => void;
  readonly planDirty: boolean;
  readonly planBusy: boolean;
  readonly definitionBusy: boolean;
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
  readonly studyRuns: StudyRuns;
  readonly selectedCampaignId?: string | null;
  readonly onSelectCampaignId?: (campaignId: string | null) => void;
  readonly onCampaignCreated?: (campaign: ComparisonCampaignRecord) => void;
  readonly onScenarioUpdated?: (updated: ScenarioDetailRecord, newVersionId: string) => void;
  readonly onRerunCampaignOnCommit: (commitSha: string) => void;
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
  readonly provisionSlots?: readonly ProvisionSlotRecord[];
  readonly buildInventories?: readonly NodeBuildInventorySnapshot[];
  readonly provisionMode?: "reuse_or_build" | "rebuild";
  readonly onSelectProvisionMode?: (mode: "reuse_or_build" | "rebuild") => void;
}

const NOOP_SELECT_CAMPAIGN = (_campaignId: string | null): void => {};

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
      return `${a.actual.artifact}:${a.actual.field} vs ${a.expected_value ?? a.reference.field} [${a.unit}] (atol=${a.atol}, rtol=${a.rtol})`;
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
  const readOnly = usePortalReadOnly();
  const { scenario } = props;
  const version: ScenarioVersionRecord =
    scenario.versions.find((v) => v.version_id === props.selectedVersionId) ??
    scenario.latest_version;
  const [copiedYaml, setCopiedYaml] = useState(false);
  const [oracleRefresh, setOracleRefresh] = useState<{ versionId: string; sequence: number } | null>(null);
  const [diffAttempt, setDiffAttempt] = useState(0);
  const [diffError, setDiffError] = useState<string | null>(null);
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
    setDiffError(null);
    setCriteriaApproved(false);
    if (!showDiff) return;
    let cancelled = false;
    void testlabApi
      .getVersionDiff(version.version_id)
      .then((res) => {
        if (!cancelled) setDiff(res);
      })
      .catch(error => {
        if (!cancelled) setDiffError("Nie udało się porównać wersji. " + (error instanceof Error ? error.message : ""));
      });
    return () => {
      cancelled = true;
    };
  }, [showDiff, version.version_id, diffAttempt]);

  const isPhysical = isPhysicalSolverStudy(scenario);
  const effectiveSubTab = props.activeSubTab;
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

  const targetIssue = targetRevisionIssue(props.targetRevision, props.checkouts ?? []);
  const targetLabel = formatCompactRevisionLabel(props.targetRevision, props.remoteStatus?.master?.commit_sha);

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
      setCopyError(false);
      setCopiedYaml(true);
      setTimeout(() => setCopiedYaml(false), 1800);
    } catch {
      setCopyError(true);
    }
  };

  const definitionSectionMode = isPhysical
    ? studyFocusToDefinitionSection(activeFocus)
    : "all";

  type Tab = { key: ScenarioCardSubTab | "criteria" | "oracle"; label: string; icon: LucideIcon; focus?: StudyNodeFocus };
  const criteriaDraft = liveScriptDraft?.versionId === version.version_id && liveScriptDraft.assertionsDirty
    ? liveScriptDraft.assertionRows : null;
  const criterionCount = criteriaDraft?.length ?? version.manifest.assertions.length;
  const tabs: Tab[] = isPhysical ? [
    { key: "definition", label: "Skrypty", icon: FileCode2 },
    ...(hasMx3InStudy ? [{ key: "oracle", label: "Wzorzec", icon: FlaskConical, focus: { kind: "oracle" } } as const] : []),
    { key: "criteria", label: `Kryteria (${criterionCount})`, icon: ListChecks, focus: { kind: "criteria" } },
    { key: "variants", label: "Warianty", icon: SlidersHorizontal },
    { key: "dag", label: "Graf", icon: Network },
    { key: "results", label: "Wyniki", icon: Activity },
    { key: "history", label: "Historia", icon: History },
    { key: "yaml", label: "YAML", icon: FileCode2 },
  ] : [
    { key: "overview", label: "Przegląd", icon: FolderGit2 },
    { key: "definition", label: scenario.mode === "ui" ? "Studio etapów UI" : "Skrypty", icon: FileCode2 },
    { key: "assertions", label: "Kroki i asercje", icon: ListChecks },
    { key: "history", label: "Historia", icon: History },
    { key: "yaml", label: "YAML", icon: FileCode2 },
  ];
  const activeKey = effectiveSubTab === "definition" && isPhysical &&
    (definitionSectionMode === "criteria" || (definitionSectionMode === "oracle" && hasMx3InStudy))
    ? definitionSectionMode : effectiveSubTab;
  const contentTab = readOnly && activeKey === "criteria" && !criteriaDraft ? "assertions" : effectiveSubTab;
  const tabId = useId();
  const tabsRef = useRef<HTMLDivElement>(null);
  const [disclosure, setDisclosure] = useState<"target" | "manage" | null>(null);
  const [confirmAction, setConfirmAction] = useState<"activate" | "rollback" | "verify" | null>(null);
  const [copyError, setCopyError] = useState(false);
  const changed = Boolean(liveScriptDraft?.dirty || props.planDirty);
  useEffect(() => {
    const strip = tabsRef.current;
    const active = strip?.querySelector<HTMLElement>('[aria-selected="true"]');
    if (!active || !strip) return;
    const bounds = strip.getBoundingClientRect();
    const item = active.getBoundingClientRect();
    if (item.left < bounds.left) strip.scrollLeft -= bounds.left - item.left + 6;
    if (item.right > bounds.right) strip.scrollLeft += item.right - bounds.right + 6;
  }, [activeKey]);
  const onTabsKeyDown = useToolbarRovingFocus(tabsRef, {
    itemSelector: '[role="tab"]:not(:disabled)',
    orientation: "horizontal",
    deps: [tabs.length, activeKey],
  });

  const resolvedTarget = resolveTargetCommitSha(
    props.targetRevision,
    props.remoteStatus,
    props.checkouts ?? [],
  );
  const headerBuildReadiness = evaluateBuildReadiness(
    resolvedTarget.commitSha,
    props.provisionSlots,
    props.buildInventories,
    {
      needsUi: scenario.mode === "ui",
      nodeId: resolvedTarget.nodeId,
      dirty: resolvedTarget.dirty,
    },
  );

  return (
    <div className="tl-study-stage" data-testid="scenario-card" data-scenario-id={scenario.scenario_id}>
      <header className="tl-studio-header" data-testid={isPhysical ? "physical-study-header" : "scenario-header"}>
        <div className="tl-studio-top">
          <h1>{version.manifest.title}</h1>
          <div className="tl-studio-top__actions">
            {!readOnly && !isPhysical && (
              <button type="button" className="fm-button fm-button--secondary" onClick={props.onEditAsNewVersion}
                data-testid="card-new-version-btn"><FilePlus2 size={16} aria-hidden="true" /> Nowa wersja</button>
            )}
            {!readOnly && !(isPhysical && effectiveSubTab === "variants") && (
              <button type="button" className="fm-button fm-button--primary"
                aria-label={isPhysical ? "Uruchom badanie – skonfiguruj warianty" : "Uruchom test"}
                disabled={props.queueing || (!isPhysical && (Boolean(targetIssue) || changed))}
                onClick={() => isPhysical ? handleSelectFocus({ kind: "variants" }) : props.onEnqueueRun(version.version_id)}
                data-testid="card-enqueue-run-btn">
                <Play size={15} aria-hidden="true" /> {props.queueing ? "Kolejkowanie…" : "Uruchom"}
              </button>
            )}
            <button type="button" className="fm-button fm-button--secondary"
              aria-expanded={disclosure === "manage"} aria-controls={tabId + "-manage"}
              aria-label="Działania na wersji" title="Działania na wersji"
              onClick={() => setDisclosure(old => old === "manage" ? null : "manage")}>
              <Ellipsis size={18} aria-hidden="true" />
            </button>
          </div>
        </div>

        <div className="tl-study-meta">
          <select className="tl-select" aria-label="Wybierz wersję scenariusza" value={version.version_id}
            onChange={event => props.onSelectVersion(event.target.value)} data-testid="scenario-card-version">
            {scenario.versions.map(v => (
              <option key={v.version_id} value={v.version_id}>
                v{v.version_number} {scenario.active_version_id === v.version_id ? " · aktywna" : ""}
              </option>
            ))}
          </select>
          {readOnly ? <span className="tl-pill tl-pill--mono">{targetLabel}</span> : (
            <button type="button" className="fm-button fm-button--ghost tl-study-target"
              aria-expanded={disclosure === "target"} aria-controls={tabId + "-target"}
              onClick={() => setDisclosure(old => old === "target" ? null : "target")}
              data-testid="study-header-revision-chip">
              <GitCommitHorizontal size={16} aria-hidden="true" />
              <span>Cel · {targetIssue ? "Sprawdź ustawienia" : targetLabel}
                {props.targetRevision.forceRerun ? " · bez pamięci podręcznej" : ""}</span>
              <ChevronDown size={14} aria-hidden="true" />
            </button>
          )}
          {headerBuildReadiness.status !== "unknown" && (
            <BuildReadinessPill
              readiness={headerBuildReadiness}
              compact
              testId="scenario-header-build-readiness"
            />
          )}
          <span data-testid="scenario-qualification-badge" className={`tl-pill ${
            version.qualification_status === "qualified" ? "tl-pill--ok" :
              version.qualification_status === "rejected" ? "tl-pill--danger" : ""
          }`}>{qualificationLabel(version.qualification_status)}</span>
          {isActiveVersion && <span className="tl-sr-only" data-testid="scenario-active-badge">Aktywna</span>}
          <FreshnessBadge freshness={scenario.freshness} />
          {changed && <span className="tl-edited" role="status">Niezapisane zmiany</span>}
        </div>
        <div id={tabId + "-target"} hidden={disclosure !== "target"} className="tl-study-control">
          {!readOnly && disclosure === "target" && (
            <TargetRevisionBar
              value={props.targetRevision} onChange={props.onChangeTargetRevision} remoteStatus={props.remoteStatus}
              syncingRemote={props.syncingRemote} onSyncRemote={props.onSyncRemote} nodes={props.nodes}
              checkouts={props.checkouts ?? []} provisionSlots={props.provisionSlots}
              buildInventories={props.buildInventories} environments={props.environments}
              selectedEnvironmentId={props.selectedEnvironmentId} onSelectEnvironment={props.onSelectEnvironment}
              filterMode={scenario.mode} showLaneSelector={showLaneSelector} provisionMode={props.provisionMode}
              onSelectProvisionMode={props.onSelectProvisionMode} hideExecutionControls={isPhysical} compact
            />
          )}
        </div>
        <div id={tabId + "-manage"} hidden={disclosure !== "manage"} className="tl-study-control">
          <div className="tl-study-actions">
            <button type="button" className="fm-button fm-button--secondary" aria-expanded={showDiff}
              onClick={() => setShowDiff(old => !old)} data-testid="card-toggle-diff-btn">
              <FileDiff size={15} aria-hidden="true" /> {showDiff ? "Ukryj zmiany" : "Porównaj wersje"}
            </button>
            {!readOnly && !isPhysical && props.onVerifyVersion && hasExecutablePackage &&
              <button type="button" className="fm-button fm-button--secondary" disabled={props.queueing || changed}
                data-testid="card-verify-version-btn" onClick={() => setConfirmAction("verify")}>
                <ShieldCheck size={15} aria-hidden="true" /> Kwalifikuj
              </button>}
            {!readOnly && props.onActivateVersion && version.qualification_status === "qualified" && !isActiveVersion &&
              <button type="button" className="fm-button fm-button--secondary" disabled={props.queueing || changed}
                data-testid="card-activate-version-btn" onClick={() => setConfirmAction("activate")}>
                <CheckCircle2 size={15} aria-hidden="true" /> Aktywuj wersję
              </button>}
            {!readOnly && props.onRollbackVersion && canRollback &&
              <button type="button" className="fm-button fm-button--secondary" disabled={props.queueing || changed}
                data-testid="card-rollback-version-btn" onClick={() => setConfirmAction("rollback")}>
                <RotateCcw size={15} aria-hidden="true" /> Przywróć wersję
              </button>}
            {!readOnly && props.onDeleteScenario &&
              <button type="button" className="fm-button fm-button--ghost tl-delete-action"
                disabled={props.queueing || changed} data-testid="card-delete-scenario-btn"
                onClick={() => setDeleteConfirmOpen(true)}>
                <Trash2 size={15} aria-hidden="true" /> Usuń scenariusz
              </button>}
          </div>
          {changed && <p className="tl-study-explanation">Zapisz lub odrzuć zmiany, aby zarządzać zapisanymi wersjami.</p>}
        </div>
        {scenario.freshness?.status === "needs_rerun" && (
          <div className="tl-study-freshness">
            <FreshnessBadge
              freshness={scenario.freshness}
              variant="banner"
              busy={props.queueing}
              onRerunCurrentHead={
                readOnly
                  ? undefined
                  : () =>
                      isPhysical
                        ? handleSelectFocus({ kind: "variants" })
                        : props.onRunCurrentBranch(version.version_id)
              }
            />
          </div>
        )}
        <div
          className="tl-study-tabs"
          role="tablist"
          aria-label="Sekcje scenariusza"
          ref={tabsRef}
          onKeyDown={onTabsKeyDown}
        >
          {tabs.map(({ key, label, icon: Icon, focus }) => (
            <button key={key} type="button" role="tab" id={tabId + "-" + key}
              data-testid={"scenario-subtab-" + key} aria-controls={tabId + "-content"}
              tabIndex={activeKey === key ? 0 : -1} aria-selected={activeKey === key}
              onClick={() => {
                if (focus) handleSelectFocus(focus);
                else if (key !== "oracle" && key !== "criteria") props.onSelectSubTab(key);
              }}>
              <Icon size={15} aria-hidden="true" /> {label}
            </button>
          ))}
        </div>
      </header>

      {showDiff && !diff && (diffError ? <div role="alert" className="tl-alert tl-alert--danger">
        {diffError} <button type="button" className="fm-button fm-button--secondary"
          onClick={() => setDiffAttempt(n => n + 1)}>Spróbuj ponownie</button>
      </div> : <p role="status">Porównywanie wersji…</p>)}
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

          {!readOnly && diff.criteria_changed ? (
            <label
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                fontSize: 12,
                marginBottom: 10,
                padding: "8px 10px",
                borderRadius: 8,
                background: "var(--fm-surface-1)",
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

      <div role="tabpanel" className="tl-study-content" id={tabId + "-content"}
        aria-labelledby={tabId + "-" + activeKey} tabIndex={0}>
        <Suspense fallback={<p role="status" className="tl-load-line">Wczytywanie sekcji…</p>}>
          {isPhysical && (effectiveSubTab === "variants" || props.planDirty || props.planBusy) && (
            <div hidden={effectiveSubTab !== "variants"}>
              <StudyVariantsCampaignTab
                key={version.version_id}
                keepEditor={props.planDirty || props.planBusy}
                onDirtyChange={props.onPlanDirtyChange}
                onBusyChange={props.onPlanBusyChange}
                scenario={scenario}
                version={version}
                liveDraft={liveScriptDraft}
                targetRevision={props.targetRevision}
                checkouts={props.checkouts ?? []}
                environments={props.environments}
                onCampaignLaunched={(campaign) => {
                  props.onSelectCampaignId?.(campaign.campaign_id);
                  props.onCampaignCreated?.(campaign);
                }}
                onVersionCreated={(updated, newVersionId) => {
                  handleDraftChange(null);
                  props.onScenarioUpdated?.(updated, newVersionId);
                }}
                onOpenResults={() => props.onSelectSubTab("results")}
                onOpenDefinition={() =>
                  handleSelectFocus(hasMx3InStudy ? { kind: "source_mx3" } : { kind: "script_base" })
                }
              />
            </div>
          )}
          {(contentTab === "definition" || props.definitionBusy) && (
            <div hidden={contentTab !== "definition"}>
              {scenario.mode === "ui" ? (
                <UiStageStudioTab
                  key={version.version_id}
                  scenario={scenario}
                  version={version}
                  studyRuns={props.studyRuns}
                  targetCommitSha={
                    props.targetRevision.commitSha.trim() ||
                    props.remoteStatus?.master?.commit_sha ||
                    null
                  }
                  selectedNodeId={props.targetRevision.nodeId ?? props.nodes[0]?.node_id ?? null}
                  selectedEnvironmentId={props.selectedEnvironmentId ?? null}
                  onDirtyChange={props.onDirtyChange}
                  onBusyChange={props.onBusyChange}
                  onVersionCreated={(updated, newVersionId) => {
                    handleDraftChange(null);
                    props.onScenarioUpdated?.(updated, newVersionId);
                  }}
                />
              ) : (
                <StudyDefinitionTab
                  key={version.version_id}
                  onDirtyChange={props.onDirtyChange}
                  onBusyChange={props.onBusyChange}
                  planDirty={props.planDirty}
                  oracleRefresh={oracleRefresh?.versionId === version.version_id ? oracleRefresh.sequence : 0}
                  onOracleCalibrationStarted={versionId =>
                    setOracleRefresh(previous => ({ versionId, sequence: (previous?.sequence ?? 0) + 1 }))
                  }
                  scenario={scenario}
                  version={version}
                  studyRuns={props.studyRuns}
                  liveDraft={liveScriptDraft}
                  studyFocus={activeFocus}
                  sectionMode={definitionSectionMode}
                  onSelectStudyFocus={handleSelectFocus}
                  onOracleStatusChange={props.onOracleStatusChange}
                  onDraftScriptsChange={handleDraftChange}
                  onProceedToVariants={isPhysical ? () => handleSelectFocus({ kind: "variants" }) : undefined}
                  onVersionCreated={(updated, newVersionId) => {
                    handleDraftChange(null);
                    props.onScenarioUpdated?.(updated, newVersionId);
                  }}
                />
              )}
            </div>
          )}
          {contentTab === "definition" || effectiveSubTab === "variants" ? null
            : (effectiveSubTab === "dag" || effectiveSubTab === "results") && props.campaignsError ? (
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
          ) : effectiveSubTab === "history" ? (
            <>
              {isPhysical ? (
                <CheckoutHistoryTab
                  key={scenario.scenario_id}
                  scenarioId={scenario.scenario_id}
                  refreshNonce={(props.campaignRefreshNonce ?? 0) + (props.historyRefreshNonce ?? 0)}
                  onOpenRun={props.onOpenRun}
                  onRerunCampaignOnCommit={props.onRerunCampaignOnCommit}
                />
              ) : null}
              <ScenarioHistoryTab
                scenarioId={scenario.scenario_id}
                activeBranchLabel={activeBranchLabel}
                refreshNonce={props.historyRefreshNonce}
                busy={props.queueing}
                onOpenRun={props.onOpenRun}
                onRepeatRun={props.onRepeatRun}
                onRunCurrentBranch={() => props.onRunCurrentBranch(version.version_id)}
              />
            </>
          ) : contentTab === "assertions" ? (
            <>
              <div className="tl-surface-card">
                <h3 style={{ margin: "0 0 10px", fontSize: 14, fontWeight: 600 }}>
                  Kroki procedury ({version.manifest.steps.length})
                </h3>
                <div className="tl-table-region" tabIndex={0} role="region" aria-label="Kroki scenariusza">
                  <table className="tl-table">
                    <thead>
                      <tr>
                        <th scope="col" style={{ width: 96 }}>Krok</th>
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
              </div>

              <div className="tl-surface-card">
                <h3 style={{ margin: "0 0 10px", fontSize: 14, fontWeight: 600 }}>
                  Oczekiwane wyniki ({version.manifest.assertions.length})
                </h3>
                <div className="tl-table-region" tabIndex={0} role="region" aria-label="Kryteria scenariusza">
                  <table className="tl-table">
                    <thead>
                      <tr>
                        <th scope="col" style={{ width: 90 }}>Asercja</th>
                        <th scope="col" style={{ width: 80 }}>Krok</th>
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
                </div>
              </div>
              {copyError && <p className="tl-field-error" role="alert">Nie udało się skopiować manifestu. Zaznacz tekst ręcznie.</p>}
              <FullmagCodeEditor language="yaml" readOnly fileLabel={version.layout.manifest_path}
                ariaLabel="Manifest YAML scenariusza" minHeight={380} maxHeight={640}
                value={version.manifest_yaml} testId="yaml-tab-editor" />
            </div>
          ) : (
            <>
              <div className="tl-surface-card">
                <p className="tl-study-goal">{version.goal}</p>
                <div className="tl-study-meta">
                  <span>{testLevelLabel(version.test_level ?? scenario.test_level)}</span>
                  <span>{productAreaLabel(version.product_area ?? scenario.product_area)}</span>
                  {(version.purposes ?? scenario.purposes ?? []).map(p => <span key={p}>{purposeLabel(p)}</span>)}
                  {version.requested_lane && <span>{laneLabel(version.requested_lane)}</span>}
                </div>
                <div className="tl-card-meta-grid">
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
                onRepeatRun={props.onRepeatRun}
                onRunCurrentBranch={() => props.onRunCurrentBranch(version.version_id)}
              />
            </>
          )}

        </Suspense>
      </div>
      <ConfirmDialog
        open={!readOnly && confirmAction !== null}
        title={confirmAction === "verify" ? "Uruchomić kwalifikację?" :
          confirmAction === "activate" ? "Aktywować wersję?" : "Przywrócić poprzednią wersję?"}
        message={confirmAction === "verify" ? `Hub uruchomi serię prób dla ${version.version_id}.` :
          confirmAction === "activate" ? `Kolejne testy użyją wersji ${version.version_id}.` :
            `Scenariusz ${scenario.scenario_id} wróci do poprzedniej zakwalifikowanej wersji.`}
        confirmLabel={confirmAction === "verify" ? "Kwalifikuj" : confirmAction === "activate" ? "Aktywuj" : "Przywróć"}
        destructive={confirmAction === "rollback"}
        onCancel={() => setConfirmAction(null)}
        onConfirm={() => {
          if (confirmAction === "verify") props.onVerifyVersion?.(version.version_id);
          if (confirmAction === "activate") props.onActivateVersion?.(version.version_id, criteriaApproved);
          if (confirmAction === "rollback") props.onRollbackVersion?.();
          setConfirmAction(null);
        }}
      />
      <ConfirmDialog
        open={!readOnly && deleteConfirmOpen}
        title={`Usunąć scenariusz „${scenario.scenario_id}”?`}
        message={`Ta operacja trwale usunie scenariusz '${scenario.scenario_id}' wraz ze wszystkimi wersjami i historią uruchomień.`}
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
