"use client";

import { RefreshWarning } from "./ui/RefreshWarning";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";

import { ANALYZE_VIEWPORT_MODULE_ID, openAnalyzeSource } from "@/kernel/analysis";
import { openAndActivateServerProject } from "@/kernel/persistence/ScriptProjectActivation";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { analyzeSessionTabs } from "@/kernel/layout/analyzeSessionTabs";
import { homeView } from "@/kernel/layout/homeView";
import {
  instanceOrigin,
  instanceTabs,
  useEmbeddedInstanceTab,
  usePageLocation,
} from "@/kernel/layout/instanceTabs";
import { workspaceViewGeneration } from "@/kernel/layout/localViewGeneration";
import { pendingNavigationBlocked, sessionSwitchBlocked } from "@/kernel/layout/workspaceHistory";
import { remoteBackends } from "@/kernel/remote/remoteBackends";
import { usePlatformBuildIdentity } from "@/kernel/resources/usePlatformBuildIdentity";
import { useHomeAppearance } from "@/kernel/layout/homeAppearance";
import { useInstanceDiscovery } from "@/kernel/resources/instanceDiscoveryResources";
import { useProjectDocumentSnapshot } from "@/kernel/persistence/ProjectDocumentStatus";
import { ControlRoomApiError, isSessionArchiveRequiresImportError } from "@/kernel/api/ControlRoomApi";
import type { ProjectFromScriptLimitGateResource } from "@/kernel/api/apiTypes";
import {
  PLATFORM_OUTPUT_STORAGE_PATH,
  SESSIONS_PATH,
  sessionThumbnailUrl,
} from "@/kernel/api/apiPaths";
import type { ScriptImportLimitDecision } from "@/kernel/persistence/ImportLimitConsent";
import {
  submitWithImportLimitConsent,
} from "@/kernel/persistence/ImportLimitConsent";
import { sessionPreviewSelection } from "@/kernel/layout/sessionPreviewSelection";
import { createAndActivateScriptProject } from "@/kernel/persistence/ScriptProjectActivation";
import { useCanUseLocalDesktopFs, useRuntimeContext } from "@/kernel/runtime/useRuntimeContext";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import { importSessionForViewing } from "./model/sessionArchiveImport";
import { useSessionCollection } from "@/kernel/resources/useSessionCollection";
import { useSessionResourceIdentity, useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";
import type { ModuleProps } from "@/kernel/types";
import { Button } from "@/shared/ui/Button";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
  SheetTrigger,
} from "@/shared/ui/Sheet";

import { HomeSection } from "./home/HomeSection";
import { LAUNCH_TILES } from "./home/LaunchTiles.model";
import { ProjectInspector } from "./inspector/ProjectInspector";
import type { ApiWorkspaceArchivedResult, ApiWorkspaceItem } from "./model/workspaceApiTypes";
import { readProjectArchiveAtPath } from "./model/recentIndexHost";
import { scriptSaveAvailable, type ScriptSaver } from "./model/scriptOpen";
import {
  buildFromScriptRequest,
  buildServerScriptProjectRequest,
  projectCreateFailureMessage,
  type ProjectCreator,
} from "./model/scriptProject";
import { useAuthorName } from "./model/useAuthorName";
import { useExecutionAvailability } from "./model/executionAvailability";
import { useComputeProbe } from "./model/useComputeProbe";
import { useRecentIndex } from "./model/useRecentIndex";
import { useWorkspaceItemDetail, useWorkspaceItems } from "./model/useWorkspaceItems";
import { useWorkspaceArchivedResults } from "./model/useWorkspaceArchivedResults";
import { useWorkspaceScripts } from "./model/useWorkspaceScripts";
import { useWorkspaceSource } from "./model/useWorkspaceSource";
import { registerMicroLabNavigation, startActionDisabledReason } from "./model/startCommands";
import { startScreenStore, type StartScreenHost } from "./model/startScreenState";
import { startSettings } from "./model/startSettings";
import { toast } from "@/shared/ui/toastStore";
import type { RecentEntry } from "./model/types";
import type { WorkspaceItem } from "./model/workspaceItems";
import { ComputeDock } from "./rail/ComputeDock";
import { openSettingsPage, useSettingsPage } from "./sections/SettingsSection.navigation";
import { BuildDetails, BuildStamp } from "./ui/BuildDetails";
import { StartRail } from "./rail/StartRail";
import { useStartPreferences } from "./model/useStartPreferences";
import { StartStatusBar } from "./ui/StartStatusBar";
import { ScriptImportLimitDialog } from "@/shared/domain/limits/ScriptImportLimitDialog";
import { AboutSection } from "./sections/AboutSection";
import { AnalyzeSection } from "./sections/AnalyzeSection";
import { DocsSection } from "./sections/DocsSection";
import { ImportSection } from "./sections/ImportSection";
import { LearnSection } from "./sections/LearnSection";
import { MicroLabSection } from "./sections/MicroLabSection";
import { SettingsSection } from "./sections/SettingsSection";
import { TemplatesSection } from "./sections/TemplatesSection";

const OPEN_SCRIPT_NEEDS_DESKTOP = "Opening a script needs the desktop app or a connected server file browser.";

const SESSION_UNCONFIRMED = "Session status unknown. Retry the connection.";

const START_INSPECTOR_MEDIA_QUERY = "(max-width: 1180px)";

function subscribeStartInspectorLayout(onChange: () => void): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return () => undefined;
  }
  const query = window.matchMedia(START_INSPECTOR_MEDIA_QUERY);
  query.addEventListener("change", onChange);
  return () => query.removeEventListener("change", onChange);
}

function getStartInspectorLayout(): boolean {
  return typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia(START_INSPECTOR_MEDIA_QUERY).matches;
}

/**
 * The launcher shown in place of a workspace. It occupies the body row only,
 * so the menu bar stays mounted and nothing flashes when a project opens.
 */
function selectApiItem(item: ApiWorkspaceItem): void {
  if (item.kind === "project") startScreenStore.setSelectedProject(item.projectId ?? item.id);
  else if (item.kind === "script") startScreenStore.setSelectedScript(item.id);
  else startScreenStore.setSelectedResult(item.id);
}

function renderToolSection(
  section: "analyze" | "microlab" | "docs",
  kernel: ModuleProps["kernel"],
  onSettings: () => void,
) {
  switch (section) {
    case "analyze": return <AnalyzeSection kernel={kernel} />;
    case "microlab": return <MicroLabSection client={kernel.api.microLab} onSettings={onSettings} />;
    case "docs": return <DocsSection />;
  }
}

export function StartScreen({ kernel }: ModuleProps) {
  const sessions = useSessionCollection();
  const sessionIdentity = useSessionResourceIdentity();
  const sessionName = useSessionStatusSelector(
    (status) => status.data?.session?.name ?? null,
    // No session means no status resource to read; do not request one.
    { enabled: sessionIdentity !== null },
  );
  // Subscribing re-renders the tiles when the project controller changes the
  // enablement of workspace.open-project.
  useProjectDocumentSnapshot();
  // The HTTP workspace API is the source of every list when the backend serves
  // it; the desktop host's own data is the fallback, and still serves dialogs,
  // reading and running scripts and revealing files.
  const rawWorkspaceApi = useWorkspaceItems();
  const preferences = useStartPreferences();
  const appearance = useHomeAppearance();
  const build = usePlatformBuildIdentity();
  const apiBuild = build.data;
  const [buildOpen, setBuildOpen] = useState(false);
  const desktopRecent = useRecentIndex();
  const desktopScripts = useWorkspaceScripts();
  const source = useWorkspaceSource(rawWorkspaceApi, desktopRecent, desktopScripts);
  const { recent, scripts, results, workspace: workspaceApi } = source;
  const runtimeContext = useRuntimeContext();
  const canUseDesktopFs = useCanUseLocalDesktopFs();
  const canBrowseServerFiles = Boolean(
    kernel.hasServerFileBrowserHost?.() &&
      kernel.requestServerFileBrowser &&
      runtimeContext.capabilities.server_file_browser,
  );
  const canOpenScript = canUseDesktopFs || canBrowseServerFiles;
  const [scriptFlowNotice, setScriptFlowNotice] = useState<string | null>(null);
  const [scriptImportLimitChallenge, setScriptImportLimitChallenge] =
    useState<ProjectFromScriptLimitGateResource | null>(null);
  const [scriptImportLimitScopeLabel, setScriptImportLimitScopeLabel] = useState("script import");
  const pendingScriptImportDecision = useRef<((decision: ScriptImportLimitDecision) => void) | null>(null);
  const confirmScriptImportLimits = (challenge: ProjectFromScriptLimitGateResource, scopeLabel = "script import") =>
    new Promise<ScriptImportLimitDecision>((resolve) => {
      pendingScriptImportDecision.current?.("cancel");
      pendingScriptImportDecision.current = resolve;
      setScriptImportLimitScopeLabel(scopeLabel);
      setScriptImportLimitChallenge(challenge);
    });
  const resolveScriptImportLimitDecision = (decision: ScriptImportLimitDecision) => {
    const resolve = pendingScriptImportDecision.current;
    if (!resolve) return;
    pendingScriptImportDecision.current = null;
    setScriptImportLimitChallenge(null);
    resolve(decision);
  };
  useEffect(() => () => {
    pendingScriptImportDecision.current?.("cancel");
    pendingScriptImportDecision.current = null;
  }, []);
  const authorName = useAuthorName();
  const {
    section,
    selectedProjectId,
    selectedScriptId,
    selectedResultId,
    openScriptNonce,
  } = useSyncExternalStore(
    startScreenStore.subscribe,
    startScreenStore.getSnapshot,
    startScreenStore.getServerSnapshot,
  );
  const homeViewOpen = useSyncExternalStore(homeView.subscribe, homeView.isOpen, () => false);
  const pageLocation = usePageLocation();
  const prevHomeOpenRef = useRef(homeViewOpen);
  const refetchSessions = sessions.resource.refetch;
  useEffect(() => {
    const wasOpen = prevHomeOpenRef.current;
    prevHomeOpenRef.current = homeViewOpen;
    if (!wasOpen && homeViewOpen && section === "home") {
      refetchSessions();
    }
  }, [homeViewOpen, refetchSessions, section]);
  const [computeDockOpen, setComputeDockOpen] = useState(false);
  const settingsPage = useSettingsPage();
  const activeSettings = section === "settings" ? settingsPage : null;
  const showComputeDetails = computeDockOpen || activeSettings === "compute" || activeSettings === "resources";
  const computeProbe = useComputeProbe(
    canUseDesktopFs && selectedScriptId != null && section === "home",
    activeSettings === "limits" ? "limits" : showComputeDetails ? "details" : "summary",
  );
  const { compute } = computeProbe;
  const executionAvailability = useExecutionAvailability(computeProbe);
  const scriptAvailability = useExecutionAvailability(computeProbe, computeProbe.standaloneScriptGpu);
  const archivedResults = useWorkspaceArchivedResults(section === "home", homeViewOpen);
  const apiScope = kernel.api.resourceCacheScope;
  const currentApiScope = useRef(apiScope);
  useLayoutEffect(() => {
    currentApiScope.current = apiScope;
  }, [apiScope]);
  // Home lies over the workspace while sessions are open; list all live
  // sessions on this backend so each simulation stays reachable (including
  // sessions created concurrently or by a Python script).
  const activeSessions = useMemo(
    () =>
      (sessions.resource.data?.sessions ?? [])
        .filter((entry) => entry.status !== "preview")
        .map((entry) => ({
          sessionId: entry.session_id,
          sessionScope: entry.session_scope ?? null,
          name: entry.name,
          status: entry.status,
          current: entry.current,
          hasThumbnail: Boolean(entry.has_thumbnail),
          thumbnailUrl: entry.has_thumbnail
            ? kernel.api.sessions.thumbnailUrl(entry.session_id, entry.thumbnail_revision)
            : null,
        })),
    [kernel.api.sessions, sessions.resource.data],
  );
  // Other instances open in tabs of this page; inside another instance's tab
  // the host page owns the tabs, so the section is not offered there.
  const embeddedInTab = useEmbeddedInstanceTab();
  const discovery = useInstanceDiscovery({ enabled: !embeddedInTab });
  const otherInstances = useMemo(
    () =>
      (discovery.data?.instances ?? []).flatMap((instance) => {
        if (instance.is_self) return [];
        const session = instance.sessions.find((entry) => entry.current);
        const peerOrigin = pageLocation ? instanceOrigin(instance.port, pageLocation) : null;
        return [{
          port: instance.port,
          session: session
            ? {
                sessionId: session.session_id,
                name: session.name,
                status: session.status,
                hasThumbnail: Boolean(session.has_thumbnail),
                thumbnailUrl:
                  session.has_thumbnail && peerOrigin
                    ? sessionThumbnailUrl(
                        peerOrigin,
                        session.session_id,
                        session.thumbnail_revision,
                      )
                    : null,
              }
            : null,
        }];
      }),
    [discovery.data, pageLocation],
  );
  // Replacement requires a matching execution-session status. Previews have
  // their own lifecycle and never count as the current authoring workspace.
  const canCreateProblem =
    sessions.state === "no-session" ||
    (sessions.state === "ready" && sessionIdentity !== null);

  const host = useMemo<StartScreenHost>(
    () => ({
      createProblemDisabledReason: canCreateProblem ? null : SESSION_UNCONFIRMED,
      openScriptDisabledReason: canOpenScript ? null : OPEN_SCRIPT_NEEDS_DESKTOP,
      disabledReason: (commandId, context) =>
        kernel.commands.get(commandId)?.disabledReason?.(context) ?? null,
      execute: (commandId, context) => kernel.commands.execute(commandId, context),
      isEnabled: (commandId, context) => kernel.commands.isEnabled(commandId, context),
    }),
    [canCreateProblem, canOpenScript, kernel.commands],
  );

  // One flow for the tile, the list buttons and the palette command: pick a
  // script, make sure the list shows scripts, and select the result so the
  // inspector describes it. Each request carries a new number; handle it once.
  const handledOpenScript = useRef(openScriptNonce);
  const pickAndOpen = scripts.pickAndOpen;
  useEffect(() => {
    if (openScriptNonce <= handledOpenScript.current) {
      // The store restarts its counter when the screen detaches.
      handledOpenScript.current = openScriptNonce;
      return;
    }
    handledOpenScript.current = openScriptNonce;
    startScreenStore.setSection("home");
    setScriptFlowNotice(null);
    void pickAndOpen().then(({ item, failure }) => {
      if (failure) {
        setScriptFlowNotice(failure);
        return;
      }
      if (!item) return;
      if (startSettings.getSnapshot().recentKind === "project") {
        startSettings.update({ recentKind: "all" });
      }
      startScreenStore.setSelectedScript(item.id);
    });
  }, [openScriptNonce, pickAndOpen]);

  useEffect(() => {
    const detach = startScreenStore.attach(host);
    // Palette and menus read enablement at render time; tell them it changed.
    kernel.commands.refresh();
    return () => {
      detach();
      kernel.commands.refresh();
    };
  }, [host, kernel.commands]);

  useEffect(() => registerMicroLabNavigation(kernel.commands), [kernel.commands]);

  const context = createCommandContext("menu", kernel, {
    sessionScopeKey: null,
    sourceDetail: "start-screen",
  });
  const disabledReasons: Record<string, string | null> = {};
  for (const tile of LAUNCH_TILES) {
    disabledReasons[tile.commandId] = startActionDisabledReason(tile.commandId, host, context);
  }
  const browseDisabledReason = startActionDisabledReason("start.browse", host, context);

  const runCommand = (commandId: string) => {
    if (commandId === "start.connect-remote") {
      remoteBackends.openDialog();
      return;
    }
    void kernel.commands.execute(commandId, context).then((result) => {
      // Opening a project leaves Home; creating one is closed by the session change.
      if (commandId === "start.browse" && result.status === "completed") homeView.close();
    });
  };

  const finishOpening = () => {
    if (homeView.getSection() !== "analyze") homeView.close();
  };

  const openArchive = async (
    archive: Awaited<ReturnType<typeof readProjectArchiveAtPath>>,
    failure: string,
  ): Promise<string | null> => {
    if (!archive.ok) return `${failure}: ${archive.reason}`;
    const result = await kernel.commands.execute("workspace.open-project", {
      ...context,
      input: archive.source,
    });
    if (result.status === "completed") finishOpening();
    return result.status === "failed" ? (result.message ?? `${failure}.`) : null;
  };

  const openFile = async (
    file: File,
    sessionArchive = false,
  ): Promise<
    | string
    | null
    | {
        readonly message: string;
        readonly stagedImportToken: string | null;
        readonly serverPath: string | null;
      }
  > => {
    if (sessionArchive && typeof kernel.api.persistence.imports.uploadArchive === "function") {
      const staged = await kernel.api.persistence.imports.uploadArchive(file).promise;
      return {
        message: "Review the saved session before opening it for viewing.",
        stagedImportToken: staged.staged_import_token,
        serverPath: null,
      };
    }
    if (
      runtimeContext.capabilities.server_project_io &&
      kernel.projectDocument &&
      typeof kernel.api.persistence.projects.uploadArchive === "function"
    ) {
      try {
        const uploaded = await kernel.api.persistence.projects.uploadArchive(file, {
          open: true,
        }).promise;
        if (uploaded.server_path) {
          const result = await kernel.commands.execute("workspace.open-project", {
            ...context,
            input: {
              path: uploaded.server_path,
              workspaceItemId: uploaded.workspace_item_id ?? undefined,
            },
          });
          if (result.status === "completed") finishOpening();
          if (result.sessionArchiveImport) {
            return { message: result.message || "This archive contains a session.", ...result.sessionArchiveImport };
          }
          return result.status === "failed"
            ? (result.message ?? `Could not open ${file.name}.`)
            : null;
        }
        if (uploaded.project) {
          await openAndActivateServerProject(context, { uploaded: uploaded.project });
          finishOpening();
          return null;
        }
      } catch (error) {
        if (isSessionArchiveRequiresImportError(error)) {
          return {
            message:
              error.message ||
              `${file.name} is a runtime session archive rather than a project document.`,
            serverPath: error.details.server_path,
            stagedImportToken: error.details.staged_import_token,
          };
        }
        return error instanceof Error
          ? error.message
          : `Could not upload ${file.name}.`;
      }
    }
    return openArchive(
      { ok: true, source: { bytes: new Uint8Array(await file.arrayBuffer()), fileName: file.name } },
      `Could not open ${file.name}`,
    );
  };

  const openServerProjectPath = async (
    path: string,
  ): Promise<
    | string
    | null
    | {
        readonly message: string;
        readonly stagedImportToken: string | null;
        readonly serverPath: string | null;
      }
  > => {
    try {
      const result = await kernel.commands.execute("workspace.open-project", {
        ...context,
        input: { path },
      });
      if (result.status === "completed") {
        finishOpening();
        return null;
      }
      if (result.sessionArchiveImport) {
        return { message: result.message || "This archive contains a session.", ...result.sessionArchiveImport };
      }
      return result.status === "failed"
        ? (result.message ?? `Could not open ${path}.`)
        : null;
    } catch (error) {
      if (isSessionArchiveRequiresImportError(error)) {
        return {
          message:
            error.message ||
            "This .fms file is a runtime session archive rather than a project document.",
          serverPath: error.details.server_path ?? path,
          stagedImportToken: error.details.staged_import_token,
        };
      }
      return error instanceof Error ? error.message : `Could not open ${path}.`;
    }
  };

  const importScope = sessions.state === "ready" ? sessionRequestScopeKey(sessionIdentity) : null;
  const emptyWorkspace = sessions.state === "no-session" &&
    sessions.resource.data?.sessions.every((session) => session.status === "preview");
  const sessionImportKey = !sessions.resource.refreshError && (importScope || emptyWorkspace)
    ? JSON.stringify([kernel.api.resourceCacheScope, importScope])
    : null;
  const importStagedSession = async (target: {
    readonly stagedImportToken?: string | null;
    readonly serverPath?: string | null;
  }): Promise<string | null> => {
    if (!sessionImportKey) return SESSION_UNCONFIRMED;
    const failure = await importSessionForViewing(kernel, importScope, target);
    if (!failure) finishOpening();
    return failure;
  };

  const importStl = async (
    file: File,
    units: "m" | "mm" | "um" | "nm",
    scale: number,
  ): Promise<string | null> => {
    const result = await kernel.commands.execute(
      "geometry.import-stl",
      createCommandContext("menu", kernel, {
        input: { file, scale, units },
        sourceDetail: "start-screen",
      }),
    );
    if (result.status === "completed") {
      homeView.close();
      return null;
    }
    return result.message ?? "The STL surface could not be imported.";
  };

  const createFemWorkspace = async (): Promise<string | null> => {
    const result = await kernel.commands.execute(
      "workspace.new-problem",
      createCommandContext("menu", kernel, {
        input: { solver: "FEM" },
        sourceDetail: "start-screen",
      }),
    );
    return result.status === "failed"
      ? (result.message ?? "Could not open FEM workspace setup.")
      : null;
  };

  const stlWorkspaceState = sessionIdentity !== null
    ? "active"
    : sessions.state === "no-session"
      ? "none"
      : "unconfirmed";

  const openRecent = async (entry: RecentEntry): Promise<string | null> => {
    if (entry.status === "missing") {
      return `${entry.name} is no longer at ${entry.path}. Rebuild the index or remove it from the list.`;
    }
    if (source.origin === "api" || !canUseDesktopFs) {
      const result = await kernel.commands.execute("workspace.open-project", {
        ...context,
        input: {
          path: entry.path,
          workspaceItemId: entry.workspaceId ?? undefined,
        },
      });
      if (result.status === "completed") homeView.close();
      return result.status === "failed"
        ? (result.message ?? `Could not open ${entry.name}.`)
        : null;
    }
    const archive = await readProjectArchiveAtPath(entry.path, {
      canUseLocalDesktopFs: canUseDesktopFs,
    });
    return openArchive(archive, `Could not open ${entry.name}`);
  };

  // The runtime restores a checkpoint into the open session that owns the run
  // (study.restore-checkpoint -> POST .../persistence/checkpoints/{id}/restore),
  // leaving it paused; the workspace behind Home takes over from there.
  const resumeContinue = async (checkpointId: string, entry: RecentEntry): Promise<string | null> => {
    const result = await kernel.commands.execute(
      "study.restore-checkpoint",
      createCommandContext("menu", kernel, {
        input: { checkpointId },
        sourceDetail: "start-screen",
      }),
    );
    if (result.status === "completed") {
      homeView.close();
      return null;
    }
    return result.message ?? `Could not restore the checkpoint of ${entry.name}.`;
  };

  // Discard deletes the checkpoint through the open session's runtime
  // (study.discard-checkpoint -> DELETE .../persistence/checkpoints/{id}). Home
  // stays up; the refetched catalogue decides what the card offers next.
  const discardContinue = async (checkpointId: string, entry: RecentEntry): Promise<string | null> => {
    const result = await kernel.commands.execute(
      "study.discard-checkpoint",
      createCommandContext("menu", kernel, {
        input: { checkpointId },
        sourceDetail: "start-screen",
      }),
    );
    return result.status === "completed"
      ? null
      : (result.message ?? `Could not discard the checkpoint of ${entry.name}.`);
  };

  // A template or translated .mx3 is a Python script: the host saves it through
  // its native Save dialog, then Home shows the new script selected so its
  // inspector (and Run in new window, which asks for consent itself) is next.
  const saveNew = scripts.saveNew;
  const scriptSaver: ScriptSaver | null =
    (canUseDesktopFs && scriptSaveAvailable()) || canBrowseServerFiles
      ? async (request) => {
          const outcome = await saveNew(request);
          if (outcome.kind === "saved") {
            if (startSettings.getSnapshot().recentKind === "project") {
              startSettings.update({ recentKind: "all" });
            }
            setScriptFlowNotice(null);
            startScreenStore.setSection("home");
            startScreenStore.setSelectedScript(outcome.item.id);
          }
          return outcome;
        }
      : null;

  // Create project: the consent prompt already ran (CreateProjectAction), so
  // the controller may send `consent.executed_by_user`. The new document opens
  // like an opened archive: Home closes and the workspace takes over, where the
  // fidelity banner reports whether the exported scene matches the script.
  const projectDocument = kernel.projectDocument;
  const projectCreator: ProjectCreator | null = projectDocument
    ? async (script, options) => {
        try {
          const response = await createAndActivateScriptProject(
            kernel,
            buildFromScriptRequest(script, options),
            confirmScriptImportLimits,
            options
              ? {
                  outputStorage: options.outputStorage,
                  createNewSlot: options.createNewSlot,
                  requestedDevice: options.requestedDevice,
                  requestedPrecision: options.requestedPrecision,
                }
              : undefined,
          );
          if (options?.rememberStorageDefaults && options.storageDefaultsToSave) {
            try {
              await kernel.api.platform.saveOutputStorageDefaults(options.storageDefaultsToSave);
              kernel.resources.invalidate(
                PLATFORM_OUTPUT_STORAGE_PATH,
                `saved:${response.project_id}`,
              );
            } catch (cause) {
              toast.warning(
                "Storage defaults not saved",
                cause instanceof Error ? cause.message : "Project was created using your selected directories.",
              );
            }
          }
          homeView.close();
          return {
            kind: "created",
            projectName: response.name,
            fidelity: response.script_import.fidelity,
          };
        } catch (error) {
          return { kind: "failed", message: projectCreateFailureMessage(error) };
        }
      }
    : null;

  const createProjectFromServerScript = projectDocument
    ? async (item: WorkspaceItem) => {
        try {
          await createAndActivateScriptProject(
            kernel,
            buildServerScriptProjectRequest({
              workspaceItemId: typeof item.id === "string" ? item.id : null,
              serverPath: typeof item.id === "string" ? null : item.path,
              projectName: item.name.replace(/\.py$/i, "").trim() || item.name,
              origin: "script_file",
            }),
            confirmScriptImportLimits,
          );
          homeView.close();
          return null;
        } catch (error) {
          return projectCreateFailureMessage(error);
        }
      }
    : undefined;

  const previewCreator: ProjectCreator = async (script) => {
    try {
      const api = kernel.api;
      const scope = api.resourceCacheScope;
      const request = buildFromScriptRequest(script);
      const preview = await submitWithImportLimitConsent({
        request,
        submit: (submittedRequest) => api.sessions.previews.fromScript(submittedRequest),
        withConsent: (baseRequest, limit_consent) => ({ ...baseRequest, limit_consent }),
        updateLimits: (patch) => api.workspace.updateLimits(patch),
        confirm: confirmScriptImportLimits,
        scopeLabel: "script preview",
        assertCurrent: () => {
          if (api.resourceCacheScope !== scope) throw new Error("The API connection changed.");
        },
      });
      if (api.resourceCacheScope !== scope) throw new Error("The API connection changed.");
      kernel.resources.invalidate(SESSIONS_PATH, `opened:${preview.session_id}`);
      sessionPreviewSelection.select(preview.session_id);
      return { kind: "preview" };
    } catch (error) {
      return { kind: "failed", message: error instanceof Error ? error.message : "Unable to open the preview." };
    }
  };

  // Legacy navigation for callers without the standalone playback command.
  const openResults = async (entry: RecentEntry): Promise<string | null> => {
    const failure = await openRecent(entry);
    if (failure === null) kernel.layout.setActiveTab("results");
    return failure;
  };

  const openSavedPlayback = async (
    item: ApiWorkspaceItem,
    archive?: { runId: string; discretization: "fdm" | "fem" },
  ): Promise<string | null> => {
    if (pendingNavigationBlocked(kernel)) return null;
    const savedSource = {
      kind: "saved-run" as const,
      id: archive ? `saved-run:${item.path}` : `saved-run:workspace-item:${item.id}`,
      runId: archive?.runId ?? item.id,
      workspaceItemId: item.id,
      folderPath: item.path,
      label: item.name,
      ...(archive ? { discretization: archive.discretization } : {}),
    };
    analyzeSessionTabs.openNew({
      mode: "standalone-folder",
      title: item.name,
      leftDrawerView: "analyze-tree",
      initialAnalysisState: {
        activeSource: savedSource,
        activeModuleId: "analysis.runs",
      },
      initialWorkspaceState: {
        sources: [savedSource],
        selection: { kind: "source", sourceId: savedSource.id },
      },
    });
    kernel.layout.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
    kernel.layout.setFocusedSlot("viewport-main");
    if (kernel.api && kernel.analyzeWorkspace) {
      void openAnalyzeSource(
        { source: savedSource },
        {
          api: kernel.api,
          analysisContext: kernel.analysisContext,
          analyzeWorkspace: kernel.analyzeWorkspace,
          derivedRegistry: kernel.derivedDatasets,
          layout: kernel.layout,
        },
      );
    }
    return null;
  };

  const openArchivedResult = async (
    entry: ApiWorkspaceArchivedResult,
  ): Promise<string | null> => {
    const scope = currentApiScope.current;
    const intent = startScreenStore.getSnapshot();
    const viewGeneration = workspaceViewGeneration.current();
    const homeViewOpen = homeView.isOpen();
    const intentIsCurrent = () =>
      currentApiScope.current === scope &&
      intent.section === "home" &&
      startScreenStore.getSnapshot() === intent &&
      homeView.isOpen() === homeViewOpen &&
      workspaceViewGeneration.current() === viewGeneration;
    const restoredNotice = "The result was restored. Open it from Home → Results.";
    try {
      const item = await archivedResults.restore(entry.id);
      if (!intentIsCurrent()) return restoredNotice;
      let discretization: "fdm" | "fem";
      try {
        const playback = await kernel.api.workspace.playback(item.id);
        discretization = playback.fem_mesh ? "fem" : "fdm";
      } catch (error) {
        if (!intentIsCurrent()) return restoredNotice;
        startScreenStore.setSelectedResult(item.id);
        if (error instanceof ControlRoomApiError && (
          error.code === "saved_playback_unsupported" ||
          error.code === "saved_playback_missing" ||
          error.code === "saved_playback_invalid"
        )) return null;
        const message = error instanceof Error ? error.message : String(error);
        return `The result was restored. Playback could not load: ${message}`;
      }
      if (!intentIsCurrent()) return restoredNotice;
      return openSavedPlayback(item, { runId: entry.run_id, discretization });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      return `Could not restore ${entry.name}: ${message}`;
    }
  };

  const selectedScript =
    scripts.state.kind === "ready"
      ? (scripts.state.items.find((item) => item.id === selectedScriptId) ?? null)
      : null;

  const selectedEntry =
    recent.state.kind === "ready"
      ? (recent.state.index.entries.find(
          (e) =>
            e.workspaceId === selectedProjectId ||
            e.projectId === selectedProjectId,
        ) ?? null)
      : null;

  const selectedResult =
    results.state.kind === "ready" && selectedResultId !== null
      ? (results.state.items.find((item) => item.id === selectedResultId) ?? null)
      : null;
  const isCompact = useSyncExternalStore(
    subscribeStartInspectorLayout,
    getStartInspectorLayout,
    () => false,
  );
  const showInspector = section === "home" && Boolean(selectedEntry || selectedScript || selectedResult);
  const [detailsOpen, setDetailsOpen] = useState(false);

  // The backend reads the selected item's file; only an API item has an id to ask for.
  const selectedApiId =
    source.origin !== "api"
      ? null
      : (selectedEntry?.workspaceId ??
        (typeof selectedScript?.id === "string" ? selectedScript.id : null) ??
        selectedResult?.id ??
        null);
  const itemDetail = useWorkspaceItemDetail(selectedApiId);

  const addByPath =
    source.origin === "api"
      ? async (path: string): Promise<string | null> => {
          const added = await workspaceApi.addByPath(path);
          if ("failure" in added) return added.failure;
          if (startSettings.getSnapshot().recentKind !== "all") {
            startSettings.update({ recentKind: "all" });
          }
          selectApiItem(added.item);
          return null;
        }
      : null;

  const initialFocusRef = useRef<HTMLButtonElement>(null);
  const mainRef = useRef<HTMLElement>(null);
  const railRef = useRef<HTMLDivElement>(null);
  const previousSection = useRef(section);

  useEffect(() => {
    // Lazy Home mounting must not steal focus from a menu the user opened
    // while resources were loading.
    const active = document.activeElement;
    if (!active || active === document.body || active === document.documentElement) {
      initialFocusRef.current?.focus({ preventScroll: true });
    }
  }, []);

  // A section change moves focus to the new content, except when it came from
  // the rail, where the user is still navigating, or when DocsSection focuses
  // its own search input.
  useEffect(() => {
    if (previousSection.current === section) return;
    previousSection.current = section;
    if (mainRef.current) {
      mainRef.current.scrollTop = 0;
    }
    setDetailsOpen(false);
    const active = typeof document === "undefined" ? null : document.activeElement;
    if (active && railRef.current?.contains(active)) return;
    if (section === "docs") return;
    mainRef.current?.focus();
  }, [section]);

  const projectInspector = showInspector ? (
    <ProjectInspector
      compute={compute}
      detail={itemDetail}
      entry={selectedEntry}
      onOpenResults={openResults}
      onSelectResult={(id) => startScreenStore.setSelectedResult(id)}
      archiveUrl={workspaceApi.archiveUrl}
      onForget={(projectId) => {
        startScreenStore.setSelectedProject(null);
        void recent.forget(selectedEntry?.workspaceId ?? projectId);
      }}
      onOpen={openRecent}
      onTogglePin={(projectId, pinned) =>
        void recent.pin(selectedEntry?.workspaceId ?? projectId, pinned)
      }
      openDisabledReason={browseDisabledReason}
      result={selectedResult}
      resultActions={{
        readOnly: scripts.readOnly,
        thumbnailUrl: workspaceApi.thumbnailUrl,
        archiveUrl: workspaceApi.archiveUrl,
        loadFrames: workspaceApi.loadFrames,
        onTogglePin: results.pin,
        onForget: (id) => {
          startScreenStore.setSelectedResult(null);
          void results.forget(id);
        },
        onSelectSource: selectApiItem,
        onOpenPlayback: openSavedPlayback,
        onOpenResults: async (project) => {
          const entry =
            recent.state.kind === "ready"
              ? recent.state.index.entries.find((e) => e.workspaceId === project.id)
              : undefined;
          return entry
            ? openResults(entry)
            : `${project.name} is not in the project list; refresh the list and try again.`;
        },
      }}
      script={selectedScript}
      scriptActions={{
        readOnly: scripts.readOnly,
        desktopIdOf: scripts.desktopIdOf,
        thumbnailUrl: workspaceApi.thumbnailUrl,
        onSelectResult: (id) => startScreenStore.setSelectedResult(id),
        onOpen: scripts.open,
        onReveal: scripts.reveal,
        onReadText: scripts.readText,
        onRunFinished: () => void scripts.refresh(),
        onTogglePin: scripts.pin,
        onForget: (id) => {
          startScreenStore.setSelectedScript(null);
          void scripts.forget(id);
        },
        onCreateProjectFromScript: createProjectFromServerScript,
        executionAvailability: scriptAvailability,
      }}
      projectCreator={projectCreator}
      scriptSaver={scriptSaver}
      section={section}
      templateId={null}
      session={recent.state.kind === "ready" ? recent.state.index.continue : undefined}
      index={recent.state}
    />
  ) : null;

  // Hide the compute dock completely while disconnected from the backend so
  // background reconnect polling never causes layout jumps on Home.
  const backendConnected =
    sessions.state === "no-session" || sessions.state === "ready";
  const showComputeDock =
    backendConnected ||
    compute != null ||
    Boolean(computeProbe.nodeInventory?.hasSnapshot);

  return (
    <Sheet
      open={isCompact && detailsOpen && showInspector}
      onOpenChange={setDetailsOpen}
    >
      <div
        className="fm-start"
        data-inspector={showInspector ? "visible" : "hidden"}
        data-section={section}
        data-density={appearance.density}
        data-glass={appearance.glass ? "on" : "off"}
        data-motion={appearance.motion ? "on" : "off"}
        data-home-layout={appearance.homeLayout}
      >
      <StartRail
        onRunCommand={runCommand}
        ref={railRef}
        section={section}
      />
      <main className="fm-start__content" id="fm-main-content" ref={mainRef} tabIndex={-1}>
        {workspaceApi.state.kind === "ready" && workspaceApi.state.refreshFailed && (
          <RefreshWarning label="Could not refresh recent items. Showing the last list." retry={workspaceApi.refresh} />
        )}
        {showInspector && itemDetail.kind === "ready" && (
          <RefreshWarning label="Could not refresh item details." retry={itemDetail.retry} />
        )}
        {showInspector && itemDetail.kind === "unavailable" && itemDetail.retry && (
          <RefreshWarning label={itemDetail.reason} retry={() => { workspaceApi.refresh(); itemDetail.retry?.(); }} />
        )}
        {isCompact && showInspector ? (
          <div className="fm-start__details-action">
            <SheetTrigger asChild>
              <Button data-start-details-trigger size="sm" type="button" variant="secondary">Details</Button>
            </SheetTrigger>
          </div>
        ) : null}
        <div className="fm-start__content-inner">
          {section === "home" ? (
            <HomeSection
              browseDisabledReason={browseDisabledReason}
              disabledReasons={disabledReasons}
              initialFocusRef={initialFocusRef}
              name={appearance.author.name || authorName}
              layout={appearance.homeLayout}
              recent={recent}
              scripts={scripts}
              results={results}
              archivedResults={archivedResults}
              onAddPath={addByPath}
              canOpenScript={canOpenScript}
              onOpenScript={() => runCommand("start.open-script")}
              scriptFlowNotice={scriptFlowNotice}
              compute={compute}
              onOpenRecent={openRecent}
              onOpenResult={openSavedPlayback}
              onOpenArchivedResult={openArchivedResult}
              onResumeContinue={resumeContinue}
              onDiscardContinue={discardContinue}
              onRunCommand={runCommand}
              activeSessions={activeSessions}
              onOpenActiveSession={(sessionId) => {
                if (sessionId) {
                  if (sessionSwitchBlocked(kernel, sessionIdentity?.sessionId, sessionId)) return;
                  sessionPreviewSelection.select(null);
                  analyzeSessionTabs.deactivate();
                  kernel.api.setActiveSessionId(sessionId);
                  homeView.close();
                  return;
                }
                runCommand("workspace.return-to-workspace");
              }}
              onCloseActiveSession={(sessionId, sessionScope) => {
                if (sessionId === sessionIdentity?.sessionId && pendingNavigationBlocked(kernel)) return;
                const resolvedScope =
                  sessionScope?.trim() ||
                  sessions.resource.data?.sessions
                    .find((entry) => entry.session_id === sessionId)
                    ?.session_scope?.trim() ||
                  undefined;
                homeView.keepOpenAfterSessionClose(
                  activeSessions
                    .map((entry) => entry.sessionId)
                    .filter((id) => id !== sessionId),
                );
                return kernel.api.sessions
                  .delete(
                    sessionId,
                    resolvedScope ? { sessionScopeKey: resolvedScope } : undefined,
                  )
                  .then(() => {
                    if (kernel.api.getActiveSessionId() === sessionId) {
                      kernel.api.setActiveSessionId(null);
                    }
                    kernel.resources.invalidate(SESSIONS_PATH, `deleted:${sessionId}:${Date.now()}`);
                  })
                  .catch((error: unknown) => {
                    kernel.resources.invalidate(
                      SESSIONS_PATH,
                      `delete-failed:${sessionId}:${Date.now()}`,
                    );
                    throw error;
                  });
              }}
              otherInstances={otherInstances}
              onOpenInstance={embeddedInTab ? undefined : instanceTabs.open}
            />
          ) : section === "templates" ? (
            <TemplatesSection compute={compute} scriptSaver={scriptSaver} projectCreator={projectCreator} />
          ) : section === "import" ? (
            <ImportSection
              onOpenFile={openFile}
              onOpenServerProject={openServerProjectPath}
              onImportStagedSession={importStagedSession}
              sessionImportKey={sessionImportKey}
              sessionName={importScope ? sessionName?.trim() || sessionIdentity?.sessionId || "the current session" : null}
              onCreateFemWorkspace={createFemWorkspace}
              onImportStl={importStl}
              projectCreator={projectCreator}
              previewCreator={previewCreator}
              scriptSaver={scriptSaver}
              openDisabledReason={browseDisabledReason}
              stlWorkspaceState={stlWorkspaceState}
            />
          ) : section === "settings" ? (
            <SettingsSection
              preferences={preferences}
              authorName={authorName}
              apiBuild={apiBuild}
              onBuildDetails={() => setBuildOpen(true)}
              microLab={kernel.api.microLab}
              compute={compute}
              nodeInventory={computeProbe.nodeInventory}
              canEditNodePolicy={computeProbe.canEditNodePolicy}
              onUpdateNodePolicy={computeProbe.updateNodePolicy}
              canPublishExecutionProfiles={computeProbe.canPublishExecutionProfiles}
              onPublishExecutionProfile={computeProbe.publishExecutionProfile}
              computeError={computeProbe.error}
              refreshing={computeProbe.refreshing}
              stale={computeProbe.stale}
              onRefreshCompute={computeProbe.refresh}
              executionAvailability={executionAvailability}
              recent={recent}
              workspace={workspaceApi}
            />
          ) : section === "learn" ? (
            <LearnSection compute={compute} projectCreator={projectCreator} />
          ) : section === "about" ? (
            <AboutSection compute={compute} index={recent.state} apiBuild={apiBuild} onBuildDetails={() => setBuildOpen(true)} />
          ) : renderToolSection(section, kernel, () => openSettingsPage("microlab"))}
        </div>
      </main>
      {projectInspector ? (
        isCompact ? (
          <SheetContent
            aria-describedby="fm-start-details-description"
            className="fm-start-details-sheet"
            onCloseAutoFocus={(event) => {
              setDetailsOpen(false);
              const trigger = document.querySelector<HTMLElement>("[data-start-details-trigger]");
              if (trigger?.isConnected && trigger.getClientRects().length > 0) return;
              event.preventDefault();
              mainRef.current?.focus();
            }}
            side="right"
          >
            <SheetHeader className="fm-start-details-sheet__header">
              <SheetTitle>Details</SheetTitle>
              <SheetDescription id="fm-start-details-description">
                Context, help, or actions for this section or selection.
              </SheetDescription>
            </SheetHeader>
            {projectInspector}
          </SheetContent>
        ) : projectInspector
      ) : null}
      {showComputeDock ? (
          <ComputeDock
            open={computeDockOpen}
            onOpenChange={setComputeDockOpen}
            compute={compute}
            error={computeProbe.error}
            nodeInventory={computeProbe.nodeInventory}
            onConfigure={() => openSettingsPage("compute")}
            onRefresh={computeProbe.refresh}
            refreshing={computeProbe.refreshing}
            stale={computeProbe.stale}
          />
      ) : null}
      <BuildDetails build={build} open={buildOpen} onOpenChange={setBuildOpen} />
      <StartStatusBar buildStamp={<BuildStamp build={build} onOpen={() => setBuildOpen(true)} />} compute={compute} index={recent.state} preferences={preferences}
        sessionLabel={sessionIdentity ? `Simulation open: ${sessionName ?? "Untitled simulation"}` : "No active session"} />
      <ScriptImportLimitDialog
        challenge={scriptImportLimitChallenge}
        scopeLabel={scriptImportLimitScopeLabel}
        onDecision={resolveScriptImportLimitDecision}
        onOpenChange={(open) => {
          if (!open) resolveScriptImportLimitDecision("cancel");
        }}
        open={scriptImportLimitChallenge !== null}
      />
      </div>
    </Sheet>
  );
}
