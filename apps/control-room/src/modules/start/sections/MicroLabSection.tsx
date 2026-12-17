"use client";

import {
  AlertTriangle,
  Check,
  CircuitBoard,
  Clock,
  Cpu,
  GitFork,
  History,
  Laptop,
  Layers,
  ListFilter,
  LogOut,
  Monitor,
  Pause,
  Play,
  Plus,
  RefreshCw,
  Server,
  Settings,
  ShieldCheck,
  WifiOff,
} from "lucide-react";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { flushSync } from "react-dom";

import type {
  MicroLabCreatePoolRequest,
  MicroLabPoolControlAction,
  MicroLabPoolDetail,
  MicroLabPoolSummary,
  MicroLabWorkspaceResource,
} from "@/kernel/api/apiTypes";
import { microLabModule, useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import { remoteBackends } from "@/kernel/remote/remoteBackends";
import type { MicroLabQueue, MicroLabQueueSnapshot } from "@/kernel/resources/microLabQueue";
import { isRunnerActive } from "@/kernel/api/microLabRunners";
import { useMicroLabRunners } from "@/kernel/resources/useMicroLabRunners";
import {
  useMicroLabWorkspace,
  type MicroLabClient,
  type MicroLabConnectionHealth,
  type MicroLabInspectTab,
  type MicroLabInspectTarget,
  type MicroLabOutageOrigin,
} from "@/kernel/resources/useMicroLabSession";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/shared/ui/AlertDialog";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/shared/ui/Sheet";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/shared/ui/Tabs";

import { MicroLabAuthCard } from "./MicroLabAuthCard";
import { MicroLabRunnerPanel } from "./MicroLabRunnerPanel";
import { activity, formatRelativeAge, type Workload } from "./microLabActivity";
import { MicroLabJobs, useCopyFolder } from "./MicroLabJobs";
import { MicroLabLaunchForm, type MicroLabLaunchDraft } from "./MicroLabLaunchForm";
import { MicroLabPoolLaunchForm } from "./MicroLabPoolLaunchForm";
import {
  MicroLabPoolMonitor,
  MicroLabPoolShardInspector,
  type MicroLabSelectedPoolShard,
} from "./MicroLabPoolMonitor";
import type { Mode } from "./microLabPreferences";
import { MicroLabWorkloadInspector } from "./MicroLabWorkloadInspector";

type LauncherSheetMode = Mode | "pool";

interface MicroLabProps {
  readonly client: MicroLabClient;
  readonly onSettings: () => void;
}

type HubTabId = "all" | "sessions" | "headless" | "runners" | "history";

function formatExpiryCountdown(expiresAtMs: number, fallbackLabel: string, nowMs = Date.now()): {
  readonly label: string;
  readonly urgent: boolean;
} {
  const remainingMs = expiresAtMs - nowMs;
  if (remainingMs <= 0) return { label: "Expired", urgent: true };
  const minutes = Math.floor(remainingMs / 60_000);
  if (minutes < 60) {
    return { label: `${Math.max(1, minutes)}m left`, urgent: minutes < 30 };
  }
  const hours = Math.floor(minutes / 60);
  if (hours < 24) {
    const remMin = minutes % 60;
    return {
      label: remMin > 0 ? `${hours}h ${remMin}m left` : `${hours}h left`,
      urgent: false,
    };
  }
  return { label: `Expires ${fallbackLabel}`, urgent: false };
}

export function MicroLabSection(props: MicroLabProps) {
  const enabled = useMicroLabEnabled();
  const [enablePending, setEnablePending] = useState(false);
  const [enableError, setEnableError] = useState<string | null>(null);

  async function enable() {
    setEnablePending(true);
    setEnableError(null);
    try {
      await microLabModule.setEnabledFromClient(true, props.client);
    } catch {
      setEnableError("MicroLab settings changed in another local Fullmag build. Refresh and try again.");
    } finally {
      setEnablePending(false);
    }
  }

  if (!enabled) {
    return (
      <section
        aria-labelledby="fm-ml-disabled-title"
        className="fm-ml-disabled-wrap"
      >
        <div className="fm-ml-disabled-card">
          <Badge variant="secondary">Integration off</Badge>
          <h1 className="fm-ml-disabled-card__title" id="fm-ml-disabled-title">
            MicroLab integration is turned off
          </h1>
          <p className="fm-ml-disabled-card__desc">
            Enable PCSS MicroLab to access interactive remote GPU sessions, headless Slurm sweeps, and SHA-256 verified local result syncing. Purely local Fullmag workflows remain unaffected.
          </p>
          <div className="fm-ml-disabled-card__actions">
            <Button
              disabled={enablePending}
              onClick={() => void enable()}
              type="button"
              variant="primary"
            >
              {enablePending ? "Enabling…" : "Enable MicroLab"}
            </Button>
            <Button onClick={props.onSettings} type="button" variant="ghost">
              <Settings aria-hidden="true" data-icon="inline-start" size={14} />
              Integration settings
            </Button>
          </div>
          {enableError && <p className="fm-ml-auth-form__error" role="alert">{enableError}</p>}
        </div>
      </section>
    );
  }

  if (!props.client?.available()) {
    return <MicroLabAuthCard client={props.client} />;
  }

  return <SignedInOrOnboarding {...props} />;
}

function SignedInOrOnboarding({ client, onSettings }: MicroLabProps) {
  const {
    account,
    pending,
    workspace,
    error,
    hostTokenSaved,
    paused,
    connectionHealth,
    outageOrigin,
    lastSyncedAtMs,
    nextRetryAtMs,
    inspectTarget,
    clearInspectTarget,
    pools,
    poolDetails,
    poolSubmitting,
    poolError,
    createPool,
    controlPool,
    refresh,
    reconnectNow,
    togglePaused,
    signOut,
    queue,
  } = useMicroLabWorkspace(client);

  if (!account || !queue) {
    return <MicroLabAuthCard client={client} />;
  }

  return (
    <ComputeHub
      account={account}
      client={client}
      clearInspectTarget={clearInspectTarget}
      connectionHealth={connectionHealth}
      controlPool={controlPool}
      createPool={createPool}
      error={error}
      hostTokenSaved={hostTokenSaved}
      inspectTarget={inspectTarget}
      key={account.user_id}
      lastSyncedAtMs={lastSyncedAtMs}
      nextRetryAtMs={nextRetryAtMs}
      onSettings={onSettings}
      outageOrigin={outageOrigin}
      paused={paused}
      pending={pending}
      poolDetails={poolDetails}
      poolError={poolError}
      poolSubmitting={poolSubmitting}
      pools={pools}
      queue={queue}
      reconnectNow={reconnectNow}
      refresh={refresh}
      signOut={signOut}
      togglePaused={togglePaused}
      workspace={workspace}
    />
  );
}

interface ComputeHubProps {
  readonly account: NonNullable<ReturnType<typeof useMicroLabWorkspace>["account"]>;
  readonly client: MicroLabClient;
  readonly pending: ReturnType<typeof useMicroLabWorkspace>["pending"];
  readonly workspace?: MicroLabWorkspaceResource;
  readonly error: string | null;
  readonly hostTokenSaved: boolean;
  readonly paused: boolean;
  readonly connectionHealth: MicroLabConnectionHealth;
  readonly outageOrigin: MicroLabOutageOrigin;
  readonly lastSyncedAtMs: number | null;
  readonly nextRetryAtMs: number | null;
  readonly inspectTarget: MicroLabInspectTarget | null;
  readonly clearInspectTarget: () => void;
  readonly pools: readonly MicroLabPoolSummary[];
  readonly poolDetails: Readonly<Record<string, MicroLabPoolDetail>>;
  readonly poolSubmitting: boolean;
  readonly poolError: string | null;
  readonly createPool: (req: MicroLabCreatePoolRequest) => Promise<MicroLabPoolDetail | null>;
  readonly controlPool: (
    poolId: string,
    action: MicroLabPoolControlAction,
  ) => Promise<MicroLabPoolDetail | null>;
  readonly refresh: () => Promise<void>;
  readonly reconnectNow: () => Promise<void>;
  readonly togglePaused: () => void;
  readonly signOut: () => Promise<void>;
  readonly onSettings: () => void;
  readonly queue: MicroLabQueue;
}

function ComputeHub({
  account,
  client,
  pending,
  workspace,
  error,
  hostTokenSaved,
  paused,
  connectionHealth,
  outageOrigin,
  lastSyncedAtMs,
  nextRetryAtMs,
  inspectTarget,
  clearInspectTarget,
  pools,
  poolDetails,
  poolSubmitting,
  poolError,
  createPool,
  controlPool,
  refresh,
  reconnectNow,
  togglePaused,
  signOut,
  onSettings,
  queue,
}: ComputeHubProps) {
  const runnerState = useMicroLabRunners(client, true, account.user_id);
  const queueSnapshot: MicroLabQueueSnapshot = useSyncExternalStore(
    queue.subscribe,
    queue.snapshot,
    queue.snapshot,
  );
  const { catalog, status, copying, waiting, transfers, activeConnections } = queueSnapshot;
  const runnerCatalogKey = `${catalog?.projects.map(project => project.id).join(",") ?? "loading"}:${catalog?.partitions?.join(",") ?? "loading"}`;
  const { all, active, history, summary } = activity(workspace, catalog);
  const { canCopy, pick } = useCopyFolder(queue);
  const openRunnerCount = runnerState.items.filter(isRunnerActive).length;

  const [activeTab, setActiveTab] = useState<HubTabId>(() =>
    typeof window !== "undefined" && window.location.hash.startsWith("#shared-runner?") ? "runners" : "all",
  );
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [selectedShard, setSelectedShard] = useState<MicroLabSelectedPoolShard | null>(null);
  const [inspectorTab, setInspectorTab] = useState<MicroLabInspectTab | undefined>(undefined);
  const [handledInspectSeq, setHandledInspectSeq] = useState(0);
  const [cancelTarget, setCancelTarget] = useState<Workload | null>(null);
  const [cancelPoolTarget, setCancelPoolTarget] = useState<MicroLabPoolSummary | null>(null);

  // Launch Sheet state
  const [launcherOpen, setLauncherOpen] = useState(false);
  const [launcherMode, setLauncherMode] = useState<LauncherSheetMode>("remote-controlled");
  const [launcherDraft, setLauncherDraft] = useState<MicroLabLaunchDraft | null>(null);
  const [launcherDirty, setLauncherDirty] = useState(false);
  const [launcherWaitingId, setLauncherWaitingId] = useState<number | null>(null);
  const [launchFormSeq, setLaunchFormSeq] = useState(0);

  // Live clock tick ONLY when degraded/stale or retry countdown is active
  const [nowMs, setNowMs] = useState(() => Date.now());
  useEffect(() => {
    if (connectionHealth !== "degraded" && !nextRetryAtMs) return;
    const id = window.setInterval(() => setNowMs(Date.now()), 1_000);
    return () => window.clearInterval(id);
  }, [connectionHealth, nextRetryAtMs]);

  // Observe container width so Inspector docks inline >= 1040px and opens in Sheet < 1040px
  const hubRef = useRef<HTMLDivElement>(null);
  const tabStageRef = useRef<HTMLDivElement>(null);
  const [isCompactHub, setIsCompactHub] = useState(false);
  useEffect(() => {
    const node = hubRef.current;
    if (!node || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver((entries) => {
      const width = entries[0]?.contentRect.width ?? 0;
      if (width > 0) {
        setIsCompactHub(width < 1040);
      }
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, []);

  // Respond to toastStore "Inspect exception" / "Inspect results" focus actions
  if (inspectTarget && inspectTarget.seq !== handledInspectSeq) {
    setHandledInspectSeq(inspectTarget.seq);
    const found = all.find((w) => w.key === inspectTarget.workloadKey);
    if (found) {
      if (found.isTerminal) {
        setActiveTab("history");
      }
      setSelectedKey(found.key);
      setInspectorTab(inspectTarget.tab);
    }
  }
  useEffect(() => {
    if (!inspectTarget) return;
    clearInspectTarget();
  }, [inspectTarget, clearInspectTarget]);

  const interactiveSessions = active.filter(
    (row) => row.kind === "Remote" || row.kind === "WebUI",
  );
  const headlessWorkloads = active.filter(
    (row) => row.kind === "Headless" || row.kind === "With UI",
  );
  const selectedWorkload = selectedKey
    ? (all.find((row) => row.key === selectedKey) ?? null)
    : null;

  const expiry = formatExpiryCountdown(account.expires_at_ms, account.expiryLabel, nowMs);
  const staleAge = formatRelativeAge(lastSyncedAtMs, nowMs);
  const retrySeconds =
    nextRetryAtMs != null ? Math.max(1, Math.ceil((nextRetryAtMs - nowMs) / 1_000)) : null;

  function handleTabChange(value: string) {
    const next = value as HubTabId;
    const el = tabStageRef.current as (HTMLDivElement & {
      startViewTransition?: (cb: () => void) => Pick<ViewTransition, "ready">;
    }) | null;
    const reducedMotion =
      typeof window !== "undefined" &&
      Boolean(window.matchMedia?.("(prefers-reduced-motion: reduce)").matches);
    if (el && typeof el.startViewTransition === "function" && !reducedMotion) {
      const transition = el.startViewTransition(() => {
        flushSync(() => {
          setActiveTab(next);
          if (next === "runners") {
            setSelectedKey(null);
            setSelectedShard(null);
          }
        });
      });
      // A newer transition can supersede this one before its first frame.
      void transition.ready.catch((error: unknown) => {
        if (!(error instanceof DOMException && error.name === "AbortError")) throw error;
      });
      return;
    }
    setActiveTab(next);
    if (next === "runners") {
      setSelectedKey(null);
      setSelectedShard(null);
    }
  }

  function openLauncher(mode: LauncherSheetMode, draft: MicroLabLaunchDraft | null = null) {
    setLauncherMode(mode);
    setLauncherDraft(draft);
    setLauncherWaitingId(null);
    setLauncherDirty(false);
    setLaunchFormSeq((n) => n + 1);
    setLauncherOpen(true);
    if (!catalog) {
      void queue.refresh();
    }
  }

  function handleCloneToLauncher(workload: Workload) {
    openLauncher(
      workload.kind === "Headless" ? "headless" : "remote-controlled",
      {
        name: workload.name,
        scriptPath: workload.scriptPath,
        projectId: workload.projectId,
        partition: workload.partition,
      },
    );
  }

  function handleOpenWorkload(workload: Workload) {
    if (workload.kind === "WebUI") {
      if (workload.phase === "Running" && workload.record && workload.slurm) {
        void queue.join({
          jobId: workload.id,
          slurmJobId: workload.slurm,
          name: workload.name,
        });
        return;
      }
      if (workload.accessUrl && typeof window !== "undefined") {
        window.open(workload.accessUrl, "_blank", "noopener,noreferrer");
      }
      return;
    }
    if (workload.kind === "Remote") {
      const activeConnId = activeConnections[workload.id];
      if (activeConnId) {
        remoteBackends.activate(activeConnId);
        return;
      }
      setLauncherWaitingId(workload.id);
      setLauncherOpen(true);
      if (!waiting.includes(workload.id)) {
        void queue.attach(workload.id, null);
      }
    }
  }

  function handleSelectWorkload(workload: Workload) {
    setSelectedShard(null);
    setInspectorTab(undefined);
    setSelectedKey((prev) => (prev === workload.key ? null : workload.key));
  }

  function handleSelectPoolShard(selection: MicroLabSelectedPoolShard | null) {
    if (selection) setSelectedKey(null);
    setSelectedShard(selection);
  }

  async function handleConfirmCancelPool() {
    const target = cancelPoolTarget;
    if (!target) return;
    setCancelPoolTarget(null);
    await controlPool(target.pool_id, "cancel");
  }

  async function handleConfirmCancel() {
    const target = cancelTarget;
    if (!target) return;
    setCancelTarget(null);
    if (target.sourceKind === "session") {
      await queue.cancelJob(target.id);
    } else {
      await queue.cancelTask(target.id);
    }
    void refresh();
  }

  const tabs: ReadonlyArray<{
    readonly id: HubTabId;
    readonly label: string;
    readonly icon: typeof ListFilter;
    readonly jobs: Workload[];
    readonly countLabel: string | number;
    readonly empty: string | null;
    readonly isHistory?: boolean;
  }> = [
    {
      id: "all",
      label: "All Workloads",
      icon: ListFilter,
      jobs: active,
      countLabel:
        active.length || (workspace && workspace.tasks_available ? 0 : workspace ? active.length : "–"),
      empty: workspace ? "No active workloads on this MicroLab account." : null,
    },
    {
      id: "sessions",
      label: "Interactive Sessions",
      icon: Monitor,
      jobs: interactiveSessions,
      countLabel: interactiveSessions.length || (workspace ? 0 : "–"),
      empty: workspace ? "No active Fullmag sessions." : null,
    },
    {
      id: "headless",
      label: "Headless & Sweeps",
      icon: Layers,
      jobs: headlessWorkloads,
      countLabel:
        headlessWorkloads.length || (workspace && workspace.tasks_available ? 0 : "–"),
      empty:
        workspace && workspace.tasks_available ? "No active Fullmag tasks." : null,
    },
    {
      id: "runners",
      label: "Shared runners",
      icon: Server,
      jobs: [],
      countLabel: runnerState.updatedAtMs == null
        ? runnerState.error ? "!" : "…"
        : openRunnerCount,
      empty: null,
    },
    {
      id: "history",
      label: "History",
      icon: History,
      jobs: history,
      countLabel: history.length,
      empty: workspace ? "No completed or failed workloads recorded in recent history." : null,
      isHistory: true,
    },
  ];

  const waitingJob =
    launcherWaitingId != null
      ? active.find((row) => row.kind === "Remote" && row.id === launcherWaitingId)
      : undefined;

  return (
    <div className="fm-ml fm-ml-hub" ref={hubRef}>
      {/* Compact Connection & Telemetry Strip */}
      <header className="fm-ml-strip">
        <div className="fm-ml-strip__identity">
          <div className="fm-ml-strip__title-row">
            <span className="fm-ml-strip__eyebrow">PCSS MicroLab</span>
            {connectionHealth === "paused" ? (
              <Badge variant="warning">
                <Pause aria-hidden="true" size={11} />
                Sync paused · @{account.username}
              </Badge>
            ) : connectionHealth === "degraded" ? (
              <Badge className="fm-ml-stale-badge" variant="warning">
                Stale{staleAge ? ` · ${staleAge}` : ""} · @{account.username}
              </Badge>
            ) : (
              <Badge variant="success">
                <span aria-hidden="true" className="fm-ml-live-dot" />
                Connected · @{account.username}
              </Badge>
            )}

            <Badge variant={expiry.urgent ? "warning" : "secondary"}>
              <Clock aria-hidden="true" size={11} />
              {expiry.label}
            </Badge>

            {hostTokenSaved && (
              <Badge variant="accent">
                <ShieldCheck aria-hidden="true" size={11} />
                Host token saved
              </Badge>
            )}
          </div>

          <div className="fm-ml-strip__telemetry">
            <span>
              <strong>{summary.runningCount}</strong> running ·{" "}
              <strong>{summary.queuedCount}</strong> queued
            </span>
            {(summary.totalGpus > 0 || summary.totalCpus > 0) && (
              <span className="fm-ml-strip__alloc">
                <Cpu aria-hidden="true" size={12} />
                {summary.totalGpus > 0 ? `${summary.totalGpus} GPU · ` : ""}
                {summary.totalCpus} CPU allocated
              </span>
            )}
          </div>
        </div>

        <div className="fm-ml-strip__actions">
          <Button
            aria-pressed={paused}
            onClick={togglePaused}
            size="sm"
            title={paused ? "Resume automatic 15s MicroLab sync" : "Temporarily pause MicroLab polling"}
            type="button"
            variant={paused ? "secondary" : "ghost"}
          >
            {paused ? (
              <>
                <Play aria-hidden="true" data-icon="inline-start" size={13} />
                Resume sync
              </>
            ) : (
              <>
                <Pause aria-hidden="true" data-icon="inline-start" size={13} />
                Pause sync
              </>
            )}
          </Button>

          <Button
            aria-label="Refresh jobs"
            disabled={pending !== null}
            onClick={() => void refresh()}
            size="sm"
            title="Refresh jobs"
            type="button"
            variant="ghost"
          >
            <RefreshCw aria-hidden="true" data-icon="inline-start" size={14} />
            Refresh
          </Button>

          <Button
            aria-label="MicroLab account settings"
            onClick={onSettings}
            size="icon"
            title="Integration settings"
            type="button"
            variant="ghost"
          >
            <Settings aria-hidden="true" size={15} />
          </Button>

          <Button
            aria-label="Sign out of MicroLab"
            onClick={() => void signOut()}
            size="icon"
            title="Sign out of MicroLab"
            type="button"
            variant="ghost"
          >
            <LogOut aria-hidden="true" size={15} />
          </Button>

          {catalog?.enabled !== false && (
            <div className="fm-ml-strip__launch">
              <Button
                onClick={() => openLauncher("pool")}
                size="sm"
                type="button"
                variant="secondary"
              >
                <GitFork aria-hidden="true" data-icon="inline-start" size={14} />
                Parallel Pool
              </Button>
              <Button
                onClick={() => openLauncher("headless")}
                size="sm"
                type="button"
                variant="secondary"
              >
                <Layers aria-hidden="true" data-icon="inline-start" size={14} />
                Queue Headless
              </Button>
              <Button
                onClick={() => openLauncher("remote-controlled")}
                size="sm"
                type="button"
                variant="primary"
              >
                <Plus aria-hidden="true" data-icon="inline-start" size={14} />
                New Session
              </Button>
            </div>
          )}
        </div>
      </header>

      {/* Non-Destructive Outage / Resilience Banner */}
      {(connectionHealth === "degraded" || error) && (
        <div className="fm-ml-resilience-bar" data-tone="degraded" role="alert">
          <div className="fm-ml-resilience-bar__copy">
            <WifiOff aria-hidden="true" size={15} />
            <div>
              <strong>
                {outageOrigin === "local-api"
                  ? "Local Fullmag server unreachable"
                  : "PCSS MicroLab temporarily unreachable"}
              </strong>
              <span>
                {error ?? "Could not refresh live workload status."}
                {staleAge ? ` Retaining last snapshot (${staleAge}).` : ""}
                {retrySeconds != null && !paused ? ` Automatic retry in ${retrySeconds}s…` : ""}
              </span>
            </div>
          </div>
          <Button
            disabled={pending !== null}
            onClick={() => void reconnectNow()}
            size="sm"
            type="button"
            variant="secondary"
          >
            <RefreshCw aria-hidden="true" data-icon="inline-start" size={13} />
            Reconnect now
          </Button>
        </div>
      )}

      {/* Explicit Pause Banner */}
      {paused && connectionHealth === "paused" && !error && (
        <div className="fm-ml-resilience-bar" data-tone="paused" role="status">
          <div className="fm-ml-resilience-bar__copy">
            <Pause aria-hidden="true" size={14} />
            <div>
              <strong>Live sync paused</strong>
              <span>
                Background polling is suspended. Running allocations continue normally on PCSS MicroLab.
              </span>
            </div>
          </div>
          <Button onClick={togglePaused} size="sm" type="button" variant="secondary">
            <Play aria-hidden="true" data-icon="inline-start" size={13} />
            Resume sync
          </Button>
        </div>
      )}

      {/* Master-Detail Compute Hub */}
      <div
        className="fm-ml-master-detail"
        data-has-inspector={
          Boolean((selectedWorkload || selectedShard) && !isCompactHub) || undefined
        }
      >
        <div className="fm-ml-master">
          <Tabs className="fm-ml-tabs" onValueChange={handleTabChange} value={activeTab}>
            <TabsList aria-label="MicroLab workloads" presentation="line">
              {tabs.map(({ id, label, icon: Icon, countLabel }) => (
                <TabsTrigger key={id} value={id}>
                  <Icon aria-hidden="true" size={14} />
                  <span>{label}</span>
                  <span className="fm-ml-tab-count">{countLabel}</span>
                </TabsTrigger>
              ))}
            </TabsList>

            <div className="fm-ml-tab-stage" ref={tabStageRef}>
              {tabs.map(({ id, label, jobs, empty, isHistory }) => {
                const visiblePools =
                  id === "sessions"
                    ? []
                    : id === "history"
                      ? pools.filter(
                          (p) =>
                            p.status === "completed" ||
                            p.status === "failed" ||
                            p.status === "cancelled",
                        )
                      : id === "all"
                        ? pools.filter(
                            (p) =>
                              p.status === "provisioning" ||
                              p.status === "running" ||
                              p.status === "paused",
                          )
                        : pools;
                return (
                  <TabsContent key={id} value={id}>
                    {id === "runners" ? (
                      <MicroLabRunnerPanel accountId={account.user_id} catalog={catalog ?? null} key={`${account.user_id}:${runnerCatalogKey}`} runners={runnerState} />
                    ) : (
                    <div className="fm-ml-view">
                      {visiblePools.length > 0 && (
                        <MicroLabPoolMonitor
                          onControlPool={controlPool}
                          onRequestCancelPool={setCancelPoolTarget}
                          onSelectShard={handleSelectPoolShard}
                          poolDetails={poolDetails}
                          pools={visiblePools}
                          selectedShardKey={
                            selectedShard
                              ? `${selectedShard.pool.pool_id}:${selectedShard.shard.shard_id}`
                              : null
                          }
                        />
                      )}

                      {id !== "sessions" && !isHistory && workspace?.tasks_available === false && (
                        <div className="fm-ml-inline-notice" role="status">
                          <AlertTriangle aria-hidden="true" size={14} />
                          <span>Fullmag task data is unavailable from MicroLab.</span>
                        </div>
                      )}

                      <MicroLabJobs
                        activeConnections={activeConnections}
                        caption={`${label} on PCSS MicroLab`}
                        empty={visiblePools.length > 0 && jobs.length === 0 ? null : empty}
                        isHistoryView={isHistory}
                        jobs={jobs}
                        onCloneToLauncher={handleCloneToLauncher}
                        onOpenWorkload={handleOpenWorkload}
                        onRequestCancel={setCancelTarget}
                        onSelectWorkload={handleSelectWorkload}
                        queue={queue}
                        selectedKey={selectedKey}
                        transfers={transfers}
                        view={(taskId) => {
                          const row = all.find((r) => r.sourceKind === "task" && r.id === taskId);
                          if (row) handleOpenWorkload(row);
                        }}
                        waiting={waiting}
                      />
                    </div>
                    )}
                  </TabsContent>
                );
              })}
            </div>
          </Tabs>

          {(status || copying) && (
            <footer className="fm-ml-activity-footer">
              {status && (
                <p className="fm-ml-note" role="status">
                  {status}
                </p>
              )}
              {copying && (
                <p className="fm-ml-note" role="status">
                  {copying}
                </p>
              )}
            </footer>
          )}
        </div>

        {/* Inline Docked 8-Slot Workload & Shard Exception Inspector (>= 1040px) */}
        {selectedShard && !isCompactHub && (
          <div className="fm-ml-detail">
            <MicroLabPoolShardInspector
              onClose={() => setSelectedShard(null)}
              selection={selectedShard}
            />
          </div>
        )}
        {selectedWorkload && !selectedShard && !isCompactHub && (
          <div className="fm-ml-detail">
            <MicroLabWorkloadInspector
              initialTab={inspectorTab}
              onCloneToLauncher={handleCloneToLauncher}
              onClose={() => setSelectedKey(null)}
              onOpenWorkload={handleOpenWorkload}
              onPickSyncFolder={canCopy ? (taskId) => void pick(taskId) : undefined}
              onRequestCancel={setCancelTarget}
              queue={queue}
              queueSnapshot={queueSnapshot}
              workload={selectedWorkload}
            />
          </div>
        )}
      </div>

      {/* Responsive Inspector Sheet (< 1040px) */}
      {(selectedWorkload || selectedShard) && isCompactHub && (
        <Sheet
          onOpenChange={(open) => {
            if (!open) {
              setSelectedKey(null);
              setSelectedShard(null);
            }
          }}
          open
        >
          <SheetContent className="fm-ml-inspector-sheet" side="right">
            <SheetHeader className="sr-only">
              <SheetTitle>
                {selectedShard ? selectedShard.shard.label : selectedWorkload?.name}
              </SheetTitle>
              <SheetDescription>MicroLab telemetry and diagnostics</SheetDescription>
            </SheetHeader>
            {selectedShard ? (
              <MicroLabPoolShardInspector
                onClose={() => setSelectedShard(null)}
                selection={selectedShard}
              />
            ) : selectedWorkload ? (
              <MicroLabWorkloadInspector
                embeddedInSheet
                initialTab={inspectorTab}
                onCloneToLauncher={handleCloneToLauncher}
                onClose={() => setSelectedKey(null)}
                onOpenWorkload={handleOpenWorkload}
                onPickSyncFolder={canCopy ? (taskId) => void pick(taskId) : undefined}
                onRequestCancel={setCancelTarget}
                queue={queue}
                queueSnapshot={queueSnapshot}
                workload={selectedWorkload}
              />
            ) : null}
          </SheetContent>
        </Sheet>
      )}

      {/* Slide-Over Launch Sheet */}
      <Sheet
        onOpenChange={(open) => {
          setLauncherOpen(open);
          if (!open) {
            setLauncherDirty(false);
            setLauncherWaitingId(null);
          }
        }}
        open={launcherOpen}
      >
        <SheetContent
          className="fm-ml-launch-sheet"
          onInteractOutside={(event) => {
            if (launcherDirty) {
              event.preventDefault();
            }
          }}
          side="right"
        >
          <SheetHeader className="fm-ml-launch-sheet__head">
            <SheetTitle>
              {launcherWaitingId != null
                ? "Provisioning Remote Session"
                : launcherMode === "pool"
                  ? "Launch Parallel Headless Sweep Pool"
                  : launcherMode === "headless"
                    ? "Queue Headless Slurm Tasks"
                    : "Launch Interactive Remote Session"}
            </SheetTitle>
            <SheetDescription>
              {launcherWaitingId != null
                ? "Fullmag will open the Remote workspace tab automatically as soon as the Proxima tunnel is ready."
                : launcherMode === "pool"
                  ? "Autonomously dispatch M simulation shards across N warm headless MicroLab workers with work-stealing."
                  : "Configure project scratch, PCSS partition, and Slurm resources."}
            </SheetDescription>
          </SheetHeader>

          <div className="fm-ml-launch-sheet__body">
            {launcherWaitingId == null && catalog?.enabled && (
              <div aria-label="Launch mode" className="fm-ml-sheet-modes" role="group">
                {(
                  [
                    { id: "remote-controlled", label: "Remote session", icon: Laptop },
                    { id: "headless", label: "Headless tasks", icon: Layers },
                    { id: "pool", label: "Parallel Sweep Pool", icon: GitFork },
                  ] as const
                ).map((item) => {
                  const Icon = item.icon;
                  return (
                    <Button
                      aria-pressed={launcherMode === item.id}
                      key={item.id}
                      onClick={() => {
                        setLauncherMode(item.id);
                        setLauncherDirty(false);
                      }}
                      size="sm"
                      type="button"
                      variant="ghost"
                    >
                      <Icon aria-hidden="true" size={14} />
                      {item.label}
                    </Button>
                  );
                })}
              </div>
            )}

            {launcherWaitingId != null && waiting.includes(launcherWaitingId) ? (
              <LaunchWaitingPanel
                id={launcherWaitingId}
                job={waitingJob}
                onBackground={() => setLauncherOpen(false)}
                onNewRequest={() => setLauncherWaitingId(null)}
              />
            ) : !catalog ? (
              <p className="fm-ml-note fm-ml-sheet-note" role="status">
                {status || "Loading projects and PCSS partitions…"}
              </p>
            ) : catalog.enabled && catalog.partitions?.length !== 0 ? (
              launcherMode === "pool" ? (
                <MicroLabPoolLaunchForm
                  catalog={catalog}
                  key={`pool:${launchFormSeq}`}
                  onCreatePool={createPool}
                  onCreated={() => {
                    setLauncherDirty(false);
                    setLauncherOpen(false);
                    setActiveTab("headless");
                  }}
                  onDirtyChange={setLauncherDirty}
                  pending={poolSubmitting}
                  poolError={poolError}
                />
              ) : (
                <MicroLabLaunchForm
                  catalog={catalog}
                  initialDraft={launcherDraft}
                  key={`${launchFormSeq}:${launcherMode}`}
                  mode={launcherMode}
                  onDirtyChange={setLauncherDirty}
                  onMode={setLauncherMode}
                  pending={queueSnapshot.pending}
                  queue={queue}
                  submitted={(id) => {
                    setLauncherDirty(false);
                    void refresh();
                    if (id != null) {
                      setLauncherWaitingId(id);
                    } else {
                      setLauncherOpen(false);
                      setActiveTab("headless");
                    }
                  }}
                  user={account.user_id}
                />
              )
            ) : (
              <p className="fm-ml-note fm-ml-sheet-note" role="status">
                A verified Fullmag release is required to queue jobs on PCSS MicroLab.
              </p>
            )}
          </div>
        </SheetContent>
      </Sheet>

      {/* Destructive Cancellation Confirmation AlertDialog */}
      <AlertDialog
        onOpenChange={(open) => {
          if (!open) setCancelTarget(null);
        }}
        open={cancelTarget !== null}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              Cancel {cancelTarget?.kind} #{cancelTarget?.id}?
            </AlertDialogTitle>
            <AlertDialogDescription>
              This sends an immediate cancellation request to PCSS MicroLab for{" "}
              <strong>{cancelTarget?.name}</strong>
              {cancelTarget?.slurm ? ` (Slurm ${cancelTarget.slurm})` : ""}. Uncheckpointed
              in-memory progress will stop and allocated compute resources will be released.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Keep running</AlertDialogCancel>
            <AlertDialogAction onClick={() => void handleConfirmCancel()} variant="danger">
              Cancel workload
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      {/* Parallel Sweep Pool Cancellation Confirmation AlertDialog */}
      <AlertDialog
        onOpenChange={(open) => {
          if (!open) setCancelPoolTarget(null);
        }}
        open={cancelPoolTarget !== null}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              Cancel parallel pool &ldquo;{cancelPoolTarget?.name}&rdquo;?
            </AlertDialogTitle>
            <AlertDialogDescription>
              This cancels all queued shards and releases every allocated headless Slurm worker for this pool. Completed shard artifacts already written to storage are preserved.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Keep running</AlertDialogCancel>
            <AlertDialogAction onClick={() => void handleConfirmCancelPool()} variant="danger">
              Cancel pool
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

function LaunchWaitingPanel({
  id,
  job,
  onBackground,
  onNewRequest,
}: {
  readonly id: number;
  readonly job?: Workload;
  readonly onBackground: () => void;
  readonly onNewRequest: () => void;
}) {
  const connecting = job?.phase === "Running";
  const starting = job?.phase === "Starting";
  const paused = job?.phase === "Paused";
  const step = connecting ? 2 : starting ? 1 : 0;

  return (
    <section aria-label="Remote session status" className="fm-ml-wait">
      <div aria-hidden="true" className="fm-ml-illustration">
        <svg fill="none" stroke="currentColor" strokeWidth="1.5" viewBox="0 0 300 102">
          <path
            d="M12 48h60l15-15h37M24 64h52l14 14h35M288 48h-60l-15-15h-37M276 64h-52l-14 14h-35"
            opacity=".36"
          />
          <path
            className="fm-ml-pulse"
            d="M12 48h60l15-15h37M176 78h34l14-14h52"
            strokeWidth="2.5"
          />
          {[0, 1, 2].map((n) => (
            <g key={n} strokeLinejoin="round" transform={`translate(150 ${69 - 16 * n})`}>
              <path className="fm-ml-board" d="M-39 0v9l39 16 39-16V0L0-16Z" />
              <path d="M-39 0 0 16 39 0M0 16v9m8-8 9-4m3-1 3-1" />
              <circle cx="-29" cy="8" fill="currentColor" r="1" />
              <circle cx="-23" cy="10.5" fill="currentColor" r="1" />
            </g>
          ))}
        </svg>
        <CircuitBoard size={19} />
      </div>
      <div aria-atomic="true" role="status">
        <h2>
          {paused
            ? "Session paused"
            : connecting
              ? "Connecting to Fullmag"
              : starting
                ? "Starting your session"
                : "Waiting for PCSS"}
        </h2>
        <p>
          {job?.name ?? "Remote session"} · #{id}
        </p>
        <p>{[job?.project, job?.slurm && `Slurm ${job.slurm}`].filter(Boolean).join(" · ")}</p>
      </div>
      <ol>
        {["Queued", "Starting", "Connecting"].map((stage, index) => (
          <li
            aria-current={index === step ? "step" : undefined}
            data-done={index < step}
            key={stage}
          >
            <span>{index < step ? <Check size={12} /> : index + 1}</span>
            {stage}
          </li>
        ))}
      </ol>
      <p>
        {paused
          ? "Check this job in MicroLab. Fullmag will keep watching it."
          : "The Remote tab opens automatically when the server is ready. You can keep working here."}
      </p>
      <div>
        <Button onClick={onBackground} type="button" variant="primary">
          Continue in background
        </Button>
        <Button onClick={onNewRequest} type="button" variant="ghost">
          <Server aria-hidden="true" size={14} /> New request
        </Button>
      </div>
    </section>
  );
}
