import path from "node:path";

import type { WorkerCredentialBinding } from "@testlab/contracts";

export type PortalAuthMode = "disabled" | "github_oauth";

export interface GitHubOAuthConfig {
  readonly clientId: string;
  readonly clientSecret: string;
  readonly repo: string;
  readonly allowedUsers: readonly string[];
  readonly adminUsers?: readonly string[];
  readonly sessionSecret: string;
  readonly sessionTtlSeconds: number;
}

export interface GitHubIssuesConfig {
  readonly token: string;
  readonly repo: string;
  readonly autoBranches: readonly string[];
  readonly autoCloseOnPass: boolean;
  readonly labels: readonly string[];
}

export interface GitHubRemoteConfig {
  readonly repo: string;
  readonly token: string | null;
  readonly syncIntervalS: number;
}

export interface HubUpdaterConfig {
  readonly enabled: boolean;
  readonly taskName: string | null;
  readonly dataRoot: string | null;
  readonly appDir: string | null;
  readonly targetBranch: string;
  readonly buildFilePath: string;
  readonly statusFilePath: string;
  readonly settingsFilePath: string;
  readonly logFilePath: string;
}

export interface PortalRuntimeConfig {
  readonly host: string;
  readonly port: number;
  readonly dbPath: string;
  readonly artifactsDir: string;
  readonly webDistDir: string;
  readonly catalogPath: string | null;
  readonly provisionerUrl: string | null;
  readonly provisionerToken: string | null;
  readonly releaseSigningSecret: string | null;
  readonly alertWebhookUrl: string | null;
  readonly workerCredentials: readonly WorkerCredentialBinding[];
  readonly publicOrigin: string | null;
  readonly authMode: PortalAuthMode;
  readonly trustProxy: boolean;
  readonly githubOAuth: GitHubOAuthConfig | null;
  readonly githubIssues: GitHubIssuesConfig | null;
  readonly githubRemote: GitHubRemoteConfig;
  readonly hubUpdater: HubUpdaterConfig;
}

export function readEnv(
  env: Record<string, string | undefined>,
  primary: string,
  fallback?: string,
): string | undefined {
  const first = env[primary]?.trim();
  if (first && first.length > 0) return first;
  if (fallback) {
    const second = env[fallback]?.trim();
    if (second && second.length > 0) return second;
  }
  return undefined;
}

export function loadWorkerCredentialsFromEnv(
  env: Record<string, string | undefined>,
): WorkerCredentialBinding[] {
  const credentials: WorkerCredentialBinding[] = [];

  const rawJson = readEnv(env, "FULLMAGVALID_WORKER_CREDENTIALS_JSON", "TESTLAB_WORKER_CREDENTIALS_JSON");
  if (rawJson) {
    const parsed = JSON.parse(rawJson) as unknown;
    if (!Array.isArray(parsed)) {
      throw new Error("FULLMAGVALID_WORKER_CREDENTIALS_JSON must be a JSON array of worker credential bindings.");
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

  const solverToken = readEnv(env, "FULLMAGVALID_SOLVER_WORKER_TOKEN", "TESTLAB_SOLVER_WORKER_TOKEN");
  if (solverToken) {
    const solverId = readEnv(env, "FULLMAGVALID_SOLVER_WORKER_ID", "TESTLAB_SOLVER_WORKER_ID") ?? "runner-solver-1";
    const solverEnvs = (
      readEnv(env, "FULLMAGVALID_SOLVER_WORKER_ENVS", "TESTLAB_SOLVER_WORKER_ENVS") ??
      "env-solver-cpu,env-solver-gpu,env-fullmag-solver,env-fullmag-solver-gpu,env-fullmag-repo-unit,env-mumax3-oracle"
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

  const uiToken = readEnv(env, "FULLMAGVALID_UI_WORKER_TOKEN", "TESTLAB_UI_WORKER_TOKEN");
  if (uiToken) {
    const uiId = readEnv(env, "FULLMAGVALID_UI_WORKER_ID", "TESTLAB_UI_WORKER_ID") ?? "runner-ui-1";
    const uiEnvs = (
      readEnv(env, "FULLMAGVALID_UI_WORKER_ENVS", "TESTLAB_UI_WORKER_ENVS") ??
      "env-app-ui,env-fullmag-ui"
    )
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

function normalizeOrigin(raw: string | undefined): string | null {
  if (!raw) return null;
  const trimmed = raw.trim().replace(/\/+$/, "");
  if (!trimmed) return null;
  const parsed = new URL(trimmed);
  return parsed.origin;
}

function assertNotPlaceholder(name: string, value: string | undefined): void {
  if (value && value.startsWith("REPLACE_WITH_")) {
    throw new Error(`${name} still contains a placeholder value ('${value.slice(0, 24)}...').`);
  }
}

export function loadPortalConfig(
  env: Record<string, string | undefined> = process.env,
  defaultWebDistDir?: string,
): PortalRuntimeConfig {
  const host = readEnv(env, "FULLMAGVALID_HOST", "TESTLAB_HOST") ?? "0.0.0.0";
  const portRaw = readEnv(env, "FULLMAGVALID_PORT", "TESTLAB_PORT") ?? "8080";
  const port = Number(portRaw);
  if (!Number.isInteger(port) || port < 0 || port > 65535) {
    throw new Error(`Invalid FULLMAGVALID_PORT: ${portRaw}`);
  }

  const dbPath =
    readEnv(env, "FULLMAGVALID_DB_PATH", "TESTLAB_DB_PATH") ?? "/var/lib/testlab/db/testlab.sqlite";
  const artifactsDir =
    readEnv(env, "FULLMAGVALID_ARTIFACTS_DIR", "TESTLAB_ARTIFACTS_DIR") ?? "/var/lib/testlab/artifacts";
  const webDistDir =
    readEnv(env, "FULLMAGVALID_WEB_DIST_DIR", "TESTLAB_WEB_DIST_DIR") ??
    defaultWebDistDir ??
    path.resolve(process.cwd(), "portal/web/dist");
  const provisionerUrl = readEnv(env, "FULLMAGVALID_PROVISIONER_URL", "TESTLAB_PROVISIONER_URL") ?? null;
  const rawProvisionerToken =
    readEnv(env, "FULLMAGVALID_PROVISIONER_TOKEN", "TESTLAB_PROVISIONER_TOKEN") ?? null;
  if (rawProvisionerToken?.startsWith("REPLACE_WITH_")) {
    throw new Error("FULLMAGVALID_PROVISIONER_TOKEN still contains a placeholder value.");
  }
  const provisionerToken = rawProvisionerToken;
  const rawReleaseSigningSecret = readEnv(
    env,
    "FULLMAGVALID_RELEASE_SIGNING_KEY",
    "TESTLAB_RELEASE_SIGNING_KEY",
  );
  assertNotPlaceholder("FULLMAGVALID_RELEASE_SIGNING_KEY", rawReleaseSigningSecret);
  const releaseSigningSecret = rawReleaseSigningSecret ?? null;
  const rawAlertWebhookUrl = readEnv(
    env,
    "FULLMAGVALID_ALERT_WEBHOOK_URL",
    "TESTLAB_ALERT_WEBHOOK_URL",
  );
  assertNotPlaceholder("FULLMAGVALID_ALERT_WEBHOOK_URL", rawAlertWebhookUrl);
  const alertWebhookUrl = rawAlertWebhookUrl ?? null;
  const publicOrigin = normalizeOrigin(readEnv(env, "FULLMAGVALID_PUBLIC_ORIGIN"));
  const trustProxy =
    readEnv(env, "FULLMAGVALID_TRUST_PROXY") === "1" ||
    readEnv(env, "FULLMAGVALID_TRUST_PROXY")?.toLowerCase() === "true";

  const rawAuthMode = (readEnv(env, "FULLMAGVALID_AUTH_MODE") ?? "disabled").toLowerCase();
  if (rawAuthMode !== "disabled" && rawAuthMode !== "github_oauth") {
    throw new Error(`Unsupported FULLMAGVALID_AUTH_MODE '${rawAuthMode}'. Expected 'disabled' or 'github_oauth'.`);
  }
  const authMode: PortalAuthMode = rawAuthMode;
  const repo = readEnv(env, "FULLMAGVALID_GITHUB_REPO") ?? "MateuszZelent/fullmag";

  let githubOAuth: GitHubOAuthConfig | null = null;
  if (authMode === "github_oauth") {
    const clientId = readEnv(env, "FULLMAGVALID_GITHUB_CLIENT_ID");
    const clientSecret = readEnv(env, "FULLMAGVALID_GITHUB_CLIENT_SECRET");
    const sessionSecret = readEnv(env, "FULLMAGVALID_SESSION_SECRET");
    assertNotPlaceholder("FULLMAGVALID_GITHUB_CLIENT_ID", clientId);
    assertNotPlaceholder("FULLMAGVALID_GITHUB_CLIENT_SECRET", clientSecret);
    assertNotPlaceholder("FULLMAGVALID_SESSION_SECRET", sessionSecret);
    if (!clientId || !clientSecret) {
      throw new Error(
        "FULLMAGVALID_AUTH_MODE=github_oauth requires FULLMAGVALID_GITHUB_CLIENT_ID and FULLMAGVALID_GITHUB_CLIENT_SECRET.",
      );
    }
    if (!sessionSecret || sessionSecret.length < 32) {
      throw new Error(
        "FULLMAGVALID_AUTH_MODE=github_oauth requires FULLMAGVALID_SESSION_SECRET (at least 32 characters).",
      );
    }
    if (!publicOrigin) {
      throw new Error(
        "FULLMAGVALID_AUTH_MODE=github_oauth requires FULLMAGVALID_PUBLIC_ORIGIN (e.g. https://valid.fullmag.mzelent.pl:8443).",
      );
    }
    const allowedUsers = (readEnv(env, "FULLMAGVALID_GITHUB_ALLOWED_USERS") ?? "")
      .split(",")
      .map((s) => s.trim().toLowerCase())
      .filter(Boolean);
    const adminUsers = Array.from(
      new Set(
        (readEnv(env, "FULLMAGVALID_ADMIN_USERS", "TESTLAB_ADMIN_USERS") ?? "")
          .split(",")
          .map((s) => s.trim().toLowerCase())
          .filter(Boolean),
      ),
    );
    const ttlRaw = Number(readEnv(env, "FULLMAGVALID_SESSION_TTL_SECONDS") ?? String(7 * 24 * 3600));
    const sessionTtlSeconds = Number.isFinite(ttlRaw) && ttlRaw >= 300 ? Math.floor(ttlRaw) : 7 * 24 * 3600;
    githubOAuth = {
      clientId,
      clientSecret,
      repo,
      allowedUsers,
      adminUsers,
      sessionSecret,
      sessionTtlSeconds,
    };
  }

  const issuesToken = readEnv(env, "FULLMAGVALID_GITHUB_ISSUES_TOKEN");
  assertNotPlaceholder("FULLMAGVALID_GITHUB_ISSUES_TOKEN", issuesToken);
  const readToken = readEnv(env, "FULLMAGVALID_GITHUB_READ_TOKEN");
  assertNotPlaceholder("FULLMAGVALID_GITHUB_READ_TOKEN", readToken);
  const syncIntervalRaw = Number(readEnv(env, "FULLMAGVALID_REMOTE_SYNC_INTERVAL_S") ?? "60");
  const syncIntervalS =
    Number.isFinite(syncIntervalRaw) && syncIntervalRaw >= 15 && syncIntervalRaw <= 3600
      ? Math.floor(syncIntervalRaw)
      : 60;
  const catalogPath = readEnv(env, "FULLMAGVALID_CATALOG_PATH") ?? null;

  const githubIssues: GitHubIssuesConfig | null = issuesToken
    ? {
        token: issuesToken,
        repo,
        autoBranches: (readEnv(env, "FULLMAGVALID_GH_AUTO_BRANCHES") ?? "master,main")
          .split(",")
          .map((s) => s.trim())
          .filter(Boolean),
        autoCloseOnPass:
          readEnv(env, "FULLMAGVALID_GH_AUTO_CLOSE") === "1" ||
          readEnv(env, "FULLMAGVALID_GH_AUTO_CLOSE")?.toLowerCase() === "true",
        labels: (readEnv(env, "FULLMAGVALID_GH_ISSUE_LABELS") ?? "fullmagvalid,regression")
          .split(",")
          .map((s) => s.trim())
          .filter(Boolean),
      }
    : null;

  const githubRemote: GitHubRemoteConfig = {
    repo,
    token: readToken ?? issuesToken ?? null,
    syncIntervalS,
  };

  const updaterTaskNameRaw = readEnv(env, "FULLMAGVALID_UPDATER_TASK_NAME") ?? null;
  const updaterDataRoot = readEnv(env, "FULLMAGVALID_DATA_ROOT") ?? path.dirname(path.dirname(dbPath));
  const updaterAppDir = readEnv(env, "FULLMAGVALID_APP_DIR") ?? path.resolve(webDistDir, "../..");
  const rawUpdateBranch = readEnv(env, "FULLMAGVALID_HUB_UPDATE_BRANCH") ?? "master";
  const targetBranch = /^[a-zA-Z0-9._/-]+$/.test(rawUpdateBranch) ? rawUpdateBranch : "master";
  const updaterEnabledFlag = readEnv(env, "FULLMAGVALID_HUB_UPDATER_ENABLED");
  const updaterEnabled =
    updaterEnabledFlag === "1" ||
    updaterEnabledFlag?.toLowerCase() === "true" ||
    Boolean(updaterTaskNameRaw);

  const hubUpdater: HubUpdaterConfig = {
    enabled: updaterEnabled,
    taskName: updaterTaskNameRaw,
    dataRoot: updaterDataRoot,
    appDir: updaterAppDir,
    targetBranch,
    buildFilePath:
      readEnv(env, "FULLMAGVALID_HUB_BUILD_FILE") ?? path.join(updaterAppDir, ".hub-build.json"),
    statusFilePath:
      readEnv(env, "FULLMAGVALID_HUB_UPDATE_STATUS_FILE") ??
      path.join(path.dirname(dbPath), "update-status.json"),
    settingsFilePath:
      readEnv(env, "FULLMAGVALID_HUB_UPDATE_SETTINGS_FILE") ??
      path.join(path.dirname(dbPath), "update-settings.json"),
    logFilePath:
      readEnv(env, "FULLMAGVALID_HUB_UPDATE_LOG_FILE") ??
      path.join(updaterDataRoot, "logs", "updater.log"),
  };

  return {
    host,
    port,
    dbPath,
    artifactsDir,
    webDistDir,
    catalogPath,
    provisionerUrl,
    provisionerToken,
    releaseSigningSecret,
    alertWebhookUrl,
    workerCredentials: loadWorkerCredentialsFromEnv(env),
    publicOrigin,
    authMode,
    trustProxy,
    githubOAuth,
    githubIssues,
    githubRemote,
    hubUpdater,
  };
}
