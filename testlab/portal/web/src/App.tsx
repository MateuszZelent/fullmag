import {
  ArrowLeft,
  CalendarClock,
  Cpu,
  LayoutGrid,
  ListChecks,
  MonitorPlay,
  Plus,
  Server,
  Sparkles,
  Workflow,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type {
  AttemptEventRecord,
  CampaignDagNodeRecord,
  ComparisonCampaignRecord,
  EnvironmentRecord,
  ExecutionLane,
  HubUpdateStatusSnapshot,
  LabRunRecord,
  PipelineRunRecord,
  PortalStatusSnapshot,
  PortalStreamMessage,
  ProvisionerCheckoutInfo,
  RunnerNodeRecord,
  ScenarioDetailRecord,
  ScenarioMode,
  ScenarioRecord,
  ScenarioVersionRecord,
  ScheduleRecord,
  SuiteRunRecord,
  TargetRefKind,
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
import { useRunQueue } from "./hooks/useRunQueue";
import { ConfirmDialog } from "./components/ConfirmDialog";
import { PortalNotice, usePortalNotice } from "./components/PortalNotice";
import { AppHeader } from "./components/AppHeader";
import { ApiTokensModal, GitHubAuthGate } from "./components/AuthGateAndTokens";
import { HubUpdateModal } from "./components/HubUpdateModal";
import { BottomDock, type BottomDockTabId } from "./components/BottomDock";
import { CommandPalette, type CommandPaletteAction } from "./components/CommandPalette";
import { EnvironmentsView } from "./components/EnvironmentsView";
import { FullmagCodeEditor } from "./components/FullmagCodeEditor";
import { LeftNavigationPanel } from "./components/LeftNavigationPanel";
import { QueueView } from "./components/QueueView";
import { RegressionMatrixView, type MatrixRunSelection } from "./components/RegressionMatrixView";
import { RightInspectorPanel } from "./components/RightInspectorPanel";
import { ScenarioCard, type ScenarioCardSubTab } from "./components/ScenarioCard";
import { ScenarioDraftForm } from "./components/ScenarioDraftForm";
import { SchedulesView } from "./components/SchedulesView";
import {
  LeftSideRail,
  RightSideRail,
  type LeftSectionId,
  type RightSectionId,
} from "./components/SideRail";
import { StatusBar } from "./components/StatusBar";
import { StudyTreePanel } from "./components/StudyTreePanel";
import { StudyWizard } from "./components/StudyWizard";
import { SuitesPipelinesView } from "./components/SuitesPipelinesView";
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
  formStateFromVersion,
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
  groupScenariosByFamily,
  isPhysicalSolverStudy,
  selectVersionCampaigns,
} from "./model/v3Helpers";
import { FreshnessBadge } from "./components/FreshnessBadge";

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
  | "yaml"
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
  rightOpen: typeof window !== "undefined" ? window.innerWidth >= 1400 : false,
  bottomExpanded: false,
  leftWidth: 284,
  rightWidth: 328,
  bottomHeight: 220,
};

const EMPTY_FILTERS: Record<LeftSectionId, string> = {
  solver_headless: "",
  ui: "",
  matrix: "",
  suites: "",
  runs: "",
  schedules: "",
  environments: "",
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
        parsed.rightWidth >= 260 &&
        parsed.rightWidth <= 520
          ? parsed.rightWidth
          : DEFAULT_LAYOUT.rightWidth,
      bottomHeight:
        typeof parsed.bottomHeight === "number" &&
        parsed.bottomHeight >= 110 &&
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

  // Shell layout state (Control Room parity — single clean navigation, right inspector closed by default)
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
  const [authError, setAuthError] = useState<string | null>(null);
  const [tokensModalOpen, setTokensModalOpen] = useState(false);
  const [hubUpdateModalOpen, setHubUpdateModalOpen] = useState(false);
  const [hubUpdateStatus, setHubUpdateStatus] = useState<HubUpdateStatusSnapshot | null>(null);

  // Server data
  const [connected, setConnected] = useState(true);
  const [initialPortalLoaded, setInitialPortalLoaded] = useState(false);
  const [status, setStatus] = useState<PortalStatusSnapshot | null>(null);
  const [environments, setEnvironments] = useState<EnvironmentRecord[]>([]);
  const [selectedEnvId, setSelectedEnvId] = useState<string>("");
  const [scenarios, setScenarios] = useState<ScenarioRecord[]>([]);
  const [events, setEvents] = useState<AttemptEventRecord[]>([]);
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
  const [selectedCheckout, setSelectedCheckout] = useState<string>("");
  const [provisionMode, setProvisionMode] = useState<"reuse_or_build" | "rebuild">("reuse_or_build");

  // Selection & Study Studio state
  const [filterBySection, setFilterBySection] = useState<Record<LeftSectionId, string>>(EMPTY_FILTERS);
  const [selectedScenario, setSelectedScenario] = useState<ScenarioDetailRecord | null>(null);
  const [studioOpen, setStudioOpen] = useState<boolean>(() => {
    if (typeof window === "undefined") return false;
    return Boolean(new URLSearchParams(window.location.search).get("scenario"));
  });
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
  const { campaigns: studyCampaigns, campaignId: selectedCampaignId } = useMemo(
    () => selectVersionCampaigns(listedCampaigns, campaignScenario, campaignVersion, preferredCampaignId),
    [listedCampaigns, campaignScenario, campaignVersion, preferredCampaignId],
  );
  const campaignsReady = campaignLoad?.scenarioId === campaignScenario && campaignLoad?.versionId === campaignVersion;
  const [selectedRunId, setSelectedRunId] = useState<string | null>(null);
  const isAuthLocked = Boolean(
    authStatus && authStatus.auth_mode === "github_oauth" && !authStatus.authenticated,
  );
  const isAuthReady = !authLoading && !authInitFailed && Boolean(authStatus) && !isAuthLocked;
  const queue = useRunQueue(isAuthReady, centerTab === "queue", filterBySection.runs, selectedRunId);
  const { recent: runs, selected: selectedRun, onRunUpdated: patchRun, refresh: refreshRuns } = queue;
  const [cancelRequest, setCancelRequest] = useState<string | null>(null);
  const [selectedRunVersion, setSelectedRunVersion] = useState<ScenarioVersionRecord | null>(null);

  // Draft form state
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
  const centerTabRef = useRef<CenterTabId>(centerTab);
  centerTabRef.current = centerTab;
  const draftIdemKeyRef = useRef<string | null>(null);
  const runIdemRef = useRef<{ signature: string; key: string } | null>(null);
  const narrowRestoreRef = useRef<{ left: boolean; right: boolean } | null>(null);
  const layoutRef = useRef(layout);
  layoutRef.current = layout;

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

  // Collapse side panels cleanly on narrow viewports (< 900px) and right inspector below 1200px.
  useEffect(() => {
    if (typeof window.matchMedia !== "function") return;
    const query = window.matchMedia("(max-width: 899px)");
    const rightQuery = window.matchMedia("(max-width: 1199px)");
    const apply = () => {
      const current = layoutRef.current;
      if (query.matches && narrowRestoreRef.current === null) {
        narrowRestoreRef.current = {
          left: current.leftOpen,
          right: current.rightOpen,
        };
        setLayout((prev) =>
          prev.leftOpen || prev.rightOpen ? { ...prev, leftOpen: false, rightOpen: false } : prev,
        );
      } else if (!query.matches && narrowRestoreRef.current !== null) {
        const previous = narrowRestoreRef.current;
        narrowRestoreRef.current = null;
        setLayout((prev) => ({
          ...prev,
          leftOpen: previous.left,
          rightOpen: rightQuery.matches ? false : previous.right,
        }));
      } else if (rightQuery.matches && current.rightOpen) {
        setLayout((prev) => (prev.rightOpen ? { ...prev, rightOpen: false } : prev));
      }
    };
    apply();
    query.addEventListener("change", apply);
    rightQuery.addEventListener("change", apply);
    return () => {
      query.removeEventListener("change", apply);
      rightQuery.removeEventListener("change", apply);
    };
  }, []);

  useEffect(() => {
    if (centerScrollRef.current) {
      centerScrollRef.current.scrollTop = 0;
    }
  }, [centerTab, selectedScenario?.scenario_id, selectedRunId]);

  const runsRef = useRef(runs);
  runsRef.current = runs;

  const loadScenarioDetail = useCallback(
    async (
      scenarioId: string,
      options?: { openCardTab?: boolean; subTab?: ScenarioCardSubTab; enterStudio?: boolean },
    ) => {
      const seq = ++detailRequestSeqRef.current;
      try {
        const detail = await testlabApi.getScenario(scenarioId, "master");
        // Discard stale responses and never hijack an active draft/wizard editor unless explicitly requested.
        if (seq !== detailRequestSeqRef.current) return;
        if (!options?.openCardTab && (centerTabRef.current === "draft" || centerTabRef.current === "wizard")) return;
        const physical = isPhysicalSolverStudy(detail);
        const hasMx3 =
          detail.latest_version.source_kind === "mx3" ||
          (detail.latest_version.package_files ?? []).includes("reference.mx3");
        const nextSubTab: ScenarioCardSubTab = options?.subTab
          ? options.subTab
          : physical
            ? runsRef.current.some((r) => r.scenario_id === detail.scenario_id)
              ? "dag"
              : "definition"
            : "overview";
        setSelectedScenario(detail);
        setSelectedVersionId(detail.latest_version_id);
        setSelectedCampaignId(null);
        setSelectedRunId(null);
        setSelectedRunVersion(null);
        setSelectedDagNode(null);
        setStudyLiveDraft(null);
        setStudyOracleStatus(null);
        setScenarioCardSubTab(nextSubTab);
        setStudyFocus(defaultStudyFocusForSubTab(nextSubTab, physical, hasMx3));
        setStudyLeftTool("tree");
        if (options?.enterStudio !== false && options?.openCardTab !== false) {
          setStudioOpen(true);
          notify(null);
          if (typeof window !== "undefined") {
            const url = new URL(window.location.href);
            url.searchParams.delete("run");
            url.searchParams.delete("view");
            url.searchParams.set("scenario", detail.scenario_id);
            url.searchParams.set("tab", nextSubTab);
            window.history.replaceState({}, "", url.toString());
          }
        }
        if (options?.openCardTab !== false) {
          setCenterTab("card");
        }
      } catch {
        // Keep previous selection on transient error.
      }
    },
    [],
  );

  const handleSelectScenarioSubTab = useCallback(
    (tab: ScenarioCardSubTab) => {
      setScenarioCardSubTab(tab);
      if (selectedScenario) {
        const physical = isPhysicalSolverStudy(selectedScenario);
        const ver =
          selectedScenario.versions.find((v) => v.version_id === selectedVersionId) ??
          selectedScenario.latest_version;
        const hasMx3 =
          ver.source_kind === "mx3" || (ver.package_files ?? []).includes("reference.mx3");
        setStudyFocus(defaultStudyFocusForSubTab(tab, physical, hasMx3));
      }
      if (typeof window !== "undefined" && selectedScenario) {
        const url = new URL(window.location.href);
        url.searchParams.delete("run");
        url.searchParams.set("scenario", selectedScenario.scenario_id);
        url.searchParams.set("tab", tab);
        window.history.replaceState({}, "", url.toString());
      }
    },
    [selectedScenario, selectedVersionId],
  );

  const handleSelectStudyFocus = useCallback(
    (nextFocus: StudyNodeFocus) => {
      setStudyFocus(nextFocus);
      if (!selectedScenario) return;
      const physical = isPhysicalSolverStudy(selectedScenario);
      const nextSubTab = mapStudyFocusToSubTab(nextFocus, physical);
      setScenarioCardSubTab(nextSubTab);
      if (centerTabRef.current === "yaml" && nextFocus.kind !== "yaml") {
        setCenterTab("card");
      }
      if (nextFocus.kind !== "dag") {
        setSelectedDagNode(null);
      } else if (nextFocus.nodeId) {
        const activeCamp =
          studyCampaigns.find((c) => c.campaign_id === selectedCampaignId) ?? studyCampaigns[0];
        const found = activeCamp?.nodes.find((n) => n.node_id === nextFocus.nodeId) ?? null;
        if (found) setSelectedDagNode(found);
      }
      if (typeof window !== "undefined") {
        const url = new URL(window.location.href);
        url.searchParams.delete("run");
        url.searchParams.set("scenario", selectedScenario.scenario_id);
        url.searchParams.set("tab", nextSubTab);
        window.history.replaceState({}, "", url.toString());
      }
    },
    [selectedCampaignId, selectedScenario, studyCampaigns],
  );

  const handleBackToCatalog = useCallback(() => {
    setStudioOpen(false);
    setSelectedDagNode(null);
    setCenterTab("card");
    setLayout((prev) => ({ ...prev, leftOpen: true }));
    if (typeof window !== "undefined") {
      const url = new URL(window.location.href);
      url.searchParams.delete("scenario");
      url.searchParams.delete("tab");
      url.searchParams.delete("version");
      url.searchParams.delete("run");
      window.history.replaceState({}, "", url.toString());
    }
  }, []);

  const handleOpenRunInQueue = useCallback((labRunId: string | null) => {
    selectLeftSection("runs");
    setSelectedRunId(labRunId);
    setCenterTab("queue");
    if (typeof window !== "undefined") {
      const url = new URL(window.location.href);
      url.searchParams.delete("scenario");
      url.searchParams.delete("tab");
      url.searchParams.delete("version");
      url.searchParams.set("view", "queue");
      if (labRunId) url.searchParams.set("run", labRunId);
      else url.searchParams.delete("run");
      window.history.replaceState({}, "", url.toString());
    }
  }, [selectLeftSection]);

  const refreshPortal = useCallback(async (initial = false) => {
    const sequence = ++portalSequence.current;
    if (!initial) {
      refreshRuns();
      setManagementRevision(n => n + 1);
    }
    try {
      const [
        statusData,
        envData,
        scenarioData,
        eventData,
        workerData,
        provData,
        remoteData,
        nodesData,
      ] = await Promise.all([
        testlabApi.getStatus(),
        testlabApi.listEnvironments(),
        testlabApi.listScenarios({ include_freshness: true, ref_name: "master" }),
        testlabApi.listEvents(80),
        testlabApi.listWorkers(),
        testlabApi.listProvisionerCheckouts().catch(() => ({
          available: false,
          checkouts: [] as ProvisionerCheckoutInfo[],
          nodes: [] as RunnerNodeRecord[],
        })),
        testlabApi.getRemoteStatus().catch(() => null),
        testlabApi.listRunnerNodes().catch(() => [] as RunnerNodeRecord[]),
      ]);

      if (sequence !== portalSequence.current) return;
      setPortalError(null);
      setConnected(true);
      setStatus(statusData);
      setEnvironments(envData);
      setScenarios(scenarioData);
      setEvents(eventData);
      setWorkers(workerData);
      setRemoteStatus(remoteData);
      const effectiveNodes = nodesData.length > 0 ? nodesData : (provData.nodes ?? []);
      setRunnerNodes(effectiveNodes);
      setProvisionerAvailable(provData.available);
      setProvisionerReason("reason" in provData ? provData.reason : undefined);
      const discoveredCheckouts = provData.checkouts ?? [];
      setCheckouts(discoveredCheckouts);
      setSelectedCheckout((prev) => {
        if (prev && discoveredCheckouts.some((c) => c.checkout_id === prev)) return prev;
        const healthyFirst = discoveredCheckouts.find((c) => c.healthy);
        return healthyFirst?.checkout_id ?? discoveredCheckouts[0]?.checkout_id ?? "master";
      });
      setSelectedScenario((prev) => {
        if (!prev) return prev;
        const freshItem = scenarioData.find((s) => s.scenario_id === prev.scenario_id);
        return freshItem ? { ...prev, freshness: freshItem.freshness ?? prev.freshness } : prev;
      });
      setHistoryRefreshNonce((n) => n + 1);

      setSelectedEnvId((prev) =>
        resolvePreferredEnvironmentId(envData, activeModeRef.current, prev),
      );
      setInitialPortalLoaded(true);
    } catch (error) {
      if (error instanceof ApiClientError && error.status === 401 && error.code === "AUTH_REQUIRED") {
        // Handled globally via setApiUnauthorizedHandler(markSessionExpired).
        return;
      }
      if (sequence !== portalSequence.current) return;
      setConnected(false);
      setPortalError("Nie udało się odświeżyć danych Hubu. " + (error instanceof Error ? error.message : ""));
    }
  }, [refreshRuns]);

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
    setTokensModalOpen(false);
    setHubUpdateModalOpen(false);
    setHubUpdateStatus(null);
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
      setAuthStatus(st);
      setAuthError(null);
      setConnected(true);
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

  // Global live SSE subscription so queue, status bar, runs, events, and pipeline runs update automatically.
  useEffect(() => {
    if (!isAuthReady || typeof EventSource === "undefined") return;
    const es = new EventSource("/api/stream");
    es.onopen = () => setConnected(true);
    es.onerror = () => {
      setConnected(false);
      if (authStatus?.auth_mode === "github_oauth") {
        void testlabApi
          .getAuthStatus()
          .then((st) => {
            if (!st.authenticated) {
              es.close();
              markSessionExpired();
            }
          })
          .catch(() => {});
      }
    };

    let statusTimer: number | undefined;
    const onRunUpdated = (ev: MessageEvent) => {
      try {
        const msg = JSON.parse(ev.data) as PortalStreamMessage;
        const updatedRun = (msg.payload as { run?: LabRunRecord }).run;
        if (!updatedRun) return;
        patchRun(updatedRun);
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

    const onEventCreated = (ev: MessageEvent) => {
      try {
        const msg = JSON.parse(ev.data) as PortalStreamMessage;
        const evt = (msg.payload as { event?: AttemptEventRecord }).event;
        if (!evt) return;
        setEvents((prev) => [evt, ...prev.filter((e) => e.event_id !== evt.event_id)].slice(0, 100));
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

    es.addEventListener("run.updated", onRunUpdated as EventListener);
    es.addEventListener("event.created", onEventCreated as EventListener);
    es.addEventListener("pipeline_run.updated", onPipelineRunUpdated as EventListener);
    es.addEventListener("suite_run.updated", onSuiteRunUpdated as EventListener);
    es.addEventListener("remote.updated", onRemoteUpdated as EventListener);
    es.addEventListener("campaign.updated", onCampaignUpdated as EventListener);

    return () => {
      disposed = true;
      window.clearTimeout(statusTimer);
      if (remoteRefreshTimer !== null) {
        clearTimeout(remoteRefreshTimer);
      }
      es.close();
    };
  }, [authStatus?.auth_mode, isAuthReady, markSessionExpired, patchRun]);

  // Honor deep-links returned by `testlab publish` (`/?scenario=<id>&version=<version_id>`)
  // and GitHub Issues reports (`/?run=<lab_run_id>`).
  useEffect(() => {
    if (!isAuthReady) return;
    const params = new URLSearchParams(window.location.search);
    const linkedRun = params.get("run");
    if (linkedRun || params.get("view") === "queue") {
      selectLeftSection("runs");
      setSelectedRunId(linkedRun);
      setCenterTab("queue");
      return;
    }
    const linkedView = params.get("view");
    if (linkedView === "matrix") {
      selectLeftSection("matrix");
      setCenterTab("matrix");
      return;
    }

    const linkedScenario = params.get("scenario");
    const linkedVersion = params.get("version");
    const linkedTab = params.get("tab");
    if (!linkedScenario) return;
    const seq = ++detailRequestSeqRef.current;
    void (async () => {
      try {
        const detail = await testlabApi.getScenario(linkedScenario, "master");
        if (seq !== detailRequestSeqRef.current) return;
        selectLeftSection(detail.mode);
        setSelectedScenario(detail);
        setSelectedVersionId(linkedVersion || detail.latest_version_id);
        setSelectedRunId(null);
        const physical = isPhysicalSolverStudy(detail);
        const hasMx3 =
          detail.latest_version.source_kind === "mx3" ||
          (detail.latest_version.package_files ?? []).includes("reference.mx3");
        const resolvedTab: ScenarioCardSubTab =
          linkedTab === "definition" ||
          linkedTab === "variants" ||
          linkedTab === "dag" ||
          linkedTab === "results" ||
          linkedTab === "overview" ||
          linkedTab === "history" ||
          linkedTab === "assertions" ||
          linkedTab === "yaml"
            ? linkedTab
            : physical
              ? "definition"
              : "overview";
        setScenarioCardSubTab(resolvedTab);
        setStudyFocus(defaultStudyFocusForSubTab(resolvedTab, physical, hasMx3));
        setStudioOpen(true);
        setStudyLeftTool("tree");
        setCenterTab("card");
        setSelectedCampaignId(null);
      } catch {
        // Ignore stale deep-link IDs.
      }
    })();
    return () => { detailRequestSeqRef.current += 1; };
  }, [isAuthReady, selectLeftSection]);

  // One revision-scoped list feeds the tree, DAG and both results views.
  useEffect(() => {
    if (!isAuthReady || !campaignScenario || !campaignVersion) return;
    let cancelled = false;
    const scope = { scenarioId: campaignScenario, versionId: campaignVersion };
    void testlabApi.listStudyCampaigns(campaignScenario, 20, campaignVersion)
      .then((list) => {
        if (cancelled) return;
        setStudyCampaigns(list);
        setSelectedCampaignId((prev) => selectVersionCampaigns(list, campaignScenario, campaignVersion, prev).campaignId);
        setCampaignLoad({ ...scope, error: null });
      })
      .catch((err) => {
        if (cancelled) return;
        setStudyCampaigns([]);
        setCampaignLoad({ ...scope, error: err instanceof Error ? err.message : String(err) });
      });
    return () => { cancelled = true; };
  }, [isAuthReady, campaignScenario, campaignVersion, campaignRefreshNonce, historyRefreshNonce]);

  const handleCloseTokensModal = useCallback(() => {
    setTokensModalOpen(false);
  }, []);

  const handleLogout = useCallback(async () => {
    try {
      await testlabApi.logout();
    } catch {
      // Ignore logout transport errors and still refresh auth status.
    }
    setTokensModalOpen(false);
    setHubUpdateModalOpen(false);
    setHubUpdateStatus(null);
    setStatus(null);
    setEnvironments([]);
    setScenarios([]);
    setEvents([]);
    setWorkers([]);
    setSuites([]);
    setSuiteRuns([]);
    setPipelines([]);
    setPipelineRuns([]);
    setSchedules([]);
    setRemoteStatus(null);
    setRunnerNodes([]);
    setCheckouts([]);
    setSelectedScenario(null);
    setSelectedVersionId(null);
    setSelectedRunId(null);
    setSelectedRunVersion(null);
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

  // Keep selectedScenario synced if already in Study Studio mode; never auto-hijack the Catalog landing screen.
  useEffect(() => {
    if (!studioOpen) return;
    if (centerTab === "draft" || centerTab === "wizard" || centerTab === "queue") return;
    if (leftSection !== "solver_headless" && leftSection !== "ui") return;
    if (selectedScenario && selectedScenario.mode === leftSection) {
      return;
    }
    const modeScenarios = scenarios.filter((s) => s.mode === leftSection);
    if (modeScenarios.length > 0 && !selectedScenario) {
      void loadScenarioDetail(modeScenarios[0]!.scenario_id, {
        openCardTab: false,
        enterStudio: true,
      });
    }
  }, [centerTab, leftSection, loadScenarioDetail, scenarios, selectedScenario, studioOpen]);

  const isStudyStudioMode = Boolean(
    studioOpen && selectedScenario && (centerTab === "card" || centerTab === "yaml"),
  );

  const handleSelectStudyLeftTool = useCallback(
    (tool: StudyLeftToolId) => {
      if (layout.leftOpen && studyLeftTool === tool) {
        setLayout((prev) => ({ ...prev, leftOpen: false }));
        return;
      }
      setStudyLeftTool(tool);
      setLayout((prev) => ({ ...prev, leftOpen: true }));
    },
    [layout.leftOpen, studyLeftTool],
  );

  const handleSelectLeftSection = useCallback(
    (section: LeftSectionId) => {
      // Exact Control Room choose() behavior: activating the already-open active rail item collapses its panel.
      if (!isStudyStudioMode && layout.leftOpen && leftSection === section) {
        setLayout((prev) => ({ ...prev, leftOpen: false }));
        return;
      }
      if (isStudyStudioMode) {
        setStudioOpen(false);
        setSelectedDagNode(null);
      }
      selectLeftSection(section);
      setLayout((prev) => {
        const isNarrow =
          typeof window !== "undefined" &&
          typeof window.matchMedia === "function" &&
          window.matchMedia("(max-width: 899px)").matches;
        return {
          ...prev,
          leftOpen: true,
          ...(isNarrow ? { rightOpen: false } : {}),
        };
      });
      if (section === "matrix") {
        setCenterTab("matrix");
      } else if (section === "runs") {
        setCenterTab("queue");
      } else if (section === "environments") {
        setCenterTab("environments");
      } else if (section === "suites") {
        setCenterTab("suites");
      } else if (section === "schedules") {
        setCenterTab("schedules");
      } else {
        if (
          centerTab !== "card" &&
          centerTab !== "draft" &&
          centerTab !== "wizard" &&
          centerTab !== "yaml"
        ) {
          setCenterTab("card");
        }
        // Keep environment selector aligned with selected primary mode without clobbering a compatible env.
        setSelectedEnvId((prev) => resolvePreferredEnvironmentId(environments, section, prev));
      }
    },
    [centerTab, environments, isStudyStudioMode, layout.leftOpen, leftSection, selectLeftSection],
  );

  const handleSelectRightSection = useCallback(
    (section: RightSectionId) => {
      if (layout.rightOpen && rightSection === section) {
        setLayout((prev) => ({ ...prev, rightOpen: false }));
        return;
      }
      setRightSection(section);
      setLayout((prev) => {
        const isNarrow =
          typeof window !== "undefined" &&
          typeof window.matchMedia === "function" &&
          window.matchMedia("(max-width: 759px)").matches;
        return {
          ...prev,
          rightOpen: true,
          ...(isNarrow ? { leftOpen: false } : {}),
        };
      });
    },
    [layout.rightOpen, rightSection],
  );

  const handleStartNewDraft = useCallback(
    (mode: ScenarioMode, uiScope: UiScope = "interface_only") => {
      detailRequestSeqRef.current += 1;
      draftIdemKeyRef.current = null;
      selectLeftSection(mode);
      setLayout((prev) => {
        const isNarrow =
          typeof window !== "undefined" &&
          typeof window.matchMedia === "function" &&
          window.matchMedia("(max-width: 759px)").matches;
        return isNarrow ? prev : { ...prev, leftOpen: true };
      });
      setEditingScenarioId(null);
      setDraftState(createNeutralDraftState(mode, uiScope));
      setDraftDirty(false);
      setDraftError(null);
      setDraftIssues([]);
      notify(null);
      setCenterTab(mode === "solver_headless" ? "wizard" : "draft");
      const envForMode = resolveCompatibleEnvironment(environments, mode, null, "");
      if (envForMode) setSelectedEnvId(envForMode.environment_id);
    },
    [environments, selectLeftSection],
  );

  const handleEditAsNewVersion = useCallback(() => {
    if (!selectedScenario) return;
    detailRequestSeqRef.current += 1;
    draftIdemKeyRef.current = null;
    const baseVersion =
      selectedScenario.versions.find((v) => v.version_id === selectedVersionId) ??
      selectedScenario.latest_version;
    setEditingScenarioId(selectedScenario.scenario_id);
    setDraftState(formStateFromVersion(baseVersion, selectedScenario.author));
    setDraftDirty(false);
    setDraftError(null);
    setDraftIssues([]);
    notify(null);
    setCenterTab("draft");
  }, [selectedScenario, selectedVersionId]);

  const handleDraftChange = useCallback((next: DraftFormState) => {
    setDraftState(next);
    setDraftDirty(true);
    draftIdemKeyRef.current = null;
  }, []);

  const handleSaveDraft = useCallback(async () => {
    if (savingDraft) return;
    setDraftError(null);
    setDraftIssues([]);

    const payload = buildDraftPayloadFromForm(draftState);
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
      const saved = editingScenarioId
        ? await testlabApi.createScenarioVersion(editingScenarioId, payload, idemKey)
        : await testlabApi.createScenarioDraft(payload, idemKey);

      draftIdemKeyRef.current = null;
      setScenarios((prev) => upsertScenarioRecord(prev, saved));
      setSelectedScenario(saved);
      setSelectedVersionId(saved.latest_version_id);
      selectLeftSection(saved.mode);
      setEditingScenarioId(null);
      setDraftDirty(false);
      setCenterTab("card");
      notify(
        `Zapisano ${saved.scenario_id} jako wersję ${saved.latest_version_id} w bazie SQLite.`,
      );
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
  }, [draftState, editingScenarioId, refreshPortal, savingDraft, selectLeftSection]);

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

  const handleEnqueueRun = useCallback(
    async (
      scenarioId: string,
      versionId?: string,
      overrides?: {
        readonly environmentId?: string;
        readonly targetRefKind?: TargetRefKind | null;
        readonly targetRef?: string | null;
        readonly targetNodeId?: string | null;
        readonly targetCheckout?: string | null;
        readonly targetCommit?: string | null;
        readonly targetDirty?: boolean;
        readonly requestedLane?: ExecutionLane | null;
        readonly forceRerun?: boolean;
        readonly provisionMode?: "reuse_or_build" | "rebuild" | "none" | null;
      },
    ) => {
      if (queueingRun) return;
      setQueueingRun(true);
      notify(null);
      try {
        const detail =
          selectedScenario?.scenario_id === scenarioId
            ? selectedScenario
            : await testlabApi.getScenario(scenarioId, "master");
        const targetVer =
          (versionId ? detail.versions.find((v) => v.version_id === versionId) : null) ??
          detail.latest_version;
        const preferredEnvId = overrides?.environmentId ?? selectedEnvId;
        const effectiveLane =
          overrides?.requestedLane !== undefined
            ? overrides.requestedLane
            : targetRevision.requestedLane || targetVer.requested_lane || null;
        const effectiveProfile =
          effectiveLane === "fdm_gpu" || effectiveLane === "fem_gpu"
            ? targetVer.profile.includes("gpu")
              ? targetVer.profile
              : "fullmag-solver-gpu"
            : effectiveLane === "fdm_cpu" || effectiveLane === "fem_cpu"
              ? targetVer.profile.includes("gpu")
                ? "fullmag-solver"
                : targetVer.profile
              : targetVer.profile;

        const compatibleEnv = resolveCompatibleEnvironment(
          environments,
          targetVer.mode,
          effectiveProfile,
          preferredEnvId,
          targetVer.target,
        );
        if (!compatibleEnv) {
          reportProblem(
            `Brak zgodnego środowiska dla profilu '${effectiveProfile}' (tryb ${targetVer.mode}) — zlecenie wstrzymane bez fallbacku.`,
          );
          return;
        }

        if (compatibleEnv.environment_id !== selectedEnvId) {
          setSelectedEnvId(compatibleEnv.environment_id);
        }

        const baseRev = buildTargetRevisionPayload(targetRevision, checkouts);
        const targetRefKind =
          overrides?.targetRefKind !== undefined ? overrides.targetRefKind : baseRev.target_ref_kind;
        const targetRef =
          overrides?.targetRef !== undefined ? overrides.targetRef : baseRev.target_ref;
        const targetCommit =
          overrides?.targetCommit !== undefined ? overrides.targetCommit : baseRev.target_commit;
        const targetCheckout =
          overrides?.targetCheckout !== undefined ? overrides.targetCheckout : baseRev.target_checkout;
        const targetNodeId =
          overrides?.targetNodeId !== undefined ? overrides.targetNodeId : baseRev.target_node_id;
        const targetDirty =
          overrides?.targetDirty !== undefined ? overrides.targetDirty : baseRev.target_dirty;
        const forceRerun =
          overrides?.forceRerun !== undefined ? overrides.forceRerun : baseRev.force_rerun;

        const usesFullmagProvision = compatibleEnv.capabilities.includes("fullmag-checkout-provision");
        const effectiveProvisionMode = usesFullmagProvision
          ? (overrides?.provisionMode ?? provisionMode)
          : null;

        const signature = `${scenarioId}|${versionId ?? ""}|${compatibleEnv.environment_id}|${effectiveProfile}|${effectiveLane ?? ""}|${targetRefKind ?? ""}|${targetRef ?? ""}|${targetCommit ?? ""}|${targetCheckout ?? ""}|${targetNodeId ?? ""}|${forceRerun ? "force" : "dedup"}`;
        if (!runIdemRef.current || runIdemRef.current.signature !== signature) {
          runIdemRef.current = {
            signature,
            key: createClientIdempotencyKey(`run-${scenarioId}`),
          };
        }

        const res = await testlabApi.enqueueRun({
          scenario_id: scenarioId,
          version_id: versionId,
          environment_id: compatibleEnv.environment_id,
          requested_profile: effectiveProfile,
          requested_lane: effectiveLane,
          target_ref_kind: targetRefKind,
          target_ref: targetRef,
          target_node_id: targetNodeId,
          target_checkout: targetCheckout,
          target_commit: targetCommit,
          target_dirty: targetDirty,
          force_rerun: forceRerun,
          provision_mode: effectiveProvisionMode,
          requested_by: authStatus?.actor ?? "operator",
          idempotency_key: runIdemRef.current.key,
        });

        runIdemRef.current = null;
        patchRun(res.run);
        handleOpenRunInQueue(res.lab_run_id);
        setBottomTab("events");
        const shaTag = res.run.requested_commit_sha ?? res.run.target_commit;
        if (res.dedup_status === "cache_hit") {
          notify(
            `Wynik pobrany z centralnego cache FullMagValid (${res.lab_run_id}${shaTag ? ` @ ${shaTag.slice(0, 8)}` : ""}) — commit został już czysto zweryfikowany.`,
          );
        } else if (res.dedup_status === "in_progress") {
          notify(
            `Podpięto do już trwającego uruchomienia ${res.lab_run_id} na tym samym commicie.`,
          );
        } else {
          notify(
            `Zlecono ${res.lab_run_id} w środowisku ${compatibleEnv.name}${shaTag ? ` @ ${shaTag.slice(0, 8)}` : ""}${res.run.requested_ref ? ` (${res.run.requested_ref})` : ""}.`,
          );
        }
        await refreshPortal();
      } catch (error) {
        if (error instanceof ApiClientError && error.status >= 400 && error.status < 500) {
          runIdemRef.current = null;
        }
        reportProblem(
          error instanceof Error ? `Błąd kolejkowania: ${error.message}` : "Błąd kolejkowania.",
        );
      } finally {
        setQueueingRun(false);
      }
    },
    [
      authStatus?.actor,
      checkouts,
      environments,
      provisionMode,
      patchRun,
      handleOpenRunInQueue,
      queueingRun,
      refreshPortal,
      selectedEnvId,
      selectedScenario,
      targetRevision,
    ],
  );

  const handleRerunRun = useCallback(
    (run: LabRunRecord) =>
      handleEnqueueRun(run.scenario_id, run.version_id, {
        environmentId: run.environment_id,
        targetRefKind: run.executed_commit_sha || run.target_commit ? "commit_sha" : run.requested_target_kind ?? null,
        targetRef: run.requested_ref ?? null,
        targetNodeId: run.requested_node_id ?? null,
        targetCheckout: run.target_checkout,
        targetCommit: run.executed_commit_sha ?? run.target_commit,
        targetDirty: Boolean(run.target_dirty),
        requestedLane: run.resolved_lane ?? run.requested_lane ?? null,
        forceRerun: true,
        provisionMode: run.provision_mode,
      }),
    [handleEnqueueRun],
  );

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
          await loadScenarioDetail(selectedScenario.scenario_id);
        }
      } catch (error) {
        reportProblem(
          error instanceof Error ? `Błąd kwalifikacji: ${error.message}` : "Błąd kwalifikacji.",
        );
      } finally {
        setQueueingRun(false);
      }
    },
    [loadScenarioDetail, refreshPortal, selectedScenario],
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

  // Global keyboard shortcuts (Control Room conventions + Alt+1 / Alt+2 mode switches)
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setPaletteOpen((open) => !open);
        return;
      }
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "b") {
        event.preventDefault();
        setLayout((prev) => ({ ...prev, leftOpen: !prev.leftOpen }));
        return;
      }
      if (event.altKey && !event.ctrlKey && !event.metaKey && event.key === "1") {
        event.preventDefault();
        selectLeftSection("solver_headless");
        setLayout((prev) => ({ ...prev, leftOpen: true }));
        return;
      }
      if (event.altKey && !event.ctrlKey && !event.metaKey && event.key === "2") {
        event.preventDefault();
        selectLeftSection("ui");
        setLayout((prev) => ({ ...prev, leftOpen: true }));
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [selectLeftSection]);

  // Drag resize handlers for left/right/bottom panels
  const dragStateRef = useRef<{
    target: "left" | "right" | "bottom";
    startPos: number;
    startSize: number;
  } | null>(null);

  const startResize = (
    target: "left" | "right" | "bottom",
    clientPos: number,
  ) => {
    dragStateRef.current = {
      target,
      startPos: clientPos,
      startSize:
        target === "left"
          ? layout.leftWidth
          : target === "right"
            ? layout.rightWidth
            : layout.bottomHeight,
    };

    const onMove = (event: PointerEvent) => {
      const drag = dragStateRef.current;
      if (!drag) return;
      if (drag.target === "left") {
        const next = Math.max(200, Math.min(400, drag.startSize + (event.clientX - drag.startPos)));
        setLayout((prev) => ({ ...prev, leftWidth: next }));
      } else if (drag.target === "right") {
        const next = Math.max(240, Math.min(560, drag.startSize - (event.clientX - drag.startPos)));
        setLayout((prev) => ({ ...prev, rightWidth: next }));
      } else {
        const next = Math.max(110, Math.min(440, drag.startSize - (event.clientY - drag.startPos)));
        setLayout((prev) => ({ ...prev, bottomHeight: next, bottomExpanded: true }));
      }
    };

    const onUp = () => {
      dragStateRef.current = null;
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };

  const runVersionId = selectedRun?.version_id;
  // Load exact version for selectedRun.version_id so inspector never displays another scenario's manifest.
  useEffect(() => {
    if (!runVersionId) {
      setSelectedRunVersion(null);
      return;
    }
    const localMatch = selectedScenario?.versions.find(
      (v) => v.version_id === runVersionId,
    );
    if (localMatch) {
      setSelectedRunVersion(localMatch);
      return;
    }
    let active = true;
    setSelectedRunVersion(null);
    void testlabApi
      .getVersion(runVersionId)
      .then((ver) => {
        if (active) setSelectedRunVersion(ver);
      })
      .catch(() => {
        if (active) setSelectedRunVersion(null);
      });
    return () => {
      active = false;
    };
  }, [runVersionId, selectedScenario?.versions]);
  const activeCancelableRun =
    selectedRun && (selectedRun.status === "queued" || selectedRun.status === "running")
      ? selectedRun
      : null;

  const selectedEnv =
    environments.find((e) => e.environment_id === selectedEnvId) ??
    environments.find((e) => e.supported_modes.includes(activeMode)) ??
    environments[0] ??
    null;

  const paletteActions: readonly CommandPaletteAction[] = useMemo(
    () => [
      {
        id: "mode-solver",
        label: "Przejdź do: Solvery bez UI",
        detail: "Alt+1",
        onRun: () => {
          selectLeftSection("solver_headless");
          setLayout((prev) => ({ ...prev, leftOpen: true }));
        },
      },
      {
        id: "mode-ui",
        label: "Przejdź do: UI i solvery przez UI",
        detail: "Alt+2",
        onRun: () => {
          selectLeftSection("ui");
          setLayout((prev) => ({ ...prev, leftOpen: true }));
        },
      },
      {
        id: "new-solver",
        label: "Nowy szkic: Solvery bez UI (solver_headless)",
        detail: "scenario.py",
        onRun: () => handleStartNewDraft("solver_headless"),
      },
      {
        id: "new-ui-only",
        label: "Nowy szkic: UI — tylko interfejs (interface_only)",
        detail: "scenario.spec.ts",
        onRun: () => handleStartNewDraft("ui", "interface_only"),
      },
      {
        id: "new-ui-solver",
        label: "Nowy szkic: UI + solver (interface_and_solver)",
        detail: "scenario.spec.ts",
        onRun: () => handleStartNewDraft("ui", "interface_and_solver"),
      },
      {
        id: "open-matrix",
        label: "Otwórz macierz regresji i świeżość testów",
        detail: "Remote",
        onRun: () => {
          selectLeftSection("matrix");
          setCenterTab("matrix");
        },
      },
      {
        id: "sync-remote",
        label: "Synchronizuj zdalne repozytorium (origin/master, PR, CI)",
        detail: "GitHub",
        onRun: () => void handleSyncRemote(),
      },
      {
        id: "open-queue",
        label: "Otwórz kolejkę i uruchomienia",
        detail: "SQLite",
        onRun: () => {
          selectLeftSection("runs");
          setCenterTab("queue");
        },
      },
      {
        id: "open-tokens",
        label: "Stacje robocze i tokeny API (fmv_…)",
        detail: "Tokeny",
        onRun: () => setTokensModalOpen(true),
      },
      {
        id: "toggle-theme",
        label: "Przełącz motyw (Catppuccin Mocha / Latte)",
        detail: theme,
        onRun: toggleTheme,
      },
    ],
    [handleStartNewDraft, handleSyncRemote, selectLeftSection, theme, toggleTheme],
  );

  const freshnessSummary = useMemo(
    () => summarizeFreshnessCounts(scenarios),
    [scenarios],
  );

  // Automatically align selected environment with the currently viewed scenario's target_key & profile.
  useEffect(() => {
    if (!selectedVersionObj || environments.length === 0) return;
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
  }, [environments, selectedEnvId, selectedVersionObj]);

  if (authLoading) {
    return (
      <div className="tl-auth-gate" data-testid="auth-loading-gate">
        <div className="tl-auth-card" style={{ textAlign: "center" }}>
          <div className="fm-header__logo tl-header-logo-mark" style={{ margin: "0 auto 12px" }} aria-hidden="true">
            FV
          </div>
          <h1 className="tl-auth-title">FullMagValid</h1>
          <p className="tl-auth-subtitle">Sprawdzanie sesji zespołu…</p>
        </div>
      </div>
    );
  }

  if (authInitFailed) {
    return (
      <div className="tl-auth-gate" data-testid="auth-network-error-gate">
        <div className="tl-auth-card" style={{ textAlign: "center" }}>
          <div className="fm-header__logo tl-header-logo-mark" style={{ margin: "0 auto 12px" }} aria-hidden="true">
            FV
          </div>
          <h1 className="tl-auth-title">FullMagValid</h1>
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

  return (
    <div className="fm-workspace-frame" data-workspace-surface="live">
      <a className="fm-skip-link" href="#fm-main-content">
        Przejdź do obszaru pracy FullMagValid
      </a>

      <main className="fm-workspace-shell" data-workspace-surface="live">
        <AppHeader
          environments={environments}
          selectedEnvironmentId={selectedEnvId}
          onSelectEnvironment={setSelectedEnvId}
          activeMode={activeMode}
          canEnqueueSelected={Boolean(selectedScenario)}
          queueing={queueingRun}
          activeCancelableRun={activeCancelableRun}
          connected={connected}
          theme={theme}
          leftOpen={layout.leftOpen}
          rightOpen={layout.rightOpen}
          bottomExpanded={layout.bottomExpanded}
          remoteMaster={remoteStatus?.master ?? null}
          impactedCount={freshnessSummary.needs_rerun}
          syncingRemote={syncingRemote}
          onSyncRemote={() => void handleSyncRemote()}
          onNewDraft={handleStartNewDraft}
          onEnqueueSelected={() => {
            if (selectedScenario) {
              void handleEnqueueRun(
                selectedScenario.scenario_id,
                selectedVersionId ?? selectedScenario.latest_version_id,
              );
            }
          }}
          onCancelRun={setCancelRequest}
          onOpenCommandPalette={() => setPaletteOpen(true)}
          onToggleTheme={toggleTheme}
          onToggleLeftPanel={() =>
            setLayout((prev) => ({ ...prev, leftOpen: !prev.leftOpen }))
          }
          onToggleRightPanel={() =>
            setLayout((prev) => ({ ...prev, rightOpen: !prev.rightOpen }))
          }
          onToggleBottomDock={() =>
            setLayout((prev) => ({ ...prev, bottomExpanded: !prev.bottomExpanded }))
          }
          onRefresh={() => void refreshPortal()}
          onSelectSection={handleSelectLeftSection}
          authStatus={authStatus}
          onOpenTokensModal={() => setTokensModalOpen(true)}
          onOpenHubUpdateModal={() => setHubUpdateModalOpen(true)}
          hubUpdateAvailable={Boolean(hubUpdateStatus?.update_available)}
          hubUpdateInProgress={Boolean(hubUpdateStatus?.in_progress)}
          onLogout={() => void handleLogout()}
        />

        {/* Workspace Body matching Control Room WorkspaceDockLayout */}
        <div
          className="fm-workspace-body"
          id="fm-main-content"
          data-workspace-surface="live"
          tabIndex={-1}
        >
          <div className="tl-dock-vertical">
            <div className="tl-dock-upper">
              <div className="fm-workspace-main-row">
                <LeftSideRail
                  open={layout.leftOpen}
                  activeSection={leftSection}
                  pendingQueueCount={status?.counts.queue_pending ?? 0}
                  impactedCount={freshnessSummary.needs_rerun}
                  onSelectSection={handleSelectLeftSection}
                  studioMode={isStudyStudioMode}
                  activeStudyTool={studyLeftTool}
                  studyCampaignsCount={studyCampaigns.length}
                  onSelectStudyTool={handleSelectStudyLeftTool}
                  onBackToCatalog={handleBackToCatalog}
                />

                <div className="tl-dock-columns">
                  {layout.leftOpen ? (
                    <>
                      <div
                        className="fm-dock-column tl-dock-column--left"
                        style={{ width: `${layout.leftWidth}px` }}
                      >
                        <div
                          className="fm-panel-frame"
                          data-panel-frame="panel-left"
                          data-panel-mode="docked"
                        >
                          <section
                            className="fm-slot"
                            data-slot-id="panel-left"
                            aria-label={
                              isStudyStudioMode
                                ? "Drzewo otwartego badania FullMagValid"
                                : "Panel nawigacji FullMagValid"
                            }
                          >
                            {isStudyStudioMode && selectedScenario && selectedVersionObj ? (
                              <StudyTreePanel
                                activeTool={studyLeftTool}
                                scenario={selectedScenario}
                                version={selectedVersionObj}
                                focus={studyFocus}
                                liveDraft={studyLiveDraft}
                                campaigns={studyCampaigns}
                                activeCampaignId={selectedCampaignId}
                                recentRuns={runs.filter(
                                  (r) => r.scenario_id === selectedScenario.scenario_id,
                                )}
                                allScenarios={scenarios}
                                oracleStatus={studyOracleStatus}
                                onSelectFocus={handleSelectStudyFocus}
                                onSelectCampaign={(cid) => setSelectedCampaignId(cid)}
                                onSelectRun={handleOpenRunInQueue}
                                onSelectScenario={(id) =>
                                  void loadScenarioDetail(id, { openCardTab: true, enterStudio: true })
                                }
                                onBackToCatalog={handleBackToCatalog}
                                onQuickLaunchVariants={() => handleSelectStudyFocus({ kind: "variants" })}
                              />
                            ) : (
                              <LeftNavigationPanel
                                activeSection={leftSection}
                                scenarios={scenarios}
                                selectedScenarioId={selectedScenario?.scenario_id ?? null}
                                runs={queue.data.runs}
                                selectedRunId={selectedRunId}
                                environments={environments}
                                suites={suites}
                                pipelines={pipelines}
                                schedules={schedules}
                                filterText={filterBySection[leftSection] ?? ""}
                                loading={!initialPortalLoaded}
                                onFilterChange={(val) =>
                                  setFilterBySection((prev) => ({ ...prev, [leftSection]: val }))
                                }
                                onSelectScenario={(id) =>
                                  void loadScenarioDetail(id, { openCardTab: true, enterStudio: true })
                                }
                                onSelectRun={handleOpenRunInQueue}
                                onNewDraft={handleStartNewDraft}
                              />
                            )}
                          </section>
                        </div>
                      </div>

                      <div
                        role="separator"
                        aria-orientation="vertical"
                        aria-label="Zmień szerokość panelu nawigacji"
                        tabIndex={0}
                        className="fm-resize-handle fm-resize-handle--vertical"
                        onPointerDown={(e) => startResize("left", e.clientX)}
                        onKeyDown={(e) => {
                          if (e.key === "ArrowLeft") {
                            setLayout((p) => ({ ...p, leftWidth: Math.max(240, p.leftWidth - 16) }));
                          } else if (e.key === "ArrowRight") {
                            setLayout((p) => ({ ...p, leftWidth: Math.min(440, p.leftWidth + 16) }));
                          }
                        }}
                      />
                    </>
                  ) : null}

                  {/* Center Workspace */}
                  <div className="fm-dock-column tl-dock-column--center">
                    <div
                      className="fm-panel-frame"
                      data-panel-frame="viewport-main"
                      data-panel-mode="docked"
                    >
                      <section
                        className="fm-slot"
                        data-slot-id="viewport-main"
                        aria-label="Obszar pracy FullMagValid"
                        style={{ height: "100%" }}
                      >
                        <div className="tl-center-shell">
                          <div className="tl-context-bar" data-testid="workspace-context-bar">
                            <div className="tl-context-bar__left">
                              {centerTab === "wizard" ? (
                                <>
                                  <Sparkles size={14} aria-hidden="true" style={{ color: "var(--fm-hue-physics)" }} />
                                  <span className="tl-context-bar__crumb">Kreator badania fizycznego</span>
                                </>
                              ) : centerTab === "matrix" ? (
                                <>
                                  <LayoutGrid size={14} aria-hidden="true" />
                                  <span className="tl-context-bar__crumb">Macierz regresji i świeżość</span>
                                </>
                              ) : centerTab === "queue" ? (
                                <>
                                  <ListChecks size={14} aria-hidden="true" />
                                  <span className="tl-context-bar__crumb">Kolejka i uruchomienia ({status?.counts.runs_total ?? "—"})</span>
                                </>
                              ) : centerTab === "suites" ? (
                                <>
                                  <Workflow size={14} aria-hidden="true" />
                                  <span className="tl-context-bar__crumb">Zestawy i pipeline’y ({suites.length})</span>
                                </>
                              ) : centerTab === "schedules" ? (
                                <>
                                  <CalendarClock size={14} aria-hidden="true" />
                                  <span className="tl-context-bar__crumb">Harmonogramy ({schedules.length})</span>
                                </>
                              ) : centerTab === "environments" ? (
                                <>
                                  <Server size={14} aria-hidden="true" />
                                  <span className="tl-context-bar__crumb">Środowiska i stacje robocze</span>
                                </>
                              ) : (
                                <>
                                  {activeMode === "solver_headless" ? (
                                    <Cpu size={14} aria-hidden="true" style={{ color: "var(--fm-hue-physics)" }} />
                                  ) : (
                                    <MonitorPlay size={14} aria-hidden="true" style={{ color: "var(--fm-hue-geometry)" }} />
                                  )}
                                  <button
                                    type="button"
                                    className="tl-context-bar__crumb-btn"
                                    onClick={handleBackToCatalog}
                                  >
                                    {activeMode === "solver_headless" ? "Solvery bez UI" : "UI i solvery przez UI"}
                                  </button>
                                  {isStudyStudioMode && selectedScenario ? (
                                    <>
                                      <span className="tl-context-bar__sep" aria-hidden="true">/</span>
                                      <span className="tl-context-bar__active">
                                        {selectedScenario.latest_version.manifest.title}
                                      </span>
                                    </>
                                  ) : null}
                                </>
                              )}
                            </div>

                            <div className="tl-context-bar__right">
                              {(centerTab === "wizard" || centerTab === "draft" || centerTab === "yaml") &&
                              selectedScenario ? (
                                <button
                                  type="button"
                                  className="fm-button fm-button--ghost"
                                  style={{ minHeight: 24, paddingInline: 8, fontSize: 11 }}
                                  onClick={() => setCenterTab("card")}
                                >
                                  <ArrowLeft size={12} aria-hidden="true" />
                                  <span>Wróć do karty</span>
                                </button>
                              ) : null}
                              {(status?.counts.queue_pending ?? 0) > 0 ? (
                                <button
                                  type="button"
                                  className="tl-pill tl-pill--warn"
                                  style={{ cursor: "pointer" }}
                                  onClick={() => {
                                    selectLeftSection("runs");
                                    setCenterTab("queue");
                                  }}
                                >
                                  W kolejce: {status?.counts.queue_pending}
                                </button>
                              ) : null}
                              <span
                                className={`tl-pill tl-center-mode-badge ${
                                  activeMode === "solver_headless" ? "tl-pill--solver" : "tl-pill--ui"
                                }`}
                              >
                                {activeMode === "solver_headless"
                                  ? "Solvery bez UI"
                                  : "UI i solvery przez UI"}
                              </span>
                            </div>
                          </div>

                          {portalError && <PortalNotice notice={{
                            tone: "danger", text: portalError, retry: () => void refreshPortal(),
                          }} />}
                          {managementError && (centerTab === "suites" || centerTab === "schedules") && (
                            <PortalNotice notice={{
                              tone: "danger", text: managementError, retry: () => setManagementRevision(n => n + 1),
                            }} />
                          )}
                          {notice && <PortalNotice notice={notice} onDismiss={() => notify(null)} />}
                          <div className="tl-center-scroll" ref={centerScrollRef}>
                            {centerTab === "wizard" ? (
                              <StudyWizard
                                targetRevision={targetRevision}
                                checkouts={checkouts}
                                onCancel={() => setCenterTab("card")}
                                onCreated={(saved, campaign) => {
                                  const hasMx3 =
                                    saved.latest_version.source_kind === "mx3" ||
                                    (saved.latest_version.package_files ?? []).includes("reference.mx3");
                                  const nextTab: ScenarioCardSubTab = campaign ? "dag" : "definition";
                                  setScenarios((prev) => upsertScenarioRecord(prev, saved));
                                  setSelectedScenario(saved);
                                  setSelectedVersionId(saved.latest_version_id);
                                  setSelectedCampaignId(campaign?.campaign_id ?? null);
                                  setStudyCampaigns(campaign ? [campaign] : []);
                                  setSelectedDagNode(null);
                                  selectLeftSection("solver_headless");
                                  setScenarioCardSubTab(nextTab);
                                  setStudyFocus(
                                    campaign
                                      ? { kind: "dag", nodeId: null }
                                      : hasMx3
                                        ? { kind: "source_mx3" }
                                        : { kind: "script_base" },
                                  );
                                  setStudyLeftTool("tree");
                                  setStudioOpen(true);
                                  setCenterTab("card");
                                  setCampaignRefreshNonce((n) => n + 1);
                                  if (typeof window !== "undefined") {
                                    const url = new URL(window.location.href);
                                    url.searchParams.delete("run");
                                    url.searchParams.set("scenario", saved.scenario_id);
                                    url.searchParams.set("tab", nextTab);
                                    window.history.replaceState({}, "", url.toString());
                                  }
                                  notify(
                                    campaign
                                      ? `Utworzono badanie '${saved.scenario_id}' i zakolejkowano kampanię ${campaign.campaign_id} (${formatPolishCount(campaign.execution_summary.total, ["zadanie", "zadania", "zadań"])}).`
                                      : `Zapisano badanie '${saved.scenario_id}' (${saved.latest_version_id}).`,
                                  );
                                  void refreshPortal();
                                }}
                              />
                            ) : centerTab === "matrix" ? (
                              <RegressionMatrixView
                                catalogCounts={initialPortalLoaded ? freshnessSummary : null}
                                remoteStatus={remoteStatus}
                                syncingRemote={syncingRemote}
                                rerunningImpacted={rerunningImpacted}
                                refreshNonce={historyRefreshNonce}
                                onSyncRemote={() => void handleSyncRemote()}
                                onRerunImpacted={(opts) => void handleRerunImpacted(opts)}
                                onOpenScenarioHistory={(sid) => {
                                  void loadScenarioDetail(sid, {
                                    openCardTab: true,
                                    subTab: "history",
                                    enterStudio: true,
                                  });
                                }}
                                onOpenRun={handleOpenRunInQueue}
                              />
                            ) : centerTab === "draft" ? (
                              <ScenarioDraftForm
                                state={draftState}
                                editingScenarioId={editingScenarioId}
                                environments={environments}
                                saving={savingDraft}
                                errorMessage={draftError}
                                validationIssues={draftIssues}
                                onChange={handleDraftChange}
                                onSubmit={() => void handleSaveDraft()}
                                onCancel={() => {
                                  draftIdemKeyRef.current = null;
                                  setEditingScenarioId(null);
                                  setDraftDirty(false);
                                  setCenterTab("card");
                                }}
                              />
                            ) : centerTab === "queue" ? (
                              <QueueView
                                queue={queue}
                                total={status?.counts.runs_total}
                                search={filterBySection.runs}
                                onSearch={(runs) => setFilterBySection(prev => ({ ...prev, runs }))}
                                selectedRunId={selectedRunId}
                                onSelectRun={handleOpenRunInQueue}
                                onCancelRun={setCancelRequest}
                                onRerunRun={(run) => void handleRerunRun(run)}
                                rerunBusy={queueingRun}
                                onReturn={studioOpen && selectedScenario && selectedCampaignId ? () => {
                                  selectLeftSection(selectedScenario.mode);
                                  setSelectedRunId(null);
                                  setCenterTab("card");
                                  handleSelectScenarioSubTab("dag");
                                } : undefined}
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
                                selectedCheckout={selectedCheckout}
                                onRefresh={() => void refreshPortal()}
                                onNotice={notify}
                                onError={reportProblem}
                              />
                            ) : centerTab === "environments" ? (
                              <EnvironmentsView
                                environments={environments}
                                workers={workers}
                                nodes={runnerNodes}
                                provisionerAvailable={provisionerAvailable}
                                provisionerReason={provisionerReason}
                                checkouts={checkouts}
                                selectedCheckout={selectedCheckout}
                                onSelectCheckout={(checkoutId, nodeId) => {
                                  setSelectedCheckout(checkoutId);
                                  setTargetRevision((prev) => ({
                                    ...prev,
                                    kind: "worktree",
                                    checkoutId,
                                    nodeId: nodeId ?? prev.nodeId,
                                  }));
                                }}
                                onSelectEnvironment={setSelectedEnvId}
                                onRefresh={() => void refreshPortal()}
                              />
                            ) : centerTab === "yaml" && selectedVersionObj ? (
                              <div className="tl-surface-card">
                                <div className="tl-surface-card__header">
                                  <div>
                                    <h2 className="tl-surface-card__title">
                                      {selectedVersionObj.layout.manifest_path}
                                    </h2>
                                    <p className="tl-surface-card__subtitle">
                                      Wersja <code>{selectedVersionObj.version_id}</code> · Plik
                                      wykonawczy: <code>{selectedVersionObj.layout.entrypoint_path}</code>
                                    </p>
                                  </div>
                                </div>
                                <FullmagCodeEditor
                                  language="yaml"
                                  readOnly
                                  fileLabel={selectedVersionObj.layout.manifest_path}
                                  ariaLabel="Manifest YAML scenariusza"
                                  minHeight={380}
                                  maxHeight={640}
                                  value={selectedVersionObj.manifest_yaml}
                                  testId="yaml-tab-editor"
                                />
                              </div>
                            ) : studioOpen && selectedScenario ? (
                              <ScenarioCard
                                scenario={selectedScenario}
                                selectedVersionId={selectedVersionId}
                                activeSubTab={scenarioCardSubTab}
                                onSelectSubTab={handleSelectScenarioSubTab}
                                studyFocus={studyFocus}
                                onSelectStudyFocus={handleSelectStudyFocus}
                                onSelectVersion={setSelectedVersionId}
                                onEditAsNewVersion={handleEditAsNewVersion}
                                onEnqueueRun={(verId) =>
                                  void handleEnqueueRun(selectedScenario.scenario_id, verId)
                                }
                                onRepeatCommit={(commitSha, verId) =>
                                  void handleEnqueueRun(selectedScenario.scenario_id, verId, {
                                    targetRefKind: "commit_sha",
                                    targetRef: null,
                                    targetCommit: commitSha,
                                    targetCheckout: null,
                                    targetDirty: false,
                                    forceRerun: true,
                                  })
                                }
                                onRunCurrentBranch={(verId) =>
                                  void handleEnqueueRun(selectedScenario.scenario_id, verId, {
                                    targetRefKind:
                                      targetRevision.kind === "branch"
                                        ? "branch"
                                        : "latest_remote_master",
                                    targetRef:
                                      targetRevision.kind === "branch"
                                        ? targetRevision.refName || "master"
                                        : "master",
                                    targetCommit: null,
                                    targetCheckout: null,
                                    targetDirty: false,
                                    forceRerun: false,
                                  })
                                }
                                onOpenRun={handleOpenRunInQueue}
                                onVerifyVersion={(verId) => void handleVerifyVersion(verId)}
                                onActivateVersion={(verId, approved) =>
                                  void handleActivateVersion(verId, approved)
                                }
                                onRollbackVersion={() => void handleRollbackVersion()}
                                onDeleteScenario={(sid) => void handleDeleteScenario(sid)}
                                onOpenYamlTab={() => setCenterTab("yaml")}
                                onOpenRevisionInspector={() => {
                                  setRightSection("revision");
                                  setLayout((prev) => ({ ...prev, rightOpen: true }));
                                }}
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
                                recentRuns={runs.filter(
                                  (r) => r.scenario_id === selectedScenario.scenario_id,
                                )}
                                selectedCampaignId={selectedCampaignId}
                                onSelectCampaignId={setSelectedCampaignId}
                                onCampaignCreated={(campaign) => {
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
                                  notify(
                                    `Zapisano nową rewizję badania ${newVerId} w bazie SQLite.`,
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
                                provisionMode={provisionMode}
                                onSelectProvisionMode={setProvisionMode}
                              />
                            ) : portalError && !initialPortalLoaded ? null : !initialPortalLoaded ? (
                              <div className="tl-surface-card tl-catalog-skeleton" aria-busy="true" data-testid="catalog-loading-skeleton">
                                <div className="tl-skeleton tl-skeleton--title" />
                                <div className="tl-skeleton tl-skeleton--subtitle" />
                                <div className="tl-catalog-grid">
                                  <div className="tl-skeleton tl-skeleton--tile" />
                                  <div className="tl-skeleton tl-skeleton--tile" />
                                  <div className="tl-skeleton tl-skeleton--tile" />
                                  <div className="tl-skeleton tl-skeleton--tile" />
                                </div>
                              </div>
                            ) : scenarios.filter((s) => s.mode === activeMode).length > 0 ? (
                              <div className="tl-catalog-hub" data-testid="catalog-hub-dashboard">
                                <div className="tl-surface-card tl-catalog-hero">
                                  <div className="tl-catalog-hero__copy">
                                    <h2 className="tl-surface-card__title">
                                      {activeMode === "solver_headless"
                                        ? "Katalog badań fizycznych i solverów"
                                        : "Katalog scenariuszy UI i E2E"}
                                    </h2>
                                    <p className="tl-surface-card__subtitle">
                                      Wybierz badanie, aby otworzyć dedykowane środowisko z drzewem pomiarów, skryptami MuMax3/FDM/FEM i kontekstowym inspektorem.
                                    </p>
                                  </div>
                                  <div className="tl-catalog-hero__actions">
                                    <button
                                      type="button"
                                      className="fm-button fm-button--primary"
                                      onClick={() =>
                                        handleStartNewDraft(
                                          activeMode,
                                          activeMode === "ui" ? "interface_only" : undefined,
                                        )
                                      }
                                      data-testid="catalog-hub-new-study-btn"
                                    >
                                      <Plus size={14} aria-hidden="true" />
                                      <span>
                                        {activeMode === "solver_headless" ? "Nowe badanie" : "Nowy szkic UI"}
                                      </span>
                                    </button>
                                  </div>
                                </div>

                                {groupScenariosByFamily(
                                  scenarios.filter((s) => s.mode === activeMode),
                                ).map((group) => (
                                  <section key={group.familyKey} className="tl-catalog-family">
                                    <div className="tl-catalog-family__head">
                                      <h3>{group.label}</h3>
                                      <span className="tl-pill tl-pill--mono">{group.items.length}</span>
                                      {group.impactedCount > 0 ? (
                                        <span className="tl-pill tl-pill--danger">
                                          {group.impactedCount} wymaga powtórzenia
                                        </span>
                                      ) : null}
                                    </div>
                                    <div className="tl-catalog-grid">
                                      {group.items.slice(0, 12).map((sc) => (
                                        <button
                                          key={sc.scenario_id}
                                          type="button"
                                          className="tl-catalog-card"
                                          onClick={() =>
                                            void loadScenarioDetail(sc.scenario_id, {
                                              openCardTab: true,
                                              enterStudio: true,
                                            })
                                          }
                                          data-testid={`catalog-card-${sc.scenario_id}`}
                                        >
                                          <div className="tl-catalog-card__top">
                                            <span className="tl-catalog-card__title">{sc.title}</span>
                                            <span className="tl-pill tl-pill--mono">
                                              v{sc.latest_version_number}
                                            </span>
                                          </div>
                                          <span className="tl-catalog-card__id tl-mono">
                                            {sc.scenario_id}
                                          </span>
                                          <div className="tl-catalog-card__footer">
                                            <FreshnessBadge freshness={sc.freshness} variant="pill" />
                                            {sc.source_kind ? (
                                              <span className="tl-pill tl-pill--solver tl-pill--mono">
                                                {sc.source_kind.toUpperCase()}
                                              </span>
                                            ) : null}
                                            <span className="tl-pill">{sc.product_area}</span>
                                          </div>
                                        </button>
                                      ))}
                                    </div>
                                  </section>
                                ))}
                              </div>
                            ) : (
                              <div className="tl-surface-card" data-testid="empty-workspace-card">
                                <div className="tl-surface-card__header">
                                  <div>
                                    <h2 className="tl-surface-card__title">
                                      FullMagValid — wybierz tryb i utwórz szkic scenariusza
                                    </h2>
                                    <p className="tl-surface-card__subtitle">
                                      Oba główne tryby korzystają ze wspólnej powłoki Control Room,
                                      formatu <code>testlab/v1</code> oraz trwałej kolejki SQLite.
                                    </p>
                                  </div>
                                </div>

                                <div className="tl-mode-grid">
                                  <button
                                    type="button"
                                    className="tl-mode-tile"
                                    data-tone="physics"
                                    onClick={() => handleStartNewDraft("solver_headless")}
                                  >
                                    <span className="tl-mode-tile__icon" aria-hidden="true">
                                      <Cpu size={18} />
                                    </span>
                                    <span>
                                      <span className="tl-mode-tile__title">
                                        Nowy szkic: Solvery bez UI
                                      </span>
                                      <span className="tl-mode-tile__desc">
                                        Tryb <code>solver_headless</code> ·{" "}
                                        <code>&lt;backend&gt;/tests/&lt;id&gt;/scenario.py</code>
                                      </span>
                                    </span>
                                  </button>

                                  <button
                                    type="button"
                                    className="tl-mode-tile"
                                    data-tone="ui"
                                    onClick={() => handleStartNewDraft("ui", "interface_only")}
                                  >
                                    <span className="tl-mode-tile__icon" aria-hidden="true">
                                      <MonitorPlay size={18} />
                                    </span>
                                    <span>
                                      <span className="tl-mode-tile__title">
                                        Nowy szkic: UI i solvery przez UI
                                      </span>
                                      <span className="tl-mode-tile__desc">
                                        Tryb <code>ui</code> (<code>interface_only</code> /{" "}
                                        <code>interface_and_solver</code>) ·{" "}
                                        <code>scenario.spec.ts</code>
                                      </span>
                                    </span>
                                  </button>
                                </div>

                                <button
                                  type="button"
                                  className="fm-button fm-button--primary"
                                  style={{ paddingInline: 14 }}
                                  onClick={() =>
                                    handleStartNewDraft(
                                      activeMode,
                                      activeMode === "ui" ? "interface_only" : undefined,
                                    )
                                  }
                                >
                                  <Plus size={14} aria-hidden="true" />
                                  <span>
                                    Utwórz szkic w bieżącym trybie (
                                    {activeMode === "solver_headless"
                                      ? "Solvery bez UI"
                                      : "UI i solvery przez UI"}
                                    )
                                  </span>
                                </button>
                              </div>
                            )}
                          </div>
                        </div>
                      </section>
                    </div>
                  </div>

                  {layout.rightOpen ? (
                    <>
                      <div
                        role="separator"
                        aria-orientation="vertical"
                        aria-label="Zmień szerokość prawego panelu szczegółów"
                        tabIndex={0}
                        className="fm-resize-handle fm-resize-handle--vertical"
                        onPointerDown={(e) => startResize("right", e.clientX)}
                        onDoubleClick={() =>
                          setLayout((p) => ({ ...p, rightWidth: DEFAULT_LAYOUT.rightWidth }))
                        }
                        onKeyDown={(e) => {
                          if (e.key === "ArrowLeft") {
                            setLayout((p) => ({
                              ...p,
                              rightWidth: Math.min(560, p.rightWidth + 16),
                            }));
                          } else if (e.key === "ArrowRight") {
                            setLayout((p) => ({
                              ...p,
                              rightWidth: Math.max(240, p.rightWidth - 16),
                            }));
                          }
                        }}
                      />

                      <div
                        className="fm-dock-column tl-dock-column--right"
                        style={{ width: `${layout.rightWidth}px` }}
                      >
                        <div
                          className="fm-panel-frame"
                          data-panel-frame="panel-right"
                          data-panel-mode="docked"
                        >
                          <section
                            className="fm-slot"
                            data-slot-id="panel-right"
                            aria-label="Prawy panel szczegółów FullMagValid"
                            style={{ height: "100%" }}
                          >
                            <RightInspectorPanel
                              activeTab={rightSection}
                              scenario={
                                centerTab === "wizard" || centerTab === "draft"
                                  ? null
                                  : selectedScenario
                              }
                              selectedVersionId={selectedVersionId}
                              selectedRun={
                                centerTab === "wizard" || centerTab === "draft"
                                  ? null
                                  : selectedRun
                              }
                              runVersion={selectedRunVersion}
                              environments={environments}
                              onSelectVersion={setSelectedVersionId}
                              onSelectTab={(tab) => {
                                setRightSection(tab);
                                setLayout((prev) => ({ ...prev, rightOpen: true }));
                              }}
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
                              selectedEnvironmentId={selectedEnvId}
                              onSelectEnvironment={setSelectedEnvId}
                              provisionMode={provisionMode}
                              onSelectProvisionMode={setProvisionMode}
                              onOpenRun={handleOpenRunInQueue}
                              onOpenYamlTab={() => setCenterTab("yaml")}
                            />
                          </section>
                        </div>
                      </div>
                    </>
                  ) : null}
                </div>

                <RightSideRail
                  open={layout.rightOpen}
                  activeSection={rightSection}
                  onSelectSection={handleSelectRightSection}
                  studioMode={isStudyStudioMode}
                />
              </div>
            </div>

            <div
              role="separator"
              aria-orientation="horizontal"
              aria-label="Zmień wysokość dolnego doku"
              tabIndex={layout.bottomExpanded ? 0 : -1}
              className="fm-resize-handle fm-resize-handle--horizontal"
              onPointerDown={(e) => {
                if (layout.bottomExpanded) startResize("bottom", e.clientY);
              }}
            />

            <div
              className="fm-workspace-bottom-panel tl-dock-bottom"
              data-folded={!layout.bottomExpanded || undefined}
              style={{ height: layout.bottomExpanded ? `${layout.bottomHeight}px` : "42px" }}
            >
              <div
                className="fm-panel-frame"
                data-panel-frame="panel-bottom"
                data-panel-mode="docked"
              >
                <section
                  className="fm-slot"
                  data-slot-id="panel-bottom"
                  aria-label="Dolny dok dzienników i kolejki"
                >
                  <BottomDock
                    expanded={layout.bottomExpanded}
                    activeTab={bottomTab}
                    events={events}
                    runs={runs}
                    pendingCount={status?.counts.queue_pending}
                    error={queue.recentError}
                    workers={workers}
                    onSelectTab={setBottomTab}
                    onToggleExpanded={() =>
                      setLayout((prev) => ({ ...prev, bottomExpanded: !prev.bottomExpanded }))
                    }
                    onSelectRun={handleOpenRunInQueue}
                  />
                </section>
              </div>
            </div>
          </div>
        </div>

        <StatusBar
          connected={connected}
          status={status}
          selectedEnvironment={selectedEnv}
          theme={theme}
          onOpenRuns={() => {
            selectLeftSection("runs");
            setCenterTab("queue");
            setLayout((prev) => ({ ...prev, leftOpen: true }));
          }}
        />
      </main>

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
        onSelectScenario={(id) => void loadScenarioDetail(id, { openCardTab: true })}
        onClose={() => setPaletteOpen(false)}
      />

      <ApiTokensModal
        open={tokensModalOpen}
        isAdmin={Boolean(authStatus?.is_admin)}
        environments={environments}
        publicOrigin={authStatus?.public_origin ?? null}
        onClose={handleCloseTokensModal}
      />

      <HubUpdateModal
        open={hubUpdateModalOpen}
        isAdmin={Boolean(authStatus?.is_admin)}
        onClose={() => setHubUpdateModalOpen(false)}
        onStatusChange={setHubUpdateStatus}
      />
    </div>
  );
}
