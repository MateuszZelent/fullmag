import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { it } from "node:test";
import { promisify } from "node:util";
import * as recovery from "./stage-recovery-browser.mjs";

it("keeps live QA time inside the remaining parent deadline", () => {
  assert.equal(recovery.preparationProbeTimeout(885_000), 240_000);
  for (const remaining of [15_000, 165_000, 300_000]) {
    const limit = recovery.preparationProbeTimeout(remaining);
    assert.ok(limit > 0 && limit <= 0.75 * remaining);
  }
});

it("distinguishes an actual child timeout from silent exit and an external signal", async () => {
  const script = "setInterval(() => {}, 1_000)";
  const started = performance.now();
  await assert.rejects(promisify(execFile)(process.execPath, ["-e", script], { timeout: 200 }), error => {
    const report = recovery.preparationProbeFailure(error, Math.ceil(performance.now() - started), 200);
    assert.match(report, /timeout step=startup .*limit_ms=200 .*signal=SIGTERM killed=true/);
    return true;
  });
  const external = { killed: false, code: null, signal: "SIGTERM", stderr: "" };
  assert.match(recovery.preparationProbeFailure(external, 250, 200), /^signal step=startup /);
  assert.match(recovery.preparationProbeFailure({ code: 1 }, 250, 200), /^exit step=startup .*code=1 /);
  assert.match(recovery.preparationProbeFailure({ ...external, killed: true,
    code: "ERR_CHILD_PROCESS_STDIO_MAXBUFFER" }, 250, 200), /^output-limit /);
});

it("keeps only allowlisted phase names and process metadata in the receipt", () => {
  const error = {
    code: 1, signal: null, killed: false,
    stderr: "fullmag-preparation:viewport\nfullmag-preparation:retry\nfullmag-preparation:private\nTimeoutError: /private?token=secret",
    stdout: "private project", message: "private command",
  };
  const report = recovery.preparationProbeFailure(error, 123, 130);
  assert.match(report, /^exit step=retry elapsed_ms=123 limit_ms=130 .*hint=timeout/);
  assert.doesNotMatch(report, /private|secret|\n/);
  assert.ok(report.length < 330);
});
