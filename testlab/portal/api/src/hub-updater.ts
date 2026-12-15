import { execFile } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import path from "node:path";
import { promisify } from "node:util";

import type {
  HubBuildMetadata,
  HubUpdaterState,
  HubUpdateSettings,
  HubUpdateStatusSnapshot,
} from "@testlab/contracts";
import { findImpactingFiles, TestLabError, ValidationError, type TestLabStore } from "@testlab/orchestration";

import type { HubUpdaterConfig } from "./config.js";

const execFileAsync = promisify(execFile);
const COMMIT_SHA_RE = /^[0-9a-f]{40}$/i;
const SAFE_TASK_NAME_RE = /^[a-zA-Z0-9._-]+$/;
const HUB_WATCH_PATHS = ["testlab/**"] as const;
const MAX_LOG_TAIL_BYTES = 12 * 1024;
const INSTALL_IN_PROGRESS = "Trwa instalacja Hubu w Windows. Poczekaj na jej zakończenie.";
const ACTIVE_STATES = new Set<HubUpdaterState>([
  "queued",
  "checking",
  "downloading",
  "building",
  "backing_up",
  "swapping",
  "verifying",
]);
// Allow the 60-minute Windows update task plus five minutes of grace.
// Keep the queued-state check in Open-HubInstallLock on the same deadline.
const STALE_ACTIVE_STATE_MS = 65 * 60 * 1000;

interface PersistedUpdateStatusFile {
  state?: HubUpdaterState;
  triggered_by?: string | null;
  started_at?: string | null;
  updated_at?: string | null;
  finished_at?: string | null;
  target_sha?: string | null;
  failed_target_sha?: string | null;
  build_rejected?: boolean;
  error?: string | null;
  backup_path?: string | null;
  scheduler_retry_at?: string;
}

function rejectedHubCommit(status: PersistedUpdateStatusFile): string | null {
  // A slow backup can succeed on a later commit even with identical sources.
  // Only a rollback or an explicit package rejection needs a new Hub diff.
  if (status.state !== "rolled_back" && !(status.state === "failed" && status.build_rejected === true)) return null;
  const sha = status.failed_target_sha ?? status.target_sha;
  return typeof sha === "string" && COMMIT_SHA_RE.test(sha) ? sha.toLowerCase() : null;
}

function interruptedUpdateError(persisted: PersistedUpdateStatusFile): string {
  // The staged build stamp can become visible before loopback or HTTPS is qualified.
  return persisted.error?.trim() ||
    `Poprzednia aktualizacja przerwała się na etapie '${persisted.state}' bez potwierdzenia gotowości HTTPS. Sprawdź updater.log przed ręcznym ponowieniem.`;
}

export type TriggerTaskFn = (taskName: string) => Promise<void>;

export interface HubUpdaterControllerOptions {
  readonly store: TestLabStore;
  readonly repo: string;
  readonly config: HubUpdaterConfig;
  readonly serverStartedAt: string;
  readonly triggerTaskImpl?: TriggerTaskFn;
  readonly platform?: NodeJS.Platform;
  readonly nowMs?: () => number;
}

function readJsonFileSafe<T>(filePath: string): T | null {
  try {
    if (!existsSync(filePath)) return null;
    const raw = readFileSync(filePath, "utf8").replace(/^\uFEFF/, "").trim();
    if (!raw) return null;
    return JSON.parse(raw) as T;
  } catch {
    return null;
  }
}

function writeJsonAtomic(filePath: string, payload: unknown): void {
  const dir = path.dirname(filePath);
  mkdirSync(dir, { recursive: true });
  const tmpPath = `${filePath}.tmp-${process.pid}-${Date.now()}`;
  writeFileSync(tmpPath, `${JSON.stringify(payload, null, 2)}\n`, "utf8");
  renameSync(tmpPath, filePath);
}

function readLogTail(logPath: string, maxBytes = MAX_LOG_TAIL_BYTES): string {
  try {
    if (!existsSync(logPath)) return "";
    const buf = readFileSync(logPath);
    if (buf.length <= maxBytes) {
      return buf.toString("utf8").replace(/^\uFEFF/, "");
    }
    return `…(obcięto starsze wpisy)…\n${buf.subarray(buf.length - maxBytes).toString("utf8")}`;
  } catch {
    return "";
  }
}

// schtasks accepts the root task as one argument without starting PowerShell or loading CIM.
export async function triggerWindowsTask(
  taskName: string,
  run: (file: string, args: string[], options: { timeout: number; windowsHide: boolean }) => Promise<unknown> = execFileAsync,
  systemRoot = process.env.SystemRoot ?? process.env.WINDIR,
): Promise<void> {
  if (!SAFE_TASK_NAME_RE.test(taskName)) {
    throw new ValidationError("Nieprawidłowa nazwa zadania harmonogramu.");
  }
  if (!systemRoot || !path.win32.isAbsolute(systemRoot)) {
    throw new ValidationError("Nie można ustalić katalogu systemowego Windows.");
  }
  await run(path.win32.join(systemRoot, "System32", "schtasks.exe"), ["/Run", "/TN", "\\" + taskName], {
    timeout: 60_000,
    windowsHide: true,
  });
}

function isSchedulerTimeout(error: unknown): boolean {
  return error instanceof Error &&
    (("killed" in error && error.killed === true) || ("code" in error && error.code === "ETIMEDOUT"));
}

export class HubUpdaterController {
  private readonly store: TestLabStore;
  private readonly repo: string;
  private readonly config: HubUpdaterConfig;
  private readonly serverStartedAt: string;
  private readonly triggerTaskImpl: TriggerTaskFn;
  private readonly platform: NodeJS.Platform;
  private readonly nowMs: () => number;

  constructor(options: HubUpdaterControllerOptions) {
    this.store = options.store;
    this.repo = options.repo;
    this.config = options.config;
    this.serverStartedAt = options.serverStartedAt;
    this.triggerTaskImpl = options.triggerTaskImpl ?? triggerWindowsTask;
    this.platform = options.platform ?? process.platform;
    this.nowMs = options.nowMs ?? (() => Date.now());
  }

  get isSupported(): boolean {
    if (!this.config.enabled || !this.config.taskName) return false;
    if (!SAFE_TASK_NAME_RE.test(this.config.taskName)) return false;
    // On non-Windows hosts, allow only when a custom test trigger is explicitly injected.
    if (this.platform !== "win32" && this.triggerTaskImpl === triggerWindowsTask) {
      return false;
    }
    return true;
  }

  private getUnsupportedReason(): string | null {
    if (this.isSupported) return null;
    if (!this.config.enabled || !this.config.taskName) {
      return "Automatyczny aktualizator Hubu nie jest zarejestrowany. Uruchom jednorazowo install-hub.ps1 jako Administrator, aby zarejestrować zadanie FullMagValid-Updater.";
    }
    if (this.platform !== "win32") {
      return "Samodzielna aktualizacja Hubu przez harmonogram zadań jest dostępna wyłącznie w natywnej instalacji Windows.";
    }
    return "Nieprawidłowa konfiguracja zadania aktualizatora.";
  }

  readInstalledBuild(): HubBuildMetadata {
    const parsed = readJsonFileSafe<Partial<HubBuildMetadata>>(this.config.buildFilePath);
    const sha =
      typeof parsed?.commit_sha === "string" && COMMIT_SHA_RE.test(parsed.commit_sha.trim())
        ? parsed.commit_sha.trim().toLowerCase()
        : null;
    return {
      commit_sha: sha,
      branch: typeof parsed?.branch === "string" && parsed.branch.trim() ? parsed.branch.trim() : null,
      source: typeof parsed?.source === "string" && parsed.source.trim() ? parsed.source.trim() : null,
      built_at: typeof parsed?.built_at === "string" && parsed.built_at.trim() ? parsed.built_at.trim() : null,
      previous_commit_sha:
        typeof parsed?.previous_commit_sha === "string" && COMMIT_SHA_RE.test(parsed.previous_commit_sha.trim())
          ? parsed.previous_commit_sha.trim().toLowerCase()
          : null,
    };
  }

  getInstalledCommitSha(): string | null {
    return this.readInstalledBuild().commit_sha;
  }

  getUpdateDiffBaseShas(): string[] {
    return [this.getInstalledCommitSha(), rejectedHubCommit(this.readPersistedStatus())].filter(
      (sha) => sha !== null,
    );
  }

  // A partial GitHub comparison remains eligible for a full local comparison. This also
  // works with older provisioners that publish snapshots but cannot handle fast RPC.
  getPendingGitComparisons(): Array<{ base_sha: string; head_sha: string }> {
    const head = this.store.getRemoteRef(this.config.targetBranch)?.commit_sha.toLowerCase();
    if (!head) return [];
    return [...new Set(this.getUpdateDiffBaseShas())]
      .filter(base => {
        if (base === head) return false;
        const diff = this.store.getCommitDiff(base, head);
        return !diff || diff.status === "unknown";
      })
      .map(base => ({ base_sha: base, head_sha: head }));
  }

  readSettings(): HubUpdateSettings {
    const parsed = readJsonFileSafe<Partial<HubUpdateSettings>>(this.config.settingsFilePath);
    return {
      auto_update_enabled: Boolean(parsed?.auto_update_enabled),
      auto_update_only_when_idle:
        parsed?.auto_update_only_when_idle === undefined ? true : Boolean(parsed.auto_update_only_when_idle),
    };
  }

  updateSettings(patch: Partial<HubUpdateSettings>): HubUpdateStatusSnapshot {
    const current = this.readSettings();
    const next: HubUpdateSettings = {
      auto_update_enabled:
        typeof patch.auto_update_enabled === "boolean"
          ? patch.auto_update_enabled
          : current.auto_update_enabled,
      auto_update_only_when_idle:
        typeof patch.auto_update_only_when_idle === "boolean"
          ? patch.auto_update_only_when_idle
          : current.auto_update_only_when_idle,
    };
    writeJsonAtomic(this.config.settingsFilePath, next);
    return this.getStatus();
  }

  private readPersistedStatus(): PersistedUpdateStatusFile {
    return readJsonFileSafe<PersistedUpdateStatusFile>(this.config.statusFilePath) ?? {};
  }

  private liveDeployment(): "install" | "update" | null {
    if (this.platform !== "win32" || !this.config.dataRoot) return null;
    const lock = readJsonFileSafe<{ operation?: string; pid?: number }>(
      path.join(this.config.dataRoot, "data", "update.lock"),
    );
    if ((lock?.operation !== "install" && lock?.operation !== "update") ||
        !Number.isSafeInteger(lock.pid) || !lock.pid || lock.pid < 1) return null;
    try {
      process.kill(lock.pid, 0); // Probe only. A stale PID file must not disable self-update.
      return lock.operation;
    } catch (error) {
      return (error as NodeJS.ErrnoException).code === "EPERM" ? lock.operation : null;
    }
  }

  private isSchedulerRetryDue(status: PersistedUpdateStatusFile): boolean {
    return status.state === "queued" && status.triggered_by === "auto-updater" &&
      typeof status.scheduler_retry_at === "string" && Date.parse(status.scheduler_retry_at) <= this.nowMs();
  }

  private isPersistedActive(persisted: PersistedUpdateStatusFile): boolean {
    if (!persisted.state || !ACTIVE_STATES.has(persisted.state) || this.isSchedulerRetryDue(persisted)) return false;
    // A phase transition does not restart the Windows task's overall execution limit.
    const stampRaw = persisted.started_at ?? persisted.updated_at;
    if (!stampRaw) return false;
    const stampMs = Date.parse(stampRaw);
    if (!Number.isFinite(stampMs)) return false;
    return this.nowMs() - stampMs < STALE_ACTIVE_STATE_MS;
  }

  private isPersistedStaleActive(persisted: PersistedUpdateStatusFile): boolean {
    return Boolean(persisted.state && ACTIVE_STATES.has(persisted.state) &&
      !this.isSchedulerRetryDue(persisted) && !this.isPersistedActive(persisted));
  }

  getStatus(): HubUpdateStatusSnapshot {
    const build = this.readInstalledBuild();
    const settings = this.readSettings();
    const persisted = this.readPersistedStatus();
    const statusSnap = this.store.getStatusSnapshot(this.serverStartedAt);
    const queuePending = statusSnap.counts.queue_pending;
    const queueRunning = statusSnap.counts.queue_running + statusSnap.counts.queue_reconciling;
    const queueBusy = queuePending > 0 || queueRunning > 0;

    const remoteRef = this.store.getRemoteRef(this.config.targetBranch);
    const remoteSha = remoteRef?.commit_sha?.toLowerCase() ?? null;
    const installedSha = build.commit_sha;

    let diffStatus: HubUpdateStatusSnapshot["diff_status"] = null;
    let commitsBehind: number | null = null;
    let testlabFilesChanged: string[] = [];
    let testlabFilesChangedTotal = 0;
    let updateAvailable = false;
    let autoUpdateEligible = false;
    let updateReason = "Brak danych o aktualnym remote HEAD — uruchom synchronizację remote.";

    if (!remoteSha) {
      updateReason = `Brak zsynchronizowanego origin/${this.config.targetBranch} — kliknij odświeżanie remote.`;
    } else if (!installedSha) {
      updateAvailable = true;
      autoUpdateEligible = false;
      updateReason = `Zainstalowany Hub nie ma stempla commita (.hub-build.json). Możesz ręcznie zaktualizować do origin/${this.config.targetBranch} (${remoteSha.slice(0, 8)}).`;
    } else if (installedSha === remoteSha) {
      diffStatus = "identical";
      commitsBehind = 0;
      updateAvailable = false;
      autoUpdateEligible = false;
      updateReason = `Zapisany commit Huba jest zgodny z origin/${this.config.targetBranch} (${installedSha.slice(0, 8)}).`;
    } else {
      const diff = this.store.getCommitDiff(installedSha, remoteSha);
      const onTargetBranch = !build.branch || build.branch === this.config.targetBranch;
      if (!diff) {
        diffStatus = "unknown";
        updateAvailable = onTargetBranch;
        autoUpdateEligible = false;
        updateReason = onTargetBranch
          ? `Hub pobiera listę zmian między ${installedSha.slice(0, 8)} a origin/${this.config.targetBranch} (${remoteSha.slice(0, 8)}).`
          : `Hub działa z gałęzi roboczej '${build.branch}' (${installedSha.slice(0, 8)}). Auto-aktualizacja aktywuje się po scaleniu do '${this.config.targetBranch}'.`;
      } else {
        diffStatus = diff.status;
        commitsBehind = diff.ahead_by;
        const impacted = findImpactingFiles(diff.changed_files, HUB_WATCH_PATHS);
        testlabFilesChangedTotal = impacted.length;
        testlabFilesChanged = impacted.slice(0, 30);

        if (!onTargetBranch || diff.status === "behind" || diff.status === "diverged") {
          updateAvailable = false;
          autoUpdateEligible = false;
          updateReason = !onTargetBranch
            ? `Hub działa z gałęzi roboczej '${build.branch}' (${installedSha.slice(0, 8)}) względem origin/${this.config.targetBranch} (${remoteSha.slice(0, 8)}). Możesz ręcznie przełączyć na origin/${this.config.targetBranch}; auto-aktualizacja nie cofnie gałęzi roboczej.`
            : `Zainstalowany commit (${installedSha.slice(0, 8)}) jest '${diff.status}' względem origin/${this.config.targetBranch} (${remoteSha.slice(0, 8)}) — auto-aktualizacja wstrzymana, aby uniknąć cofnięcia wersji.`;
        } else if (diff.status === "ahead") {
          if (impacted.length > 0) {
            updateAvailable = true;
            autoUpdateEligible = true;
            updateReason = `Zmiany na origin/${this.config.targetBranch} obejmują pliki Hubu w katalogu testlab/.`;
          } else {
            updateAvailable = false;
            autoUpdateEligible = false;
            updateReason = `Nowe commity na origin/${this.config.targetBranch} (${diff.ahead_by}) nie dotyczą katalogu testlab/ — aktualizacja Hubu nie jest potrzebna.`;
          }
        } else {
          // A partial list cannot establish whether the Hub should update.
          updateAvailable = true;
          autoUpdateEligible = false;
          updateReason = `Automatyczna aktualizacja czeka na pełną listę zmian na origin/${this.config.targetBranch}. Jeśli ten stan się utrzymuje, sprawdź połączenie stacji roboczej z Hubem i dostęp do repozytorium.`;
        }
      }
    }

    // The installed-to-head diff still includes the rejected build.
    // Require a second, complete comparison before automatically deploying again.
    const rejectedSha = rejectedHubCommit(persisted);
    if (autoUpdateEligible && remoteSha && rejectedSha) {
      const sinceRejection = this.store.getCommitDiff(rejectedSha, remoteSha);
      autoUpdateEligible =
        sinceRejection?.status === "ahead" &&
        findImpactingFiles(sinceRejection.changed_files, HUB_WATCH_PATHS).length > 0;
      if (!autoUpdateEligible) {
        const reason = persisted.state === "rolled_back" ? "Po wycofaniu" : "Po błędzie budowania";
        updateReason = `${reason} wersji ${rejectedSha.slice(0, 8)} Hub czeka na potwierdzoną zmianę w testlab/. Możesz ponowić aktualizację ręcznie.`;
      }
    }

    const deployment = this.liveDeployment();
    const installing = deployment === "install";
    const inProgress = this.isPersistedActive(persisted) || deployment !== null;
    if (installing) {
      autoUpdateEligible = false;
      updateReason = INSTALL_IN_PROGRESS;
    }
    const staleActive = deployment === null && this.isPersistedStaleActive(persisted);
    const updaterState: HubUpdaterState = installing
      ? "verifying"
      : staleActive
        ? "failed"
        : this.isSchedulerRetryDue(persisted) && !deployment ? "idle" : (persisted.state ?? "idle");
    const effectiveFailedTargetSha = staleActive
      ? (persisted.target_sha?.toLowerCase() ?? persisted.failed_target_sha ?? null)
      : (persisted.failed_target_sha ?? null);
    const effectiveError = staleActive ? interruptedUpdateError(persisted) : (persisted.error ?? null);

    return {
      supported: this.isSupported,
      unsupported_reason: this.getUnsupportedReason(),
      updater_task_name: this.config.taskName,
      target_branch: this.config.targetBranch,
      repo: this.repo,
      installed_commit_sha: installedSha,
      installed_branch: build.branch,
      installed_source: build.source,
      installed_built_at: build.built_at,
      remote_commit_sha: remoteSha,
      remote_commit_date: remoteRef?.commit_date ?? null,
      remote_commit_title: remoteRef?.commit_title ?? null,
      diff_status: diffStatus,
      commits_behind: commitsBehind,
      testlab_files_changed: testlabFilesChanged,
      testlab_files_changed_total: testlabFilesChangedTotal,
      update_available: updateAvailable,
      auto_update_eligible: autoUpdateEligible,
      update_reason: updateReason,
      queue_busy: queueBusy,
      queue_pending: queuePending,
      queue_running: queueRunning,
      auto_update_enabled: settings.auto_update_enabled,
      auto_update_only_when_idle: settings.auto_update_only_when_idle,
      updater_state: updaterState,
      in_progress: inProgress,
      triggered_by: persisted.triggered_by ?? null,
      last_started_at: persisted.started_at ?? null,
      last_finished_at: persisted.finished_at ?? null,
      last_target_sha: persisted.target_sha ?? null,
      last_failed_target_sha: effectiveFailedTargetSha,
      last_error: effectiveError,
      last_backup_path: persisted.backup_path ?? null,
      log_tail: readLogTail(this.config.logFilePath),
    };
  }

  async triggerUpdate(actorLogin: string): Promise<HubUpdateStatusSnapshot> {
    if (!this.isSupported || !this.config.taskName) {
      throw new TestLabError(
        501,
        "HUB_UPDATER_NOT_SUPPORTED",
        this.getUnsupportedReason() ?? "Aktualizator Hubu nie jest dostępny w tym środowisku.",
      );
    }

    const current = this.readPersistedStatus();
    const deployment = this.liveDeployment();
    if (deployment) {
      throw new TestLabError(409, "HUB_UPDATE_IN_PROGRESS",
        deployment === "install" ? INSTALL_IN_PROGRESS : "Trwa aktualizacja Hubu w Windows.");
    }
    if (this.isPersistedActive(current)) {
      throw new TestLabError(
        409,
        "HUB_UPDATE_IN_PROGRESS",
        `Aktualizacja Hubu jest już w toku (etap: ${current.state}).`,
      );
    }

    const nowIso = new Date(this.nowMs()).toISOString();
    const remoteSha = this.store.getRemoteRef(this.config.targetBranch)?.commit_sha?.toLowerCase() ?? null;
    const queuedState: PersistedUpdateStatusFile = {
      state: "queued",
      triggered_by: actorLogin,
      started_at: nowIso,
      updated_at: nowIso,
      finished_at: null,
      target_sha: remoteSha,
      failed_target_sha: current.failed_target_sha ?? null,
      error: null,
      backup_path: current.backup_path ?? null,
    };
    writeJsonAtomic(this.config.statusFilePath, queuedState);
    // The installer checks for queued requests after taking the lock. Check the
    // other side of that race before dispatching a task that could never start.
    const owner = this.liveDeployment();
    if (owner === "update") return this.getStatus();
    if (owner === "install") {
      writeJsonAtomic(this.config.statusFilePath, current.state ? current : {
        ...queuedState,
        state: "idle",
        triggered_by: null,
        started_at: null,
        target_sha: null,
      });
      throw new TestLabError(409, "HUB_UPDATE_IN_PROGRESS", INSTALL_IN_PROGRESS);
    }

    try {
      await this.triggerTaskImpl(this.config.taskName);
    } catch (err) {
      // A late process error must never overwrite the updater's own progress or final verdict.
      const observed = this.readPersistedStatus();
      if (this.liveDeployment() === "update" || observed.state !== "queued" ||
          observed.started_at !== nowIso || observed.target_sha !== remoteSha ||
          observed.triggered_by !== actorLogin) {
        return this.getStatus();
      }
      const ended = this.nowMs();
      const endedIso = new Date(ended).toISOString();
      const retryLater = actorLogin === "auto-updater" && remoteSha && isSchedulerTimeout(err) &&
        !(this.isSchedulerRetryDue(current) && current.target_sha === remoteSha);
      const message = isSchedulerTimeout(err)
        ? "Harmonogram Windows nie potwierdził uruchomienia aktualizatora w ciągu 60 sekund."
        : "Nie udało się uruchomić zadania '" + this.config.taskName + "'. " +
          (err instanceof Error ? err.message : String(err));
      // Leave the original queued request in place for a delayed Windows task. It still
      // needs the target SHA and the idle-queue guard before switching directories.
      writeJsonAtomic(this.config.statusFilePath, retryLater ? {
        ...queuedState,
        updated_at: endedIso,
        scheduler_retry_at: new Date(ended + 120_000).toISOString(),
        error: message + " Hub ponowi próbę raz, najwcześniej za 2 minuty.",
      } : {
        ...queuedState,
        state: "failed",
        updated_at: endedIso,
        finished_at: endedIso,
        failed_target_sha: remoteSha,
        error: message,
      });
      throw new TestLabError(500, "HUB_UPDATE_TRIGGER_FAILED", message);
    }

    return this.getStatus();
  }

  /**
   * Called after each completed remote sync cycle. Triggers automatic Hub self-update ONLY when:
   * - updater is supported and auto_update_enabled is explicitly turned on by admin,
   * - the target branch has testlab changes since installation and any rejected build,
   * - no update is currently running,
   * - queue is idle (when auto_update_only_when_idle=true),
   * - this exact target SHA has not already failed/rolled back (prevents retry loops).
   */
  async maybeAutoUpdate(): Promise<{ triggered: boolean; reason: string }> {
    if (!this.isSupported) return { triggered: false, reason: "unsupported" };
    if (this.liveDeployment()) return { triggered: false, reason: "in_progress" };

    const persisted = this.readPersistedStatus();
    if (this.isPersistedStaleActive(persisted)) {
      const nowIso = new Date(this.nowMs()).toISOString();
      writeJsonAtomic(this.config.statusFilePath, {
        ...persisted,
        state: "failed",
        updated_at: nowIso,
        finished_at: nowIso,
        failed_target_sha: persisted.target_sha?.toLowerCase() ?? persisted.failed_target_sha ?? null,
        error: interruptedUpdateError(persisted),
      });
    }

    const snap = this.getStatus();
    if (!snap.supported) return { triggered: false, reason: "unsupported" };
    if (!snap.auto_update_enabled) return { triggered: false, reason: "disabled" };
    if (snap.in_progress) return { triggered: false, reason: "in_progress" };
    if (snap.last_failed_target_sha && snap.last_failed_target_sha.toLowerCase() === snap.remote_commit_sha) {
      return { triggered: false, reason: "previously_failed_sha" };
    }
    if (!snap.auto_update_eligible || !snap.remote_commit_sha) {
      return { triggered: false, reason: "not_eligible" };
    }
    if (snap.auto_update_only_when_idle && snap.queue_busy) {
      return { triggered: false, reason: "queue_busy" };
    }
    await this.triggerUpdate("auto-updater");
    return { triggered: true, reason: `triggered:${snap.remote_commit_sha.slice(0, 8)}` };
  }
}
