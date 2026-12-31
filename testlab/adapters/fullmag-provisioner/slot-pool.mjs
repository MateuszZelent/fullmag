/**
 * Managed bounded worktree & Docker Compose slot pool (`valid-slot-1..K`) for FullMagValid v4.
 *
 * Governance & Zero-Leak Contract (`AGENTS.md`, `Spec §2.2, §7.1`):
 * - Maintains a fixed bounded pool `valid-slot-1 .. valid-slot-K` (`K = clamp(maxSlots, 2, 6)`),
 *   under `<projectRoot>/worktrees/valid-slot-<k>`. The storage registry pins the Compose project.
 * - Registers every prepared worktree via `scripts/fullmag_storage.py register`.
 * - Launches services exclusively via `scripts/docker_dev.py up` (`--headless` when `!needsUi`,
 *   or full stack during UI runs and `WARM_IDLE -> PROMOTING_FRONTEND` promotion).
 * - Disk pressure blocks new preparation. Healthy warm slots and all shared resources are preserved.
 * - Evicts slots exclusively via `scripts/worktree_lifecycle.py close --remove-worktree --allow-unmerged`
 *   (NEVER `git worktree remove --force`), quarantining blocked slots as `quarantined_blocked`.
 */
import { execFile, spawn } from "node:child_process";
import { existsSync, lstatSync, readFileSync } from "node:fs";
import path from "node:path";

export const DEFAULT_MIN_FREE_BYTES = 20 * 1024 ** 3; // 20 GiB
export const DEFAULT_MAX_USED_PCT = 90;
export const DEFAULT_IDLE_TTL_MS = 8 * 60 * 60 * 1000; // 8 hours
export const DEFAULT_RELEASE_PROBE_RETRIES = 4;
export const DEFAULT_RELEASE_PROBE_RETRY_DELAY_MS = 4_000;

const COMMIT_SHA_RE = /^[0-9a-f]{40}$/i;
const MAX_CAPTURE_CHARS = 256 * 1024;
const ANSI_ESCAPE_RE = /\x1B(?:[@-Z\\-_]|\[[0-?]*[ -/]*[@-~]|\][^\x07]*(?:\x07|\x1B\\))/g;
const PNPM_PROGRESS_RE = /^(?:.*\s*\|\s*)?(?:Progress:\s+resolved\b|Packages:\s+[+-]\d+|Downloading\b|\.\.\.)/i;
const DOCKER_DAEMON_RETRYABLE_RE = /Error response from daemon:\s*(?:No such container|container\s+.*is not running)/i;
const ERROR_LINE_RE = /^(?:error:|traceback\b|fatal:|failed\b)/i;

/**
 * Strips ANSI control codes and carriage-return progress overwrites from a build log line.
 *
 * @param {string} raw
 * @returns {string}
 */
export function sanitizeBuildLogLine(raw) {
  const stripped = String(raw ?? "").replace(ANSI_ESCAPE_RE, "");
  const segments = stripped.split("\r");
  let chosen = "";
  for (let i = segments.length - 1; i >= 0; i -= 1) {
    const candidate = segments[i].trimEnd();
    if (candidate.trim().length > 0) {
      chosen = candidate;
      break;
    }
  }
  if (!chosen) return "";
  return chosen.length > 1000 ? `${chosen.slice(0, 999)}…` : chosen;
}

function formatElapsedDuration(elapsedMs) {
  const totalSec = Math.max(0, Math.round(elapsedMs / 1000));
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  return mins > 0 ? `${mins}m ${secs}s` : `${secs}s`;
}

/**
 * Tails `docker logs -f --since <sinceIso>` for a slot's backend (and optional frontend)
 * containers while `docker_dev.py up` runs, throttling noisy progress spam and emitting
 * periodic heartbeats when containers stay quiet.
 *
 * @param {{
 *   composeProject: string;
 *   needsUi?: boolean;
 *   sinceIso?: string;
 *   onLog?: (line: string, stream?: string) => void;
 *   spawnImpl?: typeof spawn;
 *   pollIntervalMs?: number;
 *   heartbeatIntervalMs?: number;
 *   pnpmThrottleMs?: number;
 *   now?: () => number;
 * }} options
 * @returns {{ markActivity: () => void; stop: () => void }}
 */
export function startSlotContainerLogTailer({
  composeProject,
  needsUi = true,
  sinceIso,
  onLog,
  spawnImpl = spawn,
  pollIntervalMs = 2_000,
  heartbeatIntervalMs = 30_000,
  pnpmThrottleMs = 10_000,
  now = () => Date.now(),
}) {
  if (!composeProject || typeof onLog !== "function") {
    return { markActivity() {}, stop() {} };
  }

  const startedAtMs = now();
  let lastEmittedAtMs = startedAtMs;
  let lastPnpmProgressAtMs = -Infinity;
  let stopped = false;

  const safeEmit = (line, stream = "build") => {
    if (stopped || !line) return;
    lastEmittedAtMs = now();
    try {
      onLog(line, stream);
    } catch {
      // Never break container log tailing if a callback throws.
    }
  };

  const baseSince =
    typeof sinceIso === "string" && sinceIso.trim()
      ? sinceIso.trim()
      : new Date(startedAtMs).toISOString();

  const targets = [
    { name: `${composeProject}-backend-1`, tag: "BACKEND", sinceIso: baseSince, child: null, attached: false, seenLine: false },
    ...(needsUi
      ? [{ name: `${composeProject}-frontend-1`, tag: "FRONTEND", sinceIso: baseSince, child: null, attached: false, seenLine: false }]
      : []),
  ];
  const killTimers = new Set();

  const handleLine = (target, rawLine) => {
    const clean = sanitizeBuildLogLine(rawLine);
    if (!clean) return;
    if (DOCKER_DAEMON_RETRYABLE_RE.test(clean)) return;
    target.seenLine = true;
    if (PNPM_PROGRESS_RE.test(clean)) {
      const currentMs = now();
      if (currentMs - lastPnpmProgressAtMs < pnpmThrottleMs) {
        return;
      }
      lastPnpmProgressAtMs = currentMs;
    }
    safeEmit(`[${target.tag}] ${clean}`, "build");
  };

  const attachTarget = (target) => {
    if (stopped || target.attached) return;
    let child;
    try {
      child = spawnImpl("docker", ["logs", "-f", "--since", target.sinceIso, target.name], {
        stdio: ["ignore", "pipe", "pipe"],
      });
    } catch {
      return;
    }
    target.attached = true;
    target.child = child;
    let outRem = "";
    let errRem = "";

    const pumpChunk = (rem, chunk) => {
      const combined = rem + chunk.toString("utf8");
      const parts = combined.split("\n");
      let nextRem = parts.pop() ?? "";
      for (const part of parts) {
        handleLine(target, part);
      }
      if (nextRem.length > 8192) {
        handleLine(target, nextRem);
        nextRem = "";
      }
      return nextRem;
    };

    child.stdout?.on("data", (chunk) => {
      outRem = pumpChunk(outRem, chunk);
    });
    child.stderr?.on("data", (chunk) => {
      errRem = pumpChunk(errRem, chunk);
    });

    const cleanupChild = () => {
      if (outRem) {
        handleLine(target, outRem);
        outRem = "";
      }
      if (errRem) {
        handleLine(target, errRem);
        errRem = "";
      }
      if (target.child === child) {
        target.child = null;
        target.attached = false;
        if (target.seenLine) {
          target.sinceIso = new Date(now()).toISOString();
        }
      }
    };

    child.on("close", cleanupChild);
    child.on("error", cleanupChild);
  };

  const pollAll = () => {
    if (stopped) return;
    for (const target of targets) {
      if (!target.attached) {
        attachTarget(target);
      }
    }
  };

  pollAll();
  const pollTimer = pollIntervalMs > 0 ? setInterval(pollAll, pollIntervalMs) : null;
  pollTimer?.unref?.();

  const heartbeatTimer =
    heartbeatIntervalMs > 0
      ? setInterval(() => {
          if (stopped) return;
          const currentMs = now();
          if (currentMs - lastEmittedAtMs >= heartbeatIntervalMs) {
            const elapsed = formatElapsedDuration(currentMs - startedAtMs);
            safeEmit(
              `[PROVISIONER] Budowanie i start kontenerów ${composeProject} w toku (upłynęło ${elapsed})...`,
              "build",
            );
          }
        }, Math.min(heartbeatIntervalMs, 10_000))
      : null;
  heartbeatTimer?.unref?.();

  return {
    markActivity() {
      lastEmittedAtMs = now();
    },
    stop() {
      if (stopped) return;
      stopped = true;
      if (pollTimer) clearInterval(pollTimer);
      if (heartbeatTimer) clearInterval(heartbeatTimer);
      for (const target of targets) {
        const child = target.child;
        target.child = null;
        target.attached = false;
        if (!child) continue;
        try {
          child.kill("SIGTERM");
        } catch {
          // Process may have already exited.
        }
        const killTimer = setTimeout(() => {
          killTimers.delete(killTimer);
          try {
            child.kill("SIGKILL");
          } catch {
            // Process already exited.
          }
        }, 1500);
        killTimer.unref?.();
        killTimers.add(killTimer);
        const clearKill = () => {
          clearTimeout(killTimer);
          killTimers.delete(killTimer);
        };
        child.once?.("close", clearKill);
        child.once?.("error", clearKill);
      }
    },
  };
}

export class SlotPoolError extends Error {
  /**
   * @param {string} code
   * @param {string} message
   */
  constructor(code, message) {
    super(`[${code}] ${message}`);
    this.name = "SlotPoolError";
    this.code = code;
  }
}

// The logical slot name is stable. Only the registered worktree ID (including its
// path digest) identifies the Compose backend created by docker_dev.py.
function registeredProject(slot, result, restarting = false) {
  try {
    if (result.exitCode !== 0 || result.stdoutTruncated) throw new Error();
    const layout = JSON.parse(result.stdout);
    const id = layout.worktree_id;
    if (layout.repo_root !== slot.worktreePath || typeof id !== "string" ||
        !new RegExp("^" + slot.slotId + "-[0-9a-f]{16}$").test(id)) throw new Error();
    let record = layout;
    if (restarting) {
      if (!path.isAbsolute(layout.storage_root)) throw new Error();
      const index = path.join(layout.storage_root, "index");
      const file = path.join(index, id + ".json");
      if (!lstatSync(index).isDirectory() || !lstatSync(file).isFile()) throw new Error();
      record = JSON.parse(readFileSync(file, "utf8"));
    }
    if (record.worktree_id !== id || record.repo_root !== slot.worktreePath ||
        record.task_id !== slot.slotId || record.owner !== "fullmagvalid" || record.state !== "active") {
      throw new Error();
    }
    return "fullmag-worktree-" + id;
  } catch {
    throw new SlotPoolError("INVALID_SLOT_IDENTITY", `Nie potwierdzono przypisania slotu ${slot.slotId} w rejestrze Fullmaga.`);
  }
}

/**
 * Parses POSIX `df -Pk` output (including wrapped long filesystem lines) into `{ freeBytes, usedPct }`.
 *
 * @param {string} stdout
 * @returns {{ freeBytes: number; usedPct: number }}
 */
export function parseDfPkOutput(stdout) {
  const lines = String(stdout || "")
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  if (lines.length < 2) {
    throw new SlotPoolError("DISK_PROBE_PARSE_ERROR", "Brak wierszy danych w wyjściu 'df -Pk'.");
  }

  // POSIX `df -Pk` data columns end with: <1024-blocks> <Used> <Available> <Capacity>% <Mounted on>
  const dataLines = lines.slice(1).join(" ");
  const match = dataLines.match(/(\d+)\s+(\d+)\s+(\d+)\s+(\d+)%\s+\S+\s*$/);
  if (!match) {
    throw new SlotPoolError(
      "DISK_PROBE_PARSE_ERROR",
      `Nie udało się odczytać wolnego miejsca z wyjścia 'df -Pk': ${lines.at(-1)}`,
    );
  }

  const availKb = Number(match[3]);
  const usedPct = Number(match[4]);
  if (!Number.isFinite(availKb) || !Number.isFinite(usedPct)) {
    throw new SlotPoolError("DISK_PROBE_PARSE_ERROR", "Nieprawidłowe wartości liczbowe w wyjściu 'df -Pk'.");
  }

  return {
    freeBytes: availKb * 1024,
    usedPct,
  };
}

function resolveExistingAncestor(targetPath) {
  let current = path.resolve(targetPath);
  while (!existsSync(current)) {
    const parent = path.dirname(current);
    if (parent === current) break;
    current = parent;
  }
  return current;
}

/**
 * Default POSIX `df -Pk` disk headroom probe.
 *
 * @param {string} targetPath
 * @returns {Promise<{ freeBytes: number; usedPct: number }>}
 */
export function defaultDiskProbe(targetPath) {
  const probeTarget = resolveExistingAncestor(targetPath);
  return new Promise((resolve, reject) => {
    execFile("df", ["-Pk", probeTarget], { encoding: "utf8", timeout: 8000 }, (err, stdout, stderr) => {
      if (err) {
        reject(
          new SlotPoolError(
            "DISK_PROBE_FAILED",
            `Błąd odczytu 'df -Pk ${probeTarget}': ${(stderr || err.message || "").trim()}`,
          ),
        );
        return;
      }
      try {
        resolve(parseDfPkOutput(stdout));
      } catch (parseErr) {
        reject(parseErr);
      }
    });
  });
}

/**
 * A slot needs space for the checkout and the engine. A healthy sample is
 * never a grant. docker_dev.py retains its independent check before writing.
 */
export async function managedDiskProbe(mainRepo, projectRoot, execCommand = defaultExecCommand, hostProbe = defaultDiskProbe) {
  const unknown = () => new SlotPoolError("DISK_PROBE_UNKNOWN", "Brak wiarygodnego pomiaru miejsca dla silnika.");
  const result = await execCommand("python3", ["-B", "scripts/docker_storage_inventory.py", "--engine-capacity"],
    { cwd: mainRepo, timeoutMs: 30_000 });
  if (result?.exitCode !== 0 || result.stdoutTruncated || typeof result.stdout !== "string" ||
      result.stdout.length > 4096) throw unknown();
  let report;
  try {
    report = JSON.parse(result.stdout);
  } catch {
    throw unknown();
  }
  if (report?.schema !== "fullmag.engine-capacity.v1" || report.authorizes_writes !== false ||
      typeof report.store_sha256 !== "string" || !/^[a-f0-9]{64}$/.test(report.store_sha256)) throw unknown();
  const host = await hostProbe(projectRoot);
  if (!Number.isSafeInteger(host?.freeBytes) || host.freeBytes < 0 ||
      !Number.isFinite(host.usedPct) || host.usedPct < 0 || host.usedPct > 100) throw unknown();
  const graph = report.graph;
  // A Docker VM is measured inside the launcher, never by starting a probe
  // container or executing commands in a slot running a benchmark.
  if (report.engine === "docker" && graph === "deferred-to-launcher") return host;
  if (report.engine !== "podman" || graph?.quality !== "observed" || graph.scope !== "podman-graph-filesystem" ||
      graph.additive !== false || graph.authorizes_writes !== false || graph.store_sha256 !== report.store_sha256 ||
      ![graph.available_bytes, graph.capacity_bytes, graph.available_inodes, report.minimum_bytes,
        report.minimum_inodes].every((v) => Number.isSafeInteger(v) && v >= 0) ||
      graph.capacity_bytes === 0 || graph.available_bytes > graph.capacity_bytes ||
      report.minimum_bytes < 32 * 1024 ** 3 || report.minimum_inodes < 256) throw unknown();
  return {
    freeBytes: Math.min(host.freeBytes, graph.available_bytes),
    usedPct: Math.max(host.usedPct, Math.ceil(100 * (1 - graph.available_bytes / graph.capacity_bytes))),
    engineShortBytes: Math.max(0, report.minimum_bytes - graph.available_bytes),
    engineShortInodes: Math.max(0, report.minimum_inodes - graph.available_inodes),
  };
}

/**
 * Default asynchronous subprocess runner without shell interpolation.
 *
 * @param {string} bin
 * @param {string[]} args
 * @param {{
 *   cwd?: string;
 *   timeoutMs?: number;
 *   env?: Record<string, string>;
 *   onLine?: (line: string, stream: "stdout" | "stderr") => void;
 * }} [opts]
 * @returns {Promise<{ exitCode: number; stdout: string; stderr: string; stdoutTruncated?: boolean }>}
 */
export function defaultExecCommand(bin, args, opts = {}) {
  const timeoutMs =
    typeof opts.timeoutMs === "number" && Number.isFinite(opts.timeoutMs) && opts.timeoutMs > 0
      ? opts.timeoutMs
      : 0;
  const onLine = typeof opts.onLine === "function" ? opts.onLine : null;

  return new Promise((resolve) => {
    const child = spawn(bin, args, {
      cwd: opts.cwd,
      env: { ...process.env, PYTHONUNBUFFERED: "1", ...(opts.env ?? {}) },
      stdio: ["ignore", "pipe", "pipe"],
    });

    let stdout = "";
    let stdoutTruncated = false;
    let stderr = "";
    let stdoutRem = "";
    let stderrRem = "";
    let timedOut = false;
    let timer = null;
    let sigkillTimer = null;

    const emitLine = (line, stream) => {
      if (!onLine || !line) return;
      try {
        onLine(line, stream);
      } catch {
        // Never break subprocess execution due to a logging callback error.
      }
    };

    const pumpStreamLines = (rem, text, stream) => {
      if (!onLine) return "";
      const parts = (rem + text).split(/\r?\n/);
      let nextRem = parts.pop() ?? "";
      for (const line of parts) {
        if (line.length > 0) emitLine(line, stream);
      }
      if (nextRem.length > 8192) {
        emitLine(nextRem, stream);
        nextRem = "";
      }
      return nextRem;
    };

    const clearTimers = () => {
      if (timer) clearTimeout(timer);
      if (sigkillTimer) clearTimeout(sigkillTimer);
    };

    if (timeoutMs > 0) {
      timer = setTimeout(() => {
        timedOut = true;
        child.kill("SIGTERM");
        sigkillTimer = setTimeout(() => child.kill("SIGKILL"), 3000);
        sigkillTimer.unref?.();
      }, timeoutMs);
      timer.unref?.();
    }

    child.stdout?.on("data", (chunk) => {
      const text = chunk.toString("utf8");
      if (!stdoutTruncated) {
        const remaining = MAX_CAPTURE_CHARS - stdout.length;
        stdoutTruncated = text.length > remaining;
        stdout += text.slice(0, remaining);
      }
      stdoutRem = pumpStreamLines(stdoutRem, text, "stdout");
    });

    child.stderr?.on("data", (chunk) => {
      const text = chunk.toString("utf8");
      if (stderr.length < MAX_CAPTURE_CHARS) {
        stderr += text.slice(0, MAX_CAPTURE_CHARS - stderr.length);
      }
      stderrRem = pumpStreamLines(stderrRem, text, "stderr");
    });

    child.on("close", (code) => {
      clearTimers();
      if (stdoutRem.length > 0) emitLine(stdoutRem, "stdout");
      if (stderrRem.length > 0) emitLine(stderrRem, "stderr");
      resolve({
        exitCode: timedOut ? 124 : (code ?? 1),
        ...(stdoutTruncated ? { stdoutTruncated: true } : {}),
        stdout,
        stderr,
      });
    });

    child.on("error", (err) => {
      clearTimers();
      resolve({
        exitCode: 1,
        stdout,
        stderr: stderr ? `${stderr}\n${err.message}` : err.message,
      });
    });
  });
}

export class SlotPoolManager {
  #slots = [];
  #slotById = new Map();
  #usageSeq = 0;
  #allocationChain = Promise.resolve();
  #gitMetadataChain = Promise.resolve();

  /**
   * @param {{
   *   mainRepo: string;
   *   projectRoot?: string;
   *   nodeId: string;
   *   maxSlots?: number;
   *   minFreeBytes?: number;
   *   maxUsedPct?: number;
   *   idleTtlMs?: number;
   *   releaseProbeRetries?: number;
   *   releaseProbeRetryDelayMs?: number;
   *   diskProbe?: () => Promise<{ freeBytes: number; usedPct: number }> | { freeBytes: number; usedPct: number };
   *   execCommand?: (bin: string, args: string[], opts?: { cwd?: string; timeoutMs?: number; env?: Record<string, string> }) => Promise<{ exitCode: number; stdout: string; stderr: string }>;
   *   checkReadiness?: (req: { slotId: string; worktreePath: string; composeProject: string; commitSha: string; needsUi: boolean }) => Promise<{ cleanGit: boolean; backendCommitSha: string | null; frontendHttpOk: boolean; backendApiUrl?: string; frontendUrl?: string | null }>;
   *   resetSession?: (req: { slotId: string; worktreePath: string; composeProject: string; backendApiUrl: string }) => Promise<void> | void;
   *   onSlotChange?: (slot: import("@testlab/contracts").ProvisionSlotRecord) => Promise<void> | void;
   *   now?: () => number;
   * }} options
   */
  constructor(options) {
    if (!options || typeof options !== "object") {
      throw new SlotPoolError("INVALID_SLOT_POOL_OPTIONS", "Opcje konstruktora SlotPoolManager są wymagane.");
    }
    const rawMainRepo = typeof options.mainRepo === "string" ? options.mainRepo.trim() : "";
    if (!rawMainRepo) {
      throw new SlotPoolError("INVALID_SLOT_POOL_OPTIONS", "Pole mainRepo jest wymagane.");
    }
    const nodeId = typeof options.nodeId === "string" ? options.nodeId.trim() : "";
    if (!nodeId) {
      throw new SlotPoolError("INVALID_SLOT_POOL_OPTIONS", "Pole nodeId jest wymagane.");
    }

    this.mainRepo = path.resolve(rawMainRepo);
    const rawProjectRoot =
      typeof options.projectRoot === "string" && options.projectRoot.trim().length > 0
        ? options.projectRoot.trim()
        : path.resolve(this.mainRepo, "..");
    this.projectRoot = path.resolve(rawProjectRoot);
    this.nodeId = nodeId;

    const parsedMax = Number(options.maxSlots ?? 2);
    const normalizedMax = Number.isFinite(parsedMax) ? Math.trunc(parsedMax) : 2;
    this.maxSlots = Math.min(6, Math.max(2, normalizedMax));

    this.minFreeBytes =
      typeof options.minFreeBytes === "number" && Number.isFinite(options.minFreeBytes) && options.minFreeBytes >= 0
        ? Math.trunc(options.minFreeBytes)
        : DEFAULT_MIN_FREE_BYTES;
    this.maxUsedPct =
      typeof options.maxUsedPct === "number" && Number.isFinite(options.maxUsedPct) && options.maxUsedPct > 0
        ? options.maxUsedPct
        : DEFAULT_MAX_USED_PCT;
    this.idleTtlMs =
      typeof options.idleTtlMs === "number" && Number.isFinite(options.idleTtlMs) && options.idleTtlMs > 0
        ? options.idleTtlMs
        : DEFAULT_IDLE_TTL_MS;
    this.releaseProbeRetries =
      typeof options.releaseProbeRetries === "number" &&
      Number.isFinite(options.releaseProbeRetries) &&
      options.releaseProbeRetries >= 1
        ? Math.trunc(options.releaseProbeRetries)
        : DEFAULT_RELEASE_PROBE_RETRIES;
    this.releaseProbeRetryDelayMs =
      typeof options.releaseProbeRetryDelayMs === "number" &&
      Number.isFinite(options.releaseProbeRetryDelayMs) &&
      options.releaseProbeRetryDelayMs >= 0
        ? Math.trunc(options.releaseProbeRetryDelayMs)
        : DEFAULT_RELEASE_PROBE_RETRY_DELAY_MS;

    this.now = typeof options.now === "function" ? options.now : () => Date.now();
    this.hasCustomExecCommand =
      typeof options.execCommand === "function" && options.execCommand !== defaultExecCommand;
    this.execCommand = typeof options.execCommand === "function" ? options.execCommand : defaultExecCommand;
    this.containerLogTailer =
      typeof options.containerLogTailer === "function" ? options.containerLogTailer : null;
    this.diskProbe =
      typeof options.diskProbe === "function" ? options.diskProbe
        : () => managedDiskProbe(this.mainRepo, this.projectRoot, this.execCommand);
    this.checkReadiness =
      typeof options.checkReadiness === "function"
        ? options.checkReadiness
        : (req) => this.#defaultCheckReadiness(req);
    this.resetSession = typeof options.resetSession === "function" ? options.resetSession : null;
    this.onSlotChange = typeof options.onSlotChange === "function" ? options.onSlotChange : null;
    this.onPostBuildCleanupNeeded =
      typeof options.onPostBuildCleanupNeeded === "function" ? options.onPostBuildCleanupNeeded : null;
    this.gitLock =
      typeof options.gitLock === "function" ? options.gitLock : (fn) => this.#withDefaultGitMetadataLock(fn);

    const initialIso = new Date(this.now()).toISOString();
    for (let k = 1; k <= this.maxSlots; k += 1) {
      const slotId = `valid-slot-${k}`;
      const slot = {
        index: k,
        slotId,
        worktreePath: path.join(this.projectRoot, "worktrees", slotId),
        composeProject: `fullmag-worktree-valid-slot-${k}`,
        state: "empty",
        currentCommitSha: null,
        frontendReady: false,
        leasedAttemptId: null,
        leasedRecorderSessionId: null,
        freeDiskBytes: null,
        blockReason: null,
        updatedAt: initialIso,
        lastUsedSeq: 0,
        idleSinceMs: null,
        pendingPostBuildCleanup: false,
      };
      this.#slots.push(slot);
      this.#slotById.set(slotId, slot);
    }
  }

  /**
   * Returns 1:1 `ProvisionSlotRecord` snapshots for all slots `valid-slot-1..K`.
   *
   * @returns {import("@testlab/contracts").ProvisionSlotRecord[]}
   */
  listSlots() {
    return this.#slots.map((slot) => this.#toSlotRecord(slot));
  }

  /**
   * Returns a single `ProvisionSlotRecord` snapshot or `null` if unknown.
   *
   * @param {string} slotId
   * @returns {import("@testlab/contracts").ProvisionSlotRecord | null}
   */
  getSlot(slotId) {
    const slot = this.#slotById.get(String(slotId || "").trim());
    return slot ? this.#toSlotRecord(slot) : null;
  }

  /**
   * Reconciles pre-existing on-disk `worktrees/valid-slot-1..K` directories on provisioner startup:
   * hydrates clean slots with a live matching backend container into `leased` (when active attempt
   * network attachments exist) or `warm_idle` (when idle), and evicts half-built/orphaned slot
   * directories via `worktree_lifecycle.py close --remove-worktree --allow-unmerged`.
   *
   * @param {{
   *   getActiveAttempts?: (slot: { slotId: string; composeProject: string; worktreePath: string }) => Promise<string[]> | string[];
   * } | ((slot: { slotId: string; composeProject: string; worktreePath: string }) => Promise<string[]> | string[])} [options]
   * @returns {Promise<import("@testlab/contracts").ProvisionSlotRecord[]>}
   */
  async reconcileOnStartup(options = {}) {
    const getActiveAttempts =
      typeof options === "function"
        ? options
        : typeof options?.getActiveAttempts === "function"
          ? options.getActiveAttempts
          : null;

    return this.#withAllocationLock(async () => {
      for (const slot of this.#slots) {
        if (slot.state !== "empty" || !existsSync(slot.worktreePath)) {
          continue;
        }
        try {
          const layout = await this.execCommand(
            "python3", ["-B", "scripts/fullmag_storage.py", "resolve", "--repo-root", slot.worktreePath],
            { cwd: this.mainRepo, timeoutMs: 30_000 },
          );
          slot.composeProject = registeredProject(slot, layout, true);
        } catch (error) {
          await this.#transitionSlot(slot, { state: "quarantined_blocked", blockReason: String(error) });
          continue;
        }
        const rawActive = getActiveAttempts
          ? await getActiveAttempts({
              slotId: slot.slotId,
              composeProject: slot.composeProject,
              worktreePath: slot.worktreePath,
            })
          : [];
        const activeAttempts = Array.isArray(rawActive)
          ? rawActive
              .filter((id) => typeof id === "string" && id.trim().length > 0)
              .map((id) => id.trim())
          : [];

        const headRes = await this.execCommand("git", ["-C", slot.worktreePath, "rev-parse", "HEAD"], {
          cwd: this.mainRepo,
          timeoutMs: 8000,
        });
        const headSha = headRes.exitCode === 0 ? headRes.stdout.trim().toLowerCase() : "";
        if (COMMIT_SHA_RE.test(headSha)) {
          const probe = await this.#safeCheckReadiness({
            slot,
            commitSha: headSha,
            needsUi: true,
          });
          if (
            probe.cleanGit === true &&
            typeof probe.backendCommitSha === "string" &&
            probe.backendCommitSha.trim().toLowerCase() === headSha
          ) {
            this.#touchSlot(slot);
            if (activeAttempts.length > 0) {
              slot.idleSinceMs = null;
              await this.#transitionSlot(slot, {
                state: "leased",
                currentCommitSha: headSha,
                frontendReady: Boolean(probe.frontendHttpOk),
                leasedAttemptId: activeAttempts[0],
                leasedRecorderSessionId: null,
                blockReason: null,
              });
            } else {
              slot.idleSinceMs = this.now();
              await this.#transitionSlot(slot, {
                state: "warm_idle",
                currentCommitSha: headSha,
                frontendReady: Boolean(probe.frontendHttpOk),
                leasedAttemptId: null,
                leasedRecorderSessionId: null,
                blockReason: null,
              });
            }
            continue;
          }
        }
        if (activeAttempts.length > 0) {
          await this.#transitionSlot(slot, {
            state: "quarantined_blocked", leasedAttemptId: activeAttempts[0],
            blockReason: "Nie można potwierdzić gotowości środowiska zajętego przez aktywne obliczenie.",
          });
          continue;
        }
        await this.#evictSlotInternal(slot, "startup_orphan_reconcile");
      }
      return this.listSlots();
    });
  }

  /**
   * Evicts any `warm_idle` slots whose idle duration has exceeded `idleTtlMs` (default 8h).
   *
   * @returns {Promise<import("@testlab/contracts").ProvisionSlotRecord[]>}
   */
  async reapExpiredIdleSlots() {
    return this.#withAllocationLock(async () => {
      const nowMs = this.now();
      const expired = this.#slots
        .filter(
          (slot) =>
            slot.state === "warm_idle" &&
            typeof slot.idleSinceMs === "number" &&
            nowMs - slot.idleSinceMs >= this.idleTtlMs,
        )
        .sort((a, b) => a.lastUsedSeq - b.lastUsedSeq);

      const results = [];
      for (const slot of expired) {
        if (slot.state === "warm_idle") {
          results.push(await this.#evictSlotInternal(slot, "idle_ttl_expired"));
        }
      }
      return results;
    });
  }

  /**
   * Acquires a warm or freshly prepared `valid-slot-<k>` for `commitSha`.
   *
   * @param {{
   *   attemptId?: string | null;
   *   recorderSessionId?: string | null;
   *   commitSha: string;
   *   needsUi: boolean;
   *   gpuAccess?: "auto" | "required" | "disabled";
   *   forceRebuild?: boolean;
   * }} req
   * @returns {Promise<{
   *   slotId: string;
   *   worktreePath: string;
   *   composeProject: string;
   *   backendApiUrl: string;
   *   frontendUrl: string | null;
   *   reusedWarmSlot: boolean;
   *   promotedFrontend: boolean;
   * }>}
   */
  async acquireSlot(req) {
    const attemptId = typeof req?.attemptId === "string" && req.attemptId.trim() ? req.attemptId.trim() : null;
    const recorderSessionId =
      typeof req?.recorderSessionId === "string" && req.recorderSessionId.trim()
        ? req.recorderSessionId.trim()
        : null;
    if (!attemptId && !recorderSessionId) {
      throw new SlotPoolError(
        "INVALID_SLOT_REQUEST",
        "Wymagane jest podanie attemptId lub recorderSessionId podczas rezerwacji slotu.",
      );
    }
    const rawSha = typeof req?.commitSha === "string" ? req.commitSha.trim().toLowerCase() : "";
    if (!COMMIT_SHA_RE.test(rawSha)) {
      throw new SlotPoolError(
        "INVALID_COMMIT_SHA",
        `Wymagany pełny 40-znakowy skrót SHA commita, otrzymano: '${String(req?.commitSha ?? "")}'.`,
      );
    }
    const needsUi = Boolean(req?.needsUi);
    const forceRebuild = Boolean(req?.forceRebuild);
    const gpuAccess = req?.gpuAccess ?? "auto";
    if (!["auto", "required", "disabled"].includes(gpuAccess)) {
      throw new SlotPoolError("INVALID_GPU_ACCESS", "Nieprawidłowa polityka dostępu do GPU.");
    }
    const emitLog =
      typeof req?.onLog === "function"
        ? (line, stream = "build") => {
            try {
              req.onLog(line, stream);
            } catch {
              // Never fail slot acquisition because of a log listener.
            }
          }
        : null;

    // Serialize slot selection & disk preflight so concurrent acquireSlot calls never race on the same slot,
    // while releasing the lock before running long `docker_dev.py up` builds.
    const reservation = await this.#withAllocationLock(async () => {
      // Even forced rebuilds need capacity before closing a known-good slot.
      let diskAfterPreflight;
      if (forceRebuild) {
        diskAfterPreflight = await this.#ensureDiskHeadroomBeforePreparing();
        const matchingWarm = this.#slots.filter(
          (slot) => slot.state === "warm_idle" && slot.currentCommitSha === rawSha,
        );
        for (const slot of matchingWarm) {
          await this.#evictSlotInternal(slot, "force_rebuild");
        }
      } else {
        const warmCandidates = this.#slots
          .filter((slot) => slot.state === "warm_idle" && slot.currentCommitSha === rawSha)
          .sort((a, b) => {
            if (needsUi && a.frontendReady !== b.frontendReady) {
              return a.frontendReady ? -1 : 1;
            }
            return b.lastUsedSeq - a.lastUsedSeq;
          });

        for (const candidate of warmCandidates) {
          const probe = await this.#safeCheckReadiness({
            slot: candidate,
            commitSha: rawSha,
            needsUi: candidate.frontendReady ? needsUi : false,
          });
          const backendMatches =
            probe.cleanGit === true &&
            typeof probe.backendCommitSha === "string" &&
            probe.backendCommitSha.trim().toLowerCase() === rawSha;

          if (!backendMatches) {
            await this.#evictSlotInternal(candidate, "warm_slot_unhealthy");
            continue;
          }

          if (!needsUi || (candidate.frontendReady && probe.frontendHttpOk)) {
            const urls = this.#buildSlotUrls(candidate, probe, candidate.frontendReady);
            if (this.resetSession) {
              try {
                await this.resetSession({
                  slotId: candidate.slotId,
                  worktreePath: candidate.worktreePath,
                  composeProject: candidate.composeProject,
                  backendApiUrl: urls.backendApiUrl,
                });
              } catch (err) {
                const msg = err instanceof Error ? err.message : String(err);
                await this.#evictSlotInternal(candidate, `warm_slot_session_reset_failed: ${msg}`);
                continue;
              }
            }
            this.#touchSlot(candidate);
            candidate.idleSinceMs = null;
            await this.#transitionSlot(candidate, {
              state: "leased",
              leasedAttemptId: attemptId,
              leasedRecorderSessionId: recorderSessionId,
              blockReason: null,
            });
            return { kind: "leased_warm", slot: candidate, urls };
          }

          // needsUi === true && (!candidate.frontendReady || !probe.frontendHttpOk) -> PROMOTING_FRONTEND
          await this.#ensureDiskHeadroomBeforePreparing();
          candidate.idleSinceMs = null;
          await this.#transitionSlot(candidate, {
            state: "promoting_frontend",
            leasedAttemptId: null,
            leasedRecorderSessionId: null,
            blockReason: null,
          });
          return { kind: "promote_frontend", slot: candidate };
        }
      }

      // Need EMPTY -> PREPARING: always run disk preflight (< 20 GiB or >= 90%) first.
      diskAfterPreflight ??= await this.#ensureDiskHeadroomBeforePreparing();

      let targetSlot = this.#slots.find((slot) => slot.state === "empty") ?? null;
      if (!targetSlot) {
        const lruWarmSlots = this.#slots
          .filter((slot) => slot.state === "warm_idle")
          .sort((a, b) => a.lastUsedSeq - b.lastUsedSeq);

        for (const warmSlot of lruWarmSlots) {
          const evictedRecord = await this.#evictSlotInternal(warmSlot, "lru_eviction");
          if (evictedRecord.state === "empty") {
            targetSlot = warmSlot;
            break;
          }
        }
      }

      if (!targetSlot) {
        throw new SlotPoolError(
          "NO_AVAILABLE_PROVISION_SLOT",
          `Brak wolnego slotu w puli valid-slot-1..${this.maxSlots} (wszystkie sloty są zajęte lub w stanie quarantined_blocked).`,
        );
      }

      targetSlot.idleSinceMs = null;
      await this.#transitionSlot(targetSlot, {
        state: "preparing",
        currentCommitSha: rawSha,
        frontendReady: false,
        leasedAttemptId: null,
        leasedRecorderSessionId: null,
        freeDiskBytes: diskAfterPreflight.freeBytes,
        blockReason: null,
      });
      return { kind: "prepare_fresh", slot: targetSlot };
    });

    if (reservation.kind === "leased_warm") {
      emitLog?.(
        `[PROVISIONER] Ponowne użycie rozgrzanego slotu ${reservation.slot.slotId} (${reservation.slot.composeProject}) @ ${rawSha.slice(0, 12)}.`,
        "build",
      );
      return {
        slotId: reservation.slot.slotId,
        worktreePath: reservation.slot.worktreePath,
        composeProject: reservation.slot.composeProject,
        backendApiUrl: reservation.urls.backendApiUrl,
        frontendUrl: reservation.urls.frontendUrl,
        reusedWarmSlot: true,
        promotedFrontend: false,
      };
    }

    if (reservation.kind === "promote_frontend") {
      return this.#completeFrontendPromotion({
        slot: reservation.slot,
        commitSha: rawSha,
        attemptId,
        recorderSessionId,
        onLog: emitLog,
      });
    }

    return this.#completeFreshPreparation({
      slot: reservation.slot,
      commitSha: rawSha,
      needsUi,
      gpuAccess,
      attemptId,
      recorderSessionId,
      onLog: emitLog,
    });
  }

  /**
   * Releases a leased slot through `RESETTING -> WARM_IDLE` (or `RESETTING -> EVICTING` if dirty,
   * unhealthy, or `forceEvict` is requested).
   *
   * @param {{
   *   slotId: string;
   *   attemptId?: string | null;
   *   recorderSessionId?: string | null;
   *   forceEvict?: boolean;
   * }} req
   * @returns {Promise<import("@testlab/contracts").ProvisionSlotRecord>}
   */
  async releaseSlot(req) {
    const slot = this.#requireSlot(req?.slotId);
    const attemptId = typeof req?.attemptId === "string" && req.attemptId.trim() ? req.attemptId.trim() : null;
    const recorderSessionId =
      typeof req?.recorderSessionId === "string" && req.recorderSessionId.trim()
        ? req.recorderSessionId.trim()
        : null;
    const forceEvict = Boolean(req?.forceEvict);

    if (slot.state === "leased") {
      if (attemptId && slot.leasedAttemptId && slot.leasedAttemptId !== attemptId) {
        throw new SlotPoolError(
          "SLOT_LEASE_MISMATCH",
          `Slot ${slot.slotId} jest dzierżawiony przez '${slot.leasedAttemptId}', odmowa zwolnienia przez '${attemptId}'.`,
        );
      }
      if (slot.leasedRecorderSessionId && slot.leasedRecorderSessionId !== recorderSessionId) {
        throw new SlotPoolError(
          "SLOT_LEASE_MISMATCH",
          `Slot ${slot.slotId} jest dzierżawiony przez sesję '${slot.leasedRecorderSessionId}', odmowa zwolnienia przez '${recorderSessionId ?? "none"}'.`,
        );
      }
    } else if (slot.state === "empty" || slot.state === "quarantined_blocked") {
      return this.#toSlotRecord(slot);
    } else if (slot.state === "warm_idle") {
      if (forceEvict) {
        return this.evictSlot(slot.slotId, "force_evict_on_release");
      }
      return this.#toSlotRecord(slot);
    } else {
      throw new SlotPoolError(
        "INVALID_SLOT_STATE_TRANSITION",
        `Nie można zwolnić slotu ${slot.slotId} będącego w stanie '${slot.state}'.`,
      );
    }

    await this.#transitionSlot(slot, {
      state: "resetting",
      leasedAttemptId: null,
      leasedRecorderSessionId: null,
    });

    if (forceEvict) {
      return this.#evictSlotInternal(slot, "force_evict_on_release");
    }

    const baseUrls = this.#buildSlotUrls(slot, null, slot.frontendReady);
    if (this.resetSession) {
      try {
        await this.resetSession({
          slotId: slot.slotId,
          worktreePath: slot.worktreePath,
          composeProject: slot.composeProject,
          backendApiUrl: baseUrls.backendApiUrl,
        });
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        return this.#evictSlotInternal(slot, `session_reset_failed: ${msg}`);
      }
    }

    let probe = {
      cleanGit: false,
      dirtyGit: undefined,
      backendCommitSha: null,
      frontendHttpOk: false,
      diagnostics: null,
    };
    let healthyAfterRun = false;
    for (let attempt = 1; attempt <= this.releaseProbeRetries; attempt += 1) {
      probe = await this.#safeCheckReadiness({
        slot,
        commitSha: slot.currentCommitSha || "",
        needsUi: slot.frontendReady,
      });
      const commitMatches =
        typeof probe.backendCommitSha === "string" &&
        slot.currentCommitSha !== null &&
        probe.backendCommitSha.trim().toLowerCase() === slot.currentCommitSha;
      const deterministicMismatch =
        typeof probe.backendCommitSha === "string" &&
        probe.backendCommitSha.trim().length > 0 &&
        !commitMatches;
      // Only break out of retries when git status deterministically proved dirty files
      // (or a custom checkReadiness callback returned cleanGit=false without dirtyGit).
      // Transient `git status` timeouts under heavy host I/O must retry instead of evicting
      // a healthy warm slot on attempt 1.
      const deterministicDirty =
        typeof probe.dirtyGit === "boolean" ? probe.dirtyGit : !probe.cleanGit;
      healthyAfterRun =
        probe.cleanGit === true &&
        commitMatches &&
        (!slot.frontendReady || probe.frontendHttpOk === true);
      if (healthyAfterRun || deterministicDirty || deterministicMismatch) {
        break;
      }
      console.warn(
        JSON.stringify({
          event: "testlab.slot_pool.release_probe_retry",
          slot_id: slot.slotId,
          attempt,
          max_attempts: this.releaseProbeRetries,
          clean_git: probe.cleanGit,
          dirty_git: probe.dirtyGit ?? null,
          backend_commit_sha: probe.backendCommitSha,
          expected_commit_sha: slot.currentCommitSha,
          frontend_ready_required: slot.frontendReady,
          frontend_http_ok: probe.frontendHttpOk,
          diagnostics: probe.diagnostics ?? null,
        }),
      );
      if (attempt < this.releaseProbeRetries && this.releaseProbeRetryDelayMs > 0) {
        await new Promise((resolve) => setTimeout(resolve, this.releaseProbeRetryDelayMs));
      }
    }

    if (!healthyAfterRun) {
      const reason =
        probe.dirtyGit === true || (probe.dirtyGit === undefined && !probe.cleanGit)
          ? "dirty_worktree_after_attempt"
          : "container_unhealthy_after_attempt";
      console.warn(
        JSON.stringify({
          event: "testlab.slot_pool.evicting_after_release",
          slot_id: slot.slotId,
          reason,
          clean_git: probe.cleanGit,
          dirty_git: probe.dirtyGit ?? null,
          backend_commit_sha: probe.backendCommitSha,
          expected_commit_sha: slot.currentCommitSha,
          frontend_ready_required: slot.frontendReady,
          frontend_http_ok: probe.frontendHttpOk,
          diagnostics: probe.diagnostics ?? null,
        }),
      );
      return this.#evictSlotInternal(slot, reason);
    }

    let freeDiskBytes = slot.freeDiskBytes;
    try {
      const disk = await this.diskProbe();
      freeDiskBytes = disk.freeBytes;
    } catch {
      // Keep previous disk telemetry if best-effort post-run probe fails.
    }

    this.#touchSlot(slot);
    slot.idleSinceMs = this.now();
    const settledRecord = await this.#transitionSlot(slot, {
      state: "warm_idle",
      freeDiskBytes,
      blockReason: null,
    });
    if (slot.pendingPostBuildCleanup) {
      slot.pendingPostBuildCleanup = false;
      this.#notifyPostBuildCleanup({
        slotId: slot.slotId,
        composeProject: slot.composeProject,
        commitSha: slot.currentCommitSha,
        reason: "warm_idle_after_fresh_build",
      });
    }
    return settledRecord;
  }

  /**
   * Explicitly evicts an unleased slot via `scripts/worktree_lifecycle.py close --remove-worktree --allow-unmerged`.
   *
   * @param {string} slotId
   * @param {string} reason
   * @returns {Promise<import("@testlab/contracts").ProvisionSlotRecord>}
   */
  async evictSlot(slotId, reason) {
    return this.#withAllocationLock(async () => {
      const slot = this.#requireSlot(slotId);
      if (
        slot.state === "leased" ||
        slot.state === "preparing" ||
        slot.state === "promoting_frontend" ||
        slot.state === "resetting" ||
        slot.state === "evicting"
      ) {
        throw new SlotPoolError(
          "SLOT_CURRENTLY_LEASED",
          `Nie można eksmitować aktywnego slotu ${slot.slotId} w stanie '${slot.state}'.`,
        );
      }
      if (slot.state === "empty" && !existsSync(slot.worktreePath)) {
        return this.#toSlotRecord(slot);
      }
      return this.#evictSlotInternal(slot, String(reason || "manual_evict"));
    });
  }

  #startContainerTailer({ composeProject, needsUi, onLog }) {
    if (!onLog) return { markActivity() {}, stop() {} };
    const sinceIso = new Date(this.now()).toISOString();
    if (this.containerLogTailer) {
      return this.containerLogTailer({ composeProject, needsUi, sinceIso, onLog });
    }
    if (this.hasCustomExecCommand) {
      return { markActivity() {}, stop() {} };
    }
    return startSlotContainerLogTailer({
      composeProject,
      needsUi,
      sinceIso,
      onLog,
      now: this.now,
    });
  }

  async #completeFrontendPromotion({ slot, commitSha, attemptId, recorderSessionId, onLog = null }) {
    onLog?.(
      `[PROVISIONER] Dogrzewanie frontendu na slocie ${slot.slotId} (${slot.composeProject}) @ ${commitSha.slice(0, 12)}...`,
      "build",
    );
    const tailer = this.#startContainerTailer({
      composeProject: slot.composeProject,
      needsUi: true,
      onLog,
    });
    let upRes;
    try {
      upRes = await this.execCommand(
        "python3",
        ["-B", "scripts/docker_dev.py", "--repo-root", this.mainRepo, "up", "--source-root", slot.worktreePath],
        {
          cwd: this.mainRepo,
          ...(onLog
            ? {
                onLine: (rawLine, stream) => {
                  const clean = sanitizeBuildLogLine(rawLine);
                  if (!clean) return;
                  tailer.markActivity();
                  onLog(
                    `[LAUNCHER] ${clean}`,
                    stream === "stderr" && ERROR_LINE_RE.test(clean) ? "stderr" : "build",
                  );
                },
              }
            : {}),
        },
      );
    } finally {
      tailer.stop();
    }
    if (upRes.exitCode !== 0) {
      const detail = (upRes.stderr || upRes.stdout || `exitCode=${upRes.exitCode}`).trim();
      await this.#evictSlotInternal(slot, `frontend_promotion_failed: ${detail}`);
      throw new SlotPoolError(
        "FRONTEND_PROMOTION_FAILED",
        `Nie udało się dogrzać frontendu na slocie ${slot.slotId}: ${detail}`,
      );
    }

    onLog?.(
      `[PROVISIONER] Weryfikacja gotowości frontendu i backendu na slocie ${slot.slotId}...`,
      "build",
    );

    const probe = await this.#safeCheckReadiness({
      slot,
      commitSha,
      needsUi: true,
    });
    if (!probe.cleanGit) {
      await this.#evictSlotInternal(slot, "dirty_git_during_frontend_promotion");
      throw new SlotPoolError(
        "DIRTY_SLOT_WORKTREE",
        `Worktree slotu ${slot.slotId} przestało być czyste podczas PROMOTING_FRONTEND.`,
      );
    }
    if (!probe.backendCommitSha || probe.backendCommitSha.trim().toLowerCase() !== commitSha) {
      await this.#evictSlotInternal(slot, "binary_commit_mismatch_during_promotion");
      throw new SlotPoolError(
        "BINARY_COMMIT_MISMATCH",
        `Niezgodność commita backendu na slocie ${slot.slotId}: oczekiwano ${commitSha}, otrzymano ${String(probe.backendCommitSha)}.`,
      );
    }
    if (!probe.frontendHttpOk) {
      await this.#evictSlotInternal(slot, "frontend_http_unhealthy_after_promotion");
      throw new SlotPoolError(
        "FRONTEND_READINESS_FAILED",
        `Kontener frontend:8080 na slocie ${slot.slotId} nie przeszedł kontroli gotowości HTTP po PROMOTING_FRONTEND.`,
      );
    }

    const urls = this.#buildSlotUrls(slot, probe, true);
    if (this.resetSession) {
      try {
        await this.resetSession({
          slotId: slot.slotId,
          worktreePath: slot.worktreePath,
          composeProject: slot.composeProject,
          backendApiUrl: urls.backendApiUrl,
        });
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        await this.#evictSlotInternal(slot, `session_reset_failed: ${msg}`);
        throw new SlotPoolError(
          "SESSION_RESET_FAILED",
          `Reset sesji po PROMOTING_FRONTEND na slocie ${slot.slotId} nie powiódł się: ${msg}`,
        );
      }
    }

    this.#touchSlot(slot);
    slot.idleSinceMs = null;
    await this.#transitionSlot(slot, {
      state: "leased",
      frontendReady: true,
      leasedAttemptId: attemptId,
      leasedRecorderSessionId: recorderSessionId,
      blockReason: null,
    });

    return {
      slotId: slot.slotId,
      worktreePath: slot.worktreePath,
      composeProject: slot.composeProject,
      backendApiUrl: urls.backendApiUrl,
      frontendUrl: urls.frontendUrl,
      reusedWarmSlot: true,
      promotedFrontend: true,
    };
  }

  async #completeFreshPreparation({ slot, commitSha, needsUi, gpuAccess, attemptId, recorderSessionId, onLog = null }) {
    let worktreeCreated = false;
    let registeredInStorage = false;
    const shortSha = commitSha.slice(0, 12);

    try {
      onLog?.(
        `[PROVISIONER] Przygotowywanie nowego slotu ${slot.slotId} @ ${shortSha} (needs_ui=${needsUi}, gpu=${gpuAccess})...`,
        "build",
      );
      await this.gitLock(async () => {
        const catRes = await this.execCommand(
          "git",
          ["-C", this.mainRepo, "cat-file", "-e", `${commitSha}^{commit}`],
          { cwd: this.mainRepo },
        );
        if (catRes.exitCode !== 0) {
          onLog?.(`[PROVISIONER] Pobieranie commita ${shortSha} z origin...`, "build");
          const fetchRes = await this.execCommand("git", ["-C", this.mainRepo, "fetch", "origin"], {
            cwd: this.mainRepo,
          });
          if (fetchRes.exitCode !== 0) {
            throw new SlotPoolError(
              "GIT_FETCH_FAILED",
              `Nie udało się pobrać commita ${commitSha} z origin: ${(fetchRes.stderr || fetchRes.stdout).trim()}`,
            );
          }
        }

        onLog?.(`[PROVISIONER] Tworzenie worktree ${slot.slotId} @ ${shortSha}...`, "build");
        const addRes = await this.execCommand(
          "git",
          ["-C", this.mainRepo, "worktree", "add", "--detach", slot.worktreePath, commitSha],
          { cwd: this.mainRepo },
        );
        if (addRes.exitCode !== 0) {
          throw new SlotPoolError(
            "GIT_WORKTREE_ADD_FAILED",
            `Nie udało się utworzyć worktree ${slot.worktreePath} @ ${commitSha}: ${(addRes.stderr || addRes.stdout).trim()}`,
          );
        }
        worktreeCreated = true;
      });

      onLog?.(`[PROVISIONER] Rejestrowanie slotu ${slot.slotId} w rejestrze Fullmaga...`, "build");
      const regRes = await this.execCommand(
        "python3",
        [
          "-B",
          "scripts/fullmag_storage.py",
          "register",
          "--repo-root",
          slot.worktreePath,
          "--task-id",
          slot.slotId,
          "--owner",
          "fullmagvalid",
          "--purpose",
          `fullmagvalid-${slot.slotId}`,
        ],
        { cwd: this.mainRepo },
      );
      if (regRes.exitCode !== 0) {
        throw new SlotPoolError(
          "STORAGE_REGISTER_FAILED",
          `Rejestracja slotu ${slot.slotId} w fullmag_storage.py zakończyła się kodem ${regRes.exitCode}: ${(regRes.stderr || regRes.stdout).trim()}`,
        );
      }
      slot.composeProject = registeredProject(slot, regRes);
      registeredInStorage = true;

      const upArgs = [
        "-B",
        "scripts/docker_dev.py",
        "--repo-root",
        this.mainRepo,
        "up",
        "--source-root",
        slot.worktreePath,
        "--gpu-access",
        gpuAccess,
        ...(needsUi ? [] : ["--headless"]),
      ];
      onLog?.(
        `[PROVISIONER] Uruchamianie docker_dev.py up dla grupy ${slot.composeProject} (${needsUi ? "backend + frontend" : "headless"})...`,
        "build",
      );
      const tailer = this.#startContainerTailer({
        composeProject: slot.composeProject,
        needsUi,
        onLog,
      });
      let upRes;
      try {
        upRes = await this.execCommand("python3", upArgs, {
          cwd: this.mainRepo,
          ...(onLog
            ? {
                onLine: (rawLine, stream) => {
                  const clean = sanitizeBuildLogLine(rawLine);
                  if (!clean) return;
                  tailer.markActivity();
                  onLog(
                    `[LAUNCHER] ${clean}`,
                    stream === "stderr" && ERROR_LINE_RE.test(clean) ? "stderr" : "build",
                  );
                },
              }
            : {}),
        });
      } finally {
        tailer.stop();
      }
      if (upRes.exitCode !== 0) {
        throw new SlotPoolError(
          "DOCKER_DEV_UP_FAILED",
          `Launcher docker_dev.py up na slocie ${slot.slotId} zakończył się kodem ${upRes.exitCode}: ${(upRes.stderr || upRes.stdout).trim()}`,
        );
      }

      onLog?.(
        `[PROVISIONER] Weryfikacja gotowości i zgodności commita ${shortSha} na slocie ${slot.slotId}...`,
        "build",
      );
      const probe = await this.#safeCheckReadiness({
        slot,
        commitSha,
        needsUi,
      });
      if (!probe.cleanGit) {
        throw new SlotPoolError(
          "DIRTY_SLOT_WORKTREE",
          `Nowo przygotowane worktree slotu ${slot.slotId} nie jest czyste według git status --porcelain.`,
        );
      }
      if (!probe.backendCommitSha || probe.backendCommitSha.trim().toLowerCase() !== commitSha) {
        throw new SlotPoolError(
          "BINARY_COMMIT_MISMATCH",
          `Niezgodność commita backendu na slocie ${slot.slotId}: oczekiwano ${commitSha}, otrzymano ${String(probe.backendCommitSha)}.`,
        );
      }
      if (needsUi && !probe.frontendHttpOk) {
        throw new SlotPoolError(
          "FRONTEND_READINESS_FAILED",
          `Kontener frontend:8080 na slocie ${slot.slotId} nie przeszedł kontroli gotowości HTTP.`,
        );
      }

      const urls = this.#buildSlotUrls(slot, probe, needsUi);
      this.#touchSlot(slot);
      slot.idleSinceMs = null;
      slot.pendingPostBuildCleanup = true;
      await this.#transitionSlot(slot, {
        state: "leased",
        currentCommitSha: commitSha,
        frontendReady: needsUi,
        leasedAttemptId: attemptId,
        leasedRecorderSessionId: recorderSessionId,
        blockReason: null,
      });

      onLog?.(
        `[PROVISIONER] Slot ${slot.slotId} (${slot.composeProject}) gotowy do uruchomienia testu.`,
        "build",
      );

      return {
        slotId: slot.slotId,
        worktreePath: slot.worktreePath,
        composeProject: slot.composeProject,
        backendApiUrl: urls.backendApiUrl,
        frontendUrl: urls.frontendUrl,
        reusedWarmSlot: false,
        promotedFrontend: false,
      };
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      if (err?.code === "INVALID_SLOT_IDENTITY") {
        await this.#transitionSlot(slot, { state: "quarantined_blocked", blockReason: reason });
      } else if (registeredInStorage) {
        await this.#evictSlotInternal(slot, `prepare_rollback: ${reason}`);
      } else if (worktreeCreated || existsSync(slot.worktreePath)) {
        const removeRes = await this.gitLock(() =>
          this.execCommand(
            "git",
            ["-C", this.mainRepo, "worktree", "remove", slot.worktreePath],
            { cwd: this.mainRepo },
          ),
        );
        if (removeRes.exitCode === 0 && !existsSync(slot.worktreePath)) {
          await this.#transitionSlot(slot, {
            state: "empty",
            currentCommitSha: null,
            frontendReady: false,
            leasedAttemptId: null,
            leasedRecorderSessionId: null,
            blockReason: null,
          });
        } else {
          await this.#transitionSlot(slot, {
            state: "quarantined_blocked",
            frontendReady: false,
            leasedAttemptId: null,
            leasedRecorderSessionId: null,
            blockReason: reason,
          });
        }
      } else {
        await this.#transitionSlot(slot, {
          state: "empty",
          currentCommitSha: null,
          frontendReady: false,
          leasedAttemptId: null,
          leasedRecorderSessionId: null,
          blockReason: null,
        });
      }
      throw err;
    }
  }

  async #ensureDiskHeadroomBeforePreparing() {
    const disk = await this.diskProbe();
    if (!Number.isSafeInteger(disk?.freeBytes) || disk.freeBytes < 0 ||
        !Number.isFinite(disk?.usedPct) || disk.usedPct < 0 || disk.usedPct > 100) {
      throw new SlotPoolError("DISK_PROBE_UNKNOWN", "Brak wiarygodnego pomiaru wolnego miejsca.");
    }
    this.#updateKnownFreeDiskBytes(disk.freeBytes);
    if (disk.engineShortBytes > 0 || disk.engineShortInodes > 0) {
      throw new SlotPoolError(
        "DISK_PRESSURE_ABORT",
        `W magazynie Podmana brakuje ${disk.engineShortBytes} B i ${disk.engineShortInodes} inode do minimum.`,
      );
    }
    if (this.#isDiskUnderPressure(disk)) {
      const missing = Math.max(0, this.minFreeBytes - disk.freeBytes);
      throw new SlotPoolError(
        "DISK_PRESSURE_ABORT",
        `Wymagany ponowny przydział miejsca. Brakuje ${missing} B do minimum ${this.minFreeBytes} B, zajętość ${disk.usedPct}% (limit < ${this.maxUsedPct}%).`,
      );
    }
    return disk;
  }

  async #evictSlotInternal(slot, reason) {
    slot.idleSinceMs = null;
    await this.#transitionSlot(slot, {
      state: "evicting",
      leasedAttemptId: null,
      leasedRecorderSessionId: null,
    });

    let closeRes;
    try {
      closeRes = await this.execCommand(
        "python3",
        [
          "-B",
          "scripts/worktree_lifecycle.py",
          "close",
          "--repo-root",
          slot.worktreePath,
          "--task-id",
          slot.slotId,
          "--owner",
          "fullmagvalid",
          "--purpose",
          `fullmagvalid-${slot.slotId}`,
          "--remove-worktree",
          "--allow-unmerged",
        ],
        { cwd: this.mainRepo },
      );
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      closeRes = { exitCode: 1, stdout: "", stderr: msg };
    }

    if (closeRes.exitCode !== 0) {
      const detail = (
        closeRes.stderr ||
        closeRes.stdout ||
        `worktree_lifecycle.py close zakończył się kodem ${closeRes.exitCode}`
      ).trim();
      const blockReason = reason ? `${reason}: ${detail}` : detail;
      return this.#transitionSlot(slot, {
        state: "quarantined_blocked",
        frontendReady: false,
        leasedAttemptId: null,
        leasedRecorderSessionId: null,
        blockReason,
      });
    }

    const wasPendingCleanup = Boolean(slot.pendingPostBuildCleanup);
    slot.pendingPostBuildCleanup = false;
    const emptyRecord = await this.#transitionSlot(slot, {
      state: "empty",
      currentCommitSha: null,
      frontendReady: false,
      leasedAttemptId: null,
      leasedRecorderSessionId: null,
      blockReason: null,
    });
    if (wasPendingCleanup) {
      this.#notifyPostBuildCleanup({
        slotId: slot.slotId,
        composeProject: slot.composeProject,
        commitSha: null,
        reason: "evicted_after_fresh_build",
      });
    }
    return emptyRecord;
  }

  #notifyPostBuildCleanup(info) {
    if (typeof this.onPostBuildCleanupNeeded !== "function") return;
    try {
      const maybePromise = this.onPostBuildCleanupNeeded(info);
      if (maybePromise && typeof maybePromise.catch === "function") {
        maybePromise.catch(() => {});
      }
    } catch {
      // Post-build cleanup scheduling must never fail slot release or eviction.
    }
  }

  async #safeCheckReadiness({ slot, commitSha, needsUi }) {
    try {
      const res = await this.checkReadiness({
        slotId: slot.slotId,
        worktreePath: slot.worktreePath,
        composeProject: slot.composeProject,
        commitSha,
        needsUi,
      });
      return {
        cleanGit: Boolean(res?.cleanGit),
        ...(typeof res?.dirtyGit === "boolean" ? { dirtyGit: res.dirtyGit } : {}),
        backendCommitSha: typeof res?.backendCommitSha === "string" ? res.backendCommitSha : null,
        frontendHttpOk: Boolean(res?.frontendHttpOk),
        backendApiUrl: typeof res?.backendApiUrl === "string" ? res.backendApiUrl : undefined,
        frontendUrl:
          typeof res?.frontendUrl === "string" || res?.frontendUrl === null ? res.frontendUrl : undefined,
        diagnostics: res?.diagnostics ?? null,
      };
    } catch (err) {
      return {
        cleanGit: false,
        dirtyGit: false,
        backendCommitSha: null,
        frontendHttpOk: false,
        diagnostics: { error: err instanceof Error ? err.message : String(err) },
      };
    }
  }

  async #defaultCheckReadiness({ worktreePath, composeProject, commitSha, needsUi }) {
    const statusRes = await this.execCommand("git", ["-C", worktreePath, "status", "--porcelain"], {
      cwd: this.mainRepo,
      timeoutMs: 25_000,
    });
    const headRes = await this.execCommand("git", ["-C", worktreePath, "rev-parse", "HEAD"], {
      cwd: this.mainRepo,
      timeoutMs: 25_000,
    });
    const expectedSha = String(commitSha || "").toLowerCase();
    const actualHead = headRes.exitCode === 0 ? headRes.stdout.trim().toLowerCase() : null;
    const cleanGit =
      statusRes.exitCode === 0 &&
      statusRes.stdout.trim().length === 0 &&
      headRes.exitCode === 0 &&
      actualHead === expectedSha;
    const dirtyGit =
      (statusRes.exitCode === 0 && statusRes.stdout.trim().length > 0) ||
      (headRes.exitCode === 0 && actualHead !== expectedSha);

    const backendContainer = `${composeProject}-backend-1`;
    const pyBackendProbe = [
      "import json, urllib.request",
      'with urllib.request.urlopen("http://127.0.0.1:8081/v2/platform/openapi.json", timeout=20) as resp:',
      "    doc = json.loads(resp.read())",
      'ident = doc.get("x-fullmag-build-identity") or (doc.get("info") or {}).get("x-fullmag-build-identity") or {}',
      'print(ident.get("git_commit", ""))',
    ].join("\n");
    const backendProbe = await this.execCommand(
      "docker",
      ["exec", backendContainer, "python3", "-c", pyBackendProbe],
      { cwd: this.mainRepo, timeoutMs: 25_000 },
    );
    const backendCommitSha =
      backendProbe.exitCode === 0 && backendProbe.stdout.trim()
        ? backendProbe.stdout.trim().toLowerCase()
        : null;

    let frontendHttpOk = false;
    let feProbeExit = null;
    let feProbeStatus = null;
    if (needsUi) {
      const frontendContainer = `${composeProject}-frontend-1`;
      // Do not follow the `/` -> `/workspace` redirect here: following it triggers cold Next.js
      // dev compilation of the full workspace bundle and times out short readiness probes.
      const pyFrontendProbe = [
        "import http.client",
        'conn = http.client.HTTPConnection("127.0.0.1", 8080, timeout=30)',
        "try:",
        '    conn.request("GET", "/", headers={"Host": "127.0.0.1:8080", "Connection": "close"})',
        "    resp = conn.getresponse()",
        "    resp.read(64)",
        "    print(resp.status)",
        "finally:",
        "    conn.close()",
      ].join("\n");
      const feProbe = await this.execCommand(
        "docker",
        ["exec", frontendContainer, "/usr/local/bin/python3", "-c", pyFrontendProbe],
        { cwd: this.mainRepo, timeoutMs: 35_000 },
      );
      feProbeExit = feProbe.exitCode;
      const status = Number(feProbe.stdout.trim());
      feProbeStatus = Number.isFinite(status) ? status : null;
      frontendHttpOk = feProbe.exitCode === 0 && status >= 200 && status < 400;
    }

    return {
      cleanGit,
      dirtyGit,
      backendCommitSha,
      frontendHttpOk,
      diagnostics: {
        git_status_exit: statusRes.exitCode,
        git_head_exit: headRes.exitCode,
        backend_probe_exit: backendProbe.exitCode,
        backend_probe_stderr: backendProbe.exitCode === 0 ? null : backendProbe.stderr.trim().slice(0, 240) || null,
        frontend_probe_exit: feProbeExit,
        frontend_probe_status: feProbeStatus,
      },
    };
  }

  #buildSlotUrls(slot, readiness, includeFrontend) {
    const backendApiUrl =
      typeof readiness?.backendApiUrl === "string" && readiness.backendApiUrl.trim()
        ? readiness.backendApiUrl.trim()
        : `http://${slot.composeProject}-backend-1:8081`;
    const frontendUrl = includeFrontend
      ? typeof readiness?.frontendUrl === "string" && readiness.frontendUrl.trim()
        ? readiness.frontendUrl.trim()
        : `http://${slot.composeProject}-frontend-1:8080`
      : null;
    return { backendApiUrl, frontendUrl };
  }

  #isDiskUnderPressure(disk) {
    return disk.freeBytes < this.minFreeBytes || disk.usedPct >= this.maxUsedPct;
  }

  #updateKnownFreeDiskBytes(freeBytes) {
    if (typeof freeBytes !== "number" || !Number.isFinite(freeBytes)) return;
    const truncated = Math.trunc(freeBytes);
    for (const slot of this.#slots) {
      slot.freeDiskBytes = truncated;
    }
  }

  #touchSlot(slot) {
    this.#usageSeq += 1;
    slot.lastUsedSeq = this.#usageSeq;
  }

  #requireSlot(slotId) {
    const key = typeof slotId === "string" ? slotId.trim() : "";
    const slot = this.#slotById.get(key);
    if (!slot) {
      throw new SlotPoolError("UNKNOWN_PROVISION_SLOT", `Nieznany slot provisionera: '${String(slotId ?? "")}'.`);
    }
    return slot;
  }

  async #transitionSlot(slot, patch) {
    Object.assign(slot, patch);
    slot.updatedAt = new Date(this.now()).toISOString();
    const record = this.#toSlotRecord(slot);
    if (this.onSlotChange) {
      await this.onSlotChange(record);
    }
    return record;
  }

  #toSlotRecord(slot) {
    return {
      node_id: this.nodeId,
      slot_id: slot.slotId,
      compose_project: slot.composeProject,
      state: slot.state,
      current_commit_sha: slot.currentCommitSha,
      frontend_ready: Boolean(slot.frontendReady),
      leased_attempt_id: slot.leasedAttemptId,
      leased_recorder_session_id: slot.leasedRecorderSessionId,
      free_disk_bytes:
        typeof slot.freeDiskBytes === "number" && Number.isFinite(slot.freeDiskBytes)
          ? Math.trunc(slot.freeDiskBytes)
          : null,
      block_reason: slot.blockReason,
      updated_at: slot.updatedAt,
    };
  }

  #withAllocationLock(fn) {
    const next = this.#allocationChain.then(fn, fn);
    this.#allocationChain = next.then(
      () => undefined,
      () => undefined,
    );
    return next;
  }

  #withDefaultGitMetadataLock(fn) {
    const next = this.#gitMetadataChain.then(fn, fn);
    this.#gitMetadataChain = next.then(
      () => undefined,
      () => undefined,
    );
    return next;
  }
}
