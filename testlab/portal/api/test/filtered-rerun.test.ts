import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";

import { TestLabStore } from "@testlab/orchestration";
import { createPortalServer } from "../dist/index.js";

test("a filtered bulk launch cannot escape the visible selection or silently switch commits", async t => {
  const dir = mkdtempSync(path.join(tmpdir(), "matrix-selection-"));
  const store = new TestLabStore({ dbPath: ":memory:", artifactsDir: dir });
  const server = createPortalServer({ store });
  t.after(async () => {
    await new Promise<void>(resolve => server.close(() => resolve()));
    store.close();
    rmSync(dir, { recursive: true, force: true });
  });
  await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
  const endpoint = "http://127.0.0.1:" + (server.address() as AddressInfo).port + "/api/freshness/rerun-impacted";

  const sha = "1".repeat(40);
  store.upsertRemoteRef({ ref_name: "master", ref_kind: "branch", commit_sha: sha, source: "github_api" });
  store.syncDeclarativeCatalog(["visible", "hidden"].map(id => ({
    scenario_id: id, title: id, goal: "Keep launches scoped",
    mode: "solver_headless", target: "fullmag-repo-unit", profile: "repo-unit-isolated",
    test_level: "unit", purposes: ["smoke"], product_area: "storage_build", evidence_tier: "source_unit",
    execution_adapter: "repo_command", repo_suite_key: "contract-guard-storage",
    steps: [{ step_id: "s1", action: "Run storage contract" }],
    assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
  })));
  const post = (selection: unknown, head = sha) => fetch(endpoint, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ include_never_run: true, scenario_ids: selection, expected_head_sha: head }),
  });
  assert.equal((await post(["visible"])).status, 202);
  assert.deepEqual(store.listRuns().map(r => r.scenario_id), ["visible"]);
  for (const invalid of [[], null, false, "hidden", ["hidden", 2], [" "], ["missing"]]) {
    assert.equal((await post(invalid)).status, 400, JSON.stringify(invalid));
  }
  assert.equal((await post(["hidden"], "2".repeat(40))).status, 409);
  assert.equal(store.listRuns().length, 1);
});
