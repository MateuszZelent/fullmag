import { createSolverRunnerLoop } from "./index.js";

const portalUrl =
  process.env.FULLMAGVALID_HUB_URL ?? process.env.TESTLAB_PORTAL_URL ?? "http://portal:8080";
const workerId =
  process.env.FULLMAGVALID_WORKER_ID ??
  process.env.TESTLAB_WORKER_ID ??
  `runner-solver-${process.pid}`;
const workerToken =
  process.env.FULLMAGVALID_WORKER_TOKEN || process.env.TESTLAB_WORKER_TOKEN || undefined;
const pollIntervalMs = Number(
  process.env.FULLMAGVALID_POLL_INTERVAL_MS ?? process.env.TESTLAB_POLL_INTERVAL_MS ?? "1200",
);
const envIdsRaw =
  process.env.FULLMAGVALID_ENVIRONMENT_IDS ?? process.env.TESTLAB_ENVIRONMENT_IDS ?? "";
const environmentIds = envIdsRaw
  .split(",")
  .map((v) => v.trim())
  .filter((v) => v.length > 0);

const loop = createSolverRunnerLoop({
  baseUrl: portalUrl,
  workerId,
  workerToken,
  environmentIds: environmentIds.length > 0 ? environmentIds : undefined,
  pollIntervalMs: Number.isFinite(pollIntervalMs) ? pollIntervalMs : 1200,
});

process.on("SIGTERM", () => {
  loop.stop();
});
process.on("SIGINT", () => {
  loop.stop();
});

await loop.start();
