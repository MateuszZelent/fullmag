import assert from "node:assert/strict";
import { test } from "node:test";

import type { LabRunRecord } from "@testlab/contracts";
import { testlabApi } from "../src/api/client.ts";
import { createRunPageFeed, patchRunPage, queueStatus, RUN_PAGE_SIZE } from "../src/model/runQueue.ts";

function row(id: string, time = "10:00:00", state = "running"): LabRunRecord {
  return {
    lab_run_id: id, created_at: "09:00:00", updated_at: time, status: state,
    scenario_id: "study", version_id: "study@v1", mode: "solver_headless", environment_id: "worker-1",
  } as LabRunRecord;
}

test("the queue requests summaries and sends search, scope and opaque cursors unchanged", async t => {
  const reply = { runs: [row("a")], next_cursor: null, limit: 50 };
  const cursor = "2026-01-02T03:04:05.000Z|run_1";
  const request = t.mock.method(globalThis, "fetch", async (input: string) => {
    const url = new URL(input, "http://localhost");
    assert.equal(url.pathname, "/api/runs");
    assert.deepEqual(Object.fromEntries(url.searchParams), {
      view: "summary", limit: "50", cursor, mode: "solver_headless", q: "sha%_+",
      scenario_id: "study", version_id: "study@v1",
    });
    return Response.json(reply);
  });
  const result = await testlabApi.listRunPage({
    limit: RUN_PAGE_SIZE, query: "sha%_+", mode: "solver_headless", cursor, scenarioId: "study", versionId: "study@v1",
  });
  assert.equal(request.mock.callCount(), 1);
  assert.deepEqual(result, reply);
});

test("a delayed GET cannot undo SSE, even on the first load or after a refresh", () => {
  const feed = createRunPageFeed({});
  const older = { runs: [row("a"), row("b")], next_cursor: "older" };
  feed.begin();
  feed.event(row("a", "10:00:03", "completed"));
  feed.event(row("a", "10:00:01"));
  assert.equal(feed.resolve(older), false);
  assert.equal(feed.page?.runs[0]?.status, "completed");
  feed.begin();
  feed.event(row("b", "10:00:02", "cancelled"));
  assert.equal(feed.resolve(older), false);
  assert.deepEqual(feed.page?.runs.map(r => r.status), ["completed", "cancelled"]);
  assert.equal(feed.page?.next_cursor, "older");
  assert.equal(older.runs[0]?.status, "running");
});

test("a reported SHA invalidates the search that gained or lost membership, not other queries", () => {
  const from = createRunPageFeed({ query: "AA01" });
  const to = createRunPageFeed({ query: "Bb02" });
  const unrelated = createRunPageFeed({ query: "abc%" });
  const original = { ...row("a"), target_commit: "aa01" };
  const updated = { ...row("a", "10:00:05"), target_commit: null, executed_commit_sha: "bb02" };
  const originalPage = { runs: [original], next_cursor: null };
  const empty = { runs: [], next_cursor: null };
  from.begin();
  from.resolve(originalPage);
  to.begin();
  unrelated.begin();
  unrelated.resolve(empty);
  assert.equal(from.event(updated), true);
  assert.deepEqual(from.page?.runs, []);
  to.event(updated);
  assert.equal(to.resolve(empty), true);
  assert.deepEqual(to.page?.runs, []);
  assert.equal(unrelated.event(updated), false);
  to.begin();
  to.resolve({ runs: [updated], next_cursor: null });
  assert.equal(to.event(original), false);
  assert.equal(to.page?.runs[0]?.executed_commit_sha, "bb02");
});

test("exact study scope and page boundary exclude unrelated events at equal timestamps", () => {
  const feed = createRunPageFeed({
    scenarioId: "study", versionId: "study@v1", mode: "solver_headless",
    cursor: { token: "next", created_at: "09:00:00", lab_run_id: "c" },
  });
  feed.begin();
  feed.resolve({ runs: [row("a")], next_cursor: null });
  assert.equal(feed.event({ ...row("a", "10:00:10"), version_id: "study@v10" }), false);
  assert.equal(feed.event({ ...row("a", "10:00:10"), scenario_id: "study-copy" }), false);
  assert.equal(feed.event({ ...row("a", "10:00:10"), mode: "ui" }), false);
  assert.equal(feed.page?.runs[0]?.updated_at, "10:00:00");
  assert.equal(feed.event(row("c")), false);
  assert.equal(feed.event(row("d")), false);
  assert.equal(feed.event(row("b")), true);
  assert.deepEqual(feed.page?.runs.map(r => r.lab_run_id), ["a"]);
});

test("a reply for a different version cannot replace the last known study page", () => {
  const feed = createRunPageFeed({ scenarioId: "study", versionId: "study@v1" });
  const current = { runs: [row("valid")], next_cursor: null };
  feed.begin();
  feed.resolve(current);
  feed.begin();
  assert.throws(() => feed.resolve({
    runs: [{ ...row("other"), version_id: "study@v10" }], next_cursor: null,
  }), /zakres/);
  feed.fail();
  assert.equal(feed.pending, false);
  assert.equal(feed.page, current);
});

test("a late result cannot restore a lost match or move the server-issued boundary", () => {
  const feed = createRunPageFeed({ query: "aa01" });
  const runs = ["c", "b"].map(id => ({ ...row(id), target_commit: "aa01" }));
  feed.begin();
  feed.event({ ...row("b", "10:00:02"), target_commit: "different" });
  assert.equal(feed.resolve({ runs, next_cursor: "opaque" }), true);
  assert.deepEqual(feed.page?.runs.map(r => r.lab_run_id), ["c"]);
  assert.deepEqual(feed.nextCursor, { token: "opaque", created_at: "09:00:00", lab_run_id: "b" });
  assert.equal(feed.event({ ...row("a"), target_commit: "aa01" }), false);
});

test("updates never displace a row at a live page boundary or revert newer data", () => {
  const page = { runs: Array.from({ length: RUN_PAGE_SIZE }, (_, i) => row(String(i))), next_cursor: "older" };
  assert.equal(patchRunPage(page, row("new")), page);
  const updated = patchRunPage(page, row("1", "10:00:02", "completed"));
  assert.equal(updated.runs.length, RUN_PAGE_SIZE);
  assert.equal(updated.runs[1]?.status, "completed");
  assert.equal(updated.next_cursor, "older");
  assert.equal(patchRunPage(updated, row("1", "10:00:01")), updated);
  assert.equal(updated.runs[2], page.runs[2]);
});

test("completion does not imply a successful verdict", () => {
  const completed = row("run", "10:00:00", "completed");
  assert.equal(queueStatus({ ...completed, verdict: "failed" }).tone, "danger");
  assert.equal(queueStatus({ ...completed, verdict: "passed" }).tone, "ok");
  assert.equal(queueStatus({ ...completed, verdict: null }).tone, "neutral");
  assert.equal(queueStatus(row("1", "10:00:00", "cancelled")).label, "Anulowano");
  assert.equal(queueStatus(row("1", "10:00:00", "reconciling")).label, "Uzgadnianie");
});
