#!/usr/bin/env node
/**
 * Fullmag Checkout Provisioner Agent (Host-side outbound-pull agent for TestLab).
 *
 * Security & Governance Contract:
 * - Runs on the WSL/Linux host and connects OUTBOUND to TestLab Portal (`http://127.0.0.1:4180`).
 * - Zero inbound host ports, zero Windows/WSL firewall rules, NEVER mounts /var/run/docker.sock
 *   inside TestLab containers (`portal`, `runner-ui`, `runner-solver`).
 * - Resolves ONLY registered Git checkouts (`master` + existing worktrees from `git worktree list`).
 * - Invokes ONLY Fullmag's sanctioned Docker DEV launcher (`scripts/docker_dev.py up --source-root <checkout>`)
 *   within that checkout's own Docker Compose group (`fullmag-master` / `fullmag-worktree-<id>`).
 * - Connects ONLY `testlab-runner-ui-1` to the target checkout's Docker bridge network (non-destructive,
 *   zero restart of Fullmag containers!) so Playwright accesses `http://<frontend-container>:8080` directly.
 */
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { applyGpuVisibility, parseNvidiaSmiGpuList } from "../../workers/common/src/gpu-visibility.mjs";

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
const RUNNER_UI_CONTAINER =
  process.env.FULLMAGVALID_RUNNER_UI_CONTAINER ||
  process.env.TESTLAB_RUNNER_UI_CONTAINER ||
  "testlab-runner-ui-1";
const RUNNER_SOLVER_CONTAINER =
  process.env.FULLMAGVALID_RUNNER_SOLVER_CONTAINER ||
  process.env.TESTLAB_RUNNER_SOLVER_CONTAINER ||
  "testlab-runner-solver-1";
const SAFE_NETWORK_NAME_RE = /^[a-zA-Z0-9][a-zA-Z0-9_.-]+$/;

function resolveRunnerContainerForWorker(workerId) {
  if (typeof workerId === "string" && workerId.trim().startsWith("runner-solver")) {
    return RUNNER_SOLVER_CONTAINER;
  }
  return RUNNER_UI_CONTAINER;
}
const POLL_MS = Math.max(500, Number(process.env.TESTLAB_PROVISIONER_POLL_MS || "1000"));
let mainRepo;

function resolveMainRepo(candidate) {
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

function listDockerContainers(requireInventory = false) {
  try {
    const raw = execFileSync(
      "docker",
      [
        "ps",
        "--format",
        "{{.Names}}\t{{.Status}}\t{{.Ports}}\t{{.Label \"com.docker.compose.project\"}}\t{{.Networks}}",
      ],
      { encoding: "utf8", timeout: 8000 },
    );
    const out = [];
    for (const line of raw.split(/\r?\n/)) {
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
  } catch (error) {
    if (requireInventory) throw error;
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

function inspectCheckoutGitState(wtPath, headSha) {
  let commitDate = null;
  let dirty = false;
  let snapshotSha = null;
  try {
    commitDate = execFileSync("git", ["-C", wtPath, "show", "-s", "--format=%cI", "HEAD"], {
      encoding: "utf8",
      timeout: 5000,
    }).trim() || null;
  } catch {
    // Ignore
  }
  try {
    const statusOut = execFileSync("git", ["-C", wtPath, "status", "--porcelain"], {
      encoding: "utf8",
      timeout: 6000,
    });
    dirty = statusOut.trim().length > 0;
    if (dirty) {
      const diffOut = execFileSync("git", ["-C", wtPath, "diff", "HEAD"], {
        encoding: "utf8",
        timeout: 8000,
        maxBuffer: 8 * 1024 * 1024,
      });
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

const ALLOWED_BACKEND_CONTAINER_RE = /^fullmag-(?:master|worktree-[a-z0-9._-]+)-backend(?:-\d+)?$/i;
const ALLOWED_COMPOSE_NETWORK_RE = /^fullmag-(?:master|worktree-[a-z0-9._-]+)_default$/i;
const REPO_SUITE_TIMEOUT_MS = 180_000;
const REPO_SUITE_MAX_OUTPUT_CHARS = 512 * 1024;

function removeDetachedEvalWorktree(evalDir, pushLog) {
  if (!evalDir || !path.basename(evalDir).startsWith("_valid-")) return;
  try {
    execFileSync("git", ["-C", mainRepo, "worktree", "remove", "--force", evalDir], {
      encoding: "utf8",
      timeout: 15_000,
    });
  } catch {
    // Ignore best-effort cleanup errors for ephemeral eval worktrees
  }
  if (pushLog) {
    pushLog(`[PROVISIONER] Usunięto tymczasowe worktree ewaluacyjne ${evalDir}.`, "system");
  }
}

function ensureDetachedWorktreeForSha(targetSha, pushLog) {
  if (!COMMIT_SHA_RE.test(targetSha)) {
    throw new Error(`Nieprawidłowy target_commit SHA: '${targetSha}'`);
  }
  const shortSha = targetSha.slice(0, 10);
  const worktreesDir = path.resolve(mainRepo, "..", "worktrees");
  const evalDir = path.join(worktreesDir, `_valid-${shortSha}`);
  if (existsSync(evalDir)) {
    // Verify existing detached worktree matches exact SHA and is strictly clean.
    let reusable = false;
    try {
      const head = execFileSync("git", ["-C", evalDir, "rev-parse", "HEAD"], {
        encoding: "utf8",
        timeout: 5000,
      }).trim().toLowerCase();
      const dirty = execFileSync("git", ["-C", evalDir, "status", "--porcelain"], {
        encoding: "utf8",
        timeout: 5000,
      }).trim();
      reusable = head === targetSha.toLowerCase() && dirty.length === 0;
    } catch {
      reusable = false;
    }
    if (reusable) {
      return { evalDir, created: false };
    }
    removeDetachedEvalWorktree(evalDir, pushLog);
  }
  try {
    execFileSync("git", ["-C", mainRepo, "cat-file", "-e", `${targetSha}^{commit}`], {
      stdio: "ignore",
      timeout: 5000,
    });
  } catch {
    pushLog(`[PROVISIONER] Pobieranie commita ${shortSha} z origin (git fetch)...`, "build");
    execFileSync("git", ["-C", mainRepo, "fetch", "origin"], {
      encoding: "utf8",
      timeout: 60_000,
    });
  }
  pushLog(`[PROVISIONER] Tworzenie czystego worktree ewaluacyjnego ${evalDir} @ ${shortSha}...`, "build");
  execFileSync("git", ["-C", mainRepo, "worktree", "add", "--detach", evalDir, targetSha], {
    encoding: "utf8",
    timeout: 30_000,
  });
  return { evalDir, created: true };
}

function discoverRegisteredCheckouts() {
  const containers = listDockerContainers();
  let raw = "";
  try {
    raw = execFileSync("git", ["-C", mainRepo, "worktree", "list", "--porcelain"], {
      encoding: "utf8",
      timeout: 8000,
    });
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
    const isMain = path.resolve(wtPath) === path.resolve(mainRepo);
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

    const gitState = inspectCheckoutGitState(wtPath, headSha);
    checkouts.push({
      checkout_id: checkoutId,
      label: isMain ? `master (${branch})` : `${checkoutId} (${branch})`,
      path: wtPath,
      branch,
      commit_sha: headSha,
      commit_date: gitState.commit_date,
      dirty: gitState.dirty,
      source_snapshot_sha256: gitState.source_snapshot_sha256,
      node_id: NODE_ID,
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

async function portalFetch(route, body) {
  const res = await fetch(`${PORTAL_URL}${route}`, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${TOKEN}`,
      "Content-Type": "application/json",
      Accept: "application/json",
    },
    body: JSON.stringify(body ?? {}),
  });
  if (res.status === 204) return { status: 204, data: null };
  const text = await res.text();
  return { status: res.status, data: text ? JSON.parse(text) : null };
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

function attachRunnerToNetwork(networkName, runnerContainer = RUNNER_UI_CONTAINER) {
  if (!networkName) return;
  if (!SAFE_NETWORK_NAME_RE.test(networkName) || !SAFE_CONTAINER_NAME_RE.test(runnerContainer)) {
    throw new Error(`Niebezpieczna nazwa sieci lub kontenera: ${networkName} / ${runnerContainer}`);
  }
  try {
    execFileSync("docker", ["network", "connect", networkName, runnerContainer], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      timeout: 10_000,
    });
  } catch (err) {
    const stderr = err?.stderr ? String(err.stderr) : String(err?.message || "");
    if (!stderr.includes("already exists in network")) {
      throw new Error(`Nie udało się podłączyć ${runnerContainer} do sieci ${networkName}: ${stderr.trim()}`);
    }
  }
}

function detachRunnerFromNetwork(networkName, runnerContainer = RUNNER_UI_CONTAINER) {
  if (!networkName) return false;
  if (!SAFE_NETWORK_NAME_RE.test(networkName) || !SAFE_CONTAINER_NAME_RE.test(runnerContainer)) {
    throw new Error(`Niebezpieczna nazwa sieci lub kontenera przy odłączaniu: ${networkName} / ${runnerContainer}`);
  }
  try {
    execFileSync("docker", ["network", "disconnect", networkName, runnerContainer], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      timeout: 10_000,
    });
    return true;
  } catch (err) {
    const stderr = err?.stderr ? String(err.stderr) : String(err?.message || "");
    if (
      stderr.includes("is not connected") ||
      stderr.includes("No such network") ||
      stderr.includes("not found")
    ) {
      return false;
    }
    throw new Error(`Nie udało się odłączyć ${runnerContainer} od sieci ${networkName}: ${stderr.trim()}`);
  }
}

async function checkLocalFullmagReady(port) {
  try {
    const res = await fetch(`http://127.0.0.1:${port}/`, { redirect: "manual" });
    return res.status >= 200 && res.status < 400;
  } catch {
    return false;
  }
}

const SAFE_EPHEMERAL_DIR_RE = /^\/tmp\/testlab-ephemeral-[a-zA-Z0-9_-]+$/;
const SAFE_CONTAINER_NAME_RE = /^[a-zA-Z0-9][a-zA-Z0-9_.-]+$/;
const EXEC_SOLVER_SAFE_ENV_RE =
  /^(?:FULLMAGVALID_[A-Z0-9_]+|TESTLAB_[A-Z0-9_]+|CUDA_VISIBLE_DEVICES|NVIDIA_VISIBLE_DEVICES|PYTHONUNBUFFERED)$/;
const EXEC_SOLVER_MAX_STDOUT_CHARS = 512 * 1024;
const EXEC_SOLVER_STAGE_SCRIPT = `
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
const EXEC_SOLVER_COLLECT_SCRIPT = `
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
max_total = 8 * 1024 * 1024
max_single = 2 * 1024 * 1024
if out_dir.is_dir():
    for p in sorted(out_dir.rglob("*")):
        if p.is_symlink() or not p.is_file():
            continue
        rel = p.relative_to(out_dir).as_posix()
        parts = rel.split("/")
        if any(part.endswith(".zarr") for part in parts):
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
        'import json, urllib.request; d = json.loads(urllib.request.urlopen("http://127.0.0.1:8081/v2/platform/openapi.json", timeout=3).read()); print(d.get("x-fullmag-build-identity", {}).get("git_commit", ""))',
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

function createEphemeralWorkspaceInContainer(containerName, ephemeralDir) {
  if (!SAFE_CONTAINER_NAME_RE.test(containerName) || !SAFE_EPHEMERAL_DIR_RE.test(ephemeralDir)) {
    throw new Error(`Niebezpieczna ścieżka katalogu izolowanego: ${ephemeralDir}`);
  }
  execFileSync(
    "docker",
    ["exec", containerName, "mkdir", "-p", `${ephemeralDir}/results`, `${ephemeralDir}/temp`],
    { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], timeout: 10_000 },
  );
}

function cleanupEphemeralWorkspaceInContainer(containerName, ephemeralDir) {
  if (!SAFE_CONTAINER_NAME_RE.test(containerName) || !SAFE_EPHEMERAL_DIR_RE.test(ephemeralDir)) {
    throw new Error(`Odmowa usunięcia ścieżki spoza prefiksu /tmp/testlab-ephemeral-*: ${ephemeralDir}`);
  }
  execFileSync("docker", ["exec", containerName, "rm", "-rf", ephemeralDir], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
    timeout: 15_000,
  });
  execFileSync(
    "docker",
    ["exec", containerName, "sh", "-c", `test ! -e '${ephemeralDir}'`],
    { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], timeout: 10_000 },
  );
}

async function executeProvisionJob(job) {
  const isCleanup = job.mode === "cleanup";
  const isExecSolver = job.mode === "exec_solver";
  const defaultStage = isCleanup || isExecSolver ? "execution" : "checkout_build";
  const logQueue = [];
  const pushLog = (line, stream = "build", stageKey = defaultStage) => {
    logQueue.push({ stage_key: stageKey, stream, line, created_at: new Date().toISOString() });
  };
  const flushLogs = async () => {
    if (logQueue.length === 0) return;
    const batch = logQueue.splice(0, 200);
    await portalFetch(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/logs`, { lines: batch }).catch(
      () => {},
    );
  };
  const flushTimer = setInterval(() => {
    void flushLogs();
  }, 250);
  flushTimer.unref();

  try {
    if (isCleanup) {
      const containerName = String(job.backend_container || "").trim();
      const ephemeralDir = String(job.ephemeral_dir || "").trim();
      const attachedNetwork = String(job.attached_network || "").trim();
      const attachedContainer =
        String(job.attached_container || "").trim() || resolveRunnerContainerForWorker(job.worker_id);
      if (!ephemeralDir && !attachedNetwork) {
        throw new Error("Brak ephemeral_dir oraz attached_network w zadaniu czyszczenia.");
      }
      const allowedRunnerContainers = new Set([RUNNER_UI_CONTAINER, RUNNER_SOLVER_CONTAINER].filter(Boolean));
      const errors = [];
      let cleanedDir = false;
      let detachedNetwork = false;
      if (containerName && ephemeralDir) {
        if (!ALLOWED_BACKEND_CONTAINER_RE.test(containerName)) {
          errors.push(`Odrzucono nieautoryzowaną nazwę kontenera backendu: '${containerName}'`);
        } else {
          try {
            cleanupEphemeralWorkspaceInContainer(containerName, ephemeralDir);
            cleanedDir = true;
            pushLog(
              `[CLEANUP] Usunięto izolowany katalog testowy ${ephemeralDir} z kontenera ${containerName} i potwierdzono brak pozostałości na dysku.`,
              "system",
              "execution",
            );
          } catch (err) {
            const msg = err instanceof Error ? err.message : String(err);
            errors.push(msg);
            pushLog(`[CLEANUP] Błąd czyszczenia katalogu ${ephemeralDir}: ${msg}`, "stderr", "execution");
          }
        }
      }
      if (attachedNetwork) {
        if (!ALLOWED_COMPOSE_NETWORK_RE.test(attachedNetwork) || !allowedRunnerContainers.has(attachedContainer)) {
          errors.push(
            `Odrzucono nieautoryzowane odłączenie kontenera '${attachedContainer}' od sieci '${attachedNetwork}'`,
          );
        } else {
          try {
            detachedNetwork = detachRunnerFromNetwork(attachedNetwork, attachedContainer);
            pushLog(
              detachedNetwork
                ? `[CLEANUP] Odłączono ${attachedContainer} od sieci ${attachedNetwork}.`
                : `[CLEANUP] Kontener ${attachedContainer} nie był już podłączony do sieci ${attachedNetwork}.`,
              "system",
              "execution",
            );
          } catch (err) {
            const msg = err instanceof Error ? err.message : String(err);
            errors.push(msg);
            pushLog(`[CLEANUP] Błąd odłączania sieci ${attachedNetwork}: ${msg}`, "stderr", "execution");
          }
        }
      }
      await flushLogs();
      if (errors.length > 0) {
        throw new Error(errors.join("; "));
      }
      await portalFetch(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
        status: "ready",
        result: {
          cleaned: cleanedDir,
          detached_network: detachedNetwork,
          ephemeral_dir: ephemeralDir || null,
          backend_container: containerName || null,
          attached_network: attachedNetwork || null,
          attached_container: attachedContainer || null,
        },
      });
      return;
    }

    if (isExecSolver) {
      const containerName = String(job.backend_container || "").trim();
      const ephemeralDir = String(job.ephemeral_dir || "").trim();
      const payload = job.exec_payload;
      if (!ALLOWED_BACKEND_CONTAINER_RE.test(containerName)) {
        throw new Error(`Odrzucono nieautoryzowaną nazwę kontenera backendu: '${containerName}'`);
      }
      if (!SAFE_EPHEMERAL_DIR_RE.test(ephemeralDir)) {
        throw new Error(`Niebezpieczna ścieżka katalogu izolowanego: '${ephemeralDir}'`);
      }
      const scriptRel = String(payload?.script_rel_path || "").trim();
      if (!isSafeExecRelPath(scriptRel)) {
        throw new Error(`Nieprawidłowa ścieżka skryptu: '${scriptRel}'`);
      }
      const files = Array.isArray(payload?.files) ? payload.files : [];
      if (files.length === 0) {
        throw new Error("Brak plików w exec_payload.");
      }

      // Stage package files, harness, and supervisor wrapper cleanly inside the container's ephemeral workspace.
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
      const safeEnv = payload?.env && typeof payload.env === "object" ? payload.env : {};
      for (const [k, v] of Object.entries(safeEnv)) {
        if (!EXEC_SOLVER_SAFE_ENV_RE.test(k) || typeof v !== "string" || v.includes("\0")) continue;
        if (
          k === "TESTLAB_OUTPUT_DIR" ||
          k === "TESTLAB_PACKAGE_DIR" ||
          k === "TESTLAB_FIXTURES_DIR"
        ) {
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

      const timeoutMs = Math.min(7200, Math.max(10, Number(payload?.timeout_s || 600))) * 1000;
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
          pushLog(`[CONTAINER] Przekroczono limit czasu (${Math.round(timeoutMs / 1000)} s) — przerywanie...`, "stderr", "execution");
          child.kill("SIGTERM");
          setTimeout(() => child.kill("SIGKILL"), 3000).unref();
        }, timeoutMs);
        timer.unref();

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
      await portalFetch(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
        status: "ready",
        result: {
          exit_code: exitCode,
          duration_ms: durationMs,
          target_confirmed_stopped: !timedOut,
          stdout: stdoutAll,
          stderr: stderrAll,
          rusage: collected.rusage,
          output_files: collected.output_files,
        },
      });
      return;
    }

    if (job.mode === "repo_suite") {
      const cmd = Array.isArray(job.repo_suite_command) ? job.repo_suite_command.map(String) : [];
      const image = String(job.repo_suite_image || "python:3.12-slim").trim();
      if (cmd.length === 0 || !SAFE_DOCKER_IMAGE_RE.test(image)) {
        throw new Error(`Nieprawidłowa konfiguracja repo_suite (image='${image}', cmd_len=${cmd.length}).`);
      }
      const checkouts = discoverRegisteredCheckouts();
      let target = checkouts.find((c) => c.checkout_id === job.checkout_id);
      let createdEvalDir = null;
      // Never execute a clean pinned target_commit against a dirty local checkout!
      if (
        job.target_commit &&
        (!target ||
          target.dirty ||
          target.commit_sha.toLowerCase() !== job.target_commit.toLowerCase())
      ) {
        const { evalDir, created } = ensureDetachedWorktreeForSha(job.target_commit, pushLog);
        if (created) createdEvalDir = evalDir;
        const refreshed = discoverRegisteredCheckouts();
        target = refreshed.find((c) => path.resolve(c.path) === path.resolve(evalDir)) || {
          checkout_id: path.basename(evalDir),
          path: evalDir,
          branch: "detached",
          commit_sha: job.target_commit,
          ...inspectCheckoutGitState(evalDir, job.target_commit),
        };
      }
      if (!target) {
        throw new Error(`Checkout '${job.checkout_id}' nie jest zarejestrowanym checkoutem Git.`);
      }
      pushLog(
        `[REPO-SUITE] Uruchamianie '${job.repo_suite_key}' w kontenerze izolowanym (${image}, --network none, RO ${target.path}) @ ${target.commit_sha.slice(0, 10)}`,
        "system",
        "execution",
      );
      await flushLogs();
      const t0 = Date.now();
      const containerLabel = `fmv-suite-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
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
        "-v",
        `${target.path}:/workspace:ro`,
        "-w",
        "/workspace",
        image,
        ...cmd,
      ];
      let combinedOutput = "";
      let timedOut = false;
      let exitCode = 1;
      try {
        exitCode = await new Promise((resolve) => {
          const child = spawn("docker", dockerArgs, { stdio: ["ignore", "pipe", "pipe"] });
          const killTimer = setTimeout(() => {
            timedOut = true;
            pushLog(
              `[REPO-SUITE] Przekroczono limit czasu ${Math.round(REPO_SUITE_TIMEOUT_MS / 1000)}s — zatrzymywanie kontenera ${containerLabel}.`,
              "stderr",
              "execution",
            );
            try {
              execFileSync("docker", ["rm", "-f", containerLabel], { stdio: "ignore", timeout: 8000 });
            } catch {
              child.kill("SIGKILL");
            }
          }, REPO_SUITE_TIMEOUT_MS);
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
          removeDetachedEvalWorktree(createdEvalDir, pushLog);
        }
      }
      const durationMs = Math.max(1, Date.now() - t0);
      const cases = parseRepoSuiteCases(combinedOutput, job.repo_suite_key || "repo_suite");
      await flushLogs();
      await portalFetch(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
        status: "ready",
        result: {
          checkout_id: target.checkout_id,
          branch: target.branch,
          commit_sha: target.commit_sha,
          commit_date: target.commit_date ?? null,
          dirty: Boolean(target.dirty),
          source_snapshot_sha256: target.source_snapshot_sha256 ?? null,
          exit_code: exitCode,
          duration_ms: durationMs,
          cases,
        },
      });
      return;
    }

    const checkouts = discoverRegisteredCheckouts();
    let target = checkouts.find((c) => c.checkout_id === job.checkout_id);
    // Never run a pinned clean commit against a dirty local checkout!
    if (
      job.target_commit &&
      (!target ||
        target.dirty ||
        target.commit_sha.toLowerCase() !== job.target_commit.toLowerCase())
    ) {
      const { evalDir } = ensureDetachedWorktreeForSha(job.target_commit, pushLog);
      const refreshed = discoverRegisteredCheckouts();
      target = refreshed.find((c) => path.resolve(c.path) === path.resolve(evalDir)) || target;
    }
    if (!target) {
      throw new Error(
        `Checkout '${job.checkout_id}' nie jest zarejestrowanym checkoutem Git. Dostępne: ${checkouts.map((c) => c.checkout_id).join(", ")}`,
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

    const needsFrontend = job.needs_frontend !== false;
    if (job.mode === "reuse_or_build" && target.running && (!needsFrontend ? Boolean(backendContainer) : Boolean(frontendPort && frontendContainer))) {
      if (!needsFrontend && backendContainer) {
        const reuseCheck = await canReuseBackendContainer({
          target,
          backendContainer,
          frontendNetwork,
          gpuAccess: job.gpu_access || "auto",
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
      } else if (frontendPort && (await checkLocalFullmagReady(frontendPort))) {
        reused = true;
        pushLog(
          `[PROVISIONER] Grupa ${target.compose_project} jest zdrowa i gotowa — ponowne użycie bez zbędnej przebudowy.`,
          "build",
        );
      }
    }

    if (!reused) {
      const launcherPath = path.join(mainRepo, "scripts", "docker_dev.py");
      const args = [
        "-u",
        launcherPath,
        "--repo-root",
        mainRepo,
        "up",
        ...(needsFrontend ? [] : ["--headless"]),
        "--source-root",
        target.path,
        "--gpu-access",
        job.gpu_access || "auto",
      ];
      pushLog(`[PROVISIONER] Uruchamianie autoryzowanego launchera Fullmag: python3 ${args.join(" ")}`, "build");
      await flushLogs();

      const exitCode = await new Promise((resolve) => {
        const child = spawn("python3", args, {
          cwd: mainRepo,
          env: { ...process.env, PYTHONUNBUFFERED: "1" },
          stdio: ["ignore", "pipe", "pipe"],
        });
        let outBuf = "";
        let errBuf = "";
        const pump = (text, stream) => {
          const parts = text.split(/\r?\n/);
          const rem = parts.pop() ?? "";
          for (const line of parts) {
            if (line.length > 0) pushLog(line, stream);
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
          if (outBuf.trim()) pushLog(outBuf, "build");
          if (errBuf.trim()) pushLog(errBuf, "stderr");
          resolve(code ?? 1);
        });
        child.on("error", (err) => {
          pushLog(`Spawn error: ${err.message}`, "stderr");
          resolve(1);
        });
      });

      if (exitCode !== 0) {
        throw new Error(`Launcher Fullmag docker_dev.py zakończył się kodem ${exitCode}.`);
      }

      const refreshed = discoverRegisteredCheckouts().find((c) => c.checkout_id === target.checkout_id);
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
      ephemeralDir = buildEphemeralDir(job.attempt_id);
      createEphemeralWorkspaceInContainer(backendContainer, ephemeralDir);
      pushLog(
        `[PROVISIONER] Utworzono izolowany katalog testowy ${ephemeralDir} w kontenerze ${backendContainer} (zostanie usunięty po teście niezależnie od wyniku).`,
        "system",
      );
    }

    const runnerContainer = resolveRunnerContainerForWorker(job.worker_id);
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
    attachRunnerToNetwork(frontendNetwork, runnerContainer);

    const targetUrl = frontendContainer ? `http://${targetHost}:8080` : backendApiUrl;
    pushLog(
      `[PROVISIONER] Środowisko Fullmag gotowe → ${targetUrl} (API: ${backendApiUrl}, host: http://127.0.0.1:${frontendPort ?? "—"})`,
      "system",
    );
    await flushLogs();

    await portalFetch(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
      status: "ready",
      result: {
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
      },
    });
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    pushLog(`[PROVISIONER] BŁĄD: ${message}`, "stderr");
    await flushLogs();
    await portalFetch(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
      status: "failed",
      error: message,
    }).catch(() => {});
  } finally {
    clearInterval(flushTimer);
  }
}

let lastPublishedRefsHash = null;

async function publishLocalRemoteSnapshot() {
  try {
    const lsRaw = execFileSync("git", ["-C", mainRepo, "ls-remote", "--heads", "origin"], {
      encoding: "utf8",
      timeout: 15_000,
    });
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
    const res = await portalFetch("/api/provisioner/remote-snapshot", { refs: refsToSend });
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
        const counts = execFileSync(
          "git",
          ["-C", mainRepo, "rev-list", "--left-right", "--count", `${pair.base_sha}...${pair.head_sha}`],
          { encoding: "utf8", timeout: 8000 },
        ).trim();
        const [behindRaw, aheadRaw] = counts.split(/\s+/);
        const behindBy = Number(behindRaw || 0);
        const aheadBy = Number(aheadRaw || 0);
        const filesRaw = execFileSync(
          "git",
          ["-C", mainRepo, "diff", "--name-only", `${pair.base_sha}...${pair.head_sha}`],
          { encoding: "utf8", timeout: 8000 },
        );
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
      await portalFetch("/api/provisioner/remote-snapshot", { diffs });
    }
  } catch {
    // Non-fatal offline git fallback
  }
}

export async function runProvisioner() {
  mainRepo = resolveMainRepo(process.env.FULLMAG_MAIN_REPO || "/home/kkingstoun/git/fullmag");
  let gpuInfo = detectHostGpus();
  console.log(
    JSON.stringify({
      event: "testlab.fullmag_provisioner.started",
      node_id: NODE_ID,
      portal_url: PORTAL_URL,
      main_repo: mainRepo,
      runner_ui_container: RUNNER_UI_CONTAINER,
      runner_solver_container: RUNNER_SOLVER_CONTAINER,
      gpu_available: gpuInfo.gpu_available,
      gpu_label: gpuInfo.gpu_label,
      gpu_count: gpuInfo.gpu_devices.length,
      gpu_devices: gpuInfo.gpu_devices,
      checkouts_found: discoverRegisteredCheckouts().length,
    }),
  );

  let lastGpuProbe = Date.now();
  let lastRemoteSync = 0;
  let heartbeatPromise = null;

  async function sendHeartbeat({ force = false } = {}) {
    if (heartbeatPromise) {
      if (!force) return;
      await heartbeatPromise.catch(() => {});
    }
    const run = (async () => {
      const now = Date.now();
      if (now - lastGpuProbe >= 15_000) {
        gpuInfo = detectHostGpus();
        lastGpuProbe = now;
      }
      const checkouts = discoverRegisteredCheckouts().map(
        ({
          frontend_container: _fc,
          backend_container: _bc,
          backend_healthy: _bh,
          frontend_network: _fn,
          ...pub
        }) => pub,
      );
      await portalFetch("/api/provisioner/heartbeat", {
        node_id: NODE_ID,
        hostname: os.hostname(),
        display_name: NODE_DISPLAY_NAME,
        main_repo: mainRepo,
        capabilities: [
          "fullmag-checkout-provision",
          "repo-suite",
          "docker-isolated",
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

  // Send initial heartbeat immediately before claiming jobs.
  let initialHeartbeatDone = false;
  const activeBackgroundJobs = new Set();
  const checkoutProvisionQueues = new Map();
  const MAX_CONCURRENT_BACKGROUND_JOBS = 8;

  const scheduleProvisionJob = (job) => {
    const mode = job.mode || "reuse_or_build";
    const isBuildJob = mode === "reuse_or_build" || mode === "rebuild";
    const runTask = async () => {
      try {
        await executeProvisionJob(job);
        if (isBuildJob) {
          await sendHeartbeat({ force: true });
        }
      } catch (err) {
        console.error(
          JSON.stringify({
            event: "testlab.fullmag_provisioner.job_error",
            job_id: job.job_id,
            mode,
            error: err instanceof Error ? err.message : String(err),
          }),
        );
      }
    };

    let taskPromise;
    if (isBuildJob) {
      // Serialize builds for the same checkout/commit so concurrent campaign nodes build once and reuse cleanly.
      const queueKey = String(job.target_commit || job.checkout_id || "master");
      const prev = checkoutProvisionQueues.get(queueKey) ?? Promise.resolve();
      const chained = prev.catch(() => {}).then(runTask);
      checkoutProvisionQueues.set(queueKey, chained);
      taskPromise = chained.finally(() => {
        if (checkoutProvisionQueues.get(queueKey) === chained) {
          checkoutProvisionQueues.delete(queueKey);
        }
      });
    } else {
      // Execute exec_solver, cleanup, and repo_suite jobs concurrently across GPUs/CPU without blocking claims.
      taskPromise = runTask();
    }

    activeBackgroundJobs.add(taskPromise);
    taskPromise.finally(() => {
      activeBackgroundJobs.delete(taskPromise);
    });
  };

  try {
    while (true) {
      try {
        if (!initialHeartbeatDone) {
          await sendHeartbeat({ force: true });
          initialHeartbeatDone = true;
        }

        const now = Date.now();
        if (now - lastRemoteSync >= 60_000) {
          await publishLocalRemoteSnapshot();
          lastRemoteSync = now;
        }

        if (activeBackgroundJobs.size < MAX_CONCURRENT_BACKGROUND_JOBS) {
          const claimed = await portalFetch("/api/provisioner/claim", { node_id: NODE_ID });
          if (claimed.status === 200 && claimed.data?.job) {
            scheduleProvisionJob(claimed.data.job);
            continue;
          }
        }
      } catch (err) {
        console.error(
          JSON.stringify({
            event: "testlab.fullmag_provisioner.poll_error",
            error: err instanceof Error ? err.message : String(err),
          }),
        );
      }
      await new Promise((r) => setTimeout(r, POLL_MS));
    }
  } finally {
    clearInterval(heartbeatTimer);
  }
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url))
) {
  await runProvisioner();
}
