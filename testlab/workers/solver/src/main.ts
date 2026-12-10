import { createSolverRunnerLoop } from "./index.js";

const portalUrl =
  process.env.FULLMAGVALID_HUB_URL ?? process.env.TESTLAB_PORTAL_URL ?? "http://portal:8080";
const workerId =
  process.env.FULLMAGVALID_WORKER_ID?.trim() ||
  process.env.TESTLAB_WORKER_ID?.trim() ||
  `runner-solver-${process.pid}`;
const workerToken =
  process.env.FULLMAGVALID_WORKER_TOKEN?.trim() ||
  process.env.TESTLAB_WORKER_TOKEN?.trim() ||
  undefined;
if (portalUrl.startsWith("https://") && !workerToken) {
  console.error("FATAL: FULLMAGVALID_WORKER_TOKEN is required when connecting to an HTTPS FullMagValid Hub.");
  process.exit(1);
}
const pollIntervalMs = Number(
  process.env.FULLMAGVALID_POLL_INTERVAL_MS ?? process.env.TESTLAB_POLL_INTERVAL_MS ?? "1200",
);
const envIdsRaw =
  process.env.FULLMAGVALID_ENVIRONMENT_IDS ?? process.env.TESTLAB_ENVIRONMENT_IDS ?? "";
const environmentIds = envIdsRaw
  .split(",")
  .map((v) => v.trim())
  .filter((v) => v.length > 0);

const maxConcurrencyRaw = Number(
  process.env.FULLMAGVALID_MAX_CONCURRENCY ?? process.env.TESTLAB_MAX_CONCURRENCY ?? "",
);
const maxConcurrency =
  Number.isFinite(maxConcurrencyRaw) && maxConcurrencyRaw >= 1
    ? Math.floor(maxConcurrencyRaw)
    : undefined;
const nodeId = process.env.FULLMAGVALID_NODE_ID?.trim() || undefined;

const loop = createSolverRunnerLoop({
  baseUrl: portalUrl,
  workerId,
  workerToken,
  nodeId,
  environmentIds: environmentIds.length > 0 ? environmentIds : undefined,
  maxConcurrency,
  pollIntervalMs: Number.isFinite(pollIntervalMs) ? pollIntervalMs : 1200,
});

process.on("SIGTERM", () => {
  loop.stop();
});
process.on("SIGINT", () => {
  loop.stop();
});

await loop.start();
