#!/usr/bin/env node
import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";

import type { AuthoringClientId, ScenarioDetailRecord } from "@testlab/contracts";

import { publishScenarioDirectory } from "./publish.js";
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

function defaultEntrypointStub(scenarioId: string, mode: "solver_headless" | "ui"): string {
  if (mode === "ui") {
    return `import { test } from "@testlab/playwright";

test("${scenarioId}", async ({ page, lab }) => {
  await test.step("s1", async () => {
    await page.goto("/");
    await page.getByTestId("action-under-test").click();
    await lab.check("a1");
  });
});
`;
  }
  return `import json, os
from pathlib import Path

def main() -> None:
    out_dir = Path(os.environ.get("TESTLAB_OUTPUT_DIR", "output"))
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "result_summary.json").write_text(
        json.dumps({"unit": "1", "scalar_value": 1.0}, indent=2) + "\\n",
        encoding="utf-8",
    )

if __name__ == "__main__":
    main()
`;
}

async function main(): Promise<void> {
  const [command, ...rest] = process.argv.slice(2);
  const { positional, flags } = parseFlags(rest);
  const portalUrl = (flags.portal ?? process.env.TESTLAB_PORTAL_URL ?? "http://127.0.0.1:4180").replace(
    /\/+$/,
    "",
  );

  if (command === "validate") {
    const dir = positional[0];
    if (!dir) {
      console.error("Użycie: testlab validate <katalog>");
      process.exit(2);
    }
    const res = validateScenarioDirectory(dir);
    console.log(JSON.stringify(res, null, 2));
    process.exit(res.ok ? 0 : 1);
  }

  if (command === "publish") {
    const dir = positional[0];
    if (!dir) {
      console.error(
        "Użycie: testlab publish <katalog> [--portal <url>] [--revision <commit>] [--session <id>] [--client <codex|gemini>]",
      );
      process.exit(2);
    }
    const client = (flags.client === "gemini" ? "gemini" : flags.client === "portal" ? "portal" : "codex") as AuthoringClientId;
    const result = await publishScenarioDirectory(dir, {
      portalUrl,
      revision: flags.revision ?? null,
      sessionId: flags.session ?? null,
      clientId: client,
      author: flags.author ?? client,
      idempotencyKey: flags["idempotency-key"] ?? null,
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

  if (command === "draft") {
    const scenarioId = positional[0];
    if (!scenarioId) {
      console.error("Użycie: testlab draft <scenario_id> [--portal <url>] [--out <katalog_bazowy>]");
      process.exit(2);
    }
    const res = await fetch(`${portalUrl}/api/scenarios/${encodeURIComponent(scenarioId)}`, {
      headers: { Accept: "application/json" },
    });
    if (!res.ok) {
      console.error(`Nie udało się pobrać szkicu '${scenarioId}' (HTTP ${res.status}).`);
      process.exit(1);
    }
    const { scenario } = (await res.json()) as { scenario: ScenarioDetailRecord };
    const outRoot = path.resolve(flags.out ?? ".");
    const targetDir = path.join(outRoot, scenario.scenario_id);
    mkdirSync(targetDir, { recursive: true });
    writeFileSync(path.join(targetDir, "scenario.yaml"), scenario.latest_version.manifest_yaml, "utf8");
    const entryName = scenario.latest_version.entrypoint;
    writeFileSync(
      path.join(targetDir, entryName),
      defaultEntrypointStub(scenario.scenario_id, scenario.mode),
      "utf8",
    );
    console.log(
      JSON.stringify(
        {
          ok: true,
          scenario_id: scenario.scenario_id,
          version_id: scenario.latest_version_id,
          directory: targetDir,
          files: ["scenario.yaml", entryName],
        },
        null,
        2,
      ),
    );
    return;
  }

  if (command === "session") {
    const sub = positional[0];
    if (sub === "start") {
      const scenarioId = flags.scenario ?? positional[1];
      if (!scenarioId) {
        console.error("Użycie: testlab session start --scenario <id> [--client <codex|gemini>] [--portal <url>]");
        process.exit(2);
      }
      const res = await fetch(`${portalUrl}/api/authoring-sessions`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Accept: "application/json" },
        body: JSON.stringify({
          scenario_id: scenarioId,
          environment_id: flags.env ?? undefined,
          client_id: flags.client === "gemini" ? "gemini" : "codex",
          author: flags.author ?? flags.client ?? "codex",
        }),
      });
      const body = await res.json();
      console.log(JSON.stringify(body, null, 2));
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
      const res = await fetch(
        `${portalUrl}/api/authoring-sessions/${encodeURIComponent(sessionId)}/actions`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json", Accept: "application/json" },
          body: JSON.stringify({
            action_type: flags.type,
            selector_or_command: flags.target ?? null,
            observed_effect: flags.effect,
          }),
        },
      );
      const body = await res.json();
      console.log(JSON.stringify(body, null, 2));
      process.exit(res.ok ? 0 : 1);
    }

    if (sub === "finish") {
      const sessionId = flags.session ?? positional[1];
      if (!sessionId) {
        console.error("Użycie: testlab session finish --session <id> [--portal <url>]");
        process.exit(2);
      }
      const res = await fetch(
        `${portalUrl}/api/authoring-sessions/${encodeURIComponent(sessionId)}/finish`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json", Accept: "application/json" },
          body: JSON.stringify({}),
        },
      );
      const body = await res.json();
      console.log(JSON.stringify(body, null, 2));
      process.exit(res.ok ? 0 : 1);
    }
  }

  console.error(
    "Polecenia TestLab CLI:\n  testlab validate <katalog>\n  testlab publish <katalog> [--portal <url>] [--revision <commit>] [--session <id>] [--client <codex|gemini>]\n  testlab draft <scenario_id> [--portal <url>] [--out <katalog>]\n  testlab session start|action|finish ...",
  );
  process.exit(2);
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : String(err));
  process.exit(1);
});
