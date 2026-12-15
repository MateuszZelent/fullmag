"use client";

import { useEffect, useMemo, useRef, useState } from "react";

import type { DiscoveredInstance } from "../api/apiTypes";
import { useKernel } from "../KernelContext";
import { remoteBackends, useRemoteBackends } from "../remote/remoteBackends";
import { notifyTabRouteAddressChanged } from "./tabRouteAddressStore";
import { useInstanceDiscovery } from "../resources/instanceDiscoveryResources";
import { useActiveSessionId, useSessionCollection } from "../resources/useSessionCollection";
import { analyzeSessionTabs, useAnalyzeSessionTabs } from "./analyzeSessionTabs";
import { homeView, useHomeViewSnapshot } from "./homeView";
import { instanceTabLabel } from "./instanceTabModel";
import { sessionPreviewSelection, useSessionPreviewSelection } from "./sessionPreviewSelection";
import { instanceTabs, isEmbeddedInstanceTab, useInstanceTabs } from "./instanceTabs";
import {
  activeTabRoute,
  bindShownTabRouteSessionId,
  consumePendingTabSessionReplacement,
  formatHomeDocumentTitle,
  parseTabRoute,
  resolveTabRoute,
  tabRouteChangePushes,
  tabRouteHref,
  tabRouteKey,
  type TabRoute,
  type TabRouteAction,
} from "./tabRoutes";

const APP_TITLE = "Fullmag Control Room";
const NO_INSTANCES: readonly DiscoveredInstance[] = [];

function locationRoute(): TabRoute {
  return parseTabRoute(window.location.pathname, window.location.search);
}

function applyTabRouteAction(
  action: TabRouteAction,
  hasWorkspace: boolean,
  onSelectSessionId?: (sessionId: string | null) => void,
): void {
  if (action.kind !== "none") {
    remoteBackends.activate(null);
  }
  if (action.kind === "preview") {
    sessionPreviewSelection.select(action.id);
    return;
  }
  if (action.kind !== "none") sessionPreviewSelection.select(null);
  switch (action.kind) {
    case "home": {
      const targetSection = action.section ?? "home";
      const targetDocPage = targetSection === "docs" ? action.docPage ?? null : null;
      instanceTabs.activate(null);
      homeView.setSection(targetSection);
      homeView.setDocPage(targetDocPage);
      // Without an open session or Analyze tab, Home is the whole page; when
      // session discovery is still pending/502 (`hasWorkspace` forced true by
      // caller), opening `homeView` also keeps Home in front if a backend
      // session later finishes reconnecting.
      if (hasWorkspace) homeView.open(targetSection, targetDocPage);
      return;
    }
    case "analyze":
      analyzeSessionTabs.activate(action.id);
      return;
    case "session":
      analyzeSessionTabs.deactivate();
      instanceTabs.activate(null);
      if (action.sessionId) {
        onSelectSessionId?.(action.sessionId);
      }
      homeView.close();
      return;
    case "instance":
      instanceTabs.open(action.port);
      return;
    case "none":
      return;
  }
}

/**
 * Keeps the page address and the tab in front in step (see `tabRoutes.ts`).
 * The address on load and after Back/Forward selects a tab; selecting a tab
 * writes its address, as a new history entry when the tab changes. Nothing
 * here navigates: every tab address serves this same page.
 */
export function TabRouteSync() {
  const { api } = useKernel();
  const sessions = useSessionCollection();
  const activeSessionId = useActiveSessionId();
  const tabs = useInstanceTabs();
  const remoteState = useRemoteBackends();
  const analyzeTabs = useAnalyzeSessionTabs();
  const previewId = useSessionPreviewSelection();
  const homeSnapshot = useHomeViewSnapshot();
  const discovery = useInstanceDiscovery();
  // The address to honour once the data it names is known: the page's own
  // address on load, then each Back/Forward.
  const [requested, setRequested] = useState<TabRoute | null>(() =>
    typeof window === "undefined" ? null : locationRoute(),
  );
  const handled = useRef<TabRoute | null>(null);
  const lastShownLocalSessionRef = useRef<{
    readonly href: string;
    readonly sessionId: string;
  } | null>(null);

  useEffect(() => {
    const onPopState = () => setRequested(locationRoute());
    window.addEventListener("popstate", onPopState);
    return () => window.removeEventListener("popstate", onPopState);
  }, []);

  const collection = sessions.resource.data;
  const liveSessions = useMemo(
    () => collection?.sessions.filter((entry) => entry.status !== "preview") ?? [],
    [collection],
  );
  const activeSession =
    (activeSessionId
      ? liveSessions.find((entry) => entry.session_id === activeSessionId)
      : null) ??
    liveSessions.find((entry) => entry.current) ??
    liveSessions[0] ??
    null;
  const currentSessionName = activeSession ? activeSession.name : null;
  // A failed discovery is no instances, so an address never waits on it forever.
  const instances = discovery.data?.instances ?? (discovery.status === "error" ? NO_INSTANCES : null);

  useEffect(() => {
    if (isEmbeddedInstanceTab()) return;
    const hasPendingRequest = requested !== null && handled.current !== requested;
    if (remoteState.activeRemoteId !== null && !hasPendingRequest) {
      const activeRemote = remoteState.connections.find(
        (conn) => conn.id === remoteState.activeRemoteId,
      );
      if (activeRemote) {
        document.title = `${activeRemote.label} · Remote | ${APP_TITLE}`;
      }
      return;
    }

    // While the backend is loading or transiently returning 502 (`!collection`),
    // `/session/*`, `/model-preview/*`, `/instance/*`, and untouched `/workspace`
    // routes must wait so an active session URL is never overwritten with `/home`.
    // Canonical `/home` and `/home/<section>` routes — plus any explicit Home
    // section navigation while offline — do not depend on backend session state
    // and synchronize immediately.
    if (!collection) {
      const currentLoc = locationRoute();
      const pendingHomeRequest = hasPendingRequest && requested?.kind === "home";
      const homeRouteActive =
        pendingHomeRequest ||
        currentLoc.kind === "home" ||
        homeView.isOpen() ||
        homeView.getSection() !== "home";
      if (!homeRouteActive) {
        return;
      }
      if (hasPendingRequest && requested !== null && requested.kind !== "home" && requested.kind !== "default") {
        return;
      }
    }

    // Opening an address only corrects the address bar afterwards.
    let correction = false;
    if (hasPendingRequest && requested !== null) {
      const previewIds = new Set(
        (collection?.sessions ?? [])
          .filter((entry) => entry.status === "preview")
          .map((entry) => entry.session_id),
      );
      const analyzeTabIds = new Set(analyzeSessionTabs.getSnapshot().tabs.map((tab) => tab.id));
      const action = resolveTabRoute(requested, {
        analyzeTabIds,
        currentSessionName,
        instances,
        localSessions: liveSessions,
        previewIds,
      });
      if (action === "wait") return;
      handled.current = requested;
      const hasWorkspace =
        !collection ||
        currentSessionName !== null ||
        analyzeSessionTabs.getSnapshot().activeTabId !== null;
      applyTabRouteAction(action, hasWorkspace, (sessionId) => {
        api.setActiveSessionId(sessionId);
      });
      correction = true;
    }

    // If a default route (`/` or `/workspace`) resolved to `"none"` while a
    // remote tab was active, keep the active remote tab's title and URL untouched.
    if (remoteBackends.getSnapshot().activeRemoteId !== null) {
      const activeRemote = remoteBackends.getSnapshot().connections.find(
        (conn) => conn.id === remoteBackends.getSnapshot().activeRemoteId,
      );
      if (activeRemote) {
        document.title = `${activeRemote.label} · Remote | ${APP_TITLE}`;
      }
      return;
    }

    // Read the stores, which the request above may just have changed.
    const { activePort, openPorts } = instanceTabs.getSnapshot();
    const { activeTabId: activeAnalyzeTabId } = analyzeSessionTabs.getSnapshot();
    const byPort = instances ? new Map(instances.map((instance) => [instance.port, instance])) : null;
    const apiSessionId = api.getActiveSessionId();
    const resolvedActiveSession = apiSessionId
      ? liveSessions.find((entry) => entry.session_id === apiSessionId) ?? null
      : null;
    const effectiveActiveSessionId =
      resolvedActiveSession?.session_id ?? activeSession?.session_id ?? null;
    const effectiveSessionName = resolvedActiveSession
      ? resolvedActiveSession.name
      : currentSessionName;
    const route = activeTabRoute({
      homeOpen: homeView.isOpen(),
      homeSection: homeView.getSection(),
      homeDocPage: homeView.getDocPage(),
      activePort,
      activeAnalyzeTabId,
      activeSessionId: effectiveActiveSessionId,
      localSessionCount: liveSessions.length,
      localSessions: liveSessions,
      currentSessionName: effectiveSessionName,
      instances: byPort,
      previewId: sessionPreviewSelection.getSnapshot(),
    });
    document.title =
      route.kind === "home"
        ? formatHomeDocumentTitle(route.section, APP_TITLE)
        : `${
            activePort !== null
              ? instanceTabLabel(byPort?.get(activePort))
              : route.kind === "analyze"
                ? analyzeSessionTabs.getTab(route.id)?.title || "Analyze Studio"
                : route.kind === "preview"
                  ? collection?.sessions.find((entry) => entry.session_id === route.id)?.name || "Model preview"
                  : effectiveSessionName || "Untitled simulation"
          } | ${APP_TITLE}`;

    const currentHref = `${window.location.pathname}${window.location.search}`;
    const shown = bindShownTabRouteSessionId(locationRoute(), {
      currentHref,
      lastShownHref: lastShownLocalSessionRef.current?.href ?? null,
      lastActiveSessionId: lastShownLocalSessionRef.current?.sessionId ?? null,
      liveSessions,
    });
    const closedPreview = sessionPreviewSelection.takeClosed();
    const closedAnalyzeTab = analyzeSessionTabs.takeClosed();
    // Until discovery names an instance's session, keep the address that
    // already points at its tab.
    if (route.kind === "instance" && byPort === null && tabRouteKey(shown) === tabRouteKey(route)) {
      return;
    }
    const href = tabRouteHref(route, window.location.search);
    const nextLocalSessionRecord =
      route.kind === "session" && route.port === null && route.sessionId
        ? { href, sessionId: route.sessionId }
        : null;
    const replacedSession =
      shown.kind === "session" &&
      shown.port === null &&
      route.kind === "session" &&
      route.port === null &&
      Boolean(route.sessionId) &&
      consumePendingTabSessionReplacement(shown.sessionId ?? null, route.sessionId!);
    if (href === currentHref) {
      lastShownLocalSessionRef.current = nextLocalSessionRecord;
      return;
    }
    if (
      !correction &&
      tabRouteChangePushes(
        shown,
        route,
        openPorts,
        closedPreview,
        closedAnalyzeTab,
        replacedSession,
      )
    ) {
      window.history.pushState(null, "", href);
    } else {
      window.history.replaceState(null, "", href);
    }
    lastShownLocalSessionRef.current = nextLocalSessionRecord;
    notifyTabRouteAddressChanged();
  }, [
    activeSession?.session_id,
    activeSessionId,
    analyzeTabs.activeTabId,
    analyzeTabs.tabs,
    api,
    collection,
    currentSessionName,
    homeSnapshot.docPage,
    homeSnapshot.open,
    homeSnapshot.section,
    instances,
    liveSessions,
    previewId,
    remoteState.activeRemoteId,
    remoteState.connections,
    requested,
    tabs.activePort,
    tabs.openPorts,
  ]);

  return null;
}
