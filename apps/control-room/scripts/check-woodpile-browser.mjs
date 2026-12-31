// Playwright probe for the disposable, waiting FEM coupon in this Compose group.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { isDeepStrictEqual, promisify } from "node:util";
import { preparationProbeFailure, preparationProbeTimeout } from "./lib/stage-recovery-browser.mjs";
import { startBrowserQaLoopbackProxy } from "./lib/browser-qa-loopback-proxy.mjs";

const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
async function hashes() {
  return {
    runner: sha(await readFile(new URL(import.meta.url))),
    loopback_proxy: sha(await readFile(new URL("./lib/browser-qa-loopback-proxy.mjs", import.meta.url))),
    inspector: sha(await readFile(new URL("./smoke-inspector.mjs", import.meta.url))),
    stage_recovery: sha(await readFile(new URL("./lib/stage-recovery-browser.mjs", import.meta.url))),
    request_budget: sha(await readFile(new URL("./lib/inspector-request-budget.mjs", import.meta.url))),
    microlab_fixture: sha(await readFile(new URL("./lib/microlab-device-fixture.mjs", import.meta.url))),
    workspace_navigation: sha(await readFile(new URL("./lib/workspace-navigation-browser.mjs", import.meta.url))),
    session_errors: sha(await readFile(new URL("./lib/session-error-history-fixture.mjs", import.meta.url))),
    commit_trace: sha(await readFile(new URL("./lib/inspector-commit-trace.mjs", import.meta.url))),
  };
}
const objectId = "woodpile-coupon";
const hit = "L0:R1/L1:R1";
const root = "/v2/sessions/current";
const domain = root + "/meshing/meshes/shared-domain";
const policy = root + "/meshing/policies/objects/" + objectId;
const env = process.env;
const result = {
  schema: "fullmag.docker-dev-woodpile-result.v2",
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
const catalogRequests = [];

async function get(path, session = result.session) {
  const scope = session?.session_scope ?? (session && new URLSearchParams({
    session: session.session_id, epoch: session.session_epoch,
    request_scope_epoch: session.request_scope_epoch,
  }).toString());
  const response = await page.request.get(new URL(path, proxy.origin).href, {
    headers: { accept: "application/json", ...(scope ? { "x-fullmag-session-scope": scope } : {}) },
    timeout: Math.min(15_000, budget()),
  });
  assert(response.ok(), path + " HTTP " + response.status());
  if (response.status() === 204 && path === domain + "/manifest") return {};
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

// Only alias the exact admitted session. Other tabs can run on the same origin.
function fixturePath(url) {
  const path = url.pathname;
  const target = "/v2/sessions/" + encodeURIComponent(result.session.session_id);
  return path.startsWith(target + "/") ? root + path.slice(target.length) : path;
}

async function fixture() {
  const { session, solver, lifecycle } = await get(root + "/status", null);
  assert.equal(session.name, "woodpile_mesh_qa");
  assert(["awaiting_command", "waiting_for_compute"].includes(solver.state),
    `Expected the fixture to be ready for commands, got ${solver.state}`);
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
  assert.equal(result.themes[stage], ["reopened", "edges"].includes(stage) ? "light" : "dark");
  const jpg = await page.screenshot({ type: "jpeg", quality: 56, animations: "disabled", timeout: budget() });
  assert(jpg.length < 290_000);
  result.images_sha256[stage] = sha(jpg);
  result.images_jpeg[stage] = jpg.toString("base64");
}

// A manual exception remains visible as a skipped hit and contributes no field.
function measuredHit(report, ruleId, hitId, basis, excludedId = null) {
  const fields = report.realized_size_fields;
  assert.notEqual(fields.source, "unavailable");
  const rows = fields.fields.filter(row => row.rule_id === ruleId);
  const ids = excludedId ? [hitId, excludedId] : [hitId];
  assert.deepEqual(rows.map(row => row.hit_id).sort(), ids.sort());
  const row = rows.find(item => item.hit_id === hitId);
  if (excludedId) {
    const excluded = rows.find(item => item.hit_id === excludedId);
    assert.equal(excluded.owner_object_id, objectId);
    assert.equal(excluded.status, "skipped");
    assert.notEqual(excluded.applied, true);
    assert.equal(excluded.reason, "excluded");
    assert.equal(excluded.measurement?.status, "excluded");
    assert.deepEqual(excluded.coverage, row.coverage);
  }
  assert.equal(row.owner_object_id, objectId);
  assert.equal(row.status, "applied");
  assert.notEqual(row.applied, false);
  const m = row.measurement;
  assert.equal(m?.status, "measured", hitId + " · " + (m?.reason ?? "missing measurement"));
  assert.equal(m.metric, "tet4_longest_edge");
  assert.equal(m.basis, basis);
  assert([m.median_m, m.p95_m, m.max_m].every(v => Number.isFinite(v) && v > 0));
  assert(m.median_m <= m.p95_m && m.p95_m <= m.max_m);
  assert([m.count, m.magnetic_count, m.air_count].every(v => Number.isSafeInteger(v) && v >= 0));
  assert(m.count > 0 && m.count === m.magnetic_count + m.air_count);
  assert.equal(row.expected_hits, ids.length);
  assert.equal(row.excluded_hits, ids.length - 1);
  assert.deepEqual(row.coverage, {
    expected: ids.length, found: ids.length, excluded: ids.length - 1,
    applied: 1, measured: 1, unmeasured: 0, complete: true,
  });
  if (basis === "cad_edge") {
    const target = row.resolved_target;
    assert.equal(row.kind, "CadSelection");
    assert.equal(target.kind, "cad");
    assert.equal(target.level, "edge");
    assert.equal(target.entity_id, hitId);
    assert.deepEqual(target.object_ids, [objectId]);
    assert.equal(target.intersection, true);
    assert.equal(target.seam, false);
    assert.equal(target.material, false);
    assert(target.angle_deg >= 160 && target.angle_deg < 179);
    assert.equal(target.scope, "both");
    assert(m.magnetic_count > 0 && m.air_count > 0, "Both sides of the CAD arc need Tet4 samples");
    const { material, air } = target.transition_by_side;
    // At growth 1.6 the 30 nm air background needs a longer transition
    // than the requested 12 nm on the 5 nm magnetic background.
    assert(Math.abs(material - 12e-9) < 1e-18);
    assert(Math.abs(air - (30e-9 - 1.5e-9) / (1.6 - 1)) < 1e-18);
    assert.equal(target.effective_transition, Math.max(material, air));
  }
  return row;
}

async function openMesh(ownerId = objectId) {
  const node = id => page.locator('.fm-explorer [role=treeitem][data-node-id="' + id + '"]');
  const owner = node("model:object:" + ownerId);
  const target = node("model:object:" + ownerId + ":mesh");
  await owner.waitFor({ timeout: Math.min(90_000, budget()) });
  await owner.locator(".fm-explorer-tree-row__label").click();
  if (!await target.isVisible() && await owner.getAttribute("aria-expanded") === "false") await owner.press("ArrowRight");
  await target.locator(".fm-explorer-tree-row__label").click();
  return page.locator(".fm-inspector");
}

// Both fixture names are already canonical slugs. The ID disambiguates other sessions on this origin.
function fixtureDocument(session) {
  assert(typeof session.session_id === "string" && session.session_id.length > 0);
  return new URL("/session/" + encodeURIComponent(session.session_id) + "~" + session.name + "/3dview", proxy.origin);
}

// The optional second fixture is read-only. Never apply or build in the presentation tab.
async function previewNickel() {
  const name = "woodpile_ni_cad_28";
  const matches = (await get("/v2/sessions", null)).sessions.filter(row => row.name === name);
  if (!matches.length) return;
  phase = "Ni reference admission";
  assert.equal(matches.length, 1);
  const [session] = matches;
  assert.notEqual(session.session_id, result.session.session_id);
  assert(!session.current && session.session_scope);
  const path = "/v2/sessions/" + encodeURIComponent(session.session_id) + "/model/scene";
  const before = await get(path, session);
  assert.deepEqual(before.objects.map(row => row.id), ["woodpile-ni"]);
  const { geometry, object_mesh } = before.objects[0];
  assert.equal(geometry.geometry_kind, "Difference");
  function counts(node) {
    const p = node.geometry_params;
    if (node.geometry_kind === "Union") return [...counts(p.a), ...counts(p.b)];
    if (node.geometry_kind === "Transform") return counts(p.child);
    if (node.geometry_kind === "Translate") return counts(p.base);
    assert.equal(node.geometry_kind, "Woodpile");
    assert.equal(p.layers, 1);
    return [p.rods_per_layer];
  }
  const layers = counts(geometry.geometry_params.base);
  assert.deepEqual(layers, [4, 4, 3, 3, 4, 4, 3, 3]);
  assert.deepEqual(counts(geometry.geometry_params.tool), layers);
  const rule = object_mesh.size_fields.find(f => f.kind === "LocalRule" && f.params.id === "ni-crossing-2-3")?.params;
  assert(rule?.enabled && rule.target.mode === "manual" && rule.target.level === "edge");
  assert.equal(rule.target.include.length, 4);
  assert.equal(rule.target.thickness, 20e-9);
  phase = "Ni reference Edge preview";
  const nickel = fixtureDocument(session);
  await page.addInitScript((target) => {
    if (location.href !== target) return;
    // Inspect the actual SI positions uploaded by Three.js. The saved scene
    // alone cannot reveal a renderer that collapses Translate.by to z = 0.
    const expected = new Set();
    [-1236, -886, -529, -179, 179, 529, 886, 1236].forEach((z, layer) => {
      for (const offset of layer % 4 < 2 ? [-1500, -500, 500, 1500] : [-1000, 0, 1000]) {
        for (const end of [-2155, 2155]) {
          expected.add((layer % 2 ? [end, offset, z] : [offset, end, z]).join(","));
        }
      }
    });
    const proto = WebGL2RenderingContext.prototype;
    const upload = proto.bufferData;
    proto.bufferData = function (...args) {
      const result = upload.apply(this, args);
      const data = args[1];
      if (args[0] === this.ARRAY_BUFFER && data instanceof Float32Array && data.length % 3 === 0) {
        const found = new Set();
        for (let i = 0; i < data.length; i += 3) {
          const x = Math.round(data[i] * 1e9), y = Math.round(data[i + 1] * 1e9);
          if (Math.max(Math.abs(x), Math.abs(y)) !== 2155) continue;
          const key = [x, y, Math.round(data[i + 2] * 1e9)].join(",");
          if (expected.has(key)) found.add(key);
        }
        window.__niRenderedTips = Math.max(window.__niRenderedTips || 0, found.size);
        if (found.size === expected.size) proto.bufferData = upload;
      }
      return result;
    };
  }, nickel.href);
  await page.goto(nickel.href, { waitUntil: "domcontentloaded", timeout: budget() });
  await openMesh("woodpile-ni");
  phase = "Ni reference rendered end points";
  await page.waitForFunction(() => window.__niRenderedTips === 56, null, { timeout: Math.min(45_000, budget()) });
  const renderedTips = await page.evaluate(() => window.__niRenderedTips);
  phase = "Ni reference Edge selection";
  await page.locator(".fm-ribbon__tab").filter({ hasText: /^Mesh$/i }).click();
  await page.locator(".fm-ribbon").getByRole("button", { name: "Edge", exact: true }).click();
  const cad = page.locator('[data-slot="cad-selection"]');
  const ready = cad.getByText(/^4 selected · [1-9]\d* available$/);
  await ready.or(cad.getByText(/^CAD catalog unavailable\./)).first()
    .waitFor({ timeout: Math.min(390_000, budget()) });
  assert(await ready.isVisible(), await cad.getByRole("status").first().innerText());
  const read = async thickness => {
    await page.waitForFunction(value => {
      const current = window.__FULLMAG_READ_VIEWPORT_3D_CAD__?.();
      return current?.level === "edge" && current.zones > 0 && Math.abs(current.thickness - value) < 1e-18;
    }, thickness, { timeout: Math.min(60_000, budget()) });
    const state = await page.evaluate(() => window.__FULLMAG_READ_VIEWPORT_3D_CAD__());
    assert.equal(state.revision, before.revision);
    assert.deepEqual(state.selected.sort(), [...rule.target.include].sort());
    return state;
  };
  const initial = await read(20e-9);
  // A cold OCC build can outlive the generic resource timer. A later
  // successful retry would hide the wasted server-side work.
  const nickelRequests = catalogRequests.filter(entry => entry.phase === phase);
  assert.equal(nickelRequests.filter(entry => entry.status === 200).length, 1);
  assert(!nickelRequests.some(entry => entry.status === "aborted" && entry.elapsed >= 29_000),
    JSON.stringify(nickelRequests));
  await cad.scrollIntoViewIfNeeded();
  await capture("nickel");
  phase = "Ni reference thickness draft";
  const thickness = cad.getByLabel("Thickness (nm)", { exact: true });
  await thickness.fill("25");
  await thickness.press("Tab");
  const draft = await read(25e-9);
  await thickness.fill("20");
  await thickness.press("Tab");
  await read(20e-9);
  assert.deepEqual(await get(path, session), before);
  result.nickel = { name, session_id: session.session_id, object_id: "woodpile-ni",
    revision: before.revision, unchanged: true, sublayers: layers.length, rendered_tips: renderedTips,
    rods: layers.reduce((sum, n) => sum + n, 0), selected: initial.selected, zones: initial.zones,
    thickness_m: initial.thickness, preview_m: draft.thickness, canvas: await canvas() };
}

async function run() {
  assert.equal(env.CONTROL_ROOM_BROWSER_QA_SCENARIO, "woodpile");
  assert.equal(result.playwright_version, env.CONTROL_ROOM_EXPECTED_PLAYWRIGHT_VERSION);
  assert.deepEqual(result.source_sha256_before, JSON.parse(env.CONTROL_ROOM_WOODPILE_SOURCE_SHA256));
  assert(Number.isInteger(timeout) && timeout >= 30_000 && timeout <= 900_000);
  proxy = await startBrowserQaLoopbackProxy(result.public_url, result.probe_url);
  // Reuse the frontend through this proxy. The Inspector fixture owns v2 and
  // exits with a fresh browser closed before the live coupon gets a page.
  phase = "isolated FEM preparation recovery";
  const limitMs = preparationProbeTimeout(budget());
  const started = performance.now();
  const { stdout } = await promisify(execFile)(process.execPath, [
    fileURLToPath(new URL("./smoke-inspector.mjs", import.meta.url)),
  ], {
    env: {
      ...env,
      CONTROL_ROOM_INSPECTOR_STAGE_RECOVERY: "preparation",
      CONTROL_ROOM_INSPECTOR_REPORT_DIR: "/tmp/woodpile-preparation",
      CONTROL_ROOM_URL: new URL("/workspace", proxy.origin).href,
      CONTROL_ROOM_UPSTREAM_URL: "",
    },
    timeout: limitMs,
    maxBuffer: 256 * 1024,
  }).catch(error => {
    throw new Error(preparationProbeFailure(error, Math.ceil(performance.now() - started), limitMs));
  });
  let proof;
  try { proof = JSON.parse(stdout); } catch { throw new Error("Invalid preparation proof JSON"); }
  assert(isDeepStrictEqual(proof, {
    phase: "preparation", stage_id: "relax", cause: "host-ledger-busy",
    automatic_retries: 0, retry_requests: 1, command_requests: 0,
    scoped: true, stale_kept: true, cleared: true,
  }), "Unexpected preparation proof");
  result.preparation_recovery = proof;
  phase = "admission";
  const { chromium } = await import("playwright");
  browser = await chromium.launch({ headless: true, args: [
    "--no-sandbox", "--disable-dev-shm-usage", "--enable-unsafe-swiftshader", "--use-angle=swiftshader-webgl",
  ] });
  page = await browser.newPage({ viewport: { width: 1920, height: 1180 }, serviceWorkers: "block" });
  page.setDefaultTimeout(30_000);
  // Only collect timings and status codes, never URLs, bodies or session headers.
  page.on("request", request => {
    if (!new URL(request.url()).pathname.endsWith("/meshing/cad-entities.bin") || catalogRequests.length >= 8) return;
    const started = Date.now();
    const entry = { phase, status: "pending" };
    catalogRequests.push(entry);
    void request.response().then(response => {
      entry.status = response?.status() ?? "aborted";
      entry.elapsed = Date.now() - started;
    }).catch(() => { entry.status = "failed"; });
  });
  page.on("pageerror", e => {
    if (result.errors.length < 8) result.errors.push(String(e.message).slice(0, 256));
  });
  await page.addInitScript(() => {
    if (!localStorage.getItem("fullmag.control-room.theme")) localStorage.setItem("fullmag.control-room.theme", "dark");
    window.__FULLMAG_CONFIG__ = { ...window.__FULLMAG_CONFIG__, enableAuditHooks: true };
  });
  phase = "waiting session";
  result.session = await fixture();
  const coupon = fixtureDocument(result.session);
  await page.goto(coupon.href, { waitUntil: "domcontentloaded", timeout: Math.min(100_000, budget()) });
  assert.deepEqual(await fixture(), result.session);
  await previewNickel();
  if (result.nickel) {
    phase = "return to coupon";
    await page.goto(coupon.href, { waitUntil: "domcontentloaded", timeout: budget() });
    assert.deepEqual(await fixture(), result.session);
  }
  const scene = await get(root + "/model/scene");
  assert.equal(scene.objects.length, 1);
  assert.equal(scene.objects[0].id, objectId);
  assert.equal(scene.objects[0].geometry.geometry_kind, "Woodpile");
  const local = async () => ((await get(policy)).config?.size_fields ?? [])
    .filter(f => f.kind === "LocalRule").map(f => f.params);
  assert.equal((await local()).length, 0, "Restart the dedicated fixture before repeating QA.");
  phase = "build initial mesh for waiting study";
  let baseline = await get(domain + "/manifest");
  if (!baseline.generation_id) {
    const initial = await openMesh();
    await initial.getByText("Policy & Strategy", { exact: true }).first().click();
    await initial.getByRole("button", { name: "Build Domain from Selection", exact: true }).click();
    const footer = page.locator(".fm-mesh-build-confirm__footer");
    await footer.getByRole("button", { name: "Accept & Build", exact: true }).click();
    while (budget() > 2_000 && !baseline.generation_id) {
      await sleep(1500);
      baseline = await get(domain + "/manifest");
      // An observation timeout can expose Close while Gmsh is still working.
      if (!baseline.generation_id) {
        const operations = (await get(root + "/simulation/commands")).commands ?? [];
        const latest = operations.filter(c => c.kind === "mesh_build").sort((a, b) => b.seq - a.seq)[0];
        assert(!["failed", "cancelled", "rejected"].includes(latest?.status), "Initial build: " + latest?.status);
      }
    }
    if (await footer.isVisible()) await footer.getByRole("button", { name: "Close", exact: true }).click();
    baseline = await get(domain + "/manifest");
  }
  assert(baseline.generation_id, "The initial mesh was not published.");
  phase = "airbox";
  const airbox = page.locator('.fm-explorer [role="treeitem"][data-node-id="model:airbox"]');
  await page.locator('[role="treeitem"][data-node-id="model:object:woodpile-coupon"]').waitFor();
  await airbox.locator(".fm-explorer-tree-row__label").click();
  await page.locator('[data-node-id="model:airbox"][aria-selected="true"]').waitFor();
  const airPanel = page.locator('.fm-inspector[data-inspector-owner="airbox-overview"], .fm-inspector[data-inspector-owner="airbox.root"]');
  await airPanel.getByRole("navigation", { name: "Inspector breadcrumb" }).getByText("Airbox", { exact: true }).waitFor();
  const air = await airPanel.elementHandle();
  phase = "airbox manifest refresh";
  const [refresh] = await Promise.all([
    page.waitForResponse(r => r.request().method() === "GET" && fixturePath(new URL(r.url())) === domain + "/manifest"),
    page.evaluate(path => window.__FULLMAG_CONTROL_ROOM_AUDIT__.invalidateResource(path, Date.now()+1),
      domain + "/manifest"),
  ]);
  assert(refresh.ok());
  await refresh.finished();
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  assert(await air.evaluate(el => el.isConnected && el === document.querySelector(".fm-inspector")));
  await air.dispose();
  phase = "section A";
  const inspector = await openMesh();
  const fields = inspector.locator("[data-slot=local-mesh-rules]");
  const panel = page.locator("[data-slot=mesh-3d-selection]");
  const button = (el, name) => el.getByRole("button", { name, exact: true });
  const tab = name => inspector.getByText(name, { exact: true }).first().click();
  await tab("Refinement & Fields");
  const crossing = panel.locator("select").filter({ has: page.locator('option[value="' + hit + '"]') });
  await crossing.selectOption(hit);
  assert.equal(await crossing.inputValue(), hit);
  phase = "pin central Z section";
  result.canvas = await canvas();
  await button(panel, "Pin section A").click();
  await panel.getByText(/A · Z = .* · [1-9]\d* cells/).waitFor();
  await capture("before");
  phase = "stage central rule";
  // A previous keyboard selection must not override a subsequent click on another marker.
  await crossing.selectOption("L0:R0/L1:R0");
  const center = await page.evaluate(id => window.__FULLMAG_READ_VIEWPORT_3D_CROSSING__?.(id), hit);
  assert(center?.visible, "Central crossing is not pickable: " + JSON.stringify(center));
  await page.mouse.move(center.x, center.y);
  await panel.getByRole("status").filter({ hasText: hit }).first().waitFor();
  phase = "click central marker";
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
  const list = fields.getByRole("list", { name: "Local size rules", exact: true }).getByRole("listitem");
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
  const put = r => r.request().method() === "PUT" && fixturePath(new URL(r.url())) === policy;
  const policyURL = url => fixturePath(url) === policy;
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
      // A second client serializes its own payload. Do not copy the browser's
      // Content-Length or transport headers when changing the rule name.
      const scope = await req.headerValue("x-fullmag-session-scope");
      assert(scope);
      const other = await page.request.put(req.url(), {
        headers: { "x-fullmag-session-scope": scope, accept: "application/json" },
        data: concurrent, maxRetries: 0, timeout: Math.min(60_000, budget()),
      });
      if (!other.ok()) {
        const error = (await other.text()).slice(0, 420);
        console.error("Concurrent policy HTTP", other.status(), error);
        return route.fulfill({ response: other });
      }
      conflictRevision = (await other.json()).revision;
      assert(conflictRevision > body.expected_revision);
      return route.continue();
    }
    assert.equal(writes, 2);
    assert.equal(body.expected_revision, conflictRevision);
    const committed = await route.fetch({ maxRetries: 0 });
    if (!committed.ok()) {
      console.error("Commit policy HTTP", committed.status(), (await committed.text()).slice(0, 420));
      return route.fulfill({ response: committed });
    }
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
    page.waitForResponse(r => lostSave && r.request().method() === "GET" && fixturePath(new URL(r.url())) === policy && r.ok()),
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
    if (r.method() === "POST" && fixturePath(new URL(r.url())) === root + "/simulation/commands"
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
  const commandURL = url => fixturePath(url) === root + "/simulation/commands";
  const submissions = [];
  let rejectBuild;
  const buildRejected = new Promise((_, reject) => { rejectBuild = reject; });
  const interceptBuild = async route => {
    try {
      const request = route.request();
      if (request.method() !== "POST") return await route.continue();
      const body = request.postDataJSON();
      if (body.kind !== "mesh_build") return await route.continue();
      const key = request.headers()["idempotency-key"];
      assert(key && key === body.client_intent_id);
      const response = await route.fetch({ maxRetries: 0, timeout: Math.min(180_000, budget()) });
      if (!response.ok()) {
        const detail = (await response.text()).slice(0, 1000);
        result.build_rejection = { status: response.status(), detail, target: body.mesh_target,
          precondition: body.precondition, accepted_submissions: submissions.length };
        await route.fulfill({ response });
        rejectBuild(new Error("Mesh Build HTTP " + response.status() + ": " + detail));
        return;
      }
      const ack = await response.json();
      assert(ack.accepted && ack.command_id);
      submissions.push({ key, body: sha(request.postDataBuffer()), id: ack.command_id });
      // Lose both acknowledgements, including the transport's one exact replay.
      // The command observer must recover the single accepted operation by intent.
      assert(submissions.length <= 2);
      if (submissions.length === 2) assert.deepEqual(submissions[0], submissions[1]);
      await route.abort("failed");
    } catch (error) {
      rejectBuild(error);
      await route.abort("failed").catch(() => undefined);
    }
  };
  await page.route(commandURL, interceptBuild);
  await build.click();
  const [detailResponse] = await Promise.race([
    Promise.all([
      page.waitForResponse(r => submissions.length === 2 && r.request().method() === "GET" && r.ok()
        && decodeURIComponent(fixturePath(new URL(r.url()))) === root + "/simulation/commands/" + submissions[0].id,
      { timeout: Math.min(210_000, budget()) }),
      button(dialog, "Accept & Build").click(),
    ]),
    buildRejected,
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
  const central = measuredHit(report, saved[0].id, hit, "centroid");
  result.build = { generation: current.generation_id, applied_hits: central.coverage.applied,
    count: central.measurement.count, median_m: central.measurement.median_m };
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
  phase = "Mesh Edge catalog";
  let edgeWrites = 0;
  page.on("request", request => {
    if (request.method() === "PUT" && fixturePath(new URL(request.url())) === policy) edgeWrites++;
  });
  const meshTab = page.getByRole("tablist", { name: "Ribbon tabs" }).getByRole("tab", { name: "Mesh", exact: true });
  const edgeCommand = page.locator(".fm-ribbon").getByRole("button", { name: "Edge", exact: true });
  const switchTo = async id => {
    await page.locator('[data-viewport-tab-id="' + id + '"]').click();
    await page.locator('.fm-viewport-tabs[data-active-module-id="' + id + '"]').waitFor();
  };
  const openEdgeCommand = async () => {
    await meshTab.click();
    await page.locator('#fm-ribbon-tab-mesh[aria-selected="true"]').waitFor();
    await edgeCommand.click();
  };
  await switchTo("live-charts");
  await openEdgeCommand();
  await page.locator('.fm-viewport-tabs[data-active-module-id="viewport-3d"]').waitFor();
  const cad = fields.locator('[data-slot="cad-selection"]');
  const legend = page.locator('[data-slot="cad-preview"]');
  const readCad = () => page.evaluate(() => window.__FULLMAG_READ_VIEWPORT_3D_CAD__?.());
  const ready = async (count, mode = "manual") => {
    await page.waitForFunction(({ count, mode }) => {
      const current = window.__FULLMAG_READ_VIEWPORT_3D_CAD__?.();
      return current?.level === "edge" && current.mode === mode && current.points.length >= 2 &&
        current.selected.length === count && (count === 0 ? current.zones === 0 : current.zones > 0);
    }, { count, mode }, { polling: 100, timeout: Math.min(60_000, budget()) });
    await cad.getByText(count + " selected · 90 available", { exact: true }).waitFor();
    return readCad();
  };
  // Compare only the small visible canvas patch under the pointer. A text
  // update elsewhere in the Inspector cannot satisfy this rendering check.
  const patchDigest = async ({ x, y }) => {
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    return sha(await page.screenshot({ type: "png", clip: { x: x - 6, y: y - 6, width: 13, height: 13 },
      timeout: budget() }));
  };
  const pick = async (item, expected, samples) => {
    const beforeHover = await readCad();
    if (samples) samples.available = await patchDigest(item);
    await page.mouse.move(item.x, item.y);
    await page.waitForFunction(id => window.__FULLMAG_READ_VIEWPORT_3D_CAD__?.().hovered === id,
      item.id, { timeout: Math.min(20_000, budget()) });
    const hovered = await readCad();
    assert.deepEqual(hovered.selected, beforeHover.selected);
    assert.equal(hovered.zones, beforeHover.zones);
    if (samples) samples.hovered = await patchDigest(item);
    await page.mouse.click(item.x, item.y);
    const state = await ready(expected.length);
    assert.deepEqual([...state.selected].sort(), [...expected].sort());
    if (samples) {
      await page.mouse.move(1, 1);
      await page.waitForFunction(() => window.__FULLMAG_READ_VIEWPORT_3D_CAD__?.().hovered === null);
      samples.selected = await patchDigest(item);
      assert.equal(new Set(Object.values(samples)).size, 3, "Available, hovered and selected arc look identical");
      assert.deepEqual((await readCad()).selected, expected);
    }
  };
  const choose = async (label, name) => {
    await cad.getByRole("combobox", { name: label, exact: true }).click();
    await page.getByRole("option", { name, exact: true }).click();
  };
  await cad.getByText(/^0 selected · [1-9]\d* available$/).waitFor({ timeout: Math.min(90_000, budget()) });
  const start = await ready(0);
  assert.equal(start.revision, (await get(root + "/model/scene")).revision);
  // Each of the nine crossings contributes four arcs. The capsule
  // joins also participate in All Edges, even where their normals agree.
  const intersectionCount = 36;
  phase = "Mesh Edge object and angle filters";
  await choose("Selection mode", "All Edges");
  await page.waitForFunction(count => {
    const current = window.__FULLMAG_READ_VIEWPORT_3D_CAD__?.();
    return current?.mode === "all" && current.selected.length > count && current.zones > 0;
  }, intersectionCount, { polling: 100, timeout: Math.min(60_000, budget()) });
  const all = (await readCad()).selected.length;
  const automatic = (await ready(all, "all")).selected.sort();
  assert.equal(new Set(automatic).size, all);
  assert(automatic.every(id => /^cad-edge-[0-9a-f]{32}$/.test(id)));
  await choose("Selection mode", "Object Edges");
  const owned = await ready(all, "object");
  assert.deepEqual(owned.selected.sort(), automatic);
  await choose("Selection mode", "Sharp Edges");
  const angle = cad.getByLabel("Minimum angle (°)", { exact: true });
  const defaultAngle = Number(await angle.inputValue());
  const sharp = async (degrees, expected) => {
    phase = "Mesh Edge sharp threshold " + degrees;
    await angle.fill(String(degrees));
    await angle.press("Tab");
    assert.equal(Number(await angle.inputValue()), degrees);
    return ready(expected, "sharp");
  };
  const high = await sharp(179, 0);
  const low = await sharp(160, intersectionCount);
  assert(low.selected.every(id => automatic.includes(id)));
  await sharp(defaultAngle, intersectionCount);
  // One uniform material has no internal interface with another material.
  phase = "Mesh Edge single material";
  await choose("Selection mode", "Material Boundary Edges");
  const interfaces = await ready(0, "material");
  phase = "Mesh Edge intersection preview";
  await choose("Selection mode", "Intersection Edges");
  const intersections = await ready(intersectionCount, "intersection");
  assert.deepEqual(intersections.selected.sort(), low.selected.sort());
  await button(cad, "Clear selection").click();
  phase = "Mesh Edge canvas multiselect";
  const { points } = await ready(0);
  const first = points.find(p => intersections.selected.includes(p.id));
  assert(first, "no pickable intersection on the canvas");
  const second = points.find(p => p.id !== first.id && intersections.selected.includes(p.id));
  assert(first && second);
  const pointer = {};
  await pick(first, [first.id], pointer);
  await pick(second, [first.id, second.id]);
  await button(cad, "Exclude from selection").click();
  await pick(second, [first.id]);
  await cad.getByText(/^1 added · 1 excluded/).waitFor();
  phase = "Mesh Edge empty after exclusion";
  await pick(first, []);
  await cad.getByText(/^0 added · 2 excluded/).waitFor();
  await cad.getByText("Select at least one CAD entity.", { exact: true }).waitFor();
  await legend.getByText("Edge · Exclude · 0 selected", { exact: true }).waitFor();
  assert.equal(await legend.getByText(/^Zone before/).count(), 0);
  const empty = await readCad();
  assert.deepEqual(empty.selected, []);
  assert.equal(empty.zones, 0);
  assert.equal(empty.revision, start.revision);
  phase = "Mesh Edge restore one explicit arc";
  await button(cad, "Add to selection").click();
  await pick(first, [first.id]);
  await cad.getByText(/^1 added · 1 excluded/).waitFor();
  await legend.getByText("Edge · Add · 1 selected", { exact: true }).waitFor();
  for (const [label, value] of [["Min size", ".25"], ["Max size", "1.5"], ["Thickness", "4"],
                                ["Transition", "12"], ["Growth", "1.6"]]) {
    const input = fields.getByLabel(label + (label === "Growth" ? "" : " (nm)"), { exact: true });
    await input.fill(value);
    await input.press("Tab");
    assert.equal(Number(await input.inputValue()), Number(value));
  }
  await legend.getByText("Zone before material and air clipping · 4 nm", { exact: true }).waitFor();
  const preview = await ready(1);
  assert.deepEqual(preview.selected, [first.id]);
  assert(Math.abs(preview.thickness - 4e-9) < 1e-18);
  assert(Math.abs(preview.ramp - 12e-9) < 1e-18 && preview.zones === 2);
  phase = "Mesh Edge return from Live Charts";
  await switchTo("live-charts");
  await legend.waitFor({ state: "hidden" });
  await switchTo("viewport-3d");
  const returned = await ready(1);
  for (const key of ["revision", "selected", "zones", "thickness", "ramp"]) {
    assert.deepEqual(returned[key], preview[key], key + " changed on viewport remount");
  }
  await cad.getByText(/^1 added · 1 excluded/).waitFor();
  await legend.getByText("Edge · Add · 1 selected", { exact: true }).waitFor();
  const afterTabSwitch = { selected: returned.selected, zones: returned.zones, ...await canvas() };
  assert.equal(edgeWrites, 0);
  assert.equal(buildRequests, 2);
  assert.deepEqual(await local(), saved);
  assert.equal((await get(domain + "/manifest")).generation_id, current.generation_id);
  await cad.scrollIntoViewIfNeeded();
  await capture("edges");
  phase = "Mesh Edge apply";
  const [accepted] = await Promise.all([page.waitForResponse(put, { timeout: Math.min(90_000, budget()) }), apply.click()]);
  assert(accepted.ok(), "Edge policy HTTP " + accepted.status());
  assert.equal(edgeWrites, 1);
  assert.equal(accepted.request().postDataJSON().expected_scene_revision, start.revision);
  const both = await local();
  assert.equal(both.length, 2);
  assert.deepEqual(both.find(rule => rule.id === saved[0].id), saved[0]);
  const edge = both.find(rule => rule.target.kind === "cad");
  assert(edge && edge.target.level === "edge" && edge.target.mode === "manual");
  assert.deepEqual(edge.target.include, [first.id]);
  assert.deepEqual(edge.target.exclude, [second.id]);
  assert.equal(edge.target.growth, 1.6);
  assert.equal(edge.target.scope, "both");
  assert(Math.abs(edge.target.hmin - .25e-9) < 1e-18 && Math.abs(edge.transition - 12e-9) < 1e-18);
  assert(Math.abs(edge.hmax - 1.5e-9) < 1e-18 && Math.abs(edge.target.thickness - 4e-9) < 1e-18);
  phase = "Mesh Edge build";
  await tab("Policy & Strategy");
  await build.click();
  await button(dialog, "Accept & Build").click();
  let next;
  while (budget() > 2_000) {
    await sleep(1500);
    const manifest = await get(domain + "/manifest");
    if (manifest.generation_id && manifest.generation_id !== current.generation_id) {
      next = manifest;
      break;
    }
  }
  assert(next && digest(next) !== digest(current));
  const edgeReport = await get(domain + "/realized-size-fields");
  assert.equal(edgeReport.mesh_generation_id, next.generation_id);
  const applied = measuredHit(edgeReport, edge.id, first.id, "cad_edge", second.id);
  const { measurement, coverage, resolved_target: target } = applied;
  assert.equal(target.growth, edge.target.growth);
  for (const key of ["hmin", "thickness"]) assert(Math.abs(target[key] - edge.target[key]) < 1e-18);
  assert(Math.abs(applied.params.SizeMin - edge.hmax) < 1e-18);
  assert(Math.abs(applied.params.Transition - edge.transition) < 1e-18);
  phase = "Mesh Edge project reopen";
  const withEdges = await reopenProject(both);
  assert(withEdges.reopened);
  if (await dialog.isVisible()) await button(dialog, "Close").click();
  await page.reload({ waitUntil: "domcontentloaded", timeout: budget() });
  await openMesh();
  await openEdgeCommand();
  phase = "Mesh Edge session reload";
  const restored = await ready(1);
  assert.deepEqual(restored.selected, [first.id]);
  await cad.getByText(/^1 added · 1 excluded/).waitFor();
  const search = cad.getByLabel("Find CAD entity", { exact: true });
  await search.fill(second.id);
  const excluded = button(cad, "Add " + second.id);
  assert.equal(await excluded.getAttribute("aria-description"), "Excluded");
  await search.clear();
  phase = "Mesh Edge published Inspector report";
  const summary = cad.getByText("Build · 1 applied · 1 skipped · 0 rejected · 1 measured", { exact: true });
  await summary.waitFor({ timeout: Math.min(60_000, budget()) });
  if (await cad.locator("details[open]").count() === 0) await summary.click();
  await cad.getByText("Generation " + next.generation_id, { exact: true }).waitFor();
  await cad.getByText("2 expected · 1 excluded", { exact: true }).waitFor();
  await cad.getByText(second.id + " · skipped · excluded", { exact: true }).waitFor();
  await cad.getByText(first.id + " · applied · measured", { exact: true }).waitFor();
  await cad.getByText("P95 " + Number((measurement.p95_m * 1e9).toPrecision(5)) + " nm").waitFor();
  assert.deepEqual(await fixture(), result.session);
  assert.equal((await get(domain + "/manifest")).generation_id, next.generation_id);
  assert.deepEqual(await local(), both);
  result.cad = { all, intersections: intersections.selected.length, selected: first.id, excluded: second.id,
    object_edges: owned.selected.length, sharp_179: high.selected.length, sharp_160: low.selected.length,
    material_interfaces: interfaces.selected.length, pointer_patch_sha256: pointer,
    after_last_exclusion: { selected: empty.selected.length, zones: empty.zones },
    after_tab_switch: afterTabSwitch,
    method: "canvas-pointer", count: measurement.count, median_m: measurement.median_m,
    measurement_status: measurement.status, magnetic_count: measurement.magnetic_count,
    air_count: measurement.air_count, p95_m: measurement.p95_m, coverage,
    transition_by_side: target.transition_by_side,
    thickness_m: preview.thickness, zones: preview.zones, generation: next.generation_id,
    archive_sha256: withEdges.archive_sha256, reopened: true, canvas: await canvas() };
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
  result.diagnostic = await page?.evaluate(() => ({
    cadStatus: document.querySelector("[data-slot=cad-selection] [role=status]")?.innerText.slice(0, 320),
    renderedTips: window.__niRenderedTips,
    selected: [...document.querySelectorAll('[role=treeitem][aria-selected=true]')].map(e => e.dataset.nodeId).slice(0, 4),
    owners: [...document.querySelectorAll("[data-inspector-owner]")].map(e => e.dataset.inspectorOwner).slice(0, 4),
    panel: document.querySelector(".fm-inspector")?.innerText.slice(0, 600),
    tabs: [...document.querySelectorAll(".fm-ribbon__tab")].map(e => e.innerText).slice(0, 15),
    activeRibbon: document.querySelector('.fm-ribbon__tab[aria-selected="true"]')?.innerText,
    activeViewport: document.querySelector(".fm-viewport-tabs")?.getAttribute("data-active-module-id"),
    ribbonActions: [...document.querySelectorAll(".fm-ribbon [data-ribbon-action-id]")].map(e => e.dataset.ribbonActionId),
    ribbonExpanded: document.querySelector(".fm-ribbon")?.getAttribute("data-expanded"),
    selection: document.querySelector("[data-slot=mesh-3d-selection]")?.innerText.slice(0, 300),
    marker: window.__FULLMAG_READ_VIEWPORT_3D_CROSSING__?.("L0:R1/L1:R1"),
    controls: [...document.querySelectorAll("[data-slot=local-mesh-rules] input")].map(e => e.getAttribute("aria-label")).slice(0, 14),
  })).catch(() => null);
  if (page && result.session && phase === "Mesh Edge catalog") {
    const status = await get(root + "/status").catch(() => null);
    result.edge_catalog_status = {
      authored: status?.capabilities?.active_lane?.authored?.discretization ?? null,
      resolved: status?.capabilities?.active_lane?.resolved?.discretization ?? null,
      domain: status?.domain?.discretization ?? null,
    };
  }
  if (page && result.session && ["cancel", "rebuild"].includes(phase)) {
    const [status, queue] = await Promise.all([
      get(root + "/status").catch(() => null),
      get(root + "/simulation/commands").catch(() => null),
    ]);
    result.build_readiness = {
      commandability: status?.lifecycle?.commandability,
      planner: status?.capabilities?.active_lane?.operations?.shared_mesh_build,
      can_accept_commands: queue?.can_accept_commands,
      control: queue?.runtime_controls?.find(row => row.kind === "mesh_build"),
    };
  }
  result.failure_detail = { reason: result.failure.slice(0, 490), errors: result.errors.slice(0, 3), catalogRequests };
  process.exitCode = 1;
} finally {
  await browser?.close();
  await proxy?.close();
  console.log(JSON.stringify(result));
}
