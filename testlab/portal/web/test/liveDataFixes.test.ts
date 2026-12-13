import assert from "node:assert/strict";
import test from "node:test";

import { ApiClientError, testlabApi } from "../src/api/client.ts";
import {
  buildDraftPayloadFromForm,
  formStateFromVersion,
  loadDraftFromVersion,
} from "../src/model/draftFormModel.ts";
import { computeQueueVirtualWindow } from "../src/model/runQueue.ts";
import { summarizePlanWorkers } from "../src/model/studyPlan.ts";
import {
  formatCheckoutGroupBadge,
  resolveEffectiveRunDevice,
} from "../src/model/v3Helpers.ts";

test("resolveEffectiveRunDevice detects GPU from resolved/requested spec or non-zero VRAM", () => {
  const out = resolveEffectiveRunDevice(
    {
      device: null,
      requested_solver_spec: { device: "gpu" },
      resolved_solver_spec: null,
      confirmed_gpu_model: null,
    } as any,
    {
      telemetry: { vram_peak_bytes: 1_410_000_000 },
      confirmed_gpu_model: "NVIDIA GeForce RTX 4090",
    } as any,
  );
  assert.equal(out.device, "gpu");
  assert.equal(out.gpuLabel, "NVIDIA GeForce RTX 4090");

  // Non-zero VRAM alone (when all device fields are null) still detects GPU instead of mislabeling CPU
  const vramOnly = resolveEffectiveRunDevice(
    {
      device: null,
      requested_solver_spec: null,
      resolved_solver_spec: { gpu_model: "NVIDIA GeForce RTX 3080" },
      confirmed_gpu_model: null,
    } as any,
    {
      telemetry: { vram_peak_bytes: 1_750_000_000 },
      confirmed_gpu_model: null,
    } as any,
  );
  assert.equal(vramOnly.device, "gpu");
  assert.equal(vramOnly.gpuLabel, "NVIDIA GeForce RTX 3080");

  // Confirmed CPU execution overrides requested GPU intent and clears GPU label
  const cpuFallback = resolveEffectiveRunDevice(
    {
      device: "gpu",
      requested_solver_spec: { device: "gpu" },
      resolved_solver_spec: { device: "cpu", gpu_model: "Unused" },
      confirmed_gpu_model: "Unused",
    } as any,
    null,
  );
  assert.equal(cpuFallback.device, "cpu");
  assert.equal(cpuFallback.gpuLabel, null);
});

test("formatCheckoutGroupBadge strips duplicate run: prefix and truncates commit keys without dangling dots", () => {
  assert.equal(formatCheckoutGroupBadge("run:run_8f3a19c4b2e10999"), "run_8f3a19c4b2…");
  assert.equal(formatCheckoutGroupBadge("run:run:run_8f3a19c4b2e10999"), "run_8f3a19c4b2…");
  assert.equal(formatCheckoutGroupBadge("run:run_short"), "run_short");
  assert.equal(formatCheckoutGroupBadge("02b0677f99aa11223344"), "02b0677f");
  assert.equal(formatCheckoutGroupBadge("02b0677f."), "02b0677f");
  assert.equal(formatCheckoutGroupBadge(""), "—");
  assert.equal(formatCheckoutGroupBadge(null), "—");
});

test("formStateFromVersion -> buildDraftPayloadFromForm preserves base_version_id, package_files and entrypoint_source (RF-5)", () => {
  const files = {
    "scenario.spec.ts": "import { test } from '@playwright/test';",
    "fixtures/seed.py": "import fullmag as fm",
  };
  const form = formStateFromVersion(
    { scenario_id: "ui-smoke", mode: "ui", ui_scope: "interface_only" } as any,
    {
      version_id: "ver_1",
      manifest: {
        title: "UI smoke",
        goal: "Verify UI smoke package inheritance",
        steps: [{ step_id: "s1", action: "open" }],
        assertions: [
          {
            assertion_id: "a1",
            step_id: "s1",
            kind: "ui.visible",
            locator: { role: "main" },
            expected: true,
          },
        ],
      },
    } as any,
    files,
  );
  const payload = buildDraftPayloadFromForm(form);
  assert.equal(payload.base_version_id, "ver_1");
  assert.equal(payload.entrypoint_source, files["scenario.spec.ts"]);
  assert.equal(payload.package_files?.["scenario.spec.ts"], files["scenario.spec.ts"]);
  assert.equal(payload.package_files?.["fixtures/seed.py"], files["fixtures/seed.py"]);
});

test("loadDraftFromVersion fetches GET /api/versions/:id/files when listVersionFiles is provided", async () => {
  const listedVersionIds: string[] = [];
  const draft = await loadDraftFromVersion(
    {
      version_id: "ui-smoke@v2",
      scenario_id: "ui-smoke",
      mode: "ui",
      ui_scope: "interface_only",
      entrypoint: "scenario.spec.ts",
      target: "fullmag-control-room",
      profile: "fullmag-chromium",
      timeout_s: 90,
      goal: "Verify GET /api/versions/:id/files hydration",
      package_files: ["scenario.yaml"],
      manifest: {
        schema_version: "testlab/v1",
        scenario_id: "ui-smoke",
        title: "UI smoke v2",
        goal: "Verify GET /api/versions/:id/files hydration",
        mode: "ui",
        ui_scope: "interface_only",
        entrypoint: "scenario.spec.ts",
        target: "fullmag-control-room",
        profile: "fullmag-chromium",
        timeout_s: 90,
        inputs: [],
        steps: [{ step_id: "s1", action: "Open workspace" }],
        assertions: [
          {
            assertion_id: "a1",
            step_id: "s1",
            kind: "ui.visible",
            locator: { test_id: "workspace-shell" },
            expected: true,
          },
        ],
      },
    } as any,
    "qa",
    async (_verId, relPath) => ({
      content: relPath === "scenario.spec.ts" ? "// spec v2\n" : "# seed\n",
    }),
    async (verId) => {
      listedVersionIds.push(verId);
      return ["scenario.yaml", "scenario.spec.ts", "fixtures/auto_seed.py"];
    },
  );
  assert.deepEqual(listedVersionIds, ["ui-smoke@v2"]);
  const payload = buildDraftPayloadFromForm(draft);
  assert.equal(payload.base_version_id, "ui-smoke@v2");
  assert.equal(payload.entrypoint_source, "// spec v2\n");
  assert.deepEqual(payload.package_files, { "fixtures/auto_seed.py": "# seed\n" });
});

test("summarizePlanWorkers namespaces environment names and deduplicates identical worker pills (B-06)", () => {
  const pills = summarizePlanWorkers(
    [
      { environment_id: "env-mumax3-oracle", worker_hint: "eos (RTX 3080)", job_count: 1 },
      { environment_id: "env-fullmag-solver-gpu", worker_hint: "eos (RTX 3080)", job_count: 2 },
      { environment_id: "env-fullmag-solver-gpu", worker_hint: "eos (RTX 3080)", job_count: 3 },
    ],
    [
      { environment_id: "env-mumax3-oracle", name: "MuMax3 Oracle" } as any,
      { environment_id: "env-fullmag-solver-gpu", name: "Fullmag GPU" } as any,
    ],
  );
  assert.deepEqual(pills, [
    {
      key: "MuMax3 Oracle · eos (RTX 3080)",
      label: "MuMax3 Oracle · eos (RTX 3080)",
      job_count: 1,
    },
    {
      key: "Fullmag GPU · eos (RTX 3080)",
      label: "Fullmag GPU · eos (RTX 3080)",
      job_count: 5,
    },
  ]);
});

test("computeQueueVirtualWindow bounds mounted DOM rows for 750+ runs while preserving scroll height (B-07)", () => {
  const rowHeight = 68;
  const totalCount = 750;
  for (const scrollTop of [0, 8_500, 50_000]) {
    const win = computeQueueVirtualWindow({
      totalCount,
      scrollTop,
      viewportHeight: 680,
      rowHeight,
    });
    assert.ok(win.visibleCount > 0 && win.visibleCount <= 40, `visibleCount=${win.visibleCount}`);
    assert.equal(
      win.topSpacerPx + win.visibleCount * rowHeight + win.bottomSpacerPx,
      totalCount * rowHeight,
    );
  }
});

test("apiRequest formats HTTP 502 HTML gateway errors cleanly without raw HTML markup (B-07)", async (t) => {
  t.mock.method(globalThis, "fetch", async () => {
    return new Response(
      "<html><head><title>502 Bad Gateway</title></head><body><h1>502 Bad Gateway</h1></body></html>",
      { status: 502, headers: { "Content-Type": "text/html" } },
    );
  });
  await assert.rejects(
    () => testlabApi.getScenario("control-room-workspace-smoke", "master"),
    (err: unknown) => {
      assert.ok(err instanceof ApiClientError);
      assert.equal(err.status, 502);
      assert.match(err.message, /HTTP 502/);
      assert.doesNotMatch(err.message, /<html>/i);
      return true;
    },
  );
});
