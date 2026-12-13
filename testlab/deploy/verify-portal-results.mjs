import assert from "node:assert/strict";
import { expect } from "@playwright/test";

const scenario_id = "anisenergy-parity-convergence";
const campaign_id = "campaign_ui_results";
const study = "/api/studies/" + scenario_id;
const scenario = "/api/scenarios/" + scenario_id;
const sha = "b".repeat(40);
const created_at = "2026-12-11T08:30:00Z";

// Simulated responses only in the isolated Playwright page. No jobs or files are created.
function fixtures(version_id) {
  function node(id, device, value, failed) {
    const spec = { engine: "fullmag", discretization: "fdm", precision: "double", device };
    return {
      node_id: id, branch_id: id, kind: "variant_run", title: "FDM " + device.toUpperCase(),
      subtitle: "Kontrola końcowej wartości pola", lab_run_id: "run_" + id, attempt_id: "attempt_" + id,
      status: failed ? "failed" : "completed", execution_status: "completed", fidelity_status: "verified",
      verdict: failed ? "failed" : "passed", physics_verdict: failed ? "failed" : "passed",
      spec, resolved_spec: spec, primary_metric_label: "mz", primary_metric_value: value,
      primary_metric_unit: "1", tolerance_budget_pct: failed ? 180 : 10,
      progress_pct: 100, duration_ms: 120, worker_id: "worker-eos", host_node_id: "eos",
      ram_peak_bytes: 4096, vram_peak_bytes: null, cache_hit: false, commit_sha: sha,
    };
  }
  const cpu = node("cpu", "cpu", 0.3, false);
  const gpu = node("gpu", "gpu", 0.48, true);
  const campaign = {
    scenario_id, version_id, campaign_id, created_at, updated_at: created_at,
    title: "Porównanie FDM w dwóch konfiguracjach", status: "completed",
    target_commit_sha: sha, target_ref: "master", baseline_mode: "baseline_variant",
    baseline_run_id: cpu.lab_run_id, run_ids: [cpu.lab_run_id, gpu.lab_run_id],
    execution_summary: { total: 2, completed: 2, failed: 0, queued: 0, running: 0, unsupported: 0 },
    physics_summary: { passed: 1, failed: 1, warn: 0, blocked: 0 }, fidelity_status: "verified",
    nodes: [
      { ...cpu, node_id: "root", kind: "root", title: "Definicja badania", lab_run_id: null, primary_metric_value: null },
      cpu, gpu,
    ],
    edges: [cpu, gpu].map(n => ({ from_node_id: "root", to_node_id: n.node_id, style: "solid" })),
  };
  const failed = {
    attempt_id: gpu.attempt_id, lab_run_id: gpu.lab_run_id, stages: [], fidelity_checks: [],
    evidence: [{ evidence_id: "field", assertion_id: "magnetization_z", passed: false, expected: 0.3, observed: 0.48 }],
  };
  const x_values = [0, 1, 2, 3];
  function channel(n) {
    const baseline = n === cpu;
    return {
      ...n, run_id: n.lab_run_id, label: n.title, solver_engine: "fullmag",
      device: n.spec.device, requested_device: n.spec.device, precision: "double",
      is_baseline: baseline, x_values, y_values: [0, 0.1, 0.2, n.primary_metric_value],
      delta_values: [0, 0, 0, baseline ? 0 : 0.18], passed: baseline,
      gpu_model: baseline ? null : "RTX test", speedup_vs_baseline: 1,
      max_abs_error: baseline ? 0 : 0.18, l2_error: baseline ? 0 : 0.18, rms_error: baseline ? 0 : 0.09,
    };
  }
  const comparison = {
    scenario_id, campaign_id, baseline_run_id: cpu.lab_run_id, metric_key: "mz", available_metrics: ["mz"],
    x_label: "t", x_unit: "ns", y_unit: "1", atol: 0.1, rtol: 0, x_values, scalar_rows: [],
    channels: [channel(cpu), channel(gpu), {
      ...channel(gpu), run_id: "run_old", label: "Starszy pomiar", requested_device: "gpu", device: null,
      precision: null, gpu_model: null, vram_peak_bytes: 10000000,
      x_values: [], y_values: [], delta_values: [], passed: null,
    }],
  };
  const series = {
    series_key: "fdm-field-v1", label: "FDM CPU", version_id, version_number: 1,
    solver_engine: "fullmag", device: "cpu", unit: "1", threshold: 0.1,
  };
  const convergence = {
    scenario_id, campaign_id, metric_key: "error", available_metrics: ["error"],
    unit: "1", threshold: 0.1, target_order_p: 2, excluded_attempt_count: 0,
    sweep_param_name: "h", sweep_param_unit: "nm", inverse_param: false,
    series: [{ ...series, observed_order_p: 2, segment_orders: [2, 2], finest_passed: true,
      points: [4, 2, 1].map(n => ({ run_id: "step_" + n, param_label: n + " nm", param_value: n,
        error: n * n / 100, threshold: 0.1, passed: n < 4 })) }],
  };
  // Legacy responses may use run keys in the SHA column. Their old short_sha is unusable.
  const points = ["12345678", "87654321"].map((id, i) => ({
    commit_sha: "run:run_" + id, short_sha: "run:run_", commit_date: "2026-12-" + (10 + i),
    ref_label: null, is_dirty: false, run_count: 1, median_value: i, min_value: i, max_value: i,
    stddev_value: 0, median_duration_ms: 120, median_vram_bytes: null, gpu_labels: [],
    runs: [{ lab_run_id: "run_" + id, attempt_id: "attempt_" + id, version_id, created_at,
      actual_value: i, abs_error: null, duration_ms: 120, verdict: "passed", host_node_id: "eos" }],
  }));
  const trends = {
    scenario_id, metric_key: "mz", unit: "1", available_metrics: ["mz"], excluded_attempt_count: 0,
    series: [{ ...series, expected_value: 0.3, comparable: true, points }],
  };
  const history = Array.from({ length: 51 }, (_, i) => ({
    scenario_id, version_id, lab_run_id: "run_h" + i, attempt_id: "attempt_h" + i, created_at,
    environment_id: "env-fullmag-solver", requested_ref: "master", resolved_lane: "fdm_cpu",
    executed_commit_sha: i ? "a".repeat(40) : sha, missing_provenance_fields: [], provenance_completeness: "verified",
    status: "completed", verdict: i ? "passed" : "failed", trigger_source: "portal", requested_by: "operator",
    assertions_total: 1, assertions_failed: i ? 0 : 1, cases_total: 0, duration_ms: 51 - i,
  }));
  const summary = {
    scenario_id, state: "regressed", latest_run: history[0], first_failure: history[0],
    last_comparable_pass: history[1], scenario_version_changed: false, changed_assertions: [], changed_cases: [],
  };
  return {
    routes: new Map([
      [study + "/campaigns", { campaigns: [campaign] }],
      ["/api/campaigns/" + campaign_id, { campaign }],
      [study + "/results/compare", { comparison }],
      [study + "/results/convergence", { convergence }],
      [study + "/checkout-trends", { trends }],
      [scenario + "/regression-summary", { summary }],
      ["/api/runs/run_h0", { run: {
        ...history[0], attempts: [], campaign_id, campaign_node_id: gpu.node_id,
        requested_profile: "fullmag-solver-gpu", requested_lane: "fdm_gpu", environment_id: "env-fullmag-solver-gpu",
        requested_solver_spec: {
          ...gpu.spec, script_path: "variants/field.py", effective_script_sha256: "c".repeat(64),
          sweep_param_name: "h", sweep_param_value: "2 nm", sweep_param_numeric: 2e-9, sweep_param_unit: "m",
        },
      } }],
      ["/api/runs/" + gpu.lab_run_id, { run: { lab_run_id: gpu.lab_run_id, attempts: [failed] } }],
    ]),
    logPath: "/api/attempts/" + gpu.attempt_id + "/logs",
    history,
  };
}

async function verifyDrawing(canvas) {
  await expect(canvas).toBeVisible();
  await expect.poll(() => canvas.evaluate(element => {
    const { width, height } = element;
    const context = element.getContext("2d");
    if (!width || !height || !context) return false;
    const pixels = new Uint32Array(context.getImageData(0, 0, width, height).data.buffer);
    return pixels.some(pixel => pixel !== pixels[0]);
  })).toBe(true);
}

export async function verifyResults(page, origin, show) {
  const width = page.viewportSize().width;
  const detail = await page.request.get(origin + scenario);
  assert.equal(detail.status(), 200);
  const { scenario: studyRecord } = await detail.json();
  const { routes, logPath, history } = fixtures(studyRecord.latest_version.version_id);
  const historyPath = scenario + "/history";
  const urls = [];
  const intercept = url => url.origin === origin &&
    (routes.has(url.pathname) || url.pathname === logPath || url.pathname === historyPath);
  const serve = async route => {
    if (route.request().method() !== "GET") return route.fallback();
    const url = new URL(route.request().url());
    const params = url.searchParams;
    urls.push(url);
    let json = routes.get(url.pathname);
    if (url.pathname === logPath) {
      json = { logs: params.get("tail_stderr") === "1" && params.get("limit") === "8"
        ? [{ attempt_id: "attempt_gpu", stream: "stderr", line: "Pole przekracza tolerancję" }] : [] };
    } else if (url.pathname === historyPath) {
      const offset = Number(params.get("offset") ?? 0);
      const limit = Number(params.get("limit") ?? 50);
      const ordered = params.get("sort") === "duration_ms" && params.get("direction") === "asc"
        ? [...history].reverse() : history;
      json = { scenario_id, total: history.length, offset, limit, items: ordered.slice(offset, offset + limit) };
    }
    await route.fulfill({ json });
  };
  const open = tab => page.goto(origin + "/?scenario=" + scenario_id + "&tab=" + tab + "&campaign=" + campaign_id);
  await page.route(intercept, serve);
  try {
    await open("results");
    const results = page.getByTestId("convergence-charts-view");
    await expect(results.getByRole("button", { name: "Odśwież wyniki" })).toBeVisible({ timeout: 15000 });
    const hardware = results.locator(".tl-result-hardware");
    await expect(hardware.nth(1)).toContainText("GPU · RTX test");
    await expect(hardware.nth(2)).toContainText("Brak potwierdzenia");
    await expect(hardware.nth(2)).toContainText("Żądano GPU");
    await expect(hardware.nth(2)).not.toContainText("CPU");
    const tableRegion = results.getByRole("region", { name: "Tabela porównania solverów" });
    await expect(tableRegion.getByRole("columnheader").last()).toHaveText("Werdykt fizyki");
    const columns = await tableRegion.getByRole("columnheader").count();
    await expect(tableRegion.locator("tbody tr").first().getByRole("cell")).toHaveCount(columns);
    await verifyDrawing(results.locator("canvas").first());
    const probe = results.getByRole("slider");
    await probe.press("Home");
    await expect(probe).toHaveAttribute("aria-valuetext", /t = 0 ns/);
    await probe.press("End");
    await expect(probe).toHaveAttribute("aria-valuetext", /0\.48/);
    const legend = results.getByRole("button", { name: "FDM GPU" });
    await legend.press("Space");
    await expect(legend).toHaveAttribute("aria-pressed", "false");
    await legend.press("Space");
    await expect(legend).toHaveAttribute("aria-pressed", "true");
    assert.ok(!urls.some(url => url.pathname.endsWith("/results/convergence")));
    await show(page, "results-" + width);
    await results.getByTestId("results-subtab-trajectories").press("ArrowRight");
    await expect(results.getByTestId("results-subtab-convergence")).toBeFocused();
    const convergence = results.getByTestId("convergence-loglog-panel");
    await expect(convergence.getByRole("heading")).not.toContainText("Błąd error");
    await verifyDrawing(convergence.locator("canvas"));

    await open("dag");
    const graph = page.getByTestId("sweep-dag-graph");
    await expect(graph.locator("svg.tl-dag-svg")).toHaveAttribute("role", "group", { timeout: 15000 });
    await expect(graph.getByTestId("dag-failed-assertions")).toContainText("magnetization_z");
    await expect(graph.getByTestId("dag-stderr-tail")).toContainText("Pole przekracza tolerancję");
    const gpu = graph.getByTestId("dag-node-gpu");
    const cpu = graph.getByTestId("dag-node-cpu");
    await gpu.press("ArrowUp");
    await expect(cpu).toBeFocused();
    await cpu.press("Enter");
    await expect(cpu).toHaveAttribute("aria-pressed", "true");
    await expect(graph.getByTestId("dag-node-diagnostics")).toHaveCount(0);
    await cpu.press("ArrowDown");
    await expect(gpu).toBeFocused();
    await gpu.press("Space");
    await expect(graph.getByTestId("dag-stderr-tail")).toBeVisible();
    await show(page, "dag-" + width);
    await graph.getByRole("button", { name: "Lista", exact: true }).click();
    await expect(graph.locator(".tl-dag-list-node")).toHaveCount(3);
    await expect(gpu).toHaveAttribute("aria-pressed", "true");

    await open("history");
    const trends = page.getByTestId("checkout-history-tab");
    await expect(trends.getByText("Baza A (Próba 12345678)")).toBeVisible({ timeout: 15000 });
    await expect(trends.getByText("Kandydat B (Próba 87654321)")).toBeVisible();
    await expect(trends).not.toContainText("run:run_");
    await verifyDrawing(trends.locator("canvas"));
    const expand = trends.getByRole("button", { name: /Rozwiń próby/ }).first();
    await expand.press("Enter");
    await expect(trends.locator(".tl-trend-row").first().getByRole("button")).toHaveAttribute("aria-expanded", "true");
    await expect(trends.locator(".tl-expanded-subrow")).toContainText("run_12345678");
    await show(page, "trends-" + width);
    const table = page.getByTestId("scenario-history-tab");
    await expect(table.getByTestId("scenario-history-table").locator("tbody tr")).toHaveCount(50);
    await table.getByRole("button", { name: "Następna" }).click();
    await expect(table).toContainText("Próby 51–51 z 51");
    await table.getByRole("button", { name: "Czas", exact: true }).click();
    await expect(table.getByRole("columnheader", { name: "Czas" })).toHaveAttribute("aria-sort", "ascending");
    await expect(table).toContainText("Próby 1–50 z 51");
    assert.ok(urls.some(url => url.pathname === historyPath && url.searchParams.get("sort") === "duration_ms"
      && url.searchParams.get("direction") === "asc" && !url.searchParams.has("offset")));
    const repeat = table.getByTestId("history-repeat-commit-btn");
    const retryDialog = page.getByTestId("retry-run-dialog");
    const intercepted = [];
    // Stop at the API boundary. Do not send an actual job, even to the disposable server.
    const capture = async route => {
      if (route.request().method() !== "POST") return route.fallback();
      intercepted.push(route.request().postDataJSON());
      await route.fulfill({ status: 422, json: { error: "Środowisko testowe jest niedostępne" } });
    };
    await page.route("**/api/runs", capture);
    try {
      await repeat.click();
      await expect(retryDialog).toContainText("variants/field.py");
      await expect(retryDialog).toContainText("2 nm");
      await expect(retryDialog).toContainText("GPU · FP64");
      await show(page, "retry-" + width);
      await page.keyboard.press("Escape");
      await expect(repeat).toBeFocused();
      assert.equal(intercepted.length, 0);
      await repeat.click();
      await retryDialog.getByRole("button", { name: "Uruchom ponownie" }).click();
      await expect(page.getByTestId("portal-notice")).toContainText("Środowisko testowe jest niedostępne");
      assert.equal(intercepted.length, 1);
      const [input] = intercepted;
      assert.deepEqual(input.requested_solver_spec, routes.get("/api/runs/run_h0").run.requested_solver_spec);
      assert.equal(input.environment_id, "env-fullmag-solver-gpu");
      assert.equal(input.requested_lane, "fdm_gpu");
      assert.equal(input.requested_profile, "fullmag-solver-gpu");
      assert.equal(input.target_commit, sha);
      assert.equal(input.version_id, history[0].version_id);
      assert.equal(input.campaign_id, undefined);
      assert.equal(input.force_rerun, true);
    } finally {
      await page.unroute("**/api/runs", capture);
    }
    console.log("Results", width, "device provenance, canvas, keyboard, DAG failure and paged history passed");
  } finally {
    await page.unroute(intercept, serve);
  }
}
