"use client";

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";

import type { DiscoveredInstance } from "../api/apiTypes";
import { useKernel } from "../KernelContext";
import { remoteBackends, useRemoteBackends } from "../remote/remoteBackends";
import { notifyTabRouteAddressChanged } from "./tabRouteAddressStore";
import { useInstanceDiscovery } from "../resources/instanceDiscoveryResources";
import { useActiveSessionId, useSessionCollection } from "../resources/useSessionCollection";
import { offerAnalyzeTab, requestAnalyzeTab } from "./analyzeTabTransfer";
import { workspaceViewGeneration } from "./localViewGeneration";
import { analyzeSessionTabs, useAnalyzeSessionTabs } from "./analyzeSessionTabs";
import { homeView, useHomeViewSnapshot } from "./homeView";
import { getBottomDockExpanded, setBottomDockExpanded, useBottomDockExpanded } from "./bottomDockPreference";
import { historyPosition, historyReturnDelta, pendingNavigationBlocked } from "./workspaceHistory";
import { workspaceNavigation } from "./workspaceNavigation";
import { readWorkspaceLocation } from "./workspaceLocation";
import { instanceTabLabel } from "./instanceTabModel";
import { sessionPreviewSelection, useSessionPreviewSelection } from "./sessionPreviewSelection";
import { instanceTabs, isEmbeddedInstanceTab, useInstanceTabs } from "./instanceTabs";
import {
  activeTabRoute,
  bindShownTabRouteSessionId,
  consumePendingTabSessionReplacement,
  formatHomeDocumentTitle,
  parseTabRoute,
  sessionSlug,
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
      homeView.setSection(targetSection, action.page ?? null);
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
  const kernel = useKernel();
  const { api, layout, selection } = kernel;
  const nav = workspaceNavigation(kernel);
  const navigation = useSyncExternalStore(nav.subscribe, nav.getSnapshot, nav.getSnapshot);
  const expanded = useBottomDockExpanded();
  const layoutState = useSyncExternalStore(
    useCallback((listener) => layout?.subscribe(listener) ?? (() => undefined), [layout]),
    () => layout?.get(), () => undefined,
  );
  const selected = useSyncExternalStore(
    useCallback((listener) => {
      let node = selection?.get().nodeId;
      return selection?.subscribe((next) => {
        if (next.nodeId !== node) {
          node = next.nodeId;
          nav.selectionChanged();
        }
        listener();
      }) ?? (() => undefined);
    }, [nav, selection]),
    () => selection?.get(), () => undefined,
  );
  const restoring = useRef<{ sessionId: string; nodeId: string | null } | null>(null);
  const position = useRef<number | null>(null);
  const lastCorrection = useRef(0);
  const acceptedHref = useRef("");
  const returning = useRef(false);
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
    const onPopState = () => {
      const current = window.location.pathname + window.location.search;
      const incoming = historyPosition(window.history.state);
      if (returning.current && incoming === position.current) {
        returning.current = false;
        return;
      }
      // The exact view covered by Home, a preview or a peer is still mounted.
      // Reopening a different URL in that session must still pass the guard.
      if (current !== acceptedHref.current && current !== lastShownLocalSessionRef.current?.href &&
          pendingNavigationBlocked(kernel)) {
        const delta = historyReturnDelta(position.current ?? 0, incoming);
        if (delta && !returning.current) {
          returning.current = true;
          window.history.go(delta);
        } else if (!returning.current && acceptedHref.current) {
          window.history.replaceState({ fullmagPosition: position.current }, "", acceptedHref.current);
        }
        return;
      }
      returning.current = false;
      position.current = incoming;
      setRequested(locationRoute());
    };
    window.addEventListener("popstate", onPopState);
    return () => window.removeEventListener("popstate", onPopState);
  }, [kernel]);

  const availableIds = analyzeTabs.tabs.map((tab) => tab.id).join(",");
  const instance = discovery.data?.self_api_instance_id ?? null;
  const local = remoteState.activeRemoteId === null;
  useEffect(() => {
    if (!local || !availableIds || isEmbeddedInstanceTab()) return;
    const scope = { base: api.getBaseUrl(), pin: api.getExpectedApiInstance(), instance };
    const close = availableIds.split(",").map((id) =>
      offerAnalyzeTab(id, scope, () => analyzeSessionTabs.getTab(id)),
    );
    return () => close.forEach((stop) => stop());
  }, [api, availableIds, instance, local]);

  const lookup = useRef<{
    request: TabRoute;
    generation: number;
    home: ReturnType<typeof homeView.getSnapshot>;
  } | null>(null);
  useEffect(() => {
    if (!local || isEmbeddedInstanceTab() || requested?.kind !== "analyze" ||
        handled.current === requested || analyzeSessionTabs.getTab(requested.id)) return;
    const abort = new AbortController();
    const scope = { base: api.getBaseUrl(), pin: api.getExpectedApiInstance(), instance };
    if (lookup.current?.request !== requested) {
      lookup.current = { request: requested, generation: workspaceViewGeneration.current(), home: homeView.getSnapshot() };
    }
    const { generation, home } = lookup.current;
    void requestAnalyzeTab(requested.id, scope, abort.signal).then((tab) => {
      if (abort.signal.aborted || handled.current === requested) return;
      const current = locationRoute();
      if (current.kind !== "analyze" || current.id !== requested.id) return;
      // Do not reopen an old target after the user chose another workspace.
      if (generation !== workspaceViewGeneration.current() || home !== homeView.getSnapshot()) {
        setRequested(null);
        return;
      }
      const id = analyzeSessionTabs.getTab(requested.id)?.id ?? (tab && analyzeSessionTabs.importCopy(tab));
      setRequested(id ? { kind: "analyze", id } : { kind: "home" });
    });
    return () => abort.abort();
  }, [api, instance, local, requested]);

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
    if (isEmbeddedInstanceTab() || returning.current) return;
    const hasPendingRequest = requested !== null && handled.current !== requested;
    if (remoteState.activeRemoteId !== null && !hasPendingRequest) {
      lastShownLocalSessionRef.current = null;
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
    // Independent Analyze tabs and Home remain usable during a session outage.
    const offlineAnalyze = hasPendingRequest ? requested?.kind === "analyze" : analyzeTabs.activeTabId !== null;
    if (!collection && !offlineAnalyze) {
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
    const currentHref = window.location.pathname + window.location.search;
    let correction = false;
    if (hasPendingRequest && requested !== null) {
      const previewIds = new Set(
        (collection?.sessions ?? [])
          .filter((entry) => entry.status === "preview")
          .map((entry) => entry.session_id),
      );
      const analyzeTabIds = new Set(analyzeSessionTabs.getSnapshot().tabs.map((tab) => tab.id));
      // Only the asynchronous lookup above decides whether a missing local copy is stale.
      if (local && requested.kind === "analyze" && !analyzeTabIds.has(requested.id)) return;
      const action = resolveTabRoute(requested, {
        analyzeTabIds,
        pagePort: Number(window.location.port || (window.location.protocol === "https:" ? 443 : 80)),
        currentSessionName,
        instances,
        localSessions: liveSessions,
        previewIds,
      });
      if (action === "wait") return;
      const pending = nav.getSnapshot().restore;
      if (pending) nav.cancelRestore(pending.id);
      restoring.current = null;
      handled.current = requested;
      const hasWorkspace =
        !collection ||
        currentSessionName !== null ||
        analyzeSessionTabs.getSnapshot().activeTabId !== null;
      applyTabRouteAction(action, hasWorkspace, (sessionId) => {
        api.setActiveSessionId(sessionId);
      });
      if (action.kind === "session" && requested.kind === "session" && layout && selection &&
          currentHref !== lastShownLocalSessionRef.current?.href &&
          (action.sessionId || activeSession?.session_id)) {
        const target = requested.workspace ?? readWorkspaceLocation("", "");
        const sessionId = action.sessionId ?? activeSession!.session_id;
        lastShownLocalSessionRef.current = null;
        restoring.current = { sessionId, nodeId: target.nodeId };
        nav.restore(sessionId, target);
        layout.replace({ ...layout.get(), ...target.layout });
        setBottomDockExpanded(!target.collapsed, { persist: false });
        return;
      }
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
    const pending = nav.getSnapshot().restore;
    const shownId = pending?.sessionId ?? restoring.current?.sessionId ?? lastShownLocalSessionRef.current?.sessionId;
    const localOrHome = activePort === null && activeAnalyzeTabId === null && sessionPreviewSelection.getSnapshot() === null;
    if (!hasPendingRequest && collection && localOrHome && shownId) {
      if (!homeView.isOpen() && apiSessionId && apiSessionId !== shownId && !resolvedActiveSession) {
        // A newly created or replaced session may be pinned before the list refresh.
        // Keep the old URL until we can address the new ID.
        if (pending) nav.cancelRestore(pending.id);
        restoring.current = null;
        return;
      }
      if ((!apiSessionId || apiSessionId === shownId) &&
          !liveSessions.some((entry) => entry.session_id === shownId)) {
        // A peer closed the addressed session. Explorer may already be unmounted.
        if (!homeView.isOpen()) homeView.open("home");
        homeView.keepOpenAfterSessionClose(liveSessions.map((entry) => entry.session_id));
        if (apiSessionId) api.setActiveSessionId(null);
        correction = true;
      }
    }
    const effectiveActiveSessionId =
      resolvedActiveSession?.session_id ?? activeSession?.session_id ?? null;
    const effectiveSessionName = resolvedActiveSession
      ? resolvedActiveSession.name
      : currentSessionName;
    const tab = activeTabRoute({
      homeOpen: homeView.isOpen(),
      homeSection: homeView.getSection(),
      homePage: homeView.getSnapshot().page,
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
    if (pending) {
      if (tab.kind === "session" && tab.port === null &&
          (apiSessionId ?? tab.sessionId) === pending.sessionId) return;
      nav.cancelRestore(pending.id);
      restoring.current = null;
    }
    if (restoring.current) {
      if (nav.getSnapshot().restoreId !== 0 && restoring.current.nodeId !== selection?.get().nodeId) {
        nav.selectionChanged();
      }
      restoring.current = null;
      correction = true;
    }
    let route = tab;
    if (tab.kind === "session" && tab.port === null && tab.sessionId && layout && selection) {
      const state = nav.getSnapshot();
      const current = selection.get();
      route = {
        ...tab, slug: sessionSlug(effectiveSessionName ?? tab.slug),
        workspace: {
          layout: layout.get(), nodeId: current.nodeId, selected: current.selectedObjectIds ?? [],
          explorer: state.explorer, inspector: state.inspector, panels: state.panels,
          ribbonBaseFor: state.ribbonBaseFor,
          collapsed: !getBottomDockExpanded(),
        },
      };
    }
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
        : activeAnalyzeTabId === null && lastShownLocalSessionRef.current?.sessionId === effectiveActiveSessionId
          ? lastShownLocalSessionRef.current
          : null;
    const replacedSession =
      shown.kind === "session" &&
      shown.port === null &&
      route.kind === "session" &&
      route.port === null &&
      Boolean(route.sessionId) &&
      consumePendingTabSessionReplacement(shown.sessionId ?? null, route.sessionId!);
    const history = window.history;
    const indexed = typeof history.go === "function";
    const stored = historyPosition(history.state);
    // Lazy inspectors can reject a tab after Explorer finishes. Correct the
    // current entry without discarding the user's Forward stack.
    const correctionId = nav.getSnapshot().correctionId;
    if (lastCorrection.current !== correctionId) {
      correction = true;
      lastCorrection.current = correctionId;
    }
    position.current ??= stored ?? 0;
    acceptedHref.current = href;
    if (href === currentHref && (!indexed || stored !== null)) {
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
      position.current += 1;
      window.history.pushState(indexed ? { fullmagPosition: position.current } : null, "", href + (window.location.hash ?? ""));
    } else {
      window.history.replaceState(indexed ? { ...history.state, fullmagPosition: position.current } : null, "", href + (window.location.hash ?? ""));
    }
    lastShownLocalSessionRef.current = nextLocalSessionRecord;
    notifyTabRouteAddressChanged();
  }, [
    activeSession,
    activeSessionId,
    analyzeTabs.activeTabId,
    analyzeTabs.tabs,
    api,
    collection,
    currentSessionName,
    homeSnapshot.docPage,
    homeSnapshot.page,
    kernel,
    layout,
    layoutState,
    nav,
    navigation,
    expanded,
    selected,
    selection,
    homeSnapshot.open,
    homeSnapshot.section,
    instances,
    liveSessions,
    previewId,
    remoteState.activeRemoteId,
    remoteState.connections,
    requested,
    local,
    tabs.activePort,
    tabs.openPorts,
  ]);

  return null;
}
