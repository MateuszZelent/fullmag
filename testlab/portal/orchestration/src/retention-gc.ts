import { existsSync, lstatSync, readdirSync, rmSync } from "node:fs";
import path from "node:path";

import type { TestLabStore } from "./store.js";

export interface RetentionGcRunOptions {
  readonly nowMs?: number;
  readonly dryRun?: boolean;
  readonly exploratoryMaxAgeDays?: number;
}

export interface RetentionGcReport {
  readonly dry_run: boolean;
  readonly candidate_attempts: string[];
  readonly deleted_bytes: number;
  readonly protected_attempts: number;
}

export interface RetentionGcLoopOptions {
  readonly intervalMs?: number;
  readonly dryRun?: boolean;
  readonly exploratoryMaxAgeDays?: number;
}

const DEFAULT_EXPLORATORY_MAX_AGE_DAYS = 30;
const DAY_MS = 86_400_000;

function measureDirectoryBytesSafe(dirPath: string): number {
  if (!existsSync(dirPath)) return 0;
  let st: ReturnType<typeof lstatSync>;
  try {
    st = lstatSync(dirPath);
  } catch {
    return 0;
  }
  if (st.isSymbolicLink()) return 0;
  if (st.isFile()) return st.size;
  if (!st.isDirectory()) return 0;

  let total = 0;
  let entries: string[];
  try {
    entries = readdirSync(dirPath);
  } catch {
    return 0;
  }
  for (const name of entries) {
    total += measureDirectoryBytesSafe(path.join(dirPath, name));
  }
  return total;
}

/**
 * Automated retention and garbage-collection loop for exploratory attempt artifacts and logs.
 *
 * Defaults to `dryRun: true` and a 30-day threshold for terminal `exploratory` attempts,
 * unconditionally protecting `release_gate`, `pr_gate`, `pinned = 1`, and attempts linked to
 * open `github_issue_links` rows, while always preserving `attempt_numeric_metrics` rows.
 */
export class RetentionGcLoop {
  private readonly store: TestLabStore;
  private readonly artifactsDir: string;
  private readonly defaultDryRun: boolean;
  private readonly defaultExploratoryMaxAgeDays: number;
  private readonly defaultIntervalMs: number;
  private timer: ReturnType<typeof setInterval> | null = null;

  constructor(store: TestLabStore, artifactsDir?: string, options?: RetentionGcLoopOptions) {
    this.store = store;
    this.artifactsDir = path.resolve(artifactsDir ?? store.artifactsDir);
    this.defaultDryRun = options?.dryRun ?? true;
    this.defaultExploratoryMaxAgeDays =
      typeof options?.exploratoryMaxAgeDays === "number" &&
      Number.isFinite(options.exploratoryMaxAgeDays) &&
      options.exploratoryMaxAgeDays >= 0
        ? options.exploratoryMaxAgeDays
        : DEFAULT_EXPLORATORY_MAX_AGE_DAYS;
    this.defaultIntervalMs =
      typeof options?.intervalMs === "number" &&
      Number.isFinite(options.intervalMs) &&
      options.intervalMs >= 1_000
        ? Math.floor(options.intervalMs)
        : 6 * 3600 * 1_000;
  }

  start(intervalMs?: number): void {
    this.stop();
    const effectiveMs =
      typeof intervalMs === "number" && Number.isFinite(intervalMs) && intervalMs >= 1_000
        ? Math.floor(intervalMs)
        : this.defaultIntervalMs;
    this.timer = setInterval(() => {
      try {
        this.runOnce();
      } catch {
        // Defer retry to next GC interval if database or filesystem is transiently busy.
      }
    }, effectiveMs);
    this.timer.unref();
  }

  stop(): void {
    if (this.timer !== null) {
      clearInterval(this.timer);
      this.timer = null;
    }
  }

  runOnce(options?: RetentionGcRunOptions): RetentionGcReport {
    const dryRun = options?.dryRun ?? this.defaultDryRun;
    const nowMs =
      typeof options?.nowMs === "number" && Number.isFinite(options.nowMs)
        ? options.nowMs
        : Date.now();
    const exploratoryMaxAgeDays =
      typeof options?.exploratoryMaxAgeDays === "number" &&
      Number.isFinite(options.exploratoryMaxAgeDays) &&
      options.exploratoryMaxAgeDays >= 0
        ? options.exploratoryMaxAgeDays
        : this.defaultExploratoryMaxAgeDays;

    const cutoffMs = nowMs - exploratoryMaxAgeDays * DAY_MS;
    const rows = this.store.listTerminalAttemptsForRetentionGc();
    const attemptsRoot = path.resolve(this.artifactsDir, "attempts");

    const candidateAttempts: string[] = [];
    let protectedAttempts = 0;

    for (const row of rows) {
      const isProtected =
        row.catalog_tier === "release_gate" ||
        row.catalog_tier === "pr_gate" ||
        row.catalog_tier !== "exploratory" ||
        row.pinned ||
        row.has_open_github_issue;

      if (isProtected) {
        protectedAttempts += 1;
        continue;
      }

      const timestampRaw = row.finished_at ?? row.updated_at ?? row.created_at;
      const finishedMs = Date.parse(timestampRaw);
      if (!Number.isFinite(finishedMs) || finishedMs > cutoffMs) {
        continue;
      }

      const attemptDir = path.resolve(attemptsRoot, row.attempt_id);
      const safeOnDisk =
        attemptDir.startsWith(`${attemptsRoot}${path.sep}`) && existsSync(attemptDir);
      if (row.already_purged && !row.has_artifacts_or_logs && !safeOnDisk) {
        continue;
      }

      candidateAttempts.push(row.attempt_id);
    }

    if (dryRun || candidateAttempts.length === 0) {
      return {
        dry_run: dryRun,
        candidate_attempts: candidateAttempts,
        deleted_bytes: 0,
        protected_attempts: protectedAttempts,
      };
    }

    let deletedBytes = 0;
    for (const attemptId of candidateAttempts) {
      const attemptDir = path.resolve(attemptsRoot, attemptId);
      let diskBytes = 0;
      if (attemptDir.startsWith(`${attemptsRoot}${path.sep}`) && existsSync(attemptDir)) {
        diskBytes = measureDirectoryBytesSafe(attemptDir);
        rmSync(attemptDir, { recursive: true, force: true });
      }
      const dbPurgedBytes = this.store.purgeAttemptArtifactsAndLogsForRetentionGc(
        attemptId,
        diskBytes,
      );
      deletedBytes += diskBytes + dbPurgedBytes;
    }

    return {
      dry_run: false,
      candidate_attempts: candidateAttempts,
      deleted_bytes: deletedBytes,
      protected_attempts: protectedAttempts,
    };
  }
}
