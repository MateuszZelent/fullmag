import assert from "node:assert/strict";
import { test } from "node:test";

import type { LabRunRecord } from "@testlab/contracts";
import { patchRunPage, queueStatus, RUN_PAGE_SIZE } from "../src/model/runQueue.ts";

function row(id: string, time = "10:00:00", state = "running"): LabRunRecord {
  return { lab_run_id: id, created_at: "09:00:00", updated_at: time, status: state } as LabRunRecord;
}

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
