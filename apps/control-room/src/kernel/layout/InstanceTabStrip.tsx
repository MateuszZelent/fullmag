"use client";

import { useEffect, useRef } from "react";
import { ChartSpline, ChevronDown, ExternalLink, Globe, House, Laptop, Plus, X } from "lucide-react";

import { Button } from "@/shared/ui/Button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/shared/ui/DropdownMenu";
import { Tabs, TabsList, TabsTrigger } from "@/shared/ui/Tabs";

import { useKernel } from "../KernelContext";
import { createCommandContext } from "../commands/commandContext";
import type { SessionSummaryResource } from "../api/apiTypes";
import { remoteBackends, useRemoteBackends } from "../remote/remoteBackends";
import { useInstanceDiscovery } from "../resources/instanceDiscoveryResources";
import { useProjectDocumentSnapshot } from "../persistence/ProjectDocumentStatus";
import { useActiveSessionId, useSessionCollection } from "../resources/useSessionCollection";
import {
  analyzeSessionTabs,
  useAnalyzeSessionTabs,
} from "./analyzeSessionTabs";
import { useSessionTabAddress } from "./useSessionTabAddress";
import { pendingNavigationBlocked, sessionSwitchBlocked } from "./workspaceHistory";
import { homeView, useHomeViewOpen } from "./homeView";
import { workspaceViewGeneration } from "./localViewGeneration";
import { instanceTabLabel, sessionTone } from "./instanceTabModel";
import {
  instanceOrigin,
  instanceTabs,
  isPeerInstancePort,
  useInstanceTabs,
  usePageLocation,
} from "./instanceTabs";
import {
  sessionPreviewSelection,
  useSessionPreviewSelection,
} from "./sessionPreviewSelection";
import { DesktopWindowFrame } from "./DesktopWindowFrame";
import { requestNewProblemDialog } from "./NewProblemDialog";
import { WorkspaceFullscreenButton } from "./WorkspaceFullscreenButton";
import { useWorkspaceFullscreen } from "./workspaceFullscreenPreference";

const HOME_TAB = "home";
const SESSION_TAB_PREFIX = "session:";
const ANALYZE_TAB_PREFIX = "analyze:";
const INSTANCE_TAB_PREFIX = "instance:";
const PREVIEW_TAB_PREFIX = "preview:";
const REMOTE_TAB_PREFIX = "remote:";

function LocalWindowAction({
  activePort,
  allowFullscreen,
}: {
  readonly activePort: number | null;
  readonly allowFullscreen: boolean;
}) {
  const workspaceFullscreen = useWorkspaceFullscreen();
  const location = usePageLocation();
  if (activePort !== null && location !== null && isPeerInstancePort(activePort, location)) {
    // Older instances can refuse to be framed and still open in their own window.
    return (
      <a
        className="fm-instance-tabs__popout"
        href={`${instanceOrigin(activePort, location)}/workspace`}
        rel="noreferrer"
        target="_blank"
      >
        <ExternalLink aria-hidden="true" size={12} />
        Open in window
      </a>
    );
  }
  return workspaceFullscreen && allowFullscreen ? <WorkspaceFullscreenButton variant="strip" /> : null;
}

function findLocalSession(
  liveSessions: readonly SessionSummaryResource[],
  activeSessionId: string | null,
): SessionSummaryResource | null {
  return (
    (activeSessionId ? liveSessions.find((entry) => entry.session_id === activeSessionId) : null) ??
    liveSessions.find((entry) => entry.current) ??
    liveSessions[0] ??
    null
  );
}

function activeTabValue(tab: {
  remoteId: string | null;
  port: number | null;
  previewId: string | null;
  homeOpen: boolean;
  analyzeId: string | null;
  sessionId: string | undefined;
  awaitingSession: boolean;
}): string {
  if (tab.remoteId !== null) return `${REMOTE_TAB_PREFIX}${tab.remoteId}`;
  if (tab.port !== null) return `${INSTANCE_TAB_PREFIX}${tab.port}`;
  if (tab.previewId) return `${PREVIEW_TAB_PREFIX}${tab.previewId}`;
  if (tab.homeOpen) return HOME_TAB;
  if (tab.analyzeId !== null) return `${ANALYZE_TAB_PREFIX}${tab.analyzeId}`;
  if (tab.sessionId !== undefined) return `${SESSION_TAB_PREFIX}${tab.sessionId}`;
  return tab.awaitingSession ? "" : HOME_TAB;
}

function focusAdjacentTabAfterClose(element: HTMLElement): void {
  const item = element.closest(".fm-instance-tabs__item");
  const next =
    item?.nextElementSibling?.querySelector<HTMLButtonElement>('[role="tab"]') ??
    item?.previousElementSibling?.querySelector<HTMLButtonElement>('[role="tab"]') ??
    element
      .closest(".fm-instance-tabs")
      ?.querySelector<HTMLButtonElement>('[data-tab-kind="home"]');
  const frame = element.closest(".fm-workspace-frame");
  requestAnimationFrame(() => {
    if (next?.getClientRects().length) {
      next.focus();
      return;
    }
    // Closing the last peer folds the single Home tab into the header.
    const controls = frame?.querySelectorAll<HTMLButtonElement>(
      '.fm-header-shell[data-home-header] :is([data-start-nav], .fm-header__compact-menu > button)',
    );
    for (const control of controls ?? []) {
      if (!control.disabled && control.getClientRects().length) {
        control.focus();
        return;
      }
    }
  });
}

function closeInstanceTab(port: number, element: HTMLElement): void {
  focusAdjacentTabAfterClose(element);
  instanceTabs.close(port);
}

function closeAnalyzeTab(tabId: string, element: HTMLElement): void {
  focusAdjacentTabAfterClose(element);
  analyzeSessionTabs.close(tabId);
}

function closeRemoteTab(remoteId: string, element: HTMLElement): void {
  focusAdjacentTabAfterClose(element);
  remoteBackends.remove(remoteId);
}

/**
 * Home, all live sessions on this backend, independent Analyze Studio session
 * tabs, remote API backend tabs (iframe-free, teal-accented), and peer local
 * Fullmag instances (ADR 0069). Switching local session tabs or remote tabs
 * cleanly unmounts inactive WebGL/WS streams.
 */
export function InstanceTabStrip() {
  const kernel = useKernel();
  const sessions = useSessionCollection();
  const project = useProjectDocumentSnapshot();
  const projectDirty = project.state === "ready" && project.resource.dirty;
  const activeSessionId = useActiveSessionId();
  const tabs = useInstanceTabs();
  const remote = useRemoteBackends();
  const analyzeTabs = useAnalyzeSessionTabs();
  const homeOpen = useHomeViewOpen();
  const sessionTabAddress = useSessionTabAddress();
  const liveSessions =
    sessions.resource.data?.sessions.filter((entry) => entry.status !== "preview") ?? [];
  const activeLocalSession = findLocalSession(liveSessions, activeSessionId);
  const previewId = useSessionPreviewSelection();
  const previews =
    sessions.resource.data?.sessions.filter(
      (entry) => entry.status === "preview",
    ) ?? [];
  // Instance status refreshes while it is on screen: Home (always shown
  // without a session) or any open instance tab. An idle workspace with no
  // instance tabs issues no discovery requests.
  const discovery = useInstanceDiscovery({
    live: homeOpen || liveSessions.length === 0 || tabs.openPorts.length > 0,
  });
  const instances = new Map(
    (discovery.data?.instances ?? []).filter((instance) => !instance.is_self).map((instance) => [instance.port, instance]),
  );
  const discoveryKnown = discovery.data !== null || discovery.status === "error";

  const awaitingSession =
    !homeOpen &&
    analyzeTabs.activeTabId === null &&
    sessionTabAddress !== false &&
    sessions.state !== "no-session";
  const value = activeTabValue({
    remoteId: remote.activeRemoteId,
    port: tabs.activePort,
    previewId,
    homeOpen,
    analyzeId: analyzeTabs.activeTabId,
    sessionId: activeLocalSession?.session_id,
    awaitingSession,
  });

  const listRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const activeTab = listRef.current?.querySelector<HTMLElement>(
      '[role="tab"][data-state="active"]',
    );
    activeTab?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [value]);

  const selectTab = (next: string) => {
    if (next !== value) {
      if (next.startsWith(SESSION_TAB_PREFIX)) {
        const mountedSessionId = analyzeTabs.activeTabId ? null : activeSessionId ?? activeLocalSession?.session_id;
        if (sessionSwitchBlocked(kernel, mountedSessionId, next.slice(SESSION_TAB_PREFIX.length))) return;
      }
      if ((next.startsWith(REMOTE_TAB_PREFIX) || next.startsWith(ANALYZE_TAB_PREFIX)) &&
          pendingNavigationBlocked(kernel)) return;
    }
    const remoteId = next.startsWith(REMOTE_TAB_PREFIX) ? next.slice(REMOTE_TAB_PREFIX.length) : null;
    if (
      remoteId !== null &&
      !remoteBackends.getSnapshot().connections.some((connection) => connection.id === remoteId)
    ) {
      return;
    }
    if (next !== value) {
      workspaceViewGeneration.bump();
    }
    if (remoteId !== null) {
      sessionPreviewSelection.select(null);
      instanceTabs.activate(null);
      homeView.close();
      remoteBackends.activate(remoteId);
      return;
    }
    remoteBackends.activate(null);
    if (next.startsWith(PREVIEW_TAB_PREFIX)) {
      sessionPreviewSelection.select(next.slice(PREVIEW_TAB_PREFIX.length));
      return;
    }
    sessionPreviewSelection.select(null);
    if (next === HOME_TAB) {
      instanceTabs.activate(null);
      homeView.open();
    } else if (next.startsWith(SESSION_TAB_PREFIX)) {
      const targetSessionId = next.slice(SESSION_TAB_PREFIX.length);
      instanceTabs.activate(null);
      analyzeSessionTabs.deactivate();
      if (typeof kernel.api.setActiveSessionId === "function") {
        kernel.api.setActiveSessionId(targetSessionId);
      }
      homeView.close();
    } else if (next.startsWith(ANALYZE_TAB_PREFIX)) {
      analyzeSessionTabs.activate(next.slice(ANALYZE_TAB_PREFIX.length));
    } else if (next.startsWith(INSTANCE_TAB_PREFIX)) {
      instanceTabs.activate(Number(next.slice(INSTANCE_TAB_PREFIX.length)));
    }
  };

  const openNewLocalSession = () => {
    const wasRemote = remoteBackends.getSnapshot().activeRemoteId !== null;
    if (wasRemote || tabs.activePort !== null || previewId !== null) {
      workspaceViewGeneration.bump();
    }
    remoteBackends.activate(null);
    instanceTabs.activate(null);
    sessionPreviewSelection.select(null);
    if (wasRemote) {
      // Local AppMenuBar remounts on the next render after leaving a remote tab,
      // so queue directly for mount consumption instead of firing an ephemeral bus event.
      requestNewProblemDialog();
      return;
    }
    const ctx = createCommandContext("menu", kernel, {
      sourceDetail: "instance-tab-strip",
    });
    if (kernel.commands.get("workspace.new-problem")) {
      void kernel.commands.execute("workspace.new-problem", ctx);
    } else {
      requestNewProblemDialog();
    }
  };

  return (
    <nav
      aria-label="Sessions"
      className="fm-instance-tabs"
      data-instance-tabs=""
    >
      <Tabs onValueChange={selectTab} value={value}>
        <TabsList aria-label="Open sessions" className="fm-instance-tabs__list" ref={listRef}>
          <TabsTrigger
            className="fm-instance-tabs__tab"
            data-tab-kind="home"
            onClick={() => {
              if (value === HOME_TAB && homeView.getSection() !== "home") {
                workspaceViewGeneration.bump();
                homeView.setSection("home");
              }
            }}
            value={HOME_TAB}
          >
            <House aria-hidden="true" size={13} />
            Home
          </TabsTrigger>
          {liveSessions.map((entry) => {
            const entryDirty =
              projectDirty && activeLocalSession?.session_id === entry.session_id;
            return (
              <TabsTrigger
                className="fm-instance-tabs__tab"
                data-session-id={entry.session_id}
                data-tab-kind="session"
                key={entry.session_id}
                title={`${entry.name || "Untitled simulation"} — ${entry.status}${entryDirty ? " · unsaved project changes" : ""}`}
                value={`${SESSION_TAB_PREFIX}${entry.session_id}`}
              >
                <span
                  aria-hidden="true"
                  className="fm-instance-tabs__dot"
                  data-tone={sessionTone(entry.status)}
                />
                <span className="fm-instance-tabs__name">
                  {entry.name || "Untitled simulation"}
                </span>
                {entryDirty ? (
                  <span
                    aria-label="Unsaved changes"
                    className="fm-instance-tabs__dirty"
                    title="Unsaved project changes"
                  />
                ) : null}
              </TabsTrigger>
            );
          })}
          {analyzeTabs.tabs.map((tab) => (
            <div className="fm-instance-tabs__item" key={tab.id}>
              <TabsTrigger
                className="fm-instance-tabs__tab"
                data-analyze-tab-id={tab.id}
                data-tab-kind="analyze"
                onKeyDown={(event) => {
                  if (event.key !== "Delete") return;
                  event.preventDefault();
                  event.stopPropagation();
                  closeAnalyzeTab(tab.id, event.currentTarget);
                }}
                title={`${tab.title} — Analyze Studio`}
                value={`${ANALYZE_TAB_PREFIX}${tab.id}`}
              >
                <ChartSpline
                  aria-hidden="true"
                  className="fm-instance-tabs__analyze-icon"
                  size={13}
                />
                <span className="fm-instance-tabs__name">{tab.title}</span>
              </TabsTrigger>
              <Button
                aria-label={`Close Analyze tab ${tab.title}`}
                className="fm-instance-tabs__close"
                onClick={(event) => closeAnalyzeTab(tab.id, event.currentTarget)}
                size="icon"
                type="button"
                variant="ghost"
              >
                <X aria-hidden="true" size={12} />
              </Button>
            </div>
          ))}
          {previews.map(({ session_id: id, name }) => (
            <TabsTrigger
              aria-controls="fm-session-preview"
              className="fm-instance-tabs__tab"
              data-tab-kind="preview"
              id={`fm-tab-${id}`}
              key={id}
              title={`${name} · Model preview`}
              value={`${PREVIEW_TAB_PREFIX}${id}`}
            >
              <span className="fm-instance-tabs__name">{name}</span>
            </TabsTrigger>
          ))}
          {tabs.openPorts.map((port) => {
            const instance = instances.get(port);
            const session = instance?.sessions.find((entry) => entry.current);
            const unavailable = discoveryKnown && !instance;
            const label = instanceTabLabel(instance);
            return (
              <div className="fm-instance-tabs__item" key={port}>
                <TabsTrigger
                  className="fm-instance-tabs__tab"
                  data-instance-port={port}
                  onKeyDown={(event) => {
                    if (event.key !== "Delete") return;
                    event.preventDefault();
                    event.stopPropagation();
                    closeInstanceTab(port, event.currentTarget);
                  }}
                  data-tab-kind="instance"
                  data-unavailable={unavailable || undefined}
                  title={`${label} — port ${port}${session ? ` — ${session.status}` : ""}`}
                  value={`${INSTANCE_TAB_PREFIX}${port}`}
                >
                  <span
                    aria-hidden="true"
                    className="fm-instance-tabs__dot"
                    data-tone={
                      unavailable ? "failed" : sessionTone(session?.status)
                    }
                  />
                  <span className="fm-instance-tabs__name">{label}</span>
                  <span className="fm-instance-tabs__port">:{port}</span>
                </TabsTrigger>
                <Button
                  aria-label={`Close tab ${label} (port ${port})`}
                  className="fm-instance-tabs__close"
                  onClick={(event) => closeInstanceTab(port, event.currentTarget)}
                  size="icon"
                  type="button"
                  variant="ghost"
                >
                  <X aria-hidden="true" size={12} />
                </Button>
              </div>
            );
          })}
          {remote.connections.map((conn) => (
            <div
              className="fm-instance-tabs__item fm-instance-tabs__item--remote"
              data-remote-tab="true"
              data-tab-kind="remote"
              key={conn.id}
            >
              <TabsTrigger
                className="fm-instance-tabs__tab fm-instance-tabs__tab--remote"
                data-remote-id={conn.id}
                data-tab-kind="remote"
                onKeyDown={(event) => {
                  if (event.key !== "Delete") return;
                  event.preventDefault();
                  event.stopPropagation();
                  closeRemoteTab(conn.id, event.currentTarget);
                }}
                title={`${conn.label} — ${conn.baseUrl} (${conn.kind === "microlab" ? "MicroLab" : "Direct"} remote API)`}
                value={`${REMOTE_TAB_PREFIX}${conn.id}`}
              >
                <Globe aria-hidden="true" className="fm-instance-tabs__remote-icon" size={13} />
                <span className="fm-instance-tabs__name">{conn.label}</span>
                <span className="fm-instance-tabs__remote-badge">
                  {conn.kind === "microlab" ? "MicroLab" : "Remote"}
                </span>
              </TabsTrigger>
              <Button
                aria-label={`Disconnect remote tab ${conn.label}`}
                className="fm-instance-tabs__close"
                onClick={(event) => closeRemoteTab(conn.id, event.currentTarget)}
                size="icon"
                type="button"
                variant="ghost"
              >
                <X aria-hidden="true" size={12} />
              </Button>
            </div>
          ))}
        </TabsList>
      </Tabs>
      <DesktopWindowFrame>
        <div className="fm-instance-tabs__actions">
          {analyzeTabs.tabs.length > 0 ? (
            <Button
              aria-label="New Analyze Studio tab"
              className="fm-instance-tabs__new-analyze"
              data-new-analyze-tab="true"
              onClick={() => {
                if (!pendingNavigationBlocked(kernel)) analyzeSessionTabs.openNew({ mode: "empty-session" });
              }}
              size="icon"
              title="New Analyze Studio tab"
              type="button"
              variant="ghost"
            >
              <Plus aria-hidden="true" size={13} />
            </Button>
          ) : null}
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button
                aria-label="New session"
                className="fm-instance-tabs__new-session"
                data-action="new-session"
                size="sm"
                title="Start a new local or remote session"
                type="button"
                variant="ghost"
              >
                <Plus aria-hidden="true" size={12} />
                <span>New session</span>
                <ChevronDown aria-hidden="true" className="fm-instance-tabs__new-session-caret" size={11} />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="fm-instance-tabs__new-session-menu">
              <DropdownMenuLabel>New session</DropdownMenuLabel>
              <DropdownMenuSeparator />
              <DropdownMenuItem
                data-action="new-local-session"
                onSelect={openNewLocalSession}
              >
                <Laptop aria-hidden="true" size={14} />
                <span className="fm-instance-tabs__menu-item-copy">
                  <span className="fm-instance-tabs__menu-item-title">Local simulation</span>
                  <span className="fm-instance-tabs__menu-item-hint">FDM or FEM workspace on this machine</span>
                </span>
              </DropdownMenuItem>
              <DropdownMenuItem
                data-action="connect-remote"
                onSelect={() => remoteBackends.openDialog()}
              >
                <Globe aria-hidden="true" size={14} />
                <span className="fm-instance-tabs__menu-item-copy">
                  <span className="fm-instance-tabs__menu-item-title">Remote session</span>
                  <span className="fm-instance-tabs__menu-item-hint">MicroLab or direct Fullmag server</span>
                </span>
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
          {remote.activeRemoteId === null && (tabs.activePort === null || instances.has(tabs.activePort)) ? (
            <LocalWindowAction activePort={tabs.activePort} allowFullscreen={!homeOpen && previewId === null} />
          ) : null}
        </div>
      </DesktopWindowFrame>
    </nav>
  );
}
