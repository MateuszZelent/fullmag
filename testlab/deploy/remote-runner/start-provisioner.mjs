#!/usr/bin/env node
/**
 * Host-side launcher for fullmag-provisioner (used by systemd --user on Linux/WSL workstations).
 * Reads FULLMAGVALID_PROVISIONER_TOKEN from an operator-owned env file without exposing it in ps args.
 */
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "../../..");

function loadEnvFile(filePath, allowedKeys) {
  if (!filePath || !existsSync(filePath)) return;
  const raw = readFileSync(filePath, "utf8");
  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const eq = trimmed.indexOf("=");
    if (eq <= 0) continue;
    const key = trimmed.slice(0, eq).trim();
    if (allowedKeys && !allowedKeys.has(key)) continue;
    if (process.env[key]) continue;
    let val = trimmed.slice(eq + 1).trim();
    if (
      (val.startsWith('"') && val.endsWith('"')) ||
      (val.startsWith("'") && val.endsWith("'"))
    ) {
      val = val.slice(1, -1);
    }
    if (val) process.env[key] = val;
  }
}

const runnerEnvPath = process.env.FMV_RUNNER_ENV_FILE || path.join(__dirname, ".env");
loadEnvFile(
  runnerEnvPath,
  new Set([
    "FULLMAGVALID_HUB_URL",
    "FULLMAGVALID_PROVISIONER_TOKEN",
    "FULLMAGVALID_NODE_ID",
    "FMV_NODE_ID",
    "FMV_PROVISIONER_ENV_FILE",
    "FULLMAG_PROVISIONER_MAX_SLOTS",
    "FULLMAG_PROVISIONER_SLOT_IDLE_TTL_S",
    "FULLMAGVALID_SLOT_IDLE_TTL_S",
    "FULLMAG_PROVISIONER_MAX_BUILT_VERSIONS",
    "FULLMAG_PROVISIONER_MAX_BUILT_BYTES",
    "FULLMAG_PROVISIONER_BUILD_INVENTORY_POLL_MS",
  ]),
);
if (!process.env.FULLMAGVALID_NODE_ID && process.env.FMV_NODE_ID) {
  process.env.FULLMAGVALID_NODE_ID = process.env.FMV_NODE_ID;
}

const hubEnvPath = process.env.FMV_PROVISIONER_ENV_FILE || "/mnt/f/FullMagValid/fullmagvalid.env";
loadEnvFile(hubEnvPath, new Set(["FULLMAGVALID_PROVISIONER_TOKEN", "FULLMAGVALID_HUB_URL"]));

if (!process.env.FULLMAGVALID_PROVISIONER_TOKEN) {
  console.error(
    `FATAL: FULLMAGVALID_PROVISIONER_TOKEN not found in process env, ${runnerEnvPath}, or ${hubEnvPath}.`,
  );
  process.exit(1);
}

process.env.FULLMAGVALID_HUB_URL = process.env.FULLMAGVALID_HUB_URL || "https://valid.fullmag.mzelent.pl:8443";
process.env.FULLMAG_MAIN_REPO = process.env.FULLMAG_MAIN_REPO || repoRoot;
process.env.FULLMAGVALID_RUNNER_SOLVER_CONTAINER =
  process.env.FULLMAGVALID_RUNNER_SOLVER_CONTAINER || "fullmagvalid-remote-runner-runner-solver-1";
process.env.FULLMAGVALID_RUNNER_UI_CONTAINER =
  process.env.FULLMAGVALID_RUNNER_UI_CONTAINER || "fullmagvalid-remote-runner-runner-ui-1";

const { runProvisioner } = await import("../../adapters/fullmag-provisioner/server.mjs");
await runProvisioner();
