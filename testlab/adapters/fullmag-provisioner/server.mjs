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
import { existsSync } from "node:fs";
import path from "node:path";

const PORTAL_URL = (process.env.TESTLAB_PORTAL_URL || "http://127.0.0.1:4180").replace(/\/+$/, "");
const TOKEN = (process.env.TESTLAB_PROVISIONER_TOKEN || "testlab-local-provisioner-token-v1").trim();
const RUNNER_UI_CONTAINER = process.env.TESTLAB_RUNNER_UI_CONTAINER || "testlab-runner-ui-1";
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
    const checkoutId = isMain ? "master" : baseName;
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

    checkouts.push({
      checkout_id: checkoutId,
      label: isMain ? `master (${branch})` : `${baseName} (${branch})`,
      path: wtPath,
      branch,
      commit_sha: headSha,
      compose_project: matchedFrontend?.project || matchedBackend?.project || expectedPrefix,
      is_main: isMain,
      running: Boolean(matchedFrontend?.running),
      healthy: Boolean(matchedFrontend?.healthy && (!matchedBackend || matchedBackend.healthy)),
      frontend_port: matchedFrontend?.frontendPort ?? null,
      frontend_container: matchedFrontend?.name ?? null,
      frontend_network: matchedFrontend?.networks?.[0] ?? null,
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

function attachRunnerToNetwork(networkName) {
  if (!networkName) return;
  try {
    execFileSync("docker", ["network", "connect", networkName, RUNNER_UI_CONTAINER], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      timeout: 10_000,
    });
  } catch (err) {
    const stderr = err?.stderr ? String(err.stderr) : String(err?.message || "");
    if (!stderr.includes("already exists in network")) {
      throw new Error(`Nie udało się podłączyć ${RUNNER_UI_CONTAINER} do sieci ${networkName}: ${stderr.trim()}`);
    }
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

async function executeProvisionJob(job) {
  const logQueue = [];
  const pushLog = (line, stream = "build") => {
    logQueue.push({ stage_key: "checkout_build", stream, line, created_at: new Date().toISOString() });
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
    const checkouts = discoverRegisteredCheckouts();
    const target = checkouts.find((c) => c.checkout_id === job.checkout_id);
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
    let frontendNetwork = target.frontend_network;

    if (job.mode === "reuse_or_build" && target.running && frontendPort && frontendContainer) {
      pushLog(
        `[PROVISIONER] Weryfikacja działającej grupy ${target.compose_project} (kontener ${frontendContainer}, port 127.0.0.1:${frontendPort})...`,
        "system",
      );
      if (await checkLocalFullmagReady(frontendPort)) {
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

      const refreshed = discoverRegisteredCheckouts().find((c) => c.checkout_id === job.checkout_id);
      frontendPort = refreshed?.frontend_port ?? frontendPort;
      frontendContainer = refreshed?.frontend_container ?? frontendContainer;
      frontendNetwork = refreshed?.frontend_network ?? frontendNetwork;
    }

    if (!frontendContainer || !frontendNetwork) {
      throw new Error(
        `Nie znaleziono kontenera frontendu lub sieci Docker dla grupy ${target.compose_project}.`,
      );
    }

    const containerIp = resolveContainerNetworkIp(frontendContainer, frontendNetwork);
    const targetHost = containerIp || frontendContainer;
    pushLog(
      `[PROVISIONER] Podłączanie ${RUNNER_UI_CONTAINER} do sieci ${frontendNetwork} (cel: http://${targetHost}:8080 · kontener ${frontendContainer})...`,
      "system",
    );
    attachRunnerToNetwork(frontendNetwork);

    const targetUrl = `http://${targetHost}:8080`;
    pushLog(
      `[PROVISIONER] Środowisko Fullmag gotowe → ${targetUrl} (host: http://127.0.0.1:${frontendPort ?? "—"})`,
      "system",
    );
    await flushLogs();

    await portalFetch(`/api/provisioner/jobs/${encodeURIComponent(job.job_id)}/complete`, {
      status: "ready",
      result: {
        checkout_id: target.checkout_id,
        branch: target.branch,
        commit_sha: target.commit_sha,
        compose_project: target.compose_project,
        host_url: frontendPort ? `http://127.0.0.1:${frontendPort}` : null,
        target_url: targetUrl,
        reused_running_group: reused,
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

async function mainLoop() {
  console.log(
    JSON.stringify({
      event: "testlab.fullmag_provisioner.started",
      portal_url: PORTAL_URL,
      main_repo: MAIN_REPO,
      runner_ui_container: RUNNER_UI_CONTAINER,
      checkouts_found: discoverRegisteredCheckouts().length,
    }),
  );

  let lastHeartbeat = 0;
  while (true) {
    try {
      const now = Date.now();
      if (now - lastHeartbeat >= 5000) {
        const checkouts = discoverRegisteredCheckouts().map(
          ({ frontend_container: _fc, frontend_network: _fn, ...pub }) => pub,
        );
        await portalFetch("/api/provisioner/heartbeat", {
          main_repo: MAIN_REPO,
          checkouts,
        });
        lastHeartbeat = now;
      }

      const claimed = await portalFetch("/api/provisioner/claim", {});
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
