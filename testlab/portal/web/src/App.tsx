import {
  Cpu,
  FileCode2,
  FilePlus2,
  FileText,
  ListChecks,
  MonitorPlay,
  Plus,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type {
  AttemptEventRecord,
  EnvironmentRecord,
  LabRunRecord,
  PortalStatusSnapshot,
  ScenarioDetailRecord,
  ScenarioMode,
  ScenarioRecord,
  UiScope,
  ValidationIssue,
  WorkerRegistrationRecord,
} from "@testlab/contracts";
import { validateScenarioDraftInput } from "@testlab/contracts";

import { ApiClientError, testlabApi } from "./api/client";
import { AppHeader } from "./components/AppHeader";
import { BottomDock, type BottomDockTabId } from "./components/BottomDock";
import { CommandPalette, type CommandPaletteAction } from "./components/CommandPalette";
import { CommandRibbon, type RibbonTabId } from "./components/CommandRibbon";
import { LeftNavigationPanel } from "./components/LeftNavigationPanel";
import { QueueView } from "./components/QueueView";
import { RightInspectorPanel } from "./components/RightInspectorPanel";
import { ScenarioCard } from "./components/ScenarioCard";
import { ScenarioDraftForm } from "./components/ScenarioDraftForm";
import {
  LeftSideRail,
  RightSideRail,
  type LeftSectionId,
  type RightSectionId,
} from "./components/SideRail";
import { StatusBar } from "./components/StatusBar";
import { useTheme } from "./hooks/useTheme";
import {
  buildDraftPayloadFromForm,
  createNeutralDraftState,
  formStateFromVersion,
  resolvePreferredEnvironmentId,
  upsertScenarioRecord,
  type DraftFormState,
} from "./model/draftFormModel";

type CenterTabId = "card" | "draft" | "yaml" | "queue";

interface PersistedLayout {
  leftOpen: boolean;
  rightOpen: boolean;
  bottomExpanded: boolean;
  ribbonExpanded: boolean;
  leftWidth: number;
  rightWidth: number;
  bottomHeight: number;
}

const LAYOUT_STORAGE_KEY = "testlab.workspace.layout.v1";
const DEFAULT_LAYOUT: PersistedLayout = {
  leftOpen: true,
  rightOpen: true,
  bottomExpanded: false,
  ribbonExpanded: true,
  leftWidth: 272,
  rightWidth: 380,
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
      ribbonExpanded:
        typeof parsed.ribbonExpanded === "boolean"
          ? parsed.ribbonExpanded
          : DEFAULT_LAYOUT.ribbonExpanded,
      leftWidth:
        typeof parsed.leftWidth === "number" && parsed.leftWidth >= 200 && parsed.leftWidth <= 400
          ? parsed.leftWidth
          : DEFAULT_LAYOUT.leftWidth,
      rightWidth:
        typeof parsed.rightWidth === "number" &&
        parsed.rightWidth >= 240 &&
        parsed.rightWidth <= 560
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

  // Shell layout state (Control Room parity)
  const [layout, setLayout] = useState<PersistedLayout>(readPersistedLayout);
  const [ribbonTab, setRibbonTab] = useState<RibbonTabId>("scenarios");
  const [leftSection, setLeftSection] = useState<LeftSectionId>("solver_headless");
  const [lastActiveMode, setLastActiveMode] = useState<ScenarioMode>("solver_headless");
  const [rightSection, setRightSection] = useState<RightSectionId>("details");
  const [centerTab, setCenterTab] = useState<CenterTabId>("card");
  const [bottomTab, setBottomTab] = useState<BottomDockTabId>("events");
  const [paletteOpen, setPaletteOpen] = useState(false);
  const centerScrollRef = useRef<HTMLDivElement | null>(null);

  // Server data
  const [connected, setConnected] = useState(true);
  const [status, setStatus] = useState<PortalStatusSnapshot | null>(null);
  const [environments, setEnvironments] = useState<EnvironmentRecord[]>([]);
  const [selectedEnvId, setSelectedEnvId] = useState<string>("");
  const [scenarios, setScenarios] = useState<ScenarioRecord[]>([]);
  const [runs, setRuns] = useState<LabRunRecord[]>([]);
  const [events, setEvents] = useState<AttemptEventRecord[]>([]);
  const [workers, setWorkers] = useState<WorkerRegistrationRecord[]>([]);

  // Selection & filter state
  const [filterText, setFilterText] = useState("");
  const [selectedScenario, setSelectedScenario] = useState<ScenarioDetailRecord | null>(null);
  const [selectedVersionId, setSelectedVersionId] = useState<string | null>(null);
  const [selectedRunId, setSelectedRunId] = useState<string | null>(null);

  // Draft form state
  const [draftState, setDraftState] = useState<DraftFormState>(() =>
    createNeutralDraftState("solver_headless"),
  );
  const [editingScenarioId, setEditingScenarioId] = useState<string | null>(null);
  const [savingDraft, setSavingDraft] = useState(false);
  const [queueingRun, setQueueingRun] = useState(false);
  const [draftError, setDraftError] = useState<string | null>(null);
  const [draftIssues, setDraftIssues] = useState<readonly ValidationIssue[]>([]);
  const [bannerNotice, setBannerNotice] = useState<string | null>(null);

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

  useEffect(() => {
    if (centerScrollRef.current) {
      centerScrollRef.current.scrollTop = 0;
    }
  }, [centerTab, selectedScenario?.scenario_id]);

  const loadScenarioDetail = useCallback(async (scenarioId: string) => {
    try {
      const detail = await testlabApi.getScenario(scenarioId);
      setSelectedScenario(detail);
      setSelectedVersionId(detail.latest_version_id);
      setSelectedRunId(null);
      setCenterTab("card");
    } catch {
      // Keep previous selection on transient error.
    }
  }, []);

  const refreshPortal = useCallback(async () => {
    try {
      const [statusData, envData, scenarioData, runData, eventData, workerData] =
        await Promise.all([
          testlabApi.getStatus(),
          testlabApi.listEnvironments(),
          testlabApi.listScenarios(),
          testlabApi.listRuns(),
          testlabApi.listEvents(80),
          testlabApi.listWorkers(),
        ]);

      setConnected(true);
      setStatus(statusData);
      setEnvironments(envData);
      setScenarios(scenarioData);
      setRuns(runData);
      setEvents(eventData);
      setWorkers(workerData);

      setSelectedEnvId((prev) =>
        resolvePreferredEnvironmentId(envData, activeModeRef.current, prev),
      );
    } catch {
      setConnected(false);
    }
  }, []);

  useEffect(() => {
    void refreshPortal();
  }, [refreshPortal]);

  // Select first scenario in current mode if nothing is selected and not editing a draft
  useEffect(() => {
    if (centerTab === "draft" || centerTab === "queue") return;
    if (leftSection !== "solver_headless" && leftSection !== "ui") return;
    if (selectedScenario && selectedScenario.mode === leftSection) {
      return;
    }
    const modeScenarios = scenarios.filter((s) => s.mode === leftSection);
    if (modeScenarios.length > 0) {
      void loadScenarioDetail(modeScenarios[0]!.scenario_id);
    } else {
      setSelectedScenario(null);
      setSelectedVersionId(null);
    }
  }, [centerTab, leftSection, loadScenarioDetail, scenarios, selectedScenario]);

  const handleSelectLeftSection = useCallback(
    (section: LeftSectionId) => {
      // Exact Control Room choose() behavior: activating the already-open active rail item collapses its panel.
      if (layout.leftOpen && leftSection === section) {
        setLayout((prev) => ({ ...prev, leftOpen: false }));
        return;
      }
      selectLeftSection(section);
      setLayout((prev) => (prev.leftOpen ? prev : { ...prev, leftOpen: true }));
      if (section === "runs") {
        setRibbonTab("runs");
        setCenterTab("queue");
      } else if (section === "environments") {
        setRibbonTab("environments");
      } else if (section === "suites" || section === "schedules") {
        setRibbonTab("suites");
      } else {
        setRibbonTab("scenarios");
        if (centerTab === "queue") setCenterTab("card");
        // Keep environment selector aligned with selected primary mode.
        const envForMode = environments.find((e) => e.supported_modes.includes(section));
        if (envForMode) setSelectedEnvId(envForMode.environment_id);
      }
    },
    [centerTab, environments, layout.leftOpen, leftSection, selectLeftSection],
  );

  const handleSelectRightSection = useCallback(
    (section: RightSectionId) => {
      if (layout.rightOpen && rightSection === section) {
        setLayout((prev) => ({ ...prev, rightOpen: false }));
        return;
      }
      setRightSection(section);
      setLayout((prev) => (prev.rightOpen ? prev : { ...prev, rightOpen: true }));
    },
    [layout.rightOpen, rightSection],
  );

  const handleStartNewDraft = useCallback(
    (mode: ScenarioMode, uiScope: UiScope = "interface_only") => {
      selectLeftSection(mode);
      setLayout((prev) => ({ ...prev, leftOpen: true }));
      setEditingScenarioId(null);
      setDraftState(createNeutralDraftState(mode, uiScope));
      setDraftError(null);
      setDraftIssues([]);
      setBannerNotice(null);
      setCenterTab("draft");
      const envForMode = environments.find((e) => e.supported_modes.includes(mode));
      if (envForMode) setSelectedEnvId(envForMode.environment_id);
    },
    [environments, selectLeftSection],
  );

  const handleEditAsNewVersion = useCallback(() => {
    if (!selectedScenario) return;
    const baseVersion =
      selectedScenario.versions.find((v) => v.version_id === selectedVersionId) ??
      selectedScenario.latest_version;
    setEditingScenarioId(selectedScenario.scenario_id);
    setDraftState(formStateFromVersion(baseVersion, selectedScenario.author));
    setDraftError(null);
    setDraftIssues([]);
    setBannerNotice(null);
    setCenterTab("draft");
  }, [selectedScenario, selectedVersionId]);

  const handleSaveDraft = useCallback(async () => {
    setDraftError(null);
    setDraftIssues([]);

    const payload = buildDraftPayloadFromForm(draftState);
    const localValidation = validateScenarioDraftInput(payload);
    if (!localValidation.ok) {
      setDraftError("Popraw błędy walidacji manifestu testlab/v1 przed zapisem.");
      setDraftIssues(localValidation.errors);
      return;
    }

    setSavingDraft(true);
    try {
      const saved = editingScenarioId
        ? await testlabApi.createScenarioVersion(editingScenarioId, payload)
        : await testlabApi.createScenarioDraft(payload);

      setScenarios((prev) => upsertScenarioRecord(prev, saved));
      setSelectedScenario(saved);
      setSelectedVersionId(saved.latest_version_id);
      selectLeftSection(saved.mode);
      setEditingScenarioId(null);
      setCenterTab("card");
      setBannerNotice(
        `Zapisano ${saved.scenario_id} jako wersję ${saved.latest_version_id} w bazie SQLite.`,
      );
      await refreshPortal();
    } catch (error) {
      if (error instanceof ApiClientError) {
        setDraftError(error.message);
        setDraftIssues(error.issues);
      } else {
        setDraftError(error instanceof Error ? error.message : "Nie udało się zapisać szkicu.");
      }
    } finally {
      setSavingDraft(false);
    }
  }, [draftState, editingScenarioId, refreshPortal, selectLeftSection]);

  const handleEnqueueRun = useCallback(
    async (scenarioId: string, versionId?: string) => {
      setQueueingRun(true);
      setBannerNotice(null);
      try {
        const scenarioItem =
          selectedScenario?.scenario_id === scenarioId
            ? selectedScenario
            : scenarios.find((s) => s.scenario_id === scenarioId);
        const compatibleEnv =
          environments.find(
            (e) =>
              e.environment_id === selectedEnvId &&
              (!scenarioItem || e.supported_modes.includes(scenarioItem.mode)),
          ) ??
          environments.find(
            (e) => !scenarioItem || e.supported_modes.includes(scenarioItem.mode),
          );

        const res = await testlabApi.enqueueRun({
          scenario_id: scenarioId,
          version_id: versionId,
          environment_id: compatibleEnv?.environment_id,
          requested_by: "operator",
        });

        setSelectedRunId(res.lab_run_id);
        setBottomTab("events");
        setLayout((prev) => ({ ...prev, bottomExpanded: true }));
        setBannerNotice(
          `Dodano zlecenie ${res.lab_run_id} (próba ${res.attempt_id ?? "—"}) do trwałej kolejki.`,
        );
        await refreshPortal();
      } catch (error) {
        setBannerNotice(
          error instanceof Error ? `Błąd kolejkowania: ${error.message}` : "Błąd kolejkowania.",
        );
      } finally {
        setQueueingRun(false);
      }
    },
    [environments, refreshPortal, scenarios, selectedEnvId, selectedScenario],
  );

  const handleCancelRun = useCallback(
    async (labRunId: string) => {
      try {
        await testlabApi.cancelRun(labRunId);
        setBannerNotice(`Zarejestrowano anulowanie uruchomienia ${labRunId}.`);
        await refreshPortal();
      } catch (error) {
        setBannerNotice(
          error instanceof Error ? `Błąd anulowania: ${error.message}` : "Błąd anulowania.",
        );
      }
    },
    [refreshPortal],
  );

  // Global keyboard shortcuts (Control Room conventions + Alt+1 / Alt+2 mode switches)
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setPaletteOpen((open) => !open);
        return;
      }
      if ((event.ctrlKey || event.metaKey) && event.key === "F1") {
        event.preventDefault();
        setLayout((prev) => ({ ...prev, ribbonExpanded: !prev.ribbonExpanded }));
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
        setRibbonTab("scenarios");
        return;
      }
      if (event.altKey && !event.ctrlKey && !event.metaKey && event.key === "2") {
        event.preventDefault();
        selectLeftSection("ui");
        setLayout((prev) => ({ ...prev, leftOpen: true }));
        setRibbonTab("scenarios");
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

  const selectedRun = useMemo(
    () => runs.find((r) => r.lab_run_id === selectedRunId) ?? null,
    [runs, selectedRunId],
  );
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
        id: "open-queue",
        label: "Otwórz kolejkę i uruchomienia",
        detail: "SQLite",
        onRun: () => {
          selectLeftSection("runs");
          setCenterTab("queue");
        },
      },
      {
        id: "toggle-theme",
        label: "Przełącz motyw (Catppuccin Mocha / Latte)",
        detail: theme,
        onRun: toggleTheme,
      },
    ],
    [handleStartNewDraft, selectLeftSection, theme, toggleTheme],
  );

  const selectedVersionObj = selectedScenario
    ? (selectedScenario.versions.find((v) => v.version_id === selectedVersionId) ??
      selectedScenario.latest_version)
    : null;

  return (
    <div className="fm-workspace-frame" data-workspace-surface="live">
      <a className="fm-skip-link" href="#fm-main-content">
        Przejdź do obszaru pracy TestLab
      </a>

      <main className="fm-workspace-shell" data-workspace-surface="live">
        <AppHeader
          environments={environments}
          selectedEnvironmentId={selectedEnvId}
          onSelectEnvironment={setSelectedEnvId}
          activeMode={activeMode}
          canEnqueueSelected={Boolean(selectedScenario)}
          activeCancelableRun={activeCancelableRun}
          connected={connected}
          theme={theme}
          ribbonExpanded={layout.ribbonExpanded}
          leftOpen={layout.leftOpen}
          rightOpen={layout.rightOpen}
          bottomExpanded={layout.bottomExpanded}
          onNewDraft={handleStartNewDraft}
          onEnqueueSelected={() => {
            if (selectedScenario) {
              void handleEnqueueRun(
                selectedScenario.scenario_id,
                selectedVersionId ?? selectedScenario.latest_version_id,
              );
            }
          }}
          onCancelRun={(id) => void handleCancelRun(id)}
          onOpenCommandPalette={() => setPaletteOpen(true)}
          onToggleTheme={toggleTheme}
          onToggleRibbon={() =>
            setLayout((prev) => ({ ...prev, ribbonExpanded: !prev.ribbonExpanded }))
          }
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
        />

        <CommandRibbon
          activeTab={ribbonTab}
          onSelectTab={setRibbonTab}
          expanded={layout.ribbonExpanded}
          onToggleExpanded={() =>
            setLayout((prev) => ({ ...prev, ribbonExpanded: !prev.ribbonExpanded }))
          }
          activeMode={activeMode}
          leftOpen={layout.leftOpen}
          rightOpen={layout.rightOpen}
          bottomExpanded={layout.bottomExpanded}
          hasSelectedScenario={Boolean(selectedScenario)}
          onNewDraft={handleStartNewDraft}
          onEditAsNewVersion={handleEditAsNewVersion}
          onShowYaml={() => setCenterTab("yaml")}
          onEnqueueSelected={() => {
            if (selectedScenario) {
              void handleEnqueueRun(
                selectedScenario.scenario_id,
                selectedVersionId ?? selectedScenario.latest_version_id,
              );
            }
          }}
          onRefresh={() => void refreshPortal()}
          onToggleLeftPanel={() =>
            setLayout((prev) => ({ ...prev, leftOpen: !prev.leftOpen }))
          }
          onToggleRightPanel={() =>
            setLayout((prev) => ({ ...prev, rightOpen: !prev.rightOpen }))
          }
          onToggleBottomDock={() =>
            setLayout((prev) => ({ ...prev, bottomExpanded: !prev.bottomExpanded }))
          }
          onSelectSection={handleSelectLeftSection}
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
                  onSelectSection={handleSelectLeftSection}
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
                            aria-label="Panel nawigacji TestLab"
                          >
                            <LeftNavigationPanel
                              activeSection={leftSection}
                              scenarios={scenarios}
                              selectedScenarioId={selectedScenario?.scenario_id ?? null}
                              runs={runs}
                              selectedRunId={selectedRunId}
                              environments={environments}
                              filterText={filterText}
                              onFilterChange={setFilterText}
                              onSelectScenario={(id) => void loadScenarioDetail(id)}
                              onSelectRun={(runId) => {
                                setSelectedRunId(runId);
                                setCenterTab("queue");
                              }}
                              onNewDraft={handleStartNewDraft}
                            />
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
                            setLayout((p) => ({ ...p, leftWidth: Math.max(200, p.leftWidth - 16) }));
                          } else if (e.key === "ArrowRight") {
                            setLayout((p) => ({ ...p, leftWidth: Math.min(400, p.leftWidth + 16) }));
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
                        aria-label="Obszar pracy TestLab"
                        style={{ height: "100%" }}
                      >
                        <div className="tl-center-shell">
                          <div className="tl-center-tabs-bar">
                            <div className="tl-center-tabs" role="tablist" aria-label="Widoki obszaru pracy">
                              <button
                                type="button"
                                role="tab"
                                className="tl-center-tab"
                                aria-selected={centerTab === "card"}
                                onClick={() => setCenterTab("card")}
                              >
                                <FileText size={13} aria-hidden="true" />
                                <span>Karta scenariusza</span>
                              </button>
                              <button
                                type="button"
                                role="tab"
                                className="tl-center-tab"
                                aria-selected={centerTab === "draft"}
                                onClick={() => setCenterTab("draft")}
                              >
                                <FilePlus2 size={13} aria-hidden="true" />
                                <span>
                                  {editingScenarioId ? `Nowa wersja (${editingScenarioId})` : "Nowy szkic"}
                                </span>
                              </button>
                              <button
                                type="button"
                                role="tab"
                                className="tl-center-tab"
                                aria-selected={centerTab === "yaml"}
                                disabled={!selectedScenario}
                                onClick={() => setCenterTab("yaml")}
                              >
                                <FileCode2 size={13} aria-hidden="true" />
                                <span>Manifest testlab/v1</span>
                              </button>
                              <button
                                type="button"
                                role="tab"
                                className="tl-center-tab"
                                aria-selected={centerTab === "queue"}
                                onClick={() => setCenterTab("queue")}
                              >
                                <ListChecks size={13} aria-hidden="true" />
                                <span>Kolejka ({runs.length})</span>
                              </button>
                            </div>

                            <span
                              className={`tl-pill ${
                                activeMode === "solver_headless" ? "tl-pill--solver" : "tl-pill--ui"
                              }`}
                            >
                              {activeMode === "solver_headless"
                                ? "Tryb: Solvery bez UI"
                                : "Tryb: UI i solvery przez UI"}
                            </span>
                          </div>

                          <div className="tl-center-scroll" ref={centerScrollRef}>
                            {bannerNotice ? (
                              <div
                                className="tl-alert tl-alert--ok"
                                role="status"
                                style={{
                                  marginBottom: 12,
                                  display: "flex",
                                  justifyContent: "space-between",
                                  alignItems: "center",
                                  gap: 8,
                                }}
                              >
                                <span>{bannerNotice}</span>
                                <button
                                  type="button"
                                  className="fm-button fm-button--ghost"
                                  style={{ minHeight: 22, paddingInline: 8, fontSize: 11 }}
                                  onClick={() => setBannerNotice(null)}
                                >
                                  Zamknij
                                </button>
                              </div>
                            ) : null}

                            {centerTab === "draft" ? (
                              <ScenarioDraftForm
                                state={draftState}
                                editingScenarioId={editingScenarioId}
                                environments={environments}
                                saving={savingDraft}
                                errorMessage={draftError}
                                validationIssues={draftIssues}
                                onChange={setDraftState}
                                onSubmit={() => void handleSaveDraft()}
                                onCancel={() => {
                                  setEditingScenarioId(null);
                                  setCenterTab("card");
                                }}
                              />
                            ) : centerTab === "queue" ? (
                              <QueueView
                                runs={runs}
                                selectedRunId={selectedRunId}
                                onSelectRun={setSelectedRunId}
                                onCancelRun={(id) => void handleCancelRun(id)}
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
                                <pre className="tl-code-block">{selectedVersionObj.manifest_yaml}</pre>
                              </div>
                            ) : selectedScenario ? (
                              <ScenarioCard
                                scenario={selectedScenario}
                                selectedVersionId={selectedVersionId}
                                onSelectVersion={setSelectedVersionId}
                                onEditAsNewVersion={handleEditAsNewVersion}
                                onEnqueueRun={(verId) =>
                                  void handleEnqueueRun(selectedScenario.scenario_id, verId)
                                }
                                onOpenYamlTab={() => setCenterTab("yaml")}
                                queueing={queueingRun}
                              />
                            ) : (
                              <div className="tl-surface-card" data-testid="empty-workspace-card">
                                <div className="tl-surface-card__header">
                                  <div>
                                    <h2 className="tl-surface-card__title">
                                      TestLab — wybierz tryb i utwórz szkic scenariusza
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
                            aria-label="Prawy panel szczegółów TestLab"
                            style={{ height: "100%" }}
                          >
                            <RightInspectorPanel
                              activeTab={rightSection}
                              scenario={selectedScenario}
                              selectedVersionId={selectedVersionId}
                              selectedRun={selectedRun}
                              environments={environments}
                              onSelectVersion={setSelectedVersionId}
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
                    workers={workers}
                    onSelectTab={setBottomTab}
                    onToggleExpanded={() =>
                      setLayout((prev) => ({ ...prev, bottomExpanded: !prev.bottomExpanded }))
                    }
                    onSelectRun={(runId) => {
                      setSelectedRunId(runId);
                      setCenterTab("queue");
                    }}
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

      <CommandPalette
        open={paletteOpen}
        scenarios={scenarios}
        actions={paletteActions}
        onSelectScenario={(id) => void loadScenarioDetail(id)}
        onClose={() => setPaletteOpen(false)}
      />
    </div>
  );
}
