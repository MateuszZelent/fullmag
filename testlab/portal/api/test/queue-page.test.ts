import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";

import { TestLabStore } from "@testlab/orchestration";
import { createPortalServer } from "../dist/index.js";

test("the queue pages by stable time and id, searches the full history and preserves the summary and full page contract", async t => {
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
    return await res.json() as { runs: Array<{ lab_run_id: string }>; next_cursor: string | null; limit: number };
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
  assert.equal((await page("")).limit, 50);
  assert.equal((await page("?limit=501")).limit, 200);
  assert.deepEqual((await page("?cursor=" + encodeURIComponent(first.next_cursor))).runs.map(row => row.lab_run_id), ids.slice(2));
  for (const invalid of [
    "limit=0", "limit=-3", "limit=2.5", "q=" + "a".repeat(201),
    "limit=2&cursor=wrong", "limit=2&cursor=e30",
  ]) {
    assert.equal((await fetch(endpoint + "?" + invalid)).status, 400, invalid);
  }
  const plan = store["db"].prepare(
    "EXPLAIN QUERY PLAN SELECT * FROM lab_runs WHERE (created_at, lab_run_id) < (?, ?) " +
    "ORDER BY created_at DESC, lab_run_id DESC LIMIT 51",
  ).all("2025-01-01T10:00:00.000Z", ids[2]!);
  assert.match(JSON.stringify(plan), /idx_lab_runs_cursor/);
  const studyPlan = store["db"].prepare(
    "EXPLAIN QUERY PLAN SELECT * FROM lab_runs WHERE scenario_id = ? AND version_id = ? " +
    "ORDER BY created_at DESC, lab_run_id DESC LIMIT 51",
  ).all(id, id + "@v1");
  assert.match(JSON.stringify(studyPlan), /idx_lab_runs_version_cursor/);

  const historyUrl = endpoint.replace("/runs", "/scenarios/" + id + "/history");
  for (const invalid of ["sort=other", "direction=sideways", "limit=2.2", "offset=-1", "offset=nan"]) {
    assert.equal((await fetch(historyUrl + "?" + invalid)).status, 400, invalid);
  }
  const created = await fetch(historyUrl + "?sort=created_at&direction=asc&offset=5&limit=1");
  const history = await created.json() as { items: Array<{ lab_run_id: string }>; total: number };
  assert.equal(history.total, 6);
  assert.equal(history.items.length, 1);
  assert.ok(!ids.includes(history.items[0]!.lab_run_id));

  // Older attempts of one version must still be discoverable after other studies fill the queue.
  const scopedUrl = endpoint + "?limit=2&scenario_id=" + id + "&version_id=" + encodeURIComponent(id + "@v1");
  const nextVersion = store.createScenarioVersion(id, {
    title: "Test 2", goal: "Inspect the next version",
    mode: "ui", ui_scope: "interface_only", target: "app-ui", profile: "desktop-chromium",
    steps: [{ step_id: "show", action: "Show queue" }],
    assertions: [{ assertion_id: "shown", step_id: "show", kind: "ui.visible",
      locator: { test_id: "queue-view" }, expected: true }],
  });
  const unrelated = store.enqueueRun({
    scenario_id: id, version_id: nextVersion.version.version_id, environment_id: "env-app-ui", force_rerun: true,
  }).run;
  const scoped = await (await fetch(scopedUrl)).json();
  assert.equal(scoped.runs.length, 2);
  assert.ok(scoped.next_cursor);
  assert.equal(scoped.runs[1].lab_run_id, ids[0]);
  assert.ok(scoped.runs.every((run: {version_id: string}) => run.version_id === id + "@v1"));
  assert.equal((await page("?limit=2&scenario_id=" + id.slice(1))).runs.length, 0);
  assert.equal((await page("?limit=2&version_id=" + encodeURIComponent(id + "@v2"))).runs[0]?.lab_run_id, unrelated.lab_run_id);

  const filtered = await page("?limit=2&view=full&scenario_id=" + id +
    "&mode=ui&version_id=" + encodeURIComponent(id + "@v1") +
    "&q=ENV-APP-UI&cursor=" + encodeURIComponent(scoped.next_cursor));
  assert.deepEqual(filtered.runs.map(row => row.lab_run_id), ids.slice(1, 3));
  assert.equal((await page("?version_id=" + encodeURIComponent(id + "@v1") +
    "&q=" + unrelated.lab_run_id)).runs.length, 0);

  async function firstStreamChunk(query: string) {
    const controller = new AbortController();
    try {
      const url = endpoint.replace("/runs", "/stream") + query;
      const response = await fetch(url, { signal: AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]) });
      assert.equal(response.status, 200);
      const reader = response.body!.getReader();
      const chunk = await reader.read();
      return new TextDecoder().decode(chunk.value);
    } finally {
      controller.abort();
    }
  }
  assert.match(await firstStreamChunk(""), /^event: snapshot/);
  const listPage = t.mock.method(store, "listRunsPage");
  assert.equal(await firstStreamChunk("?snapshot=0"), ": connected\n\n");
  assert.equal(listPage.mock.callCount(), 0, "clients opting out of snapshots never query the queue");
});
