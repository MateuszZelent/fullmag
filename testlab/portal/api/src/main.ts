import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import type { DeclarativeCatalogEntry } from "@testlab/contracts";
import { TestLabStore } from "@testlab/orchestration";

import { loadDeclarativeCatalogFromFile } from "./catalog-loader.js";
import { loadPortalConfig } from "./config.js";
import { GitHubRemoteSync } from "./github-sync.js";
import { HubUpdaterController } from "./hub-updater.js";
import { ReconcileSupervisorLoop, WebhookAlertDispatcher } from "./reconcile-supervisor.js";
import { createPortalServer, dispatchFastRpcToProvisioner } from "./server.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const serverStartedAt = new Date().toISOString();
const config = loadPortalConfig(process.env, path.resolve(__dirname, "../../web/dist"));

const store = new TestLabStore({ dbPath: config.dbPath, artifactsDir: config.artifactsDir });

const serverLockPath = config.dbPath !== ":memory:" ? `${config.dbPath}.server.lock` : null;
if (serverLockPath) {
  writeFileSync(
    serverLockPath,
    JSON.stringify({
      pid: process.pid,
      hostname: os.hostname(),
      started_at: serverStartedAt,
      db_path: config.dbPath,
    }),
    "utf8",
  );
}

function removeOwnedServerLock(): void {
  if (!serverLockPath || !existsSync(serverLockPath)) return;
  try {
    const raw = JSON.parse(readFileSync(serverLockPath, "utf8")) as { pid?: unknown };
    if (raw && raw.pid === process.pid) {
      rmSync(serverLockPath, { force: true });
    }
  } catch {
    // Ignore cleanup race if lock was already replaced or removed.
  }
}

// Load and sync trusted declarative catalog (repo-suites.json) on startup.
let catalogEntries: DeclarativeCatalogEntry[] = [];
let loadedCatalogFile: string | null = null;
const candidateCatalogPaths = [
  config.catalogPath,
  path.resolve(__dirname, "../../../catalog/repo-suites.json"),
  path.resolve(process.cwd(), "catalog/repo-suites.json"),
].filter((p): p is string => Boolean(p));

for (const catalogFile of candidateCatalogPaths) {
  if (!existsSync(catalogFile)) continue;
  try {
    const entries = loadDeclarativeCatalogFromFile(catalogFile, {
      scenariosDir: process.env.FULLMAGVALID_SCENARIOS_DIR ?? null,
    });
    const syncStats = store.syncDeclarativeCatalog(entries);
    catalogEntries = entries;
    loadedCatalogFile = catalogFile;
    console.log(
      JSON.stringify({
        event: "fullmagvalid.catalog.synced",
        catalogFile,
        hydratedPackages: catalogEntries.filter(
          (e) => e.package_files && Object.keys(e.package_files).length > 0,
        ).length,
        ...syncStats,
      }),
    );
    break;
  } catch (err) {
    console.error(
      JSON.stringify({
        event: "fullmagvalid.catalog.load_error",
        catalogFile,
        message: err instanceof Error ? err.message : String(err),
      }),
    );
  }
}

const hubUpdater = new HubUpdaterController({
  store,
  repo: config.githubRemote.repo,
  config: config.hubUpdater,
  serverStartedAt,
});

// Single shared GitHubRemoteSync instance for background polling, /api/remote/status, and /api/remote/sync
const remoteSync = new GitHubRemoteSync({
  store,
  config: config.githubRemote,
  extraDiffRefName: config.hubUpdater.targetBranch,
  getExtraDiffBaseShas: () => hubUpdater.getUpdateDiffBaseShas(),
  resolveTruncatedDiffViaFastRpc: async (baseSha, headSha) => {
    const rpcRes = await dispatchFastRpcToProvisioner(store, {
      rpcKind: "git_diff_files",
      payload: { base_sha: baseSha, head_sha: headSha },
    });
    const rawFiles = Array.isArray(rpcRes.changed_files)
      ? rpcRes.changed_files
      : Array.isArray(rpcRes.files)
        ? rpcRes.files
        : null;
    return rawFiles ? rawFiles.map((f) => String(f ?? "").trim()).filter(Boolean) : null;
  },
});

const sharedAlertDispatcher = new WebhookAlertDispatcher({
  webhookUrl: config.alertWebhookUrl,
});

const server = createPortalServer({
  store,
  webDistDir: config.webDistDir,
  serverStartedAt,
  workerCredentials: config.workerCredentials,
  provisionerUrl: config.provisionerUrl,
  provisionerToken: config.provisionerToken,
  releaseSigningSecret: config.releaseSigningSecret,
  alertWebhookUrl: config.alertWebhookUrl,
  alertDispatcher: sharedAlertDispatcher,
  catalogFilePath: loadedCatalogFile,
  authMode: config.authMode,
  publicOrigin: config.publicOrigin,
  trustProxy: config.trustProxy,
  githubOAuth: config.githubOAuth,
  githubIssues: config.githubIssues,
  githubRemote: config.githubRemote,
  githubRemoteSync: remoteSync,
  hubUpdater,
  catalogEntries,
});

const reconcileSupervisor = new ReconcileSupervisorLoop({
  store,
  alertDispatcher: sharedAlertDispatcher,
  intervalMs: 30_000,
  suppressPreexistingQuarantineAlerts: true,
});
reconcileSupervisor.start();

let shuttingDown = false;
let remoteSyncTimer: ReturnType<typeof setTimeout> | null = null;

// Background continuous remote HEAD, diff-impact, and GitHub Actions CI artifact syncer
if (remoteSync.configured) {
  const scheduleNextRemoteSync = (delayMs: number) => {
    remoteSyncTimer = setTimeout(async () => {
      try {
        const summary = await remoteSync.syncAll();
        if (summary.errors.length > 0) {
          console.warn(
            JSON.stringify({
              event: "fullmagvalid.remote_sync.partial",
              ...summary,
            }),
          );
        }
        try {
          const autoRes = await hubUpdater.maybeAutoUpdate();
          if (autoRes.triggered) {
            console.log(
              JSON.stringify({
                event: "fullmagvalid.hub_updater.auto_triggered",
                reason: autoRes.reason,
              }),
            );
          }
        } catch (autoErr) {
          console.error(
            JSON.stringify({
              event: "fullmagvalid.hub_updater.auto_error",
              message: autoErr instanceof Error ? autoErr.message : String(autoErr),
            }),
          );
        }
      } catch (err) {
        console.error(
          JSON.stringify({
            event: "fullmagvalid.remote_sync.error",
            message: err instanceof Error ? err.message : String(err),
          }),
        );
      } finally {
        if (!shuttingDown) {
          scheduleNextRemoteSync(config.githubRemote.syncIntervalS * 1000);
        }
      }
    }, delayMs);
    remoteSyncTimer.unref();
  };
  scheduleNextRemoteSync(3_000);
}

// Background scheduler ticker (idempotent logical keys guard against duplicates across restarts).
const scheduleTimer = setInterval(() => {
  try {
    store.tickSchedules();
  } catch (err) {
    console.error(
      JSON.stringify({
        event: "fullmagvalid.portal.scheduler_error",
        message: err instanceof Error ? err.message : String(err),
      }),
    );
  }
}, 15_000);
scheduleTimer.unref();

// Periodic database bloat housekeeping (prunes obsolete commit_diffs, old terminal provision_jobs,
// excess attempt_events, old exploratory attempt_logs, and old passed CI test cases).
const dbHousekeepingTimer = setInterval(() => {
  try {
    const pruned = store.pruneDatabaseBloat();
    const total =
      pruned.commit_diffs_deleted +
      pruned.provision_jobs_deleted +
      pruned.attempt_events_deleted +
      pruned.attempt_logs_deleted +
      pruned.ci_passed_cases_deleted;
    if (total > 0) {
      console.log(JSON.stringify({ event: "fullmagvalid.portal.db_housekeeping", ...pruned }));
    }
  } catch (err) {
    console.error(
      JSON.stringify({
        event: "fullmagvalid.portal.db_housekeeping_error",
        message: err instanceof Error ? err.message : String(err),
      }),
    );
  }
}, 6 * 3600 * 1000);
dbHousekeepingTimer.unref();

server.listen(config.port, config.host, () => {
  console.log(
    JSON.stringify({
      event: "fullmagvalid.portal.listening",
      host: config.host,
      port: config.port,
      dbPath: config.dbPath,
      artifactsDir: config.artifactsDir,
      webDistDir: config.webDistDir,
      authMode: config.authMode,
      publicOrigin: config.publicOrigin,
      githubRemoteConfigured: remoteSync.configured,
      catalogCount: catalogEntries.length,
    }),
  );
});

function shutdown(signal: string): void {
  if (shuttingDown) return;
  shuttingDown = true;
  reconcileSupervisor.stop();
  if (remoteSyncTimer !== null) {
    clearTimeout(remoteSyncTimer);
    remoteSyncTimer = null;
  }
  clearInterval(scheduleTimer);
  clearInterval(dbHousekeepingTimer);
  console.log(JSON.stringify({ event: "fullmagvalid.portal.shutdown", signal }));
  server.close(() => {
    store.close();
    removeOwnedServerLock();
    process.exit(0);
  });
  setTimeout(() => {
    store.close();
    removeOwnedServerLock();
    process.exit(1);
  }, 5000).unref();
}

process.on("exit", () => removeOwnedServerLock());
process.on("SIGINT", () => shutdown("SIGINT"));
process.on("SIGTERM", () => shutdown("SIGTERM"));
