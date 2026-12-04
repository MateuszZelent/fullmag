import path from "node:path";
import { fileURLToPath } from "node:url";

import { TestLabStore } from "@testlab/orchestration";

import { createPortalServer } from "./server.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));

const host = process.env.TESTLAB_HOST ?? "0.0.0.0";
const port = Number(process.env.TESTLAB_PORT ?? "8080");
const dbPath = process.env.TESTLAB_DB_PATH ?? "/var/lib/testlab/db/testlab.sqlite";
const artifactsDir = process.env.TESTLAB_ARTIFACTS_DIR ?? "/var/lib/testlab/artifacts";
const webDistDir =
  process.env.TESTLAB_WEB_DIST_DIR ?? path.resolve(__dirname, "../../web/dist");
const workerToken = process.env.TESTLAB_WORKER_TOKEN || null;

const store = new TestLabStore({ dbPath, artifactsDir });
const server = createPortalServer({
  store,
  webDistDir,
  workerToken,
});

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
