import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { DiscoveredInstance, SessionListResource } from "../api/apiTypes";
import { resolveApiInstancePin } from "../api/apiInstancePin";
import { SESSIONS_PATH } from "../api/apiPaths";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import { SelectionController } from "../selection/SelectionController";
import { toastStore } from "@/shared/ui/toastStore";
import { KernelContext } from "../KernelContext";
import { resourceRuntimeKeyForClientScope } from "../resources/resourceClientScope";
import { sharedResourceRuntimeStore } from "../resources/ResourceRuntimeStore";
import type { KernelApi } from "../types";
import { homeView } from "./homeView";
import { microLabModule } from "../remote/microLabModule";
import { remoteBackends } from "../remote/remoteBackends";
import { installSimulationPreparationTestDom } from "./simulationPreparationTestDom.test-support";
import desktopRoutes from "./tabRoutes.desktop.json";
import { TabRouteSync } from "./TabRouteSync";
import { LayoutController } from "./LayoutController";
import { sessionSwitchBlocked } from "./workspaceHistory";
import { workspaceNavigation } from "./workspaceNavigation";
import {
  activeTabRoute,
  bindShownTabRouteSessionId,
  clearPendingTabSessionReplacement,
  consumePendingTabSessionReplacement,
  formatHomeDocumentTitle,
  formatTabRoute,
  markPendingTabSessionReplacement,
  parseTabRoute,
  resolveTabRoute,
  sessionSlug,
  tabRouteChangePushes,
  tabRouteHref,
  tabRouteKey,
} from "./tabRoutes";

function instance(port: number, name: string | null, isSelf = false): DiscoveredInstance {
  return {
    api_instance_id: `api-${port}`,
    is_self: isSelf,
    port,
    sessions: name === null
      ? []
      : [{ current: true, name, session_id: `session-${port}`, status: "awaiting_command" }],
  };
}

describe("tab addresses", () => {
  afterEach(() => {
    clearPendingTabSessionReplacement();
    homeView.resetForTests();
    microLabModule.setEnabled(false);
    remoteBackends.resetForTests();
  });

  it("slugs session names into readable, URL-safe segments", () => {
    expect(sessionSlug("Viewport R7 QA CPU 2026-10-24")).toBe("viewport-r7-qa-cpu-2026-10-24");
    expect(sessionSlug("permalloy_layer_relax_300nm_fdm")).toBe("permalloy_layer_relax_300nm_fdm");
    expect(sessionSlug("Pętla histerezy — łączenie")).toBe("petla-histerezy-laczenie");
    expect(sessionSlug("  ")).toBe("untitled");
    expect(sessionSlug("a".repeat(200))).toHaveLength(96);
  });

  it("parses and formats every tab address", () => {
    expect(parseTabRoute("/home", "")).toEqual({ kind: "home" });
    expect(parseTabRoute("/home/", "")).toEqual({ kind: "home" });
    expect(parseTabRoute("/session/rings_fdm", "")).toEqual({ kind: "session", slug: "rings_fdm", port: null });
    expect(parseTabRoute("/session/Rings%20FDM", "?port=3219")).toEqual({
      kind: "session",
      slug: "rings-fdm",
      port: 3219,
    });
    expect(parseTabRoute("/instance/3201", "")).toEqual({ kind: "instance", port: 3201 });
    for (const pathname of ["/", "/workspace", "/instance/99999", "/session/%E0%A4%A", "/unknown"]) {
      expect(parseTabRoute(pathname, "")).toEqual({ kind: "default" });
    }

    expect(formatTabRoute({ kind: "home" })).toBe("/home");
    expect(formatTabRoute({ kind: "session", slug: "rings-fdm", port: null })).toBe("/session/rings-fdm");
    expect(formatTabRoute({ kind: "session", slug: "rings-fdm", port: 3219 })).toBe("/session/rings-fdm?port=3219");
    expect(formatTabRoute({ kind: "instance", port: 3201 })).toBe("/instance/3201");
  });

  it.each(desktopRoutes)("keeps the launcher pin when opening %s", (path) => {
    const pin = "11111111-1111-4111-8111-111111111111";
    const target = new URL(path, "http://127.0.0.1:8083");
    const route = parseTabRoute(target.pathname, target.search);
    if (route.kind === "default") throw new Error(`Missing route for ${path}`);
    const url = new URL(tabRouteHref(route, `?fullmag_api_instance=${pin}&port=3222&tab=old`), target);
    expect(resolveApiInstancePin(url.search)).toBe(pin);
    expect(parseTabRoute(url.pathname, url.search)).toEqual(route);
    url.searchParams.delete("fullmag_api_instance");
    expect(url.pathname + url.search).toBe(path);
  });

  it("rejects malformed or conflicting peer addresses without choosing a local namesake", () => {
    for (const search of ["?port=0", "?port=65536", "?port=", "?port=3201&port=3202", "?port=3201&port=3201"]) {
      expect(parseTabRoute("/session/rings", search)).toEqual({ kind: "home" });
    }
    expect(parseTabRoute("/session/rings/3dview", "?port=3201")).toEqual({ kind: "home" });
    expect(parseTabRoute("/instance/3201", "?port=3202")).toEqual({ kind: "home" });
  });

  it("never embeds its own page outside the discovery port window", () => {
    for (const address of ["/instance/3301", "/session/rings?port=3301"]) {
      const url = new URL(address, "http://127.0.0.1:3301");
      const route = parseTabRoute(url.pathname, url.search);
      const context = { currentSessionName: null, pagePort: 3301 };
      expect(resolveTabRoute(route, { ...context, instances: [] })).toEqual({ kind: "home" });
      expect(resolveTabRoute(route, { ...context, instances: null })).toEqual({ kind: "home" });
    }
  });

  it("excludes this API and refuses ambiguous names across peers", () => {
    const context = {
      currentSessionName: null,
      instances: [instance(3201, "Local", true), instance(3202, "Rings"), instance(3203, "Rings")],
    };
    for (const path of ["/instance/3201", "/session/local?port=3201", "/session/rings"]) {
      const url = new URL(path, "http://localhost:3201");
      const route = parseTabRoute(url.pathname, url.search);
      expect(resolveTabRoute(route, { ...context, instances: null })).toBe("wait");
      expect(resolveTabRoute(route, context)).toEqual({ kind: "home" });
    }
    expect(resolveTabRoute(parseTabRoute("/session/rings", "?port=3202"), context))
      .toEqual({ kind: "instance", port: 3202 });
  });

  it("addresses independent preview tabs by ID and falls back after close", () => {
    const id = `preview-${"a".repeat(32)}`;
    const route = { kind: "preview", id } as const;
    expect(tabRouteHref(route, "")).toBe(`/model-preview/${id}`);
    const context = { currentSessionName: "Running", instances: null };
    expect(parseTabRoute(formatTabRoute(route), "")).toEqual(route);
    expect(resolveTabRoute(route, { ...context, previewIds: new Set([id]) })).toEqual(route);
    expect(resolveTabRoute(route, context)).toEqual({ kind: "home" });
    expect(tabRouteChangePushes(route, { kind: "home" }, [])).toBe(true);
    expect(tabRouteChangePushes(route, { kind: "home" }, [], id)).toBe(false);
    expect(activeTabRoute({ ...context, activePort: null, homeOpen: true, previewId: id })).toEqual(route);
  });

  it("addresses independent Analyze Studio tabs by ID and falls back after close", () => {
    const id = "analyze-2";
    const route = { kind: "analyze", id } as const;
    expect(tabRouteHref(route, "")).toBe("/analyze/analyze-2");
    const context = { currentSessionName: null, instances: null };
    expect(parseTabRoute(formatTabRoute(route), "")).toEqual(route);
    expect(resolveTabRoute(route, { ...context, analyzeTabIds: new Set([id]) })).toEqual(route);
    expect(resolveTabRoute(route, context)).toEqual({ kind: "home" });
    expect(tabRouteChangePushes(route, { kind: "home" }, [])).toBe(true);
    expect(tabRouteChangePushes(route, { kind: "home" }, [], null, id)).toBe(false);
    expect(
      activeTabRoute({ ...context, activePort: null, homeOpen: false, activeAnalyzeTabId: id }),
    ).toEqual(route);
    expect(
      activeTabRoute({ ...context, activePort: null, homeOpen: true, activeAnalyzeTabId: id }),
    ).toEqual({ kind: "home" });
  });

  it("keeps query parameters the tab address does not own", () => {
    const session = { kind: "session", slug: "rings", port: null } as const;
    expect(tabRouteHref(session, "")).toBe("/session/rings");
    expect(tabRouteHref(session, "?inspectorRealtimeFixture=1")).toBe(
      "/session/rings?inspectorRealtimeFixture=1",
    );
    expect(tabRouteHref({ ...session, port: 3219 }, "?debug=1&port=3198")).toBe(
      "/session/rings?debug=1&port=3219",
    );
    expect(tabRouteHref({ kind: "home" }, "?port=3198")).toBe("/home");
  });

  it("names the tab the strip has in front", () => {
    const instances = new Map([[3219, instance(3219, "Viewport QA")], [3201, instance(3201, null)]]);
    const base = { homeOpen: false, activePort: null, currentSessionName: "Rings", instances };
    expect(activeTabRoute(base)).toEqual({ kind: "session", slug: "rings", port: null });
    expect(activeTabRoute({ ...base, homeOpen: true })).toEqual({ kind: "home" });
    expect(activeTabRoute({ ...base, currentSessionName: null })).toEqual({ kind: "home" });
    expect(activeTabRoute({ ...base, activePort: 3219 })).toEqual({
      kind: "session",
      slug: "viewport-qa",
      port: 3219,
    });
    expect(activeTabRoute({ ...base, activePort: 3201 })).toEqual({ kind: "instance", port: 3201 });
    expect(activeTabRoute({ ...base, activePort: 3201, instances: null })).toEqual({ kind: "instance", port: 3201 });
  });

  it("resolves an address to this session, another instance or Home", () => {
    const context = {
      currentSessionName: "Rings",
      instances: [instance(3258, "Rings", true), instance(3219, "Viewport QA")],
    };
    expect(resolveTabRoute({ kind: "home" }, context)).toEqual({ kind: "home" });
    expect(resolveTabRoute({ kind: "default" }, context)).toEqual({ kind: "none" });
    expect(resolveTabRoute({ kind: "session", slug: "rings", port: null }, context)).toEqual({ kind: "session" });
    expect(resolveTabRoute({ kind: "session", slug: "viewport-qa", port: null }, context)).toEqual({
      kind: "instance",
      port: 3219,
    });
    expect(resolveTabRoute({ kind: "session", slug: "anything", port: 3206 }, context)).toEqual({
      kind: "instance",
      port: 3206,
    });
    expect(resolveTabRoute({ kind: "session", slug: "gone", port: null }, context)).toEqual({ kind: "home" });
    expect(
      resolveTabRoute({ kind: "session", slug: "viewport-qa", port: null }, { ...context, instances: null }),
    ).toBe("wait");
    // This instance's own entry is not another tab.
    expect(
      resolveTabRoute(
        { kind: "session", slug: "rings", port: null },
        { currentSessionName: null, instances: [instance(3258, "Rings", true)] },
      ),
    ).toEqual({ kind: "home" });
  });

  it("adds history entries only when the tab changes", () => {
    const session = { kind: "session", slug: "rings", port: null, sessionId: "session-a" } as const;
    const sessionB = { kind: "session", slug: "session-b", port: null, sessionId: "session-b" } as const;
    const other = { kind: "session", slug: "viewport-qa", port: 3219 } as const;
    expect(tabRouteChangePushes({ kind: "home" }, session, [])).toBe(true);
    expect(tabRouteChangePushes(session, other, [3219])).toBe(true);
    expect(tabRouteChangePushes(session, sessionB, [])).toBe(true);
    expect(tabRouteChangePushes(session, { ...session, slug: "renamed" }, [])).toBe(false);
    expect(tabRouteChangePushes({ kind: "default" }, session, [])).toBe(false);
    expect(tabRouteChangePushes({ kind: "instance", port: 3219 }, other, [3219])).toBe(false);
    // Closing the tab in front corrects the address instead of keeping it in history.
    expect(tabRouteChangePushes(other, session, [])).toBe(false);
  });

  it("preserves the same tabRouteKey and uses replaceState when renaming the sole local session", async () => {
    // Pure contract check: parsed old URL bound to lastActiveSessionId keeps the
    // exact same session:<id> key as the renamed active route and never pushes.
    const oldShown = bindShownTabRouteSessionId(parseTabRoute("/session/old-name", ""), {
      currentHref: "/session/old-name",
      lastShownHref: "/session/old-name",
      lastActiveSessionId: "sess-sole-1",
      liveSessions: [{ session_id: "sess-sole-1", name: "New Name", current: true }],
    });
    const renamedRoute = activeTabRoute({
      homeOpen: false,
      activePort: null,
      activeSessionId: "sess-sole-1",
      localSessionCount: 1,
      currentSessionName: "New Name",
      instances: null,
    });
    expect(tabRouteKey(oldShown)).toBe("session:sess-sole-1");
    expect(tabRouteKey(renamedRoute)).toBe("session:sess-sole-1");
    expect(tabRouteChangePushes(oldShown, renamedRoute, [])).toBe(false);

    // End-to-end TabRouteSync check: renaming the sole session calls replaceState, never pushState.
    const dom = installSimulationPreparationTestDom();
    const locationState = { pathname: "/session/old-name", search: "" };
    const pushState = vi.fn((_state: unknown, _unused: string, url?: string | URL | null) => {
      if (typeof url === "string") {
        const [pathname, query = ""] = url.split("?");
        locationState.pathname = pathname ?? "/";
        locationState.search = query ? `?${query}` : "";
      }
    });
    const replaceState = vi.fn((_state: unknown, _unused: string, url?: string | URL | null) => {
      if (typeof url === "string") {
        const [pathname, query = ""] = url.split("?");
        locationState.pathname = pathname ?? "/";
        locationState.search = query ? `?${query}` : "";
      }
    });
    const popstateListeners = new Set<() => void>();
    Object.defineProperty(globalThis.window, "addEventListener", {
      configurable: true,
      value: (type: string, listener: () => void) => {
        if (type === "popstate") popstateListeners.add(listener);
      },
    });
    Object.defineProperty(globalThis.window, "removeEventListener", {
      configurable: true,
      value: (type: string, listener: () => void) => {
        if (type === "popstate") popstateListeners.delete(listener);
      },
    });
    Object.defineProperty(globalThis.window, "location", {
      configurable: true,
      value: locationState,
    });
    Object.defineProperty(globalThis.window, "history", {
      configurable: true,
      value: { pushState, replaceState },
    });

    const clientScope = "tab-route-sync-rename-test";
    const sessionsKey = resourceRuntimeKeyForClientScope(SESSIONS_PATH, clientScope);
    let currentSessionName = "Old Name";
    const listSessions = vi.fn(
      async (): Promise<SessionListResource> => ({
        schema_version: "2.0",
        sessions: [
          {
            current: true,
            name: currentSessionName,
            session_id: "sess-sole-1",
            status: "awaiting_command",
          },
        ],
      } as SessionListResource),
    );
    const kernel = {
      api: {
        resourceCacheScope: clientScope,
        getActiveSessionId: () => null,
        setActiveSessionId: vi.fn(),
        subscribeActiveSessionId: () => () => undefined,
        sessions: { list: listSessions },
        platform: {
          instances: vi.fn(async () => ({ instances: [] })),
        },
      },
      bus: {
        emit: vi.fn(),
        on: () => () => undefined,
      },
      diagnosticRecorder: {
        mark: vi.fn(),
        record: vi.fn(),
      },
      resources: {
        getRevision: () => null,
        invalidate: vi.fn(),
        subscribe: () => () => undefined,
      },
    } as unknown as KernelApi;

    sharedResourceRuntimeStore.updateData<SessionListResource>(
      sessionsKey,
      {
        schema_version: "2.0",
        sessions: [
          {
            current: true,
            name: "Old Name",
            session_id: "sess-sole-1",
            status: "awaiting_command",
          },
        ],
      } as SessionListResource,
      "rename-initial",
    );

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          createElement(
            KernelContext.Provider,
            { value: kernel },
            createElement(TabRouteSync),
          ),
        );
      });
      expect(locationState.pathname).toBe("/session/old-name");
      expect(pushState).not.toHaveBeenCalled();

      // Rename the sole session in place (same session_id, new slug).
      currentSessionName = "New Name";
      await act(async () => {
        sharedResourceRuntimeStore.updateData<SessionListResource>(
          sessionsKey,
          {
            schema_version: "2.0",
            sessions: [
              {
                current: true,
                name: "New Name",
                session_id: "sess-sole-1",
                status: "awaiting_command",
              },
            ],
          } as SessionListResource,
          "rename-updated",
        );
      });

      expect(pushState).not.toHaveBeenCalled();
      expect(replaceState).toHaveBeenCalledWith(null, "", "/session/new-name");
      expect(locationState.pathname).toBe("/session/new-name");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("uses pushState when switching between live sessions A -> B and replaceState when replacing session A with new session C", async () => {
    // Pure one-shot tracker contract checks.
    markPendingTabSessionReplacement("sess-a", "sess-c");
    expect(consumePendingTabSessionReplacement("sess-b", "sess-c")).toBe(false);
    expect(consumePendingTabSessionReplacement("sess-a", "sess-b")).toBe(false);
    expect(consumePendingTabSessionReplacement("sess-a", "sess-c")).toBe(true);
    // Consumed one-shot marker does not fire twice.
    expect(consumePendingTabSessionReplacement("sess-a", "sess-c")).toBe(false);

    const sessionARoute = { kind: "session", slug: "alpha", port: null, sessionId: "sess-a" } as const;
    const sessionBRoute = { kind: "session", slug: "sess-b", port: null, sessionId: "sess-b" } as const;
    const sessionCRoute = { kind: "session", slug: "gamma", port: null, sessionId: "sess-c" } as const;
    expect(tabRouteChangePushes(sessionARoute, sessionBRoute, [])).toBe(true);
    expect(tabRouteChangePushes(sessionARoute, sessionCRoute, [], null, null, true)).toBe(false);

    // End-to-end TabRouteSync check:
    // 1. Switching live session A -> live session B with distinct names uses human slugs & calls pushState.
    // 2. Replacing session A (sole session with new ID + new name) with C calls replaceState (0 pushState calls).
    const dom = installSimulationPreparationTestDom();
    const locationState = { pathname: "/session/alpha", search: "" };
    const pushState = vi.fn((_state: unknown, _unused: string, url?: string | URL | null) => {
      if (typeof url === "string") {
        const [pathname, query = ""] = url.split("?");
        locationState.pathname = pathname ?? "/";
        locationState.search = query ? `?${query}` : "";
      }
    });
    const replaceState = vi.fn((_state: unknown, _unused: string, url?: string | URL | null) => {
      if (typeof url === "string") {
        const [pathname, query = ""] = url.split("?");
        locationState.pathname = pathname ?? "/";
        locationState.search = query ? `?${query}` : "";
      }
    });
    const popstateListeners = new Set<() => void>();
    Object.defineProperty(globalThis.window, "addEventListener", {
      configurable: true,
      value: (type: string, listener: () => void) => {
        if (type === "popstate") popstateListeners.add(listener);
      },
    });
    Object.defineProperty(globalThis.window, "removeEventListener", {
      configurable: true,
      value: (type: string, listener: () => void) => {
        if (type === "popstate") popstateListeners.delete(listener);
      },
    });
    Object.defineProperty(globalThis.window, "location", {
      configurable: true,
      value: locationState,
    });
    Object.defineProperty(globalThis.window, "history", {
      configurable: true,
      value: { pushState, replaceState },
    });

    const clientScope = "tab-route-sync-replace-and-switch-test";
    const sessionsKey = resourceRuntimeKeyForClientScope(SESSIONS_PATH, clientScope);
    let activeSessionId: string | null = "sess-a";
    const activeListeners = new Set<(sessionId: string | null) => void>();
    const setActiveSessionId = (nextId: string | null) => {
      activeSessionId = nextId;
      for (const listener of activeListeners) listener(nextId);
    };
    let currentSessions: SessionListResource["sessions"] = [
      { current: true, name: "Alpha", session_id: "sess-a", status: "awaiting_command" },
      { current: false, name: "Beta", session_id: "sess-b", status: "awaiting_command" },
    ];
    const kernel = {
      api: {
        resourceCacheScope: clientScope,
        getActiveSessionId: () => activeSessionId,
        setActiveSessionId,
        subscribeActiveSessionId: (listener: (sessionId: string | null) => void) => {
          activeListeners.add(listener);
          return () => activeListeners.delete(listener);
        },
        sessions: {
          list: vi.fn(async () => ({
            schema_version: "2.0",
            sessions: currentSessions,
          }) as SessionListResource),
        },
        platform: {
          instances: vi.fn(async () => ({ instances: [] })),
        },
      },
      bus: {
        emit: vi.fn(),
        on: () => () => undefined,
      },
      diagnosticRecorder: {
        mark: vi.fn(),
        record: vi.fn(),
      },
      resources: {
        getRevision: () => null,
        invalidate: vi.fn(),
        subscribe: () => () => undefined,
      },
    } as unknown as KernelApi;

    sharedResourceRuntimeStore.updateData<SessionListResource>(
      sessionsKey,
      { schema_version: "2.0", sessions: currentSessions } as SessionListResource,
      "switch-initial",
    );

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          createElement(
            KernelContext.Provider,
            { value: kernel },
            createElement(TabRouteSync),
          ),
        );
      });
      expect(locationState.pathname).toBe("/session/alpha");
      expect(pushState).not.toHaveBeenCalled();

      // Switch live session A -> live session B: MUST use human slug and call pushState.
      await act(async () => {
        setActiveSessionId("sess-b");
      });
      expect(pushState).toHaveBeenCalledTimes(1);
      expect(pushState).toHaveBeenLastCalledWith(null, "", "/session/beta");
      expect(locationState.pathname).toBe("/session/beta");

      // Switch back to sole session A (/session/alpha), reset spies, then replace A with C (new ID + new name).
      currentSessions = [
        { current: true, name: "Alpha", session_id: "sess-a", status: "awaiting_command" },
      ];
      await act(async () => {
        setActiveSessionId("sess-a");
        sharedResourceRuntimeStore.updateData<SessionListResource>(
          sessionsKey,
          { schema_version: "2.0", sessions: currentSessions } as SessionListResource,
          "sole-a",
        );
      });
      expect(locationState.pathname).toBe("/session/alpha");

      pushState.mockClear();
      replaceState.mockClear();

      // Simulate NewProblemDialog replace_current replacing sess-a ("Alpha") -> sess-c ("Gamma"):
      // First setActiveSessionId fires before the session list refetches, then collection updates.
      markPendingTabSessionReplacement("sess-a", "sess-c");
      await act(async () => {
        setActiveSessionId("sess-c");
      });
      expect(pushState).not.toHaveBeenCalled();
      expect(locationState.pathname).toBe("/session/alpha");

      currentSessions = [
        { current: true, name: "Gamma", session_id: "sess-c", status: "awaiting_command" },
      ];
      await act(async () => {
        sharedResourceRuntimeStore.updateData<SessionListResource>(
          sessionsKey,
          { schema_version: "2.0", sessions: currentSessions } as SessionListResource,
          "replaced-with-c",
        );
      });

      expect(pushState).toHaveBeenCalledTimes(0);
      expect(replaceState).toHaveBeenCalledWith(null, "", "/session/gamma");
      expect(locationState.pathname).toBe("/session/gamma");

      // Another browser closes C. A remaining session, even with the same name,
      // must not take over C's history entry or leave the client pinned to C.
      currentSessions = [
        { current: true, name: "Gamma", session_id: "sess-d", status: "awaiting_command" },
      ];
      await act(async () => {
        sharedResourceRuntimeStore.updateData<SessionListResource>(
          sessionsKey,
          { schema_version: "2.0", sessions: currentSessions } as SessionListResource,
          "closed-c",
        );
      });
      expect(activeSessionId).toBeNull();
      expect(homeView.isOpen()).toBe(true);
      expect(locationState.pathname).toBe("/home");
      expect(pushState).not.toHaveBeenCalled();
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("prefers unique human-readable session slugs across multi-session tabs and falls back to sessionId only on slug collision (Bug #10d)", () => {
    const distinctSessions = [
      { current: true, name: "FEM Permalloy Disk", session_id: "session-fem-1", status: "awaiting_command" },
      { current: false, name: "FDM Thin Film", session_id: "session-fdm-2", status: "awaiting_command" },
      { current: false, name: "FDM Thin Film", session_id: "preview-ignored", status: "preview" },
    ];

    const tab1 = activeTabRoute({
      activePort: null,
      activeSessionId: "session-fem-1",
      currentSessionName: "FEM Permalloy Disk",
      homeOpen: false,
      instances: null,
      localSessionCount: 2,
      localSessions: distinctSessions,
    });
    const tab2 = activeTabRoute({
      activePort: null,
      activeSessionId: "session-fdm-2",
      currentSessionName: "FDM Thin Film",
      homeOpen: false,
      instances: null,
      localSessionCount: 2,
      localSessions: distinctSessions,
    });

    expect(tab1).toEqual({
      kind: "session",
      port: null,
      sessionId: "session-fem-1",
      slug: "fem-permalloy-disk",
    });
    expect(tab2).toEqual({
      kind: "session",
      port: null,
      sessionId: "session-fdm-2",
      slug: "fdm-thin-film",
    });
    expect(tabRouteKey(tab1)).toBe("session:session-fem-1");
    expect(tabRouteKey(tab2)).toBe("session:session-fdm-2");

    // Duplicate-name collision (even differing only by punctuation/casing -> same slug)
    // falls back to activeSessionId so both tabs remain uniquely addressable.
    const collidingSessions = [
      { current: true, name: "Permalloy Disk", session_id: "session-111", status: "awaiting_command" },
      { current: false, name: "permalloy-disk", session_id: "session-222", status: "awaiting_command" },
    ];

    expect(
      activeTabRoute({
        activePort: null,
        activeSessionId: "session-222",
        currentSessionName: "permalloy-disk",
        homeOpen: false,
        instances: null,
        localSessionCount: 2,
        localSessions: collidingSessions,
      }),
    ).toEqual({
      kind: "session",
      port: null,
      sessionId: "session-222",
      slug: "session-222",
    });

    // Null name falls back to activeSessionId when multiple live sessions exist.
    expect(
      activeTabRoute({
        activePort: null,
        activeSessionId: "session-222",
        currentSessionName: null,
        homeOpen: false,
        instances: null,
        localSessionCount: 2,
        localSessions: collidingSessions,
      }),
    ).toEqual({
      kind: "session",
      port: null,
      sessionId: "session-222",
      slug: "session-222",
    });
  });

  it("parses, formats, and titles all canonical /home/<section> routes and normalizes non-canonical aliases", () => {
    for (const section of [
      "templates",
      "import",
      "analyze",
      "microlab",
      "learn",
      "docs",
      "settings",
      "about",
    ] as const) {
      expect(parseTabRoute(`/home/${section}`, "")).toEqual({
        kind: "home",
        section,
      });
      expect(formatTabRoute({ kind: "home", section })).toBe(`/home/${section}`);
    }

    expect(parseTabRoute("/home/docs", "?page=python-api%2Findex.html")).toEqual({
      kind: "home",
      section: "docs",
      docPage: "python-api/index.html",
    });
    expect(
      formatTabRoute({
        kind: "home",
        section: "docs",
        docPage: "python-api/index.html",
      }),
    ).toBe("/home/docs?page=python-api%2Findex.html");
    expect(
      tabRouteHref({ kind: "home", section: "templates" }, "?debug=1&page=python-api%2Findex.html"),
    ).toBe("/home/templates?debug=1");

    // Non-canonical /home/* paths resolve to Home Overview (never default) and use replaceState.
    for (const nonCanonicalPath of [
      "/home/overview",
      "/home/unknown-section",
      "/home/templates/extra",
      "/home/home",
    ]) {
      const parsed = parseTabRoute(nonCanonicalPath, "");
      expect(parsed).toEqual({
        kind: "home",
        section: "home",
        nonCanonical: true,
      });
      expect(tabRouteChangePushes(parsed, { kind: "home" }, [])).toBe(false);
    }

    // Section changes push history entries; intra-doc ?page= changes replace history entries.
    expect(
      tabRouteChangePushes(
        { kind: "home" },
        { kind: "home", section: "microlab" },
        [],
      ),
    ).toBe(true);
    expect(
      tabRouteChangePushes(
        { kind: "home", section: "docs" },
        { kind: "home", section: "docs", docPage: "tutorials/quickstart.html" },
        [],
      ),
    ).toBe(false);

    expect(formatHomeDocumentTitle(undefined)).toBe("Home | Fullmag Control Room");
    expect(formatHomeDocumentTitle("home")).toBe("Home | Fullmag Control Room");
    expect(formatHomeDocumentTitle("microlab")).toBe("MicroLab · Home | Fullmag Control Room");
    expect(formatHomeDocumentTitle("analyze")).toBe("Analyze Studio · Home | Fullmag Control Room");
  });

  it("synchronizes /home/<section> navigation, intra-doc ?page= replaceState, and Back/Forward from an active remote tab", async () => {
    const dom = installSimulationPreparationTestDom();
    const locationState = { pathname: "/home/overview", search: "" };
    const pushState = vi.fn((_state: unknown, _unused: string, url?: string | URL | null) => {
      if (typeof url === "string") {
        const [pathname, query = ""] = url.split("?");
        locationState.pathname = pathname ?? "/";
        locationState.search = query ? `?${query}` : "";
      }
    });
    const replaceState = vi.fn((_state: unknown, _unused: string, url?: string | URL | null) => {
      if (typeof url === "string") {
        const [pathname, query = ""] = url.split("?");
        locationState.pathname = pathname ?? "/";
        locationState.search = query ? `?${query}` : "";
      }
    });
    const popstateListeners = new Set<() => void>();
    Object.defineProperty(globalThis.window, "addEventListener", {
      configurable: true,
      value: (type: string, listener: () => void) => {
        if (type === "popstate") popstateListeners.add(listener);
      },
    });
    Object.defineProperty(globalThis.window, "removeEventListener", {
      configurable: true,
      value: (type: string, listener: () => void) => {
        if (type === "popstate") popstateListeners.delete(listener);
      },
    });
    Object.defineProperty(globalThis.window, "location", {
      configurable: true,
      value: locationState,
    });
    Object.defineProperty(globalThis.window, "history", {
      configurable: true,
      value: { pushState, replaceState },
    });

    const clientScope = "tab-route-sync-home-sections-test";
    const sessionsKey = resourceRuntimeKeyForClientScope(SESSIONS_PATH, clientScope);
    const kernel = {
      api: {
        resourceCacheScope: clientScope,
        getActiveSessionId: () => "sess-1",
        setActiveSessionId: vi.fn(),
        subscribeActiveSessionId: () => () => undefined,
        sessions: {
          list: vi.fn(async () => ({
            schema_version: "2.0",
            sessions: [
              { current: true, name: "Rings", session_id: "sess-1", status: "awaiting_command" },
            ],
          }) as SessionListResource),
        },
        platform: {
          instances: vi.fn(async () => ({ instances: [] })),
        },
      },
      bus: {
        emit: vi.fn(),
        on: () => () => undefined,
      },
      diagnosticRecorder: {
        mark: vi.fn(),
        record: vi.fn(),
      },
      resources: {
        getRevision: () => null,
        invalidate: vi.fn(),
        subscribe: () => () => undefined,
      },
    } as unknown as KernelApi;

    sharedResourceRuntimeStore.updateData<SessionListResource>(
      sessionsKey,
      {
        schema_version: "2.0",
        sessions: [
          { current: true, name: "Rings", session_id: "sess-1", status: "awaiting_command" },
        ],
      } as SessionListResource,
      "home-sections-init",
    );

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          createElement(
            KernelContext.Provider,
            { value: kernel },
            createElement(TabRouteSync),
          ),
        );
      });

      // Cold-loading /home/overview with an active session opens Home Overview and normalizes via replaceState.
      expect(homeView.isOpen()).toBe(true);
      expect(homeView.getSection()).toBe("home");
      expect(replaceState).toHaveBeenCalledWith(null, "", "/home");
      expect(pushState).not.toHaveBeenCalled();
      expect(document.title).toBe("Home | Fullmag Control Room");

      pushState.mockClear();
      replaceState.mockClear();

      // Switching section pushes /home/microlab and updates document.title.
      await act(async () => {
        homeView.setSection("microlab");
      });
      expect(pushState).toHaveBeenCalledWith(null, "", "/home/microlab");
      expect(document.title).toBe("MicroLab · Home | Fullmag Control Room");

      pushState.mockClear();
      replaceState.mockClear();

      // Navigating to Docs pushes /home/docs, and intra-doc page changes use replaceState.
      await act(async () => {
        homeView.setSection("docs");
      });
      expect(pushState).toHaveBeenCalledWith(null, "", "/home/docs");
      expect(document.title).toBe("Docs · Home | Fullmag Control Room");

      pushState.mockClear();
      replaceState.mockClear();

      await act(async () => {
        homeView.setDocPage("python-api/index.html");
      });
      expect(pushState).not.toHaveBeenCalled();
      expect(replaceState).toHaveBeenCalledWith(
        null,
        "",
        "/home/docs?page=python-api%2Findex.html",
      );

      // Activate a remote tab, then simulate Browser Back (`popstate`) to `/home/settings`.
      await act(async () => {
        microLabModule.setEnabled(true);
        const conn = remoteBackends.connect({
          baseUrl: "http://localhost:9099",
          kind: "microlab",
          label: "GPU Node 1",
        });
        expect(remoteBackends.getSnapshot().activeRemoteId).toBe(conn.id);
      });

      locationState.pathname = "/home/settings";
      locationState.search = "";
      await act(async () => {
        for (const listener of popstateListeners) listener();
      });
      expect(remoteBackends.getSnapshot().activeRemoteId).toBeNull();
      expect(homeView.isOpen()).toBe(true);
      expect(homeView.getSection()).toBe("settings");
      expect(document.title).toBe("Settings · Home | Fullmag Control Room");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("waits for the linked node, records tab changes and undoes a blocked Back without losing Forward", async () => {
    const dom = installSimulationPreparationTestDom();
    const root = createRoot(dom.document.createElement("div") as unknown as Element);
    const notify = vi.spyOn(toastStore, "notify").mockReturnValue("test");
    const path = "/session/sess-1~disk/2dview/objects/disk/material";
    const initial = path + "?tab=details&dock=logs";
    const location = new URL(initial, "https://example.test");
    let position = 7;
    let dirty = false;
    const write = (value: { fullmagPosition: number }, _title: string, href: string) => {
      position = value.fullmagPosition;
      location.href = new URL(href, location).href;
    };
    const listeners = new Set<() => void>();
    const history = {
      get state() { return { fullmagPosition: position }; },
      pushState: vi.fn(write), replaceState: vi.fn(write), go: vi.fn(),
    };
    const traverse = async (target: number, href: string) => {
      await act(async () => {
        write({ fullmagPosition: target }, "", href);
        for (const listener of listeners) listener();
      });
    };
    Object.defineProperties(window, {
      location: { configurable: true, value: location },
      history: { configurable: true, value: history },
      addEventListener: { configurable: true, value: (type: string, cb: () => void) => {
        if (type === "popstate") listeners.add(cb);
      } },
      removeEventListener: { configurable: true, value: (type: string, cb: () => void) => {
        if (type === "popstate") listeners.delete(cb);
      } },
    });
    const bus = new EventBus<KernelEventMap>();
    const clientScope = "linked-workspace-back-test";
    const collection = {
      schema_version: "2.0",
      sessions: [{ current: true, name: "Disk", session_id: "sess-1", status: "awaiting_command" }],
    } as SessionListResource;
    const kernel = {
      bus, layout: new LayoutController(bus), selection: new SelectionController(bus),
      pendingForms: { getTransitionSnapshot: () => ({ computeDirtyOwnerCount: dirty ? 1 : 0 }) },
      api: {
        resourceCacheScope: clientScope,
        getActiveSessionId: () => "sess-1", setActiveSessionId: vi.fn(),
        subscribeActiveSessionId: () => () => undefined,
        sessions: { list: async () => collection }, platform: { instances: async () => ({ instances: [] }) },
      },
      diagnosticRecorder: { mark: vi.fn(), record: vi.fn() },
      resources: { getRevision: () => null, invalidate: vi.fn(), subscribe: () => () => undefined },
    } as unknown as KernelApi;
    const nav = workspaceNavigation(kernel);
    sharedResourceRuntimeStore.updateData(resourceRuntimeKeyForClientScope(SESSIONS_PATH, clientScope), collection, "1");
    try {
      await act(async () => root.render(createElement(KernelContext.Provider, { value: kernel }, createElement(TabRouteSync))));
      expect(kernel.layout.get()).toMatchObject({ activeViewportMainModuleId: "field-map", activeBottomPanelTab: "logs" });
      expect(history.replaceState).not.toHaveBeenCalled();
      const request = nav.getSnapshot().restore!;
      expect(request.nodeId).toBe("model:object:disk:material");
      await act(async () => {
        kernel.selection.set({ nodeId: request.nodeId }, "explorer");
        nav.finishExplorer(request.id, nav.getSnapshot().explorer);
      });
      expect(history.pushState).not.toHaveBeenCalled();
      await act(async () => nav.publishInspector({ tab: "magnetic" }));
      await act(async () => nav.publishInspector({ sections: ["exchange"] }));
      expect(history.pushState).toHaveBeenCalledTimes(1);
      expect(history.replaceState).toHaveBeenCalledTimes(1);
      expect(position).toBe(8);
      const latest = location.href;
      dirty = true;
      await traverse(7, initial);
      expect(history.go).toHaveBeenCalledWith(1);
      expect(notify).toHaveBeenCalledTimes(1);
      await traverse(8, latest);
      expect(nav.getSnapshot().inspector.tab).toBe("magnetic");

      // Home covers the mounted draft. Returning to that exact view is safe.
      expect(sessionSwitchBlocked(kernel, "sess-1", "sess-1")).toBe(false);
      expect(sessionSwitchBlocked(kernel, "sess-1", "sess-2")).toBe(true);
      await act(async () => homeView.open());
      expect(location.pathname).toBe("/home");
      await traverse(8, latest);
      expect(homeView.isOpen()).toBe(false);
      expect(nav.getSnapshot().restore).toBeNull();
      expect(nav.getSnapshot().inspector.tab).toBe("magnetic");
      expect(history.go).toHaveBeenCalledTimes(1);
      dirty = false;
      await traverse(7, initial);
      expect(nav.getSnapshot().inspector.tab).toBe("details");
      await act(async () => nav.finishExplorer(nav.getSnapshot().restore!.id, nav.getSnapshot().explorer));
      expect(history.pushState).toHaveBeenCalledTimes(2);
      expect(position).toBe(7);

      // The inspector resolved later and no longer offers the linked tab.
      await act(async () => nav.publishInspector({ tab: null }, true));
      expect(position).toBe(7);
      expect(location.search).toBe("?dock=logs");
      expect(history.pushState).toHaveBeenCalledTimes(2);

      // Forward starts loading the Explorer, then the target disappears.
      await traverse(8, latest);
      const pending = nav.getSnapshot().restore!;
      expect(pending.sessionId).toBe("sess-1");
      await act(async () => {
        sharedResourceRuntimeStore.updateData<SessionListResource>(
          resourceRuntimeKeyForClientScope(SESSIONS_PATH, clientScope),
          { ...collection, sessions: [{ ...collection.sessions[0], session_id: "sess-2" }] },
          "closed-during-restore",
        );
      });
      expect(nav.getSnapshot().restore).toBeNull();
      expect(location.pathname).toBe("/home");
      expect(position).toBe(8);
      expect(history.pushState).toHaveBeenCalledTimes(2);
      await act(async () => nav.finishExplorer(pending.id, pending));
      expect(location.pathname).toBe("/home");
    } finally {
      await act(async () => root.unmount());
      notify.mockRestore();
      dom.restore();
    }
  });

  it("is the only source file that writes browser history", () => {
    const root = fileURLToPath(new URL("../../", import.meta.url));
    const writers = readdirSync(root, { encoding: "utf8", recursive: true })
      .filter((path) => /\.tsx?$/.test(path) && !/\.test\.tsx?$/.test(path))
      .filter((path) => /\bhistory\s*\.\s*(?:push|replace)State\b/.test(readFileSync(join(root, path), "utf8")))
      .map((path) => path.replaceAll("\\", "/"));
    expect(writers).toEqual(["kernel/layout/TabRouteSync.tsx"]);
  });

  it("synchronizes /home/<section> cold loads and rail clicks even while the backend is returning 502 (collection unavailable), without clobbering /session/* routes", async () => {
    const dom = installSimulationPreparationTestDom();
    const locationState = { pathname: "/home/templates", search: "" };
    const popstateListeners = new Set<() => void>();
    const pushState = vi.fn((_state: unknown, _unused: string, url?: string | URL | null) => {
      if (typeof url === "string") {
        const [pathname, query = ""] = url.split("?");
        locationState.pathname = pathname ?? "/";
        locationState.search = query ? `?${query}` : "";
      }
    });
    const replaceState = vi.fn((_state: unknown, _unused: string, url?: string | URL | null) => {
      if (typeof url === "string") {
        const [pathname, query = ""] = url.split("?");
        locationState.pathname = pathname ?? "/";
        locationState.search = query ? `?${query}` : "";
      }
    });
    Object.defineProperty(globalThis.window, "addEventListener", {
      configurable: true,
      value: (type: string, listener: () => void) => {
        if (type === "popstate") popstateListeners.add(listener);
      },
    });
    Object.defineProperty(globalThis.window, "removeEventListener", {
      configurable: true,
      value: (type: string, listener: () => void) => {
        if (type === "popstate") popstateListeners.delete(listener);
      },
    });
    Object.defineProperty(globalThis.window, "location", {
      configurable: true,
      value: locationState,
    });
    Object.defineProperty(globalThis.window, "history", {
      configurable: true,
      value: { pushState, replaceState },
    });

    // Backend returning transient 502: sessions.list rejects and sharedResourceRuntimeStore has no cached collection.
    const clientScope = "tab-route-sync-offline-502-test";
    const kernel = {
      api: {
        resourceCacheScope: clientScope,
        getActiveSessionId: () => null,
        setActiveSessionId: vi.fn(),
        subscribeActiveSessionId: () => () => undefined,
        sessions: {
          list: vi.fn(async () => {
            throw Object.assign(new Error("Bad Gateway"), { status: 502 });
          }),
        },
        platform: {
          instances: vi.fn(async () => {
            throw Object.assign(new Error("Bad Gateway"), { status: 502 });
          }),
        },
      },
      bus: {
        emit: vi.fn(),
        on: () => () => undefined,
      },
      diagnosticRecorder: {
        mark: vi.fn(),
        record: vi.fn(),
      },
      resources: {
        getRevision: () => null,
        invalidate: vi.fn(),
        subscribe: () => () => undefined,
      },
    } as unknown as KernelApi;

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          createElement(
            KernelContext.Provider,
            { value: kernel },
            createElement(TabRouteSync),
          ),
        );
      });

      // 1. Direct cold load of /home/templates while backend is 502 immediately activates Templates.
      expect(homeView.getSection()).toBe("templates");
      expect(homeView.isOpen()).toBe(true);
      expect(locationState.pathname).toBe("/home/templates");
      expect(document.title).toBe("Templates · Home | Fullmag Control Room");

      // 2. Rail clicks while backend is still 502 push /home/<section> and update title immediately.
      await act(async () => {
        homeView.setSection("settings");
      });
      expect(pushState).toHaveBeenCalledWith(null, "", "/home/settings");
      expect(locationState.pathname).toBe("/home/settings");
      expect(document.title).toBe("Settings · Home | Fullmag Control Room");

      // 3. Browser Back while backend is still 502 restores /home/templates cleanly.
      locationState.pathname = "/home/templates";
      locationState.search = "";
      await act(async () => {
        for (const listener of popstateListeners) listener();
      });
      expect(homeView.getSection()).toBe("templates");
      expect(document.title).toBe("Templates · Home | Fullmag Control Room");
    } finally {
      await act(async () => root.unmount());
    }

    // 4. Cold-loading /session/rings during a 502 waits for collection instead of overwriting with /home.
    homeView.resetForTests();
    pushState.mockClear();
    replaceState.mockClear();
    locationState.pathname = "/session/rings";
    locationState.search = "";
    const sessionRoot = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        sessionRoot.render(
          createElement(
            KernelContext.Provider,
            { value: kernel },
            createElement(TabRouteSync),
          ),
        );
      });
      expect(locationState.pathname).toBe("/session/rings");
      expect(pushState).not.toHaveBeenCalled();
      expect(replaceState).not.toHaveBeenCalled();
    } finally {
      await act(async () => sessionRoot.unmount());
      dom.restore();
    }
  });
});
