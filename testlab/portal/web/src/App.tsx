import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type {
  BatchRunRequest,
  CampaignDagNodeRecord,
  ComparisonCampaignRecord,
  EnvironmentRecord,
  HubUpdateStatusSnapshot,
  LabRunRecord,
  NodeBuildInventorySnapshot,
  PipelineRunRecord,
  PortalStatusSnapshot,
  PortalStreamMessage,
  ProvisionerCheckoutInfo,
  ProvisionSlotRecord,
  RunnerNodeRecord,
  ScenarioDetailRecord,
  ScenarioMode,
  ScenarioRecord,
  ScheduleRecord,
  SuiteRunRecord,
  TestPipelineRecord,
  TestSuiteRecord,
  UiScope,
  ValidationIssue,
  WorkerRegistrationRecord,
} from "@testlab/contracts";
import { validateScenarioDraftInput } from "@testlab/contracts";

import {
  ApiClientError,
  type AuthStatusResponse,
  type RemoteStatusResponse,
  setApiUnauthorizedHandler,
  testlabApi,
} from "./api/client";
import { PortalReadOnly } from "./hooks/usePortalReadOnly";
import { canDeleteScenario, portalReadOnly } from "./model/portalAccess";
import { useRunQueue, useStudyRuns } from "./hooks/useRunQueue";
import { ConfirmDialog } from "./components/ConfirmDialog";
import { PortalNotice, usePortalNotice, type BannerNotice } from "./components/PortalNotice";
export type { BannerNotice };
import { AppHeader } from "./components/AppHeader";
import { ApiTokensModal, GitHubAuthGate } from "./components/AuthGateAndTokens";
import { BottomDock, type BottomDockTabId } from "./components/BottomDock";
import { CommandPalette, type CommandPaletteAction } from "./components/CommandPalette";
import { usePortalNavigation } from "./hooks/usePortalNavigation";
import { readRoute, takeLoginRoute, resolveCampaignList, resolveStudyLocation, type PortalRoute, type StudyRoute } from "./model/portalRoutes";
import { Brand } from "./components/Brand";
import { Catalog, type CatalogFilters } from "./components/Catalog";
import type { MatrixRunSelection } from "./components/RegressionMatrixView";
import type { ScenarioCardSubTab } from "./components/ScenarioCard";
import { Navigation, StudioTools, InspectorTools, type LeftSectionId, type RightSectionId } from "./components/SideRail";
import { LoadingView, PanelDrawer, PanelSeparator, useMediaQuery, ViewBoundary } from "./components/WorkspacePanels";
import { StatusBar } from "./components/StatusBar";
import { useTheme } from "./hooks/useTheme";
import type { StudyLiveScriptDraft } from "./model/studyDefinitionDraft";
import {
  defaultStudyFocusForSubTab,
  formatPolishCount,
  mapStudyFocusToSubTab,
  type StudyLeftToolId,
  type StudyNodeFocus,
} from "./model/studyStudioModel";
import {
  buildDraftPayloadFromForm,
  createNeutralDraftState,
  loadDraftFromVersion,
  resolveCompatibleEnvironment,
  resolvePreferredEnvironmentId,
  upsertScenarioRecord,
  type DraftFormState,
} from "./model/draftFormModel";
import {
  buildTargetRevisionPayload,
  createDefaultTargetRevision,
  summarizeFreshnessCounts,
  type TargetRevisionSelection,
} from "./model/v2Helpers";
import {
  createDefaultStudyVariants,
  isPhysicalSolverStudy,
  selectVersionCampaigns,
} from "./model/v3Helpers";

const EnvironmentsView = lazy(() => import("./components/EnvironmentsView").then(m => ({ default: m.EnvironmentsView })));
const HubUpdateModal = lazy(() => import("./components/HubUpdateModal").then(m => ({ default: m.HubUpdateModal })));
const RunRetryDialog = lazy(() => import("./components/RunRetryDialog").then(m => ({ default: m.RunRetryDialog })));
const QueueView = lazy(() => import("./components/QueueView").then(m => ({ default: m.QueueView })));
const RegressionMatrixView = lazy(() => import("./components/RegressionMatrixView").then(m => ({ default: m.RegressionMatrixView })));
const RightInspectorPanel = lazy(() => import("./components/RightInspectorPanel").then(m => ({ default: m.RightInspectorPanel })));
const ScenarioCard = lazy(() => import("./components/ScenarioCard").then(m => ({ default: m.ScenarioCard })));
const ScenarioDraftForm = lazy(() => import("./components/ScenarioDraftForm").then(m => ({ default: m.ScenarioDraftForm })));
const SchedulesView = lazy(() => import("./components/SchedulesView").then(m => ({ default: m.SchedulesView })));
const StudyTreePanel = lazy(() => import("./components/StudyTreePanel").then(m => ({ default: m.StudyTreePanel })));
const StudyWizard = lazy(() => import("./components/StudyWizard").then(m => ({ default: m.StudyWizard })));
const SuitesPipelinesView = lazy(() => import("./components/SuitesPipelinesView").then(m => ({ default: m.SuitesPipelinesView })));
const TargetRevisionBar = lazy(() => import("./components/TargetRevisionBar").then(m => ({ default: m.TargetRevisionBar })));

function createClientIdempotencyKey(prefix: string): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `${prefix}-${crypto.randomUUID()}`;
  }
  return `${prefix}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

type CenterTabId =
  | "card"
  | "wizard"
  | "matrix"
  | "draft"
  | "queue"
  | "suites"
  | "schedules"
  | "environments";

interface PersistedLayout {
  leftOpen: boolean;
  rightOpen: boolean;
  bottomExpanded: boolean;
  leftWidth: number;
  rightWidth: number;
  bottomHeight: number;
}

const LAYOUT_STORAGE_KEY = "testlab.workspace.layout.v4";
const DEFAULT_LAYOUT: PersistedLayout = {
  leftOpen: true,
  rightOpen: false,
  bottomExpanded: false,
  leftWidth: 260,
  rightWidth: 344,
  bottomHeight: 220,
};

function readPersistedLayout(): PersistedLayout {
  try {
    const raw = window.localStorage.getItem(LAYOUT_STORAGE_KEY);
    if (!raw) return DEFAULT_LAYOUT;
    const parsed = JSON.parse(raw) as Partial<PersistedLayout>;
    return {
      leftOpen: typeof parsed.leftOpen === "boolean" ? parsed.leftOpen : DEFAULT_LAYOUT.leftOpen,
      rightOpen:
        typeof parsed.rightOpen === "boolean" ? parsed.rightOpen : DEFAULT_LAYOUT.rightOpen,
      bottomExpanded:
        typeof parsed.bottomExpanded === "boolean"
          ? parsed.bottomExpanded
          : DEFAULT_LAYOUT.bottomExpanded,
      leftWidth:
        typeof parsed.leftWidth === "number" && parsed.leftWidth >= 240 && parsed.leftWidth <= 440
          ? parsed.leftWidth
          : DEFAULT_LAYOUT.leftWidth,
      rightWidth:
        typeof parsed.rightWidth === "number" &&
        parsed.rightWidth >= 288 &&
        parsed.rightWidth <= 520
          ? parsed.rightWidth
          : DEFAULT_LAYOUT.rightWidth,
      bottomHeight:
        typeof parsed.bottomHeight === "number" &&
        parsed.bottomHeight >= 140 &&
        parsed.bottomHeight <= 440
          ? parsed.bottomHeight
          : DEFAULT_LAYOUT.bottomHeight,
    };
  } catch {
    return DEFAULT_LAYOUT;
  }
}

export function App() {
  const { theme, toggleTheme } = useTheme();

  const [layout, setLayout] = useState<PersistedLayout>(readPersistedLayout);
  const [leftSection, setLeftSection] = useState<LeftSectionId>("solver_headless");
  const [lastActiveMode, setLastActiveMode] = useState<ScenarioMode>("solver_headless");
  const [rightSection, setRightSection] = useState<RightSectionId>("details");
  const [centerTab, setCenterTab] = useState<CenterTabId>("card");
  const [bottomTab, setBottomTab] = useState<BottomDockTabId>("events");
  const [paletteOpen, setPaletteOpen] = useState(false);
  const centerScrollRef = useRef<HTMLDivElement | null>(null);

  // Auth & tokens modal state
  const [authLoading, setAuthLoading] = useState(true);
  const [authInitFailed, setAuthInitFailed] = useState(false);
  const [authStatus, setAuthStatus] = useState<AuthStatusResponse | null>(null);
  const accessRequest = useRef(0);
  const [authError, setAuthError] = useState<string | null>(null);
  const [tokensModalOpen, setTokensModalOpen] = useState(false);
  const [hubUpdateModalOpen, setHubUpdateModalOpen] = useState(false);
  const [hubUpdateStatus, setHubUpdateStatus] = useState<HubUpdateStatusSnapshot | null>(null);

  // Server data
  const [connected, setConnected] = useState<boolean | null>(null);
  const [initialPortalLoaded, setInitialPortalLoaded] = useState(false);
  const [status, setStatus] = useState<PortalStatusSnapshot | null>(null);
  const [environments, setEnvironments] = useState<EnvironmentRecord[]>([]);
  const [selectedEnvId, setSelectedEnvId] = useState<string>("");
  const [scenarios, setScenarios] = useState<ScenarioRecord[]>([]);
  const [stream, setStream] = useState<EventSource | null>(null);
  const [workersReady, setWorkersReady] = useState(false);
  const [supportErrors, setSupportErrors] = useState<string[]>([]);
  const [workers, setWorkers] = useState<WorkerRegistrationRecord[]>([]);
  const [suites, setSuites] = useState<TestSuiteRecord[]>([]);
  const [suiteRuns, setSuiteRuns] = useState<SuiteRunRecord[]>([]);
  const [pipelines, setPipelines] = useState<TestPipelineRecord[]>([]);
  const [pipelineRuns, setPipelineRuns] = useState<PipelineRunRecord[]>([]);
  const [schedules, setSchedules] = useState<ScheduleRecord[]>([]);
  const [remoteStatus, setRemoteStatus] = useState<RemoteStatusResponse | null>(null);
  const [runnerNodes, setRunnerNodes] = useState<RunnerNodeRecord[]>([]);
  const [syncingRemote, setSyncingRemote] = useState(false);
  const [rerunningImpacted, setRerunningImpacted] = useState(false);
  const [historyRefreshNonce, setHistoryRefreshNonce] = useState(0);
  const [campaignRefreshNonce, setCampaignRefreshNonce] = useState(0);
  const [preferredCampaignId, setSelectedCampaignId] = useState<string | null>(null);
  const [targetRevision, setTargetRevision] = useState<TargetRevisionSelection>(
    createDefaultTargetRevision,
  );
  const [scenarioCardSubTab, setScenarioCardSubTab] = useState<ScenarioCardSubTab>("dag");
  const [provisionerAvailable, setProvisionerAvailable] = useState(false);
  const [provisionerReason, setProvisionerReason] = useState<string | undefined>(undefined);
  const [checkouts, setCheckouts] = useState<ProvisionerCheckoutInfo[]>([]);
  const [provisionSlots, setProvisionSlots] = useState<ProvisionSlotRecord[]>([]);
  const [buildInventories, setBuildInventories] = useState<NodeBuildInventorySnapshot[]>([]);
  const buildsRequestSeq = useRef(0);
  const [cleaningNodeId, setCleaningNodeId] = useState<string | null>(null);
  const [evictingSlotKey, setEvictingSlotKey] = useState<string | null>(null);
  const [resettingHistory, setResettingHistory] = useState(false);
  const [batchQueueing, setBatchQueueing] = useState(false);
  const selectedCheckout = targetRevision.kind === "worktree" ? targetRevision.checkoutId : null;
  const [provisionMode, setProvisionMode] = useState<"reuse_or_build" | "rebuild">("reuse_or_build");

  // Selection & Study Studio state
  const [catalogFilters, setCatalogFilters] = useState<Record<ScenarioMode, CatalogFilters>>({ solver_headless: {}, ui: {} });
  const [runSearch, setRunSearch] = useState("");
  const [selectedScenario, setSelectedScenario] = useState<ScenarioDetailRecord | null>(null);
  const [studioOpen, setStudioOpen] = useState(false);
  const [studyLeftTool, setStudyLeftTool] = useState<StudyLeftToolId>("tree");
  const [studyFocus, setStudyFocus] = useState<StudyNodeFocus>({ kind: "source_mx3" });
  const [listedCampaigns, setStudyCampaigns] = useState<readonly ComparisonCampaignRecord[]>([]);
  const [campaignLoad, setCampaignLoad] = useState<{
    scenarioId: string; versionId: string; error: string | null;
  } | null>(null);
  const [selectedDagNode, setSelectedDagNode] = useState<CampaignDagNodeRecord | null>(null);
  const [studyLiveDraft, setStudyLiveDraft] = useState<StudyLiveScriptDraft | null>(null);
  const [studyOracleStatus, setStudyOracleStatus] = useState<"ready" | "running" | "missing" | null>(null);
  const [selectedVersionId, setSelectedVersionId] = useState<string | null>(null);
  const selectedVersionObj = selectedScenario
    ? (selectedScenario.versions.find((v) => v.version_id === selectedVersionId) ??
      selectedScenario.latest_version)
    : null;
  const campaignScenario = studioOpen && selectedScenario && isPhysicalSolverStudy(selectedScenario)
    ? selectedScenario.scenario_id : null;
  const campaignVersion = selectedVersionObj?.version_id ?? null;
  const { campaigns: studyCampaigns, campaignId: resolvedCampaignId } = useMemo(
    () => selectVersionCampaigns(listedCampaigns, campaignScenario, campaignVersion, preferredCampaignId),
    [listedCampaigns, campaignScenario, campaignVersion, preferredCampaignId],
  );
  const selectedCampaignId = preferredCampaignId && resolvedCampaignId !== preferredCampaignId ? null : resolvedCampaignId;
  const campaignsReady = campaignLoad?.scenarioId === campaignScenario && campaignLoad?.versionId === campaignVersion;
  const [selectedRunId, setSelectedRunId] = useState<string | null>(null);
  const isAuthLocked = Boolean(
    authStatus && authStatus.auth_mode === "github_oauth" && !authStatus.authenticated,
  );
  const readOnly = portalReadOnly(authStatus);
  const isAuthReady = !authLoading && !authInitFailed && Boolean(authStatus) && !isAuthLocked;
  const queue = useRunQueue({
    enabled: isAuthReady, active: centerTab === "queue", docked: layout.bottomExpanded && bottomTab === "queue",
    search: runSearch, selectedId: selectedRunId,
  });
  const { recent: runs, selected: selectedRun, onRunUpdated: patchRun, refresh: refreshRuns } = queue;
  const studyRuns = useStudyRuns(
    isAuthReady && studioOpen ? selectedScenario?.scenario_id ?? null : null, selectedVersionId,
  );
  const { refresh: refreshStudyRuns, onRunUpdated: patchStudyRun } = studyRuns;
  const [retryId, setRetryId] = useState<string | null>(null);
  const [cancelRequest, setCancelRequest] = useState<string | null>(null);

  // Draft form state
  const [draftSession, setDraftSession] = useState(0);
  const [draftState, setDraftState] = useState<DraftFormState>(() =>
    createNeutralDraftState("solver_headless"),
  );
  const [draftDirty, setDraftDirty] = useState(false);
  const [editingScenarioId, setEditingScenarioId] = useState<string | null>(null);
  const [savingDraft, setSavingDraft] = useState(false);
  const [queueingRun, setQueueingRun] = useState(false);
  const [draftError, setDraftError] = useState<string | null>(null);
  const [draftIssues, setDraftIssues] = useState<readonly ValidationIssue[]>([]);
  const { notice, notify, reportProblem } = usePortalNotice();
  const [portalError, setPortalError] = useState<string | null>(null);
  const [managementError, setManagementError] = useState<string | null>(null);
  const [managementRevision, setManagementRevision] = useState(0);
  const portalSequence = useRef(0);

  const detailRequestSeqRef = useRef(0);
  const draftIdemKeyRef = useRef<string | null>(null);
  const runIdemRef = useRef<{ signature: string; key: string } | null>(null);
  const compact = useMediaQuery("(max-width: 960px)");
  const floatingInspector = useMediaQuery("(max-width: 1329px)");
  const [sheet, setSheet] = useState<"left" | "right" | null>(null);
  const closeSheet = useCallback(() => setSheet(null), []);
  const [showSections, setShowSections] = useState(false);
  useEffect(() => { closeSheet(); }, [compact, floatingInspector, closeSheet]);

  const toggleNavigation = useCallback(() => {
    if (compact) {
      setShowSections(false);
      setSheet(previous => previous === "left" ? null : "left");
    } else {
      setLayout(previous => ({ ...previous, leftOpen: !previous.leftOpen }));
    }
  }, [compact]);
  const openInspector = useCallback((section: RightSectionId) => {
    setRightSection(section);
    if (floatingInspector) setSheet("right");
    else setLayout(prev => ({ ...prev, rightOpen: true }));
  }, [floatingInspector]);

  const selectLeftSection = useCallback((section: LeftSectionId) => {
    setLeftSection(section);
    if (section === "solver_headless" || section === "ui") {
      setLastActiveMode(section);
    }
  }, []);

  const activeMode: ScenarioMode =
    leftSection === "solver_headless" || leftSection === "ui"
      ? leftSection
      : lastActiveMode;
  const activeModeRef = useRef<ScenarioMode>(activeMode);
  activeModeRef.current = activeMode;

  useEffect(() => {
    try {
      window.localStorage.setItem(LAYOUT_STORAGE_KEY, JSON.stringify(layout));
    } catch {
      // Ignore persistence errors.
    }
  }, [layout]);

  const lastCatalogItem = useRef<string | null>(null);
  useEffect(() => {
    const center = centerScrollRef.current;
    if (!center) return;
    if (centerTab === "card" && !studioOpen && lastCatalogItem.current) {
      const row = Array.from(center.querySelectorAll<HTMLElement>(".tl-catalog-row"))
        .find(el => el.dataset.testid === "catalog-card-" + lastCatalogItem.current);
      lastCatalogItem.current = null;
      if (row) {
        row.focus({ preventScroll: true });
        row.scrollIntoView({ block: "nearest" });
        return;
      }
    }
    center.scrollTop = 0;
  }, [centerTab, studioOpen, leftSection, selectedScenario?.scenario_id, selectedVersionId, selectedRunId]);

  const [detailPending, setDetailPending] = useState(false);
  const [definitionDirty, setDefinitionDirty] = useState(false);
  const [planDirty, setPlanDirty] = useState(false);
  const [definitionBusy, setDefinitionBusy] = useState(false);
  const [planBusy, setPlanBusy] = useState(false);
  const editing = definitionDirty || planDirty || draftDirty;
  const writing = savingDraft || definitionBusy || planBusy || queueingRun;
  const isStudyStudioMode = Boolean(studioOpen && selectedScenario && centerTab === "card");
  const hasInspector = isStudyStudioMode || (centerTab === "queue" && Boolean(selectedRun));
  const inspectorOpen = hasInspector && (floatingInspector ? sheet === "right" : layout.rightOpen);
  const inspectorTab = !isStudyStudioMode && (rightSection === "versions" || rightSection === "revision")
    ? "details" : rightSection;
  const inCurrentVersion = (route: PortalRoute) =>
    route.view === "scenario" && isStudyStudioMode && route.scenario === selectedScenario?.scenario_id &&
    (route.version || selectedScenario?.latest_version_id) === selectedVersionId;
  const { write, guard, navigate, confirmation } = usePortalNavigation({
    ready: isAuthReady,
    busy: writing,
    dirty: editing,
    blocked: () => notify("Zaczekaj na zakończenie operacji.", "warn"),
    canStay: inCurrentVersion,
    visit: (route, restored) => { void visit(route, restored); },
  });

  function resetEditor() {
    setEditingScenarioId(null);
    draftIdemKeyRef.current = null;
    setDraftDirty(false);
    setDraftError(null);
    setDraftIssues([]);
    setDefinitionDirty(false);
    setPlanDirty(false);
    setPlanBusy(false);
    setDefinitionBusy(false);
    setStudyLiveDraft(null);
    setStudyOracleStatus(null);
    setSelectedDagNode(null);
  }

  function showStudy(detail: ScenarioDetailRecord, route: StudyRoute, replace = false) {
    const version = route.version ? detail.versions.find(item => item.version_id === route.version)
      : detail.latest_version;
    if (!version) throw new Error("Nie znaleziono wersji " + route.version + " w tym scenariuszu.");
    const physical = isPhysicalSolverStudy(detail);
    const files = version.package_files ?? [];
    const location = resolveStudyLocation(route, physical,
      version.source_kind === "mx3" || files.includes("reference.mx3"), files);
    if (!inCurrentVersion(route)) {
      resetEditor();
      setStudyLeftTool("tree");
    }
    closeSheet();
    setSelectedScenario(detail);
    setSelectedVersionId(version.version_id);
    setSelectedCampaignId(physical ? route.campaign ?? null : null);
    setSelectedRunId(null);
    setSelectedDagNode(null);
    setRightSection("details");
    setScenarioCardSubTab(location.tab);
    setStudyFocus(location.focus);
    selectLeftSection(detail.mode);
    setStudioOpen(true);
    setCenterTab("card");
    write({ ...route, ...location, version: version.version_id }, replace);
  }

  async function visit(route: PortalRoute, restored = false) {
    const sequence = ++detailRequestSeqRef.current;
    setDetailPending(false);
    notify(null);
    if (route.view === "scenario") {
      try {
        const reuse = selectedScenario?.scenario_id === route.scenario &&
          (!route.version || selectedScenario.versions.some(v => v.version_id === route.version));
        if (!reuse) setDetailPending(true);
        const detail = reuse && selectedScenario ? selectedScenario :
          await testlabApi.getScenario(route.scenario, "master");
        if (sequence !== detailRequestSeqRef.current) return;
        showStudy(detail, route, restored);
      } catch (error) {
        if (sequence !== detailRequestSeqRef.current) return;
        reportProblem(
          `Nie udało się otworzyć scenariusza „${route.scenario}”. ` +
            (error instanceof Error ? error.message : ""),
          () => navigate(route),
        );
      } finally {
        if (sequence === detailRequestSeqRef.current) setDetailPending(false);
      }
      return;
    }
    resetEditor();
    closeSheet();
    setSelectedRunId(route.view === "queue" ? route.run : null);
    if (route.view !== "queue" || !route.run) {
      setStudioOpen(false);
      setSelectedVersionId(null);
      setSelectedScenario(null);
      setSelectedCampaignId(null);
    }
    if (route.view === "draft" || route.view === "wizard") {
      setDraftSession(n => n + 1);
      const mode = route.view === "draft" ? "ui" : "solver_headless";
      selectLeftSection(mode);
      setDraftState(createNeutralDraftState(mode, route.view === "draft" ? route.scope : undefined));
      setCenterTab(route.view);
      setSelectedEnvId(prev => resolvePreferredEnvironmentId(environments, mode, prev));
    } else if (route.view === "solver_headless" || route.view === "ui") {
      const mode = route.view;
      selectLeftSection(mode);
      setCenterTab("card");
      setSelectedEnvId(prev => resolvePreferredEnvironmentId(environments, mode, prev));
    } else {
      selectLeftSection(route.view === "queue" ? "runs" : route.view);
      setCenterTab(route.view);
    }
    write(route, restored);
  }

  const visitRef = useRef(visit);
  visitRef.current = visit;

  const loadScenarioDetail = useCallback((scenario: string, options?: { subTab?: ScenarioCardSubTab }) => {
    navigate({ view: "scenario", scenario, tab: options?.subTab });
  }, [navigate]);

  const openCatalogItem = useCallback((id: string) => {
    lastCatalogItem.current = id;
    loadScenarioDetail(id);
  }, [loadScenarioDetail]);
  const handleSelectCampaign = useCallback((id: string | null) => {
    setSelectedCampaignId(id);
    setSelectedDagNode(null);
  }, []);

  const handleSelectVersion = (version: string) => {
    if (!selectedScenario || selectedVersionId === version) return;
    navigate({ view: "scenario", scenario: selectedScenario.scenario_id, version, tab: scenarioCardSubTab });
  };

  const handleSelectStudyFocus = useCallback((focus: StudyNodeFocus) => {
    if (writing || !selectedScenario || !selectedVersionId) return;
    const tab = focus.kind === "yaml" ? "yaml" : mapStudyFocusToSubTab(focus, isPhysicalSolverStudy(selectedScenario));
    closeSheet();
    setStudyFocus(focus);
    setScenarioCardSubTab(tab);
    if (focus.kind === "dag" && focus.nodeId) {
      const campaign = studyCampaigns.find(c => c.campaign_id === selectedCampaignId);
      setSelectedDagNode(campaign?.nodes.find(node => node.node_id === focus.nodeId) ?? null);
    } else {
      setSelectedDagNode(null);
    }
    const replace = tab === scenarioCardSubTab && focus.kind === studyFocus.kind;
    write({ view: "scenario", scenario: selectedScenario.scenario_id, version: selectedVersionId, tab,
      focus, campaign: preferredCampaignId ?? selectedCampaignId }, replace);
  }, [selectedScenario, selectedVersionId, selectedCampaignId, scenarioCardSubTab, studyFocus.kind, studyCampaigns, write, closeSheet, preferredCampaignId, writing]);

  const handleSelectScenarioSubTab = useCallback((tab: ScenarioCardSubTab) => {
    if (!selectedScenario || !selectedVersionObj) return;
    const hasMx3 = selectedVersionObj.source_kind === "mx3" ||
      selectedVersionObj.package_files?.includes("reference.mx3");
    handleSelectStudyFocus(tab === "yaml" ? { kind: "yaml" } :
      defaultStudyFocusForSubTab(tab, isPhysicalSolverStudy(selectedScenario), hasMx3));
  }, [selectedScenario, selectedVersionObj, handleSelectStudyFocus]);

  // When a campaign finishes loading, keep the exact inspected revision in the shared link.
  useEffect(() => {
    if (!isStudyStudioMode || !selectedScenario || !selectedVersionId || detailPending) return;
    const route = readRoute(window.location.search);
    if (route.view !== "scenario" || route.scenario !== selectedScenario.scenario_id) return;
    write({ view: "scenario", scenario: route.scenario, version: selectedVersionId,
      focus: studyFocus, tab: scenarioCardSubTab, campaign: preferredCampaignId ?? selectedCampaignId }, true);
  }, [isStudyStudioMode, selectedScenario?.scenario_id, selectedVersionId, detailPending, preferredCampaignId,
    selectedCampaignId, studyFocus, scenarioCardSubTab, write]);

  const handleBackToCatalog = useCallback(() => navigate({ view: activeMode }), [activeMode, navigate]);
  const handleOpenRunInQueue = useCallback((run: string | null) => navigate({ view: "queue", run }), [navigate]);
  const handleSelectLeftSection = useCallback((section: LeftSectionId) => {
    if (section === "runs") navigate({ view: "queue", run: null });
    else navigate({ view: section });
  }, [navigate]);

  const handleStartNewDraft = useCallback((mode: ScenarioMode, scope: UiScope = "interface_only") => {
    navigate(mode === "ui" ? { view: "draft", scope } : { view: "wizard" });
  }, [navigate]);

  const handleEditAsNewVersion = () => {
    if (!selectedScenario || !selectedVersionObj || detailPending) return;
    guard(async () => {
      const seq = ++detailRequestSeqRef.current;
      setDetailPending(true);
      try {
        const draft = await loadDraftFromVersion(
          selectedVersionObj,
          selectedScenario.author,
          testlabApi.readVersionFile,
          testlabApi.listVersionFiles,
        );
        if (seq !== detailRequestSeqRef.current) return;
        resetEditor();
        setEditingScenarioId(selectedScenario.scenario_id);
        setDraftState(draft);
        notify(null);
        setCenterTab("draft");
      } catch (error) {
        if (seq !== detailRequestSeqRef.current) return;
        reportProblem("Nie udało się pobrać wszystkich plików wersji. " +
          (error instanceof Error ? error.message : ""), handleEditAsNewVersion);
      } finally {
        if (seq === detailRequestSeqRef.current) setDetailPending(false);
      }
    });
  };

  const cancelDraft = () => {
    if (editingScenarioId && selectedScenario) {
      navigate({ view: "scenario", scenario: selectedScenario.scenario_id, version: selectedVersionId, tab: scenarioCardSubTab });
    } else {
      handleBackToCatalog();
    }
  };

  const refreshPortal = useCallback(async (initial = false) => {
    const sequence = ++portalSequence.current;
    if (!initial) {
      refreshRuns();
      refreshStudyRuns();
      setManagementRevision(n => n + 1);
    }
    const current = () => sequence === portalSequence.current;
    setSupportErrors([]);
    // Optional services publish independently. A slow inventory must not delay the catalog.
    async function support<T>(label: string, request: Promise<T>, apply: (data: T) => void, unavailable?: () => void) {
      try {
        const data = await request;
        if (current()) apply(data);
      } catch {
        if (!current()) return;
        unavailable?.();
        setSupportErrors(prev => [...prev, label]);
      }
    }
    void support("stan Hubu", testlabApi.getStatus(), setStatus);
    void support("wykonawcy", testlabApi.listWorkers(), data => {
      setWorkers(data);
      setWorkersReady(true);
    }, () => {
      setWorkersReady(false);
      setWorkers([]);
    });
    void support("repozytorium", testlabApi.getRemoteStatus(), setRemoteStatus);
    void support("stacje robocze", testlabApi.listProvisionerCheckouts(), data => {
      setProvisionerAvailable(data.available);
      setProvisionerReason(data.reason);
      setCheckouts(data.checkouts);
      if (data.nodes) setRunnerNodes(data.nodes);
      else void support("lista stacji", testlabApi.listRunnerNodes(), setRunnerNodes);
    }, () => {
      setProvisionerAvailable(false);
      setProvisionerReason("Nie udało się odczytać listy stacji.");
      setCheckouts([]);
      setRunnerNodes([]);
    });
    const buildsSeq = ++buildsRequestSeq.current;
    void support("zbudowane wersje", testlabApi.listProvisionerBuilds(), data => {
      if (buildsSeq !== buildsRequestSeq.current) return;
      setProvisionSlots([...data.slots]);
      setBuildInventories([...data.inventories]);
    });

    try {
      const [envData, scenarioData] = await Promise.all([
        testlabApi.listEnvironments(),
        testlabApi.listScenarios({ include_freshness: true, ref_name: "master" }),
      ]);
      if (!current()) return;
      setPortalError(null);
      setEnvironments(envData);
      setScenarios(scenarioData);
      setSelectedScenario(prev => {
        if (!prev) return prev;
        const freshItem = scenarioData.find(s => s.scenario_id === prev.scenario_id);
        return freshItem ? { ...prev, freshness: freshItem.freshness ?? prev.freshness } : prev;
      });
      setHistoryRefreshNonce(n => n + 1);
      setSelectedEnvId(prev => envData.some(env => env.environment_id === prev)
        ? prev : resolvePreferredEnvironmentId(envData, activeModeRef.current, prev));
      setInitialPortalLoaded(true);
    } catch (error) {
      if (!current() || (error instanceof ApiClientError && error.status === 401 && error.code === "AUTH_REQUIRED")) return;
      setPortalError("Nie udało się odświeżyć danych Hubu. " + (error instanceof Error ? error.message : ""));
    }
  }, [refreshRuns, refreshStudyRuns]);

  // Management history is only needed when the corresponding view is open.
  useEffect(() => {
    if (!isAuthReady || (centerTab !== "suites" && centerTab !== "schedules")) return;
    let active = true;
    setManagementError(null);
    void Promise.all([
      testlabApi.listSuites(),
      testlabApi.listPipelines(),
      centerTab === "schedules" ? testlabApi.listSchedules() : null,
      centerTab === "suites" ? testlabApi.listSuiteRuns() : null,
      centerTab === "suites" ? testlabApi.listPipelineRuns() : null,
    ]).then(([nextSuites, nextPipelines, nextSchedules, nextSuiteRuns, nextPipelineRuns]) => {
      if (!active) return;
      setSuites(nextSuites);
      setPipelines(nextPipelines);
      if (nextSchedules) setSchedules(nextSchedules);
      if (nextSuiteRuns) setSuiteRuns(nextSuiteRuns);
      if (nextPipelineRuns) setPipelineRuns(nextPipelineRuns);
    }).catch(error => {
      if (active) setManagementError("Nie udało się pobrać danych tego widoku. " +
        (error instanceof Error ? error.message : ""));
    });
    return () => { active = false; };
  }, [centerTab, isAuthReady, managementRevision]);

  const markSessionExpired = useCallback(() => {
    accessRequest.current++;
    buildsRequestSeq.current++;
    setRetryId(null);
    setCancelRequest(null);
    setTokensModalOpen(false);
    setHubUpdateModalOpen(false);
    setHubUpdateStatus(null);
    setProvisionSlots([]);
    setBuildInventories([]);
    setCleaningNodeId(null);
    setEvictingSlotKey(null);
    setResettingHistory(false);
    setAuthStatus((prev) => ({
      auth_mode: "github_oauth",
      authenticated: false,
      user: null,
      actor: null,
      is_admin: false,
      github_repo: prev?.github_repo ?? null,
      public_origin: prev?.public_origin ?? null,
    }));
    setAuthError("Sesja wygasła — zaloguj się ponownie przez GitHub.");
  }, []);

  useEffect(() => {
    setApiUnauthorizedHandler(markSessionExpired);
    return () => setApiUnauthorizedHandler(null);
  }, [markSessionExpired]);

  const checkAuthStatus = useCallback(async () => {
    setAuthLoading(true);
    setAuthInitFailed(false);
    try {
      const st = await testlabApi.getAuthStatus();
      if (st.authenticated && st.auth_mode === "github_oauth") {
        const view = takeLoginRoute(window.location.search);
        if (view) window.history.replaceState(window.history.state, "", window.location.pathname + view);
      }
      setAuthStatus(st);
      setAuthError(null);
    } catch {
      setConnected(false);
      setAuthInitFailed(true);
    } finally {
      setAuthLoading(false);
    }
  }, []);


  useEffect(() => {
    void checkAuthStatus();
  }, [checkAuthStatus]);

  useEffect(() => {
    if (!isAuthReady || !authStatus?.is_admin) return;
    void testlabApi.getHubUpdateStatus().then(setHubUpdateStatus).catch(() => {});
  }, [isAuthReady, authStatus?.is_admin, remoteStatus?.master?.commit_sha]);

  useEffect(() => {
    if (!isAuthReady) return;
    void refreshPortal(true);
    return () => { portalSequence.current++; };
  }, [isAuthReady, refreshPortal]);

  // Roles can change without replacing the session cookie. Keep the editor mounted during revalidation.
  const refreshAccess = useCallback(async (manual = false) => {
    const request = ++accessRequest.current;
    try {
      const session = await testlabApi.getAuthStatus();
      if (request !== accessRequest.current) return;
      if ((session.auth_mode === "github_oauth" && !session.authenticated) ||
        session.user?.user_id !== authStatus?.user?.user_id || session.actor !== authStatus?.actor) {
        markSessionExpired();
        return;
      }
      if (!session.is_admin) {
        setHubUpdateModalOpen(false);
        setHubUpdateStatus(null);
      }
      if (portalReadOnly(session)) {
        setRetryId(null);
        setCancelRequest(null);
      }
      setAuthStatus(session);
    } catch {
      if (manual && request === accessRequest.current) {
        reportProblem("Nie udało się potwierdzić uprawnień. Odśwież dane ponownie.");
      }
    }
  }, [authStatus?.actor, authStatus?.user?.user_id, markSessionExpired, reportProblem]);

  const refreshWorkspace = useCallback(() => {
    void refreshAccess(true);
    void refreshPortal();
  }, [refreshAccess, refreshPortal]);

  // Global live SSE subscription so queue, status bar, runs, events, and pipeline runs update automatically.
  useEffect(() => {
    if (!isAuthReady || typeof EventSource === "undefined") return;
    setConnected(null);
    const es = new EventSource("/api/stream?snapshot=0");
    setStream(es);
    let opened = false;
    es.onopen = () => {
      setConnected(true);
      if (opened) {
        void refreshAccess();
        void refreshPortal();
      }
      opened = true;
    };
    es.onerror = () => {
      setConnected(false);
      if (authStatus?.auth_mode === "github_oauth") void refreshAccess();
    };

    let statusTimer: number | undefined;
    const onRunUpdated = (ev: MessageEvent) => {
      try {
        const msg = JSON.parse(ev.data) as PortalStreamMessage;
        const updatedRun = (msg.payload as { run?: LabRunRecord }).run;
        if (!updatedRun) return;
        patchRun(updatedRun);
        patchStudyRun(updatedRun);
        if (statusTimer === undefined) {
          statusTimer = window.setTimeout(() => {
            statusTimer = undefined;
            void testlabApi.getStatus().then(data => { if (!disposed) setStatus(data); }).catch(() => {});
          }, 350);
        }
        if (updatedRun.status === "completed" || updatedRun.status === "cancelled") onRemoteUpdated();
      } catch {
        // Ignore.
      }
    };

    const onPipelineRunUpdated = (ev: MessageEvent) => {
      try {
        const msg = JSON.parse(ev.data) as PortalStreamMessage;
        const pr = (msg.payload as { pipeline_run?: PipelineRunRecord }).pipeline_run;
        if (!pr) return;
        setPipelineRuns((prev) => {
          const exists = prev.some((p) => p.pipeline_run_id === pr.pipeline_run_id);
          return exists
            ? prev.map((p) => (p.pipeline_run_id === pr.pipeline_run_id ? pr : p))
            : [pr, ...prev];
        });
      } catch {
        // Ignore.
      }
    };

    const onSuiteRunUpdated = (ev: MessageEvent) => {
      try {
        const msg = JSON.parse(ev.data) as PortalStreamMessage;
        const sr = (msg.payload as { suite_run?: SuiteRunRecord }).suite_run;
        if (!sr) return;
        setSuiteRuns((prev) => {
          const exists = prev.some((s) => s.suite_run_id === sr.suite_run_id);
          return exists
            ? prev.map((s) => (s.suite_run_id === sr.suite_run_id ? sr : s))
            : [sr, ...prev];
        });
      } catch {
        // Ignore.
      }
    };

    let disposed = false;
    let remoteRefreshTimer: ReturnType<typeof setTimeout> | null = null;
    let remoteRefreshInFlight = false;
    let remoteRefreshPending = false;
    const flushRemoteRefresh = () => {
      if (disposed) return;
      if (remoteRefreshInFlight) {
        remoteRefreshPending = true;
        return;
      }
      remoteRefreshInFlight = true;
      remoteRefreshPending = false;
      void Promise.all([
        testlabApi.getRemoteStatus().then((data) => {
          if (!disposed) setRemoteStatus(data);
        }).catch(() => {}),
        testlabApi
          .listScenarios({ include_freshness: true, ref_name: "master" })
          .then((freshScenarios) => {
            if (disposed) return;
            setScenarios(freshScenarios);
            setSelectedScenario((prev) => {
              if (!prev) return prev;
              const match = freshScenarios.find((s) => s.scenario_id === prev.scenario_id);
              return match ? { ...prev, freshness: match.freshness ?? prev.freshness } : prev;
            });
          })
          .catch(() => {}),
      ]).finally(() => {
        remoteRefreshInFlight = false;
        if (disposed) return;
        setHistoryRefreshNonce((n) => n + 1);
        if (remoteRefreshPending) {
          remoteRefreshPending = false;
          remoteRefreshTimer = setTimeout(flushRemoteRefresh, 400);
        }
      });
    };

    const onRemoteUpdated = () => {
      if (disposed) return;
      if (remoteRefreshTimer !== null) {
        clearTimeout(remoteRefreshTimer);
      }
      remoteRefreshTimer = setTimeout(() => {
        remoteRefreshTimer = null;
        flushRemoteRefresh();
      }, 400);
    };

    const onCampaignUpdated = (ev: MessageEvent) => {
      try {
        const msg = JSON.parse(ev.data) as PortalStreamMessage;
        const camp = (msg.payload as { campaign?: ComparisonCampaignRecord }).campaign;
        if (camp) {
          setCampaignRefreshNonce((n) => n + 1);
        }
      } catch {
        // Ignore malformed SSE payload.
      }
    };

    let buildsRefreshTimer: ReturnType<typeof setTimeout> | null = null;
    const onBuildsOrSlotsUpdated = () => {
      if (disposed) return;
      if (buildsRefreshTimer !== null) {
        clearTimeout(buildsRefreshTimer);
      }
      buildsRefreshTimer = setTimeout(() => {
        buildsRefreshTimer = null;
        if (disposed) return;
        const seq = ++buildsRequestSeq.current;
        void testlabApi
          .listProvisionerBuilds()
          .then((data) => {
            if (disposed || seq !== buildsRequestSeq.current) return;
            setProvisionSlots([...data.slots]);
            setBuildInventories([...data.inventories]);
          })
          .catch(() => {});
      }, 300);
    };

    es.addEventListener("run.updated", onRunUpdated as EventListener);
    es.addEventListener("pipeline_run.updated", onPipelineRunUpdated as EventListener);
    es.addEventListener("suite_run.updated", onSuiteRunUpdated as EventListener);
    es.addEventListener("remote.updated", onRemoteUpdated as EventListener);
    es.addEventListener("campaign.updated", onCampaignUpdated as EventListener);
    es.addEventListener("provisioner.slots_updated", onBuildsOrSlotsUpdated as EventListener);
    es.addEventListener("provisioner.builds_updated", onBuildsOrSlotsUpdated as EventListener);

    return () => {
      disposed = true;
      window.clearTimeout(statusTimer);
      if (remoteRefreshTimer !== null) {
        clearTimeout(remoteRefreshTimer);
      }
      if (buildsRefreshTimer !== null) {
        clearTimeout(buildsRefreshTimer);
      }
      es.close();
      setStream(null);
    };
  }, [authStatus?.auth_mode, isAuthReady, patchRun, patchStudyRun, refreshAccess, refreshPortal]);

  // One revision-scoped list feeds the tree, DAG and both results views.
  useEffect(() => {
    if (!isAuthReady || !campaignScenario || !campaignVersion) return;
    let cancelled = false;
    const scope = { scenarioId: campaignScenario, versionId: campaignVersion };
    void testlabApi.listStudyCampaigns(campaignScenario, 20, campaignVersion)
      .then(page => cancelled ? [] : resolveCampaignList(
        page, campaignScenario, campaignVersion, preferredCampaignId, testlabApi.getCampaignDetail,
      ))
      .then((list) => {
        if (cancelled) return;
        setStudyCampaigns(list);
        // Keep the inspected campaign stable when a live refresh discovers a newer one.
        setSelectedCampaignId(current => current ?? list[0]?.campaign_id ?? null);
        setCampaignLoad({ ...scope, error: null });
      })
      .catch((err) => {
        if (cancelled) return;
        setStudyCampaigns([]);
        setCampaignLoad({ ...scope, error: err instanceof Error ? err.message : String(err) });
      });
    return () => { cancelled = true; };
  }, [isAuthReady, campaignScenario, campaignVersion, preferredCampaignId, campaignRefreshNonce, historyRefreshNonce]);

  const handleCloseTokensModal = useCallback(() => {
    setTokensModalOpen(false);
  }, []);

  const handleLogout = useCallback(async () => {
    accessRequest.current++;
    try {
      await testlabApi.logout();
    } catch {
      // Ignore logout transport errors and still refresh auth status.
    }
    setRetryId(null);
    setCancelRequest(null);
    setTokensModalOpen(false);
    setHubUpdateModalOpen(false);
    setHubUpdateStatus(null);
    setStatus(null);
    setEnvironments([]);
    setScenarios([]);
    portalSequence.current++;
    setInitialPortalLoaded(false);
    setSupportErrors([]);
    setWorkersReady(false);
    setWorkers([]);
    setSuites([]);
    setSuiteRuns([]);
    setPipelines([]);
    setPipelineRuns([]);
    setSchedules([]);
    setRemoteStatus(null);
    setRunnerNodes([]);
    setCheckouts([]);
    buildsRequestSeq.current++;
    setProvisionSlots([]);
    setBuildInventories([]);
    setCleaningNodeId(null);
    setEvictingSlotKey(null);
    setResettingHistory(false);
    setSelectedScenario(null);
    setSelectedVersionId(null);
    setSelectedRunId(null);
    setDraftState(createNeutralDraftState("solver_headless"));
    setDraftDirty(false);
    setEditingScenarioId(null);
    try {
      const st = await testlabApi.getAuthStatus();
      setAuthStatus(st);
      setAuthError(null);
    } catch {
      setAuthStatus((prev) =>
        prev
          ? { ...prev, authenticated: false, user: null, actor: null, is_admin: false }
          : null,
      );
    }
  }, []);

  const handleDraftChange = useCallback((next: DraftFormState) => {
    setDraftState(next);
    setDraftDirty(true);
    draftIdemKeyRef.current = null;
  }, []);

  const handleSaveDraft = async () => {
    if (savingDraft) return;
    setDraftError(null);
    setDraftIssues([]);

    const payload = buildDraftPayloadFromForm(draftState);
    if (!payload.entrypoint_source?.trim()) {
      setDraftError("Uzupełnij plik startowy przed zapisaniem wersji.");
      return;
    }
    const localValidation = validateScenarioDraftInput(payload);
    if (!localValidation.ok) {
      setDraftError("Popraw błędy walidacji manifestu testlab/v1 przed zapisem.");
      setDraftIssues(localValidation.errors);
      return;
    }

    // Generate one idempotency key per operator save intent and reuse across retries until resolved.
    if (!draftIdemKeyRef.current) {
      draftIdemKeyRef.current = createClientIdempotencyKey(
        editingScenarioId ? `ver-${editingScenarioId}` : `draft-${payload.scenario_id}`,
      );
    }
    const idemKey = draftIdemKeyRef.current;

    setSavingDraft(true);
    try {
      const { scenario: saved, version } = editingScenarioId
        ? await testlabApi.createScenarioVersion(editingScenarioId, payload, idemKey)
        : await testlabApi.createScenarioDraft(payload, idemKey);

      draftIdemKeyRef.current = null;
      setScenarios((prev) => upsertScenarioRecord(prev, saved));
      showStudy(saved, { view: "scenario", scenario: saved.scenario_id, version: version.version_id }, true);
      notify(`Zapisano wersję ${version.version_id}.`);
      await refreshPortal();
    } catch (error) {
      if (error instanceof ApiClientError) {
        if (error.status >= 400 && error.status < 500 && error.status !== 409) {
          draftIdemKeyRef.current = null;
        }
        setDraftError(error.message);
        setDraftIssues(error.issues);
      } else {
        setDraftError(error instanceof Error ? error.message : "Nie udało się zapisać szkicu.");
      }
    } finally {
      setSavingDraft(false);
    }
  };

  const handleSyncRemote = useCallback(async () => {
    if (syncingRemote) return;
    setSyncingRemote(true);
    try {
      const res = await testlabApi.syncRemote();
      notify(
        `Zsynchronizowano remote (${res.summary.refs_synced} gałęzi, ${res.summary.prs_synced} PR, ${res.summary.diffs_synced} diffów, ${res.summary.ci_reports_ingested} raportów CI).`,
      );
      await refreshPortal();
    } catch (error) {
      reportProblem(
        error instanceof Error
          ? `Błąd synchronizacji remote: ${error.message}`
          : "Błąd synchronizacji remote.",
      );
    } finally {
      setSyncingRemote(false);
    }
  }, [refreshPortal, syncingRemote]);

  const handleRerunImpacted = useCallback(
    async (options: MatrixRunSelection) => {
      if (rerunningImpacted) return;
      setRerunningImpacted(true);
      notify(null);
      try {
        const res = await testlabApi.rerunImpactedScenarios({
          ref_name: options.refName || "master",
          include_never_run: options.includeNeverRun,
          scenario_ids: options.ids,
          expected_head_sha: options.head,
          force_rerun: false,
        });
        const skipped = res.skipped.length;
        notify(
          `Zlecono ${res.enqueued.length} z ${options.ids.length} testów na gałęzi ${res.ref_name}.` +
            (skipped ? ` Pominięto ${skipped}. ${res.skipped[0]?.reason ?? ""}` : ""),
          skipped ? "warn" : res.enqueued.length ? "ok" : "info",
        );
        await refreshPortal();
      } catch (error) {
        reportProblem(
          error instanceof Error
            ? `Błąd masowego ponowienia: ${error.message}`
            : "Błąd masowego ponowienia.",
        );
      } finally {
        setRerunningImpacted(false);
      }
    },
    [refreshPortal, rerunningImpacted],
  );

  async function submitRun(input: Parameters<typeof testlabApi.enqueueRun>[0]) {
    if (writing) return;
    if (editing) {
      notify("Zapisz lub odrzuć zmiany przed uruchomieniem zapisanej wersji.", "warn");
      return;
    }
    setQueueingRun(true);
    notify(null);
    try {
      const request = { ...input, requested_by: authStatus?.actor ?? "operator" };
      const signature = JSON.stringify(request);
      if (runIdemRef.current?.signature !== signature) {
        runIdemRef.current = { signature, key: createClientIdempotencyKey("run-" + input.scenario_id) };
      }
      const res = await testlabApi.enqueueRun({ ...request, idempotency_key: runIdemRef.current.key });
      runIdemRef.current = null;
      patchRun(res.run);
      void visitRef.current({ view: "queue", run: res.lab_run_id });
      setBottomTab("events");
      const sha = res.run.requested_commit_sha ?? res.run.target_commit;
      const label = res.lab_run_id + (sha ? " · " + sha.slice(0, 8) : "");
      if (res.dedup_status === "cache_hit") {
        notify("Otworzono zapisany wynik " + label + ".");
      } else if (res.dedup_status === "in_progress") {
        notify("Otworzono trwające uruchomienie " + label + ".");
      } else {
        const env = environments.find(e => e.environment_id === res.run.environment_id);
        notify(`Zlecono ${label} w środowisku ${env?.name ?? res.run.environment_id}.`);
      }
      await refreshPortal();
    } catch (error) {
      if (error instanceof ApiClientError && error.status >= 400 && error.status < 500) {
        runIdemRef.current = null;
      }
      reportProblem(error instanceof Error ? `Błąd kolejkowania: ${error.message}` : "Błąd kolejkowania.");
    } finally {
      setQueueingRun(false);
    }
  }

  function runStudy(versionId: string, branchHead = false) {
    const version = selectedScenario?.versions.find(v => v.version_id === versionId);
    if (!selectedScenario || !version) {
      reportProblem("Nie znaleziono wybranej wersji scenariusza.");
      return;
    }
    const rev = buildTargetRevisionPayload(branchHead ? {
      ...createDefaultTargetRevision(),
      kind: targetRevision.kind === "branch" ? "branch" : "latest_remote_master",
      refName: targetRevision.refName,
    } : targetRevision, checkouts);
    const lane = targetRevision.requestedLane || version.requested_lane || null;
    const profile = lane === "fdm_gpu" || lane === "fem_gpu"
      ? version.profile.includes("gpu") ? version.profile : "fullmag-solver-gpu"
      : (lane === "fdm_cpu" || lane === "fem_cpu") && version.profile.includes("gpu")
        ? "fullmag-solver" : version.profile;
    const env = resolveCompatibleEnvironment(environments, version.mode, profile, selectedEnvId, version.target);
    if (!env) {
      reportProblem(`Brak zgodnego środowiska dla profilu „${profile}”. Wybierz dostępne środowisko.`);
      return;
    }
    setSelectedEnvId(env.environment_id);
    void submitRun({
      ...rev,
      scenario_id: selectedScenario.scenario_id,
      version_id: version.version_id,
      environment_id: env.environment_id,
      requested_profile: profile,
      requested_lane: lane,
      provision_mode: env.capabilities.includes("fullmag-checkout-provision") ? provisionMode : null,
    });
  }

  const handleCancelRun = useCallback(
    async (labRunId: string) => {
      try {
        await testlabApi.cancelRun(labRunId);
        notify(`Zarejestrowano anulowanie uruchomienia ${labRunId}.`);
        await refreshPortal();
      } catch (error) {
        reportProblem(
          error instanceof Error ? `Błąd anulowania: ${error.message}` : "Błąd anulowania.",
        );
      }
    },
    [refreshPortal],
  );

  const handleVerifyVersion = useCallback(
    async (versionId: string) => {
      setQueueingRun(true);
      notify(null);
      try {
        const qual = await testlabApi.startVersionQualification(versionId, {
          requested_by: "operator",
        });
        notify(
          `Uruchomiono kwalifikację ${qual.qualification_id} (${qual.required_passes}× RUN) dla ${versionId}.`,
        );
        await refreshPortal();
        if (selectedScenario) {
          const updated = await testlabApi.getScenario(selectedScenario.scenario_id, "master");
          setSelectedScenario(current => current?.scenario_id === updated.scenario_id ? updated : current);
        }
      } catch (error) {
        reportProblem(
          error instanceof Error ? `Błąd kwalifikacji: ${error.message}` : "Błąd kwalifikacji.",
        );
      } finally {
        setQueueingRun(false);
      }
    },
    [refreshPortal, selectedScenario],
  );

  const handleActivateVersion = useCallback(
    async (versionId: string, criteriaApproved: boolean) => {
      setQueueingRun(true);
      notify(null);
      try {
        const res = await testlabApi.activateScenarioVersion(versionId, {
          expected_previous_version_id: selectedScenario?.active_version_id ?? null,
          criteria_review_approved: criteriaApproved,
          actor: "operator",
        });
        setSelectedScenario(res.scenario);
        setSelectedVersionId(versionId);
        notify(`Aktywowano wersję ${versionId}.`);
        await refreshPortal();
      } catch (error) {
        reportProblem(
          error instanceof Error ? `Błąd aktywacji: ${error.message}` : "Błąd aktywacji.",
        );
      } finally {
        setQueueingRun(false);
      }
    },
    [refreshPortal, selectedScenario],
  );

  const handleRollbackVersion = useCallback(async () => {
    if (!selectedScenario) return;
    setQueueingRun(true);
    notify(null);
    try {
      const res = await testlabApi.rollbackScenarioVersion(selectedScenario.scenario_id, {
        expected_previous_version_id: selectedScenario.active_version_id,
        actor: "operator",
      });
      setSelectedScenario(res.scenario);
      setSelectedVersionId(res.scenario.active_version_id);
      notify(
        `Cofnięto aktywną wersję do ${res.scenario.active_version_id ?? "poprzedniej"}.`,
      );
      await refreshPortal();
    } catch (error) {
      reportProblem(
        error instanceof Error ? `Błąd rollbacku: ${error.message}` : "Błąd rollbacku.",
      );
    } finally {
      setQueueingRun(false);
    }
  }, [refreshPortal, selectedScenario]);

  const handleDeleteScenario = useCallback(
    async (scenarioId: string) => {
      setQueueingRun(true);
      notify(null);
      try {
        const res = await testlabApi.deleteScenario(scenarioId);
        if (selectedScenario?.scenario_id === scenarioId) {
          setSelectedScenario(null);
          setSelectedVersionId(null);
          setStudioOpen(false);
          setDefinitionDirty(false);
          setPlanDirty(false);
          write({ view: selectedScenario.mode }, true);
        }
        notify(
          `Usunięto scenariusz '${scenarioId}' (oraz ${res.removed_runs} powiązanych uruchomień).`,
        );
        await refreshPortal();
      } catch (error) {
        reportProblem(
          error instanceof Error ? `Błąd usuwania: ${error.message}` : "Błąd usuwania scenariusza.",
        );
      } finally {
        setQueueingRun(false);
      }
    },
    [refreshPortal, selectedScenario],
  );

  const handleRerunCampaignOnCommit = useCallback(
    async (commitSha: string) => {
      if (!selectedScenario || queueingRun) return;
      setQueueingRun(true);
      notify(null);
      try {
        const activeVer =
          selectedScenario.versions.find((v) => v.version_id === selectedVersionId) ??
          selectedScenario.latest_version;
        const variants =
          activeVer.default_variants && activeVer.default_variants.length > 0
            ? activeVer.default_variants
            : createDefaultStudyVariants();
        const campaign = await testlabApi.createStudyCampaign(selectedScenario.scenario_id, {
          title: `Seria na ${commitSha.slice(0, 7)}`,
          version_id: activeVer.version_id,
          target_ref_kind: "commit_sha",
          target_commit: commitSha,
          variants,
          include_mumax3_oracle: activeVer.source_kind === "mx3",
        });
        setStudyCampaigns((prev) => [campaign, ...prev.filter((c) => c.campaign_id !== campaign.campaign_id)]);
        setSelectedCampaignId(campaign.campaign_id);
        setStudyFocus({ kind: "dag", nodeId: null });
        setScenarioCardSubTab("dag");
        setCampaignRefreshNonce((n) => n + 1);
        notify(
          `Zakolejkowano kampanię ${campaign.campaign_id} na rewizji ${commitSha.slice(0, 7)} (${campaign.execution_summary.total} zadań).`,
        );
        await refreshPortal();
      } catch (err) {
        reportProblem(
          err instanceof Error
            ? `Błąd uruchomienia serii na commicie: ${err.message}`
            : "Błąd uruchomienia serii na commicie.",
        );
      } finally {
        setQueueingRun(false);
      }
    },
    [queueingRun, refreshPortal, selectedScenario, selectedVersionId],
  );

  const saveDraftRef = useRef(handleSaveDraft);
  saveDraftRef.current = handleSaveDraft;
  useEffect(() => {
    if (!isAuthReady) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || document.querySelector("dialog[open]")) return;
      if (!readOnly && (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s" && centerTab === "draft") {
        event.preventDefault();
        void saveDraftRef.current();
        return;
      }
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setPaletteOpen((open) => !open);
        return;
      }
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "b") {
        event.preventDefault();
        toggleNavigation();
        return;
      }
      if (event.altKey && !event.ctrlKey && !event.metaKey && event.key === "1") {
        event.preventDefault();
        handleSelectLeftSection("solver_headless");
        return;
      }
      if (event.altKey && !event.ctrlKey && !event.metaKey && event.key === "2") {
        event.preventDefault();
        handleSelectLeftSection("ui");
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [centerTab, handleSelectLeftSection, isAuthReady, readOnly, toggleNavigation]);

  const paletteActions: readonly CommandPaletteAction[] = useMemo(
    () => [
      {
        id: "mode-solver",
        label: "Badania i testy",
        detail: "Alt+1",
        onRun: () => {
          handleSelectLeftSection("solver_headless");
        },
      },
      {
        id: "mode-ui",
        label: "Testy interfejsu",
        detail: "Alt+2",
        onRun: () => {
          handleSelectLeftSection("ui");
        },
      },
      {
        id: "new-solver",
        requiresWrite: true,
        label: "Nowe badanie",
        detail: "scenario.py",
        onRun: () => handleStartNewDraft("solver_headless"),
      },
      {
        id: "new-ui-only",
        requiresWrite: true,
        label: "Nowy test interfejsu",
        detail: "scenario.spec.ts",
        onRun: () => handleStartNewDraft("ui", "interface_only"),
      },
      {
        id: "new-ui-solver",
        requiresWrite: true,
        label: "Nowy test interfejsu z solverem",
        detail: "scenario.spec.ts",
        onRun: () => handleStartNewDraft("ui", "interface_and_solver"),
      },
      {
        id: "open-matrix",
        label: "Macierz regresji",
        detail: "Wyniki",
        onRun: () => {
          handleSelectLeftSection("matrix");
        },
      },
      {
        id: "sync-remote",
        requiresWrite: true,
        label: "Synchronizuj zdalne repozytorium (origin/master, PR, CI)",
        detail: "GitHub",
        onRun: () => void handleSyncRemote(),
      },
      {
        id: "open-queue",
        label: "Otwórz kolejkę i uruchomienia",
        detail: "Historia",
        onRun: () => {
          handleOpenRunInQueue(null);
        },
      },
      {
        id: "open-tokens",
        label: "Stacje robocze i tokeny API",
        detail: "Tokeny",
        onRun: () => setTokensModalOpen(true),
      },
      {
        id: "suites", label: "Zestawy i potoki", detail: "Wykonanie", onRun: () => handleSelectLeftSection("suites"),
      },
      {
        id: "schedules", label: "Harmonogramy", detail: "Wykonanie", onRun: () => handleSelectLeftSection("schedules"),
      },
      {
        id: "environments", label: "Środowiska", detail: "Wykonanie", onRun: () => handleSelectLeftSection("environments"),
      },
      {
        id: "toggle-theme",
        label: "Przełącz motyw",
        detail: theme === "dark" ? "Na jasny" : "Na ciemny",
        onRun: toggleTheme,
      },
    ].filter(action => !readOnly || !action.requiresWrite),
    [readOnly, handleStartNewDraft, handleSyncRemote, handleSelectLeftSection, handleOpenRunInQueue, theme, toggleTheme],
  );

  const freshnessSummary = useMemo(
    () => summarizeFreshnessCounts(scenarios),
    [scenarios],
  );

  // Automatically align selected environment with the currently viewed scenario's target_key & profile.
  useEffect(() => {
    if (!isStudyStudioMode || !selectedVersionObj || environments.length === 0) return;
    const matched = resolveCompatibleEnvironment(
      environments,
      selectedVersionObj.mode,
      selectedVersionObj.profile,
      selectedEnvId,
      selectedVersionObj.target,
    );
    if (matched && matched.environment_id !== selectedEnvId) {
      setSelectedEnvId(matched.environment_id);
    }
  }, [environments, selectedEnvId, selectedVersionObj, isStudyStudioMode]);

  const handleSelectBuiltCommit = useCallback((commitSha: string) => {
    const clean = commitSha.trim().toLowerCase();
    setTargetRevision((prev) => ({
      ...prev,
      kind: "commit_sha",
      commitSha: clean,
    }));
    notify(`Ustawiono cel rewizji na zbudowaną wersję ${clean.slice(0, 8)}.`);
  }, [notify]);

  const handleEvictProvisionerSlot = useCallback(async (slotId: string, nodeId: string) => {
    const key = `${nodeId}:${slotId}`;
    setEvictingSlotKey(key);
    try {
      await testlabApi.evictProvisionerSlot(slotId, nodeId);
      notify(`Zlecono zwolnienie slotu ${slotId} na stacji '${nodeId}'.`);
      const seq = ++buildsRequestSeq.current;
      void testlabApi.listProvisionerBuilds().then((data) => {
        if (seq !== buildsRequestSeq.current) return;
        setProvisionSlots([...data.slots]);
        setBuildInventories([...data.inventories]);
      }).catch(() => {});
    } catch (error) {
      reportProblem(
        `Nie udało się zwolnić slotu ${slotId}. ${error instanceof Error ? error.message : ""}`,
      );
    } finally {
      setEvictingSlotKey((prev) => (prev === key ? null : prev));
    }
  }, [notify, reportProblem]);

  const handleCleanupBuildCache = useCallback(async (nodeId: string) => {
    setCleaningNodeId(nodeId);
    try {
      await testlabApi.triggerBuildCacheCleanup(nodeId, 3);
      notify(`Zlecono sprzątanie pamięci podręcznej na stacji '${nodeId}' (limit: max 3 zbudowane wersje).`);
      const seq = ++buildsRequestSeq.current;
      void testlabApi.listProvisionerBuilds().then((data) => {
        if (seq !== buildsRequestSeq.current) return;
        setProvisionSlots([...data.slots]);
        setBuildInventories([...data.inventories]);
      }).catch(() => {});
    } catch (error) {
      reportProblem(
        `Nie udało się zlecić sprzątania pamięci podręcznej. ${error instanceof Error ? error.message : ""}`,
      );
    } finally {
      setCleaningNodeId((prev) => (prev === nodeId ? null : prev));
    }
  }, [notify, reportProblem]);

  const handleResetExecutionHistory = useCallback(async () => {
    setResettingHistory(true);
    try {
      const res = await testlabApi.resetExecutionHistory();
      const beforeMb =
        res.report.db_size_before_bytes !== null
          ? `${(res.report.db_size_before_bytes / (1024 * 1024)).toFixed(1)} MiB`
          : "—";
      const afterMb =
        res.report.db_size_after_bytes !== null
          ? `${(res.report.db_size_after_bytes / (1024 * 1024)).toFixed(1)} MiB`
          : "—";
      notify(
        `Wyczyszczono historię uruchomień i skompaktowano bazę (${beforeMb} → ${afterMb}). Scenariusze, użytkownicy i tokeny zostały zachowane.`,
      );
      setStudyCampaigns([]);
      setSelectedDagNode(null);
      refreshWorkspace();
    } catch (error) {
      reportProblem(
        `Nie udało się wyczyścić historii uruchomień. ${error instanceof Error ? error.message : ""}`,
      );
    } finally {
      setResettingHistory(false);
    }
  }, [notify, refreshWorkspace, reportProblem]);

  const handleRunBatch = useCallback(async (request: BatchRunRequest) => {
    setBatchQueueing(true);
    try {
      const idemKey = createClientIdempotencyKey("batch");
      const res = await testlabApi.runBatch(request, idemKey);
      const pin = res.resolved_commit ? ` @ ${res.resolved_commit.slice(0, 8)}` : "";
      notify(
        `Zakolejkowano serię ${formatPolishCount(res.runs.length, ["test", "testy", "testów"])}${pin} (wspólny build i slot).` +
          (res.skipped.length > 0 ? ` Pominięto: ${res.skipped.length}.` : ""),
      );
      void refreshPortal();
      if (res.runs[0]) {
        handleOpenRunInQueue(res.runs[0].lab_run_id);
      }
    } catch (error) {
      reportProblem(
        `Nie udało się zakolejkować serii testów. ${error instanceof Error ? error.message : ""}`,
      );
    } finally {
      setBatchQueueing(false);
    }
  }, [handleOpenRunInQueue, notify, refreshPortal, reportProblem]);

  if (authLoading) {
    return (
      <div className="tl-auth-gate" data-testid="auth-loading-gate">
        <div className="tl-auth-card" style={{ textAlign: "center" }}>
          <h1 className="tl-auth-title"><Brand /></h1>
          <p className="tl-auth-subtitle">Sprawdzanie sesji zespołu…</p>
        </div>
      </div>
    );
  }

  if (authInitFailed) {
    return (
      <div className="tl-auth-gate" data-testid="auth-network-error-gate">
        <div className="tl-auth-card" style={{ textAlign: "center" }}>
          <h1 className="tl-auth-title"><Brand /></h1>
          <p className="tl-auth-copy">
            Nie udało się połączyć z centralnym serwerem FullMagValid. Sprawdź połączenie z siecią uczelnianą lub stan usługi Hubu.
          </p>
          <button
            type="button"
            className="fm-button fm-button--primary tl-auth-cta"
            onClick={() => void checkAuthStatus()}
          >
            Spróbuj ponownie
          </button>
        </div>
      </div>
    );
  }

  if (isAuthLocked) {
    return (
      <GitHubAuthGate
        theme={theme}
        onToggleTheme={toggleTheme}
        publicOrigin={authStatus?.public_origin ?? null}
        githubRepo={authStatus?.github_repo ?? null}
        errorMessage={authError}
      />
    );
  }

  const globalNavigation = (
    <Navigation activeSection={leftSection} collapsed={!compact && (isStudyStudioMode || !layout.leftOpen)}
      pendingQueueCount={status?.counts.queue_pending} impactedCount={freshnessSummary.needs_rerun}
      onSelectSection={section => { closeSheet(); handleSelectLeftSection(section); }} />
  );
  const tree = isStudyStudioMode && selectedScenario && selectedVersionObj && (
    <ViewBoundary>
      <StudioTools active={studyLeftTool} physical={isPhysicalSolverStudy(selectedScenario)} onSelect={setStudyLeftTool} />
      <Suspense fallback={<LoadingView />}>
        <StudyTreePanel
          activeTool={studyLeftTool}
          scenario={selectedScenario}
          version={selectedVersionObj}
          focus={studyFocus}
          liveDraft={studyLiveDraft}
          campaigns={studyCampaigns}
          activeCampaignId={selectedCampaignId}
          studyRuns={studyRuns}
          allScenarios={scenarios}
          oracleStatus={studyOracleStatus}
          onSelectFocus={handleSelectStudyFocus}
          onSelectCampaign={handleSelectCampaign}
          onSelectRun={handleOpenRunInQueue}
          onSelectScenario={loadScenarioDetail}
          onBackToCatalog={handleBackToCatalog}
          onQuickLaunchVariants={() => handleSelectStudyFocus({ kind: "variants" })}
        />
      </Suspense>
    </ViewBoundary>
  );
  const inspector = inspectorOpen && (
    <ViewBoundary>
      <InspectorTools active={inspectorTab} studio={isStudyStudioMode} onSelect={setRightSection} />
      <Suspense fallback={<LoadingView />}>
        <RightInspectorPanel
          activeTab={inspectorTab}
          scenario={isStudyStudioMode ? selectedScenario : null}
          selectedVersionId={selectedVersionId}
          selectedRun={isStudyStudioMode ? null : selectedRun}
          key={isStudyStudioMode ? selectedVersionId : selectedRun?.lab_run_id}
          environments={environments}
          onSelectVersion={handleSelectVersion}
          onSelectTab={openInspector}
          studioMode={isStudyStudioMode}
          studyFocus={studyFocus}
          onSelectStudyFocus={handleSelectStudyFocus}
          selectedDagNode={selectedDagNode}
          liveDraft={studyLiveDraft}
          targetRevision={targetRevision}
          onChangeTargetRevision={setTargetRevision}
          remoteStatus={remoteStatus}
          syncingRemote={syncingRemote}
          onSyncRemote={() => void handleSyncRemote()}
          nodes={runnerNodes}
          workers={workers}
          checkouts={checkouts}
          provisionSlots={provisionSlots}
          buildInventories={buildInventories}
          selectedEnvironmentId={selectedEnvId}
          onSelectEnvironment={setSelectedEnvId}
          provisionMode={provisionMode}
          onSelectProvisionMode={setProvisionMode}
          onOpenRun={handleOpenRunInQueue}
          onOpenYamlTab={() => handleSelectStudyFocus({ kind: "yaml" })}
        />
      </Suspense>
    </ViewBoundary>
  );

  const content = (
    readOnly && !editing && !writing && (centerTab === "wizard" || centerTab === "draft") ? (
      <section className="tl-empty-state" aria-labelledby="read-only-heading">
        <h2 id="read-only-heading">Tylko do odczytu</h2>
        <p>Możesz przeglądać scenariusze i wyniki. Tworzenie scenariuszy wymaga uprawnień do zapisu.</p>
        <button type="button" className="fm-button fm-button--secondary" onClick={handleBackToCatalog}>
          Przejdź do katalogu
        </button>
      </section>
    ) : centerTab === "wizard" ? (
      <StudyWizard
        key={draftSession}
        revisionControls={
          <TargetRevisionBar value={targetRevision} onChange={setTargetRevision}
            remoteStatus={remoteStatus} syncingRemote={syncingRemote} onSyncRemote={() => void handleSyncRemote()}
            nodes={runnerNodes} checkouts={checkouts} provisionSlots={provisionSlots}
            buildInventories={buildInventories} hideExecutionControls />
        }
        targetRevision={targetRevision}
        checkouts={checkouts}
        environments={environments}
        onCancel={cancelDraft}
        onDirtyChange={setPlanDirty}
        onBusyChange={setPlanBusy}
        onCreated={(saved, campaign, versionId) => {
          setScenarios(prev => upsertScenarioRecord(prev, saved));
          setStudyCampaigns(campaign ? [campaign] : []);
          showStudy(saved, {
            view: "scenario", scenario: saved.scenario_id, version: versionId,
            campaign: campaign?.campaign_id, tab: campaign ? "dag" : "definition",
          }, true);
          setCampaignRefreshNonce(n => n + 1);
          notify(
            campaign
              ? `Utworzono badanie '${saved.scenario_id}' i zakolejkowano kampanię ${campaign.campaign_id} (${formatPolishCount(campaign.execution_summary.total, ["zadanie", "zadania", "zadań"])}).`
              : `Zapisano badanie '${saved.scenario_id}' (${versionId}).`,
          );
          void refreshPortal();
        }}
      />
    ) : centerTab === "matrix" ? (
      <RegressionMatrixView
        freshnessSummary={initialPortalLoaded ? freshnessSummary : null}
        catalogCounts={initialPortalLoaded ? freshnessSummary : null}
        scenarios={initialPortalLoaded ? scenarios : undefined}
        remoteStatus={remoteStatus}
        syncingRemote={syncingRemote}
        rerunningImpacted={rerunningImpacted}
        refreshNonce={historyRefreshNonce}
        onSyncRemote={() => void handleSyncRemote()}
        onRerunImpacted={(opts) => void handleRerunImpacted(opts)}
        onOpenScenarioHistory={(sid) => {
          loadScenarioDetail(sid, { subTab: "history" });
        }}
        onOpenRun={handleOpenRunInQueue}
      />
    ) : centerTab === "draft" ? (
      <ScenarioDraftForm
        key={draftSession}
        state={draftState}
        editingScenarioId={editingScenarioId}
        environments={environments}
        saving={savingDraft}
        errorMessage={draftError}
        validationIssues={draftIssues}
        onChange={handleDraftChange}
        onSubmit={() => void handleSaveDraft()}
        onCancel={cancelDraft}
      />
    ) : centerTab === "queue" ? (
      <QueueView
        queue={queue}
        total={status?.counts.runs_total}
        search={runSearch}
        onSearch={setRunSearch}
        selectedRunId={selectedRunId}
        onSelectRun={handleOpenRunInQueue}
        onCancelRun={setCancelRequest}
        onRerunRun={setRetryId}
        rerunBusy={queueingRun}
        onReturn={
          studioOpen && selectedScenario
            ? () =>
                navigate({
                  view: "scenario",
                  scenario: selectedScenario.scenario_id,
                  version: selectedVersionId,
                  campaign: selectedCampaignId,
                  tab: selectedCampaignId ? "dag" : scenarioCardSubTab,
                })
            : selectedRun?.scenario_id
              ? () =>
                  navigate({
                    view: "scenario",
                    scenario: selectedRun.scenario_id,
                    version: selectedRun.version_id,
                  })
              : undefined
        }
      />
    ) : centerTab === "suites" ? (
      <SuitesPipelinesView
        scenarios={scenarios}
        suites={suites}
        suiteRuns={suiteRuns}
        pipelines={pipelines}
        pipelineRuns={pipelineRuns}
        environments={environments}
        selectedEnvId={selectedEnvId}
        onSelectEnvironment={setSelectedEnvId}
        targetRevision={targetRevision}
        onChangeTargetRevision={setTargetRevision}
        remoteStatus={remoteStatus}
        syncingRemote={syncingRemote}
        onSyncRemote={() => void handleSyncRemote()}
        nodes={runnerNodes}
        checkouts={checkouts}
        provisionSlots={provisionSlots}
        buildInventories={buildInventories}
        onRefresh={() => void refreshPortal()}
        onOpenRun={handleOpenRunInQueue}
        onNotice={notify}
        onError={reportProblem}
      />
    ) : centerTab === "schedules" ? (
      <SchedulesView
        schedules={schedules}
        scenarios={scenarios}
        suites={suites}
        pipelines={pipelines}
        selectedEnvId={selectedEnvId}
        selectedCheckout={selectedCheckout ?? checkouts.find(c => c.healthy)?.checkout_id ?? checkouts[0]?.checkout_id ?? "master"}
        onRefresh={() => void refreshPortal()}
        onNotice={notify}
        onError={reportProblem}
      />
    ) : centerTab === "environments" ? (
      <EnvironmentsView
        environments={environments}
        workers={workers}
        workersReady={workersReady}
        nodes={runnerNodes}
        provisionerAvailable={provisionerAvailable}
        provisionerReason={provisionerReason}
        checkouts={checkouts}
        provisionSlots={provisionSlots}
        buildInventories={buildInventories}
        remoteStatus={remoteStatus}
        activeTargetCommitSha={targetRevision.kind === "commit_sha" ? targetRevision.commitSha : null}
        canAdmin={Boolean(authStatus?.is_admin && !readOnly)}
        cleaningNodeId={cleaningNodeId}
        evictingSlotKey={evictingSlotKey}
        resettingHistory={resettingHistory}
        selectedCheckout={selectedCheckout}
        selectedNode={targetRevision.nodeId}
        selectedEnvironment={selectedEnvId}
        onSelectCheckout={(checkoutId, nodeId) => {
          setTargetRevision(prev => ({ ...prev, kind: "worktree", checkoutId, nodeId }));
        }}
        onSelectEnvironment={setSelectedEnvId}
        onSelectBuiltCommit={handleSelectBuiltCommit}
        onEvictSlot={(slotId, nodeId) => void handleEvictProvisionerSlot(slotId, nodeId)}
        onCleanupBuildCache={(nodeId) => void handleCleanupBuildCache(nodeId)}
        onResetExecutionHistory={() => void handleResetExecutionHistory()}
        onRefresh={refreshWorkspace}
      />
    ) : studioOpen && selectedScenario ? (
      <ScenarioCard
        key={selectedVersionId}
        onDirtyChange={setDefinitionDirty}
        onBusyChange={setDefinitionBusy}
        onPlanDirtyChange={setPlanDirty}
        onPlanBusyChange={setPlanBusy}
        planDirty={planDirty}
        planBusy={planBusy}
        definitionBusy={definitionBusy}
        scenario={selectedScenario}
        selectedVersionId={selectedVersionId}
        activeSubTab={scenarioCardSubTab}
        onSelectSubTab={handleSelectScenarioSubTab}
        studyFocus={studyFocus}
        onSelectStudyFocus={handleSelectStudyFocus}
        onSelectVersion={handleSelectVersion}
        onEditAsNewVersion={handleEditAsNewVersion}
        onEnqueueRun={runStudy}
        onRepeatRun={setRetryId}
        onRunCurrentBranch={(versionId) => runStudy(versionId, true)}
        onOpenRun={handleOpenRunInQueue}
        onVerifyVersion={(verId) => void handleVerifyVersion(verId)}
        onActivateVersion={(verId, approved) =>
          void handleActivateVersion(verId, approved)
        }
        onRollbackVersion={() => void handleRollbackVersion()}
        onDeleteScenario={canDeleteScenario(authStatus, selectedScenario) ? handleDeleteScenario : undefined}
        onOpenYamlTab={() => handleSelectStudyFocus({ kind: "yaml" })}
        onLiveDraftChange={setStudyLiveDraft}
        onOracleStatusChange={setStudyOracleStatus}
        campaigns={studyCampaigns}
        campaignsLoading={!campaignsReady}
        campaignsError={campaignsReady ? campaignLoad?.error ?? null : null}
        onRefreshCampaigns={() => setCampaignRefreshNonce((n) => n + 1)}
        onSelectDagNode={setSelectedDagNode}
        queueing={queueingRun}
        historyRefreshNonce={historyRefreshNonce}
        campaignRefreshNonce={campaignRefreshNonce}
        studyRuns={studyRuns}
        selectedCampaignId={selectedCampaignId}
        onSelectCampaignId={handleSelectCampaign}
        onCampaignCreated={(campaign) => {
          setStudyFocus({ kind: "dag", nodeId: null });
          setScenarioCardSubTab("dag");
          setCampaignRefreshNonce((n) => n + 1);
          setStudyCampaigns((prev) => [
            campaign,
            ...prev.filter((c) => c.campaign_id !== campaign.campaign_id),
          ]);
          notify(
            `Zakolejkowano kampanię ${campaign.campaign_id} (${formatPolishCount(campaign.execution_summary.total, ["zadanie", "zadania", "zadań"])}).`,
          );
          void refreshPortal();
        }}
        onScenarioUpdated={(updated, newVerId) => {
          setScenarios((prev) => upsertScenarioRecord(prev, updated));
          setSelectedScenario(updated);
          setSelectedVersionId(newVerId);
          setSelectedCampaignId(null);
          resetEditor();
          notify(
            `Zapisano nową wersję ${newVerId}.`,
          );
          void refreshPortal();
        }}
        onRerunCampaignOnCommit={(sha) => void handleRerunCampaignOnCommit(sha)}
        targetRevision={targetRevision}
        onChangeTargetRevision={setTargetRevision}
        remoteStatus={remoteStatus}
        syncingRemote={syncingRemote}
        onSyncRemote={() => void handleSyncRemote()}
        nodes={runnerNodes}
        environments={environments}
        selectedEnvironmentId={selectedEnvId}
        onSelectEnvironment={setSelectedEnvId}
        checkouts={checkouts}
        provisionSlots={provisionSlots}
        buildInventories={buildInventories}
        provisionMode={provisionMode}
        onSelectProvisionMode={setProvisionMode}
      />
    ) : portalError && !initialPortalLoaded ? null : (
      <Catalog mode={activeMode} scenarios={scenarios} loading={!initialPortalLoaded}
        filters={catalogFilters[activeMode]}
        onFilter={filters => setCatalogFilters(prev => ({ ...prev, [activeMode]: filters }))}
        onOpen={openCatalogItem}
        onNew={handleStartNewDraft}
        remoteStatus={remoteStatus}
        provisionSlots={provisionSlots}
        buildInventories={buildInventories}
        environments={environments}
        selectedEnvironmentId={selectedEnvId}
        batchQueueing={batchQueueing}
        onRunBatch={handleRunBatch} />
    )
  );
  const compactSections = compact && sheet === "left" && (
    <PanelDrawer side="left" title="Nawigacja" onClose={closeSheet}>
      {isStudyStudioMode && (
        <div className="tl-sheet-toggle" role="group" aria-label="Zakres nawigacji">
          <button type="button" aria-pressed={!showSections} onClick={() => setShowSections(false)}>Scenariusz</button>
          <button type="button" aria-pressed={showSections} onClick={() => setShowSections(true)}>Portal</button>
        </div>
      )}
      {isStudyStudioMode && !showSections ? tree : globalNavigation}
    </PanelDrawer>
  );
  const workspace = (
    <div className="tl-workspace">
      <a className="fm-skip-link" href="#fm-main-content">Przejdź do treści</a>
      <AppHeader
        environments={environments}
        selectedEnvironmentId={selectedEnvId}
        onSelectEnvironment={setSelectedEnvId}
        theme={theme}
        compact={compact}
        leftOpen={compact ? sheet === "left" : layout.leftOpen}
        hasInspector={hasInspector}
        rightOpen={inspectorOpen}
        remoteMaster={remoteStatus?.master ?? null}
        syncingRemote={syncingRemote}
        onSyncRemote={() => void handleSyncRemote()}
        onNewDraft={handleStartNewDraft}
        onOpenCommandPalette={() => setPaletteOpen(true)}
        onToggleTheme={toggleTheme}
        onToggleLeftPanel={toggleNavigation}
        onToggleRightPanel={() => {
          if (floatingInspector) setSheet(inspectorOpen ? null : "right");
          else setLayout(prev => ({ ...prev, rightOpen: !prev.rightOpen }));
        }}
        onRefresh={refreshWorkspace}
        onSelectSection={handleSelectLeftSection}
        authStatus={authStatus}
        onOpenTokensModal={() => setTokensModalOpen(true)}
        onOpenHubUpdateModal={() => setHubUpdateModalOpen(true)}
        hubUpdateAvailable={Boolean(hubUpdateStatus?.update_available)}
        hubUpdateInProgress={Boolean(hubUpdateStatus?.in_progress)}
        onLogout={() => guard(() => void handleLogout())}
      />
      <div className="tl-workspace-body">
        {compact ? compactSections : globalNavigation}
        {!compact && tree && layout.leftOpen && (
          <>
            <aside className="tl-panel" style={{ width: layout.leftWidth }} aria-label="Nawigacja scenariusza">
              {tree}
            </aside>
            <PanelSeparator edge="left" initial={DEFAULT_LAYOUT.leftWidth} size={layout.leftWidth}
              onResize={leftWidth => setLayout(prev => ({ ...prev, leftWidth }))} />
          </>
        )}

        <main className="tl-center-shell" id="fm-main-content" tabIndex={-1} aria-label="Obszar pracy FullMagValid">
          {readOnly && editing && <PortalNotice notice={{
            tone: "warn", text: "Masz teraz dostęp tylko do odczytu. Szkic pozostał w tej karcie. Skopiuj zmiany przed wyjściem.",
          }} />}
          {detailPending && <div role="status" className="tl-load-line">Wczytywanie wersji…</div>}
          {portalError && <PortalNotice notice={{
            tone: "danger", text: portalError, retry: () => void refreshPortal(),
          }} />}
          {!portalError && supportErrors.length > 0 && <PortalNotice notice={{
            tone: "warn", text: "Niepełne dane Hubu (" + supportErrors.join(", ") + ").",
            retry: () => void refreshPortal(),
          }} />}
          {managementError && (centerTab === "suites" || centerTab === "schedules") && (
            <PortalNotice notice={{
              tone: "danger", text: managementError, retry: () => setManagementRevision(n => n + 1),
            }} />
          )}
          {notice && <PortalNotice notice={notice} onDismiss={() => notify(null)} />}
          <div className="tl-center-scroll" ref={centerScrollRef} aria-busy={detailPending || writing}
            inert={detailPending || queueingRun || definitionBusy || planBusy}>
            <div className="tl-workspace-center" data-view={isStudyStudioMode ? "studio" : centerTab}>
              <ViewBoundary key={centerTab + (isStudyStudioMode ? selectedScenario?.scenario_id : "")}>
                <Suspense fallback={<LoadingView />}>{content}</Suspense>
              </ViewBoundary>
            </div>
          </div>
        </main>

        {inspectorOpen && (floatingInspector ? (
          <PanelDrawer side="right" title="Inspektor" onClose={closeSheet}>{inspector}</PanelDrawer>
        ) : (
          <>
            <PanelSeparator edge="right" initial={DEFAULT_LAYOUT.rightWidth} size={layout.rightWidth}
              onResize={rightWidth => setLayout(prev => ({ ...prev, rightWidth }))} />
            <aside className="tl-panel" style={{ width: layout.rightWidth }} aria-label="Inspektor">
              {inspector}
            </aside>
          </>
        ))}
      </div>
      {layout.bottomExpanded && (
        <PanelSeparator edge="bottom" initial={DEFAULT_LAYOUT.bottomHeight} size={layout.bottomHeight}
          onResize={bottomHeight => setLayout(prev => ({ ...prev, bottomHeight }))} />
      )}
      <footer className="tl-dock-bottom" style={{ height: layout.bottomExpanded ? layout.bottomHeight : undefined }}>
        <BottomDock
          expanded={layout.bottomExpanded}
          activeTab={bottomTab}
          stream={stream}
          refreshRevision={managementRevision}
          workersReady={workersReady}
          runs={runs}
          pendingCount={status?.counts.queue_pending}
          runsPending={queue.recentPending}
          error={queue.recentError}
          workers={workers}
          onSelectTab={setBottomTab}
          onToggleExpanded={() =>
            setLayout((prev) => ({ ...prev, bottomExpanded: !prev.bottomExpanded }))
          }
          onSelectRun={handleOpenRunInQueue}
          status={<StatusBar connected={connected} status={status} onOpenRuns={() => handleOpenRunInQueue(null)} />}
        />
      </footer>

      <ConfirmDialog {...confirmation} />
      {retryId && (
        <Suspense fallback={<LoadingView />}>
          <RunRetryDialog
            runId={retryId}
            onDismiss={() => setRetryId(null)}
            onReview={(scenario, version) => {
              setRetryId(null);
              navigate({ view: "scenario", scenario, version });
            }}
            onRun={request => {
              setRetryId(null);
              void submitRun(request);
            }}
          />
        </Suspense>
      )}
      <ConfirmDialog
        open={cancelRequest !== null}
        destructive
        title="Anulować uruchomienie?"
        message={`Wyślesz prośbę o zatrzymanie ${cancelRequest}. Niedokończone obliczenia mogą wymagać ponownego uruchomienia.`}
        confirmLabel="Anuluj uruchomienie"
        cancelLabel="Zostaw w kolejce"
        onCancel={() => setCancelRequest(null)}
        onConfirm={() => { if (cancelRequest) void handleCancelRun(cancelRequest); setCancelRequest(null); }}
      />

      <CommandPalette
        open={paletteOpen}
        scenarios={scenarios}
        actions={paletteActions}
        onSelectScenario={(id) => loadScenarioDetail(id)}
        onClose={() => setPaletteOpen(false)}
      />

      {tokensModalOpen && (
        <ApiTokensModal
          isAdmin={Boolean(authStatus?.is_admin)}
          environments={environments}
          publicOrigin={authStatus?.public_origin ?? null}
          onClose={handleCloseTokensModal}
        />
      )}
      {hubUpdateModalOpen && (
        <Suspense fallback={<LoadingView />}>
          <HubUpdateModal
            hasPendingEdits={editing || writing}
            isAdmin={Boolean(authStatus?.is_admin)}
            onClose={() => setHubUpdateModalOpen(false)}
            onStatusChange={setHubUpdateStatus}
          />
        </Suspense>
      )}
    </div>
  );
  return <PortalReadOnly.Provider value={readOnly}>{workspace}</PortalReadOnly.Provider>;
}
