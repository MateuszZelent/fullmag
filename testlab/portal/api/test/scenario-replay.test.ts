import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";

import { TestLabStore } from "@testlab/orchestration";
import { createPortalServer } from "../dist/index.js";

test("retrying a save after a different author publishes stays on the version created by the original request", async t => {
  const dir = mkdtempSync(path.join(tmpdir(), "portal-replay-"));
  const store = new TestLabStore({ dbPath: ":memory:", artifactsDir: dir });
  const server = createPortalServer({ store });
  t.after(async () => {
    await new Promise<void>(resolve => server.close(() => resolve()));
    store.close();
    rmSync(dir, { recursive: true, force: true });
  });
  await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
  const endpoint = "http://127.0.0.1:" + (server.address() as AddressInfo).port + "/api/scenarios";
  const id = "studio-ui-replay";
  const base = {
    scenario_id: id, title: "Test", goal: "Inspect the queue",
    mode: "ui", ui_scope: "interface_only", target: "app-ui", profile: "desktop-chromium",
    steps: [{ step_id: "show", action: "Show queue" }],
    assertions: [{ assertion_id: "shown", step_id: "show", kind: "ui.visible",
      locator: { test_id: "queue-view" }, expected: true }],
    entrypoint_source: "// editable script",
  };
  async function save(n: number) {
    const { scenario_id, ...input } = base;
    const url = endpoint + (n === 1 ? "" : "/" + scenario_id + "/versions");
    const res = await fetch(url, {
      method: "POST",
      headers: { "Content-Type": "application/json", "Idempotency-Key": "save-" + n },
      body: JSON.stringify(n === 1 ? base : { ...input, title: "Test " + n }),
    });
    const data = await res.json();
    assert.ok(res.ok, JSON.stringify(data));
    return data;
  }
  for (const n of [1, 2, 3]) await save(n);
  for (const n of [1, 2]) {
    const reply = await save(n);
    assert.equal(reply.scenario.latest_version_id, id + "@v3");
    assert.equal(reply.version?.version_id, id + "@v" + n);
    assert.equal(new URLSearchParams(reply.card_url.slice(1)).get("version"), id + "@v" + n);
  }
  assert.equal(store.getScenario(id)?.versions.length, 3);
});
