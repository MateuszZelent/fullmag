"use client";

import { useEffect, useSyncExternalStore } from "react";

import { toast } from "@/shared/ui/toastStore";

import { ControlRoomApiError, type ControlRoomApi } from "../api/ControlRoomApi";
import type {
  MicroLabCreatePoolRequest,
  MicroLabDeviceStatusResource,
  MicroLabProfileSettings,
  MicroLabIdentityResource,
  MicroLabListPoolsResource,
  MicroLabLoginResource,
  MicroLabPoolControlAction,
  MicroLabPoolDetail,
  MicroLabPoolSummary,
  MicroLabWorkspaceResource,
  MicroLabWorkspaceSession,
  MicroLabWorkspaceTask,
  RetryStudySweepCasesRequest,
  StudySweepDagPlanPreview,
  StudySweepDagRunResponse,
  SubmitStudySweepDagRequest,
} from "../api/apiTypes";
import { MicroLabResume, type RemoteTab } from "./microLabResume";
import { MicroLabQueue, type MicroLabQueueEvent } from "./microLabQueue";
import { microLabModule, useMicroLabEnabled } from "../remote/microLabModule";
import { remoteBackends } from "../remote/remoteBackends";

export type MicroLabClient = Omit<
  ControlRoomApi["microLab"],
  | "device"
  | "deviceLogin"
  | "configureDevice"
  | "signIn"
  | "signOut"
  | "check"
  | "workspace"
  | "listPools"
  | "createPool"
  | "getPool"
  | "controlPool"
  | "planStudySweep"
  | "launchStudySweep"
  | "getStudySweepRun"
  | "retryStudySweepCases"
  | "remoteEngine"
> & {
  device?: (signal?: AbortSignal) => Promise<MicroLabDeviceStatusResource>;
  configureDevice?: (
    settings: MicroLabProfileSettings,
    signal?: AbortSignal,
  ) => Promise<MicroLabDeviceStatusResource>;
  deviceLogin: (options?: {
    readonly explicit?: boolean;
    readonly signal?: AbortSignal;
  }) => Promise<MicroLabLoginResource | null>;
  signIn: (
    cliToken: string,
    options?: { readonly rememberOnHost?: boolean; readonly signal?: AbortSignal },
  ) => Promise<MicroLabLoginResource>;
  signOut: (
    handle: string | null,
    options?: { readonly forgetHost?: boolean; readonly signal?: AbortSignal },
  ) => Promise<void>;
  check: (handle: string, signal?: AbortSignal) => Promise<MicroLabIdentityResource>;
  workspace: (handle: string, signal?: AbortSignal) => Promise<MicroLabWorkspaceResource>;
  listPools?: (handle: string, signal?: AbortSignal) => Promise<MicroLabListPoolsResource>;
  createPool?: (
    handle: string,
    body: MicroLabCreatePoolRequest,
    signal?: AbortSignal,
  ) => Promise<MicroLabPoolDetail>;
  getPool?: (
    handle: string,
    poolId: string,
    signal?: AbortSignal,
  ) => Promise<MicroLabPoolDetail>;
  controlPool?: (
    handle: string,
    poolId: string,
    action: MicroLabPoolControlAction,
    signal?: AbortSignal,
  ) => Promise<MicroLabPoolDetail>;
  planStudySweep?: (
    handle: string,
    body: SubmitStudySweepDagRequest,
    signal?: AbortSignal,
  ) => Promise<StudySweepDagPlanPreview>;
  launchStudySweep?: (
    handle: string,
    body: SubmitStudySweepDagRequest,
    signal?: AbortSignal,
  ) => Promise<StudySweepDagRunResponse>;
  getStudySweepRun?: (
    handle: string,
    poolId: string,
    signal?: AbortSignal,
  ) => Promise<StudySweepDagRunResponse>;
  retryStudySweepCases?: (
    handle: string,
    poolId: string,
    body: RetryStudySweepCasesRequest,
    signal?: AbortSignal,
  ) => Promise<StudySweepDagRunResponse>;
};

export type MicroLabConnectionHealth = "healthy" | "degraded" | "paused";
export type MicroLabOutageOrigin = "local-api" | "microlab-upstream" | null;
export type MicroLabInspectTab = "overview" | "diagnostics" | "files";

export interface MicroLabInspectTarget {
  readonly workloadKey: string;
  readonly tab?: MicroLabInspectTab;
  readonly seq: number;
}

export interface AccountState {
  readonly account: (MicroLabIdentityResource & { readonly expiryLabel: string }) | null;
  readonly pending: "login" | "check" | "workspace" | "logout" | "forget-host" | null;
  readonly workspace?: MicroLabWorkspaceResource;
  readonly error: string | null;
  readonly device: MicroLabDeviceStatusResource | null;
  readonly hostTokenSaved: boolean;
  readonly paused: boolean;
  readonly connectionHealth: MicroLabConnectionHealth;
  readonly outageOrigin: MicroLabOutageOrigin;
  readonly lastSyncedAtMs: number | null;
  readonly nextRetryAtMs: number | null;
  readonly consecutiveFailures: number;
  readonly inspectTarget: MicroLabInspectTarget | null;
  readonly pools: readonly MicroLabPoolSummary[];
  readonly poolDetails: Readonly<Record<string, MicroLabPoolDetail>>;
  readonly poolSubmitting: boolean;
  readonly poolError: string | null;
}

const signedOut: AccountState = {
  account: null,
  pending: null,
  error: null,
  device: null,
  hostTokenSaved: false,
  paused: false,
  connectionHealth: "healthy",
  outageOrigin: null,
  lastSyncedAtMs: null,
  nextRetryAtMs: null,
  consecutiveFailures: 0,
  inspectTarget: null,
  pools: [],
  poolDetails: {},
  poolSubmitting: false,
  poolError: null,
};

const expired = "Your MicroLab session expired. Sign in again.";
const formatHint = "Enter the CLI token from MicroLab settings.";
const BACKOFF_SCHEDULE_MS = [3_000, 6_000, 12_000, 30_000] as const;

const QUEUED_OR_STARTING_STATUSES = new Set([
  "PENDING",
  "QUEUED",
  "CONFIGURING",
  "STARTING",
  "PROVISIONING",
  "WAITING",
]);

const FAILURE_STATUSES = new Set([
  "FAILED",
  "ERROR",
  "TIMEOUT",
  "OUT_OF_MEMORY",
  "NODE_FAIL",
  "BOOT_FAIL",
  "PREEMPTED",
]);

function isAbortError(error: unknown): boolean {
  return Boolean(
    error &&
      typeof error === "object" &&
      "name" in error &&
      (error as { name?: unknown }).name === "AbortError",
  );
}

function classifyOutageOrigin(error: unknown): MicroLabOutageOrigin {
  if (error instanceof ControlRoomApiError) {
    if (
      error.code === "API_UNAVAILABLE" ||
      error.code === "API_INSTANCE_MISMATCH" ||
      error.code === "unauthorized" ||
      error.status === 0
    ) {
      return "local-api";
    }
    if (
      error.code?.startsWith("microlab_upstream") ||
      [502, 503, 504, 429].includes(error.status)
    ) {
      return "microlab-upstream";
    }
  }
  if (error instanceof TypeError) {
    return "local-api";
  }
  return "microlab-upstream";
}

function failureMessage(error: unknown, operation: "login" | "check" | "workspace" = "login"): string {
  const checking = operation !== "login";
  if (error instanceof ControlRoomApiError) {
    if (error.code === "API_UNAVAILABLE") {
      return "The Fullmag API is unavailable. If Fullmag is starting, wait for it to finish, then reload this page.";
    }
    if (error.code === "microlab_upstream_unavailable" || error.code === "microlab_upstream_timeout") {
      return "MicroLab is temporarily unavailable. Try again in a moment.";
    }
    if (error.code === "unauthorized") return "Check your connection to the Fullmag API and try again.";
    if (error.code === "API_INSTANCE_MISMATCH") return "The Fullmag API restarted. Reopen Fullmag to sign in.";
    if (error.code === "microlab_saved_login_conflict") {
      return "A MicroLab login is already saved on this host. Resume it or choose Forget saved host token.";
    }
    if (error.code === "microlab_profile_changed") {
      return "MicroLab settings changed in another Fullmag instance. Check saved access and try again.";
    }
    if (error.code === "microlab_two_fa_setup_required") {
      return "Complete two-factor setup in MicroLab, then sign in again.";
    }
    if (error.code === "microlab_user_inactive") return "This MicroLab account is inactive.";
    if (error.status === 401) return checking ? expired : "Sign-in was rejected. Check your MicroLab CLI token.";
    if (error.status === 403) return "Access denied. Check your account in MicroLab.";
    if (error.status === 400 && !checking) return formatHint;
    if (error.status === 429) return "Too many requests. Wait a moment and try again.";
    if (error.status === 404) return operation === "workspace"
      ? "This Fullmag API cannot list MicroLab sessions and tasks."
      : "This Fullmag API does not support MicroLab sign-in.";
  }
  if (operation === "workspace") return "Could not load sessions and tasks. Check your connection and refresh.";
  return checking
    ? "Could not verify access. Check your connection and try again."
    : "Could not sign in. Check your connection and try again.";
}

// One private handle per API client. Never publish it in React snapshots or the
// shared resource cache, which can be inspected and persisted by diagnostics.
class AccountSession {
  #handle: string | null = null;
  queue: MicroLabQueue | null = null;
  #revision = 0;
  #resume: MicroLabResume;
  #attempted = false;
  #pausedForModule = false;
  #deviceProbePromise: Promise<MicroLabDeviceStatusResource | null> | null = null;
  #deviceProbeSignal?: AbortSignal;
  #profileMutationRevision = 0;
  #unsubscribe?: () => void;
  #state = signedOut;
  #listeners = new Set<() => void>();
  #expiryTimer?: ReturnType<typeof setTimeout>;
  #retryTimer?: ReturnType<typeof setTimeout>;
  #poolTimer?: ReturnType<typeof setTimeout>;
  #workspaceAbort?: AbortController;
  #degradedNotified = false;
  #hasBaselineWorkspace = false;
  #hasBaselinePools = false;
  #knownStatuses = new Map<string, string>();
  #knownPools = new Map<string, { status: string; failed: number }>();
  #inspectSeq = 0;

  constructor(private readonly client: MicroLabClient) {
    this.#resume = new MicroLabResume(client.resumeTarget?.());
  }

  subscribe = (notify: () => void) => {
    this.#listeners.add(notify);
    return () => { this.#listeners.delete(notify); };
  };

  snapshot = () => this.#state;

  sessionHandle = () => this.#handle;

  #publish(state: AccountState) {
    this.#state = state;
    if (state.pending || state.account || state.error || state.hostTokenSaved) {
      this.#unsubscribe ??= microLabModule.subscribe(this.#onModuleChange);
    } else {
      this.#unsubscribe?.();
      this.#unsubscribe = undefined;
    }
    for (const notify of this.#listeners) notify();
  }

  // Settings may be closed when another tab disables the module.
  #onModuleChange = () => {
    if (!microLabModule.getSnapshot()) {
      this.#revision++;
      this.#attempted = false;
      this.#workspaceAbort?.abort();
      this.#workspaceAbort = undefined;
      if (this.#state.pending) this.#publish({ ...this.#state, pending: null });
      if (!this.#state.paused) {
        this.#pausedForModule = true;
        this.setPaused(true);
      }
      return;
    }
    this.#attempted = false;
    if (this.#pausedForModule) {
      this.#pausedForModule = false;
      this.setPaused(false);
    }
    this.activate();
  };

  #clear(
    error: string | null,
    pending: AccountState["pending"] = null,
    all = false,
    keepDeviceState = true,
  ) {
    this.#revision++;
    this.#workspaceAbort?.abort();
    this.#workspaceAbort = undefined;
    clearTimeout(this.#retryTimer);
    this.#retryTimer = undefined;
    clearTimeout(this.#poolTimer);
    this.#poolTimer = undefined;
    void this.#resume.forget(all);
    this.#resume = new MicroLabResume(this.client.resumeTarget?.());
    clearTimeout(this.#expiryTimer);
    this.#handle = null;
    this.queue?.close();
    this.queue = null;
    this.#degradedNotified = false;
    this.#hasBaselineWorkspace = false;
    this.#hasBaselinePools = false;
    this.#knownStatuses.clear();
    this.#knownPools.clear();
    const device = keepDeviceState ? this.#state.device : null;
    const hostTokenSaved = keepDeviceState ? Boolean(device?.host_token_saved) : false;
    this.#publish({
      ...signedOut,
      device,
      hostTokenSaved,
      error,
      pending,
    });
  }

  #scheduleExpiry = () => {
    clearTimeout(this.#expiryTimer);
    if (!this.#state.account) return;
    const remaining = this.#state.account.expires_at_ms - Date.now();
    if (remaining <= 0) {
      this.#clear(expired);
      return;
    }
    this.#expiryTimer = setTimeout(this.#scheduleExpiry, Math.min(remaining, 2_147_483_647));
  };

  #handleQueueEvent = (event: MicroLabQueueEvent) => {
    if (event.kind === "remote-ready") {
      toast.success(
        `Remote session "${event.workerName}" is ready`,
        `Allocation #${event.taskId} connected to Fullmag Control Room.`,
        {
          dedupeKey: `ml-ready-task:${event.taskId}`,
          source: "resource",
          durationMs: 6_000,
          action: {
            label: "Open tab",
            onClick: () => remoteBackends.activate(event.connectionId),
          },
        },
      );
      return;
    }
    if (event.kind === "sync-completed") {
      toast.success(
        `Synced ${event.fileCount} verified ${event.fileCount === 1 ? "file" : "files"}`,
        `SHA-256 outputs for #${event.taskId} saved in ${event.folderName}.`,
        {
          dedupeKey: `ml-sync-done:${event.taskId}:${event.fileCount}`,
          source: "resource",
          durationMs: 6_000,
          action: {
            label: "Inspect results",
            onClick: () => this.focusWorkload(`task:${event.taskId}`, "files"),
          },
        },
      );
    }
  };

  #evaluateWorkspaceTransitions(workspace: MicroLabWorkspaceResource) {
    const allSessions: readonly MicroLabWorkspaceSession[] = [
      ...(workspace.history_sessions ?? []),
      ...workspace.sessions,
    ];
    const allTasks: readonly MicroLabWorkspaceTask[] = [
      ...(workspace.history_tasks ?? []),
      ...workspace.tasks,
    ];

    if (!this.#hasBaselineWorkspace) {
      this.#knownStatuses.clear();
      for (const s of allSessions) {
        this.#knownStatuses.set(`session:${s.id}`, s.status.toUpperCase());
      }
      for (const t of allTasks) {
        this.#knownStatuses.set(`task:${t.id}`, t.status.toUpperCase());
      }
      this.#hasBaselineWorkspace = true;
      return;
    }

    for (const s of allSessions) {
      const key = `session:${s.id}`;
      const curr = s.status.toUpperCase();
      const prev = this.#knownStatuses.get(key);
      this.#knownStatuses.set(key, curr);
      if (!prev || prev === curr) continue;

      if (QUEUED_OR_STARTING_STATUSES.has(prev) && (curr === "RUNNING" || curr === "READY")) {
        toast.success(
          `Session "${s.name}" is ready`,
          `Interactive allocation #${s.id} is running on ${s.partition}.`,
          {
            dedupeKey: `ml-ready-${key}`,
            source: "resource",
            durationMs: 6_000,
            action: {
              label: "Open tab",
              onClick: () => {
                if (s.access_url && typeof window !== "undefined") {
                  window.open(s.access_url, "_blank", "noopener,noreferrer");
                } else {
                  this.focusWorkload(key, "overview");
                }
              },
            },
          },
        );
      } else if (FAILURE_STATUSES.has(curr) && !FAILURE_STATUSES.has(prev)) {
        toast.error(
          `Session "${s.name}" failed (${curr})`,
          s.error_summary ?? s.state_reason ?? `Session #${s.id} terminated unexpectedly.`,
          {
            dedupeKey: `ml-fail-${key}:${curr}`,
            source: "resource",
            durationMs: 10_000,
            technical: s.error_summary ?? s.state_reason ?? undefined,
            action: {
              label: "Inspect exception",
              onClick: () => this.focusWorkload(key, "diagnostics"),
            },
          },
        );
      }
    }

    for (const t of allTasks) {
      const key = `task:${t.id}`;
      const curr = t.status.toUpperCase();
      const prev = this.#knownStatuses.get(key);
      this.#knownStatuses.set(key, curr);
      if (!prev || prev === curr) continue;

      if (
        t.mode !== "headless" &&
        QUEUED_OR_STARTING_STATUSES.has(prev) &&
        (curr === "RUNNING" || curr === "READY")
      ) {
        toast.success(
          `Session "${t.name}" is ready`,
          `Allocation #${t.id} is running on MicroLab.`,
          {
            dedupeKey: `ml-ready-${key}`,
            source: "resource",
            durationMs: 6_000,
            action: {
              label: "Open tab",
              onClick: () => {
                if (t.mode === "remote-controlled") {
                  this.queue?.attach(t.id, null);
                } else {
                  this.focusWorkload(key, "overview");
                }
              },
            },
          },
        );
      } else if (curr === "COMPLETED" && t.exit_code != null && t.exit_code !== 0) {
        toast.error(
          `Workload "${t.name}" reported exit code ${t.exit_code}`,
          `Inspect MicroLab task #${t.id} before using its results.`,
          {
            dedupeKey: `ml-fail-${key}:exit-${t.exit_code}`,
            source: "resource",
            action: { label: "Inspect diagnostics", onClick: () => this.focusWorkload(key, "diagnostics") },
          },
        );
      } else if (curr === "COMPLETED") {
        toast.success(
          `Allocation "${t.name}" completed`,
          `MicroLab task #${t.id} is marked as completed.`,
          {
            dedupeKey: `ml-done-${key}`,
            source: "resource",
            durationMs: 6_000,
            action: {
              label: "Inspect results",
              onClick: () => this.focusWorkload(key, "files"),
            },
          },
        );
      } else if (FAILURE_STATUSES.has(curr) && !FAILURE_STATUSES.has(prev)) {
        toast.error(
          `Workload "${t.name}" failed (${curr})`,
          t.error_summary ?? t.state_reason ?? `Task #${t.id} exited with failure.`,
          {
            dedupeKey: `ml-fail-${key}:${curr}`,
            source: "resource",
            durationMs: 10_000,
            technical: t.error_details ?? t.error_summary ?? t.state_reason ?? undefined,
            action: {
              label: "Inspect exception",
              onClick: () => this.focusWorkload(key, "diagnostics"),
            },
          },
        );
      }
    }
  }

  #accept(handle: string, identity: MicroLabIdentityResource, tabs: RemoteTab[] = []) {
    const { user_id, username, expires_at_ms, host_token_saved } = identity;
    if (typeof handle !== "string" || !handle || typeof username !== "string" || !username.trim() ||
        !Number.isSafeInteger(user_id) || user_id <= 0 || !Number.isSafeInteger(expires_at_ms) ||
        !Number.isFinite(new Date(expires_at_ms).getTime()) || expires_at_ms <= Date.now()) {
      this.#clear(expired);
      return;
    }
    if (this.#handle !== handle) {
      this.queue?.close();
      this.queue = new MicroLabQueue(
        this.client,
        handle,
        (next) => this.#resume.save({ handle, userId: user_id, expires: expires_at_ms, tabs: next }, () => {
          if (this.#handle !== handle) return;
          this.#publish({
            ...this.#state,
            error: "Automatic reconnect is unavailable. Reopen this session from MicroLab after signing in.",
          });
        }),
        (error) => {
          if (this.#handle !== handle || !(error instanceof ControlRoomApiError)) return;
          // Shared profile disable pauses this client without signing it out.
          if (error.code === "microlab_module_disabled") {
            void this.probeDevice();
            return;
          }
          // A denied project operation does not invalidate the user's other jobs.
          if ((error.status === 401 && error.code !== "unauthorized") ||
              error.code === "API_INSTANCE_MISMATCH" ||
              (error.status === 403 && error.code !== "microlab_queue_error")) {
            this.#clear(failureMessage(error, "check"));
          }
        },
        this.#handleQueueEvent,
      );
      if (this.#state.paused) {
        this.queue.setPaused(true);
      }
    }
    this.#handle = handle;
    const expiryLabel = new Date(expires_at_ms).toLocaleString(undefined, {
      dateStyle: "medium",
      timeStyle: "short",
    });
    const nextHostSaved = host_token_saved ?? this.#state.hostTokenSaved;
    const nextDevice = this.#state.device
      ? { ...this.#state.device, host_token_saved: nextHostSaved }
      : host_token_saved !== undefined
        ? { available: true, host_token_saved, can_resume: host_token_saved }
        : null;
    this.#publish({
      ...this.#state,
      account: { user_id, username, expires_at_ms, host_token_saved: nextHostSaved, expiryLabel },
      device: nextDevice,
      hostTokenSaved: nextHostSaved,
      pending: null,
      error: null,
      connectionHealth: this.#state.paused ? "paused" : "healthy",
      outageOrigin: null,
      consecutiveFailures: 0,
      nextRetryAtMs: null,
    });
    this.#scheduleExpiry();
    this.queue?.restore(tabs);
  }

  probeDevice = (signal?: AbortSignal): Promise<MicroLabDeviceStatusResource | null> => {
    // Signing out clears the account before the server confirms the change.
    // The workspace remount must not start a second, pre-confirmation read.
    if (this.#state.pending === "logout" || this.#state.pending === "forget-host") {
      return Promise.resolve(null);
    }
    const requestDeviceStatus = this.client.device;
    if (!this.client.resumeTarget?.() || typeof requestDeviceStatus !== "function") {
      return Promise.resolve(null);
    }
    if (this.#deviceProbePromise && !this.#deviceProbeSignal?.aborted) return this.#deviceProbePromise;
    const requestRevision = this.#profileMutationRevision;
    const moduleRevision = microLabModule.profileMutationRevision();
    const promise = (async () => {
      try {
        const device = await requestDeviceStatus.call(this.client, signal);
        if (
          signal?.aborted ||
          requestRevision !== this.#profileMutationRevision ||
          moduleRevision !== microLabModule.profileMutationRevision()
        ) return null;
        microLabModule.applyDeviceStatus(device);
        this.#publish({
          ...this.#state,
          device,
          hostTokenSaved: Boolean(device.host_token_saved || this.#state.account?.host_token_saved),
        });
        return device;
      } catch (error) {
        if (!isAbortError(error) && !signal?.aborted) return null;
        return null;
      }
    })().finally(() => {
      if (this.#deviceProbePromise === promise) {
        this.#deviceProbePromise = null;
        this.#deviceProbeSignal = undefined;
      }
    });
    this.#deviceProbeSignal = signal;
    this.#deviceProbePromise = promise;
    return promise;
  };

  #probeAfterProfileChange() {
    // A read started before the change cannot confirm the new saved login.
    this.#profileMutationRevision++;
    this.#deviceProbePromise = null;
    this.#deviceProbeSignal = undefined;
    return this.probeDevice();
  }

  updateProfilePreferences = async (
    patch: Partial<Pick<MicroLabProfileSettings, "module_enabled" | "remember_on_host" | "auto_sign_in">>,
  ) => {
    const requestRevision = ++this.#profileMutationRevision;
    try {
      const device = await microLabModule.updateProfile(patch, this.client);
      if (device && requestRevision === this.#profileMutationRevision) {
        this.#publish({
          ...this.#state,
          device,
          hostTokenSaved: Boolean(device.host_token_saved || this.#state.account?.host_token_saved),
        });
      }
      return device;
    } catch (error) {
      if (requestRevision === this.#profileMutationRevision) await this.probeDevice();
      throw error;
    }
  };

  refreshProfile = async (signal?: AbortSignal) => {
    const device = await this.probeDevice(signal);
    if (!signal?.aborted && device && microLabModule.getSnapshot()) {
      await this.restore(signal, device);
    }
  };

  restore = async (signal?: AbortSignal, profileStatus?: MicroLabDeviceStatusResource | null) => {
    if (!this.client.resumeTarget?.()) return;
    const device = profileStatus ?? this.#state.device ?? await this.probeDevice(signal);
    if (signal?.aborted || !microLabModule.getSnapshot()) return;
    if (this.#attempted || this.#handle || this.#state.pending) return;
    const autoSignIn = device?.preferences?.auto_sign_in ?? true;
    this.#attempted = true;
    const revision = ++this.#revision;
    const resume = this.#resume;
    this.#publish({ ...this.#state, account: null, pending: "check", error: null });
    if (!autoSignIn) {
      await resume.forget(true);
      if (this.#resume === resume) this.#resume = new MicroLabResume(this.client.resumeTarget?.());
      if (revision === this.#revision && !signal?.aborted) {
        this.#publish({ ...this.#state, account: null, pending: null, error: null });
      }
      return;
    }
    const saved = await resume.read();
    if (signal?.aborted) {
      this.#attempted = false;
      if (revision === this.#revision && !this.#handle) {
        this.#publish({ ...this.#state, pending: null });
      }
      return;
    }
    if (revision !== this.#revision) return;
    if (!microLabModule.getSnapshot()) {
      await resume.forget();
      return;
    }
    try {
      if (saved) {
        try {
          const account = await this.client.check(saved.handle);
          if (revision !== this.#revision) return;
          if (account.user_id !== saved.userId || saved.expires <= Date.now()) {
            this.#clear(expired);
            return;
          }
          this.#accept(saved.handle, account, saved.tabs);
          return;
        } catch (error) {
          if (isAbortError(error) || signal?.aborted) throw error;
          if (revision !== this.#revision) return;
          // A restarted local API has lost its handle registry. Never replace
          // an upstream denial, logout or expiry with a fresh CLI exchange.
          if (!(error instanceof ControlRoomApiError) || error.status !== 401 ||
              error.code !== "microlab_session_invalid") throw error;
        }
      }
      if (!saved && !autoSignIn) {
        this.#publish({ ...this.#state, account: null, pending: null, error: null });
        return;
      }
      const account = signal
        ? await this.client.deviceLogin({ signal })
        : await this.client.deviceLogin();
      if (revision !== this.#revision || !microLabModule.getSnapshot()) return;
      if (!account || (saved && (account.user_id !== saved.userId || saved.expires <= Date.now()))) {
        if (saved) this.#clear(expired);
        else this.#publish({ ...this.#state, account: null, pending: null, error: null });
        return;
      }
      this.#accept(account.session_handle, account, saved?.tabs);
    } catch (error) {
      if (isAbortError(error) || signal?.aborted) {
        this.#attempted = false;
        if (revision === this.#revision && !this.#handle) {
          this.#publish({ ...this.#state, pending: null });
        }
        return;
      }
      if (revision !== this.#revision) return;
      const message = failureMessage(error, "check");
      if (error instanceof ControlRoomApiError && error.code !== "unauthorized" && [401, 403, 409].includes(error.status)) {
        this.#clear(message);
      } else {
        this.#attempted = false;
        this.#publish({ ...this.#state, account: null, pending: null, error: message });
      }
    }
  };

  signIn = async (value: string, options?: { readonly rememberOnHost?: boolean }) => {
    if (!microLabModule.getSnapshot() || this.#state.pending || this.#handle) return;
    const token = value.trim();
    if (!/^[A-Za-z0-9_-]{16,512}$/.test(token)) {
      this.#clear(formatHint);
      return;
    }
    const revision = ++this.#revision;
    this.#publish({ ...this.#state, account: null, pending: "login", error: null });
    try {
      const canPersistOnHost = Boolean(this.client.resumeTarget?.());
      const result =
        options?.rememberOnHost !== undefined && canPersistOnHost
          ? await this.client.signIn(token, { rememberOnHost: options.rememberOnHost })
          : await this.client.signIn(token);
      if (revision !== this.#revision) return;
      // An explicit switch of account supersedes the last window's login.
      await this.#resume.forget(true);
      if (revision !== this.#revision) return;
      this.#resume = new MicroLabResume(this.client.resumeTarget?.());
      const savedFlag =
        result.host_token_saved ??
        (canPersistOnHost && options?.rememberOnHost ? true : this.#state.hostTokenSaved);
      this.#accept(result.session_handle, { ...result, host_token_saved: savedFlag });
      await this.#probeAfterProfileChange();
    } catch (error) {
      if (isAbortError(error)) {
        if (revision === this.#revision) {
          this.#publish({ ...this.#state, pending: null });
        }
        return;
      }
      if (revision === this.#revision) {
        this.#clear(failureMessage(error));
        if (error instanceof ControlRoomApiError && error.status === 409) await this.#probeAfterProfileChange();
      }
    }
  };

  resumeWithHostToken = async () => {
    if (!microLabModule.getSnapshot() || this.#state.pending || this.#handle) return;
    const revision = ++this.#revision;
    this.#publish({ ...this.#state, account: null, pending: "login", error: null });
    try {
      const result = await this.client.deviceLogin({ explicit: true });
      if (revision !== this.#revision || !microLabModule.getSnapshot()) return;
      if (!result) {
        this.#publish({
          ...this.#state,
          account: null,
          pending: null,
          hostTokenSaved: false,
          device: this.#state.device
            ? { ...this.#state.device, host_token_saved: false, can_resume: false }
            : null,
          error: "Saved host token is no longer available. Paste a CLI token to sign in.",
        });
        return;
      }
      this.#resume = new MicroLabResume(this.client.resumeTarget?.());
      this.#accept(result.session_handle, {
        ...result,
        host_token_saved: result.host_token_saved ?? true,
      });
      await this.probeDevice();
    } catch (error) {
      if (isAbortError(error)) {
        if (revision === this.#revision) this.#publish({ ...this.#state, pending: null });
        return;
      }
      if (revision === this.#revision) this.#clear(failureMessage(error, "login"));
    }
  };

  forgetHostToken = async () => {
    if (this.#state.pending) return;
    const handle = this.#handle;
    if (handle) {
      this.#attempted = true;
      this.#clear(null, "logout", false, false);
      const revision = this.#revision;
      try {
        await this.client.signOut(handle, { forgetHost: true });
        if (revision === this.#revision) {
          this.#clear(null, null, false, false);
          await this.#probeAfterProfileChange();
        }
      } catch {
        if (revision === this.#revision) {
          this.#clear(
            "Signed out locally, but Fullmag could not confirm removal of the saved host token.",
            null,
            false,
            false,
          );
        }
      }
      return;
    }
    const revision = ++this.#revision;
    this.#publish({ ...this.#state, pending: "forget-host", error: null });
    try {
      await this.client.signOut(null, { forgetHost: true });
      if (revision !== this.#revision) return;
      this.#publish({
        ...this.#state,
        pending: null,
        hostTokenSaved: false,
        device: this.#state.device
          ? { ...this.#state.device, host_token_saved: false, can_resume: false }
          : null,
      });
      await this.#probeAfterProfileChange();
    } catch {
      if (revision === this.#revision) {
        this.#publish({
          ...this.#state,
          pending: null,
          error: "Could not remove the saved host token. Check that the local Fullmag server is running.",
        });
      }
    }
  };

  setPaused = (paused: boolean) => {
    if (this.#state.paused === paused) return;
    if (paused) {
      clearTimeout(this.#retryTimer);
      this.#retryTimer = undefined;
      clearTimeout(this.#poolTimer);
      this.#poolTimer = undefined;
      this.queue?.setPaused(true);
      this.#publish({
        ...this.#state,
        paused: true,
        connectionHealth: "paused",
        nextRetryAtMs: null,
      });
    } else {
      this.queue?.setPaused(false);
      this.#publish({
        ...this.#state,
        paused: false,
        connectionHealth: this.#state.consecutiveFailures > 0 ? "degraded" : "healthy",
      });
      if (this.#viewers > 0 && this.#handle) {
        void this.refreshActivity();
      }
    }
  };

  togglePaused = () => {
    this.setPaused(!this.#state.paused);
  };

  reconnectNow = async () => {
    clearTimeout(this.#retryTimer);
    this.#retryTimer = undefined;
    if (this.#state.paused) {
      this.queue?.setPaused(false);
      this.#publish({
        ...this.#state,
        paused: false,
        connectionHealth: this.#state.consecutiveFailures > 0 ? "degraded" : "healthy",
        nextRetryAtMs: null,
      });
    }
    await this.refreshActivity();
  };

  focusWorkload = (workloadKey: string, tab?: MicroLabInspectTab) => {
    this.#inspectSeq++;
    this.#publish({
      ...this.#state,
      inspectTarget: { workloadKey, tab, seq: this.#inspectSeq },
    });
  };

  clearInspectTarget = () => {
    if (!this.#state.inspectTarget) return;
    this.#publish({ ...this.#state, inspectTarget: null });
  };

  #schedulePoolPoll(pools: readonly MicroLabPoolSummary[]) {
    clearTimeout(this.#poolTimer);
    this.#poolTimer = undefined;
    const hasActivePool = pools.some(
      (p) => p.status === "provisioning" || p.status === "running",
    );
    if (!hasActivePool || this.#state.paused || this.#viewers <= 0 || !this.#handle) {
      return;
    }
    this.#poolTimer = setTimeout(() => {
      this.#poolTimer = undefined;
      if (!this.#state.paused && this.#viewers > 0 && this.#handle) {
        void this.refreshPools();
      }
    }, 4_000);
  }

  #evaluatePoolTransitions(
    pools: readonly MicroLabPoolSummary[],
    details: Readonly<Record<string, MicroLabPoolDetail>>,
  ) {
    if (!this.#hasBaselinePools) {
      for (const p of pools) {
        this.#knownPools.set(p.pool_id, { status: p.status, failed: p.failed_tasks });
      }
      this.#hasBaselinePools = true;
      return;
    }
    for (const p of pools) {
      const prev = this.#knownPools.get(p.pool_id);
      this.#knownPools.set(p.pool_id, { status: p.status, failed: p.failed_tasks });
      if (!prev) continue;
      if (p.status === "completed" && prev.status !== "completed") {
        toast.success(
          `Parallel pool "${p.name}" completed`,
          `${p.completed_tasks}/${p.total_tasks} simulation shards finished cleanly.`,
          {
            dedupeKey: `ml-pool-done:${p.pool_id}`,
            source: "resource",
            durationMs: 6_000,
          },
        );
      } else if (
        (p.status === "failed" && prev.status !== "failed") ||
        (p.failed_tasks > prev.failed && p.failed_tasks > 0)
      ) {
        const detail = details[p.pool_id];
        const firstFailed = detail?.shards.find((s) => s.status === "failed");
        toast.error(
          `Parallel pool "${p.name}" reported failures`,
          `${p.failed_tasks} of ${p.total_tasks} shards failed.`,
          {
            dedupeKey: `ml-pool-fail:${p.pool_id}:${p.failed_tasks}`,
            source: "resource",
            durationMs: 10_000,
            technical: firstFailed?.error_details ?? firstFailed?.error_summary,
          },
        );
      }
    }
  }

  refreshPools = async () => {
    const handle = this.#handle;
    if (
      !microLabModule.getSnapshot() ||
      !handle ||
      typeof this.client.listPools !== "function"
    ) {
      return;
    }
    const revision = this.#revision;
    try {
      const listed = await this.client.listPools(handle);
      if (revision !== this.#revision) return;
      const nextDetails: Record<string, MicroLabPoolDetail> = { ...this.#state.poolDetails };
      if (typeof this.client.getPool === "function") {
        const toFetch = listed.pools.filter((p) => {
          const cached = nextDetails[p.pool_id];
          return (
            !cached ||
            cached.updated_at_ms !== p.updated_at_ms ||
            p.status === "provisioning" ||
            p.status === "running"
          );
        });
        const fetched = await Promise.allSettled(
          toFetch.map((p) => this.client.getPool!(handle, p.pool_id)),
        );
        for (const item of fetched) {
          if (item.status === "fulfilled") {
            nextDetails[item.value.pool_id] = item.value;
          }
        }
      }
      if (revision !== this.#revision) return;
      this.#evaluatePoolTransitions(listed.pools, nextDetails);
      this.#publish({
        ...this.#state,
        pools: listed.pools,
        poolDetails: nextDetails,
      });
      this.#schedulePoolPoll(listed.pools);
    } catch {
      // Older servers without /pools return 404; degrade gracefully without affecting workspace rows.
    }
  };

  createPool = async (req: MicroLabCreatePoolRequest): Promise<MicroLabPoolDetail | null> => {
    const handle = this.#handle;
    if (!microLabModule.getSnapshot() || !handle || typeof this.client.createPool !== "function") {
      return null;
    }
    if (req.requested_device === "gpu" && req.partition !== "proxima") {
      this.#publish({
        ...this.#state,
        poolError:
          "GPU execution requires the Proxima GPU partition. CPU-only partitions cannot satisfy forced GPU runs.",
      });
      return null;
    }
    const revision = this.#revision;
    this.#publish({ ...this.#state, poolSubmitting: true, poolError: null });
    try {
      const detail = await this.client.createPool(handle, req);
      if (revision !== this.#revision) return null;
      this.#hasBaselinePools = true;
      this.#knownPools.set(detail.pool_id, {
        status: detail.status,
        failed: detail.failed_tasks,
      });
      const nextPools = [
        detail,
        ...this.#state.pools.filter((p) => p.pool_id !== detail.pool_id),
      ];
      const nextDetails = { ...this.#state.poolDetails, [detail.pool_id]: detail };
      this.#publish({
        ...this.#state,
        poolSubmitting: false,
        poolError: null,
        pools: nextPools,
        poolDetails: nextDetails,
      });
      this.#schedulePoolPoll(nextPools);
      return detail;
    } catch (error) {
      if (revision === this.#revision) {
        const msg =
          error instanceof ControlRoomApiError
            ? error.message
            : "Could not launch parallel sweep pool. Check parameters and quotas.";
        this.#publish({ ...this.#state, poolSubmitting: false, poolError: msg });
      }
      return null;
    }
  };

  controlPool = async (
    poolId: string,
    action: MicroLabPoolControlAction,
  ): Promise<MicroLabPoolDetail | null> => {
    const handle = this.#handle;
    if (!microLabModule.getSnapshot() || !handle || typeof this.client.controlPool !== "function") {
      return null;
    }
    const revision = this.#revision;
    try {
      const detail = await this.client.controlPool(handle, poolId, action);
      if (revision !== this.#revision) return null;
      const nextPools = this.#state.pools.map((p) => (p.pool_id === poolId ? detail : p));
      const nextDetails = { ...this.#state.poolDetails, [poolId]: detail };
      this.#knownPools.set(poolId, { status: detail.status, failed: detail.failed_tasks });
      this.#publish({
        ...this.#state,
        pools: nextPools,
        poolDetails: nextDetails,
      });
      this.#schedulePoolPoll(nextPools);
      return detail;
    } catch (error) {
      if (revision === this.#revision) {
        const msg =
          error instanceof ControlRoomApiError
            ? error.message
            : `Could not ${action} sweep pool.`;
        this.#publish({ ...this.#state, poolError: msg });
      }
      return null;
    }
  };

  retryPool = async (
    poolId: string,
    body: RetryStudySweepCasesRequest = {},
  ): Promise<StudySweepDagRunResponse | null> => {
    const handle = this.#handle;
    if (
      !microLabModule.getSnapshot() ||
      !handle ||
      typeof this.client.retryStudySweepCases !== "function"
    ) {
      return null;
    }
    const revision = this.#revision;
    this.#publish({ ...this.#state, poolError: null });
    try {
      const response = await this.client.retryStudySweepCases(handle, poolId, body);
      if (revision !== this.#revision) return null;
      const detail = response.pool;
      this.#hasBaselinePools = true;
      this.#knownPools.set(detail.pool_id, {
        status: detail.status,
        failed: detail.failed_tasks,
      });
      const nextPools = [
        detail,
        ...this.#state.pools.filter((p) => p.pool_id !== detail.pool_id),
      ];
      const nextDetails = { ...this.#state.poolDetails, [detail.pool_id]: detail };
      this.#publish({
        ...this.#state,
        poolError: null,
        pools: nextPools,
        poolDetails: nextDetails,
      });
      this.#schedulePoolPoll(nextPools);
      toast.success(
        `Retrying failed shards in "${detail.name}"`,
        `Launched selective retry pool (${detail.total_tasks} shards, up to ${detail.max_workers} workers).`,
        {
          dedupeKey: `ml-pool-retry:${detail.pool_id}`,
          source: "resource",
          durationMs: 6_000,
        },
      );
      return response;
    } catch (error) {
      if (revision === this.#revision) {
        const msg =
          error instanceof ControlRoomApiError &&
          error.code === "microlab_study_sweep_run_not_found"
            ? "Selective shard retry is available for pools launched from a Study Sweep DAG (Study → Compute Engine), not legacy manual script template pools."
            : error instanceof ControlRoomApiError
              ? error.message
              : "Could not retry failed sweep shards.";
        this.#publish({ ...this.#state, poolError: msg });
        toast.error("Failed shard retry rejected", msg);
      }
      return null;
    }
  };

  check = () => this.#read("check");

  activate = () => {
    if (this.#handle) void this.check();
    else void this.restore();
  };
  refreshWorkspace = () => this.#read("workspace");
  refreshActivity = async () => {
    clearTimeout(this.#retryTimer);
    this.#retryTimer = undefined;
    await Promise.all([this.refreshWorkspace(), this.queue?.refresh(), this.refreshPools()]);
  };

  // Home and the launcher may be visible together. They share one poller.
  #viewers = 0;
  #timer?: ReturnType<typeof setInterval>;
  #refreshVisible = () => {
    if (this.#state.paused || document.visibilityState === "hidden") return;
    void this.refreshWorkspace();
    void this.refreshPools();
    // Pending connections have their own faster, tab-independent watcher.
    if (!this.queue?.snapshot().waiting.length) void this.queue?.refresh();
  };

  watchActivity() {
    if (++this.#viewers === 1) {
      if (!this.#state.paused) {
        void this.refreshActivity();
      }
      this.#timer = setInterval(this.#refreshVisible, 15_000);
      document.addEventListener("visibilitychange", this.#refreshVisible);
    }
    return () => {
      if (--this.#viewers === 0) {
        clearInterval(this.#timer);
        clearTimeout(this.#retryTimer);
        this.#retryTimer = undefined;
        clearTimeout(this.#poolTimer);
        this.#poolTimer = undefined;
        this.#workspaceAbort?.abort();
        this.#workspaceAbort = undefined;
        document.removeEventListener("visibilitychange", this.#refreshVisible);
      }
    };
  }

  #scheduleBackoffRetry(failures: number, error: unknown) {
    clearTimeout(this.#retryTimer);
    this.#retryTimer = undefined;
    if (
      this.#state.paused ||
      this.#viewers <= 0 ||
      (error instanceof ControlRoomApiError && error.status === 404)
    ) {
      return null;
    }
    const idx = Math.min(Math.max(failures - 1, 0), BACKOFF_SCHEDULE_MS.length - 1);
    const delayMs = BACKOFF_SCHEDULE_MS[idx]!;
    const nextRetryAtMs = Date.now() + delayMs;
    this.#retryTimer = setTimeout(() => {
      this.#retryTimer = undefined;
      if (!this.#state.paused && this.#viewers > 0 && this.#handle) {
        void this.refreshActivity();
      }
    }, delayMs);
    return nextRetryAtMs;
  }

  async #read(operation: "check" | "workspace") {
    const handle = this.#handle;
    const account = this.#state.account;
    if (!microLabModule.getSnapshot() || !handle || !account || this.#state.pending) return;
    if (account.expires_at_ms <= Date.now()) {
      this.#clear(expired);
      return;
    }
    const revision = this.#revision;
    let controller: AbortController | undefined;
    if (operation === "workspace") {
      this.#workspaceAbort?.abort();
      controller = new AbortController();
      this.#workspaceAbort = controller;
    }
    this.#publish({
      ...this.#state,
      account,
      pending: operation,
      error: null,
    });
    try {
      if (operation === "workspace") {
        const workspace =
          this.client.workspace.length >= 2 && controller
            ? await this.client.workspace(handle, controller.signal)
            : await this.client.workspace(handle);
        if (revision !== this.#revision) return;
        const wasDegraded = this.#degradedNotified;
        this.#degradedNotified = false;
        this.#evaluateWorkspaceTransitions(workspace);
        this.#publish({
          ...this.#state,
          account,
          pending: null,
          error: null,
          workspace,
          connectionHealth: this.#state.paused ? "paused" : "healthy",
          outageOrigin: null,
          lastSyncedAtMs: workspace.fetched_at_ms ?? Date.now(),
          nextRetryAtMs: null,
          consecutiveFailures: 0,
        });
        if (wasDegraded) {
          toast.info(
            "MicroLab connection restored",
            "Live workload telemetry is back in sync.",
            {
              dedupeKey: "microlab-connection-restored",
              source: "resource",
              durationMs: 4_500,
            },
          );
        }
        return;
      }
      const verified = await this.client.check(handle);
      if (revision !== this.#revision) return;
      if (verified.user_id !== account.user_id) {
        this.#clear("MicroLab account changed. Sign in again.");
        return;
      }
      this.#accept(handle, verified);
    } catch (error) {
      if (isAbortError(error) || controller?.signal.aborted) {
        if (revision === this.#revision) {
          this.#publish({ ...this.#state, pending: null });
        }
        return;
      }
      if (revision !== this.#revision) return;
      const message = failureMessage(error, operation);
      if (error instanceof ControlRoomApiError && error.code === "microlab_module_disabled") {
        await this.probeDevice();
        if (revision !== this.#revision) return;
        this.#publish({ ...this.#state, account, pending: null, error: null, paused: true, connectionHealth: "paused" });
        return;
      }
      // A Fullmag bearer rejection happens before the MicroLab route runs.
      if (error instanceof ControlRoomApiError && error.code !== "unauthorized" &&
          [401, 403, 409].includes(error.status)) {
        this.#clear(message);
      } else {
        const consecutiveFailures = this.#state.consecutiveFailures + 1;
        const outageOrigin = classifyOutageOrigin(error);
        const nextRetryAtMs =
          operation === "workspace"
            ? this.#scheduleBackoffRetry(consecutiveFailures, error)
            : null;
        if (consecutiveFailures >= 2 && !this.#degradedNotified) {
          this.#degradedNotified = true;
          toast.warning(
            outageOrigin === "local-api"
              ? "Local Fullmag server unreachable"
              : "PCSS MicroLab temporarily unreachable",
            "Retaining last known workloads and retrying automatically.",
            {
              dedupeKey: "microlab-connection-degraded",
              source: "resource",
              durationMs: 8_000,
            },
          );
        }
        // CRITICAL: preserve last known `this.#state.workspace` across transient outages!
        this.#publish({
          ...this.#state,
          account,
          pending: null,
          error: message,
          connectionHealth: this.#state.paused ? "paused" : "degraded",
          outageOrigin,
          consecutiveFailures,
          nextRetryAtMs,
        });
      }
    }
  }

  signOut = async (options?: { readonly forgetHost?: boolean }) => {
    const handle = this.#handle;
    if (!handle) return;
    this.#attempted = true;
    const forgetHost = Boolean(options?.forgetHost);
    this.#clear(null, "logout", false, !forgetHost);
    const revision = this.#revision;
    try {
      if (options?.forgetHost !== undefined) {
        await this.client.signOut(handle, { forgetHost: options.forgetHost });
      } else {
        await this.client.signOut(handle);
      }
      if (revision === this.#revision) {
        this.#clear(null, null, false, !forgetHost);
        await this.#probeAfterProfileChange();
      }
    } catch {
      if (revision === this.#revision) {
        this.#clear(
          "Signed out locally. Fullmag could not confirm removal of the server session.",
          null,
          false,
          !forgetHost,
        );
      }
    }
  };
}

const sessions = new WeakMap<MicroLabClient, AccountSession>();

function forClient(client: MicroLabClient) {
  let session = sessions.get(client);
  if (!session) {
    session = new AccountSession(client);
    sessions.set(client, session);
  }
  return session;
}

export function getMicroLabSessionHandle(client: MicroLabClient | undefined): string | null {
  if (!client) return null;
  return sessions.get(client)?.sessionHandle() ?? null;
}

const noopSubscribe = () => () => {};
const signedOutSnapshot = () => signedOut;

export function useMicroLabSession(client: MicroLabClient | undefined) {
  const session = client ? forClient(client) : null;
  const enabled = useMicroLabEnabled();
  const state = useSyncExternalStore(
    session ? session.subscribe : noopSubscribe,
    session ? session.snapshot : signedOutSnapshot,
    signedOutSnapshot,
  );
  useEffect(() => {
    if (!session) return;
    const controller = new AbortController();
    void session.probeDevice(controller.signal);
    if (enabled) session.activate();
    return () => controller.abort();
  }, [enabled, session]);
  return {
    ...state,
    signIn: session ? session.signIn : async () => { throw new Error("MicroLab unavailable"); },
    resumeWithHostToken: session ? session.resumeWithHostToken : async () => false,
    forgetHostToken: session ? session.forgetHostToken : async () => {},
    updateProfilePreferences: session ? session.updateProfilePreferences : async () => {},
    refreshDevice: session ? session.probeDevice : async () => {},
    check: session ? session.check : async () => {},
    signOut: session ? session.signOut : async () => {},
    setPaused: session ? session.setPaused : () => {},
    togglePaused: session ? session.togglePaused : () => {},
    reconnectNow: session ? session.reconnectNow : () => {},
  };
}

export function useMicroLabWorkspace(client: MicroLabClient) {
  const session = forClient(client);
  const enabled = useMicroLabEnabled();
  const state = useSyncExternalStore(session.subscribe, session.snapshot, () => signedOut);
  const ready = state.account !== null && state.pending !== "check";
  useEffect(() => {
    if (!enabled || state.account !== null) return;
    const controller = new AbortController();
    void session.probeDevice(controller.signal);
    return () => controller.abort();
  }, [enabled, state.account, session]);
  useEffect(() => ready ? session.watchActivity() : undefined, [ready, session]);
  return {
    ...state,
    refresh: session.refreshActivity,
    reconnectNow: session.reconnectNow,
    setPaused: session.setPaused,
    togglePaused: session.togglePaused,
    signIn: session.signIn,
    resumeWithHostToken: session.resumeWithHostToken,
    forgetHostToken: session.forgetHostToken,
    signOut: session.signOut,
    focusWorkload: session.focusWorkload,
    clearInspectTarget: session.clearInspectTarget,
    createPool: session.createPool,
    controlPool: session.controlPool,
    retryPool: session.retryPool,
    refreshPools: session.refreshPools,
    queue: session.queue,
  };
}

// The outer shell survives Home, local sessions and remote tab switches.
// Revalidate the handle on this local API before restoring any workers.
export function useRestoreMicroLab(client: MicroLabClient | undefined) {
  useEffect(() => {
    if (!client?.resumeTarget?.()) return;
    const session = forClient(client);
    const controller = new AbortController();
    const refresh = () => {
      if (document.visibilityState === "hidden") return;
      void session.refreshProfile(controller.signal);
    };
    refresh();
    const timer = window.setInterval(refresh, 15_000);
    window.addEventListener("online", refresh);
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      controller.abort();
      window.clearInterval(timer);
      window.removeEventListener("online", refresh);
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [client]);
}
