import { execFileSync } from "node:child_process";

import type { AuthoringClientId, ScenarioDetailRecord, ScenarioVersionRecord } from "@testlab/contracts";

import { validateScenarioDirectory } from "./validate.js";

export interface PublishOptions {
  readonly portalUrl: string;
  readonly revision?: string | null;
  readonly sessionId?: string | null;
  readonly clientId?: AuthoringClientId;
  readonly author?: string;
  readonly idempotencyKey?: string | null;
  readonly allowDirNameMismatch?: boolean;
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
  if (!validation.ok || !validation.manifest || !validation.entrypoint_source) {
    const details = validation.errors.map((e) => `${e.field}: [${e.code}] ${e.message}`).join("; ");
    throw new Error(`Walidacja pakietu przed publikacją nie powiodła się: ${details}`);
  }

  const baseUrl = options.portalUrl.replace(/\/+$/, "");
  const manifest = validation.manifest;
  const clientId: AuthoringClientId = options.clientId ?? "codex";
  const author = options.author?.trim() || clientId;
  const sourceCommit = options.revision?.trim() || detectGitRevision(validation.directory);
  const idempotencyKey =
    options.idempotencyKey?.trim() ||
    `pub-${clientId}-${manifest.scenario_id}-${validation.package_sha256?.slice(0, 16)}`;

  const payload = {
    scenario_id: manifest.scenario_id,
    title: manifest.title,
    goal: manifest.goal ?? manifest.title,
    author,
    mode: manifest.mode,
    ...(manifest.mode === "ui" ? { ui_scope: manifest.ui_scope } : {}),
    entrypoint: manifest.entrypoint,
    target: manifest.target,
    profile: manifest.profile,
    timeout_s: manifest.timeout_s,
    inputs: manifest.inputs,
    steps: manifest.steps,
    assertions: manifest.assertions,
    source_commit: sourceCommit,
    authoring_session_id: options.sessionId ?? null,
    entrypoint_source: validation.entrypoint_source,
    fixtures: validation.fixtures ?? {},
    publish_candidate: true,
    client_id: clientId,
  };

  // Check if scenario already exists on portal (e.g. operator created a draft in portal UI)
  const checkRes = await fetch(
    `${baseUrl}/api/scenarios/${encodeURIComponent(manifest.scenario_id)}`,
    { headers: { Accept: "application/json" } },
  );

  const exists = checkRes.status === 200;
  const targetEndpoint = exists
    ? `${baseUrl}/api/scenarios/${encodeURIComponent(manifest.scenario_id)}/versions`
    : `${baseUrl}/api/scenarios`;

  const publishRes = await fetch(targetEndpoint, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Accept: "application/json",
      "Idempotency-Key": idempotencyKey,
    },
    body: JSON.stringify(payload),
  });

  const text = await publishRes.text();
  const body = text ? (JSON.parse(text) as Record<string, unknown>) : {};
  if (!publishRes.ok) {
    throw new Error(
      `Publikacja w portalu nie powiodła się (HTTP ${publishRes.status}): ${String(body.error ?? text)}`,
    );
  }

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
