import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";

import { TestLabStore } from "@testlab/orchestration";
import { createPortalServer } from "../dist/index.js";

test("the queue pages by stable time and id, searches the full history and keeps legacy requests", async t => {
  const dir = mkdtempSync(path.join(tmpdir(), "portal-pages-"));
  const store = new TestLabStore({ dbPath: ":memory:", artifactsDir: dir });
  const server = createPortalServer({ store });
  t.after(async () => {
    await new Promise<void>(resolve => server.close(() => resolve()));
    store.close();
    rmSync(dir, { recursive: true, force: true });
  });
  await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
  const endpoint = "http://127.0.0.1:" + (server.address() as AddressInfo).port + "/api/runs";
  const page = async (query: string) => {
    const res = await fetch(endpoint + query);
    assert.equal(res.status, 200);
    return await res.json() as { runs: Array<{ lab_run_id: string }>; next_cursor?: string | null };
  };

  const id = "queue-page-ui";
  store.createScenarioDraft({
    scenario_id: id, title: "Test", goal: "Inspect the queue",
    mode: "ui", ui_scope: "interface_only", target: "app-ui", profile: "desktop-chromium",
    steps: [{ step_id: "show", action: "Show queue" }],
    assertions: [{ assertion_id: "shown", step_id: "show", kind: "ui.visible",
      locator: { test_id: "queue-view" }, expected: true }],
  });
  const enqueue = () => store.enqueueRun({
    scenario_id: id, environment_id: "env-app-ui", force_rerun: true,
  }).run.lab_run_id;
  const ids = Array.from({ length: 5 }, enqueue).sort().reverse();
  store["db"].prepare("UPDATE lab_runs SET created_at=?").run("2025-01-01T10:00:00.000Z");
  const first = await page("?limit=2");
  assert.equal(first.runs.length, 2);
  assert.ok(first.next_cursor);
  enqueue();
  const second = await page("?limit=2&cursor=" + encodeURIComponent(first.next_cursor));
  assert.ok(second.next_cursor);
  const last = await page("?limit=2&cursor=" + encodeURIComponent(second.next_cursor));
  assert.equal(last.next_cursor, null);
  assert.deepEqual([...first.runs, ...second.runs, ...last.runs].map(row => row.lab_run_id), ids);
  const found = await page("?limit=2&q=" + ids[4]!.toUpperCase());
  assert.deepEqual(found.runs.map(r => r.lab_run_id), [ids[4]]);
  assert.equal((await page("?limit=2&q=%25")).runs.length, 0);
  assert.equal((await page("?mode=solver_headless&limit=2")).runs.length, 0);
  assert.equal((await page("")).runs.length, 6);
  for (const invalid of [
    "limit=0", "limit=-3", "limit=2.5", "limit=101", "q=" + "a".repeat(201),
    "cursor=" + first.next_cursor, "limit=2&cursor=wrong", "limit=2&cursor=e30",
  ]) {
    assert.equal((await fetch(endpoint + "?" + invalid)).status, 400, invalid);
  }
  const plan = store["db"].prepare(
    "EXPLAIN QUERY PLAN SELECT * FROM lab_runs WHERE (created_at, lab_run_id) < (?, ?) " +
    "ORDER BY created_at DESC, lab_run_id DESC LIMIT 51",
  ).all("2025-01-01T10:00:00.000Z", ids[2]!);
  assert.match(JSON.stringify(plan), /idx_lab_runs_created_id/);
});
