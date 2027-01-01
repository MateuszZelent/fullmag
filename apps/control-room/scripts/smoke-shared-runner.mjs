// Opt-in browser contract for a disposable Fullmag + MicroLab runner fixture.
// The caller owns login, the local backend, and the simulator of Slurm. No
// credentials or deployment defaults live here. Importing the module runs nothing.
import assert from "node:assert/strict";

const root = "/v2/platform/microlab/runners";
const home = "/home/microlab";
const chip = '[data-action="open-compute-engine"]';
const button = (where, name) => where.getByRole("button", { name, exact: true });

function pilot({ page, origin, project, offline }) {
  const url = new URL(origin);
  assert(["localhost", "127.0.0.1"].includes(url.hostname) && url.origin === origin);
  assert.equal(offline, true, "Use only with a simulated scheduler and a disposable test account.");
  assert(project.name && Number.isSafeInteger(project.id) && project.id > 0);
  const local = async (path, data) => {
    const response = await page.request.fetch(origin + path, data ? { method: "POST", data } : {});
    assert(response.ok(), `${path}: ${response.status()}`);
    return response.json();
  };
  const sessions = async () => (await local("/v2/sessions")).sessions;
  const wait = async (condition, description, ms = 60_000) => {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      const match = await condition();
      if (match) return match;
      await page.waitForTimeout(500);
    }
    throw new Error("Timed out waiting for " + description);
  };
  const runners = async () => {
    const tab = page.getByRole("tab", { name: /Shared runners/i });
    if (!await tab.isVisible()) await page.getByText("MicroLab", { exact: true }).first().click();
    await tab.click({ timeout: 45_000 });
    await page.locator(".fm-runner-panel").waitFor({ timeout: 45_000 });
  };
  const slot = async (id) => {
    const tab = page.locator(`[data-tab-kind=session][data-session-id="${id}"]`);
    await tab.click({ timeout: 60_000 });
    await wait(async () => (await tab.getAttribute("aria-selected")) === "true", "selected local session");
    await page.locator(chip).first().waitFor({ timeout: 45_000 });
    await page.getByText("film", { exact: true }).first().waitFor({ timeout: 45_000 });
    await wait(() => page.locator("canvas:visible").evaluateAll(nodes => nodes.some(el => {
      const gl = el.getContext("webgl2");
      return gl && !gl.isContextLost() && gl.drawingBufferWidth > 0 && gl.drawingBufferHeight > 0;
    })), "active WebGL viewport");
  };
  const engine = async () => {
    await page.locator(chip).first().click();
    const modal = page.getByRole("dialog", { name: "Compute Engine" });
    await modal.waitFor();
    return modal;
  };
  return { local, sessions, runners, slot, engine, wait };
}

async function apply(modal) {
  await button(modal, "Apply").click();
  await modal.waitFor({ state: "hidden" });
}

async function compute(ctx, fixture, runner, id, count) {
  const { page, readRunner } = fixture;
  const before = await readRunner(runner);
  assert.equal(before.steps.length, count);
  assert.equal(before.bindings.filter(b => b.session_id === id).length, 1);
  await ctx.wait(async () => /shared|runner/i.test(await page.locator(chip).first().innerText()), "runner binding");
  await button(page, "Compute Study").click();
  return ctx.wait(async () => {
    const d = await readRunner(runner);
    assert(d.steps.length <= count + 1, "duplicate step");
    assert.equal(d.runner_id, runner);
    return d.steps.length === count + 1 && d.steps.some(s => s.session_id === id && s.ready_seq === count + 1) && d;
  }, "one new ready step");
}

// First browser process. The fixture leaves the allocation pending until this returns.
export async function queueTwo(fixture, scenes, record) {
  const ctx = pilot(fixture);
  const { page, origin, project, readRunner, snapshot } = fixture;
  assert.equal((await ctx.sessions()).length, 0, "use a fresh backend");
  await page.goto(origin + home, { waitUntil: "domcontentloaded", timeout: 120_000 });
  await page.getByRole("tab", { name: /Shared runners/i }).waitFor({ timeout: 60_000 });
  await ctx.runners();
  await button(page, "Reserve a runner").click();
  const form = page.locator(".fm-runner-form");
  await form.waitFor({ timeout: 45_000 });
  const projectPicker = form.locator(".fm-ml-project");
  await projectPicker.press(project.name[0]);
  const search = page.getByPlaceholder("Project name or ID…");
  await search.waitFor();
  assert.equal(await search.inputValue(), project.name[0]);
  await search.fill(project.name);
  await page.getByRole("option").filter({ hasText: project.name }).click();
  await form.getByRole("radio", { name: /Standard CPU/i }).click();
  const values = { "runner-name": "Shared FDM CPU", "num-cpus": "10", "memory-gb": "24", "time-limit": "00:30:00", "idle-seconds": "900" };
  for (const [name, value] of Object.entries(values)) await form.locator(`[name="${name}"]`).fill(value);
  await button(form, "Check availability").click();
  await form.getByText("Ready to reserve", { exact: true }).waitFor();
  const image = form.locator("details.fm-runner-image");
  if (!(await image.evaluate(el => el.open))) await image.locator("summary").click();
  const shownRelease = (await image.locator("summary code").innerText()).trim();
  const shownDigest = (await image.locator(".fm-runner-image__digest code").innerText()).trim();
  assert.match(shownRelease, /^[a-f0-9]{12}-[a-f0-9]{20}$/);
  assert.match(shownDigest, /^[a-f0-9]{64}$/);
  await snapshot("reserve");
  const response = page.waitForResponse(r => r.url() === origin + root && r.request().method() === "POST");
  await button(form, "Reserve runner").click();
  const reservation = await response;
  assert(reservation.ok());
  const payload = reservation.request().postDataJSON();
  assert.equal(payload.project_id, project.id);
  assert.equal(payload.partition, "standard");
  assert.equal(payload.num_cpus, 10);
  assert.equal(payload.memory_gb, 24);
  assert.equal(payload.expected_release, shownRelease);
  assert.equal(payload.expected_sif_sha256, shownDigest);
  assert.match(payload.request_id, /^[0-9a-f]{8}-([0-9a-f]{4}-){3}[0-9a-f]{12}$/i);
  const { runner_id: runner, task_id: task } = await reservation.json();
  assert(runner && task);
  const receipt = { runner, task, ids: [] };
  await record(receipt);
  await page.locator("#runner-" + runner).waitFor();
  const reserved = await readRunner(runner);
  assert.equal(reserved.task_id, task);
  assert.equal(reserved.release, shownRelease);
  assert.equal(reserved.sif_sha256, shownDigest);
  await snapshot("reserved");

  // Create only the two input scenes through the local fixture API. All
  // scheduling, policy changes, Compute actions, detach and release use the UI.
  for (const letter of ["A", "B"]) {
    const session = await ctx.local("/v2/sessions", {
      name: "runner_" + letter, backend: "fdm", device: "cpu", precision: "double",
      replace_current: false, create_new_slot: true,
    });
    receipt.ids.push(session.session_id);
    const model = "/v2/sessions/" + session.session_id + "/model/";
    const initial = await ctx.local(model + "scene");
    const scene = structuredClone(scenes[letter]);
    const current = initial.scene_document ?? initial.document ?? initial;
    assert.equal(current.scene.id, session.session_id);
    assert.equal(Object.keys(current.objects ?? {}).length, 0);
    if (current.study.output_storage) scene.study.output_storage = current.study.output_storage;
    await ctx.local(model + "transactions", { kind: "replace_scene", base_revision: current.revision ?? initial.revision, scene });
  }
  await record(receipt);
  await page.goto(origin + "/session/runner_a", { waitUntil: "domcontentloaded", timeout: 120_000 });
  for (const [index, id] of receipt.ids.entries()) {
    await ctx.slot(id);
    const modal = await ctx.engine();
    await modal.locator(".fm-ce__modes").getByText("MicroLab", { exact: true }).click();
    await modal.getByText("Shared runner", { exact: true }).click();
    await modal.locator('select[name="shared-runner"]').selectOption(runner);
    await snapshot("attach-" + index);
    await apply(modal);
    await compute(ctx, fixture, runner, id, index);
    await snapshot("waiting-" + index);
  }
  await page.getByRole("tab", { name: "Home", exact: true }).click();
  await ctx.runners();
  const card = page.locator("#runner-" + runner);
  await button(card, "Queue & details").click();
  for (const letter of ["A", "B"]) await card.getByText("runner_" + letter, { exact: true }).waitFor();
  await card.scrollIntoViewIfNeeded();
  await snapshot("queue");
  return receipt;
}

// A fresh browser with the same device login; re-open both sessions and
// explicitly choose A's final magnetization for a third computation.
export async function resumeAndRelease(fixture, receipt) {
  const { page, origin, readRunner, snapshot, recordResults } = fixture;
  const { runner, task, ids } = receipt;
  const ctx = pilot(fixture);
  const localIds = (await ctx.sessions()).map(s => s.session_id);
  assert.deepEqual(new Set(localIds), new Set(ids));
  await page.goto(origin + "/session/runner_a", { waitUntil: "domcontentloaded", timeout: 120_000 });
  await ctx.slot(ids[0]);
  const delivered = async count => ctx.wait(async () => {
    const current = await readRunner(runner);
    assert.equal(current.task_id, task);
    assert.equal(current.bindings.length, 2);
    assert.equal(current.steps.length, count);
    for (const step of current.steps) {
      assert(!["cancelled", "failed", "outcome_unknown"].includes(step.state), step.reason ?? step.state);
    }
    return current.steps.every(s => s.state === "completed" &&
      ["acknowledged", "cleaned"].includes(s.delivery)) && current;
  }, "confirmed delivery to local storage", 150_000);
  const { steps, slurm_job_id: job } = await delivered(2);
  assert(job);
  const first = steps.find(s => s.ready_seq === 1);
  const second = steps.find(s => s.ready_seq === 2);
  assert.equal(first.session_id, ids[0]);
  assert.equal(second.session_id, ids[1]);
  const modal = await ctx.engine();
  const previous = modal.locator(".fm-ce__continuation select");
  await previous.waitFor({ timeout: 20_000 });
  const choices = await previous.evaluate(el => Array.from(el.options, o => o.value));
  assert(choices.includes(first.run_id) && !choices.includes(second.run_id));
  await previous.selectOption(first.run_id);
  await snapshot("continuation");
  await apply(modal);
  await compute(ctx, fixture, runner, ids[0], 2);
  const result = await delivered(3);
  assert.equal(result.slurm_job_id, job);
  const ordered = [...result.steps].sort((a, b) => a.ready_seq - b.ready_seq);
  assert.deepEqual(ordered.map(s => s.session_id), [ids[0], ids[1], ids[0]]);
  assert.equal(new Set(ordered.map(s => s.execution_id)).size, 3);
  for (const i of [1, 2]) assert(Date.parse(ordered[i - 1].finished_at) <= Date.parse(ordered[i].started_at));
  await recordResults(result);
  await page.getByRole("tab", { name: "Home", exact: true }).click();
  await ctx.runners();
  const card = page.locator("#runner-" + runner);
  await button(card, "Queue & details").click();
  await ctx.wait(async () => (await card.locator(".fm-runner-step-list li").count()) === 3, "three results in HOME");
  await card.scrollIntoViewIfNeeded();
  await snapshot("delivered");
  await page.getByText("Overview", { exact: true }).first().click();
  for (const [letter, count] of [["B", 1], ["A", 0]]) {
    await button(page, "Close runner_" + letter).click();
    await ctx.wait(async () => (await ctx.sessions()).length === count, "closed local session");
    await ctx.wait(async () => {
      const current = await readRunner(runner);
      assert.equal(current.slurm_job_id, job);
      assert.equal(current.accepting, true);
      return current.bindings.length === count;
    }, "only the closed session detached");
  }
  await ctx.runners();
  await button(card, "Drain & release").click();
  const alert = page.getByRole("alertdialog");
  await snapshot("release");
  await button(alert, "Drain & release").click();
  await alert.waitFor({ state: "hidden" });
  await ctx.wait(async () => ["closed", "released"].includes((await readRunner(runner)).state), "runner released");
  await button(page, "Refresh runner list").click({ timeout: 30_000 });
  await card.getByText(/^(Closed|Released)$/).first().waitFor();
  await snapshot("released");
}
