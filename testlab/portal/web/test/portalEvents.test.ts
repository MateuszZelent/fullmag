import assert from "node:assert/strict";
import { test } from "node:test";

import type { AttemptEventRecord } from "@testlab/contracts";
import { mergePortalEvents } from "../src/model/portalEvents.ts";

function event(seq: number, created_at = "2026-12-12T03:04:05.000Z"): AttemptEventRecord {
  return {
    event_id: "event_" + seq, seq, created_at,
    lab_run_id: "run", attempt_id: null, level: "info", source: "portal",
    event_type: "run.updated", message: "Ready", payload: {},
  };
}

test("a late journal snapshot neither erases nor duplicates live events", () => {
  const snapshot = [event(4), event(3)];
  const newest = event(1, "2026-12-12T03:04:06.000Z");
  const live = [newest, event(4), event(5)];
  assert.deepEqual(mergePortalEvents(live, snapshot).map(row => row.seq), [1, 5, 4, 3]);
  assert.deepEqual(mergePortalEvents(snapshot, live).map(row => row.seq), [1, 5, 4, 3]);
  assert.deepEqual(live.map(row => row.seq), [1, 4, 5]);
});

test("backlogs are bounded by newest event time and sequence across updates", () => {
  const events = Array.from({ length: 122 }, (_, i) => event(i));
  const result = mergePortalEvents(events.slice(0, 40), events.slice(20));
  assert.equal(result.length, 100);
  assert.equal(result[0]?.seq, 121);
  assert.equal(result.at(-1)?.seq, 22);
});
