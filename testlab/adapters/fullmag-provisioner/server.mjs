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
const MAIN_REPO = resolveMainRepo(process.env.FULLMAG_MAIN_REPO || "/home/kkingstoun/git/fullmag");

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

function listDockerContainers() {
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
  } catch {
    return [];
  }
}

function detectHostGpu() {
  try {
    const out = execFileSync("nvidia-smi", ["--query-gpu=name", "--format=csv,noheader"], {
      encoding: "utf8",
      timeout: 4000,
      stdio: ["ignore", "pipe", "ignore"],
    }).trim();
    if (out) {
      return { gpu_available: true, gpu_label: out.split(/\r?\n/)[0].trim() };
    }
  } catch {
    // No NVIDIA GPU available on host
  }
  return { gpu_available: false, gpu_label: null };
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
    execFileSync("git", ["-C", MAIN_REPO, "worktree", "remove", "--force", evalDir], {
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
  const worktreesDir = path.resolve(MAIN_REPO, "..", "worktrees");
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
    execFileSync("git", ["-C", MAIN_REPO, "cat-file", "-e", `${targetSha}^{commit}`], {
      stdio: "ignore",
      timeout: 5000,
    });
  } catch {
    pushLog(`[PROVISIONER] Pobieranie commita ${shortSha} z origin (git fetch)...`, "build");
    execFileSync("git", ["-C", MAIN_REPO, "fetch", "origin"], {
      encoding: "utf8",
      timeout: 60_000,
    });
  }
  pushLog(`[PROVISIONER] Tworzenie czystego worktree ewaluacyjnego ${evalDir} @ ${shortSha}...`, "build");
  execFileSync("git", ["-C", MAIN_REPO, "worktree", "add", "--detach", evalDir, targetSha], {
    encoding: "utf8",
    timeout: 30_000,
  });
  return { evalDir, created: true };
}

function discoverRegisteredCheckouts() {
  const containers = listDockerContainers();
  let raw = "";
  try {
    raw = execFileSync("git", ["-C", MAIN_REPO, "worktree", "list", "--porcelain"], {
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
    const isMain = path.resolve(wtPath) === path.resolve(MAIN_REPO);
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
  const defaultStage = isCleanup ? "execution" : "checkout_build";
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
    let frontendPort = target.frontend_port;
    let frontendContainer = target.frontend_container;
    let backendContainer = target.backend_container;
    let frontendNetwork = target.frontend_network;

    const needsFrontend = job.needs_frontend !== false;
    if (job.mode === "reuse_or_build" && target.running && (!needsFrontend ? Boolean(backendContainer) : Boolean(frontendPort && frontendContainer))) {
      if (!needsFrontend && backendContainer) {
        reused = true;
        pushLog(
          `[PROVISIONER] Tryb headless — ponowne użycie aktywnego backendu ${backendContainer} w grupie ${target.compose_project}.`,
          "build",
        );
      } else if (frontendPort && (await checkLocalFullmagReady(frontendPort))) {
        reused = true;
        pushLog(
          `[PROVISIONER] Grupa ${target.compose_project} jest zdrowa i gotowa — ponowne użycie bez zbędnej przebudowy.`,
          "build",
        );
      }
    }

    if (!reused) {
      const launcherPath = path.join(MAIN_REPO, "scripts", "docker_dev.py");
      const args = [
        "-u",
        launcherPath,
        "--repo-root",
        MAIN_REPO,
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
          cwd: MAIN_REPO,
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
    const lsRaw = execFileSync("git", ["-C", MAIN_REPO, "ls-remote", "--heads", "origin"], {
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
          ["-C", MAIN_REPO, "rev-list", "--left-right", "--count", `${pair.base_sha}...${pair.head_sha}`],
          { encoding: "utf8", timeout: 8000 },
        ).trim();
        const [behindRaw, aheadRaw] = counts.split(/\s+/);
        const behindBy = Number(behindRaw || 0);
        const aheadBy = Number(aheadRaw || 0);
        const filesRaw = execFileSync(
          "git",
          ["-C", MAIN_REPO, "diff", "--name-only", `${pair.base_sha}...${pair.head_sha}`],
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

async function mainLoop() {
  const gpuInfo = detectHostGpu();
  console.log(
    JSON.stringify({
      event: "testlab.fullmag_provisioner.started",
      node_id: NODE_ID,
      portal_url: PORTAL_URL,
      main_repo: MAIN_REPO,
      runner_ui_container: RUNNER_UI_CONTAINER,
      gpu_available: gpuInfo.gpu_available,
      gpu_label: gpuInfo.gpu_label,
      checkouts_found: discoverRegisteredCheckouts().length,
    }),
  );

  let lastHeartbeat = 0;
  let lastRemoteSync = 0;
  while (true) {
    try {
      const now = Date.now();
      if (now - lastHeartbeat >= 5000) {
        const checkouts = discoverRegisteredCheckouts().map(
          ({ frontend_container: _fc, backend_container: _bc, frontend_network: _fn, ...pub }) => pub,
        );
        await portalFetch("/api/provisioner/heartbeat", {
          node_id: NODE_ID,
          hostname: os.hostname(),
          display_name: NODE_DISPLAY_NAME,
          main_repo: MAIN_REPO,
          capabilities: [
            "fullmag-checkout-provision",
            "repo-suite",
            "docker-isolated",
            ...(gpuInfo.gpu_available ? ["gpu", "nvidia-telemetry"] : []),
          ],
          gpu_available: gpuInfo.gpu_available,
          gpu_label: gpuInfo.gpu_label,
          checkouts,
        });
        lastHeartbeat = now;
      }

      if (now - lastRemoteSync >= 60_000) {
        await publishLocalRemoteSnapshot();
        lastRemoteSync = now;
      }

      const claimed = await portalFetch("/api/provisioner/claim", { node_id: NODE_ID });
      if (claimed.status === 200 && claimed.data?.job) {
        await executeProvisionJob(claimed.data.job);
        lastHeartbeat = 0; // Immediately refresh checkout statuses after provision finishes
        continue;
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
}

void mainLoop();
