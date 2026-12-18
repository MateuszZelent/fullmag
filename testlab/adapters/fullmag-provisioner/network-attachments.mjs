/**
 * Persistent refcounted Docker network attachment registry for Multi-GPU runners (`Spec §2.3`).
 *
 * Governance & Multi-GPU Isolation Contract:
 * - Prevents `docker network disconnect` races when a shared `runner-solver` or `runner-ui`
 *   container executes concurrent attempts on separate physical GPUs against the same slot network.
 * - Connects (`docker network connect <network> <container>`) strictly on `0 -> 1` transitions.
 * - Disconnects (`docker network disconnect <network> <container>`) strictly on `1 -> 0` transitions.
 * - Persists `(runnerContainer, networkName) -> active_attempt_ids` atomically (`writeFileSync` to `.tmp`
 *   + `renameSync`) and reconciles against live `docker network inspect <network>` on startup.
 */
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

const SAFE_CONTAINER_NAME_RE = /^[a-zA-Z0-9][a-zA-Z0-9_.-]+$/;
const SAFE_NETWORK_NAME_RE = /^[a-zA-Z0-9][a-zA-Z0-9_.-]+$/;
const MAX_DOCKER_OUTPUT_CHARS = 128 * 1024;

export class NetworkAttachmentError extends Error {
  /**
   * @param {string} code
   * @param {string} message
   */
  constructor(code, message) {
    super(`[${code}] ${message}`);
    this.name = "NetworkAttachmentError";
    this.code = code;
  }
}

/**
 * Default asynchronous `docker` CLI executor without shell interpolation.
 *
 * @param {string[]} args
 * @param {{ timeoutMs?: number }} [opts]
 * @returns {Promise<{ exitCode: number; stdout: string; stderr: string }>}
 */
export function defaultDockerExec(args, opts = {}) {
  const timeoutMs =
    typeof opts.timeoutMs === "number" && Number.isFinite(opts.timeoutMs) && opts.timeoutMs > 0
      ? opts.timeoutMs
      : 15_000;

  return new Promise((resolve) => {
    const child = spawn("docker", args, {
      stdio: ["ignore", "pipe", "pipe"],
    });

    let stdout = "";
    let stderr = "";
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      child.kill("SIGTERM");
      setTimeout(() => child.kill("SIGKILL"), 2000).unref?.();
    }, timeoutMs);
    timer.unref?.();

    child.stdout?.on("data", (chunk) => {
      if (stdout.length < MAX_DOCKER_OUTPUT_CHARS) {
        const text = chunk.toString("utf8");
        stdout += text.slice(0, MAX_DOCKER_OUTPUT_CHARS - stdout.length);
      }
    });

    child.stderr?.on("data", (chunk) => {
      if (stderr.length < MAX_DOCKER_OUTPUT_CHARS) {
        const text = chunk.toString("utf8");
        stderr += text.slice(0, MAX_DOCKER_OUTPUT_CHARS - stderr.length);
      }
    });

    child.on("close", (code) => {
      clearTimeout(timer);
      resolve({
        exitCode: timedOut ? 124 : (code ?? 1),
        stdout,
        stderr,
      });
    });

    child.on("error", (err) => {
      clearTimeout(timer);
      resolve({
        exitCode: 1,
        stdout,
        stderr: stderr ? `${stderr}\n${err.message}` : err.message,
      });
    });
  });
}

function makePairKey(runnerContainer, networkName) {
  return `${runnerContainer}\0${networkName}`;
}

export class RefcountedNetworkRegistry {
  /** @type {Map<string, { runnerContainer: string; networkName: string; activeAttemptIds: Set<string> }>} */
  #attachments = new Map();
  /** @type {Map<string, Promise<unknown>>} */
  #pairLocks = new Map();
  #tmpSeq = 0;

  /**
   * @param {{
   *   stateFile?: string;
   *   dockerExec?: (args: string[]) => Promise<{ exitCode: number; stdout: string; stderr: string }>;
   * }} [options]
   */
  constructor(options = {}) {
    const rawStateFile =
      typeof options?.stateFile === "string" && options.stateFile.trim().length > 0
        ? options.stateFile.trim()
        : process.env.FULLMAGVALID_NETWORK_STATE_FILE ||
          path.join(os.homedir(), ".cache", "fullmagvalid", "network-attachments.json");

    this.stateFile = path.resolve(rawStateFile);
    this.dockerExec = typeof options?.dockerExec === "function" ? options.dockerExec : defaultDockerExec;
    this.#loadFromDisk();
  }

  /**
   * Reconciles persisted `network-attachments.json` entries against live `docker network inspect <network>`.
   * Keeps active attempt refcounts when the container is still attached in Docker; prunes stale entries
   * if the network or container attachment was removed while the provisioner was offline.
   *
   * @returns {Promise<void>}
   */
  async reconcileOnStartup() {
    const networks = new Set();
    for (const record of this.#attachments.values()) {
      networks.add(record.networkName);
    }
    if (networks.size === 0) {
      return;
    }

    let changed = false;
    for (const networkName of networks) {
      const inspectRes = await this.dockerExec(["network", "inspect", networkName]);
      const liveContainers = new Set();

      // A timeout, unavailable daemon or partial JSON says nothing about an
      // active runner. Only remove owners after Docker confirms their absence.
      if (inspectRes.exitCode !== 0) {
        const error = String(inspectRes.stderr ?? "").trim();
        if (error !== `Error response from daemon: network ${networkName} not found` &&
            error !== `Error: No such network: ${networkName}`) continue;
      } else {
        try {
          const parsed = JSON.parse(inspectRes.stdout);
          const entries = Array.isArray(parsed) ? parsed : [parsed];
          const network = entries[0];
          if (entries.length !== 1 || (network?.Name !== undefined && network.Name !== networkName)) continue;
          const members = network?.Containers;
          if (!members || typeof members !== "object" || Array.isArray(members)) continue;
          const names = Object.values(members).map((info) =>
            typeof info?.Name === "string" ? info.Name.replace(/^\/+/, "").trim() : "",
          );
          if (names.some((name) => !SAFE_CONTAINER_NAME_RE.test(name))) continue;
          for (const name of names) liveContainers.add(name);
        } catch {
          continue;
        }
      }
      const matchingPairs = Array.from(this.#attachments.entries()).filter(
        ([, rec]) => rec.networkName === networkName,
      );
      for (const [pairKey, rec] of matchingPairs) {
        await this.#withPairLock(pairKey, async () => {
          const current = this.#attachments.get(pairKey);
          if (!current) return;
          if (!liveContainers.has(rec.runnerContainer) || current.activeAttemptIds.size === 0) {
            this.#attachments.delete(pairKey);
            changed = true;
          }
        });
      }
    }

    if (changed) {
      this.#persistToDisk();
    }
  }

  /**
   * Adds `attemptId` to `(runnerContainer, networkName)` active refcount, invoking
   * `docker network connect` strictly on `0 -> 1` transition.
   *
   * @param {string} runnerContainer
   * @param {string} networkName
   * @param {string} attemptId
   * @returns {Promise<{ connectedNow: boolean; activeCount: number }>}
   */
  async attach(runnerContainer, networkName, attemptId) {
    const { container, network, attempt } = this.#validateArgs(runnerContainer, networkName, attemptId);
    const pairKey = makePairKey(container, network);

    return this.#withPairLock(pairKey, async () => {
      let record = this.#attachments.get(pairKey);
      if (!record) {
        record = {
          runnerContainer: container,
          networkName: network,
          activeAttemptIds: new Set(),
        };
      }

      if (record.activeAttemptIds.has(attempt)) {
        return {
          connectedNow: false,
          activeCount: record.activeAttemptIds.size,
        };
      }

      let connectedNow = false;
      if (record.activeAttemptIds.size === 0) {
        // Use a strictly negative gateway priority so attaching an ephemeral slot bridge
        // never steals the runner container's default route to the Hub (Docker picks the
        // alphabetically first network among equal gw-priority=0 networks).
        let res = await this.dockerExec(["network", "connect", "--gw-priority", "-1", network, container]);
        if (res.exitCode !== 0) {
          const firstDetail = `${res.stderr || ""}\n${res.stdout || ""}`.trim();
          const unsupportedGwPriority =
            firstDetail.includes("unknown flag: --gw-priority") ||
            (firstDetail.includes("--gw-priority") && firstDetail.includes("requires API version"));
          if (unsupportedGwPriority) {
            res = await this.dockerExec(["network", "connect", network, container]);
          }
        }
        if (res.exitCode !== 0) {
          const detail = `${res.stderr || ""}\n${res.stdout || ""}`.trim();
          if (!detail.includes("already exists in network")) {
            throw new NetworkAttachmentError(
              "DOCKER_NETWORK_CONNECT_FAILED",
              `Nie udało się podłączyć kontenera '${container}' do sieci '${network}': ${detail || `exitCode=${res.exitCode}`}`,
            );
          }
        } else {
          connectedNow = true;
        }
      }

      record.activeAttemptIds.add(attempt);
      this.#attachments.set(pairKey, record);
      this.#persistToDisk();

      return {
        connectedNow,
        activeCount: record.activeAttemptIds.size,
      };
    });
  }

  /**
   * Removes `attemptId` from `(runnerContainer, networkName)` active refcount, invoking
   * `docker network disconnect` strictly on `1 -> 0` transition.
   *
   * @param {string} runnerContainer
   * @param {string} networkName
   * @param {string} attemptId
   * @returns {Promise<{ disconnectedNow: boolean; activeCount: number }>}
   */
  async detach(runnerContainer, networkName, attemptId) {
    const { container, network, attempt } = this.#validateArgs(runnerContainer, networkName, attemptId);
    const pairKey = makePairKey(container, network);

    return this.#withPairLock(pairKey, async () => {
      const record = this.#attachments.get(pairKey);
      if (!record || !record.activeAttemptIds.has(attempt)) {
        return {
          disconnectedNow: false,
          activeCount: record ? record.activeAttemptIds.size : 0,
        };
      }

      if (record.activeAttemptIds.size > 1) {
        record.activeAttemptIds.delete(attempt);
        this.#persistToDisk();
        return {
          disconnectedNow: false,
          activeCount: record.activeAttemptIds.size,
        };
      }

      // Transition 1 -> 0: last active attempt on this (runnerContainer, networkName) pair.
      const res = await this.dockerExec(["network", "disconnect", network, container]);
      let disconnectedNow = true;
      if (res.exitCode !== 0) {
        const detail = `${res.stderr || ""}\n${res.stdout || ""}`.trim();
        if (
          detail.includes("is not connected") ||
          detail.includes("No such network") ||
          detail.includes("not found")
        ) {
          disconnectedNow = false;
        } else {
          throw new NetworkAttachmentError(
            "DOCKER_NETWORK_DISCONNECT_FAILED",
            `Nie udało się odłączyć kontenera '${container}' od sieci '${network}': ${detail || `exitCode=${res.exitCode}`}`,
          );
        }
      }

      record.activeAttemptIds.delete(attempt);
      this.#attachments.delete(pairKey);
      this.#persistToDisk();

      return {
        disconnectedNow,
        activeCount: 0,
      };
    });
  }

  /**
   * Detaches `attemptId` across any `(runnerContainer, networkName)` pairs where it is still registered
   * (used by `reconcile` jobs on expired leases).
   *
   * @param {string} attemptId
   * @returns {Promise<Array<{ runnerContainer: string; networkName: string; disconnectedNow: boolean; activeCount: number }>>}
   */
  async detachAttemptFromAll(attemptId) {
    const attempt = typeof attemptId === "string" ? attemptId.trim() : "";
    if (!attempt) return [];
    const targets = [];
    for (const record of this.#attachments.values()) {
      if (record.activeAttemptIds.has(attempt)) {
        targets.push({ runnerContainer: record.runnerContainer, networkName: record.networkName });
      }
    }
    const results = [];
    for (const target of targets) {
      const outcome = await this.detach(target.runnerContainer, target.networkName, attempt);
      results.push({
        runnerContainer: target.runnerContainer,
        networkName: target.networkName,
        ...outcome,
      });
    }
    return results;
  }

  /**
   * Returns a snapshot of active attempt IDs for `(runnerContainer, networkName)`.
   *
   * @param {string} runnerContainer
   * @param {string} networkName
   * @returns {string[]}
   */
  getActiveAttempts(runnerContainer, networkName) {
    const container = typeof runnerContainer === "string" ? runnerContainer.trim() : "";
    const network = typeof networkName === "string" ? networkName.trim() : "";
    const record = this.#attachments.get(makePairKey(container, network));
    return record ? Array.from(record.activeAttemptIds) : [];
  }

  /**
   * Returns deduplicated active attempt IDs across all runner containers attached to `networkName`.
   *
   * @param {string} networkName
   * @returns {string[]}
   */
  getActiveAttemptsForNetwork(networkName) {
    const network = typeof networkName === "string" ? networkName.trim() : "";
    if (!network) return [];
    const seen = new Set();
    for (const record of this.#attachments.values()) {
      if (record.networkName === network) {
        for (const attemptId of record.activeAttemptIds) {
          seen.add(attemptId);
        }
      }
    }
    return Array.from(seen);
  }

  #validateArgs(runnerContainer, networkName, attemptId) {
    const container = typeof runnerContainer === "string" ? runnerContainer.trim() : "";
    const network = typeof networkName === "string" ? networkName.trim() : "";
    const attempt = typeof attemptId === "string" ? attemptId.trim() : "";
    if (!SAFE_CONTAINER_NAME_RE.test(container)) {
      throw new NetworkAttachmentError(
        "INVALID_CONTAINER_NAME",
        `Nieprawidłowa nazwa kontenera runnera: '${String(runnerContainer ?? "")}'.`,
      );
    }
    if (!SAFE_NETWORK_NAME_RE.test(network)) {
      throw new NetworkAttachmentError(
        "INVALID_NETWORK_NAME",
        `Nieprawidłowa nazwa sieci Docker: '${String(networkName ?? "")}'.`,
      );
    }
    if (!attempt) {
      throw new NetworkAttachmentError("INVALID_ATTEMPT_ID", "Wymagany niepusty identyfikator attemptId.");
    }
    return { container, network, attempt };
  }

  #loadFromDisk() {
    if (!existsSync(this.stateFile)) {
      return;
    }
    let parsed;
    try {
      parsed = JSON.parse(readFileSync(this.stateFile, "utf8"));
    } catch {
      return;
    }
    if (!parsed || typeof parsed !== "object") {
      return;
    }

    const list = Array.isArray(parsed.attachments) ? parsed.attachments : [];
    for (const item of list) {
      if (!item || typeof item !== "object") continue;
      const container = typeof item.runner_container === "string" ? item.runner_container.trim() : "";
      const network = typeof item.network_name === "string" ? item.network_name.trim() : "";
      if (!SAFE_CONTAINER_NAME_RE.test(container) || !SAFE_NETWORK_NAME_RE.test(network)) continue;
      const ids = Array.isArray(item.active_attempt_ids)
        ? item.active_attempt_ids
            .filter((v) => typeof v === "string" && v.trim().length > 0)
            .map((v) => v.trim())
        : [];
      if (ids.length === 0) continue;
      this.#attachments.set(makePairKey(container, network), {
        runnerContainer: container,
        networkName: network,
        activeAttemptIds: new Set(ids),
      });
    }
  }

  #persistToDisk() {
    const attachments = Array.from(this.#attachments.values())
      .filter((rec) => rec.activeAttemptIds.size > 0)
      .sort((a, b) =>
        a.runnerContainer === b.runnerContainer
          ? a.networkName.localeCompare(b.networkName)
          : a.runnerContainer.localeCompare(b.runnerContainer),
      )
      .map((rec) => ({
        runner_container: rec.runnerContainer,
        network_name: rec.networkName,
        active_attempt_ids: Array.from(rec.activeAttemptIds),
      }));

    mkdirSync(path.dirname(this.stateFile), { recursive: true });
    this.#tmpSeq += 1;
    const tmpPath = `${this.stateFile}.${process.pid}.${this.#tmpSeq}.tmp`;
    try {
      writeFileSync(
        tmpPath,
        `${JSON.stringify({ version: 1, updated_at: new Date().toISOString(), attachments }, null, 2)}\n`,
        "utf8",
      );
      renameSync(tmpPath, this.stateFile);
    } catch (err) {
      try {
        rmSync(tmpPath, { force: true });
      } catch {
        // Ignore best-effort tmp cleanup failure.
      }
      throw err;
    }
  }

  /**
   * @template T
   * @param {string} pairKey
   * @param {() => Promise<T>} fn
   * @returns {Promise<T>}
   */
  #withPairLock(pairKey, fn) {
    const prev = this.#pairLocks.get(pairKey) ?? Promise.resolve();
    const next = prev.then(fn, fn);
    const tail = next.then(
      () => undefined,
      () => undefined,
    );
    this.#pairLocks.set(pairKey, tail);
    tail.finally(() => {
      if (this.#pairLocks.get(pairKey) === tail) {
        this.#pairLocks.delete(pairKey);
      }
    });
    return next;
  }
}
