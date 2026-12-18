// Playwright probe for the disposable, waiting FEM coupon in this Compose group.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { setTimeout as sleep } from "node:timers/promises";
import { startBrowserQaLoopbackProxy } from "./lib/browser-qa-loopback-proxy.mjs";

const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
async function hashes() {
  return {
    runner: sha(await readFile(new URL(import.meta.url))),
    loopback_proxy: sha(await readFile(new URL("./lib/browser-qa-loopback-proxy.mjs", import.meta.url))),
  };
}
const objectId = "woodpile-coupon";
const hit = "L0:R1/L1:R1";
const root = "/v2/sessions/current";
const domain = root + "/meshing/meshes/shared-domain";
const policy = root + "/meshing/policies/objects/" + objectId;
const env = process.env;
const result = {
  schema: "fullmag.docker-dev-woodpile-result.v1",
  scenario: "woodpile", state: "failed", failure: null,
  browser_gpu_mode: env.CONTROL_ROOM_BROWSER_GPU_MODE,
  public_url: env.CONTROL_ROOM_PUBLIC_URL, probe_url: env.CONTROL_ROOM_URL,
  playwright_version: createRequire(import.meta.url)("playwright/package.json").version,
  source_sha256_before: await hashes(),
  object_id: objectId, errors: [], violations: [], images_sha256: {}, images_jpeg: {}, themes: {},
};
const timeout = Number(env.CONTROL_ROOM_BROWSER_QA_TIMEOUT_MS);
const deadline = Date.now() + timeout - 15_000;
const budget = () => Math.max(100, deadline - Date.now());
const digest = manifest => manifest.topology_fingerprint.replace(/^sha256:/, "");
let browser, proxy, page;
let phase = "admission";

async function get(path, session = result.session) {
  const scope = session && new URLSearchParams({
    session: session.session_id, epoch: session.session_epoch,
    request_scope_epoch: session.request_scope_epoch,
  }).toString();
  const response = await page.request.get(new URL(path, proxy.origin).href, {
    headers: { accept: "application/json", ...(scope ? { "x-fullmag-session-scope": scope } : {}) },
    timeout: Math.min(15_000, budget()),
  });
  assert(response.ok(), path + " HTTP " + response.status());
  return response.json();
}

// Use only the portable project byte endpoints. No server path, user archive,
// session replacement or solve is needed to validate a project round trip.
async function reopenProject(saved) {
  const post = async (suffix, data) => {
    const response = await page.request.post(new URL("/v2/persistence/projects" + suffix, proxy.origin).href,
      { data, timeout: Math.min(60_000, budget()), maxRetries: 0 });
    assert(response.ok(), "Project " + suffix + " HTTP " + response.status());
    return response.json();
  };
  const scene = await get(root + "/model/scene");
  assert.equal(scene.version, "scene.v2");
  assert.deepEqual(scene.objects.map(o => o.id), [objectId]);
  const blank = await post("", { name: "Woodpile coupon QA" });
  const display_name = "woodpile-qa.fms";
  const authored = await post("/authoring", {
    display_name, archive_base64: blank.archive_base64, expected_project_id: blank.project_id,
    expected_revision: blank.revision, scene_document: scene,
  });
  const opened = await post("/open", { display_name, archive_base64: authored.archive_base64 });
  assert.equal(opened.project_id, blank.project_id);
  assert.equal(opened.revision, authored.revision);
  assert(opened.revision > blank.revision && opened.source_hash);
  const archiveHash = sha(Buffer.from(authored.archive_base64, "base64"));
  assert.equal(opened.source_hash.replace(/^sha256:/, ""), archiveHash);
  const reopened = opened.authoring_scene_document;
  assert.deepEqual(reopened.objects.map(o => o.id), [objectId]);
  assert.deepEqual(reopened.objects[0].geometry, scene.objects[0].geometry);
  const rules = reopened.objects[0].object_mesh.size_fields.filter(f => f.kind === "LocalRule");
  assert.deepEqual(rules.map(f => f.params), saved);
  return { project_id: opened.project_id, revision: opened.revision, reopened: true,
    archive_sha256: archiveHash,
    source_hash: opened.source_hash.replace(/^sha256:/, ""), rule_id: rules[0].params.id };
}

async function fixture() {
  const { session, solver, lifecycle } = await get(root + "/status", null);
  assert.equal(session.name, "woodpile_mesh_qa");
  assert.equal(solver.state, "awaiting_command");
  assert.equal(lifecycle.commandability, "allowed");
  const keys = ["session_id", "session_epoch", "request_scope_epoch", "name"];
  assert(keys.every(k => typeof session[k] === "string" && session[k].length > 0));
  return Object.fromEntries(keys.map(k => [k, session[k]]));
}

async function canvas() {
  const state = await page.evaluate(() => {
    for (const element of document.querySelectorAll("canvas")) {
      const box = element.getBoundingClientRect();
      if (box.width < 160 || box.height < 120 || !element.checkVisibility()) continue;
      const gl = element.getContext("webgl2");
      if (gl) return { visible: true, context_lost: gl.isContextLost(),
        width: gl.drawingBufferWidth, height: gl.drawingBufferHeight };
    }
  });
  assert(state?.visible && !state.context_lost && state.width > 0 && state.height > 0);
  return state;
}

async function capture(stage) {
  result.themes[stage] = await page.evaluate(() => document.documentElement.dataset.theme);
  assert.equal(result.themes[stage], stage === "reopened" ? "light" : "dark");
  const jpg = await page.screenshot({ type: "jpeg", quality: 62, animations: "disabled", timeout: budget() });
  assert(jpg.length < 350_000);
  result.images_sha256[stage] = sha(jpg);
  result.images_jpeg[stage] = jpg.toString("base64");
}

async function openMesh() {
  const node = id => page.locator('.fm-explorer [role=treeitem][data-node-id="' + id + '"]');
  const owner = node("model:object:" + objectId);
  const target = node("model:object:" + objectId + ":mesh");
  await owner.waitFor({ timeout: Math.min(90_000, budget()) });
  await owner.click();
  if (!await target.isVisible() && await owner.getAttribute("aria-expanded") === "false") await owner.dblclick();
  await target.click();
  return page.locator(".fm-inspector");
}

async function run() {
  assert.equal(env.CONTROL_ROOM_BROWSER_QA_SCENARIO, "woodpile");
  assert.equal(result.playwright_version, env.CONTROL_ROOM_EXPECTED_PLAYWRIGHT_VERSION);
  assert.deepEqual(result.source_sha256_before, JSON.parse(env.CONTROL_ROOM_WOODPILE_SOURCE_SHA256));
  assert(Number.isInteger(timeout) && timeout >= 30_000 && timeout <= 900_000);
  proxy = await startBrowserQaLoopbackProxy(result.public_url, result.probe_url);
  const { chromium } = await import("playwright");
  browser = await chromium.launch({ headless: true, args: [
    "--no-sandbox", "--disable-dev-shm-usage", "--enable-unsafe-swiftshader", "--use-angle=swiftshader-webgl",
  ] });
  page = await browser.newPage({ viewport: { width: 1680, height: 980 }, serviceWorkers: "block" });
  page.setDefaultTimeout(30_000);
  page.on("pageerror", e => {
    if (result.errors.length < 8) result.errors.push(String(e.message).slice(0, 256));
  });
  await page.addInitScript(() => {
    if (!localStorage.getItem("fullmag.control-room.theme")) localStorage.setItem("fullmag.control-room.theme", "dark");
    window.__FULLMAG_CONFIG__ = { ...window.__FULLMAG_CONFIG__, enableAuditHooks: true };
  });
  phase = "waiting session";
  await page.goto(new URL("/workspace", proxy.origin).href,
    { waitUntil: "domcontentloaded", timeout: Math.min(100_000, budget()) });
  result.session = await fixture();
  const scene = await get(root + "/model/scene");
  assert.equal(scene.objects.length, 1);
  assert.equal(scene.objects[0].id, objectId);
  assert.equal(scene.objects[0].geometry.geometry_kind, "Woodpile");
  const local = async () => ((await get(policy)).config?.size_fields ?? [])
    .filter(f => f.kind === "LocalRule").map(f => f.params);
  assert.equal((await local()).length, 0, "Restart the dedicated fixture before repeating QA.");
  const baseline = await get(domain + "/manifest");
  assert(baseline.generation_id);
  phase = "airbox";
  await page.locator('[data-node-id="model:airbox"]').click();
  const air = await page.locator('[data-inspector-owner="airbox-overview"]').elementHandle();
  await page.evaluate(path => window.__FULLMAG_CONTROL_ROOM_AUDIT__.invalidateResource(path, Date.now()+1),
    domain + "/manifest");
  await page.waitForFunction(el => el.isConnected, air);
  phase = "section A";
  const inspector = await openMesh();
  const fields = inspector.locator("[data-slot=local-mesh-rules]");
  const panel = page.locator("[data-slot=mesh-3d-selection]");
  const button = (el, name) => el.getByRole("button", { name, exact: true });
  const tab = name => inspector.getByText(name, { exact: true }).first().click();
  await tab("Refinement & Fields");
  await panel.getByLabel("Crossing", { exact: true }).selectOption(hit);
  result.canvas = await canvas();
  await button(panel, "Pin section A").click();
  await panel.getByText(/A · Z = .* · [1-9]\d* cells/).waitFor();
  await capture("before");
  phase = "stage central rule";
  // The symmetric coupon and air domain are centred at the origin. A previous
  // keyboard selection must not override a subsequent click on another marker.
  const crossing = panel.getByLabel("Crossing", { exact: true });
  await crossing.selectOption("L0:R0/L1:R0");
  const center = await page.evaluate(() => {
    const canvas = Array.from(document.querySelectorAll("canvas")).find(el =>
      el.checkVisibility() && el.clientWidth >= 160 && el.clientHeight >= 120 && el.getContext("webgl2"));
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();
    return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
  });
  assert(center);
  await page.mouse.move(center.x, center.y);
  await panel.getByRole("status").filter({ hasText: hit }).first().waitFor();
  await page.mouse.click(center.x, center.y);
  await fields.getByLabel("Crossing ID", { exact: true }).waitFor();
  assert.equal(await crossing.inputValue(), hit);
  assert.equal(await fields.getByLabel("Crossing ID", { exact: true }).inputValue(), hit);
  result.selection = { hit_id: hit, method: "canvas-pointer" };
  phase = "invalid size preserves published mesh";
  const size = fields.getByLabel("Max size (nm)", { exact: true });
  await size.fill("0");
  await size.press("Tab");
  await fields.getByRole("status").filter({ hasText: "requires a positive size" }).waitFor();
  assert.equal(digest(await get(domain + "/manifest")), digest(baseline));
  assert.deepEqual(await local(), []);
  result.retained_after_invalid_input = true;
  phase = "edit central rule";
  for (const [label, value] of [["Max size", "2"], ["Transition", "10"], ["Radius", "20"]]) {
    const input = fields.getByLabel(label + " (nm)", { exact: true });
    await input.fill(value);
    await input.press("Tab");
    assert.equal(Number(await input.inputValue()), Number(value));
  }
  const list = fields.getByRole("listitem");
  await button(fields, "Duplicate rule").click();
  await list.nth(1).waitFor();
  await button(fields, "Undo rule edit").click();
  await list.nth(1).waitFor({ state: "detached" });
  await button(fields, "Redo rule edit").click();
  await list.nth(1).waitFor();
  await button(fields, "Delete rule").click();
  await list.nth(1).waitFor({ state: "detached" });
  assert.equal(await list.count(), 1);
  await capture("draft");
  phase = "conflicting revision";
  const shell = await inspector.elementHandle();
  const apply = inspector.locator("[data-slot=inspector-commit-bar]").getByRole("button", { name: /^Apply\b/ });
  const put = r => r.request().method() === "PUT" && new URL(r.url()).pathname === policy;
  const policyURL = url => url.pathname === policy;
  let writes = 0;
  let lostSave = false;
  let conflictRevision;
  const interceptPolicy = async route => {
    const req = route.request();
    if (req.method() !== "PUT") return route.continue();
    const body = req.postDataJSON();
    assert(Number.isSafeInteger(body.expected_revision));
    writes++;
    if (writes === 1) {
      // Model a second writer in the same disposable fixture. The original
      // request must then receive a genuine conflict from the API.
      const concurrent = structuredClone(body);
      concurrent.config.size_fields[0].params.name = "Concurrent revision";
      const other = await route.fetch({ postData: concurrent, maxRetries: 0 });
      assert(other.ok());
      conflictRevision = (await other.json()).revision;
      assert(conflictRevision > body.expected_revision);
      return route.continue();
    }
    assert.equal(writes, 2);
    assert.equal(body.expected_revision, conflictRevision);
    const committed = await route.fetch({ maxRetries: 0 });
    assert(committed.ok());
    lostSave = true;
    return route.abort("failed");
  };
  await page.route(policyURL, interceptPolicy);
  const [refused] = await Promise.all([page.waitForResponse(put), apply.click()]);
  assert.equal(refused.status(), 409);
  await button(inspector, "Keep draft").waitFor();
  assert.equal(await fields.getByLabel("Crossing ID", { exact: true }).inputValue(), hit);
  await button(inspector, "Keep draft").click();
  phase = "lost policy acknowledgement";
  await Promise.all([
    page.waitForResponse(r => lostSave && r.request().method() === "GET" && new URL(r.url()).pathname === policy && r.ok()),
    apply.click(),
  ]);
  assert.equal(writes, 2);
  await page.unroute(policyURL, interceptPolicy);
  result.policy = { conflict_status: refused.status(), draft_preserved: true,
    readback_after_loss: lostSave, writes };

  assert(await shell.evaluate(el => el.isConnected && el === document.querySelector(".fm-inspector")));
  const saved = await local();
  assert.equal(saved.length, 1);
  assert.notEqual(saved[0].name, "Concurrent revision");
  assert.equal(saved[0].target.hit_id, hit);
  assert.equal(saved[0].hmax, 2e-9);
  result.rule = { id: saved[0].id, hmax_m: saved[0].hmax };
  phase = "cancel";
  let buildRequests = 0;
  page.on("request", r => {
    if (r.method() === "POST" && new URL(r.url()).pathname === root + "/simulation/commands"
        && r.postDataJSON().kind === "mesh_build") buildRequests++;
  });
  await tab("Policy & Strategy");
  const build = button(inspector, "Build Domain from Selection");
  const dialog = page.locator(".fm-mesh-build-confirm__footer");
  await build.click();
  await button(dialog, "Cancel").click();
  assert.equal(digest(await get(domain + "/manifest")), digest(baseline));
  assert.equal(buildRequests, 0);
  result.cancelled_before_submit = true;
  phase = "rebuild";
  const commandURL = url => url.pathname === root + "/simulation/commands";
  const submissions = [];
  const interceptBuild = async route => {
    const request = route.request();
    if (request.method() !== "POST" || request.postDataJSON().kind !== "mesh_build") return route.continue();
    const key = request.headers()["idempotency-key"];
    assert(key && key === request.postDataJSON().client_intent_id);
    const response = await route.fetch({ maxRetries: 0 });
    assert(response.ok());
    const ack = await response.json();
    assert(ack.accepted && ack.command_id);
    submissions.push({ key, body: sha(request.postDataBuffer()), id: ack.command_id });
    // Lose both acknowledgements, including the transport's one exact replay.
    // The command observer must recover the single accepted operation by intent.
    assert(submissions.length <= 2);
    if (submissions.length === 2) assert.deepEqual(submissions[0], submissions[1]);
    return route.abort("failed");
  };
  await page.route(commandURL, interceptBuild);
  await build.click();
  const [detailResponse] = await Promise.all([
    page.waitForResponse(r => submissions.length === 2 && r.request().method() === "GET" && r.ok()
      && decodeURIComponent(new URL(r.url()).pathname) === root + "/simulation/commands/" + submissions[0].id),
    button(dialog, "Accept & Build").click(),
  ]);
  const detail = await detailResponse.json();
  assert.equal(detail.command_id, submissions[0].id);
  assert.equal(detail.client_intent_id, submissions[0].key);
  await page.unroute(commandURL, interceptBuild);
  result.recovery = { submitted: buildRequests, command_id: detail.command_id,
    body_sha256: submissions[0].body, matched_intent: true, identical: true };
  let current;
  while (budget() > 2_000) {
    await sleep(1500);
    const manifest = await get(domain + "/manifest");
    if (manifest.generation_id && manifest.generation_id !== baseline.generation_id) {
      current = manifest;
      break;
    }
  }
  assert(current, "No new mesh generation published within the browser budget.");
  if (await dialog.isVisible()) await button(dialog, "Close").click();
  const report = await get(domain + "/realized-size-fields");
  assert.equal(report.mesh_generation_id, current.generation_id);
  const rows = report.realized_size_fields.fields.filter(r => r.rule_id === saved[0].id
    && r.hit_id === hit && r.status === "applied");
  assert.equal(rows.length, 1);
  assert(rows[0].measurement?.count > 0 && rows[0].measurement.median_m > 0);
  result.build = { generation: current.generation_id, applied_hits: rows.length,
    count: rows[0].measurement.count, median_m: rows[0].measurement.median_m };
  phase = "compare same plane";
  await tab("Refinement & Fields");
  await button(panel, "Compare B").click({ timeout: Math.min(budget(),60_000) });
  await panel.getByText(/B · [1-9]\d* cells/).waitFor();
  await capture("comparison");
  assert.notEqual(digest(current), digest(baseline));
  result.comparison = { before_sha256: digest(baseline), after_sha256: digest(current), passed: true };
  phase = "portable project reopen";
  result.project = await reopenProject(saved);
  phase = "reopen";
  await page.evaluate(() => localStorage.setItem("fullmag.control-room.theme", "light"));
  await page.reload({ waitUntil: "domcontentloaded", timeout: budget() });
  await openMesh();
  await tab("Refinement & Fields");
  await list.first().waitFor();
  assert.equal(await fields.getByLabel("Crossing ID", { exact: true }).inputValue(), hit);
  assert.deepEqual(await local(), saved);
  assert.equal(buildRequests, 2);
  result.session_after = await fixture();
  assert.deepEqual(result.session_after, result.session);
  result.canvas_after = await canvas();
  await capture("reopened");
}

try {
  await run();
  result.source_sha256_after = await hashes();
  result.proxy_failures = proxy.failures;
  assert.deepEqual(result.source_sha256_before, result.source_sha256_after);
  assert.equal(result.errors.length + result.proxy_failures.length, 0);
  result.state = "passed";
} catch (error) {
  result.failure = phase + " · " + String(error.message).replace(/Bearer\s+\S+/gi, "[redacted]").slice(0, 900);
  process.exitCode = 1;
} finally {
  await browser?.close();
  await proxy?.close();
  console.log(JSON.stringify(result));
}
