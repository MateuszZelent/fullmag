import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test, type TestContext } from "node:test";
import { ProcessSolverTargetAdapter } from "../dist/index.js";
import { microLabConfig } from "../dist/microlab.js";

test("MicroLab is opt-in and requires its own configuration", () => {
  assert.equal(microLabConfig({ FULLMAGVALID_NODE_ID: "station" }), null);
  assert.throws(() => microLabConfig({ FULLMAGVALID_NODE_ID: "microlab-pcss" }), /PROJECT_ID/);
});

function attempt(t: TestContext, mode: "cpu" | "gpu" | "abort" | "lost" | "sha") {
  const root = mkdtempSync(path.join(os.tmpdir(), "fmv-pcss-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const [scratch, pkg, output] = ["scratch", "pkg", "out"].map(d => path.join(root, d));
  for (const dir of [scratch, pkg, output]) mkdirSync(dir);
  writeFileSync(path.join(pkg, "variant.py"), `
import os, json
from pathlib import Path
assert os.environ["TESTLAB_REQUESTED_LANE"] == "fdm_${mode === "gpu" ? "gpu" : "cpu"}"
out = Path(os.environ["TESTLAB_OUTPUT_DIR"])
(out / "result.json").write_text(json.dumps({"energy": -42}))
(out / "fullmag_execution.json").write_text(json.dumps({
 "run_id": "native-123", "resolved_lane": "fdm_cpu",
 "build_identity": {"git_commit":"a"*40, "built_at_utc":"2026-01-01T00:00:00Z"}
}))
`);
  const abort = new AbortController();
  const calls: string[] = [];
  const node = "microlab-pcss";
  t.mock.method(globalThis, "fetch", async (url: string, init: RequestInit) => {
    const body = JSON.parse(String(init.body ?? "{}"));
    assert.equal(init.redirect, "error");
    if (url.endsWith("/auth/cli-login")) {
      assert.equal(body.cli_token, "private-cli");
      return Response.json({ access_token: "private-access", token_type: "bearer", expires_at_ms: Date.now() + 60000 });
    }
    assert.equal(init.headers.Authorization, "Bearer private-access");
    if (url.endsWith("/auth/me")) return Response.json({ id: 7, is_active: true });
    if (url.endsWith("/tasks/42")) {
      if (mode === "abort") abort.abort();
      return Response.json({ id: 42, owner_id: 7, application: "fullmag",
        status: mode === "abort" ? "RUNNING" : "COMPLETED", exit_code: 0 });
    }
    assert.ok(url.endsWith("/tasks/fullmag"));
    calls.push(body.operation);
    if (body.operation === "catalog") return Response.json({ enabled: true, projects: [{ id: 3 }] });
    if (body.operation === "cancel") {
      assert.equal(body.task_id, 42);
      assert.equal(init.signal.aborted, false);
      return Response.json({ operation: "cancel" });
    }
    assert.equal(body.mode, "headless");
    assert.equal(body.project_id, 3);
    assert.equal(body.partition, mode === "gpu" ? "proxima" : "standard");
    assert.equal(body.time_limit, "01:01:01");
    if (mode === "lost") throw new Error("lost reply");
    const entry = path.join(scratch, body.scripts[0]);
    const staged = readFileSync(path.join(path.dirname(entry), "request.json"), "utf8");
    assert.doesNotMatch(staged, /private-cli|private-access/);
    if (mode !== "abort") execFileSync("python3", ["-B", entry]);
    return Response.json({ operation: "enqueue", ids: [42] });
  });
  const adapter = new ProcessSolverTargetAdapter({ microLab: { node, token: "private-cli", project: 3, scratch } });
  adapter.checkReady = async () => ({ ready: true, detail: "ready" });
  const noop = async () => {};
  const device = mode === "gpu" ? "gpu" : "cpu";
  const result = adapter.executeAttempt({
    packageDir: pkg, workDir: root, outputDir: output, signal: abort.signal,
    assignment: {
      attempt_id: "one", scenario_id: "test", version_id: "v1", requested_node_id: node,
      requested_profile: "fullmag-solver-" + device, requested_lane: "fdm_" + device,
      requested_solver_spec: { device, script_path: "variant.py" }, timeout_s: 3661,
      requested_commit_sha: (mode === "sha" ? "b" : "a").repeat(40),
      target_checkout: "master", environment: { environment_id: "env-fullmag-solver" + (device === "gpu" ? "-gpu" : ""), capabilities: [] },
      evidence_tier: "runtime_solver", manifest: { assertions: [] },
    },
    isCancelled: () => abort.signal.aborted, isTimedOut: () => false, appendLog: noop,
    updateStage: noop, flushLogs: noop, emitEvent: noop, setTargetExecutionId: noop,
    uploadArtifact: noop, uploadFile: noop,
  } as Parameters<ProcessSolverTargetAdapter["executeAttempt"]>[0]);
  return { calls, result, scratch, output };
}

test("stages the real supervisor and variant and imports native evidence", async t => {
  const run = attempt(t, "cpu");
  const result = await run.result;
  assert.equal(result.status, "completed");
  assert.equal(result.executedCommitSha, "a".repeat(40));
  assert.equal(result.targetExecutionId, "native-123");
  assert.equal(JSON.parse(readFileSync(path.join(run.output, "result.json"), "utf8")).energy, -42);
  assert.deepEqual(readdirSync(run.scratch), []);
  assert.deepEqual(run.calls, ["catalog", "enqueue"]);
});
for (const mode of ["gpu", "sha"] as const) {
  test("rejects mismatched remote evidence: " + mode, async t => {
    const result = await attempt(t, mode).result;
    assert.equal(result.status, "failed");
    assert.equal(result.verdict, "infra_error");
  });
}
test("cancels the assigned task with an independent signal", async t => {
  const run = attempt(t, "abort");
  await assert.rejects(run.result, /abort/i);
  assert.deepEqual(run.calls, ["catalog", "enqueue", "cancel"]);
});
test("does not resubmit or remove inputs after an ambiguous enqueue", async t => {
  const run = attempt(t, "lost");
  await assert.rejects(run.result, /lost reply/);
  assert.deepEqual(run.calls, ["catalog", "enqueue"]);
  assert.equal(readdirSync(run.scratch).length, 1);
});
