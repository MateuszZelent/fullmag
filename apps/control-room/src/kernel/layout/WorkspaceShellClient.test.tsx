import { act, type ComponentProps, type ReactNode } from "react";
import { hydrateRoot, createRoot } from "react-dom/client";
import { renderToString } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  LiveStatusResource,
  SimulationPreparationResource,
} from "../api/apiTypes";
import { SESSIONS_PATH } from "../api/apiPaths";
import { CommandRegistry } from "../commands/CommandRegistry";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import { KernelContext } from "../KernelContext";
import { ModuleRegistry } from "../module/ModuleRegistry";
import { DiagnosticRecorderController } from "../performance/diagnostic-recorder/DiagnosticRecorderController";
import { RealtimeConnectionController } from "../realtime/RealtimeConnectionController";
import { statusRefreshIntervalMs } from "../realtime/communicationPolicy";
import { ResourceInvalidationController } from "../resources/ResourceInvalidationController";
import { SESSION_STATUS_RESOURCE_KEY } from "../resources/useSessionStatus";
import { SavedResultsPlaybackController } from "../saved-results/SavedResultsPlaybackController";
import { ObjectVisualizationController } from "../visualization/ObjectVisualizationController";
import {
  resetSharedResourceRuntimeStoreForTests,
} from "../resources/ResourceRuntimeStore";
import type { KernelApi, ModuleManifest } from "../types";

import { analyzeShellState } from "./analyzeShellState";
import { LayoutController } from "./LayoutController";
import { homeView } from "./homeView";
import { workspaceViewGeneration } from "./localViewGeneration";
import {
  getLocalViewState,
  hasLocalViewChanged,
  resetLocalViewStateForTests,
} from "./localViewState";
import { SHELL_COMMANDS } from "./shellCommands";
import {
  findElements,
  installSimulationPreparationTestDom,
  type TestElement,
} from "./simulationPreparationTestDom.test-support";
import { WorkspaceShellClient } from "./WorkspaceShellClient";
import { startScreenManifest } from "@/modules/start/manifest";
import { startScreenStore } from "@/modules/start/model/startScreenState";
import { StartScreen } from "@/modules/start/StartScreen";

const LAUNCH_TILE_NAMES = ["FDM simulation", "FEM simulation", "From template", "Import"];

const UNMATERIALIZED_DOMAIN = {
  cell_count: 0,
  discretization: "fem",
  generation_id: "fem:unmaterialized",
} as const;

const ACTIVE_IDLE_LIFECYCLE = {
  commandability: "allowed",
  connectivity: "connected",
  session_resource: "active",
  solver: "idle",
} as const;

// This custom DOM checks shell lifetime; browser layout and gestures need a browser.
vi.mock("@/shared/ui/Resizable", async (importOriginal) => {
  const Container = ({ children, className, id, inert }: {
    children?: ReactNode;
    className?: string;
    id?: string;
    inert?: boolean;
  }) => <div className={className} id={id} inert={inert}>{children}</div>;
  return {
    ...await importOriginal<typeof import("@/shared/ui/Resizable")>(),
    ResizablePanelGroup: Container,
    ResizablePanel: Container,
    ResizableHandle: () => <div data-testid="resize-handle" />,
  };
});

vi.mock("@/shared/ui/Sortable", () => ({
  SortableList: ({ children }: { children: ReactNode }) => <>{children}</>,
  SortableItem: ({ children }: ComponentProps<typeof import("@/shared/ui/Sortable").SortableItem>) => children({
    attributes: {
      role: "button",
      tabIndex: 0,
      "aria-disabled": false,
      "aria-pressed": undefined,
      "aria-roledescription": "sortable item",
      "aria-describedby": "",
    },
    isDragging: false,
    listeners: undefined,
    setNodeRef: () => undefined,
    style: {},
  }),
}));

afterEach(() => {
  resetLocalViewStateForTests();
  resetSharedResourceRuntimeStoreForTests();
  analyzeShellState.resetForTests();
  startScreenStore.resetForTests();
  vi.restoreAllMocks();
});

describe("WorkspaceShellClient Home entry surface", () => {
  it("opens the unified Analyze workspace for standalone saved results without a session and returns to Home on close", async () => {
    const playback = new SavedResultsPlaybackController();
    playback.open({ itemId: "result-source-less", name: "orphaned-run" });
    const kernel = makeKernel(
      vi.fn(async () => ({ schema_version: "2.0.0", sessions: [] })),
      vi.fn(async () => {
        throw new Error("no active session in standalone playback test");
      }),
      undefined,
      { savedResultsPlayback: playback },
    );
    const { container, dispose } = await mountWorkspace(kernel);

    try {
      await settle();
      expect(findByAttribute(container, "data-workspace-session-mode", "standalone-folder")).toBeTruthy();
      expect(findByAttribute(container, "data-workspace-surface", "analyze")).toBeTruthy();
      expect(kernel.layout.get().activeViewportMainModuleId).toBe("analysis-plots");
      expect(findByAttribute(container, "data-slot-id", "start-screen")).toBeNull();
      expect(findByAttribute(container, "data-analyze-playback-viewport", "mounted")).toBeTruthy();

      await act(async () => playback.close());
      await settle();
      expect(findByAttribute(container, "data-slot-id", "start-screen")).toBeTruthy();
      expect(container.textContent).toContain("Welcome to Fullmag");
    } finally {
      await dispose();
    }
  });

  it("restores 3D View as default when a live session opens after standalone Analyze forced analysis-plots", async () => {
    const playback = new SavedResultsPlaybackController();
    playback.open({ itemId: "result-source-less", name: "orphaned-run" });
    const sessionList = {
      schema_version: "2.0.0",
      sessions: [{
        current: true,
        name: "Live 3D session",
        session_id: "live-3d-session",
        status: "running",
      }],
    };
    let sessionsAvailable = false;
    const list = vi.fn(async () =>
      sessionsAvailable ? sessionList : { schema_version: "2.0.0", sessions: [] },
    );
    const currentStatus = vi.fn(async () => ({
      resources: {},
      session: {
        name: "Live 3D session",
        request_scope_epoch: "api-instance:live-3d-session",
        session_epoch: "live-3d-session@1700000000000",
        session_id: "live-3d-session",
      },
      domain: UNMATERIALIZED_DOMAIN,
      lifecycle: ACTIVE_IDLE_LIFECYCLE,
      solver: { state: "idle" },
    }) as LiveStatusResource);
    const kernel = makeKernel(list, currentStatus, undefined, {
      savedResultsPlayback: playback,
      includeViewport3D: true,
    });
    const { container, dispose } = await mountWorkspace(kernel);

    try {
      await settle();
      expect(findByAttribute(container, "data-workspace-session-mode", "standalone-folder")).toBeTruthy();
      expect(kernel.layout.get().activeViewportMainModuleId).toBe("analysis-plots");

      // Closing standalone Analyze returns to Home while layout still holds analysis-plots.
      await act(async () => playback.close());
      await settle();
      expect(kernel.layout.get().activeViewportMainModuleId).toBe("analysis-plots");

      // Opening a live session restores 3D View as default instead of staying stuck on Analyze.
      sessionsAvailable = true;
      await act(async () => {
        kernel.resources.invalidate(SESSIONS_PATH, "session:live-3d-session");
      });
      await settle();

      expect(findByAttribute(container, "data-workspace-session-mode", "live-session")).toBeTruthy();
      expect(findByAttribute(container, "data-workspace-surface", "live")).toBeTruthy();
      expect(kernel.layout.get().activeViewportMainModuleId).toBe("viewport-3d");

      // Explicit user switch to Analyze inside an already-live session is preserved.
      await act(async () => {
        kernel.layout.setActiveViewportMainModule("analysis-plots");
      });
      await settle();
      expect(kernel.layout.get().activeViewportMainModuleId).toBe("analysis-plots");
    } finally {
      await dispose();
    }
  });

  it("keeps 3D View default without flickering into project-readonly Analyze while a live session status is loading", async () => {
    const sessionList = {
      schema_version: "2.0.0",
      sessions: [{
        current: true,
        name: "New FEM simulation",
        session_id: "new-fem-session",
        status: "running",
      }],
    };
    const pendingStatus = deferred<LiveStatusResource>();
    const projectListeners = new Set<() => void>();
    const projectSnapshot = {
      error: null,
      lastSavedAt: null,
      project: { project_id: "proj-1", name: "New FEM simulation" },
      state: "ready" as const,
    };
    const projectDocument = {
      getSnapshot: () => projectSnapshot,
      subscribe: (listener: () => void) => {
        projectListeners.add(listener);
        return () => { projectListeners.delete(listener); };
      },
    };
    const kernel = makeKernel(
      vi.fn(async () => sessionList),
      vi.fn(() => pendingStatus.promise),
      undefined,
      { includeViewport3D: true, projectDocument },
    );
    const { container, dispose } = await mountWorkspace(kernel);

    try {
      await settle();
      // While the live session status is loading, do not enter project-readonly or flip to analysis-plots.
      expect(findByAttribute(container, "data-workspace-session-mode", "project-readonly")).toBeNull();
      expect(kernel.layout.get().activeViewportMainModuleId).toBe("viewport-3d");

      await act(async () => {
        pendingStatus.resolve({
          resources: {},
          session: {
            name: "New FEM simulation",
            request_scope_epoch: "api-instance:new-fem-session",
            session_epoch: "new-fem-session@1700000000000",
            session_id: "new-fem-session",
          },
          domain: UNMATERIALIZED_DOMAIN,
          lifecycle: ACTIVE_IDLE_LIFECYCLE,
          solver: { state: "idle" },
        } as LiveStatusResource);
      });
      await settle();

      expect(findByAttribute(container, "data-workspace-session-mode", "live-session")).toBeTruthy();
      expect(findByAttribute(container, "data-workspace-surface", "live")).toBeTruthy();
      expect(kernel.layout.get().activeViewportMainModuleId).toBe("viewport-3d");
    } finally {
      await dispose();
    }
  });

  it("keeps the AppMenu slot and mounts the start screen after a confirmed empty response", async () => {
    const list = vi.fn(async () => ({ schema_version: "2.0.0", sessions: [] }));
    const currentStatus = vi.fn();
    const { container, dispose } = await mountWorkspace(makeKernel(list, currentStatus));

    try {
      await settle();
      expect(findByAttribute(container, "data-slot-id", "app-menu")).toBeTruthy();
      expect(findByAttribute(container, "data-slot-id", "start-screen")).toBeTruthy();
      expect(container.textContent).toContain("Welcome to Fullmag");
      expect(findByAttribute(container, "data-state", "no-session")).toBeTruthy();
      for (const name of LAUNCH_TILE_NAMES) expect(container.textContent).toContain(name);
      expect(launchTile(container, "start.new-fdm")?.getAttribute("disabled")).toBeNull();
      for (const method of ["fdm", "fem"]) {
        const tile = launchTile(container, `start.new-${method}`);
        const id = `fm-start-tile-${method}`;
        expect(tile?.getAttribute("aria-labelledby")).toBe(`${id}-name ${id}-foot`);
        expect(tile?.getAttribute("aria-describedby")).toBe(`${id}-desc`);
      }
      expect(container.textContent).not.toContain("Save project");
      expect(currentStatus).not.toHaveBeenCalled();
    } finally {
      await dispose();
    }
  });

  it("keeps the runtime explanation keyboard accessible inside the compact Home alert", async () => {
    const list = async () => ({ schema_version: "2.0.0", sessions: [] });
    const kernel = makeKernel(list, vi.fn(), undefined, { degraded: true });
    const { container, dispose } = await mountWorkspace(kernel);
    try {
      await settle();
      const alert = findByAttribute(container, "aria-label", "Native runtime degraded");
      expect(alert?.textContent).toContain("New computation requests are blocked");
      const details = findByAttribute(container, "aria-label", "Runtime failure details");
      expect(details?.getAttribute("role")).toBe("region");
      expect(details?.getAttribute("tabindex")).toBe("0");
    } finally {
      await dispose();
    }
  });

  it("keeps an explicit session address in the reconnecting shell until the session is confirmed", async () => {
    const sessionList = {
      schema_version: "2.0.0",
      sessions: [{
        current: true,
        name: "Workspace shell test",
        session_id: "workspace-shell-session",
        status: "running",
      }],
    };
    const pending = deferred<typeof sessionList>();
    const currentStatus = vi.fn(async () => ({
      resources: {},
      session: {
        name: "Workspace shell test",
        request_scope_epoch: "api-instance:workspace-shell-test",
        session_epoch: "workspace-shell-session@1700000000000",
        session_id: "workspace-shell-session",
      },
      domain: UNMATERIALIZED_DOMAIN,
      lifecycle: ACTIVE_IDLE_LIFECYCLE,
      solver: { state: "idle" },
    }) as LiveStatusResource);
    const { container, dispose } = await mountWorkspace(
      makeKernel(vi.fn(() => pending.promise), currentStatus),
      "/session/workspace-shell-test",
    );

    try {
      expect(findByAttribute(container, "data-state", "session-reconnecting")).toBeTruthy();
      expect(findByAttribute(container, "data-slot-id", "start-screen")).toBeNull();
      expect(currentStatus).not.toHaveBeenCalled();

      await act(async () => pending.resolve(sessionList));
      await settle();

      expect(findByAttribute(container, "data-state", "session-reconnecting")).toBeNull();
      expect(findByAttribute(container, "data-slot-id", "start-screen")).toBeNull();
      expect(findByAttribute(container, "data-slot-id", "viewport-main")).toBeTruthy();
    } finally {
      await dispose();
    }
  });

  it("preserves an explicit MicroLab visit while discovering the initial live session", async () => {
    const session = {
      current: true,
      name: "Existing simulation",
      session_id: "existing-simulation",
      session_epoch: "existing-simulation@1",
      status: "idle",
    };
    const pending = deferred<{ schema_version: string; sessions: typeof session[] }>();
    const currentStatus = vi.fn(async () => ({
      resources: {},
      session: { ...session, request_scope_epoch: "api:1" },
      domain: UNMATERIALIZED_DOMAIN,
      lifecycle: ACTIVE_IDLE_LIFECYCLE,
      solver: { state: "idle" },
    }) as unknown as LiveStatusResource);
    // TabRouteSync can process the explicit address before this shell mounts.
    homeView.open("microlab");
    const { container, dispose } = await mountWorkspace(
      makeKernel(vi.fn(() => pending.promise), currentStatus),
      "/home/microlab",
    );
    try {
      await act(async () => pending.resolve({ schema_version: "2.0.0", sessions: [session] }));
      await settle();
      expect(homeView.getSection()).toBe("microlab");
      expect(homeView.isOpen()).toBe(true);
      expect(findByAttribute(container, "data-state", "home-overlay")).toBeTruthy();
    } finally {
      await dispose();
      homeView.close();
      homeView.setSection("home");
    }
  });

  it("closes Home when a first live session is created after confirmed empty /home discovery", async () => {
    const createdSession = {
      current: true,
      name: "New FEM simulation",
      session_id: "created-fem-session",
      session_epoch: "created-fem-session@1",
      status: "idle",
    };
    let sessionsPayload: Array<typeof createdSession> = [];
    const list = vi.fn(async () => ({
      schema_version: "2.0.0",
      sessions: sessionsPayload,
    }));
    const currentStatus = vi.fn(async () => ({
      resources: {},
      session: { ...createdSession, request_scope_epoch: "api:1" },
      domain: UNMATERIALIZED_DOMAIN,
      lifecycle: ACTIVE_IDLE_LIFECYCLE,
      solver: { state: "idle" },
    }) as unknown as LiveStatusResource);
    // TabRouteSync speculatively opens Home while initial session discovery is pending.
    homeView.open("home");
    const kernel = makeKernel(list, currentStatus);
    const { container, dispose } = await mountWorkspace(kernel, "/home");

    try {
      await settle();
      expect(findByAttribute(container, "data-state", "no-session")).toBeTruthy();
      expect(homeView.isOpen()).toBe(false);

      const generationBeforeCreate = workspaceViewGeneration.current();
      sessionsPayload = [createdSession];
      await act(async () => {
        kernel.resources.invalidate(SESSIONS_PATH, "session:created-fem-session");
        kernel.resources.invalidate(SESSION_STATUS_RESOURCE_KEY, "session:created-fem-session");
      });
      await settle();

      expect(homeView.isOpen()).toBe(false);
      expect(findByAttribute(container, "data-state", "home-overlay")).toBeNull();
      expect(findByAttribute(container, "data-workspace-session-mode", "live-session")).toBeTruthy();
      expect(workspaceViewGeneration.current()).toBe(generationBeforeCreate);
    } finally {
      await dispose();
      homeView.close();
      homeView.setSection("home");
    }
  });

  it("closes Home if reopened during confirmed empty state before a newly created session activates", async () => {
    const createdSession = {
      current: true,
      name: "New FDM simulation",
      session_id: "created-fdm-session",
      session_epoch: "created-fdm-session@1",
      status: "idle",
    };
    let sessionsPayload: Array<typeof createdSession> = [];
    const list = vi.fn(async () => ({
      schema_version: "2.0.0",
      sessions: sessionsPayload,
    }));
    const currentStatus = vi.fn(async () => ({
      resources: {},
      session: { ...createdSession, request_scope_epoch: "api:1" },
      domain: UNMATERIALIZED_DOMAIN,
      lifecycle: ACTIVE_IDLE_LIFECYCLE,
      solver: { state: "idle" },
    }) as unknown as LiveStatusResource);
    const kernel = makeKernel(list, currentStatus);
    const { container, dispose } = await mountWorkspace(kernel, "/home");

    try {
      await settle();
      expect(findByAttribute(container, "data-state", "no-session")).toBeTruthy();

      await act(async () => {
        homeView.open("templates");
      });
      await settle();
      expect(homeView.isOpen()).toBe(true);

      sessionsPayload = [createdSession];
      await act(async () => {
        kernel.resources.invalidate(SESSIONS_PATH, "session:created-fdm-session");
        kernel.resources.invalidate(SESSION_STATUS_RESOURCE_KEY, "session:created-fdm-session");
      });
      await settle();

      expect(homeView.isOpen()).toBe(false);
      expect(findByAttribute(container, "data-state", "home-overlay")).toBeNull();
      expect(findByAttribute(container, "data-workspace-session-mode", "live-session")).toBeTruthy();
    } finally {
      await dispose();
      homeView.close();
      homeView.setSection("home");
    }
  });

  it("keeps Home mounted while the initial session collection is loading", async () => {
    const pending = deferred<{ schema_version: string; sessions: never[] }>();
    const currentStatus = vi.fn();
    const { container, dispose } = await mountWorkspace(
      makeKernel(vi.fn(() => pending.promise), currentStatus),
    );

    try {
      expect(findByAttribute(container, "data-state", "home-session-reconnecting")).toBeTruthy();
      expect(container.textContent).toContain("Home and Analyze Studio remain available");
      expect(container.textContent).not.toContain("Checking for sessions");
      expect(findByAttribute(container, "data-slot-id", "start-screen")).toBeTruthy();
      expect(currentStatus).not.toHaveBeenCalled();
    } finally {
      await dispose();
    }
  });

  it("keeps Home readable while the start-screen chunk is cold", async () => {
    const coldStartScreen = new Promise<
      Awaited<ReturnType<ModuleManifest["component"]>>
    >(() => undefined);
    const currentStatus = vi.fn();
    const { container, dispose } = await mountWorkspace(
      makeKernel(
        vi.fn(async () => { throw new Error("session collection unavailable"); }),
        currentStatus,
        undefined,
        {
          startScreenComponent: () => coldStartScreen,
          startScreenId: "start-screen-cold-test",
        },
      ),
    );

    try {
      await settle();
      expect(
        findByAttribute(container, "data-state", "home-session-reconnecting"),
      ).toBeTruthy();
      expect(
        findByAttribute(container, "data-start-screen-fallback", "reconnecting"),
      ).toBeTruthy();
      // A slow chunk must stay behind the same cover even when the session
      // request has settled and the underlying Home fallback is available.
      const cover = findByAttribute(container, "data-state", "application-loading");
      expect(cover?.textContent).toContain("Loading modules");
      expect(findByAttribute(container, "data-fm-slot-loading", "")).toBeTruthy();
      expect(container.textContent).toContain("Welcome to Fullmag");
      expect(container.textContent).toContain("Session services are reconnecting");
      expect(container.textContent).not.toContain("Loading…");
      expect(findByAttribute(container, "data-command-id", "start.new-fdm")).toBeNull();
      expect(currentStatus).not.toHaveBeenCalled();
    } finally {
      await dispose();
    }
  });

  it("keeps Home mounted while a failed collection retries and recovers", async () => {
    const retry = deferred<{ schema_version: string; sessions: never[] }>();
    const list = vi.fn()
      .mockRejectedValueOnce(new Error("session collection unavailable"))
      .mockImplementationOnce(() => retry.promise);
    const currentStatus = vi.fn();
    const { container, dispose } = await mountWorkspace(makeKernel(list, currentStatus));

    try {
      await settle();
      const homeShell = findByAttribute(container, "data-state", "home-session-reconnecting");
      expect(homeShell).toBeTruthy();
      expect(container.textContent).toContain("Home and Analyze Studio remain available");
      expect(container.textContent).not.toContain("Session list unavailable");
      const home = findByAttribute(container, "data-slot-id", "start-screen");
      expect(home).toBeTruthy();

      const retryButton = findElements(
        container,
        (element) => element.tagName === "BUTTON" && element.textContent === "Retry",
      )[0];
      expect(retryButton).toBeTruthy();
      await act(async () => {
        retryButton!.click();
        await settle();
      });

      expect(findByAttribute(container, "data-state", "home-session-reconnecting")).toBe(homeShell);
      expect(findByAttribute(container, "data-slot-id", "start-screen")).toBe(home);

      retry.resolve({ schema_version: "2.0.0", sessions: [] });
      await settle();

      expect(findByAttribute(container, "data-state", "no-session")).toBeTruthy();
      expect(findByAttribute(container, "data-slot-id", "start-screen")).toBe(home);
    } finally {
      await dispose();
    }
  });

  it("keeps the production workspace and editable viewport mounted during first preparation", async () => {
    const pendingPreparation = deferred<SimulationPreparationResource>();
    const currentStatus = vi.fn(async () => ({
      resources: { simulation_preparation_revision: 7 },
      session: {
        name: "workspace-shell-test",
        request_scope_epoch: "api-instance:workspace-shell-test",
        session_epoch: "workspace-shell-session@1700000000000",
        session_id: "workspace-shell-session",
      },
      domain: UNMATERIALIZED_DOMAIN,
      lifecycle: ACTIVE_IDLE_LIFECYCLE,
      solver: { state: "bootstrapping" },
    }) as LiveStatusResource);
    const list = vi.fn(async () => ({
      schema_version: "2.0.0",
      sessions: [{
        current: true,
        name: "workspace-shell-test",
        session_id: "workspace-shell-session",
        status: "running",
      }],
    }));
    const { container, dispose } = await mountWorkspace(
      makeKernel(list, currentStatus, () => pendingPreparation.promise),
    );

    try {
      await settle();

      const workspaceBody = findElements(
        container,
        (element) =>
          element
            .getAttribute("class")
            ?.split(/\s+/)
            .includes("fm-workspace-body") === true,
      )[0];
      const viewportDraft = findByAttribute(
        container,
        "aria-label",
        "Workspace draft",
      );
      const preparationStatus = findElements(
        container,
        (element) =>
          element.getAttribute("class") === "fm-simulation-startup",
      )[0];

      expect(list).toHaveBeenCalled();
      expect(currentStatus).toHaveBeenCalled();
      expect(workspaceBody).toBeTruthy();
      expect(workspaceBody.hasAttribute("inert")).toBe(false);
      expect(workspaceBody.hasAttribute("aria-hidden")).toBe(false);
      expect(
        findByAttribute(container, "data-slot-id", "viewport-main"),
      ).toBeTruthy();
      expect(viewportDraft).toBeTruthy();
      expect(preparationStatus?.getAttribute("data-state")).toBe("connecting");
      expect(findByAttribute(container, "aria-modal", "true")).toBeNull();
    } finally {
      await dispose();
    }
  });

  it("retains the focused workspace draft when session and status refreshes fail", async () => {
    const sessionList = {
      schema_version: "2.0.0",
      sessions: [{
        current: true,
        name: "workspace-shell-test",
        session_id: "workspace-shell-session",
        status: "running",
      }],
    };
    const list = vi.fn(async () => sessionList)
      .mockResolvedValueOnce(sessionList)
      .mockRejectedValueOnce(new Error("session list transport unavailable"));

    const liveStatus = {
      resources: { simulation_preparation_revision: 7 },
      session: {
        name: "workspace-shell-test",
        request_scope_epoch: "api-instance:workspace-shell-test",
        session_epoch: "workspace-shell-session@1700000000000",
        session_id: "workspace-shell-session",
      },
      domain: UNMATERIALIZED_DOMAIN,
      lifecycle: ACTIVE_IDLE_LIFECYCLE,
      solver: { state: "bootstrapping" },
    } as LiveStatusResource;
    const currentStatus = vi.fn(async () => liveStatus)
      .mockResolvedValueOnce(liveStatus)
      .mockRejectedValueOnce(new Error("current status transport unavailable"));

    const preparation = vi.fn(async () => ({
      active_stage_id: "planning",
      completed_at_unix_ms: null,
      failure: null,
      log_tail: [],
      preparation_id: "workspace-shell-preparation",
      requested_execution: {
        backend: "fdm",
        device: "gpu",
        engine_id: null,
        mode: "strict",
        precision: "double",
        runtime_family: null,
        worker: null,
      },
      resolved_execution: null,
      revision: 7,
      stages: [],
      started_at_unix_ms: 1_000,
      status: "running",
    } satisfies SimulationPreparationResource));
    const kernel = makeKernel(list, currentStatus, preparation);
    const { container, dispose } = await mountWorkspace(kernel);

    try {
      await settle();

      const workspaceBody = findElements(
        container,
        (element) =>
          element
            .getAttribute("class")
            ?.split(/\s+/)
            .includes("fm-workspace-body") === true,
      )[0];
      const draft = findByAttribute(container, "aria-label", "Workspace draft");
      const preparationStatus = findElements(
        container,
        (element) => element.getAttribute("class") === "fm-simulation-startup",
      )[0];
      expect(workspaceBody).toBeTruthy();
      expect(draft).toBeTruthy();
      expect(preparation).toHaveBeenCalledTimes(1);
      draft!.value = "Unsaved workspace draft";
      draft!.focus();

      // Observe the failed refresh before the retry timer can recover the session.
      // Busy CI workers may spend longer than the retry delay rendering a frame.
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      vi.spyOn(Date, "now").mockReturnValue(Date.now() + statusRefreshIntervalMs() + 1);
      await act(async () => {
        kernel.resources.invalidate(SESSIONS_PATH, "transport-refresh:1");
        kernel.resources.invalidate(SESSION_STATUS_RESOURCE_KEY, "transport-refresh:1");
        kernel.realtimeConnection.update("disconnected");
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1);
      });

      expect(list).toHaveBeenCalledTimes(2);
      expect(currentStatus).toHaveBeenCalledTimes(2);
      expect(findByAttribute(container, "aria-label", "Workspace draft")).toBe(draft);
      expect(draft!.value).toBe("Unsaved workspace draft");
      expect(draft!.ownerDocument.activeElement).toBe(draft);
      expect(
        findElements(
          container,
          (element) =>
            element
              .getAttribute("class")
              ?.split(/\s+/)
              .includes("fm-workspace-body") === true,
        )[0],
      ).toBe(workspaceBody);
      expect(workspaceBody!.hasAttribute("inert")).toBe(false);
      expect(workspaceBody!.hasAttribute("aria-hidden")).toBe(false);
      expect(findByAttribute(container, "data-state", "session-error")).toBeNull();
      expect(findByAttribute(container, "data-state", "session-loading")).toBeNull();
      expect(findByAttribute(container, "data-slot-id", "start-screen")).toBeNull();
      expect(preparationStatus?.getAttribute("data-state")).toBe("stale");
      expect(container.textContent).toContain("Reconnecting…");
      expect(findByAttribute(container, "aria-modal", "true")).toBeNull();
    } finally {
      vi.useRealTimers();
      await dispose();
    }
  });

  it("keeps the focused workspace draft mounted when only current status refresh fails", async () => {
    const sessionList = {
      schema_version: "2.0.0",
      sessions: [{
        current: true,
        name: "workspace-shell-test",
        session_id: "workspace-shell-session",
        status: "running",
      }],
    };
    const liveStatus = {
      resources: { simulation_preparation_revision: 7 },
      session: {
        name: "workspace-shell-test",
        request_scope_epoch: "api-instance:workspace-shell-test",
        session_epoch: "workspace-shell-session@1700000000000",
        session_id: "workspace-shell-session",
      },
      domain: UNMATERIALIZED_DOMAIN,
      lifecycle: ACTIVE_IDLE_LIFECYCLE,
      solver: { state: "bootstrapping" },
    } as LiveStatusResource;
    const list = vi.fn(async () => sessionList);
    const currentStatus = vi.fn(async () => liveStatus)
      .mockResolvedValueOnce(liveStatus)
      .mockRejectedValueOnce(new Error("current status refresh unavailable"));
    const preparation = vi.fn(async () => ({
      active_stage_id: "planning",
      completed_at_unix_ms: null,
      failure: null,
      log_tail: [],
      preparation_id: "workspace-shell-preparation",
      requested_execution: {
        backend: "fdm",
        device: "gpu",
        engine_id: null,
        mode: "strict",
        precision: "double",
        runtime_family: null,
        worker: null,
      },
      resolved_execution: null,
      revision: 7,
      stages: [],
      started_at_unix_ms: 1_000,
      status: "running",
    } satisfies SimulationPreparationResource));
    const kernel = makeKernel(list, currentStatus, preparation);
    const { container, dispose } = await mountWorkspace(kernel);

    try {
      await settle();
      const workspaceBody = findElements(
        container,
        (element) =>
          element
            .getAttribute("class")
            ?.split(/\s+/)
            .includes("fm-workspace-body") === true,
      )[0];
      const draft = findByAttribute(container, "aria-label", "Workspace draft");
      expect(workspaceBody).toBeTruthy();
      expect(draft).toBeTruthy();
      draft!.value = "Unsaved status-refresh draft";
      draft!.focus();

      vi.spyOn(Date, "now").mockReturnValue(Date.now() + statusRefreshIntervalMs() + 1);
      await act(async () => {
        kernel.resources.invalidate(SESSION_STATUS_RESOURCE_KEY, "transport-refresh:status-only");
        kernel.realtimeConnection.update("disconnected");
      });
      await settle();

      expect(list).toHaveBeenCalledTimes(1);
      expect(currentStatus).toHaveBeenCalledTimes(2);
      expect(findByAttribute(container, "aria-label", "Workspace draft")).toBe(draft);
      expect(draft!.value).toBe("Unsaved status-refresh draft");
      expect(draft!.ownerDocument.activeElement).toBe(draft);
      expect(findElements(
        container,
        (element) =>
          element
            .getAttribute("class")
            ?.split(/\s+/)
            .includes("fm-workspace-body") === true,
      )[0]).toBe(workspaceBody);
      expect(findByAttribute(container, "data-state", "session-status-error")).toBeNull();
      expect(findByAttribute(container, "data-state", "session-status-inconsistent")).toBeNull();
    } finally {
      await dispose();
    }
  });

  it("keeps Home usable during a session transport failure", async () => {
    const currentStatus = vi.fn();
    const { container, dispose } = await mountWorkspace(
      makeKernel(vi.fn(async () => { throw new Error("network unavailable"); }), currentStatus),
    );

    try {
      await settle();
      expect(findByAttribute(container, "data-state", "home-session-reconnecting")).toBeTruthy();
      expect(container.textContent).toContain("Home and Analyze Studio remain available");
      expect(container.textContent).not.toContain("Session list unavailable");
      expect(findByAttribute(container, "data-slot-id", "start-screen")).toBeTruthy();
      for (const name of LAUNCH_TILE_NAMES) expect(container.textContent).toContain(name);
      // Creating a problem needs confirmed absence of a session; the tile says why.
      for (const id of ["start.new-fdm", "start.new-fem"]) {
        const tile = launchTile(container, id);
        expect(tile?.hasAttribute("disabled")).toBe(true);
        expect(tile?.textContent).toContain("Session status unknown. Retry the connection.");
      }
      expect(launchTile(container, "start.templates")?.getAttribute("disabled")).toBeNull();
      expect(launchTile(container, "start.import")?.getAttribute("disabled")).toBeNull();
      expect(container.textContent).toContain("Browse…");
      expect(currentStatus).not.toHaveBeenCalled();
    } finally {
      await dispose();
    }
  });

  it("keeps Home mounted while current-session status retries", async () => {
    const sessionList = {
      schema_version: "2.0.0",
      sessions: [{
        current: true,
        name: "workspace-shell-test",
        session_id: "workspace-shell-session",
        status: "running",
      }],
    };
    const liveStatus = {
      resources: { simulation_preparation_revision: 7 },
      session: {
        name: "workspace-shell-test",
        request_scope_epoch: "api-instance:workspace-shell-test",
        session_epoch: "workspace-shell-session@1700000000000",
        session_id: "workspace-shell-session",
      },
      domain: UNMATERIALIZED_DOMAIN,
      lifecycle: ACTIVE_IDLE_LIFECYCLE,
      solver: { state: "bootstrapping" },
    } as LiveStatusResource;
    const list = vi.fn(async () => sessionList);
    const statusFailure = Object.assign(
      new Error("current status unavailable"),
      { status: 409 },
    );
    // Home mounts StartScreen, which also selects the canonical status
    // resource. Keep the transport failure persistent until the explicit
    // Retry so an additional consumer cannot consume the recovery response.
    let statusReady = false;
    const currentStatus = vi.fn(() =>
      statusReady ? Promise.resolve(liveStatus) : Promise.reject(statusFailure),
    );
    const { container, dispose } = await mountWorkspace(
      makeKernel(list, currentStatus),
    );

    try {
      await settle();
      const homeShell = findByAttribute(container, "data-state", "home-session-reconnecting");
      expect(homeShell).toBeTruthy();
      expect(container.textContent).toContain("Home and Analyze Studio remain available");
      expect(container.textContent).not.toContain("Checking for sessions");
      expect(findByAttribute(container, "data-slot-id", "start-screen")).toBeTruthy();
      expect(launchTile(container, "start.new-fdm")?.getAttribute("disabled")).not.toBeNull();
      expect(launchTile(container, "start.new-fem")?.getAttribute("disabled")).not.toBeNull();
      const initialStatusCalls = currentStatus.mock.calls.length;
      expect(initialStatusCalls).toBeGreaterThanOrEqual(1);

      const retry = findElements(
        container,
        (element) => element.tagName === "BUTTON" && element.textContent === "Retry",
      )[0];
      expect(retry).toBeTruthy();
      statusReady = true;
      await act(async () => {
        retry!.click();
        await settle();
      });

      expect(currentStatus).toHaveBeenCalledTimes(initialStatusCalls + 1);
      expect(findByAttribute(container, "data-state", "home-session-reconnecting")).toBeNull();
      expect(findByAttribute(container, "data-slot-id", "viewport-main")).toBeTruthy();
    } finally {
      await dispose();
    }
  });

  it("does not treat a ready status with an unconfirmed identity as loading", async () => {
    const sessionList = {
      schema_version: "2.0.0",
      sessions: [{
        current: true,
        name: "workspace-shell-test",
        session_id: "workspace-shell-session",
        status: "running",
      }],
    };
    const statusForOtherSession = {
      resources: { simulation_preparation_revision: 7 },
      session: {
        name: "other-session",
        request_scope_epoch: "api-instance:other-session",
        session_epoch: "other-session@1700000000000",
        session_id: "other-session",
      },
      domain: UNMATERIALIZED_DOMAIN,
      lifecycle: ACTIVE_IDLE_LIFECYCLE,
      solver: { state: "bootstrapping" },
    } as LiveStatusResource;
    const statusForListedSession = {
      ...statusForOtherSession,
      session: {
        ...statusForOtherSession.session,
        name: "workspace-shell-test",
        request_scope_epoch: "api-instance:workspace-shell-test",
        session_epoch: "workspace-shell-session@1700000000000",
        session_id: "workspace-shell-session",
      },
    } as LiveStatusResource;
    const currentStatus = vi.fn()
      .mockResolvedValueOnce(statusForOtherSession)
      .mockResolvedValueOnce(statusForListedSession);
    const list = vi.fn(async () => sessionList);
    const { container, dispose } = await mountWorkspace(
      makeKernel(list, currentStatus),
    );

    try {
      await settle();
      const homeShell = findByAttribute(container, "data-state", "home-session-reconnecting");
      expect(homeShell).toBeTruthy();
      expect(container.textContent).toContain("Home and Analyze Studio remain available");
      expect(container.textContent).not.toContain("Checking for sessions");
      expect(findByAttribute(container, "data-slot-id", "start-screen")).toBeTruthy();
      expect(launchTile(container, "start.new-fdm")?.getAttribute("disabled")).not.toBeNull();
      expect(launchTile(container, "start.new-fem")?.getAttribute("disabled")).not.toBeNull();
      // An unconfirmed status identity triggers one shared collection recovery.
      // Home stays mounted while that bounded refresh is in flight.
      expect(list).toHaveBeenCalledTimes(2);
      expect(currentStatus).toHaveBeenCalledTimes(1);

      const retry = findElements(
        container,
        (element) => element.tagName === "BUTTON" && element.textContent === "Retry",
      )[0];
      expect(retry).toBeTruthy();
      await act(async () => {
        retry!.click();
        await settle();
      });

      expect(currentStatus).toHaveBeenCalledTimes(2);
      expect(list).toHaveBeenCalledTimes(2);
      expect(findByAttribute(container, "data-state", "home-session-reconnecting")).toBeNull();
      expect(findByAttribute(container, "data-slot-id", "viewport-main")).toBeTruthy();
    } finally {
      await dispose();
    }
  });

  it("hydrates the loading server snapshot before adopting confirmed absence", async () => {
    // The static HTML is shared by Home and session addresses.
    const kernel = makeKernel(
      vi.fn(async () => ({ schema_version: "2.0.0", sessions: [] })),
      vi.fn(),
      undefined,
      { includeStartScreen: false },
    );
    const serverHtml = renderToString(
      <KernelContext.Provider value={kernel}>
        <WorkspaceShellClient />
      </KernelContext.Provider>,
    );
    expect(serverHtml).toContain('data-state="session-reconnecting"');
    expect(serverHtml.match(/<dialog\b/g)).toHaveLength(1);
    expect(serverHtml).toContain('data-startup-model=""');

    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    container.innerHTML = serverHtml;
    const consoleError = vi.spyOn(console, "error").mockImplementation(() => undefined);
    let root: ReturnType<typeof hydrateRoot> | undefined;
    try {
      await act(async () => {
        root = hydrateRoot(
          container as unknown as Element,
          <KernelContext.Provider value={kernel}>
            <WorkspaceShellClient />
          </KernelContext.Provider>,
        );
        await Promise.resolve();
      });
      await settle();

      expect(consoleError).not.toHaveBeenCalled();
      expect(findByAttribute(container, "data-state", "no-session")).toBeTruthy();
    } finally {
      await act(async () => root?.unmount());
      consoleError.mockRestore();
      dom.restore();
    }
  });

  it("auto-closes Home when the active session scope transitions without bumping the explicit user-navigation generation", async () => {
    let activeSession = {
      session_id: "session-a",
      session_epoch: "session-a@1",
      request_scope_epoch: "api:1",
    };
    const list = vi.fn(async () => ({
      schema_version: "2.0.0",
      sessions: [
        {
          session_id: activeSession.session_id,
          session_epoch: activeSession.session_epoch,
          current: true,
          name: activeSession.session_id,
          status: "idle",
        },
      ],
    }));
    const currentStatus = vi.fn(async (): Promise<LiveStatusResource> => ({
      api_contract_version: "1.0.0",
      lifecycle: ACTIVE_IDLE_LIFECYCLE,
      resources: { simulation_preparation_revision: 7 },
      session: {
        created_at: "2026-12-04T00:00:00Z",
        name: activeSession.session_id,
        request_scope_epoch: activeSession.request_scope_epoch,
        session_epoch: activeSession.session_epoch,
        session_id: activeSession.session_id,
      },
      solver: { state: "idle" },
      domain: UNMATERIALIZED_DOMAIN,
    } as unknown as LiveStatusResource));
    const kernel = makeKernel(list, currentStatus, undefined, {
      startScreenComponent: async () => ({
        default: () => <div data-test-home-overlay="mounted" />,
      }),
    });
    const { container, dispose } = await mountWorkspace(kernel);

    try {
      await settle();
      expect(findByAttribute(container, "aria-label", "Workspace draft")).toBeTruthy();

      // User explicitly opens Home over live session A.
      await act(async () => {
        homeView.open();
      });
      await settle();
      expect(homeView.isOpen()).toBe(true);
      expect(findByAttribute(container, "data-state", "home-overlay")).toBeTruthy();

      const originLocalView = getLocalViewState();
      const generationAtImportStart = workspaceViewGeneration.current();

      // Simulate session B becoming active after study.import-state calls setActiveSessionId("session-b").
      activeSession = {
        session_id: "session-b",
        session_epoch: "session-b@1",
        request_scope_epoch: "api:2",
      };
      await act(async () => {
        kernel.resources.invalidate(SESSIONS_PATH, "active-session:session-b");
        kernel.resources.invalidate(SESSION_STATUS_RESOURCE_KEY, "active-session:session-b");
      });
      await settle();

      // Session switches keep the initial startup presentation retired.
      expect(findByAttribute(container, "data-startup-model", "")).toBeNull();
      // WorkspaceShellClient auto-closed Home, yet did NOT bump the user-navigation generation.
      expect(homeView.isOpen()).toBe(false);
      expect(findByAttribute(container, "data-state", "home-overlay")).toBeNull();
      expect(workspaceViewGeneration.current()).toBe(generationAtImportStart);
      expect(hasLocalViewChanged(originLocalView)).toBe(false);
    } finally {
      await dispose();
    }
  });
});

function makeKernel(
  list: () => Promise<{ schema_version: string; sessions: readonly unknown[] }>,
  currentStatus: () => Promise<unknown>,
  preparation: () => Promise<SimulationPreparationResource> = async () => {
    throw new Error("simulation preparation is not served in this test");
  },
  options: {
    readonly degraded?: boolean;
    readonly includeStartScreen?: boolean;
    readonly includeViewport3D?: boolean;
    readonly projectDocument?: unknown;
    readonly startScreenComponent?: ModuleManifest["component"];
    readonly startScreenId?: string;
    readonly savedResultsPlayback?: SavedResultsPlaybackController;
  } = {},
): KernelApi {
  const bus = new EventBus<KernelEventMap>();
  const commands = new CommandRegistry();
  const modules = new ModuleRegistry();
  if (options.includeStartScreen !== false) {
    modules.register({
      ...startScreenManifest,
      id: options.startScreenId ?? startScreenManifest.id,
      component: options.startScreenComponent ?? (async () => ({ default: StartScreen })),
    });
  }
  if (options.includeViewport3D) {
    modules.register({
      id: "viewport-3d",
      title: "3D View",
      version: "0.1.0",
      slots: ["viewport-main"],
      component: async () => ({
        default: () => <div data-viewport-3d-surface="mounted" />,
      }),
    });
  } else {
    modules.register({
      id: "workspace-shell-test-viewport",
      title: "Workspace shell test viewport",
      version: "0.1.0",
      slots: ["viewport-main"],
      component: async () => ({
        default: () => <input aria-label="Workspace draft" />,
      }),
    });
  }
  if (options.savedResultsPlayback || options.includeViewport3D) {
    modules.register({
      id: "analysis-plots",
      title: "Analyze Studio",
      version: "0.1.0",
      slots: ["viewport-main"],
      component: async () => ({ default: () => <div data-analyze-playback-viewport="mounted" /> }),
    });
  }
  for (const command of SHELL_COMMANDS) commands.register(command);
  for (const command of startScreenManifest.contributes?.commands ?? []) commands.register(command);
  return {
    projectDocument: options.projectDocument,
    savedResultsPlayback: options.savedResultsPlayback,
    visualization: new ObjectVisualizationController(),
    api: {
      getBaseUrl: () => "http://localhost:3197",
      diagnostics: {
        cpuTelemetry: async () => { throw new Error("telemetry is not served in this test"); },
        gpuTelemetry: async () => { throw new Error("telemetry is not served in this test"); },
      },
      platform: {
        capabilities: async () => { throw new Error("capabilities are not served in this test"); },
        instances: async () => ({
          schema_version: "1.0.0",
          self_api_instance_id: "test-instance",
          first_port: 3197,
          last_port: 3260,
          instances: [],
        }),
        runtimeService: async () => ({
          configured: true,
          state: "failed",
          reason: { code: "owner_failed", message: "Runtime startup failed." },
        }),
        health: async () => ({
          status: options.degraded ? "degraded" : "ok",
          uptime_seconds: 0,
          api_contract_version: "1.0.0",
          active_session: false,
        }),
        computeNodes: async () => ({
          nodes: [],
          schema_version: "compute_nodes.v1",
          stale_after_seconds: 30,
          state: "not_probed",
        }),
      },
      workspace: {
        archivedResults: async () => ({ entries: [] }),
        drafts: async () => ({ drafts: [] }),
        item: async () => { throw new Error("the workspace database is not served in this test"); },
        items: async () => { throw new Error("the workspace database is not served in this test"); },
        thumbnailUrl: (id: string) => `/thumbnail/${id}`,
      },
      persistence: {
        checkpoints: {
          list: async () => ({ checkpoints: [] }),
        },
      },
      sessions: { list, current: { status: currentStatus } },
      simulation: { preparation },
    },
    bus,
    commands,
    diagnosticRecorder: new DiagnosticRecorderController({ config: { enabled: false } }),
    realtimeConnection: new RealtimeConnectionController(),
    layout: new LayoutController(bus),
    modules,
    resources: new ResourceInvalidationController(bus),
  } as unknown as KernelApi;
}

async function mountWorkspace(kernel: KernelApi, pathname = "/workspace"): Promise<{
  container: TestElement;
  dispose: () => Promise<void>;
}> {
  const dom = installSimulationPreparationTestDom();
  Object.defineProperty(window.location, "pathname", { value: pathname });
  const storage = new Map<string, string>();
  Object.defineProperty(dom.document.defaultView!, "localStorage", {
    configurable: true,
    value: {
      getItem: (key: string) => storage.get(key) ?? null,
      removeItem: (key: string) => { storage.delete(key); },
      setItem: (key: string, value: string) => { storage.set(key, value); },
    },
  });
  const container = dom.document.createElement("div");
  dom.document.body.appendChild(container);
  const root = createRoot(container as unknown as Element);
  await act(async () => {
    root.render(
      <KernelContext.Provider value={kernel}>
        <WorkspaceShellClient />
      </KernelContext.Provider>,
    );
  });
  return {
    container,
    dispose: async () => {
      await act(async () => root.unmount());
      dom.restore();
    },
  };
}

async function settle(): Promise<void> {
  for (let index = 0; index < 6; index += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

function findByAttribute(
  container: TestElement,
  name: string,
  value: string,
): TestElement | null {
  return findElements(
    container,
    (element) => element.getAttribute(name) === value,
  )[0] ?? null;
}

function launchTile(container: TestElement, commandId: string): TestElement | null {
  return findByAttribute(container, "data-command-id", commandId);
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((accept) => { resolve = accept; });
  return { promise, resolve };
}
