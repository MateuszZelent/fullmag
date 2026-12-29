#!/usr/bin/env node
/**
 * Fullmag Checkout Provisioner Agent (Host-side outbound-pull agent for TestLab / FullMagValid v4).
 *
 * Security & Governance Contract (`AGENTS.md`, `Spec §2.1–2.3`):
 * - Runs on the WSL/Linux host and connects OUTBOUND to TestLab Portal (`http://127.0.0.1:4180`).
 * - Zero inbound host ports, zero Windows/WSL firewall rules, NEVER mounts /var/run/docker.sock
 *   inside TestLab containers (`portal`, `runner-ui`, `runner-solver`).
 * - Manages a bounded reusable worktree & Compose pool `valid-slot-1..K` via `SlotPoolManager`
 *   (`scripts/fullmag_storage.py register`, `scripts/docker_dev.py up`, and
 *   `scripts/worktree_lifecycle.py close --remove-worktree --allow-unmerged` — zero `--force`!).
 * - Protects Multi-GPU concurrent runner attachments via `RefcountedNetworkRegistry` (`0 -> 1` connect,
 *   `1 -> 0` disconnect, persisted atomically across provisioner restarts).
 * - Runs 3 independent non-blocking concurrency pools (`fast_rpc` = 4, `cleanup,reconcile` = 4,
 *   `build_up` = K) so `cleanup` and `fast_rpc` (`git_diff_files`, `translate_mx3`) never block behind
 *   long `docker_dev.py up` builds.
 */
import { execFile, execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { applyGpuVisibility, parseNvidiaSmiGpuList } from "../../workers/common/src/gpu-visibility.mjs";
import {
  DEFAULT_KEEP_BUILDKIT,
  DEFAULT_KEEP_DEV_IMAGES,
  createInventoryScanState,
  defaultBuildExecCommand,
  findLocalDevBackendImage,
  resolveMaxBuiltBytes,
  resolveMaxBuiltVersions,
  resolveSharedStorageContext,
  runPostBuildCleanup,
  scanBuiltPackages,
  sweepNeverStartedHelpers,
} from "./build-inventory.mjs";
import { RefcountedNetworkRegistry } from "./network-attachments.mjs";
import {
  SlotPoolManager,
  defaultExecCommand,
  sanitizeBuildLogLine,
  startSlotContainerLogTailer,
} from "./slot-pool.mjs";

export { parseNvidiaSmiGpuList };

const PORTAL_URL = (
  process.env.FULLMAGVALID_HUB_URL ||
  process.env.TESTLAB_PORTAL_URL ||
  "http://127.0.0.1:4180"
).replace(/\/+$/, "");
const TOKEN = (
  process.env.FULLMAGVALID_PROVISIONER_TOKEN ||
  process.env.TESTLAB_PROVISIONER_TOKEN ||
  "testlab-local-provisioner-token-v1"
).trim();
const NODE_ID = (process.env.FULLMAGVALID_NODE_ID || os.hostname()).trim();
const NODE_DISPLAY_NAME = (process.env.FULLMAGVALID_NODE_DISPLAY_NAME || NODE_ID).trim();
const COMMIT_SHA_RE = /^[0-9a-f]{40}$/i;
const SAFE_DOCKER_IMAGE_RE = /^[a-zA-Z0-9][a-zA-Z0-9._:/-]+$/;
const AUTO_DEV_BACKEND_IMAGE_ALIAS = "auto:fullmag-dev-backend";
const REPO_SUITE_SAFE_ENV_RE = /^[A-Z_][A-Z0-9_]*$/;
const RUNNER_UI_CONTAINER =
  process.env.FULLMAGVALID_RUNNER_UI_CONTAINER ||
  process.env.TESTLAB_RUNNER_UI_CONTAINER ||
  "testlab-runner-ui-1";
const RUNNER_SOLVER_CONTAINER =
  process.env.FULLMAGVALID_RUNNER_SOLVER_CONTAINER ||
  process.env.TESTLAB_RUNNER_SOLVER_CONTAINER ||
  "testlab-runner-solver-1";
const SAFE_NETWORK_NAME_RE = /^[a-zA-Z0-9][a-zA-Z0-9_.-]+$/;
const SAFE_EPHEMERAL_DIR_RE = /^\/tmp\/testlab-ephemeral-[a-zA-Z0-9_-]+$/;
const SAFE_CONTAINER_NAME_RE = /^[a-zA-Z0-9][a-zA-Z0-9_.-]+$/;
const ALLOWED_BACKEND_CONTAINER_RE = /^fullmag-(?:master|worktree-[a-z0-9._-]+)-backend(?:-\d+)?$/i;
const ALLOWED_COMPOSE_NETWORK_RE = /^fullmag-(?:master|worktree-[a-z0-9._-]+)_default$/i;
const EXEC_SOLVER_SAFE_ENV_RE =
  /^(?:FULLMAGVALID_[A-Z0-9_]+|TESTLAB_[A-Z0-9_]+|CUDA_VISIBLE_DEVICES|NVIDIA_VISIBLE_DEVICES|PYTHONUNBUFFERED)$/;
// Standalone agent, no compiled @testlab/contracts dependency on the host.
const MAX_SCENARIO_TIMEOUT_S = 259_200;
// Match runner-solver's outage tolerance through claim, renewal and handoff.
const BUILD_JOB_LEASE_S = 30 * 60;
const EXEC_SOLVER_MAX_STDOUT_CHARS = 512 * 1024;
const DEFAULT_REPO_SUITE_TIMEOUT_MS = 30 * 60 * 1000;
const REPO_SUITE_MAX_OUTPUT_CHARS = 512 * 1024;
const POLL_MS = Math.max(
  20,
  Number(process.env.FULLMAG_PROVISIONER_POLL_MS || process.env.TESTLAB_PROVISIONER_POLL_MS || "1000"),
);

export const MODULE_REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");

let mainRepo;

export async function resolveRepoSuiteDockerSpec({
  image,
  cmd,
  env = null,
  workspacePath,
  containerLabel,
  execCommand = defaultBuildExecCommand,
}) {
  const normalizedImage = String(image ?? "python:3.12-slim").trim();
  const normalizedCmd = Array.isArray(cmd) ? cmd.map(String) : [];
  if (normalizedCmd.length === 0 || !SAFE_DOCKER_IMAGE_RE.test(normalizedImage)) {
    throw new Error(
      `Nieprawidłowa konfiguracja repo_suite (image='${normalizedImage}', cmd_len=${normalizedCmd.length}).`,
    );
  }

  const envArgs = [];
  if (env && typeof env === "object" && !Array.isArray(env)) {
    for (const [key, value] of Object.entries(env)) {
      if (!REPO_SUITE_SAFE_ENV_RE.test(key)) {
        throw new Error(`Nieprawidłowa nazwa zmiennej środowiskowej repo_suite: '${key}'.`);
      }
      if (typeof value !== "string" || value.length > 4096 || value.includes("\0")) {
        throw new Error(`Nieprawidłowa wartość zmiennej środowiskowej repo_suite '${key}'.`);
      }
      envArgs.push("-e", `${key}=${value}`);
    }
  }

  let resolvedImage = normalizedImage;
  let clearEntrypoint = false;
  if (normalizedImage === AUTO_DEV_BACKEND_IMAGE_ALIAS) {
    const devImage = await findLocalDevBackendImage({ execCommand });
    if (!devImage) {
      throw new Error(
        "Brak lokalnego obrazu fullmag/development-backend:inputs-* wymaganego przez repo_suite (zbuduj środowisko przez just docker-dev).",
      );
    }
    resolvedImage = devImage;
    clearEntrypoint = true;
  }

  const dockerArgs = [
    "run",
    "--rm",
    "--name",
    containerLabel,
    "--network",
    "none",
    "--memory",
    "2g",
    "--pids-limit",
    "256",
    ...envArgs,
    "-v",
    `${workspacePath}:/workspace:ro`,
    "-w",
    "/workspace",
    ...(clearEntrypoint ? ["--entrypoint", ""] : []),
    resolvedImage,
    ...normalizedCmd,
  ];
  return { resolvedImage, dockerArgs };
}

function resolveRunnerContainerForWorker(
  workerId,
  { runnerSolverContainer = RUNNER_SOLVER_CONTAINER, runnerUiContainer = RUNNER_UI_CONTAINER } = {},
  jobKind = "",
) {
  if (jobKind === "ui_recorder_session") {
    return runnerUiContainer;
  }
  if (typeof workerId === "string" && workerId.trim().startsWith("runner-solver")) {
    return runnerSolverContainer;
  }
  return runnerUiContainer;
}

export function resolveMainRepo(candidate) {
  const abs = path.resolve(candidate);
  if (existsSync(path.join(abs, "scripts", "docker_dev.py"))) return abs;
  try {
    const common = execFileSync("git", ["-C", process.cwd(), "rev-parse", "--git-common-dir"], {
      encoding: "utf8",
    }).trim();
    const resolved = path.resolve(process.cwd(), common, "..");
    if (existsSync(path.join(resolved, "scripts", "docker_dev.py"))) return resolved;
  } catch {
    // Fall through.
  }
  return abs;
}

function createSerialMutex() {
  let chain = Promise.resolve();
  return function withMutex(fn) {
    const next = chain.then(fn, fn);
    chain = next.then(
      () => undefined,
      () => undefined,
    );
    return next;
  };
}

function createConcurrencyPool(rawLimit) {
  const parsed = Number(rawLimit);
  const limit = Number.isFinite(parsed) && parsed >= 1 ? Math.trunc(parsed) : 1;
  let active = 0;
  /** @type {Array<() => void>} */
  const runQueue = [];
  /** @type {Set<() => void>} */
  const capacityListeners = new Set();
  /** @type {Set<Promise<unknown>>} */
  const activePromises = new Set();

  function notifyCapacity() {
    while (active < limit && runQueue.length > 0) {
      const next = runQueue.shift();
      if (next) next();
    }
    if (active < limit && capacityListeners.size > 0) {
      for (const listener of Array.from(capacityListeners)) {
        if (active >= limit) break;
        capacityListeners.delete(listener);
        listener();
      }
    }
  }

  return {
    limit,
    hasCapacity() {
      return active < limit;
    },
    stats() {
      return { active, queued: runQueue.length, limit };
    },
    waitForCapacity(signal) {
      if (signal?.aborted || active < limit) {
        return Promise.resolve();
      }
      return new Promise((resolve) => {
        const onWake = () => {
          signal?.removeEventListener("abort", onAbort);
          resolve();
        };
        const onAbort = () => {
          capacityListeners.delete(onWake);
          resolve();
        };
        capacityListeners.add(onWake);
        signal?.addEventListener("abort", onAbort, { once: true });
      });
    },
    async run(taskFn) {
      while (active >= limit) {
        await new Promise((resolve) => {
          runQueue.push(resolve);
        });
      }
      active += 1;
      let taskPromise;
      taskPromise = (async () => {
        try {
          return await taskFn();
        } finally {
          active -= 1;
          activePromises.delete(taskPromise);
          notifyCapacity();
        }
      })();
      activePromises.add(taskPromise);
      return taskPromise;
    },
    async drain() {
      while (activePromises.size > 0 || runQueue.length > 0) {
        await Promise.allSettled(Array.from(activePromises));
      }
    },
  };
}

function resolveProvisionJobLane(job) {
  const explicit = typeof job?.lane === "string" ? job.lane.trim() : "";
  if (
    explicit === "fast_rpc" ||
    explicit === "cleanup" ||
    explicit === "reconcile" ||
    explicit === "build_up"
  ) {
    return explicit;
  }
  const mode = typeof (job?.mode ?? job?.payload?.mode) === "string" ? (job.mode ?? job.payload.mode).trim() : "";
  if (mode === "cleanup") return "cleanup";
  if (mode === "reconcile") return "reconcile";
  const rpcKind = job?.rpc_kind ?? job?.payload?.rpc_kind;
  if (typeof rpcKind === "string" && rpcKind.trim().length > 0) {
    return "fast_rpc";
  }
  return "build_up";
}

/**
 * Creates the 3-pool non-blocking provisioner lane dispatcher (`Spec §2.1`):
 * - `fast_rpc` pool (default concurrency 4)
 * - `cleanup` + `reconcile` shared pool (default concurrency 4)
 * - `build_up` pool (default concurrency K)
 */
export function createProvisionerDispatcher({
  fastRpcConcurrency = 4,
  cleanupConcurrency = 4,
  buildConcurrency = 2,
  handlers = {},
} = {}) {
  const fastRpcPool = createConcurrencyPool(fastRpcConcurrency);
  const cleanupPool = createConcurrencyPool(cleanupConcurrency);
  const buildPool = createConcurrencyPool(buildConcurrency);

  function getPoolForLane(lane) {
    if (lane === "fast_rpc") return fastRpcPool;
    if (lane === "cleanup" || lane === "reconcile") return cleanupPool;
    if (lane === "build_up") return buildPool;
    throw new Error(`Nieznany pas zadania provisionera: '${String(lane)}'.`);
  }

  return {
    resolveLane: resolveProvisionJobLane,
    hasCapacity(lane) {
      return getPoolForLane(lane).hasCapacity();
    },
    waitForCapacity(lane, signal) {
      return getPoolForLane(lane).waitForCapacity(signal);
    },
    stats() {
      return {
        fast_rpc: fastRpcPool.stats(),
        cleanup: cleanupPool.stats(),
        build_up: buildPool.stats(),
      };
    },
    async dispatch(job) {
      const lane = resolveProvisionJobLane(job);
      const pool = getPoolForLane(lane);
      const handler = handlers?.[lane];
      if (typeof handler !== "function") {
        throw new Error(`Brak zarejestrowanego handlera dla pasa '${lane}'.`);
      }
      return pool.run(() => handler(job));
    },
    async drain() {
      await Promise.all([fastRpcPool.drain(), cleanupPool.drain(), buildPool.drain()]);
    },
  };
}

function parseDockerPsOutput(raw) {
  const out = [];
  for (const line of String(raw || "").split(/\r?\n/)) {
    if (!line.trim()) continue;
    const [name = "", status = "", ports = "", project = "", networks = ""] = line.split("\t");
    const portMatch = ports.match(/(?:127\.0\.0\.1|0\.0\.0\.0):(\d+)->8080\/tcp/);
    out.push({
      name,
      status,
      ports,
      project,
      networks: networks
        .split(",")
        .map((n) => n.trim())
        .filter(Boolean),
      healthy: /\(healthy\)/i.test(status),
      running: /^Up\b/i.test(status),
      frontendPort: portMatch ? Number(portMatch[1]) : null,
    });
  }
  return out;
}

const DOCKER_PS_FORMAT_ARGS = [
  "ps",
  "--format",
  "{{.Names}}\t{{.Status}}\t{{.Ports}}\t{{.Label \"com.docker.compose.project\"}}\t{{.Networks}}",
];

function listDockerContainers(requireInventory = false) {
  try {
    const raw = execFileSync("docker", DOCKER_PS_FORMAT_ARGS, { encoding: "utf8", timeout: 8000 });
    return parseDockerPsOutput(raw);
  } catch (error) {
    if (requireInventory) throw error;
    return [];
  }
}

async function listDockerContainersAsync(execCmd) {
  try {
    const res = await execCmd("docker", DOCKER_PS_FORMAT_ARGS, { timeoutMs: 8000 });
    if (res.exitCode !== 0) return [];
    return parseDockerPsOutput(res.stdout);
  } catch {
    return [];
  }
}

export function formatGpuDevicesLabel(devices) {
  if (!Array.isArray(devices) || devices.length === 0) return null;
  if (devices.length === 1) return devices[0].model;
  const counts = new Map();
  for (const dev of devices) {
    counts.set(dev.model, (counts.get(dev.model) || 0) + 1);
  }
  return Array.from(counts.entries())
    .map(([model, count]) => (count > 1 ? `${count}× ${model}` : model))
    .join(" + ");
}

const gpuQuery = ["--query-gpu=index,uuid,name,memory.total", "--format=csv,noheader,nounits"];
const gpuProbeOptions = { encoding: "utf8", timeout: 5000, stdio: ["ignore", "pipe", "ignore"] };

function hostGpuInventory() {
  return parseNvidiaSmiGpuList(execFileSync("nvidia-smi", gpuQuery, gpuProbeOptions));
}

function inspectGpuContainer(containerName) {
  const raw = execFileSync("docker", ["inspect", "--type", "container", containerName], gpuProbeOptions);
  return JSON.parse(raw)[0];
}

function solverGpuInventory(containerName) {
  const container = inspectGpuContainer(containerName);
  if (!container?.State?.Running || !/^[a-f0-9]{64}$/.test(container.Id) ||
      !container.Config || !Array.isArray(container.Config.Env ?? []) || !container.HostConfig) return [];
  const env = Object.create(null);
  for (const entry of container.Config.Env ?? []) {
    const eq = entry.indexOf("=");
    if (eq > 0) env[entry.slice(0, eq)] = entry.slice(eq + 1);
  }
  const requests = (container.HostConfig.DeviceRequests ?? []).filter((request) => {
    if (request?.Driver) return request.Driver === "nvidia";
    return request?.Capabilities?.some((group) => Array.isArray(group) && group.includes("gpu"));
  });
  // Overlapping driver requests have no single, portable UUID mapping in a host-only probe.
  if (requests.length > 1) return [];
  const [request] = requests;
  const ids = request?.DeviceIDs ?? [];
  const count = request?.Count ?? 0;
  if (!Array.isArray(ids) || !ids.every((id) => typeof id === "string" && id.length > 0) ||
      !Number.isInteger(count) || count < -1 || (ids.length && count !== 0)) return [];

  let live;
  try {
    live = parseNvidiaSmiGpuList(execFileSync("docker", ["exec", container.Id, "nvidia-smi", ...gpuQuery], gpuProbeOptions));
  } catch {
    // Positive counts name no particular UUID. Only explicit IDs or an unlimited grant support host fallback.
    if (!ids.length && count !== -1) return [];
    const host = hostGpuInventory();
    const current = inspectGpuContainer(containerName);
    if (current?.Id !== container.Id || !current.State?.Running) return [];
    return applyGpuVisibility(host, env, host, ids);
  }
  if (request && !ids.length && count !== -1 && live.length > count) return [];
  const selectors = [...ids, ...(env.NVIDIA_VISIBLE_DEVICES ?? "").split(",")].map((s) => s.trim());
  // Host-facing ordinals can differ from container ordinals even for a single physical card.
  // Exact live UUIDs need no second probe. Other selectors must be resolved on the host.
  const needsHost = selectors.some((s) => s && !["all", "none", "void"].includes(s) && !live.some((gpu) => gpu.uuid === s));
  return applyGpuVisibility(live, env, needsHost ? hostGpuInventory() : live, ids);
}

export function detectHostGpus() {
  let devices = [];
  try {
    const solver = listDockerContainers(true).find((container) => container.name === RUNNER_SOLVER_CONTAINER && container.running);
    devices = solver ? solverGpuInventory(solver.name) : applyGpuVisibility(hostGpuInventory(), process.env);
  } catch {
    // An uninspectable solver or failed inventory provides no schedulable UUIDs.
  }
  return { gpu_available: devices.length > 0, gpu_label: formatGpuDevicesLabel(devices), gpu_devices: devices };
}

// Inventory can scan many checkouts while a build holds a time-limited Hub lease.
// Keep the reads serial, but let the event loop deliver heartbeats between them.
function readInventoryCommand(bin, args, timeout, maxBuffer = 1024 * 1024) {
  return new Promise((resolve, reject) => {
    execFile(bin, args, {
      encoding: "utf8", timeout, maxBuffer,
      ...(bin === "git" ? { env: { ...process.env, GIT_OPTIONAL_LOCKS: "0" } } : {}),
    }, (error, stdout) => error ? reject(error) : resolve(stdout));
  });
}

async function inspectCheckoutGitState(wtPath, headSha) {
  let commitDate = null;
  let dirty = false;
  let snapshotSha = null;
  try {
    commitDate = (await readInventoryCommand(
      "git", ["-C", wtPath, "show", "-s", "--format=%cI", "HEAD"], 5000,
    )).trim() || null;
  } catch {
    // Ignore
  }
  try {
    const statusOut = await readInventoryCommand("git", ["-C", wtPath, "status", "--porcelain"], 6000);
    dirty = statusOut.trim().length > 0;
    if (dirty) {
      const diffOut = await readInventoryCommand("git", ["-C", wtPath, "diff", "HEAD"], 8000, 8 * 1024 * 1024);
      snapshotSha = createHash("sha256")
        .update(`${headSha}\0${statusOut}\0${diffOut}`, "utf8")
        .digest("hex");
    } else if (headSha) {
      snapshotSha = createHash("sha256").update(`clean:${headSha}`, "utf8").digest("hex");
    }
  } catch {
    // Best-effort snapshot
  }
  return { commit_date: commitDate, dirty, source_snapshot_sha256: snapshotSha };
}

function parseRepoSuiteCases(output, fallbackSuite) {
  const cases = [];
  const seen = new Set();
  const pyRe = /^([^\s]+)\s+\(([^)]+)\)\s+\.\.\.\s+(ok|FAIL|ERROR|skipped)(?:\s+(.*))?$/;
  const tapRe = /^\s*(ok|not ok)\s+\d+\s+-\s+(.+?)\s*$/;
  for (const rawLine of output.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    const mPy = line.match(pyRe);
    if (mPy) {
      const statusMap = { ok: "passed", FAIL: "failed", ERROR: "error", skipped: "skipped" };
      const key = `${mPy[2]}::${mPy[1]}`;
      if (!seen.has(key)) {
        seen.add(key);
        cases.push({
          name: mPy[1],
          suite_name: mPy[2],
          status: statusMap[mPy[3]] || "error",
          duration_ms: null,
          message: mPy[4] ? mPy[4].trim() : null,
        });
      }
      continue;
    }
    const mTap = rawLine.match(tapRe);
    if (mTap) {
      const key = `${fallbackSuite}::${mTap[2]}`;
      if (!seen.has(key)) {
        seen.add(key);
        cases.push({
          name: mTap[2].trim(),
          suite_name: fallbackSuite,
          status: mTap[1] === "ok" ? "passed" : "failed",
          duration_ms: null,
          message: null,
        });
      }
    }
  }
  return cases;
}

async function createCleanEvalWorktreeForRepoSuite(targetSha, { repoDir, projectRoot, execCmd, withGitLock, pushLog }) {
  if (!COMMIT_SHA_RE.test(targetSha)) {
    throw new Error(`Nieprawidłowy target_commit SHA: '${targetSha}'`);
  }
  const shortSha = targetSha.slice(0, 10).toLowerCase();
  const suffix = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
  const evalDir = path.join(projectRoot, "worktrees", `_eval-${shortSha}-${suffix}`);

  await withGitLock(async () => {
    const catRes = await execCmd("git", ["-C", repoDir, "cat-file", "-e", `${targetSha}^{commit}`], {
      cwd: repoDir,
      timeoutMs: 8000,
    });
    if (catRes.exitCode !== 0) {
      pushLog?.(`[PROVISIONER] Pobieranie commita ${shortSha} z origin (git fetch)...`, "build");
      const fetchRes = await execCmd("git", ["-C", repoDir, "fetch", "origin"], {
        cwd: repoDir,
        timeoutMs: 60_000,
      });
      if (fetchRes.exitCode !== 0) {
        throw new Error(`Nie udało się pobrać commita ${shortSha}: ${(fetchRes.stderr || fetchRes.stdout).trim()}`);
      }
    }
    pushLog?.(`[PROVISIONER] Tworzenie czystego worktree tylko-do-odczytu ${evalDir} @ ${shortSha}...`, "build");
    const addRes = await execCmd("git", ["-C", repoDir, "worktree", "add", "--detach", evalDir, targetSha], {
      cwd: repoDir,
      timeoutMs: 30_000,
    });
    if (addRes.exitCode !== 0) {
      throw new Error(`Nie udało się utworzyć worktree ${evalDir}: ${(addRes.stderr || addRes.stdout).trim()}`);
    }
  });

  return evalDir;
}

async function removeCleanEvalWorktree(evalDir, { repoDir, execCmd, withGitLock, pushLog }) {
  if (!evalDir || !path.basename(evalDir).startsWith("_eval-")) return;
  await withGitLock(async () => {
    const statusRes = await execCmd("git", ["-C", evalDir, "status", "--porcelain"], {
      cwd: repoDir,
      timeoutMs: 8000,
    });
    if (statusRes.exitCode !== 0 || statusRes.stdout.trim().length > 0) {
      pushLog?.(
        `[PROVISIONER] Odmowa usunięcia nieczystego worktree ewaluacyjnego ${evalDir} (zakaz używania flagi wymuszenia).`,
        "stderr",
      );
      return;
    }
    const rmRes = await execCmd("git", ["-C", repoDir, "worktree", "remove", evalDir], {
      cwd: repoDir,
      timeoutMs: 15_000,
    });
    if (rmRes.exitCode === 0) {
      pushLog?.(`[PROVISIONER] Usunięto czyste tymczasowe worktree ewaluacyjne ${evalDir}.`, "system");
    }
  });
}

async function discoverRegisteredCheckouts(repoDir = mainRepo, nodeId = NODE_ID) {
  const containers = parseDockerPsOutput(
    await readInventoryCommand("docker", DOCKER_PS_FORMAT_ARGS, 8000).catch(() => ""),
  );
  let raw = "";
  try {
    raw = await readInventoryCommand("git", ["-C", repoDir, "worktree", "list", "--porcelain"], 8000);
  } catch {
    return [];
  }

  const blocks = raw.split(/\n\n+/).filter((b) => b.trim().length > 0);
  const checkouts = [];
  const seenIds = new Set();
  for (const block of blocks) {
    const lines = block.split(/\r?\n/);
    let wtPath = "";
    let headSha = "";
    let branch = "detached";
    for (const line of lines) {
      if (line.startsWith("worktree ")) wtPath = line.slice("worktree ".length).trim();
      else if (line.startsWith("HEAD ")) headSha = line.slice("HEAD ".length).trim();
      else if (line.startsWith("branch ")) {
        branch = line.slice("branch ".length).trim().replace(/^refs\/heads\//, "");
      }
    }
    if (!wtPath || !existsSync(wtPath)) continue;
    const isMain = path.resolve(wtPath) === path.resolve(repoDir);
    const baseName = path.basename(wtPath);
    let checkoutId = isMain ? "master" : baseName;
    if (seenIds.has(checkoutId)) {
      const parentName = path.basename(path.dirname(wtPath));
      checkoutId = `${parentName}-${baseName}-${headSha.slice(0, 7)}`;
    }
    seenIds.add(checkoutId);
    const expectedPrefix = isMain ? "fullmag-master" : `fullmag-worktree-${baseName}`;

    const matchedFrontend = containers.find(
      (c) =>
        c.name.includes("frontend") &&
        (c.project === expectedPrefix ||
          c.project.startsWith(`${expectedPrefix}-`) ||
          c.name.startsWith(`${expectedPrefix}-`)),
    );
    const matchedBackend = containers.find(
      (c) =>
        c.name.includes("backend") &&
        (c.project === expectedPrefix ||
          c.project.startsWith(`${expectedPrefix}-`) ||
          c.name.startsWith(`${expectedPrefix}-`)),
    );

    const gitState = await inspectCheckoutGitState(wtPath, headSha);
    checkouts.push({
      checkout_id: checkoutId,
      label: isMain ? `master (${branch})` : `${checkoutId} (${branch})`,
      path: wtPath,
      branch,
      commit_sha: headSha,
      commit_date: gitState.commit_date,
      dirty: gitState.dirty,
      source_snapshot_sha256: gitState.source_snapshot_sha256,
      node_id: nodeId,
      compose_project: matchedFrontend?.project || matchedBackend?.project || expectedPrefix,
      is_main: isMain,
      running: Boolean(matchedFrontend?.running || matchedBackend?.running),
      healthy: Boolean((matchedFrontend ? matchedFrontend.healthy : true) && (!matchedBackend || matchedBackend.healthy)),
      backend_healthy: Boolean(matchedBackend?.running && matchedBackend?.healthy),
      frontend_port: matchedFrontend?.frontendPort ?? null,
      frontend_container: matchedFrontend?.name ?? null,
      backend_container: matchedBackend?.name ?? null,
      frontend_network: matchedFrontend?.networks?.[0] ?? matchedBackend?.networks?.[0] ?? null,
    });
  }
  return checkouts;
}

export function createPortalClient({
  portalUrl = PORTAL_URL,
  token = TOKEN,
  fetchImpl = globalThis.fetch,
  defaultTimeoutMs = 30_000,
} = {}) {
  const baseUrl = String(portalUrl).replace(/\/+$/, "");
  return async function portalRequest(route, body, { signal, timeoutMs } = {}) {
    const explicitTimeoutMs =
      typeof timeoutMs === "number" && Number.isFinite(timeoutMs) && timeoutMs > 0
        ? Math.trunc(timeoutMs)
        : null;
    // When caller supplies its own AbortSignal without an explicit timeoutMs (e.g.
    // confirmSolverResult's 60s AbortSignal.timeout), honor it without imposing a shorter default.
    const effectiveTimeoutMs = explicitTimeoutMs ?? (signal ? 0 : defaultTimeoutMs);
    const timeoutSignal =
      effectiveTimeoutMs > 0 ? AbortSignal.timeout(effectiveTimeoutMs) : null;
    const combinedSignal =
      signal && timeoutSignal
        ? AbortSignal.any([signal, timeoutSignal])
        : (signal ?? timeoutSignal ?? undefined);
    const res = await fetchImpl(`${baseUrl}${route}`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${token}`,
        "Content-Type": "application/json",
        Accept: "application/json",
      },
      body: JSON.stringify(body ?? {}),
      ...(combinedSignal ? { signal: combinedSignal } : {}),
    });
    if (res.status === 204) return { status: 204, data: null };
    const text = await res.text();
    try {
      return { status: res.status, data: text ? JSON.parse(text) : null };
    } catch (error) {
      // A reverse proxy may return text instead of the Hub's JSON error.
      throw Object.assign(error, { status: res.status });
    }
  };
}

function resolveContainerNetworkIp(containerName, networkName) {
  try {
    const raw = execFileSync(
      "docker",
      ["inspect", "-f", "{{json .NetworkSettings.Networks}}", containerName],
      { encoding: "utf8", timeout: 8000 },
    ).trim();
    const parsed = JSON.parse(raw);
    const entry = parsed?.[networkName];
    if (entry && typeof entry.IPAddress === "string" && entry.IPAddress.trim()) {
      return entry.IPAddress.trim();
    }
  } catch {
    // Fallback to container name if inspect fails.
  }
  return null;
}

async function resolveContainerNetworkIpAsync(containerName, networkName, execCmd) {
  try {
    const res = await execCmd(
      "docker",
      ["inspect", "-f", "{{json .NetworkSettings.Networks}}", containerName],
      { timeoutMs: 8000 },
    );
    if (res.exitCode !== 0 || !res.stdout.trim()) return null;
    const parsed = JSON.parse(res.stdout.trim());
    const entry = parsed?.[networkName];
    if (entry && typeof entry.IPAddress === "string" && entry.IPAddress.trim()) {
      return entry.IPAddress.trim();
    }
  } catch {
    // Fallback to container name if inspect fails.
  }
  return null;
}

async function checkLocalFullmagReady(port, fetchImpl = globalThis.fetch) {
  try {
    const res = await fetchImpl(`http://127.0.0.1:${port}/`, { redirect: "manual" });
    return res.status >= 200 && res.status < 400;
  } catch {
    return false;
  }
}

export const EXEC_SOLVER_STAGE_SCRIPT = `
import base64, json, pathlib, sys
root = pathlib.Path(sys.argv[1]).resolve()
payload = json.loads(sys.stdin.read())
for item in payload.get("files", []):
    rel = str(item.get("path", "")).strip()
    if not rel or rel.startswith("/") or "\\\\" in rel or "\\x00" in rel:
        raise SystemExit(f"Unsafe path: {rel}")
    parts = rel.split("/")
    if any(p in ("", ".", "..") for p in parts):
        raise SystemExit(f"Unsafe path segments: {rel}")
    dest = (root / rel).resolve()
    if not str(dest).startswith(str(root) + "/"):
        raise SystemExit(f"Path escapes ephemeral root: {rel}")
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_bytes(base64.b64decode(item.get("content_base64", "")))
(root / "output").mkdir(parents=True, exist_ok=True)
(root / "temp").mkdir(parents=True, exist_ok=True)
`.trim();

export const EXEC_SOLVER_COLLECT_SCRIPT = `
import base64, json, pathlib, sys
root = pathlib.Path(sys.argv[1]).resolve()
out_dir = (root / "output").resolve()
rusage_path = (root / "_rusage.json").resolve()
rusage = None
if rusage_path.is_file():
    try:
        rusage = json.loads(rusage_path.read_text(encoding="utf-8"))
    except Exception:
        rusage = None
files = []
total_bytes = 0
max_total = 9 * 1024 * 1024
max_single = 2 * 1024 * 1024
max_archive_single = 8 * 1024 * 1024
deferred_archives = []
if out_dir.is_dir():
    for p in sorted(out_dir.rglob("*")):
        if p.is_symlink() or not p.is_file():
            continue
        rel = p.relative_to(out_dir).as_posix()
        parts = rel.split("/")
        if any(part.endswith(".zarr") for part in parts):
            continue
        if rel in ("_retained_final_field.tar.zst", "_retained_final_field.tar.gz", "final_field.zarr.tar.zst"):
            deferred_archives.append((rel, p))
            continue
        if len(parts) > 1 and p.suffix.lower() not in (".json", ".csv", ".txt", ".log", ".png", ".svg"):
            continue
        try:
            data = p.read_bytes()
        except Exception:
            continue
        if len(data) > max_single or total_bytes + len(data) > max_total:
            continue
        total_bytes += len(data)
        files.append({"path": rel, "content_base64": base64.b64encode(data).decode("ascii")})
    for rel, p in deferred_archives:
        try:
            data = p.read_bytes()
        except Exception:
            continue
        if len(data) > max_archive_single or total_bytes + len(data) > max_total:
            continue
        total_bytes += len(data)
        files.append({"path": rel, "content_base64": base64.b64encode(data).decode("ascii")})
print(json.dumps({"rusage": rusage, "output_files": files}))
`.trim();

function isSafeExecRelPath(rel) {
  if (!rel || typeof rel !== "string" || rel.length > 260 || rel.includes("\0") || rel.includes("\\") || rel.startsWith("/")) {
    return false;
  }
  return rel.split("/").every((seg) => seg.length > 0 && seg !== "." && seg !== "..");
}

function backendContainerHasGpu(containerName) {
  try {
    const container = inspectGpuContainer(containerName);
    const reqs = container?.HostConfig?.DeviceRequests ?? [];
    if (!Array.isArray(reqs)) return false;
    return reqs.some(
      (r) => Array.isArray(r?.Capabilities) && r.Capabilities.flat().some((cap) => cap === "gpu"),
    );
  } catch {
    return false;
  }
}

const SOLVER_NEUTRAL_PREFIXES = [
  "testlab/",
  "docs/",
  "public_docs/",
  "wiki/",
  ".agents/",
  ".github/",
  ".superpowers/",
];
const SOLVER_NEUTRAL_EXACT_FILES = new Set([
  "AGENTS.md",
  "CLAUDE.md",
  "README.md",
  "readme.md",
  "CITATION.cff",
  "CITATION.bib",
  ".zenodo.json",
  "SECURITY.md",
  "NOTICE",
  "LICENSE",
]);

export function isSolverNeutralRepoPath(rawPath) {
  const normalized = String(rawPath || "").replace(/\\/g, "/").replace(/^\/+/, "").trim();
  if (!normalized || normalized.includes("\0")) return false;
  const segments = normalized.split("/");
  if (segments.some((seg) => seg === "" || seg === "." || seg === "..")) return false;
  if (SOLVER_NEUTRAL_EXACT_FILES.has(normalized)) return true;
  return SOLVER_NEUTRAL_PREFIXES.some((prefix) => normalized.startsWith(prefix));
}

export function commitsHaveEquivalentSolverRuntime(
  liveCommitSha,
  expectedCommitSha,
  { repoPath = mainRepo, listChangedFiles } = {},
) {
  const live = String(liveCommitSha || "").trim().toLowerCase();
  const expected = String(expectedCommitSha || "").trim().toLowerCase();
  if (!COMMIT_SHA_RE.test(live) || !COMMIT_SHA_RE.test(expected)) {
    return { equivalent: false, exact: false, changedFiles: [], impactingFiles: [] };
  }
  if (live === expected) {
    return { equivalent: true, exact: true, changedFiles: [], impactingFiles: [] };
  }
  let changedFiles;
  try {
    if (typeof listChangedFiles === "function") {
      changedFiles = listChangedFiles(live, expected);
    } else {
      if (!repoPath) {
        return { equivalent: false, exact: false, changedFiles: [], impactingFiles: [] };
      }
      const rawDiff = execFileSync(
        "git",
        ["-C", repoPath, "-c", "core.quotepath=false", "diff", "--name-only", `${live}..${expected}`, "--"],
        { encoding: "utf8", timeout: 8000, stdio: ["ignore", "pipe", "ignore"] },
      );
      changedFiles = rawDiff
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean);
    }
  } catch {
    return { equivalent: false, exact: false, changedFiles: [], impactingFiles: [] };
  }
  if (!Array.isArray(changedFiles)) {
    return { equivalent: false, exact: false, changedFiles: [], impactingFiles: [] };
  }
  const impactingFiles = changedFiles.filter((file) => !isSolverNeutralRepoPath(file));
  return {
    equivalent: impactingFiles.length === 0,
    exact: false,
    changedFiles,
    impactingFiles,
  };
}

async function backendContainerMatchesCommit(containerName, _networkName, expectedCommitSha, opts = {}) {
  if (!expectedCommitSha || !COMMIT_SHA_RE.test(expectedCommitSha)) {
    return { matches: true, exact: true, liveCommit: null, note: null };
  }
  if (!ALLOWED_BACKEND_CONTAINER_RE.test(containerName)) {
    return { matches: false, exact: false, liveCommit: null, note: null };
  }
  try {
    const raw = execFileSync(
      "docker",
      [
        "exec",
        containerName,
        "/usr/local/bin/python3",
        "-c",
        'import json, urllib.request; d = json.loads(urllib.request.urlopen("http://127.0.0.1:8081/v2/platform/openapi.json", timeout=3).read()); ident = d.get("x-fullmag-build-identity") or (d.get("info") or {}).get("x-fullmag-build-identity") or {}; print(ident.get("git_commit", ""))',
      ],
      { encoding: "utf8", timeout: 8000, stdio: ["ignore", "pipe", "ignore"] },
    ).trim().toLowerCase();
    if (!raw) return { matches: true, exact: true, liveCommit: null, note: null };
    if (raw.startsWith(expectedCommitSha.slice(0, 12).toLowerCase())) {
      return { matches: true, exact: true, liveCommit: raw, note: null };
    }
    if (opts.allowEquivalent === false) {
      return { matches: false, exact: false, liveCommit: raw, note: null };
    }
    const equiv = commitsHaveEquivalentSolverRuntime(raw, expectedCommitSha, {
      repoPath: opts.repoPath || mainRepo,
      listChangedFiles: opts.listChangedFiles,
    });
    if (equiv.equivalent) {
      const sample = equiv.changedFiles.slice(0, 3).join(", ");
      const more = equiv.changedFiles.length > 3 ? ` (+${equiv.changedFiles.length - 3})` : "";
      const diffSummary = equiv.changedFiles.length > 0 ? `${sample}${more}` : "identyczne drzewo";
      return {
        matches: true,
        exact: false,
        liveCommit: raw,
        note: `binaria z ${raw.slice(0, 12)} są równoważne ${expectedCommitSha.slice(0, 12)} (zmiany wyłącznie poza kodem solvera: ${diffSummary})`,
      };
    }
    return { matches: false, exact: false, liveCommit: raw, note: null };
  } catch {
    return { matches: false, exact: false, liveCommit: null, note: null };
  }
}

export async function canReuseBackendContainer({
  target,
  backendContainer,
  frontendNetwork,
  gpuAccess,
  checkGpu = backendContainerHasGpu,
  checkCommit = backendContainerMatchesCommit,
}) {
  if (!target?.running || !backendContainer || !target.backend_healthy) {
    return {
      reusable: false,
      reason: "kontener backendu nie jest zdrowy (healthy)",
      note: null,
      liveCommit: null,
      exact: false,
    };
  }
  if (gpuAccess === "required" && !checkGpu(backendContainer)) {
    return {
      reusable: false,
      reason: "kontener backendu nie ma podpiętego GPU (--gpu-access required)",
      note: null,
      liveCommit: null,
      exact: false,
    };
  }
  const commitCheck = await checkCommit(backendContainer, frontendNetwork, target.commit_sha, {
    repoPath: target.path || mainRepo,
    allowEquivalent: !target.dirty,
  });
  const commitOk = typeof commitCheck === "boolean" ? commitCheck : Boolean(commitCheck?.matches);
  const commitNote = typeof commitCheck === "object" && commitCheck ? (commitCheck.note ?? null) : null;
  const liveCommit =
    typeof commitCheck === "object" && commitCheck && typeof commitCheck.liveCommit === "string"
      ? commitCheck.liveCommit.trim().toLowerCase()
      : null;
  const exactMatch = typeof commitCheck === "boolean" ? commitCheck : Boolean(commitCheck?.exact);
  if (!commitOk) {
    return {
      reusable: false,
      reason: `binaria w kontenerze ${backendContainer} nie odpowiadają docelowemu commitowi ${String(target.commit_sha || "").slice(0, 12)}`,
      note: null,
      liveCommit,
      exact: false,
    };
  }
  return { reusable: true, reason: null, note: commitNote, liveCommit, exact: exactMatch };
}

function buildEphemeralDir(attemptId) {
  const safeId = String(attemptId || "run").replace(/[^a-zA-Z0-9_-]/g, "_").slice(0, 48);
  return `/tmp/testlab-ephemeral-${safeId}`;
}

async function createEphemeralWorkspaceInContainerAsync(containerName, ephemeralDir, execCmd) {
  if (!SAFE_CONTAINER_NAME_RE.test(containerName) || !SAFE_EPHEMERAL_DIR_RE.test(ephemeralDir)) {
    throw new Error(`Niebezpieczna ścieżka katalogu izolowanego: ${ephemeralDir}`);
  }
  const res = await execCmd(
    "docker",
    ["exec", containerName, "mkdir", "-p", `${ephemeralDir}/results`, `${ephemeralDir}/temp`],
    { timeoutMs: 10_000 },
  );
  if (res.exitCode !== 0) {
    throw new Error(
      `Nie udało się utworzyć katalogu efemerycznego ${ephemeralDir} w ${containerName}: ${(res.stderr || res.stdout || `exitCode=${res.exitCode}`).trim()}`,
    );
  }
}

async function cleanupEphemeralWorkspaceInContainerAsync(containerName, ephemeralDir, execCmd) {
  if (!SAFE_CONTAINER_NAME_RE.test(containerName) || !SAFE_EPHEMERAL_DIR_RE.test(ephemeralDir)) {
    throw new Error(`Odmowa usunięcia ścieżki spoza prefiksu /tmp/testlab-ephemeral-*: ${ephemeralDir}`);
  }
  const rmRes = await execCmd("docker", ["exec", containerName, "rm", "-rf", ephemeralDir], {
    timeoutMs: 15_000,
  });
  if (rmRes.exitCode !== 0) {
    throw new Error(
      `Nie udało się usunąć katalogu ${ephemeralDir} w ${containerName}: ${(rmRes.stderr || rmRes.stdout || `exitCode=${rmRes.exitCode}`).trim()}`,
    );
  }
  const verifyRes = await execCmd(
    "docker",
    ["exec", containerName, "sh", "-c", `test ! -e '${ephemeralDir}'`],
    { timeoutMs: 10_000 },
  );
  if (verifyRes.exitCode !== 0) {
    throw new Error(`Potwierdzenie usunięcia katalogu ${ephemeralDir} w ${containerName} nie powiodło się.`);
  }
}

// Even with the 16-character worktree digest, valid-slot-1..6 fit Docker's
// 63-character bridge limit. Include the legacy name when recovering attachments.
function slotNetworks(project) {
  return [`${project}_fullmag`, `${project}_default`];
}

function slotAttempts(registry, project) {
  return new Set(slotNetworks(project).flatMap(name => registry.getActiveAttemptsForNetwork(name)));
}

function inferSlotIdFromJob(job, slotPool, attemptToSlot, attemptKey) {
  const direct = String(job?.slot_id || job?.payload?.slot_id || "").trim();
  if (direct && slotPool?.getSlot(direct)) return direct;

  if (attemptKey && attemptToSlot?.has(attemptKey)) {
    const mapped = attemptToSlot.get(attemptKey);
    if (mapped && slotPool?.getSlot(mapped)) return mapped;
  }

  if (attemptKey && slotPool) {
    const leased = slotPool.listSlots().find((s) => s.leased_attempt_id === attemptKey);
    if (leased) return leased.slot_id;
  }

  const candidates = [
    String(job?.backend_container || job?.payload?.backend_container || "").trim(),
    String(job?.attached_network || job?.payload?.attached_network || "").trim(),
  ];
  for (const { slot_id, compose_project: project } of slotPool?.listSlots() ?? []) {
    const resources = [`${project}-backend-1`, `${project}-backend`, ...slotNetworks(project)];
    if (candidates.some(candidate => resources.includes(candidate))) return slot_id;
  }
  return null;
}

function extractAttemptKey(job) {
  const candidates = [
    job?.attempt_id,
    job?.payload?.attempt_id,
    job?.payload?.ephemeral_attempt_id,
    job?.recorder_session_id,
    job?.payload?.recorder_session_id,
  ];
  for (const c of candidates) {
    if (typeof c === "string" && c.trim().length > 0) {
      return c.trim();
    }
  }
  return null;
}

export async function executeFastRpcJob(job, ctx) {
  const payload = job?.payload && typeof job.payload === "object" ? job.payload : job;
  const rpcKind = String(payload?.rpc_kind ?? job?.rpc_kind ?? "").trim();
  const claimedBy = typeof job?.claimed_by === "string" && job.claimed_by.trim() ? job.claimed_by.trim() : ctx.claimedBy;

  try {
    let result;
    if (rpcKind === "git_diff_files") {
      const baseSha = String(payload?.base_sha ?? payload?.baseSha ?? "").trim().toLowerCase();
      const headSha = String(payload?.head_sha ?? payload?.headSha ?? "").trim().toLowerCase();
      if (!COMMIT_SHA_RE.test(baseSha) || !COMMIT_SHA_RE.test(headSha)) {
        throw new Error(
          `[INVALID_GIT_DIFF_SHA] Wymagane 40-znakowe skróty SHA base_sha i head_sha (otrzymano '${baseSha}'..'${headSha}').`,
        );
      }

      const baseCheck = await ctx.execCmd(
        "git",
        ["-C", ctx.repoDir, "cat-file", "-e", `${baseSha}^{commit}`],
        { cwd: ctx.repoDir, timeoutMs: 8000 },
      );
      const headCheck = await ctx.execCmd(
        "git",
        ["-C", ctx.repoDir, "cat-file", "-e", `${headSha}^{commit}`],
        { cwd: ctx.repoDir, timeoutMs: 8000 },
      );
      if (baseCheck.exitCode !== 0 || headCheck.exitCode !== 0) {
        await ctx.withGitLock(() =>
          ctx.execCmd("git", ["-C", ctx.repoDir, "fetch", "origin"], {
            cwd: ctx.repoDir,
            timeoutMs: 60_000,
          }),
        );
      }

      const diffRes = await ctx.execCmd(
        "git",
        ["-C", ctx.repoDir, "diff", "--name-only", `${baseSha}..${headSha}`],
        { cwd: ctx.repoDir, timeoutMs: 15_000 },
      );
      if (diffRes.exitCode !== 0) {
        throw new Error(
          `[GIT_DIFF_FAILED] git diff --name-only ${baseSha.slice(0, 10)}..${headSha.slice(0, 10)} zakończył się błędem: ${(diffRes.stderr || diffRes.stdout).trim()}`,
        );
      }
      if (diffRes.stdoutTruncated) {
        throw new Error("[GIT_DIFF_TRUNCATED] Lista zmian przekracza limit odczytu fast RPC.");
      }
      const changedFiles = diffRes.stdout
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean);
      result = {
        changed_files: changedFiles,
        files: changedFiles,
        base_sha: baseSha,
        head_sha: headSha,
      };
    } else if (rpcKind === "translate_mx3") {
      const mx3Source = String(payload?.mx3_source ?? "");
      const rawStudyName = payload?.study_name ?? payload?.options?.study_name;
      const studyName =
        typeof rawStudyName === "string" && rawStudyName.trim().length > 0
          ? rawStudyName.trim()
          : "mx3_import";
      const importersPath = path.join(ctx.repoDir, "packages", "fullmag-py", "src", "fullmag", "importers");
      const srcPath = path.join(ctx.repoDir, "packages", "fullmag-py", "src");
      const standaloneCandidates = [
        path.join(ctx.repoDir, "testlab", "workers", "solver", "python"),
        path.join(ctx.repoDir, "workers", "solver", "python"),
        fileURLToPath(new URL("../../workers/solver/python", import.meta.url)),
      ];
      const pyPaths = [];
      if (existsSync(importersPath)) pyPaths.push(importersPath);
      if (existsSync(srcPath)) pyPaths.push(srcPath);
      for (const cand of standaloneCandidates) {
        if (existsSync(path.join(cand, "mx3", "valid_bridge.py")) && !pyPaths.includes(cand)) {
          pyPaths.push(cand);
        }
      }
      if (process.env.PYTHONPATH) pyPaths.push(process.env.PYTHONPATH);
      const pythonPathEnv = pyPaths.join(path.delimiter);

      const runBridgeModule = (moduleName) =>
        new Promise((resolve) => {
          const child = execFile(
            "python3",
            ["-B", "-m", moduleName, `--study-name=${studyName}`],
            {
              cwd: ctx.repoDir,
              env: {
                ...process.env,
                ...(pythonPathEnv ? { PYTHONPATH: pythonPathEnv } : {}),
                PYTHONUNBUFFERED: "1",
              },
              timeout: 12_000,
              maxBuffer: 4 * 1024 * 1024,
            },
            (err, stdout, stderr) => {
              if (err) {
                const code = typeof err.code === "number" ? err.code : 1;
                resolve({
                  exitCode: code,
                  stdout: String(stdout || ""),
                  stderr: String(stderr || err.message || ""),
                });
                return;
              }
              resolve({ exitCode: 0, stdout: String(stdout || ""), stderr: String(stderr || "") });
            },
          );
          child.stdin?.end(mx3Source, "utf8");
        });

      let bridgeRes = await runBridgeModule("mx3.valid_bridge");
      if (bridgeRes.exitCode !== 0 && /No module named/i.test(bridgeRes.stderr)) {
        bridgeRes = await runBridgeModule("fullmag.importers.mx3.valid_bridge");
      }
      if (bridgeRes.exitCode !== 0) {
        throw new Error(
          `[FAST_RPC_TRANSLATE_MX3_FAILED] ${(bridgeRes.stderr || bridgeRes.stdout || `exitCode=${bridgeRes.exitCode}`).trim()}`,
        );
      }
      result = JSON.parse(bridgeRes.stdout);
    } else {
      throw new Error(`[UNSUPPORTED_FAST_RPC_KIND] Nieobsługiwany typ fast_rpc: '${rpcKind}'.`);
    }

    await ctx.portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
      claimed_by: claimedBy,
      status: "completed",
      result,
    });
    return result;
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    const codeMatch = message.match(/^\[([A-Z0-9_]+)\]/);
    await ctx
      .portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
        claimed_by: claimedBy,
        status: "failed",
        error_code: codeMatch?.[1] ?? "FAST_RPC_FAILED",
        error_detail: message,
        error: message,
      })
      .catch(() => {});
    throw err;
  }
}

export async function executeCleanupJob(job, ctx) {
  const payload = job?.payload && typeof job.payload === "object" ? job.payload : {};
  const claimedBy = typeof job?.claimed_by === "string" && job.claimed_by.trim() ? job.claimed_by.trim() : ctx.claimedBy;
  const attemptKey = extractAttemptKey(job);
  const networkAttemptId = attemptKey || String(job.job_id);
  const containerName = String(job.backend_container ?? payload.backend_container ?? "").trim();
  const ephemeralDir = String(job.ephemeral_dir ?? payload.ephemeral_dir ?? "").trim();
  const attachedNetwork = String(job.attached_network ?? payload.attached_network ?? "").trim();
  const workerId = job.worker_id ?? payload.worker_id;
  const jobKind = String(job.kind ?? payload.kind ?? "").trim();
  const attachedContainer =
    String(job.attached_container ?? payload.attached_container ?? "").trim() ||
    resolveRunnerContainerForWorker(workerId, ctx, jobKind);
  const slotId = inferSlotIdFromJob(job, ctx.slotPool, ctx.attemptToSlot, attemptKey);
  const slot = slotId ? ctx.slotPool?.getSlot(slotId) : null;
  const effectiveAttachedNetwork = attachedNetwork || (slot && slotNetworks(slot.compose_project).find(
    name => ctx.networkRegistry.getActiveAttempts(attachedContainer, name).includes(networkAttemptId),
  )) || "";

  const logQueue = [];
  const pushLog = (line, stream = "system", stageKey = "execution") => {
    logQueue.push({ stage_key: stageKey, stream, line, created_at: new Date().toISOString() });
  };
  const flushLogs = async () => {
    if (logQueue.length === 0) return;
    const batch = logQueue.splice(0, 200);
    await ctx
      .portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/logs`, { lines: batch })
      .catch(() => {});
  };

  // Renew the 60s cleanup job lease every 20s while slot release probes or eviction run
  // so dead provisioners still expire in 60s, while live retries never race with Hub reconcile.
  const cleanupHeartbeatMs =
    typeof ctx.jobHeartbeatMs === "number" && Number.isFinite(ctx.jobHeartbeatMs) && ctx.jobHeartbeatMs > 0
      ? Math.min(ctx.jobHeartbeatMs, 20_000)
      : 20_000;
  const cleanupLeaseHeartbeatTimer = setInterval(() => {
    ctx
      .portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/heartbeat`, {
        claimed_by: claimedBy,
        lease_ttl_s: 60,
      })
      .catch(() => {});
  }, cleanupHeartbeatMs);
  cleanupLeaseHeartbeatTimer.unref?.();

  try {
    const cleanupAction = String(payload?.action ?? job?.action ?? "").trim();
    if (cleanupAction === "cleanup_build_cache") {
      if (typeof ctx.runBuildCacheCleanup !== "function") {
        throw new Error("Funkcja sprzątania pamięci podręcznej buildów nie jest skonfigurowana na tej stacji.");
      }
      pushLog("[CLEANUP] Rozpoczynanie bezpiecznego sprzątania pamięci podręcznej buildów Fullmaga...");
      const report = await ctx.runBuildCacheCleanup({
        trigger: "manual",
        ...(payload.max_built_versions !== undefined ? { maxBuiltVersions: payload.max_built_versions } : {}),
      });
      pushLog(
        `[CLEANUP] Sprzątanie zakończone (${report.status}): zachowano ${report.kept_built_versions}/${report.max_built_versions} buildów, usunięto ${report.evicted_package_keys.length} pakietów i ${report.removed_slot_images.length} obrazów slotów.`,
      );
      await flushLogs();
      const result = { action: "cleanup_build_cache", report };
      await ctx.portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
        claimed_by: claimedBy,
        status: "ready",
        result,
      });
      return result;
    }

    if (cleanupAction === "evict_slot") {
      if (!slotId || !ctx.slotPool) {
        throw new Error("Zadanie evict_slot wymaga poprawnego slot_id oraz aktywnej puli slotów.");
      }
      const targetSlot = ctx.slotPool.getSlot(slotId);
      if (!targetSlot) {
        throw new Error(`Nieznany slot provisionera: '${slotId}'.`);
      }
      const activeRefs = slotAttempts(ctx.networkRegistry, targetSlot.compose_project).size;
      if (activeRefs > 0) {
        throw new Error(
          `Nie można zwolnić slotu ${slotId}: aktywne podłączenia sieciowe Multi-GPU (${activeRefs}).`,
        );
      }
      const evictReason = String(payload.reason || "manual_ui_evict").trim() || "manual_ui_evict";
      pushLog(`[CLEANUP] Zwalnianie slotu ${slotId} (${evictReason})...`);
      const evicted = await ctx.slotPool.evictSlot(slotId, evictReason);
      await ctx.syncBuildsToHub?.().catch(() => {});
      pushLog(`[CLEANUP] Slot ${slotId} przeszedł do stanu '${evicted.state}'.`);
      await flushLogs();
      const result = {
        action: "evict_slot",
        slot_id: slotId,
        slot_state: evicted.state,
        ...(evicted.block_reason ? { block_reason: evicted.block_reason } : {}),
      };
      if (evicted.state !== "empty") {
        const failureMsg =
          evicted.block_reason ||
          `Nie udało się bezpiecznie zwolnić slotu ${slotId} (stan końcowy: ${evicted.state}).`;
        await ctx.portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
          claimed_by: claimedBy,
          status: "failed",
          error: failureMsg,
          result,
        });
        return result;
      }
      await ctx.portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
        claimed_by: claimedBy,
        status: "ready",
        result,
      });
      return result;
    }

    if (!ephemeralDir && !attachedNetwork && !slotId) {
      throw new Error("Brak ephemeral_dir, attached_network oraz slot_id w zadaniu czyszczenia.");
    }

    const allowedRunnerContainers = new Set(
      [ctx.runnerUiContainer, ctx.runnerSolverContainer, RUNNER_UI_CONTAINER, RUNNER_SOLVER_CONTAINER].filter(Boolean),
    );
    const errors = [];
    let cleanedDir = false;
    let detachedNetwork = false;
    let activeNetworkCount = 0;

    if (containerName && ephemeralDir) {
      if (!ALLOWED_BACKEND_CONTAINER_RE.test(containerName)) {
        errors.push(`Odrzucono nieautoryzowaną nazwę kontenera backendu: '${containerName}'`);
      } else {
        try {
          await cleanupEphemeralWorkspaceInContainerAsync(containerName, ephemeralDir, ctx.execCmd);
          cleanedDir = true;
          pushLog(
            `[CLEANUP] Usunięto izolowany katalog testowy ${ephemeralDir} z kontenera ${containerName} i potwierdzono brak pozostałości na dysku.`,
          );
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          errors.push(msg);
          pushLog(`[CLEANUP] Błąd czyszczenia katalogu ${ephemeralDir}: ${msg}`, "stderr");
        }
      }
    }

    if (effectiveAttachedNetwork) {
      const isSlotNetwork = slot && slotNetworks(slot.compose_project).includes(effectiveAttachedNetwork);
      if ((!isSlotNetwork && !ALLOWED_COMPOSE_NETWORK_RE.test(effectiveAttachedNetwork)) ||
          !allowedRunnerContainers.has(attachedContainer)) {
        errors.push(
          `Odrzucono nieautoryzowane odłączenie kontenera '${attachedContainer}' od sieci '${effectiveAttachedNetwork}'`,
        );
      } else {
        try {
          const outcome = await ctx.networkRegistry.detach(attachedContainer, effectiveAttachedNetwork, networkAttemptId);
          detachedNetwork = outcome.disconnectedNow;
          activeNetworkCount = outcome.activeCount;
          if (outcome.disconnectedNow) {
            pushLog(`[CLEANUP] Odłączono ${attachedContainer} od sieci ${effectiveAttachedNetwork} (activeCount=0).`);
          } else if (outcome.activeCount > 0) {
            pushLog(
              `[CLEANUP] Zachowano połączenie ${attachedContainer} z siecią ${effectiveAttachedNetwork} dla równoległych prób Multi-GPU (activeCount=${outcome.activeCount}).`,
            );
          } else {
            pushLog(`[CLEANUP] Kontener ${attachedContainer} nie był już podłączony do sieci ${effectiveAttachedNetwork}.`);
          }
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          errors.push(msg);
          pushLog(`[CLEANUP] Błąd odłączania sieci ${effectiveAttachedNetwork}: ${msg}`, "stderr");
        }
      }
    }

    let releasedSlotState = null;
    if (slotId && ctx.slotPool) {
      if (attemptKey && ctx.attemptToSlot.get(attemptKey) === slotId) {
        ctx.attemptToSlot.delete(attemptKey);
      }
      const currentSlot = ctx.slotPool.getSlot(slotId);
      const remainingRefs = currentSlot ? slotAttempts(ctx.networkRegistry, currentSlot.compose_project).size : 0;
      const requestedRecorderId =
        typeof payload.recorder_session_id === "string" && payload.recorder_session_id.trim()
          ? payload.recorder_session_id.trim()
          : null;
      const recorderOwnedByOther =
        Boolean(currentSlot?.leased_recorder_session_id) &&
        currentSlot.leased_recorder_session_id !== requestedRecorderId;
      const isLateCheckoutCleanup =
        payload.reason === "LATE_UI_CHECKOUT" || payload.reason === "LATE_SOLVER_CHECKOUT";
      const currentLeaseStillActive =
        currentSlot?.leased_attempt_id &&
        attemptKey &&
        currentSlot.leased_attempt_id !== attemptKey &&
        ctx.attemptToSlot.get(currentSlot.leased_attempt_id) === slotId;
      const leasedMatches = isLateCheckoutCleanup
        ? Boolean(attemptKey) &&
          currentSlot?.state === "leased" &&
          currentSlot.leased_attempt_id === attemptKey
        : currentSlot?.state === "leased" && !currentLeaseStillActive;

      if (remainingRefs === 0 && leasedMatches && !recorderOwnedByOther) {
        try {
          const released = await ctx.slotPool.releaseSlot({
            slotId,
            attemptId: isLateCheckoutCleanup ? attemptKey : (currentSlot.leased_attempt_id ?? attemptKey),
            recorderSessionId: requestedRecorderId,
            forceEvict: Boolean(payload.force_evict),
          });
          releasedSlotState = released.state;
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          errors.push(msg);
          pushLog(`[CLEANUP] Błąd zwalniania slotu ${slotId}: ${msg}`, "stderr");
        }
      } else {
        releasedSlotState = currentSlot?.state ?? null;
      }
    }

    await flushLogs();
    if (errors.length > 0) {
      throw new Error(errors.join("; "));
    }

    const result = {
      cleaned: cleanedDir,
      detached_network: detachedNetwork,
      active_network_refs: activeNetworkCount,
      slot_id: slotId || null,
      slot_state: releasedSlotState,
      ephemeral_dir: ephemeralDir || null,
      backend_container: containerName || null,
      attached_network: effectiveAttachedNetwork || null,
      attached_container: attachedContainer || null,
    };
    await ctx.portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
      claimed_by: claimedBy,
      status: "ready",
      result,
    });
    return result;
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    pushLog(`[CLEANUP] BŁĄD: ${message}`, "stderr");
    await flushLogs();
    await ctx
      .portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
        claimed_by: claimedBy,
        status: "failed",
        error_code: "CLEANUP_FAILED",
        error_detail: message,
        error: message,
      })
      .catch(() => {});
    throw err;
  } finally {
    clearInterval(cleanupLeaseHeartbeatTimer);
  }
}

async function executeReconcileJob(job, ctx) {
  const payload = job?.payload && typeof job.payload === "object" ? job.payload : {};
  const claimedBy = typeof job?.claimed_by === "string" && job.claimed_by.trim() ? job.claimed_by.trim() : ctx.claimedBy;
  const attemptKey = extractAttemptKey(job);
  const slotId = inferSlotIdFromJob(job, ctx.slotPool, ctx.attemptToSlot, attemptKey);
  const rawGpuUuid = String(job?.gpu_uuid ?? payload?.gpu_uuid ?? "").trim();
  const gpuUuid = rawGpuUuid && /^[A-Za-z0-9._:-]+$/.test(rawGpuUuid) ? rawGpuUuid : null;
  const backendContainer = String(job?.backend_container ?? payload?.backend_container ?? "").trim();
  const ephemeralDir =
    String(job?.ephemeral_dir ?? payload?.ephemeral_dir ?? "").trim() ||
    (attemptKey ? buildEphemeralDir(attemptKey) : "");
  const targetExecutionId = String(job?.target_execution_id ?? payload?.target_execution_id ?? "").trim() || null;
  const reconcileReason = String(payload?.reason ?? "").trim();

  try {
    // 1. Terminate any orphaned process/ephemeral dir inside backendContainer for this attempt
    if (
      backendContainer &&
      ALLOWED_BACKEND_CONTAINER_RE.test(backendContainer) &&
      ephemeralDir &&
      SAFE_EPHEMERAL_DIR_RE.test(ephemeralDir)
    ) {
      await ctx
        .execCmd("docker", ["exec", backendContainer, "pkill", "-9", "-f", ephemeralDir], {
          timeoutMs: 8000,
        })
        .catch(() => {});
      await cleanupEphemeralWorkspaceInContainerAsync(backendContainer, ephemeralDir, ctx.execCmd).catch(
        () => {},
      );
    }

    // 2. Detach attempt from Multi-GPU RefcountedNetworkRegistry
    const detachedNetworks = attemptKey ? await ctx.networkRegistry.detachAttemptFromAll(attemptKey) : [];
    if (attemptKey && (!slotId || ctx.attemptToSlot.get(attemptKey) === slotId)) {
      ctx.attemptToSlot.delete(attemptKey);
    }

    // 3. Release/evict slot ONLY if it is not leased to a different newer attempt and has zero remaining Multi-GPU refs
    let slotState = null;
    if (slotId && ctx.slotPool) {
      const slot = ctx.slotPool.getSlot(slotId);
      if (slot) {
        const remainingRefs = slotAttempts(ctx.networkRegistry, slot.compose_project).size;
        const leaseMatchesAttempt = attemptKey
          ? !slot.leased_attempt_id || slot.leased_attempt_id === attemptKey
          : !slot.leased_attempt_id;

        if (slot.state === "leased") {
          if (leaseMatchesAttempt && remainingRefs === 0) {
            const released = await ctx.slotPool.releaseSlot({
              slotId,
              attemptId: slot.leased_attempt_id ?? attemptKey,
              recorderSessionId: slot.leased_recorder_session_id,
              forceEvict: true,
            });
            slotState = released.state;
          } else {
            slotState = slot.state;
          }
        } else if (slot.state === "warm_idle") {
          if (remainingRefs === 0) {
            const evicted = await ctx.slotPool.evictSlot(slotId, "lease_expired_reconcile");
            slotState = evicted.state;
          } else {
            slotState = slot.state;
          }
        } else {
          slotState = slot.state;
        }
      }
    }

    // 4. Verify zero active compute PIDs on GPU via nvidia-smi and notify Hub confirm-clean
    let gpuConfirmedClean = null;
    let activeComputePids = [];
    let hardwareError = null;
    if (attemptKey && (gpuUuid || reconcileReason === "HELD_RECONCILING_RESERVATION")) {
      let zeroActiveComputePids = true;
      if (gpuUuid) {
        const smiRes = await ctx.execCmd(
          "nvidia-smi",
          [`--id=${gpuUuid}`, "--query-compute-apps=pid", "--format=csv,noheader"],
          { timeoutMs: 10_000 },
        );
        if (smiRes.exitCode === 0) {
          activeComputePids = String(smiRes.stdout || "")
            .split(/\r?\n/)
            .map((line) => line.trim())
            .filter((line) => /^\d+$/.test(line))
            .map((line) => Number.parseInt(line, 10))
            .filter((pid) => Number.isInteger(pid) && pid > 0);
          zeroActiveComputePids = activeComputePids.length === 0;
        } else {
          zeroActiveComputePids = false;
          const diag = String(smiRes.stderr || smiRes.stdout || "").trim();
          hardwareError = diag || `nvidia-smi exited with code ${smiRes.exitCode}`;
        }
      }
      gpuConfirmedClean = zeroActiveComputePids;

      const confirmRes = await ctx.portalRequest(
        `/api/provisioner/reconcile/${encodeURIComponent(attemptKey)}/confirm-clean`,
        {
          node_id: ctx.nodeId,
          gpu_uuid: gpuUuid,
          zero_active_compute_pids: zeroActiveComputePids,
          active_compute_pids: activeComputePids,
          ...(hardwareError ? { hardware_error: hardwareError } : {}),
          ...(targetExecutionId ? { target_execution_id: targetExecutionId } : {}),
        },
      );
      const nonReconcilingSlotOnly409 =
        confirmRes.status === 409 &&
        reconcileReason !== "HELD_RECONCILING_RESERVATION" &&
        confirmRes.data?.code === "ATTEMPT_NOT_RECONCILING";
      if (!zeroActiveComputePids || (confirmRes.status >= 400 && confirmRes.status !== 404 && !nonReconcilingSlotOnly409)) {
        throw new Error(
          `Potwierdzenie czystości GPU ${gpuUuid ?? ""} dla próby ${attemptKey} nie powiodło się (HTTP ${confirmRes.status}, active_pids=${activeComputePids.join(",") || "none"}).`,
        );
      }
    }

    const result = {
      reconciled: true,
      slot_id: slotId || null,
      slot_state: slotState,
      detached_networks: detachedNetworks,
      gpu_uuid: gpuUuid,
      zero_active_compute_pids: gpuConfirmedClean,
      active_compute_pids: activeComputePids,
    };
    await ctx.portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
      claimed_by: claimedBy,
      status: "completed",
      result,
    });
    return result;
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    await ctx
      .portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
        claimed_by: claimedBy,
        status: "failed",
        error_code: "RECONCILE_FAILED",
        error_detail: message,
        error: message,
      })
      .catch(() => {});
    throw err;
  }
}

// A transport failure after POST /complete can mean that the worker already
// owns this slot. Only an explicit refusal permits local rollback at that point.
async function confirmCheckout(ctx, jobId, action, body) {
  let response;
  try {
    response = await ctx.portalRequest(
      `/api/provisioner/jobs/${encodeURIComponent(jobId)}/${action}`, body,
      { signal: AbortSignal.timeout(30_000) },
    );
  } catch (error) {
    if (action !== "complete") throw error;
  }
  if (response?.status === 200 && response.data?.ok === true) return;
  const refused = response?.status === 409 || response?.status === 404;
  const code = refused ? "CHECKOUT_LEASE_REJECTED"
    : action === "complete" ? "CHECKOUT_HANDOFF_UNKNOWN" : "CHECKOUT_LEASE_UNCONFIRMED";
  const reason = response ? `HTTP ${response.status}` : "brak odpowiedzi";
  throw Object.assign(new Error(`Hub nie potwierdził operacji ${action} dla zadania ${jobId} (${reason}).`), { code });
}

// The Hub accepts a terminal result only for a claimed job with the same
// owner. A lost reply can therefore be retried on this exact route without
// submitting another computation or replacing an already recorded result.
export async function confirmSolverResult(portalRequest, jobId, body) {
  const route = `/api/provisioner/jobs/${encodeURIComponent(jobId)}/complete`;
  const deadline = performance.now() + BUILD_JOB_LEASE_S * 1000;
  let delayMs = 1000;
  let reason = "brak odpowiedzi";
  for (;;) {
    const remaining = Math.ceil(deadline - performance.now());
    if (remaining <= 0) break;
    const signal = AbortSignal.timeout(Math.min(60_000, remaining));
    let response;
    try {
      response = await portalRequest(route, body, { signal });
    } catch (error) {
      if (error instanceof SyntaxError && Number.isInteger(error.status)) {
        response = { status: error.status };
      } else if (
        signal.aborted ||
        (error && typeof error === "object" && error.name === "TimeoutError") ||
        (error instanceof TypeError && ["fetch failed", "terminated"].includes(error.message))
      ) {
        reason = "brak odpowiedzi";
      } else {
        reason = "nieprawidłowa odpowiedź";
        break;
      }
    }
    if (response) {
      const job = response.data?.job;
      if (response.status === 200 && response.data?.ok === true &&
          job?.job_id === jobId && job.status === "completed") return;
      reason = `HTTP ${response.status}`;
      if (![408, 429, 500, 502, 503, 504].includes(response.status)) break;
    }
    if (performance.now() + delayMs >= deadline) break;
    await new Promise(resolve => setTimeout(resolve, delayMs));
    delayMs = Math.min(10_000, 2 * delayMs);
  }
  throw Object.assign(new Error(`Hub nie potwierdził wyniku zadania ${jobId} (${reason}).`), {
    code: "SOLVER_RESULT_UNCONFIRMED",
  });
}

const RESET_SLOT_SESSIONS_SCRIPT = [
  "import json, sys, urllib.error, urllib.parse, urllib.request",
  'base = "http://127.0.0.1:8081"',
  "try:",
  '    with urllib.request.urlopen(base + "/v2/sessions", timeout=10) as resp:',
  '        payload = json.loads(resp.read().decode("utf-8"))',
  "except urllib.error.HTTPError as err:",
  "    if err.code == 404:",
  '        print(json.dumps({"closed": [], "unsupported": True}))',
  "        sys.exit(0)",
  '    sys.stderr.write(f"GET /v2/sessions failed with HTTP {err.code}\\n")',
  "    sys.exit(2)",
  'sessions = payload.get("sessions") if isinstance(payload, dict) else []',
  "closed = []",
  "for entry in sessions or []:",
  '    sid = entry.get("session_id") if isinstance(entry, dict) else None',
  "    if not isinstance(sid, str) or not sid.strip():",
  "        continue",
  '    url = base + "/v2/sessions/" + urllib.parse.quote(sid.strip(), safe="") + "?purge_files=true"',
  '    req = urllib.request.Request(url, method="DELETE")',
  "    try:",
  "        with urllib.request.urlopen(req, timeout=15) as dresp:",
  "            if dresp.status not in (200, 202, 204):",
  '                sys.stderr.write(f"unexpected HTTP {dresp.status} closing {sid}\\n")',
  "                sys.exit(2)",
  "            closed.append(sid)",
  "    except urllib.error.HTTPError as err:",
  "        if err.code == 404:",
  "            continue",
  '        detail = err.read().decode("utf-8", "replace")[:200]',
  '        sys.stderr.write(f"DELETE /v2/sessions/{sid} failed with HTTP {err.code}: {detail}\\n")',
  "        sys.exit(2)",
  'print(json.dumps({"closed": closed}))',
].join("\n");

/**
 * Closes and purges all live backend sessions in a warm slot container so each
 * attempt starts with a clean `/v2/sessions` slate (no leaked tabs or stale
 * `/v2/sessions/current` bindings from previous runs).
 *
 * @param {{
 *   slotId?: string;
 *   composeProject: string;
 *   execCmd?: typeof defaultExecCommand;
 * }} req
 * @returns {Promise<{ closed: string[]; unsupported?: boolean }>}
 */
export async function resetSlotBackendSessions({ slotId, composeProject, execCmd = defaultExecCommand }) {
  const project = String(composeProject || "").trim();
  const backendContainer = `${project}-backend-1`;
  if (!ALLOWED_BACKEND_CONTAINER_RE.test(backendContainer)) {
    throw new Error(`Odrzucono nieautoryzowaną nazwę kontenera podczas resetu sesji: '${backendContainer}'`);
  }
  const res = await execCmd(
    "docker",
    ["exec", backendContainer, "/usr/local/bin/python3", "-c", RESET_SLOT_SESSIONS_SCRIPT],
    { timeoutMs: 30_000 },
  );
  if (res.exitCode !== 0) {
    const detail = (res.stderr || res.stdout || `exitCode=${res.exitCode}`).trim();
    throw new Error(`Reset sesji na slocie ${slotId || project} (${backendContainer}) nie powiódł się: ${detail}`);
  }
  try {
    const parsed = JSON.parse(String(res.stdout || "{}").trim() || "{}");
    const closed = Array.isArray(parsed?.closed) ? parsed.closed.map(String) : [];
    return {
      closed,
      ...(parsed?.unsupported ? { unsupported: true } : {}),
    };
  } catch {
    return { closed: [] };
  }
}

export async function executeBuildUpOrExecJob(job, ctx) {
  const payload = job?.payload && typeof job.payload === "object" ? job.payload : {};
  const mode = String(job.mode ?? payload.mode ?? "reuse_or_build").trim();
  if (mode === "cleanup") return executeCleanupJob(job, ctx);
  if (mode === "reconcile") return executeReconcileJob(job, ctx);

  const claimedBy = typeof job?.claimed_by === "string" && job.claimed_by.trim() ? job.claimed_by.trim() : ctx.claimedBy;
  const isExecSolver = mode === "exec_solver";
  const defaultStage = isExecSolver ? "execution" : "checkout_build";
  const MAX_QUEUED_LOGS = 5_000;
  const logQueue = [];
  const pushLog = (line, stream = "build", stageKey = defaultStage) => {
    if (logQueue.length >= MAX_QUEUED_LOGS) {
      logQueue.shift();
    }
    logQueue.push({ stage_key: stageKey, stream, line, created_at: new Date().toISOString() });
  };
  let flushChain = Promise.resolve();
  const flushLogs = (drainAll = true) => {
    const run = async () => {
      do {
        if (logQueue.length === 0) break;
        const batch = logQueue.splice(0, 200);
        await ctx
          .portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/logs`, { lines: batch })
          .catch(() => {});
      } while (drainAll && logQueue.length > 0);
    };
    flushChain = flushChain.then(run, run);
    return flushChain;
  };
  const flushTimer = setInterval(() => {
    void flushLogs(false);
  }, 250);
  flushTimer.unref?.();

  // Keep renewing every 25s, even when the Hub is slow to answer.
  const leaseHeartbeatTimer = setInterval(() => {
    ctx
      .portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/heartbeat`, {
        claimed_by: claimedBy,
        lease_ttl_s: BUILD_JOB_LEASE_S,
      })
      .catch(() => {});
  }, ctx.jobHeartbeatMs);
  leaseHeartbeatTimer.unref?.();

  try {
    if (isExecSolver) {
      const containerName = String(job.backend_container ?? payload.backend_container ?? "").trim();
      const ephemeralDir = String(job.ephemeral_dir ?? payload.ephemeral_dir ?? "").trim();
      const execPayload = job.exec_payload ?? payload.exec_payload;
      if (!ALLOWED_BACKEND_CONTAINER_RE.test(containerName)) {
        throw new Error(`Odrzucono nieautoryzowaną nazwę kontenera backendu: '${containerName}'`);
      }
      if (!SAFE_EPHEMERAL_DIR_RE.test(ephemeralDir)) {
        throw new Error(`Niebezpieczna ścieżka katalogu izolowanego: '${ephemeralDir}'`);
      }
      const scriptRel = String(execPayload?.script_rel_path || "").trim();
      if (!isSafeExecRelPath(scriptRel)) {
        throw new Error(`Nieprawidłowa ścieżka skryptu: '${scriptRel}'`);
      }
      const files = Array.isArray(execPayload?.files) ? execPayload.files : [];
      if (files.length === 0) {
        throw new Error("Brak plików w exec_payload.");
      }

      execFileSync(
        "docker",
        ["exec", "-i", containerName, "/usr/local/bin/python3", "-c", EXEC_SOLVER_STAGE_SCRIPT, ephemeralDir],
        {
          input: JSON.stringify({ files }),
          encoding: "utf8",
          timeout: 30_000,
          maxBuffer: 16 * 1024 * 1024,
        },
      );

      const dockerArgs = ["exec", "-w", `${ephemeralDir}/output`];
      const safeEnv = execPayload?.env && typeof execPayload.env === "object" ? execPayload.env : {};
      for (const [k, v] of Object.entries(safeEnv)) {
        if (!EXEC_SOLVER_SAFE_ENV_RE.test(k) || typeof v !== "string" || v.includes("\0")) continue;
        if (k === "TESTLAB_OUTPUT_DIR" || k === "TESTLAB_PACKAGE_DIR" || k === "TESTLAB_FIXTURES_DIR") {
          continue;
        }
        dockerArgs.push("-e", `${k}=${v}`);
      }
      dockerArgs.push(
        "-e",
        `HOME=${ephemeralDir}`,
        "-e",
        `TMPDIR=${ephemeralDir}/temp`,
        "-e",
        `TESTLAB_OUTPUT_DIR=${ephemeralDir}/output`,
        "-e",
        `TESTLAB_PACKAGE_DIR=${ephemeralDir}/package`,
        "-e",
        `TESTLAB_FIXTURES_DIR=${ephemeralDir}/package/fixtures`,
        "-e",
        "PYTHONUNBUFFERED=1",
        containerName,
        "/usr/local/bin/python3",
        `${ephemeralDir}/_testlab_supervisor.py`,
        `${ephemeralDir}/package/${scriptRel}`,
        `${ephemeralDir}/_rusage.json`,
      );

      const rawTimeout = Number(execPayload?.timeout_s ?? 600);
      const timeoutMs = (Number.isFinite(rawTimeout)
        ? Math.min(MAX_SCENARIO_TIMEOUT_S, Math.max(1, Math.round(rawTimeout)))
        : 600) * 1000;
      const startedAt = Date.now();
      let stdoutAll = "";
      let stderrAll = "";
      let timedOut = false;

      const exitCode = await new Promise((resolve) => {
        const child = spawn("docker", dockerArgs, {
          stdio: ["ignore", "pipe", "pipe"],
        });
        let outRem = "";
        let errRem = "";
        const timer = setTimeout(() => {
          timedOut = true;
          pushLog(
            `[CONTAINER] Przekroczono limit czasu (${Math.round(timeoutMs / 1000)} s) — przerywanie...`,
            "stderr",
            "execution",
          );
          child.kill("SIGTERM");
          setTimeout(() => child.kill("SIGKILL"), 3000).unref?.();
        }, timeoutMs);
        timer.unref?.();

        child.stdout.on("data", (chunk) => {
          const text = chunk.toString("utf8");
          if (stdoutAll.length < EXEC_SOLVER_MAX_STDOUT_CHARS) {
            stdoutAll += text.slice(0, EXEC_SOLVER_MAX_STDOUT_CHARS - stdoutAll.length);
          }
          const parts = (outRem + text).split(/\r?\n/);
          outRem = parts.pop() ?? "";
          for (const line of parts) {
            if (line.length > 0) pushLog(line, "stdout", "execution");
          }
        });
        child.stderr.on("data", (chunk) => {
          const text = chunk.toString("utf8");
          if (stderrAll.length < EXEC_SOLVER_MAX_STDOUT_CHARS) {
            stderrAll += text.slice(0, EXEC_SOLVER_MAX_STDOUT_CHARS - stderrAll.length);
          }
          const parts = (errRem + text).split(/\r?\n/);
          errRem = parts.pop() ?? "";
          for (const line of parts) {
            if (line.length > 0) pushLog(line, "stderr", "execution");
          }
        });
        child.on("close", (code) => {
          clearTimeout(timer);
          if (outRem.trim()) pushLog(outRem, "stdout", "execution");
          if (errRem.trim()) pushLog(errRem, "stderr", "execution");
          resolve(timedOut ? 124 : (code ?? 1));
        });
        child.on("error", (err) => {
          clearTimeout(timer);
          stderrAll += `\n${err.message}`;
          pushLog(`[CONTAINER] Błąd uruchamiania docker exec: ${err.message}`, "stderr", "execution");
          resolve(1);
        });
      });

      const durationMs = Math.max(1, Date.now() - startedAt);
      let collected = { rusage: null, output_files: [] };
      try {
        const rawOut = execFileSync(
          "docker",
          ["exec", containerName, "/usr/local/bin/python3", "-c", EXEC_SOLVER_COLLECT_SCRIPT, ephemeralDir],
          { encoding: "utf8", timeout: 30_000, maxBuffer: 16 * 1024 * 1024 },
        );
        const parsed = JSON.parse(rawOut);
        if (parsed && typeof parsed === "object") {
          collected = {
            rusage: parsed.rusage ?? null,
            output_files: Array.isArray(parsed.output_files) ? parsed.output_files : [],
          };
        }
      } catch (err) {
        pushLog(
          `[CONTAINER] Ostrzeżenie: nie udało się zebrać plików wynikowych z ${ephemeralDir}/output: ${err instanceof Error ? err.message : String(err)}`,
          "stderr",
          "execution",
        );
      }

      await flushLogs();
      const result = {
        exit_code: exitCode,
        duration_ms: durationMs,
        target_confirmed_stopped: !timedOut,
        stdout: stdoutAll,
        stderr: stderrAll,
        rusage: collected.rusage,
        output_files: collected.output_files,
      };
      await confirmSolverResult(ctx.portalRequest, job.job_id, {
        claimed_by: claimedBy,
        status: "ready",
        result,
      });
      return result;
    }

    if (mode === "repo_suite") {
      const rawCmd = job.repo_suite_command ?? payload.repo_suite_command;
      const cmd = Array.isArray(rawCmd) ? rawCmd.map(String) : [];
      const image = String(job.repo_suite_image ?? payload.repo_suite_image ?? "python:3.12-slim").trim();
      const rawEnv = job.repo_suite_env ?? payload.repo_suite_env ?? null;
      const suiteKey = job.repo_suite_key ?? payload.repo_suite_key ?? "repo_suite";
      const checkoutId = String(job.checkout_id ?? payload.checkout_id ?? "master").trim();
      const targetCommit = String(job.target_commit ?? job.requested_commit_sha ?? payload.target_commit ?? "")
        .trim()
        .toLowerCase();

      if (cmd.length === 0 || !SAFE_DOCKER_IMAGE_RE.test(image)) {
        throw new Error(`Nieprawidłowa konfiguracja repo_suite (image='${image}', cmd_len=${cmd.length}).`);
      }

      const checkouts = await discoverRegisteredCheckouts(ctx.repoDir, ctx.nodeId);
      let target = checkouts.find((c) => c.checkout_id === checkoutId);
      let createdEvalDir = null;

      if (targetCommit) {
        // Reuse any clean registered checkout (including a warm_idle valid-slot-k) matching targetCommit;
        // otherwise create an ephemeral read-only _eval-* worktree and remove it cleanly without --force.
        const cleanExisting = checkouts.find(
          (c) => !c.dirty && c.commit_sha.toLowerCase() === targetCommit,
        );
        if (cleanExisting) {
          target = cleanExisting;
        } else {
          createdEvalDir = await createCleanEvalWorktreeForRepoSuite(targetCommit, {
            repoDir: ctx.repoDir,
            projectRoot: ctx.projectRoot,
            execCmd: ctx.execCmd,
            withGitLock: ctx.withGitLock,
            pushLog,
          });
          target = {
            checkout_id: path.basename(createdEvalDir),
            path: createdEvalDir,
            branch: "detached",
            commit_sha: targetCommit,
            ...(await inspectCheckoutGitState(createdEvalDir, targetCommit)),
          };
        }
      }

      if (!target) {
        throw new Error(`Checkout '${checkoutId}' nie jest zarejestrowanym checkoutem Git.`);
      }

      const containerLabel = `fmv-suite-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
      const { resolvedImage, dockerArgs } = await resolveRepoSuiteDockerSpec({
        image,
        cmd,
        env: rawEnv,
        workspacePath: target.path,
        containerLabel,
        execCommand: ctx.execCmd,
      });

      pushLog(
        `[REPO-SUITE] Uruchamianie '${suiteKey}' w kontenerze izolowanym (${resolvedImage}, --network none, RO ${target.path}) @ ${target.commit_sha.slice(0, 10)}`,
        "system",
        "execution",
      );
      await flushLogs();
      const t0 = Date.now();
      const rawSuiteTimeoutS = Number(job.repo_suite_timeout_s ?? payload.repo_suite_timeout_s);
      const repoSuiteTimeoutMs =
        Number.isFinite(rawSuiteTimeoutS) && rawSuiteTimeoutS > 0
          ? Math.min(MAX_SCENARIO_TIMEOUT_S, Math.max(1, Math.round(rawSuiteTimeoutS))) * 1000
          : DEFAULT_REPO_SUITE_TIMEOUT_MS;
      let combinedOutput = "";
      let timedOut = false;
      let exitCode = 1;
      try {
        exitCode = await new Promise((resolve) => {
          const child = spawn("docker", dockerArgs, { stdio: ["ignore", "pipe", "pipe"] });
          const killTimer = setTimeout(() => {
            timedOut = true;
            pushLog(
              `[REPO-SUITE] Przekroczono limit czasu ${Math.round(repoSuiteTimeoutMs / 1000)}s — zatrzymywanie kontenera ${containerLabel}.`,
              "stderr",
              "execution",
            );
            try {
              execFileSync("docker", ["rm", "-f", containerLabel], { stdio: "ignore", timeout: 8000 });
            } catch {
              child.kill("SIGKILL");
            }
          }, repoSuiteTimeoutMs);
          killTimer.unref?.();
          const pump = (text, stream) => {
            if (combinedOutput.length < REPO_SUITE_MAX_OUTPUT_CHARS) {
              combinedOutput += text.slice(0, REPO_SUITE_MAX_OUTPUT_CHARS - combinedOutput.length);
            }
            for (const line of text.split(/\r?\n/)) {
              if (line.length > 0) pushLog(line, stream, "execution");
            }
          };
          child.stdout.on("data", (c) => pump(c.toString("utf8"), "stdout"));
          child.stderr.on("data", (c) => pump(c.toString("utf8"), "stderr"));
          child.on("close", (code) => {
            clearTimeout(killTimer);
            resolve(timedOut ? 124 : (code ?? 1));
          });
          child.on("error", (err) => {
            clearTimeout(killTimer);
            pushLog(`Docker spawn error: ${err.message}`, "stderr", "execution");
            resolve(1);
          });
        });
      } finally {
        if (createdEvalDir) {
          await removeCleanEvalWorktree(createdEvalDir, {
            repoDir: ctx.repoDir,
            execCmd: ctx.execCmd,
            withGitLock: ctx.withGitLock,
            pushLog,
          });
        }
      }

      const durationMs = Math.max(1, Date.now() - t0);
      const cases = parseRepoSuiteCases(combinedOutput, suiteKey);
      await flushLogs();
      const result = {
        checkout_id: target.checkout_id,
        branch: target.branch,
        commit_sha: target.commit_sha,
        commit_date: target.commit_date ?? null,
        dirty: Boolean(target.dirty),
        source_snapshot_sha256: target.source_snapshot_sha256 ?? null,
        exit_code: exitCode,
        duration_ms: durationMs,
        cases,
      };
      await confirmSolverResult(ctx.portalRequest, job.job_id, {
        claimed_by: claimedBy,
        status: "ready",
        result,
      });
      return result;
    }

    // Standard `build_up` (`reuse_or_build` | `rebuild`)
    const checkoutId = String(job.checkout_id ?? payload.checkout_id ?? "master").trim();
    const targetCommit = String(job.target_commit ?? job.requested_commit_sha ?? payload.target_commit ?? "")
      .trim()
      .toLowerCase();
    const needsFrontend = (job.needs_frontend ?? payload.needs_frontend) !== false;
    const gpuAccess = String(job.gpu_access ?? payload.gpu_access ?? "auto").trim();
    const workerId = job.worker_id ?? payload.worker_id;
    const jobKind = String(job.kind ?? payload.kind ?? "").trim();
    const attemptKey = extractAttemptKey(job) || String(job.job_id);
    const runnerContainer = resolveRunnerContainerForWorker(workerId, ctx, jobKind);

    // Pinned commit SHA runs use the bounded `SlotPoolManager` (`valid-slot-1..K`) instead of mutating
    // `master` or leaking `_valid-*` directories.
    if (targetCommit && ctx.slotPool) {
      if (!COMMIT_SHA_RE.test(targetCommit)) {
        throw new Error(`Nieprawidłowy target_commit SHA: '${targetCommit}'`);
      }
      pushLog(
        `[PROVISIONER] Przydzielanie izolowanego slotu z puli valid-slot-1..${ctx.slotPool.maxSlots} @ ${targetCommit.slice(0, 12)} (needs_ui=${needsFrontend})...`,
        "build",
      );
      await flushLogs(true);
      const lease = await ctx.slotPool.acquireSlot({
        attemptId: attemptKey,
        recorderSessionId: payload.recorder_session_id ?? null,
        commitSha: targetCommit,
        needsUi: needsFrontend,
        gpuAccess,
        forceRebuild: mode === "rebuild",
        onLog: (line, stream = "build") => pushLog(line, stream),
      });
      ctx.attemptToSlot.set(attemptKey, lease.slotId);
      const backendContainer = `${lease.composeProject}-backend-1`;
      const ephemeralDir = buildEphemeralDir(attemptKey);
      let workspaceCreated = false;

      try {
        // The build may have outlived its job. Check ownership before attaching a runner.
        await confirmCheckout(ctx, job.job_id, "heartbeat", { claimed_by: claimedBy, lease_ttl_s: BUILD_JOB_LEASE_S });
        const containers = await listDockerContainersAsync(ctx.execCmd);
        const frontendName = `${lease.composeProject}-frontend-1`;
        const matchedBackend = containers.find(c => c.project === lease.composeProject && c.name === backendContainer);
        const matchedFrontend = containers.find(c => c.project === lease.composeProject && c.name === frontendName);
        const frontendContainer = needsFrontend ? frontendName : null;
        const networks = slotNetworks(lease.composeProject);
        const frontendNetwork = networks.find(name =>
          matchedBackend?.networks.includes(name) && (!needsFrontend || matchedFrontend?.networks.includes(name)),
        );
        if (!frontendNetwork) {
          throw new Error(`Brak sieci Compose przypisanej do slotu ${lease.slotId}.`);
        }
        const frontendPort = matchedFrontend?.frontendPort ?? null;

        await createEphemeralWorkspaceInContainerAsync(backendContainer, ephemeralDir, ctx.execCmd);
        workspaceCreated = true;
        pushLog(
          `[PROVISIONER] Przygotowano katalog efemeryczny ${ephemeralDir} na slocie ${lease.slotId} (${backendContainer}).`,
          "system",
        );

        await ctx.networkRegistry.attach(runnerContainer, frontendNetwork, attemptKey);
        const backendIp = await resolveContainerNetworkIpAsync(backendContainer, frontendNetwork, ctx.execCmd);
        const frontendIp = frontendContainer
          ? await resolveContainerNetworkIpAsync(frontendContainer, frontendNetwork, ctx.execCmd)
          : null;
        const backendApiUrl = backendIp ? `http://${backendIp}:8081` : lease.backendApiUrl;
        const targetUrl = needsFrontend
          ? frontendIp
            ? `http://${frontendIp}:8080`
            : (lease.frontendUrl ?? `http://${frontendContainer}:8080`)
          : backendApiUrl;

        const gitState = existsSync(lease.worktreePath)
          ? await inspectCheckoutGitState(lease.worktreePath, targetCommit)
          : {
              commit_date: null,
              dirty: false,
              source_snapshot_sha256: createHash("sha256").update(`clean:${targetCommit}`, "utf8").digest("hex"),
            };

        await flushLogs(true);
        const result = {
          slot_id: lease.slotId,
          checkout_id: lease.slotId,
          branch: "detached",
          commit_sha: targetCommit,
          commit_date: gitState.commit_date,
          dirty: false,
          source_snapshot_sha256: gitState.source_snapshot_sha256,
          compose_project: lease.composeProject,
          host_url: frontendPort ? `http://127.0.0.1:${frontendPort}` : null,
          target_url: targetUrl,
          backend_api_url: backendApiUrl,
          reused_running_group: lease.reusedWarmSlot,
          promoted_frontend: lease.promotedFrontend,
          backend_container: backendContainer,
          ephemeral_dir: ephemeralDir,
          results_dir: `${ephemeralDir}/results`,
          temp_dir: `${ephemeralDir}/temp`,
          attached_network: frontendNetwork,
          attached_container: runnerContainer,
        };
        await confirmCheckout(ctx, job.job_id, "complete", { claimed_by: claimedBy, status: "ready", result });
        // The Hub has acknowledged ownership. A refresh failure cannot undo that transfer.
        try {
          await ctx.onBuildSettled?.();
        } catch {
          console.warn(JSON.stringify({ event: "testlab.fullmag_provisioner.refresh_failed", job_id: job.job_id }));
        }
        return result;
      } catch (postAcquireErr) {
        if (postAcquireErr?.code === "CHECKOUT_HANDOFF_UNKNOWN") throw postAcquireErr;
        if (workspaceCreated && postAcquireErr?.code === "CHECKOUT_LEASE_REJECTED") {
          await cleanupEphemeralWorkspaceInContainerAsync(backendContainer, ephemeralDir, ctx.execCmd).catch(() => {
            console.warn(JSON.stringify({ event: "testlab.fullmag_provisioner.workspace_cleanup_failed", job_id: job.job_id }));
          });
        }
        if (ctx.attemptToSlot.get(attemptKey) === lease.slotId) {
          ctx.attemptToSlot.delete(attemptKey);
        }
        await ctx.networkRegistry.detachAttemptFromAll(attemptKey).catch(() => {});
        const remainingRefs = slotAttempts(ctx.networkRegistry, lease.composeProject).size;
        const currentSlot = ctx.slotPool.getSlot(lease.slotId);
        if (
          remainingRefs === 0 &&
          currentSlot?.state === "leased" &&
          (!currentSlot.leased_attempt_id || currentSlot.leased_attempt_id === attemptKey)
        ) {
          await ctx.slotPool
            .releaseSlot({
              slotId: lease.slotId,
              attemptId: attemptKey,
              recorderSessionId: payload.recorder_session_id ?? null,
              forceEvict: false,
            })
            .catch(() => {});
        }
        throw postAcquireErr;
      }
    }

    // Explicit registered developer checkout (`active_worktree` / `master` without pinned `target_commit`)
    const checkouts = await discoverRegisteredCheckouts(ctx.repoDir, ctx.nodeId);
    const target = checkouts.find((c) => c.checkout_id === checkoutId);
    if (!target) {
      throw new Error(
        `Checkout '${checkoutId}' nie jest zarejestrowanym checkoutem Git. Dostępne: ${checkouts.map((c) => c.checkout_id).join(", ")}`,
      );
    }

    pushLog(
      `[PROVISIONER] Wybrany checkout: ${target.checkout_id} (${target.branch} @ ${target.commit_sha.slice(0, 12)})`,
      "system",
    );
    pushLog(
      `[PROVISIONER] Źródła: ${target.path} · grupa Compose: ${target.compose_project}`,
      "system",
    );

    let reused = false;
    let verifiedBinaryCommitSha = null;
    let solverEquivalentCheckoutSha = null;
    let frontendPort = target.frontend_port;
    let frontendContainer = target.frontend_container;
    let backendContainer = target.backend_container;
    let frontendNetwork = target.frontend_network;

    if (
      mode === "reuse_or_build" &&
      target.running &&
      (!needsFrontend ? Boolean(backendContainer) : Boolean(frontendPort && frontendContainer))
    ) {
      if (!needsFrontend && backendContainer) {
        const reuseCheck = await canReuseBackendContainer({
          target,
          backendContainer,
          frontendNetwork,
          gpuAccess,
        });
        if (reuseCheck.reusable) {
          reused = true;
          verifiedBinaryCommitSha = reuseCheck.liveCommit ?? null;
          if (!reuseCheck.exact && !target.dirty && verifiedBinaryCommitSha && target.commit_sha) {
            solverEquivalentCheckoutSha = String(target.commit_sha).trim().toLowerCase();
          }
          const equivNote = reuseCheck.note ? ` (${reuseCheck.note})` : "";
          pushLog(
            `[PROVISIONER] Tryb headless — ponowne użycie zdrowego backendu ${backendContainer} w grupie ${target.compose_project}${equivNote}.`,
            "build",
          );
        } else {
          pushLog(
            `[PROVISIONER] Pomijam ponowne użycie ${backendContainer} (${reuseCheck.reason}) — uruchamiam docker_dev.py up --headless...`,
            "build",
          );
        }
      } else if (frontendPort && (await checkLocalFullmagReady(frontendPort, ctx.fetchImpl))) {
        reused = true;
        pushLog(
          `[PROVISIONER] Grupa ${target.compose_project} jest zdrowa i gotowa — ponowne użycie bez zbędnej przebudowy.`,
          "build",
        );
      }
    }

    if (!reused) {
      const launcherPath = path.join(ctx.repoDir, "scripts", "docker_dev.py");
      const args = [
        "-u",
        launcherPath,
        "--repo-root",
        ctx.repoDir,
        "up",
        ...(needsFrontend ? [] : ["--headless"]),
        "--source-root",
        target.path,
        "--gpu-access",
        gpuAccess,
      ];
      pushLog(`[PROVISIONER] Uruchamianie autoryzowanego launchera Fullmag: python3 ${args.join(" ")}`, "build");
      await flushLogs(true);

      const containerTailer = startSlotContainerLogTailer({
        composeProject: target.compose_project,
        needsUi: needsFrontend,
        sinceIso: new Date().toISOString(),
        onLog: (line, stream = "build") => pushLog(line, stream),
      });
      let exitCode;
      try {
        exitCode = await new Promise((resolve) => {
          const child = spawn("python3", args, {
            cwd: ctx.repoDir,
            env: { ...process.env, PYTHONUNBUFFERED: "1" },
            stdio: ["ignore", "pipe", "pipe"],
          });
          let outBuf = "";
          let errBuf = "";
          const pump = (text, stream) => {
            const parts = text.split(/\r?\n/);
            const rem = parts.pop() ?? "";
            for (const line of parts) {
              const clean = sanitizeBuildLogLine(line);
              if (clean.length > 0) {
                containerTailer.markActivity();
                pushLog(clean, stream);
              }
            }
            return rem;
          };
          child.stdout.on("data", (chunk) => {
            outBuf = pump(outBuf + chunk.toString("utf8"), "build");
          });
          child.stderr.on("data", (chunk) => {
            errBuf = pump(errBuf + chunk.toString("utf8"), "stderr");
          });
          child.on("close", (code) => {
            const cleanOut = sanitizeBuildLogLine(outBuf);
            const cleanErr = sanitizeBuildLogLine(errBuf);
            if (cleanOut) pushLog(cleanOut, "build");
            if (cleanErr) pushLog(cleanErr, "stderr");
            resolve(code ?? 1);
          });
          child.on("error", (err) => {
            pushLog(`Spawn error: ${err.message}`, "stderr");
            resolve(1);
          });
        });
      } finally {
        containerTailer.stop();
      }

      if (exitCode !== 0) {
        throw new Error(`Launcher Fullmag docker_dev.py zakończył się kodem ${exitCode}.`);
      }

      const refreshed = (await discoverRegisteredCheckouts(ctx.repoDir, ctx.nodeId)).find(
        (c) => c.checkout_id === target.checkout_id,
      );
      frontendPort = refreshed?.frontend_port ?? frontendPort;
      frontendContainer = refreshed?.frontend_container ?? frontendContainer;
      backendContainer = refreshed?.backend_container ?? backendContainer;
      frontendNetwork = refreshed?.frontend_network ?? frontendNetwork;
    }

    if (needsFrontend && (!frontendContainer || !frontendNetwork)) {
      throw new Error(
        `Nie znaleziono kontenera frontendu lub sieci Docker dla grupy ${target.compose_project}.`,
      );
    }
    if (!needsFrontend && (!backendContainer || !frontendNetwork)) {
      throw new Error(
        `Nie znaleziono kontenera backendu lub sieci Docker dla grupy ${target.compose_project}.`,
      );
    }

    let ephemeralDir = null;
    if (backendContainer) {
      ephemeralDir = buildEphemeralDir(attemptKey);
      await createEphemeralWorkspaceInContainerAsync(backendContainer, ephemeralDir, ctx.execCmd);
      pushLog(
        `[PROVISIONER] Utworzono izolowany katalog testowy ${ephemeralDir} w kontenerze ${backendContainer} (zostanie usunięty po teście niezależnie od wyniku).`,
        "system",
      );
    }

    const containerIp = frontendContainer
      ? resolveContainerNetworkIp(frontendContainer, frontendNetwork)
      : null;
    const targetHost = containerIp || frontendContainer || backendContainer;
    const backendIp = backendContainer
      ? resolveContainerNetworkIp(backendContainer, frontendNetwork)
      : null;
    const backendApiUrl = backendContainer
      ? `http://${backendIp || backendContainer}:8081`
      : `http://${targetHost}:8080`;
    pushLog(
      `[PROVISIONER] Podłączanie ${runnerContainer} do sieci ${frontendNetwork} (API: ${backendApiUrl})...`,
      "system",
    );
    await ctx.networkRegistry.attach(runnerContainer, frontendNetwork, attemptKey);

    const targetUrl = frontendContainer ? `http://${targetHost}:8080` : backendApiUrl;
    pushLog(
      `[PROVISIONER] Środowisko Fullmag gotowe → ${targetUrl} (API: ${backendApiUrl}, host: http://127.0.0.1:${frontendPort ?? "—"})`,
      "system",
    );
    await flushLogs(true);

    const result = {
      checkout_id: target.checkout_id,
      branch: target.branch,
      commit_sha: target.commit_sha,
      commit_date: target.commit_date ?? null,
      dirty: Boolean(target.dirty),
      source_snapshot_sha256: target.source_snapshot_sha256 ?? null,
      compose_project: target.compose_project,
      host_url: frontendPort ? `http://127.0.0.1:${frontendPort}` : null,
      target_url: targetUrl,
      backend_api_url: backendApiUrl,
      reused_running_group: reused,
      binary_commit_sha: verifiedBinaryCommitSha,
      solver_equivalent_checkout_sha: solverEquivalentCheckoutSha,
      backend_container: backendContainer ?? null,
      ephemeral_dir: ephemeralDir,
      results_dir: ephemeralDir ? `${ephemeralDir}/results` : null,
      temp_dir: ephemeralDir ? `${ephemeralDir}/temp` : null,
      attached_network: frontendNetwork,
      attached_container: runnerContainer,
    };
    await ctx.portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
      claimed_by: claimedBy,
      status: "ready",
      result,
    });
    await ctx.onBuildSettled?.();
    return result;
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    const code = typeof err?.code === "string" ? err.code : "PROVISIONER_BUILD_FAILED";
    // A missing acknowledgement must never become a contradictory failure.
    if (code === "SOLVER_RESULT_UNCONFIRMED" ||
        code === "CHECKOUT_HANDOFF_UNKNOWN" || code === "CHECKOUT_LEASE_REJECTED") throw err;
    pushLog(`[PROVISIONER] BŁĄD: ${message}`, "stderr");
    await flushLogs(true);
    await ctx
      .portalRequest(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
        claimed_by: claimedBy,
        status: "failed",
        error_code: code,
        error_detail: message,
        error: message,
      })
      .catch(() => {});
    throw err;
  } finally {
    clearInterval(flushTimer);
    clearInterval(leaseHeartbeatTimer);
  }
}

/**
 * Starts the 3 concurrent outbound-pull claim loops (`fast_rpc` = 4, `cleanup,reconcile` = 4,
 * `build_up` = K) backed by `createProvisionerDispatcher`, `SlotPoolManager`, and
 * `RefcountedNetworkRegistry` (`Spec §2.1–2.3`).
 */
export async function runConcurrentProvisionerLoops(config = {}) {
  const portalUrl = String(config.portalUrl || PORTAL_URL).replace(/\/+$/, "");
  const token = String(config.token || TOKEN).trim();
  const nodeId = String(config.nodeId || NODE_ID).trim();
  const claimedBy = String(config.claimedBy || `prov-${nodeId}`).trim();
  const repoDir = resolveMainRepo(
    config.mainRepo || mainRepo || process.env.FULLMAG_MAIN_REPO || MODULE_REPO_ROOT,
  );
  const projectRoot = config.projectRoot ? path.resolve(config.projectRoot) : path.resolve(repoDir, "..");
  const fetchImpl = typeof config.fetchImpl === "function" ? config.fetchImpl : globalThis.fetch;
  const execCmd = typeof config.execCommand === "function" ? config.execCommand : defaultExecCommand;
  const signal = config.signal ?? null;
  const withGitLock = createSerialMutex();
  const withSlotSyncLock = createSerialMutex();
  const withBuildCleanupLock = createSerialMutex();
  const withBuildSyncLock = createSerialMutex();
  const gitMetaCache = new Map();
  const inventoryScanState = createInventoryScanState();
  let cachedStorageContext = null;
  let lastCleanupReport = null;

  const configuredMaxBuiltVersions = resolveMaxBuiltVersions(
    config.maxBuiltVersions ?? process.env.FULLMAG_PROVISIONER_MAX_BUILT_VERSIONS,
  );
  const configuredMaxBuiltBytes = resolveMaxBuiltBytes(
    config.maxBuiltBytes ?? process.env.FULLMAG_PROVISIONER_MAX_BUILT_BYTES,
  );
  const configuredKeepDevImages = Number(
    config.keepDevImages ?? process.env.FULLMAG_PROVISIONER_KEEP_DEV_IMAGES ?? DEFAULT_KEEP_DEV_IMAGES,
  );
  const configuredKeepBuildkit = String(
    config.keepBuildkit ?? process.env.FULLMAG_PROVISIONER_KEEP_BUILDKIT ?? DEFAULT_KEEP_BUILDKIT,
  );

  const portalRequest = createPortalClient({ portalUrl, token, fetchImpl });

  const syncSlotsToHub = (slots) =>
    withSlotSyncLock(async () => {
      if (!Array.isArray(slots) || slots.length === 0) return;
      await portalRequest(
        "/api/provisioner/slots/sync",
        {
          node_id: nodeId,
          slots,
        },
        { ...(signal ? { signal } : {}), timeoutMs: 10_000 },
      ).catch(() => {});
    });

  const buildExecCmd = config.execCommand ?? defaultBuildExecCommand;
  let deferredPostBuildCleanup = false;
  let deferredPostBuildMeta = null;

  async function ensureStorageContext() {
    if (cachedStorageContext) return cachedStorageContext;
    cachedStorageContext = await resolveSharedStorageContext({
      mainRepo: repoDir,
      execCommand: buildExecCmd,
    });
    return cachedStorageContext;
  }

  const syncBuildsToHub = (explicitInventory = null) =>
    withBuildSyncLock(async () => {
      if (config.enableBuildInventory === false) return null;
      try {
        let inventory = explicitInventory;
        if (!inventory) {
          const storageCtx = await ensureStorageContext();
          inventory = await scanBuiltPackages({
            mainRepo: repoDir,
            nodeId,
            slots: slotPool.listSlots(),
            execCommand: buildExecCmd,
            maxBuiltVersions: configuredMaxBuiltVersions,
            maxBuiltBytes: configuredMaxBuiltBytes,
            gitMetaCache,
            lastCleanup: lastCleanupReport,
            storageContext: storageCtx,
            scanState: inventoryScanState,
          });
        }
        await portalRequest(
          "/api/provisioner/builds/sync",
          inventory,
          { ...(signal ? { signal } : {}), timeoutMs: 10_000 },
        ).catch(() => {});
        return inventory;
      } catch {
        cachedStorageContext = null;
        return null;
      }
    });

  // Cheap enough to run beside a leased benchmark slot, when full inventory scans are paused.
  const sweepHelperContainers = async () => {
    if (config.enableBuildInventory === false) return;
    const storageCtx = await ensureStorageContext();
    await sweepNeverStartedHelpers({
      packagesVolume: storageCtx.volumes.packages,
      execCommand: buildExecCmd,
    });
  };

  const runBuildCacheCleanup = ({ trigger = "post_build", maxBuiltVersions } = {}) =>
    withBuildCleanupLock(async () => {
      const effectiveMaxVersions = resolveMaxBuiltVersions(maxBuiltVersions ?? configuredMaxBuiltVersions);
      let storageCtx = null;
      try {
        storageCtx = await ensureStorageContext();
      } catch {
        cachedStorageContext = null;
      }
      const { report, inventory } = await runPostBuildCleanup({
        mainRepo: repoDir,
        nodeId,
        slots: slotPool.listSlots(),
        getSlots: () => slotPool.listSlots(),
        trigger,
        maxBuiltVersions: effectiveMaxVersions,
        maxBuiltBytes: configuredMaxBuiltBytes,
        keepDevImages: configuredKeepDevImages,
        keepBuildkit: configuredKeepBuildkit,
        execCommand: buildExecCmd,
        gitMetaCache,
        storageContext: storageCtx,
        scanState: inventoryScanState,
      });
      lastCleanupReport = report;
      await syncBuildsToHub(inventory);
      return report;
    });

  const configuredMaxSlots = Number(config.maxSlots ?? process.env.FULLMAG_PROVISIONER_MAX_SLOTS ?? 2);
  const configuredIdleTtlMs = resolveSlotIdleTtlMs({
    idleTtlMs: config.idleTtlMs,
    envIdleTtlS:
      process.env.FULLMAG_PROVISIONER_SLOT_IDLE_TTL_S?.trim() ||
      process.env.FULLMAGVALID_SLOT_IDLE_TTL_S?.trim(),
  });
  const hasCustomExecCmd = typeof config.execCmd === "function" && config.execCmd !== defaultExecCommand;
  const slotResetSession =
    typeof config.resetSession === "function"
      ? config.resetSession
      : hasCustomExecCmd
        ? null
        : (req) => resetSlotBackendSessions({ ...req, execCmd });
  const slotPool =
    config.slotPool ??
    new SlotPoolManager({
      mainRepo: repoDir,
      projectRoot,
      nodeId,
      maxSlots: Number.isFinite(configuredMaxSlots) ? configuredMaxSlots : 2,
      ...(configuredIdleTtlMs !== undefined ? { idleTtlMs: configuredIdleTtlMs } : {}),
      execCommand: execCmd,
      ...(slotResetSession ? { resetSession: slotResetSession } : {}),
      gitLock: withGitLock,
    });

  const runnerUiContainer = config.runnerUiContainer || RUNNER_UI_CONTAINER;
  const runnerSolverContainer = config.runnerSolverContainer || RUNNER_SOLVER_CONTAINER;
  const attemptToSlot = new Map();

  const hasLeasedSlot = () => slotPool.listSlots().some((s) => s && s.state === "leased");

  const schedulePostBuildCleanup = (info) => {
    if (config.enableBuildInventory === false || config.enablePostBuildCleanup === false) {
      return;
    }
    if (hasLeasedSlot()) {
      deferredPostBuildCleanup = true;
      deferredPostBuildMeta = info ?? deferredPostBuildMeta;
      console.log(
        JSON.stringify({
          event: "testlab.fullmag_provisioner.post_build_cleanup_deferred_leased",
          slot_id: info?.slotId ?? null,
          reason: info?.reason ?? null,
        }),
      );
      return;
    }
    deferredPostBuildCleanup = false;
    deferredPostBuildMeta = null;
    void runBuildCacheCleanup({ trigger: "post_build" }).catch((err) => {
      console.error(
        JSON.stringify({
          event: "testlab.fullmag_provisioner.post_build_cleanup_error",
          slot_id: info?.slotId ?? null,
          reason: info?.reason ?? null,
          error: err instanceof Error ? err.message : String(err),
        }),
      );
    });
  };

  const previousOnSlotChange = slotPool.onSlotChange;
  slotPool.onSlotChange = async (slotRecord) => {
    if (slotRecord?.state === "leased" && slotRecord.leased_attempt_id) {
      attemptToSlot.set(slotRecord.leased_attempt_id, slotRecord.slot_id);
    }
    if (typeof previousOnSlotChange === "function") {
      await previousOnSlotChange(slotRecord);
    }
    await syncSlotsToHub([slotRecord]);
    if (deferredPostBuildCleanup && !hasLeasedSlot()) {
      schedulePostBuildCleanup(deferredPostBuildMeta);
    }
  };

  const previousOnPostBuildCleanup = slotPool.onPostBuildCleanupNeeded;
  slotPool.onPostBuildCleanupNeeded = (info) => {
    if (typeof previousOnPostBuildCleanup === "function") {
      Promise.resolve(previousOnPostBuildCleanup(info)).catch(() => {});
    }
    schedulePostBuildCleanup(info);
  };

  const networkRegistry =
    config.networkRegistry ??
    new RefcountedNetworkRegistry({
      ...(config.networkStateFile ? { stateFile: config.networkStateFile } : {}),
    });

  await networkRegistry.reconcileOnStartup();
  await slotPool.reconcileOnStartup({
    getActiveAttempts: ({ slotId, composeProject }) => {
      const activeIds = [...slotAttempts(networkRegistry, composeProject)];
      for (const attemptId of activeIds) {
        attemptToSlot.set(attemptId, slotId);
      }
      return activeIds;
    },
  });
  await syncSlotsToHub(slotPool.listSlots());
  await syncBuildsToHub().catch(() => {});

  const fastRpcConcurrency = Number(config.fastRpcConcurrency ?? 4);
  const cleanupConcurrency = Number(config.cleanupConcurrency ?? 4);
  const buildConcurrency = Number(config.buildConcurrency ?? slotPool.maxSlots);
  const waitMs = Math.min(15_000, Math.max(0, Math.trunc(Number(config.waitMs ?? 15_000))));
  const pollIdleMs = Math.max(10, Math.trunc(Number(config.pollIdleMs ?? POLL_MS)));
  const jobHeartbeatMs = Math.max(200, Math.trunc(Number(config.jobHeartbeatMs ?? 25_000)));
  const reapIdleIntervalMs = Math.max(1000, Math.trunc(Number(config.reapIdleIntervalMs ?? 60_000)));
  const buildInventoryIntervalMs = Math.max(
    5_000,
    Math.trunc(Number(config.buildInventoryIntervalMs ?? 60_000)),
  );

  const ctx = {
    portalUrl,
    nodeId,
    claimedBy,
    repoDir,
    projectRoot,
    portalRequest,
    fetchImpl,
    execCmd,
    withGitLock,
    slotPool,
    networkRegistry,
    attemptToSlot,
    jobHeartbeatMs,
    runnerUiContainer,
    runnerSolverContainer,
    syncBuildsToHub,
    runBuildCacheCleanup,
    onBuildSettled: async () => {
      if (typeof config.onBuildSettled === "function") {
        await config.onBuildSettled();
      }
      await syncBuildsToHub().catch(() => {});
    },
  };

  const dispatcher = createProvisionerDispatcher({
    fastRpcConcurrency,
    cleanupConcurrency,
    buildConcurrency,
    handlers: {
      fast_rpc: (job) => executeFastRpcJob(job, ctx),
      cleanup: (job) => executeCleanupJob(job, ctx),
      reconcile: (job) => executeReconcileJob(job, ctx),
      build_up: (job) => executeBuildUpOrExecJob(job, ctx),
    },
  });

  const sleepAbortable = (ms) => {
    if (signal?.aborted) return Promise.resolve();
    return new Promise((resolve) => {
      const onAbort = () => {
        clearTimeout(timer);
        resolve();
      };
      const timer = setTimeout(() => {
        signal?.removeEventListener("abort", onAbort);
        resolve();
      }, ms);
      // Keep the sleep timer ref'd while the claim loop is active: unref() allows
      // Node.js to exit with status 13 ("unsettled top-level await") when all claim
      // loops back off simultaneously (e.g. during a brief Hub HTTP 502 restart).
      // Abort cleanup still calls clearTimeout(timer) immediately on shutdown.
      signal?.addEventListener("abort", onAbort, { once: true });
    });
  };

  const reapTimer = setInterval(() => {
    slotPool
      .reapExpiredIdleSlots()
      .then((evicted) => {
        if (Array.isArray(evicted) && evicted.length > 0) {
          void syncBuildsToHub().catch(() => {});
        }
      })
      .catch(() => {});
  }, reapIdleIntervalMs);
  reapTimer.unref?.();

  // A scan slower than the interval must not queue further ticks behind itself.
  let inventoryTickPending = false;
  const buildInventoryTimer = setInterval(() => {
    if (inventoryTickPending) return;
    inventoryTickPending = true;
    void (hasLeasedSlot() ? sweepHelperContainers() : syncBuildsToHub())
      .catch(() => {})
      .finally(() => {
        inventoryTickPending = false;
      });
  }, buildInventoryIntervalMs);
  buildInventoryTimer.unref?.();

  async function runLaneClaimLoop({ poolLane, lanes, leaseTtlS, loopWaitMs }) {
    while (!signal?.aborted) {
      await dispatcher.waitForCapacity(poolLane, signal);
      if (signal?.aborted) break;

      try {
        const claimStartedAt = Date.now();
        const claimTimeoutMs = Math.max(30_000, (Number(loopWaitMs) || 0) + 15_000);
        const claimed = await portalRequest(
          "/api/provisioner/claim",
          {
            node_id: nodeId,
            claimed_by: claimedBy,
            lanes,
            wait_ms: loopWaitMs,
            lease_ttl_s: leaseTtlS,
          },
          { ...(signal ? { signal } : {}), timeoutMs: claimTimeoutMs },
        );

        if (signal?.aborted) break;

        if (claimed.status === 200 && claimed.data?.job) {
          const job = claimed.data.job;
          dispatcher.dispatch(job).catch((err) => {
            if (signal?.aborted) return;
            console.error(
              JSON.stringify({
                event: "testlab.fullmag_provisioner.job_error",
                job_id: job?.job_id ?? null,
                lane: dispatcher.resolveLane(job),
                error: err instanceof Error ? err.message : String(err),
              }),
            );
          });
          // Yield microtask so capacity counter reflects the newly dispatched job before next iteration.
          await Promise.resolve();
          continue;
        }

        if (claimed.status === 204) {
          const claimElapsedMs = Date.now() - claimStartedAt;
          if (loopWaitMs <= 0 || claimElapsedMs < Math.min(loopWaitMs, pollIdleMs)) {
            await sleepAbortable(pollIdleMs);
          }
          continue;
        }
      } catch (err) {
        if (signal?.aborted) break;
        console.error(
          JSON.stringify({
            event: "testlab.fullmag_provisioner.poll_error",
            lanes,
            error: err instanceof Error ? err.message : String(err),
          }),
        );
      }

      await sleepAbortable(pollIdleMs);
    }
  }

  try {
    await Promise.all([
      runLaneClaimLoop({
        poolLane: "fast_rpc",
        lanes: ["fast_rpc"],
        leaseTtlS: 30,
        loopWaitMs: waitMs,
      }),
      runLaneClaimLoop({
        poolLane: "cleanup",
        lanes: ["cleanup", "reconcile"],
        leaseTtlS: 60,
        loopWaitMs: waitMs,
      }),
      runLaneClaimLoop({
        poolLane: "build_up",
        lanes: ["build_up"],
        leaseTtlS: BUILD_JOB_LEASE_S,
        loopWaitMs: waitMs,
      }),
    ]);
    await dispatcher.drain();
  } finally {
    clearInterval(reapTimer);
    clearInterval(buildInventoryTimer);
    slotPool.onSlotChange = previousOnSlotChange;
    slotPool.onPostBuildCleanupNeeded = previousOnPostBuildCleanup;
  }
}

let lastPublishedRefsHash = null;

async function publishLocalRemoteSnapshot(portalRequest, repoDir = mainRepo) {
  try {
    const lsRaw = await readInventoryCommand("git", ["-C", repoDir, "ls-remote", "--heads", "origin"], 15_000);
    const refs = [];
    for (const line of lsRaw.split(/\r?\n/)) {
      const m = line.trim().match(/^([0-9a-f]{40})\s+refs\/heads\/(.+)$/i);
      if (m) {
        refs.push({ ref_name: m[2], ref_kind: "branch", commit_sha: m[1].toLowerCase() });
      }
    }
    if (refs.length === 0) return;
    const refsHash = createHash("sha256").update(lsRaw, "utf8").digest("hex");
    const refsToSend = refsHash === lastPublishedRefsHash ? [] : refs;
    const res = await portalRequest("/api/provisioner/remote-snapshot", { refs: refsToSend });
    if (res.status >= 200 && res.status < 300) {
      lastPublishedRefsHash = refsHash;
    }
    const missing = Array.isArray(res.data?.missing_diffs) ? res.data.missing_diffs.slice(0, 10) : [];
    if (missing.length === 0) return;
    const diffs = [];
    for (const pair of missing) {
      if (
        !pair ||
        typeof pair.base_sha !== "string" ||
        typeof pair.head_sha !== "string" ||
        !COMMIT_SHA_RE.test(pair.base_sha) ||
        !COMMIT_SHA_RE.test(pair.head_sha)
      ) {
        continue;
      }
      try {
        const range = `${pair.base_sha}...${pair.head_sha}`;
        const counts = (await readInventoryCommand(
          "git", ["-C", repoDir, "rev-list", "--left-right", "--count", range], 8000,
        )).trim();
        const [behindRaw, aheadRaw] = counts.split(/\s+/);
        const behindBy = Number(behindRaw || 0);
        const aheadBy = Number(aheadRaw || 0);
        const filesRaw = await readInventoryCommand("git", ["-C", repoDir, "diff", "--name-only", range], 8000);
        const changedFiles = filesRaw.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
        const status =
          aheadBy === 0 && behindBy === 0
            ? "identical"
            : aheadBy > 0 && behindBy === 0
              ? "ahead"
              : behindBy > 0 && aheadBy === 0
                ? "behind"
                : "diverged";
        diffs.push({
          base_sha: pair.base_sha,
          head_sha: pair.head_sha,
          status,
          ahead_by: aheadBy,
          behind_by: behindBy,
          changed_files: changedFiles,
        });
      } catch {
        // Commits not fetched locally yet
      }
    }
    if (diffs.length > 0) {
      await portalRequest("/api/provisioner/remote-snapshot", { diffs });
    }
  } catch {
    // Non-fatal offline git fallback
  }
}

export function resolveSlotIdleTtlMs({ idleTtlMs, envIdleTtlS } = {}) {
  if (typeof idleTtlMs === "number" && Number.isFinite(idleTtlMs) && idleTtlMs >= 1) {
    return Math.trunc(idleTtlMs);
  }
  if (envIdleTtlS !== undefined && envIdleTtlS !== null && String(envIdleTtlS).trim() !== "") {
    const parsedS = Number(envIdleTtlS);
    if (Number.isFinite(parsedS) && parsedS > 0) {
      return Math.min(7 * 24 * 3600, Math.max(60, Math.trunc(parsedS))) * 1000;
    }
  }
  return undefined;
}

export function resolveDefaultMaxSlots({ envMaxSlots, gpuCount = 0, hasUiRunner = false } = {}) {
  const parsedEnv =
    envMaxSlots !== undefined && envMaxSlots !== null && String(envMaxSlots).trim() !== ""
      ? Number(envMaxSlots)
      : NaN;
  if (Number.isFinite(parsedEnv) && parsedEnv > 0) {
    return Math.min(6, Math.max(2, Math.trunc(parsedEnv)));
  }
  const normalizedGpus = Number.isFinite(Number(gpuCount)) ? Math.max(0, Math.trunc(Number(gpuCount))) : 0;
  return Math.min(6, Math.max(2, normalizedGpus + (hasUiRunner ? 1 : 0)));
}

export async function runProvisioner() {
  mainRepo = resolveMainRepo(process.env.FULLMAG_MAIN_REPO || MODULE_REPO_ROOT);
  const portalRequest = createPortalClient({ portalUrl: PORTAL_URL, token: TOKEN });
  let gpuInfo = detectHostGpus();
  const maxSlots = resolveDefaultMaxSlots({
    envMaxSlots: process.env.FULLMAG_PROVISIONER_MAX_SLOTS,
    gpuCount: gpuInfo.gpu_devices.length,
    hasUiRunner: Boolean(RUNNER_UI_CONTAINER && String(RUNNER_UI_CONTAINER).trim()),
  });

  let startupCheckouts = await discoverRegisteredCheckouts(mainRepo, NODE_ID);
  console.log(
    JSON.stringify({
      event: "testlab.fullmag_provisioner.started",
      node_id: NODE_ID,
      portal_url: PORTAL_URL,
      main_repo: mainRepo,
      max_slots: maxSlots,
      runner_ui_container: RUNNER_UI_CONTAINER,
      runner_solver_container: RUNNER_SOLVER_CONTAINER,
      gpu_available: gpuInfo.gpu_available,
      gpu_label: gpuInfo.gpu_label,
      gpu_count: gpuInfo.gpu_devices.length,
      gpu_devices: gpuInfo.gpu_devices,
      checkouts_found: startupCheckouts.length,
    }),
  );

  let lastGpuProbe = Date.now();
  let heartbeatPromise = null;

  async function sendHeartbeat({ force = false } = {}) {
    if (heartbeatPromise) {
      if (!force) return;
      await heartbeatPromise.catch(() => {});
      // Another build settling at the same time may already have started a fresh scan.
      if (heartbeatPromise) return heartbeatPromise;
    }
    const run = (async () => {
      const now = Date.now();
      if (now - lastGpuProbe >= 15_000) {
        gpuInfo = detectHostGpus();
        lastGpuProbe = now;
      }
      const inventory = startupCheckouts ?? await discoverRegisteredCheckouts(mainRepo, NODE_ID);
      startupCheckouts = null;
      const checkouts = inventory.map(
        ({
          frontend_container: _fc,
          backend_container: _bc,
          backend_healthy: _bh,
          frontend_network: _fn,
          ...pub
        }) => pub,
      );
      await portalRequest("/api/provisioner/heartbeat", {
        node_id: NODE_ID,
        hostname: os.hostname(),
        display_name: NODE_DISPLAY_NAME,
        main_repo: mainRepo,
        capabilities: [
          "fullmag-checkout-provision",
          "repo-suite",
          "docker-isolated",
          "slot-pool-v4",
          "fast-rpc",
          ...(gpuInfo.gpu_available ? ["gpu", "nvidia-telemetry"] : []),
        ],
        gpu_available: gpuInfo.gpu_available,
        gpu_label: gpuInfo.gpu_label,
        gpu_devices: gpuInfo.gpu_devices,
        checkouts,
      });
    })();
    heartbeatPromise = run;
    try {
      await run;
    } finally {
      if (heartbeatPromise === run) {
        heartbeatPromise = null;
      }
    }
  }

  // Keep heartbeats running on an independent timer so long docker_dev.py builds never mark this node offline.
  const rawInterval = Number(process.env.FULLMAG_PROVISIONER_HEARTBEAT_MS);
  const heartbeatIntervalMs =
    Number.isFinite(rawInterval) && rawInterval > 0 ? Math.max(200, rawInterval) : 5000;
  const heartbeatTimer = setInterval(() => {
    sendHeartbeat().catch((err) => {
      console.error(
        JSON.stringify({
          event: "testlab.fullmag_provisioner.heartbeat_error",
          error: err instanceof Error ? err.message : String(err),
        }),
      );
    });
  }, heartbeatIntervalMs);
  heartbeatTimer.unref?.();

  // Send initial heartbeat immediately before reconciling slots or claiming jobs.
  await sendHeartbeat({ force: true }).catch((err) => {
    console.error(
      JSON.stringify({
        event: "testlab.fullmag_provisioner.initial_heartbeat_error",
        error: err instanceof Error ? err.message : String(err),
      }),
    );
  });

  let publishingSnapshot = false;
  async function refreshRemoteSnapshot() {
    if (publishingSnapshot) return;
    publishingSnapshot = true;
    try {
      await publishLocalRemoteSnapshot(portalRequest, mainRepo);
    } finally {
      publishingSnapshot = false;
    }
  }
  void refreshRemoteSnapshot();
  const remoteSnapshotTimer = setInterval(refreshRemoteSnapshot, 60_000);
  remoteSnapshotTimer.unref?.();

  try {
    await runConcurrentProvisionerLoops({
      portalUrl: PORTAL_URL,
      token: TOKEN,
      nodeId: NODE_ID,
      mainRepo,
      maxSlots,
      pollIdleMs: POLL_MS,
      onBuildSettled: () => sendHeartbeat({ force: true }),
    });
  } finally {
    clearInterval(heartbeatTimer);
    clearInterval(remoteSnapshotTimer);
  }
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url))
) {
  await runProvisioner();
}
