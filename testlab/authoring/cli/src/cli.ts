#!/usr/bin/env node
import path from "node:path";

import type { AuthoringClientId, WebGlProfile } from "@testlab/contracts";

import { createAuthenticatedHubClient, pullScenarioPackage } from "./auth-client.js";
import { publishScenarioDirectory } from "./publish.js";
import {
  compileUiScenarioDirectory,
  parseWebGlProfileFlag,
  runModeAUiRecorder,
} from "./ui-record.js";
import { validateScenarioDirectory } from "./validate.js";

function parseFlags(args: string[]): { positional: string[]; flags: Record<string, string> } {
  const positional: string[] = [];
  const flags: Record<string, string> = {};
  for (let i = 0; i < args.length; i += 1) {
    const token = args[i]!;
    if (token.startsWith("--")) {
      const key = token.slice(2);
      const next = args[i + 1];
      if (next !== undefined && !next.startsWith("--")) {
        flags[key] = next;
        i += 1;
      } else {
        flags[key] = "true";
      }
    } else {
      positional.push(token);
    }
  }
  return { positional, flags };
}

function isFlagEnabled(value: string | undefined): boolean {
  return value === "true" || value === "1";
}

async function main(): Promise<void> {
  const [command, ...rest] = process.argv.slice(2);
  const { positional, flags } = parseFlags(rest);
  const hubUrl = (
    flags.hub ??
    flags.portal ??
    process.env.FMV_HUB_URL ??
    process.env.TESTLAB_PORTAL_URL ??
    "http://127.0.0.1:4180"
  ).replace(/\/+$/, "");
  const token = flags.token ?? process.env.FMV_TOKEN ?? undefined;

  if (command === "validate") {
    const dir = positional[0];
    if (!dir) {
      console.error("Użycie: testlab validate <katalog>");
      process.exit(2);
    }
    const res = validateScenarioDirectory(dir, {
      allowDirNameMismatch: isFlagEnabled(flags["allow-dir-mismatch"]),
    });
    console.log(JSON.stringify(res, null, 2));
    process.exit(res.ok ? 0 : 1);
  }

  if (command === "publish") {
    const dir = positional[0];
    if (!dir) {
      console.error(
        "Użycie: testlab publish <katalog> [--hub <url>] [--token <fmv_...>] [--revision <commit>] [--session <id>] [--client <codex|gemini|portal>]",
      );
      process.exit(2);
    }
    const client = (
      flags.client === "gemini"
        ? "gemini"
        : flags.client === "portal"
          ? "portal"
          : "codex"
    ) as AuthoringClientId;
    const result = await publishScenarioDirectory(dir, {
      hubUrl,
      token,
      revision: flags.revision ?? null,
      sessionId: flags.session ?? null,
      clientId: client,
      author: flags.author ?? client,
      idempotencyKey: flags["idempotency-key"] ?? null,
      allowDirNameMismatch: isFlagEnabled(flags["allow-dir-mismatch"]),
    });
    console.log(
      JSON.stringify(
        {
          ok: result.ok,
          scenario_id: result.scenario_id,
          version_id: result.version_id,
          qualification_status: result.qualification_status,
          package_sha256: result.package_sha256,
          card_url: result.card_url,
          client_id: result.client_id,
          reused: result.reused,
        },
        null,
        2,
      ),
    );
    return;
  }

  if (command === "pull" || command === "draft") {
    const scenarioId = positional[0];
    if (!scenarioId) {
      console.error(
        `Użycie: testlab ${command} <scenario_id> [--hub <url>] [--token <fmv_...>] [--out <katalog>] [--version <version_id>]`,
      );
      process.exit(2);
    }
    const outDir = flags.out
      ? command === "draft"
        ? path.join(path.resolve(flags.out), scenarioId)
        : path.resolve(flags.out)
      : path.resolve(scenarioId);
    const client = createAuthenticatedHubClient({ hubUrl, token });
    const pulled = await pullScenarioPackage(client, scenarioId, outDir, {
      versionId: flags.version ?? null,
    });
    console.log(
      JSON.stringify(
        {
          ok: true,
          scenario_id: pulled.scenario_id,
          version_id: pulled.version_id,
          directory: pulled.directory,
          files: pulled.files,
        },
        null,
        2,
      ),
    );
    return;
  }

  if (command === "ui") {
    const sub = positional[0];

    if (sub === "compile") {
      const dir = positional[1] ?? flags.dir;
      if (!dir) {
        console.error("Użycie: testlab ui compile <katalog> [--allow-drop-custom-blocks]");
        process.exit(2);
      }
      const res = compileUiScenarioDirectory(dir, {
        allowDropCustomBlocks: isFlagEnabled(flags["allow-drop-custom-blocks"]),
      });
      console.log(
        JSON.stringify(
          {
            ok: res.ok,
            scenario_id: res.scenario_id,
            directory: res.directory,
            spec_path: res.spec_path,
            preserved_block_ids: res.preserved_block_ids,
          },
          null,
          2,
        ),
      );
      return;
    }

    if (sub === "record") {
      const scenarioId = positional[1] ?? flags.scenario;
      if (!scenarioId) {
        console.error(
          "Użycie: testlab ui record <scenario_id> [--target-url <url>] [--offline-dir <katalog>] [--hub <url>] [--token <fmv_...>] [--webgl-profile <swiftshader|nvidia_egl>]",
        );
        process.exit(2);
      }
      let webglProfile: WebGlProfile;
      try {
        webglProfile = parseWebGlProfileFlag(flags["webgl-profile"]);
      } catch (err) {
        console.error(err instanceof Error ? err.message : String(err));
        process.exit(2);
      }
      const useHubSync =
        Boolean(flags.hub || flags.portal) || !flags["offline-dir"];
      const res = await runModeAUiRecorder({
        scenarioId,
        targetUrl: flags["target-url"],
        apiTargetUrl: flags["api-url"],
        offlineDir: flags["offline-dir"] ?? null,
        hubUrl: useHubSync ? hubUrl : null,
        token,
        webglProfile,
        headless: isFlagEnabled(flags.headless),
        allowDropCustomBlocks: isFlagEnabled(flags["allow-drop-custom-blocks"]),
      });
      console.log(JSON.stringify(res, null, 2));
      return;
    }

    console.error(
      "Podpolecenia UI:\n  testlab ui compile <katalog> [--allow-drop-custom-blocks]\n  testlab ui record <scenario_id> [--target-url <url>] [--offline-dir <katalog>] [--hub <url>] [--token <fmv_...>]",
    );
    process.exit(2);
  }

  if (command === "session") {
    const sub = positional[0];
    const client = createAuthenticatedHubClient({ hubUrl, token });

    if (sub === "start") {
      const scenarioId = flags.scenario ?? positional[1];
      if (!scenarioId) {
        console.error(
          "Użycie: testlab session start --scenario <id> [--client <codex|gemini>] [--hub <url>] [--token <fmv_...>]",
        );
        process.exit(2);
      }
      const res = await client.requestJson("POST", "/api/authoring-sessions", {
        scenario_id: scenarioId,
        environment_id: flags.env ?? undefined,
        client_id: flags.client === "gemini" ? "gemini" : "codex",
        author: flags.author ?? flags.client ?? "codex",
      });
      console.log(JSON.stringify(res.data, null, 2));
      process.exit(res.ok ? 0 : 1);
    }

    if (sub === "action") {
      const sessionId = flags.session ?? positional[1];
      if (!sessionId || !flags.type || !flags.effect) {
        console.error(
          "Użycie: testlab session action --session <id> --type <typ> --effect <skutek> [--target <selektor>]",
        );
        process.exit(2);
      }
      const res = await client.requestJson(
        "POST",
        `/api/authoring-sessions/${encodeURIComponent(sessionId)}/actions`,
        {
          action_type: flags.type,
          selector_or_command: flags.target ?? null,
          observed_effect: flags.effect,
        },
      );
      console.log(JSON.stringify(res.data, null, 2));
      process.exit(res.ok ? 0 : 1);
    }

    if (sub === "finish") {
      const sessionId = flags.session ?? positional[1];
      if (!sessionId) {
        console.error("Użycie: testlab session finish --session <id> [--hub <url>] [--token <fmv_...>]");
        process.exit(2);
      }
      const res = await client.requestJson(
        "POST",
        `/api/authoring-sessions/${encodeURIComponent(sessionId)}/finish`,
        {},
      );
      console.log(JSON.stringify(res.data, null, 2));
      process.exit(res.ok ? 0 : 1);
    }
  }

  console.error(
    "Polecenia TestLab CLI v4:\n  testlab validate <katalog>\n  testlab publish <katalog> [--hub <url>] [--token <fmv_...>] [--revision <commit>] [--session <id>] [--client <codex|gemini|portal>]\n  testlab pull <scenario_id> [--hub <url>] [--token <fmv_...>] [--out <katalog>] [--version <version_id>]\n  testlab ui compile <katalog> [--allow-drop-custom-blocks]\n  testlab ui record <scenario_id> [--target-url <url>] [--offline-dir <katalog>] [--hub <url>] [--token <fmv_...>]\n  testlab session start|action|finish ...",
  );
  process.exit(2);
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : String(err));
  process.exit(1);
});
