import assert from "node:assert/strict";
import { chromium } from "playwright";
import { designCheckUrl } from "./lib/design-browser-env.mjs";

const base = new URL(designCheckUrl());
assert.equal(base.protocol, "http:");
assert.equal(base.hostname, "127.0.0.1");
assert(base.port && !base.username && !base.password);
const modes = [
  ["Shared Runner", "pcss_runner"], ["On demand", "pcss_per_compute"],
  ["Keep reserved", "pcss_reserved"], ["Headless", "headless"],
  ["Remote session", "remote-controlled"], ["Interactive WebUI", "remote"], ["Pool", "pool"],
];
const browser = await chromium.launch({ headless: true });
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 940 }, serviceWorkers: "block" });
  page.setDefaultTimeout(20000);
  const api = await page.request.get(new URL("/v2/platform/health", base).href, { maxRedirects: 0 });
  assert.equal(api.status(), 200);
  const headers = {
    "content-type": "application/json",
    "x-api-contract-version": api.headers()["x-api-contract-version"],
    "x-fullmag-api-instance": api.headers()["x-fullmag-api-instance"],
  };
  assert(headers["x-fullmag-api-instance"] && headers["x-api-contract-version"]);
  const errors = [];
  const requests = new Map();
  const released = new Set();
  const solves = new Map();
  const checked = new Set();
  page.on("pageerror", error => errors.push(error.message));

  // Run the real UI. No session, queue command or credential may reach a server.
  await page.route("**/*", async route => {
    const req = route.request();
    const url = new URL(req.url());
    if (url.origin !== base.origin) return route.abort();
    if (!url.pathname.startsWith("/v2/platform/microlab/")) {
      return ["GET", "HEAD"].includes(req.method()) ? route.continue() : route.abort();
    }
    const reply = json => route.fulfill({ status: 200, json, headers });
    switch (url.pathname.split("/").at(-1)) {
      case "device": return reply({
        available: true, host_token_saved: false, can_resume: false,
        preferences: { module_enabled: true, remember_on_host: false, auto_sign_in: false,
          profile_revision: "a".repeat(32) },
      });
      case "session": return reply({
        user_id: 71, username: "test-user", expires_at_ms: Date.now() + 3600000,
        session_handle: "deadbeef-0000-4000-8000-0123456789ab", host_token_saved: false,
      });
      case "workspace": return reply({ sessions: [], tasks: [], tasks_available: true, history_tasks: [] });
      case "pools": return reply({ pools: [] });
      case "runners": return reply({ runners: [] });
      case "queue": break;
      default: return route.abort();
    }
    const data = req.postDataJSON();
    const { operation, request_id: id } = data;
    if (operation === "catalog") return reply({
      operation, enabled: true, cpu_mpi_max_nodes: 6, cpu_mpi_box_solve_enabled: true, partitions: ["standard", "proxima-cpu"],
      workers: [], projects: [{ id: 12, name: "Thin films" }], activity: [], cpu_mpi_open_requests: [],
    });
    if (operation === "plan_cpu_mpi") {
      const { nodes: n, ranks_per_node: r, threads_per_rank: t, memory_mib_per_node: ram } = data.allocation;
      return reply({
        ...data, can_submit: false, allocation_sha256: "a".repeat(64), reasons: ["MPI_RUNTIME_UNQUALIFIED"],
        budget: { ranks: n*r, solver_cpus: n*r*t, allocated_cpus: n*(r*t+4), allocated_cpus_per_node: r*t+4,
          memory_mib: n*ram, slurm_cpus_per_task: t+4/r, concurrent_nodes: n*data.max_workers },
      });
    }
    if (operation === "reserve_cpu_mpi" && !requests.has(id)) {
      const task = 100 + requests.size;
      requests.set(id, {
        ...data, can_submit: false, allocation_sha256: "b".repeat(64),
        reservations: [{ task_id: task, attempt_id: "attempt" + task, slurm_job_id: String(3000 + task),
          status: "RUNNING", allocated_hosts: Array.from({ length: data.spec.allocation.nodes }, (_, i) => "n" + (i + 1)), control_host: "n1" }],
      });
      return reply(requests.get(id));
    }
    const receipt = requests.get(id);
    if (receipt && operation === "status_cpu_mpi") return reply({ ...receipt, operation });
    if (receipt && operation === "solve_cpu_mpi" && !solves.has(data.solve_id)) {
      const [row] = receipt.reservations;
      const { nodes, ranks_per_node: perNode } = receipt.spec.allocation;
      if (row.status === "RUNNING" && row.task_id === data.task_id && row.attempt_id === data.expected_attempt_id &&
          row.slurm_job_id === data.expected_slurm_job_id && data.model?.schema === "fullmag.cpu_mpi.box.v1") {
        const { model, ...identity } = data;
        solves.set(data.solve_id, { identity, model });
        return reply({ ...identity, engine: model.engine, nodes, ranks: nodes * perNode, state: "running", summary: null });
      }
    }
    const previous = solves.get(data.solve_id);
    if (receipt && previous && operation === "status_cpu_mpi_solve") {
      const { identity, model } = previous;
      const { nodes, ranks_per_node: perNode } = receipt.spec.allocation;
      if (Object.keys(data).length === Object.keys(identity).length &&
          Object.keys(identity).every(k => k === "operation" || data[k] === identity[k])) {
        checked.add(data.solve_id);
        return reply({ ...identity, operation, engine: model.engine, nodes, ranks: nodes * perNode,
          state: "succeeded", summary: { steps: model.steps, time_s: model.dt_s * model.steps,
            solve_seconds: 1, peak_rss_kib: 2048, mean_m: [1, 0, 0], energy_j: 0, max_unit_error: 0 } });
      }
    }
    if (receipt && operation === "release_cpu_mpi") {
      const [row] = receipt.reservations;
      if (row.task_id === data.task_id && row.attempt_id === data.expected_attempt_id &&
          row.slurm_job_id === data.expected_slurm_job_id && !released.has(id)) {
        row.status = "CANCELLED";
        released.add(id);
        return reply({ ...receipt, operation });
      }
    }
    errors.push("Unexpected reservation operation: " + operation);
    return route.abort();
  });

  await page.addInitScript(() => localStorage.setItem("fullmag.modules.microlab.enabled.v1", "true"));
  await page.goto(new URL("/home/microlab", base).href, { waitUntil: "domcontentloaded", timeout: 210000 });
  const button = name => page.getByRole("button", { name, exact: true });
  const select = async (name, value) => {
    await page.getByRole("combobox", { name, exact: true }).click();
    await page.getByRole("option", { name: value, exact: true }).click();
  };
  const form = page.getByRole("form", { name: "Sign in to MicroLab" }).first();
  const token = form.locator("input[type=password]");
  await token.click();
  await token.pressSequentially("synthetic-browser-only-fixture", { delay: 16 });
  await form.locator("button[type=submit]").click();
  await button("CPU nodes").click();

  for (const [label, mode] of modes) {
    for (const nodes of [2, 3, 5]) {
      const task = 100 + requests.size;
      const partition = nodes === 2 ? "standard" : "proxima-cpu";
      if (mode !== "pcss_runner") {
        await select("Launch mode", label);
        await select("Project", "Thin films");
      }
      await page.getByRole("combobox", { name: "Nodes per worker" }).selectOption(String(nodes));
      await button(partition).click();
      assert.equal(requests.size, task - 100, "Planning must not reserve nodes");
      await button("Reserve " + nodes + " nodes").click();
      await button("Solve CPU #" + task).click();
      const dialog = page.getByRole("dialog", { name: "CPU MPI solve" });
      for (const engine of ["fdm", "fem"]) {
        const model = { schema: "fullmag.cpu_mpi.box.v1", engine, cells: [8, 8, 8], spacing_m: [3e-9, 3e-9, 3e-9],
          steps: 4, dt_s: 2e-14, ms_a_m: 800000, aex_j_m: 1.3e-11, alpha: 0.02, gamma0_m_a_s: 221100,
          m0: [1, 0, 0], field_a_m: [0, 0, 0], demag: false };
        const before = solves.size;
        await dialog.locator("input[type=file]").setInputFiles({
          name: engine + ".json", mimeType: "application/json", buffer: Buffer.from(JSON.stringify(model)),
        });
        await dialog.getByText(engine.toUpperCase() + " · 8 × 8 × 8 cells", { exact: false }).waitFor();
        assert.equal(solves.size, before, "Preview must not start a Solve");
        await button("Confirm Solve CPU").click();
        await dialog.getByText("running", { exact: true }).waitFor();
        assert.equal(solves.size, before + 1);
        assert.deepEqual([...solves.values()].at(-1).model, model);
        await button("Check solve").click();
        await dialog.getByText("succeeded", { exact: true }).waitFor();
        assert.equal(await button("Confirm Solve CPU").isDisabled(), true);
        assert.equal(checked.size, solves.size);
      }
      await dialog.getByRole("button", { name: "Close", exact: true }).click();
      await button("Release #" + task).click();
      await page.getByText("#" + task + " · CANCELLED", { exact: true }).waitFor();
      const { spec } = [...requests.values()].at(-1);
      assert.equal(spec.allocation.ranks_per_node, nodes === 5 ? 1 : 2);
      assert.deepEqual([spec.mode, spec.allocation.nodes, spec.partition, spec.project_id],
        [mode, nodes, partition, mode === "pcss_runner" ? null : 12]);
      await button("New request").click();
    }
  }
  assert.equal(solves.size, 42);
  assert.equal(requests.size, 21);
  assert.equal(released.size, requests.size);
  assert.deepEqual(errors, []);
  console.log("MicroLab CPU MPI: 21 reservations, 42 Solve and status checks, 21 releases passed (simulated queue).");
} finally {
  await browser.close();
}
