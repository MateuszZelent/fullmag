import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { join } from "node:path";
import { chromium } from "playwright";
import { startBrowserQaLoopbackProxy } from "./lib/browser-qa-loopback-proxy.mjs";

const root = "/v2/sessions/current";
const manifestPath = root + "/meshing/meshes/shared-domain/manifest";
const catalogPath = "/meshing/cad-entities.bin";
const owners = ["mixed_p1_box_prism", "mixed_p1_tet_ring"];
const version = createRequire(import.meta.url)("playwright/package.json").version;
const evidence = process.env.ABL_EVIDENCE;
const [fixture] = JSON.parse(await readFile(process.env.FULLMAG_QA_FIXTURE, "utf8"));
const result = { schema: "fullmag.mesh-airbox-browser-proof.v1", state: "failed", fixture,
  playwright_version: version, phase: "admission", writes: [], errors: [] };
let proxy, browser;

async function check() {
  assert.equal(version, process.env.CONTROL_ROOM_EXPECTED_PLAYWRIGHT_VERSION);
  assert.equal(fixture.name, "airbox_inspector_mixed");
  assert(fixture.mesh_build_id && evidence);
  proxy = await startBrowserQaLoopbackProxy(process.env.CONTROL_ROOM_PUBLIC_URL, process.env.CONTROL_ROOM_URL);
  browser = await chromium.launch({ headless: true, args: [
    "--no-sandbox", "--disable-dev-shm-usage", "--enable-unsafe-swiftshader", "--use-angle=swiftshader-webgl",
  ] });
  const page = await browser.newPage({ viewport: { width: 1720, height: 1100 }, serviceWorkers: "block" });
  page.setDefaultTimeout(45_000);
  page.on("pageerror", error => { result.errors.push(error.message.slice(0, 512)); });
  const sessionPrefix = "/v2/sessions/" + encodeURIComponent(fixture.session_id) + "/";
  page.on("request", request => {
    const url = new URL(request.url());
    if (url.origin !== proxy.origin || ["GET", "HEAD", "OPTIONS"].includes(request.method())) return;
    const path = url.pathname.startsWith(sessionPrefix) ? root + "/" + url.pathname.slice(sessionPrefix.length) : url.pathname;
    // Script analysis is read-only. Camera and client ACKs are viewport state.
    if ((path === root + "/model/script/analyze" && request.method() === "POST") ||
        path === root + "/visualization/client-acks" ||
        (path === root + "/visualization/state" && request.method() === "PATCH" &&
          Object.keys(request.postDataJSON() ?? {}).every(key => key === "camera"))) return;
    if (path.startsWith(root + "/")) result.writes.push(request.method() + " " + path);
  });
  await page.addInitScript(() => {
    window.__FULLMAG_CONFIG__ = { ...window.__FULLMAG_CONFIG__, enableAuditHooks: true };
  });
  await page.goto(new URL("/session/" + fixture.name, proxy.origin).href, { waitUntil: "domcontentloaded" });
  const inspector = page.locator('[data-slot="inspector-root"][aria-label="Inspector"]:visible');
  const tree = page.locator(".fm-explorer");
  const node = id => tree.locator('[role="treeitem"][data-node-id="' + id + '"]');
  await node("model:airbox").waitFor();
  const get = async (path, scope) => {
    const response = await page.request.get(new URL(path, proxy.origin).href,
      { headers: scope ? { "x-fullmag-session-scope": scope } : undefined });
    assert(response.ok(), path + " HTTP " + response.status());
    return response.json();
  };
  const status = await get(root + "/status");
  const { session_id, session_epoch, request_scope_epoch } = status.session;
  assert.equal(session_id, fixture.session_id);
  assert.equal(status.capabilities?.active_lane?.authored?.discretization, "fem");
  assert(session_epoch && request_scope_epoch);
  const scope = new URLSearchParams({ session: session_id, epoch: session_epoch, request_scope_epoch }).toString();
  const [before, manifest, build, quality] = await Promise.all([
    get(root + "/model/scene", scope),
    get(manifestPath, scope),
    get(root + "/meshing/builds/current", scope),
    get(root + "/meshing/meshes/universe/quality", scope),
  ]);
  result.mesh = { generation: manifest.generation_id, revision: manifest.revision, build_id: build.last_build_summary?.build_id,
    active_command: build.active_build?.command_id ?? null, cells: status.domain?.cell_count };
  assert.deepEqual(before.objects.map(object => object.id), owners);
  assert.equal(before.revision, fixture.scene_revision);
  assert.equal(build.last_build_summary?.build_id, "mesh:" + fixture.mesh_build_id);
  assert.equal(build.last_build_summary?.status, "completed");
  assert.equal(build.last_build_summary?.mesh_generation_id, manifest.generation_id);
  assert.equal(build.active_build ?? null, null);
  const phases = build.mesh_pipeline_status;
  assert.equal(phases?.at(-1)?.id, "ready");
  assert(phases.every(phase => phase.status === "done"), "Published mesh build still has an active pipeline phase");
  assert.equal(manifest.generation_id, status.domain.generation_id);
  assert.equal(String(manifest.revision), String(status.resources.mesh_revision));
  assert.equal(String(quality.revision), String(manifest.revision));
  assert(manifest.topology_fingerprint && result.mesh.cells > 0);
  result.mesh.families = manifest.element_counts_by_type;
  for (const family of ["tet4", "prism6", "pyramid5"]) {
    assert(Number.isSafeInteger(result.mesh.families?.[family]) && result.mesh.families[family] > 0,
      "Mixed Airbox mesh is missing " + family);
  }

  result.phase = "Airbox Inspector";
  for (const id of ["model:airbox", "model:airbox:mesh"]) {
    const row = node(id);
    if (await row.getAttribute("aria-expanded") === "false") {
      await row.locator(".fm-explorer-tree-row__branch").click();
    }
    await tree.locator('[role="treeitem"][data-node-id="' + id + '"][aria-expanded="true"]').waitFor();
  }
  const gates = node("model:airbox:mesh:quality-gates");
  await gates.locator(".fm-explorer-tree-row__label").click();
  await inspector.getByRole("heading", { name: "Airbox Quality Gates", exact: true }).waitFor();
  const gateSection = inspector.locator('[data-section-id="gates-summary"]');
  await gateSection.getByText("Matches current FEM generation", { exact: true }).waitFor();
  assert.equal(await gates.getAttribute("aria-selected"), "true");
  const stableRoot = await inspector.elementHandle();
  assert(stableRoot);
  const refreshed = page.waitForResponse(response => new URL(response.url()).pathname.endsWith(
    "/meshing/meshes/shared-domain/manifest") && [200, 304].includes(response.status()));
  await page.evaluate(path => window.__FULLMAG_CONTROL_ROOM_AUDIT__.invalidateResource(path, Date.now() + 1), manifestPath);
  const refresh = await refreshed;
  await gateSection.getByText("Matches current FEM generation", { exact: true }).waitFor();
  assert(await inspector.evaluate((element, before) => element === before, stableRoot));
  assert.equal(await gates.getAttribute("aria-selected"), "true");
  await stableRoot.dispose();
  result.inspector = { route: "airbox.mesh.quality-gates", manifest_status: refresh.status(), stable: true };
  await page.screenshot({ path: join(evidence, "airbox-quality.jpg"), type: "jpeg", quality: 70 });

  result.phase = "Mesh Edge across CAD objects";
  const ownerId = "model:object:" + owners[0];
  const owner = node(ownerId);
  if (await owner.getAttribute("aria-expanded") === "false") {
    await owner.locator(".fm-explorer-tree-row__branch").click();
  }
  await node(ownerId + ":mesh").locator(".fm-explorer-tree-row__label").click();
  await inspector.getByText("Refinement & Fields", { exact: true }).first().click();
  const rules = inspector.locator('[data-slot="local-mesh-rules"]');
  await rules.getByRole("button", { name: "Add rule", exact: true }).click();
  await rules.getByRole("combobox", { name: "Target", exact: true }).click();
  const [response] = await Promise.all([
    page.waitForResponse(response =>
      new URL(response.url()).pathname.endsWith(catalogPath) && response.request().method() === "GET",
      { timeout: 75_000 }),
    page.getByRole("option", { name: "CAD selection", exact: true }).click(),
  ]);
  result.catalog_status = response.status();
  if (!response.ok()) throw new Error("CAD catalog HTTP " + response.status() + ": " + (await response.text()).slice(0, 1000));
  assert.equal(response.headers()["content-type"], "application/vnd.fullmag.cad-entities.v1");
  const bytes = await response.body();
  assert.equal(bytes.toString("ascii", 0, 4), "FMCE");
  const header = JSON.parse(bytes.toString("utf8", 8, 8 + bytes.readUInt32LE(4)));
  assert.equal(header.revision, fixture.scene_revision);
  const edges = header.entities.filter(entity => entity.level === "edge" && !entity.seam &&
    !entity.ambiguous && !entity.unavailable_reason);
  const byOwner = owners.map(id => edges.filter(edge => edge.object_ids.includes(id)).map(edge => edge.id).sort());
  assert(byOwner.every(ids => ids.length > 0));
  assert(byOwner[1].some(id => !byOwner[0].includes(id)));
  const cad = page.locator('[data-slot="cad-selection"]');
  await cad.getByText(new RegExp("Policy owner.*" + owners[0])).waitFor();
  const modes = [["All Edges", "all", edges.map(edge => edge.id).sort()], ["Object Edges", "object", byOwner[0]]];
  for (const [label, mode, ids] of modes) {
    await cad.getByRole("combobox", { name: "Selection mode", exact: true }).click();
    await page.getByRole("option", { name: label, exact: true }).click();
    await page.waitForFunction(({ mode, ids }) => {
      const state = window.__FULLMAG_READ_VIEWPORT_3D_CAD__?.();
      return state?.level === "edge" && state.mode === mode && state.zones > 0 &&
        JSON.stringify([...state.selected].sort()) === JSON.stringify(ids);
    }, { mode, ids });
    await cad.getByText(new RegExp("^" + ids.length + " selected · [1-9]\\d* available$")).waitFor();
    if (mode === "all") {
      const shot = await page.screenshot({ path: join(evidence, "airbox-all-cad-edges.jpg"), type: "jpeg", quality: 70 });
      // For this fixed camera the selected strokes must be visible, but repeated
      // segment endcaps must not turn the entire zone into solid selection green.
      result.coverage = await page.evaluate(async data => {
        const image = new Image();
        image.src = "data:image/jpeg;base64," + data;
        await image.decode();
        const canvas = [...document.querySelectorAll("canvas")].find(node =>
          node.checkVisibility() && node.clientWidth > 500 && node.getContext("webgl2"));
        const box = canvas.getBoundingClientRect();
        const ctx = new OffscreenCanvas(320, 260).getContext("2d");
        ctx.drawImage(image, box.x + box.width / 2 - 160, box.y + box.height / 2 - 130, 320, 260, 0, 0, 320, 260);
        const pixels = ctx.getImageData(0, 0, 320, 260).data;
        let green = 0;
        for (let i = 0; i < pixels.length; i += 4) {
          if (pixels[i + 1] - Math.max(pixels[i], pixels[i + 2]) > 45) green++;
        }
        return green / (pixels.length / 4);
      }, shot.toString("base64"));
      assert(result.coverage > 0.001 && result.coverage < 0.15, "CAD strokes missing or zone obscures both objects");
    }
  }
  result.edges = { all: edges.length, prism: byOwner[0].length, ring: byOwner[1].length };
  result.canvas = await page.evaluate(() => {
    for (const canvas of document.querySelectorAll("canvas")) {
      const bounds = canvas.getBoundingClientRect();
      if (bounds.width < 160 || bounds.height < 120 || !canvas.checkVisibility()) continue;
      const gl = canvas.getContext("webgl2");
      if (gl) return { context_lost: gl.isContextLost(), width: gl.drawingBufferWidth, height: gl.drawingBufferHeight };
    }
    return null;
  });
  assert(result.canvas && !result.canvas.context_lost && result.canvas.width > 0 && result.canvas.height > 0);
  assert.deepEqual(await get(root + "/model/scene", scope), before);
  assert.deepEqual(result.writes, []);
  assert.deepEqual(result.errors, []);
  result.state = "passed";
}

try {
  await check();
} catch (error) {
  result.error = error.stack?.slice(0, 4500) ?? String(error);
  process.exitCode = 1;
} finally {
  await browser?.close();
  await proxy?.close();
  console.log(JSON.stringify(result));
}
