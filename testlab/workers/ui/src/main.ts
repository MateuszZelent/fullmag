import {
  createUiRecorderWorkerLoop,
  createUiRunnerLoop,
  UiWorkerBrowserMutex,
} from "./index.js";

const portalUrl =
  process.env.FULLMAGVALID_HUB_URL ?? process.env.TESTLAB_PORTAL_URL ?? "http://portal:8080";
const workerId =
  process.env.FULLMAGVALID_WORKER_ID?.trim() ||
  process.env.TESTLAB_WORKER_ID?.trim() ||
  `runner-ui-${process.pid}`;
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

const resolvedPollIntervalMs = Number.isFinite(pollIntervalMs) ? pollIntervalMs : 1200;
const browserMutex = new UiWorkerBrowserMutex();

const loop = createUiRunnerLoop({
  baseUrl: portalUrl,
  workerId,
  workerToken,
  environmentIds: environmentIds.length > 0 ? environmentIds : undefined,
  pollIntervalMs: resolvedPollIntervalMs,
  browserMutex,
});

const recorderLoop = createUiRecorderWorkerLoop({
  baseUrl: portalUrl,
  workerId,
  workerToken,
  pollIntervalMs: resolvedPollIntervalMs,
  browserMutex,
});

process.on("SIGTERM", () => {
  loop.stop();
  recorderLoop.stop();
});
process.on("SIGINT", () => {
  loop.stop();
  recorderLoop.stop();
});

await Promise.all([loop.start(), recorderLoop.start()]);
