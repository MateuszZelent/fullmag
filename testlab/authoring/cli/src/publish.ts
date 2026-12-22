import { execFileSync } from "node:child_process";

import type {
  AuthoringClientId,
  ScenarioDetailRecord,
  ScenarioVersionRecord,
} from "@testlab/contracts";

import { createAuthenticatedHubClient } from "./auth-client.js";
import { validateScenarioDirectory } from "./validate.js";

export interface PublishOptions {
  readonly portalUrl?: string;
  readonly hubUrl?: string;
  readonly token?: string | null;
  readonly fetchImpl?: typeof fetch;
  readonly revision?: string | null;
  readonly sessionId?: string | null;
  readonly clientId?: AuthoringClientId;
  readonly author?: string;
  readonly idempotencyKey?: string | null;
  readonly allowDirNameMismatch?: boolean;
  readonly publishCandidate?: boolean;
}

export interface PublishResult {
  readonly ok: boolean;
  readonly scenario_id: string;
  readonly version_id: string;
  readonly qualification_status: string;
  readonly package_sha256: string;
  readonly card_url: string;
  readonly client_id: AuthoringClientId;
  readonly reused: boolean;
  readonly scenario: ScenarioDetailRecord;
  readonly version: ScenarioVersionRecord;
}

function detectGitRevision(cwd: string): string | null {
  try {
    const rev = execFileSync("git", ["rev-parse", "HEAD"], {
      cwd,
      stdio: ["ignore", "pipe", "ignore"],
      timeout: 3000,
    })
      .toString("utf8")
      .trim();
    return rev.length >= 7 ? rev : null;
  } catch {
    return null;
  }
}

export async function publishScenarioDirectory(
  dirPath: string,
  options: PublishOptions,
): Promise<PublishResult> {
  const validation = validateScenarioDirectory(dirPath, {
    allowDirNameMismatch: options.allowDirNameMismatch,
  });
  if (
    !validation.ok ||
    !validation.manifest ||
    !validation.manifest_yaml ||
    !validation.entrypoint_source
  ) {
    const details = validation.errors
      .map((e) => `${e.field}: [${e.code}] ${e.message}`)
      .join("; ");
    throw new Error(`Walidacja pakietu przed publikacją nie powiodła się: ${details}`);
  }

  const rawHubUrl = (options.hubUrl ?? options.portalUrl ?? "").trim();
  if (!rawHubUrl) {
    throw new Error("HUB_URL_REQUIRED: publishScenarioDirectory requires hubUrl or portalUrl.");
  }

  const hubClient = createAuthenticatedHubClient({
    hubUrl: rawHubUrl,
    token: options.token,
    fetchImpl: options.fetchImpl,
  });

  const baseUrl = hubClient.hubUrl;
  const manifest = validation.manifest;
  const clientId: AuthoringClientId = options.clientId ?? "codex";
  const author = options.author?.trim() || clientId;
  const sourceCommit = options.revision?.trim() || detectGitRevision(validation.directory);
  const idempotencyKey =
    options.idempotencyKey?.trim() ||
    `pub-${clientId}-${manifest.scenario_id}-${validation.package_sha256?.slice(0, 16)}`;

  const extraPackageFiles = validation.package_files ?? {
    [manifest.entrypoint]: validation.entrypoint_source,
    ...(validation.fixtures ?? {}),
  };
  const completePackageFiles: Record<string, string> = {
    "scenario.yaml": validation.manifest_yaml,
    ...extraPackageFiles,
  };

  const payload = {
    scenario_id: manifest.scenario_id,
    title: manifest.title,
    goal: manifest.goal ?? manifest.title,
    author,
    mode: manifest.mode,
    ...(manifest.mode === "ui" ? { ui_scope: manifest.ui_scope } : {}),
    ...(manifest.webgl_profile !== undefined ? { webgl_profile: manifest.webgl_profile } : {}),
    ...(manifest.ui_seed !== undefined ? { ui_seed: manifest.ui_seed } : {}),
    ...(manifest.ui_stages !== undefined ? { ui_stages: manifest.ui_stages } : {}),
    ...(manifest.ui_guardian_policy !== undefined
      ? { ui_guardian_policy: manifest.ui_guardian_policy }
      : {}),
    ...(manifest.mode === "solver_headless" && extraPackageFiles["reference.mx3"] !== undefined
      ? { source_kind: "mx3" as const }
      : {}),
    entrypoint: manifest.entrypoint,
    target: manifest.target,
    profile: manifest.profile,
    timeout_s: manifest.timeout_s,
    inputs: manifest.inputs,
    ...(manifest.default_sweep ? { default_sweep: manifest.default_sweep } : {}),
    steps: manifest.steps,
    assertions: manifest.assertions,
    source_commit: sourceCommit,
    authoring_session_id: options.sessionId ?? null,
    entrypoint_source: validation.entrypoint_source,
    fixtures: validation.fixtures ?? {},
    package_files: completePackageFiles,
    publish_candidate: options.publishCandidate ?? true,
    client_id: clientId,
  };

  const checkRes = await hubClient.fetch(
    `/api/scenarios/${encodeURIComponent(manifest.scenario_id)}`,
  );
  const exists = checkRes.status === 200;
  const targetEndpoint = exists
    ? `/api/scenarios/${encodeURIComponent(manifest.scenario_id)}/versions`
    : `/api/scenarios`;

  const publishRes = await hubClient.requestJson<Record<string, unknown>>(
    "POST",
    targetEndpoint,
    payload,
    {
      "Idempotency-Key": idempotencyKey,
    },
  );

  if (!publishRes.ok) {
    throw new Error(
      `Publikacja w portalu nie powiodła się (HTTP ${publishRes.status}): ${String(
        publishRes.data.error ?? JSON.stringify(publishRes.data),
      )}`,
    );
  }

  const body = publishRes.data;
  const scenario = body.scenario as ScenarioDetailRecord;
  const version = (body.version as ScenarioVersionRecord | undefined) ?? scenario.latest_version;
  const relativeCardUrl =
    typeof body.card_url === "string"
      ? body.card_url
      : `/?scenario=${encodeURIComponent(scenario.scenario_id)}&version=${encodeURIComponent(version.version_id)}`;

  return {
    ok: true,
    scenario_id: scenario.scenario_id,
    version_id: version.version_id,
    qualification_status: version.qualification_status,
    package_sha256: version.package_sha256,
    card_url: `${baseUrl}${relativeCardUrl}`,
    client_id: clientId,
    reused: body.reused === true,
    scenario,
    version,
  };
}
