import path from "node:path";
import { fileURLToPath } from "node:url";

import { TestLabStore } from "@testlab/orchestration";

import { loadPortalConfig } from "./config.js";
import { createPortalServer } from "./server.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const config = loadPortalConfig(process.env, path.resolve(__dirname, "../../web/dist"));

const store = new TestLabStore({ dbPath: config.dbPath, artifactsDir: config.artifactsDir });
const server = createPortalServer({
  store,
  webDistDir: config.webDistDir,
  workerCredentials: config.workerCredentials,
  provisionerUrl: config.provisionerUrl,
  provisionerToken: config.provisionerToken,
  authMode: config.authMode,
  publicOrigin: config.publicOrigin,
  trustProxy: config.trustProxy,
  githubOAuth: config.githubOAuth,
  githubIssues: config.githubIssues,
});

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
    }),
  );
});

let shuttingDown = false;
function shutdown(signal: string): void {
  if (shuttingDown) return;
  shuttingDown = true;
  console.log(JSON.stringify({ event: "fullmagvalid.portal.shutdown", signal }));
  server.close(() => {
    store.close();
    process.exit(0);
  });
  setTimeout(() => {
    store.close();
    process.exit(1);
  }, 5000).unref();
}

process.on("SIGINT", () => shutdown("SIGINT"));
process.on("SIGTERM", () => shutdown("SIGTERM"));
