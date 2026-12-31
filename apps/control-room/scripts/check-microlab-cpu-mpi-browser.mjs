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
      operation, enabled: true, cpu_mpi_max_nodes: 6, partitions: ["standard", "proxima-cpu"],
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
          status: "RUNNING", allocated_hosts: ["n1", "n2", "n3"].slice(0, data.spec.allocation.nodes), control_host: "n1" }],
      });
      return reply(requests.get(id));
    }
    const receipt = requests.get(id);
    if (receipt && operation === "status_cpu_mpi") return reply({ ...receipt, operation });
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
    for (const nodes of [2, 3]) {
      const task = 100 + requests.size;
      const partition = nodes === 2 ? "standard" : "proxima-cpu";
      if (mode !== "pcss_runner") {
        await select("Launch mode", label);
        await select("Project", "Thin films");
      }
      await button(nodes + " nodes").click();
      await button(partition).click();
      assert.equal(requests.size, task - 100, "Planning must not reserve nodes");
      await button("Reserve " + nodes + " nodes").click();
      await button("Release #" + task).click();
      await page.getByText("#" + task + " · CANCELLED", { exact: true }).waitFor();
      const { spec } = [...requests.values()].at(-1);
      assert.deepEqual([spec.mode, spec.allocation.nodes, spec.partition, spec.project_id],
        [mode, nodes, partition, mode === "pcss_runner" ? null : 12]);
      await button("New request").click();
    }
  }
  assert.equal(requests.size, 14);
  assert.equal(released.size, requests.size);
  assert.deepEqual(errors, []);
  console.log("MicroLab CPU MPI: 14 browser reservation and release cases passed (simulated queue).");
} finally {
  await browser.close();
}
