import { WorkerProtocolClient } from "./index.js";

const portalUrl = process.env.TESTLAB_PORTAL_URL ?? "http://portal:8080";
const workerType =
  process.env.TESTLAB_WORKER_TYPE === "runner-ui" ? "runner-ui" : "runner-solver";
const workerId =
  process.env.TESTLAB_WORKER_ID ?? `${workerType}-${process.pid}`;
const workerToken = process.env.TESTLAB_WORKER_TOKEN || undefined;

const client = new WorkerProtocolClient({ baseUrl: portalUrl, workerToken });

async function heartbeat(): Promise<void> {
  try {
    await client.register({
      worker_id: workerId,
      worker_type: workerType,
      supported_modes: workerType === "runner-ui" ? ["ui"] : ["solver_headless"],
      capabilities:
        workerType === "runner-ui"
          ? ["contract-v1", "playwright-stage2-ready"]
          : ["contract-v1", "solver-adapter-stage2-ready"],
    });
  } catch (error) {
    console.error(
      JSON.stringify({
        event: "testlab.worker.heartbeat_error",
        workerId,
        workerType,
        error: error instanceof Error ? error.message : String(error),
      }),
    );
  }
}

console.log(
  JSON.stringify({
    event: "testlab.worker.standby_started",
    workerId,
    workerType,
    portalUrl,
    note: "Stage 1 worker standby registration active; execution adapters arrive in Stage 2.",
  }),
);

void heartbeat();
const interval = setInterval(() => void heartbeat(), 20_000);

process.on("SIGTERM", () => {
  clearInterval(interval);
  process.exit(0);
});
process.on("SIGINT", () => {
  clearInterval(interval);
  process.exit(0);
});
