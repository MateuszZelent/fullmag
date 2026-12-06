import path from "node:path";
import { fileURLToPath } from "node:url";

import type { WorkerCredentialBinding } from "@testlab/contracts";
import { TestLabStore } from "@testlab/orchestration";

import { createPortalServer } from "./server.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));

function loadWorkerCredentialsFromEnv(): WorkerCredentialBinding[] {
  const credentials: WorkerCredentialBinding[] = [];

  const rawJson = process.env.TESTLAB_WORKER_CREDENTIALS_JSON?.trim();
  if (rawJson) {
    const parsed = JSON.parse(rawJson) as unknown;
    if (!Array.isArray(parsed)) {
      throw new Error("TESTLAB_WORKER_CREDENTIALS_JSON must be a JSON array of worker credential bindings.");
    }
    for (const item of parsed) {
      if (item && typeof item === "object") {
        const rec = item as Record<string, unknown>;
        if (
          typeof rec.token === "string" &&
          rec.token.trim().length > 0 &&
          typeof rec.worker_id === "string" &&
          (rec.worker_type === "runner-solver" || rec.worker_type === "runner-ui")
        ) {
          credentials.push({
            token: rec.token.trim(),
            worker_id: rec.worker_id.trim(),
            worker_type: rec.worker_type,
            allowed_environment_ids: Array.isArray(rec.allowed_environment_ids)
              ? rec.allowed_environment_ids.map(String)
              : [],
          });
        }
      }
    }
  }

  const solverToken = process.env.TESTLAB_SOLVER_WORKER_TOKEN?.trim();
  if (solverToken) {
    const solverId = process.env.TESTLAB_SOLVER_WORKER_ID?.trim() || "runner-solver-1";
    const solverEnvs = (
      process.env.TESTLAB_SOLVER_WORKER_ENVS ?? "env-solver-cpu,env-solver-gpu,env-fullmag-solver"
    )
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    credentials.push({
      token: solverToken,
      worker_id: solverId,
      worker_type: "runner-solver",
      allowed_environment_ids: solverEnvs,
    });
  }

  const uiToken = process.env.TESTLAB_UI_WORKER_TOKEN?.trim();
  if (uiToken) {
    const uiId = process.env.TESTLAB_UI_WORKER_ID?.trim() || "runner-ui-1";
    const uiEnvs = (process.env.TESTLAB_UI_WORKER_ENVS ?? "env-app-ui,env-fullmag-ui")
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    credentials.push({
      token: uiToken,
      worker_id: uiId,
      worker_type: "runner-ui",
      allowed_environment_ids: uiEnvs,
    });
  }

  return credentials;
}

const host = process.env.TESTLAB_HOST ?? "0.0.0.0";
const port = Number(process.env.TESTLAB_PORT ?? "8080");
const dbPath = process.env.TESTLAB_DB_PATH ?? "/var/lib/testlab/db/testlab.sqlite";
const artifactsDir = process.env.TESTLAB_ARTIFACTS_DIR ?? "/var/lib/testlab/artifacts";
const webDistDir =
  process.env.TESTLAB_WEB_DIST_DIR ?? path.resolve(__dirname, "../../web/dist");
const provisionerUrl = process.env.TESTLAB_PROVISIONER_URL?.trim() || null;
const provisionerToken = process.env.TESTLAB_PROVISIONER_TOKEN?.trim() || null;
const workerCredentials = loadWorkerCredentialsFromEnv();

const store = new TestLabStore({ dbPath, artifactsDir });
const server = createPortalServer({
  store,
  webDistDir,
  workerCredentials,
  provisionerUrl,
  provisionerToken,
});

// Background scheduler ticker (idempotent logical keys guard against duplicates across restarts).
const scheduleTimer = setInterval(() => {
  try {
    store.tickSchedules();
  } catch (err) {
    console.error(
      JSON.stringify({
        event: "testlab.portal.scheduler_error",
        message: err instanceof Error ? err.message : String(err),
      }),
    );
  }
}, 15_000);
scheduleTimer.unref();

server.listen(port, host, () => {
  console.log(
    JSON.stringify({
      event: "testlab.portal.listening",
      host,
      port,
      dbPath,
      artifactsDir,
      webDistDir,
    }),
  );
});

let shuttingDown = false;
function shutdown(signal: string): void {
  if (shuttingDown) return;
  shuttingDown = true;
  console.log(JSON.stringify({ event: "testlab.portal.shutdown", signal }));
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
