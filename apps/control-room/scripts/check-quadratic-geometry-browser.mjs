// Real, scoped browser check. Only the disposable OCC coupon may be edited.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { setTimeout as sleep } from "node:timers/promises";
import { pathToFileURL } from "node:url";
import { startBrowserQaLoopbackProxy } from "./lib/browser-qa-loopback-proxy.mjs";

const sha = bytes => createHash("sha256").update(bytes).digest("hex");
const sessionName = "quadratic_geometry_qa";
const objectId = "quadratic-cylinder";
const domain = "/meshing/meshes/shared-domain";
const commands = "/simulation/commands";
const transactions = "/model/transactions";
const root = "/v2/sessions/current";
const digest = value => value.replace(/^sha256:/, "");

async function hashes() {
  return {
    runner: sha(await readFile(new URL(import.meta.url))),
    loopback_proxy: sha(await readFile(new URL("./lib/browser-qa-loopback-proxy.mjs", import.meta.url))),
  };
}

// Read just the fixed header, vertices and edge tail. The application owns the
// complete CSR decoder. The oracle is the analytic cylinder, never a renderer.
export function cylinderSamples(bytes, version) {
  assert(bytes.length >= 64 && bytes.length <= 16 * 1024 * 1024);
  assert.equal(bytes.toString("ascii", 0, 4), "FMMT");
  assert([2, 3].includes(version) && bytes[4] === version);
  const corners = bytes.readUInt32LE(8), edges = bytes.readUInt32LE(48);
  const end = bytes.length - 32 * edges;
  assert.equal(bytes.readUInt32LE(36), 64);
  assert(corners >= 4 && 64 + 24 * corners <= end);
  assert(version === 3 ? edges >= 6 : edges === 0);
  const xyz = offset => [0, 8, 16].map(k => bytes.readDoubleLE(offset + k));
  const corner = i => {
    assert(i < corners);
    return xyz(64 + 24 * i);
  };
  const key = point => point.map(Math.fround).join(",");
  const side = ([x, y, z]) => Math.abs(Math.hypot(x, y) - 20e-9) < 1e-14 && Math.abs(z) <= 20e-9 + 1e-14;
  const vertices = new Set(), samples = new Set();
  for (let i = 0; i < corners; i++) {
    const point = corner(i);
    vertices.add(key(point));
    if (version === 2 && side(point)) samples.add(key(point));
  }
  let maxOffset = 0;
  for (let i = 0; i < edges; i++) {
    const a = corner(bytes.readUInt32LE(end + 8 * i));
    const b = corner(bytes.readUInt32LE(end + 8 * i + 4));
    const q = xyz(end + 8 * edges + 24 * i);
    if (!side(a) || !side(b) || !side(q) || vertices.has(key(q))) continue;
    const distance = Math.hypot(...q.map((p, k) => p - (a[k] + b[k]) / 2));
    if (distance <= 1e-12) continue;
    maxOffset = Math.max(maxOffset, distance);
    samples.add(key(q));
  }
  assert(samples.size >= 8, "Missing distinct cylindrical samples in the FMMT geometry");
  return { samples: [...samples], flatVertices: version === 2 ? [...vertices] : null,
    edge_count: edges, max_chord_offset_m: maxOffset };
}

// Hook only the browser in this check. Read the actual position and index
// buffers of the next matching TRIANGLES draw. A successful upload alone does
// not prove that the index buffer references the new edge points.
function instrumentDraw() {
  let pending = null, proof = null, failure = null, flat = null;
  let diagnostics;
  window.__cylinderDebug = () => diagnostics;
  window.__armCylinder = ({ samples, flatVertices }) => {
    proof = null;
    failure = null;
    diagnostics = { draws: 0, triangles: 0, visible: 0, positions: 0, maxMatches: 0, buffers: [] };
    pending = new Set(samples);
    flat = flatVertices && new Set(flatVertices);
    window.__cylinderProof = () => {
      if (failure) throw new Error(failure);
      if (!proof) return null;
      const { gl, query, matched } = proof;
      if (gl.isContextLost()) throw new Error("Viewport lost WebGL context");
      if (!gl.getQueryParameter(query, gl.QUERY_RESULT_AVAILABLE)) return null;
      const fragments = Boolean(gl.getQueryParameter(query, gl.QUERY_RESULT));
      gl.deleteQuery(query);
      proof = null;
      if (!fragments) throw new Error("Cylinder triangles passed no fragment samples");
      const canvas = gl.canvas;
      const { width, height } = canvas.getBoundingClientRect();
      pending = null;
      return { fragments, matched, canvas: {
        visible: canvas.isConnected && canvas.checkVisibility(), context_type: "webgl2",
        context_lost: gl.isContextLost(), width: canvas.width, height: canvas.height,
        drawing_buffer_width: gl.drawingBufferWidth, drawing_buffer_height: gl.drawingBufferHeight,
        rect: { width, height },
      } };
    };
  };
  function match(gl, indexed, args) {
    const canvas = gl.canvas;
    if (!canvas.isConnected || !canvas.matches(".fm-viewport-3d canvas") || !canvas.checkVisibility()
        || canvas.clientWidth < 160 || canvas.clientHeight < 120
        || !gl.getParameter(gl.COLOR_WRITEMASK).some(Boolean) || gl.getParameter(gl.DRAW_BUFFER0) === gl.NONE) return 0;
    diagnostics.visible++;
    const count = args[indexed ? 1 : 2];
    if (count < 9 || count > 300_000) return 0;
    const program = gl.getParameter(gl.CURRENT_PROGRAM);
    const slot = program && gl.getAttribLocation(program, "position");
    if (slot == null || slot < 0 || !gl.getVertexAttrib(slot, gl.VERTEX_ATTRIB_ARRAY_ENABLED)
        || gl.getVertexAttrib(slot, gl.VERTEX_ATTRIB_ARRAY_SIZE) !== 3
        || gl.getVertexAttrib(slot, gl.VERTEX_ATTRIB_ARRAY_TYPE) !== gl.FLOAT
        || ![0, 12].includes(gl.getVertexAttrib(slot, gl.VERTEX_ATTRIB_ARRAY_STRIDE))
        || gl.getVertexAttribOffset(slot, gl.VERTEX_ATTRIB_ARRAY_POINTER) !== 0) return 0;
    const buffer = gl.getVertexAttrib(slot, gl.VERTEX_ATTRIB_ARRAY_BUFFER_BINDING);
    const previous = gl.getParameter(gl.COPY_READ_BUFFER_BINDING);
    let positions;
    try {
      gl.bindBuffer(gl.COPY_READ_BUFFER, buffer);
      const size = gl.getBufferParameter(gl.COPY_READ_BUFFER, gl.BUFFER_SIZE);
      if (!size || size > 4 * 1024 * 1024 || size % 12) return 0;
      positions = new Float32Array(size / 4);
      gl.getBufferSubData(gl.COPY_READ_BUFFER, 0, positions);
    } finally {
      gl.bindBuffer(gl.COPY_READ_BUFFER, previous);
    }
    let indices;
    if (indexed) {
      if (![gl.UNSIGNED_INT, gl.UNSIGNED_SHORT].includes(args[2])) return 0;
      indices = args[2] === gl.UNSIGNED_INT ? new Uint32Array(count) : new Uint16Array(count);
      gl.getBufferSubData(gl.ELEMENT_ARRAY_BUFFER, args[3], indices);
    }
    diagnostics.positions++;
    if (diagnostics.buffers.length < 10 && !diagnostics.buffers.some(b => b.count === count)) {
      const first = indexed ? indices[0] : args[1];
      diagnostics.buffers.push({ indexed, count, vertices: positions.length / 3,
        xyz: Array.from(positions.subarray(first * 3, first * 3 + 3)) });
    }
    const seen = new Set();
    for (let i = 0; i < count; i++) {
      const j = (indexed ? indices[i] : args[1] + i) * 3;
      const x = positions[j], y = positions[j + 1], z = positions[j + 2];
      if (!(Math.hypot(x, y) <= 20.001e-9 && Math.abs(z) <= 20.001e-9)) return 0;
      const key = [x, y, z].join(",");
      if (flat && !flat.has(key)) return 0;
      if (pending.has(key)) seen.add(key);
    }
    return seen.size;
  }
  const proto = WebGL2RenderingContext.prototype;
  for (const name of ["drawElements", "drawArrays"]) {
    const original = proto[name];
    proto[name] = function (...args) {
      if (pending && !proof && !failure) diagnostics.draws++;
      if (pending && !proof && !failure && args[0] === this.TRIANGLES && !this.isContextLost()) {
        diagnostics.triangles++;
        try {
          const matched = match(this, name === "drawElements", args);
          diagnostics.maxMatches = Math.max(diagnostics.maxMatches, matched);
          if (matched >= 8 && !this.getQuery(this.ANY_SAMPLES_PASSED, this.CURRENT_QUERY)) {
            const query = this.createQuery();
            if (!query) throw new Error("Cannot create WebGL occlusion query");
            this.beginQuery(this.ANY_SAMPLES_PASSED, query);
            proof = { gl: this, matched, query };
          }
        } catch (error) {
          failure = String(error);
        }
      }
      const observed = proof?.gl === this && !proof.ended;
      try {
        return original.apply(this, args);
      } finally {
        if (observed) {
          this.endQuery(this.ANY_SAMPLES_PASSED);
          proof.ended = true;
        }
      }
    };
  }
}

export function assertCoupon(scene, geometry, magnetization) {
  assert.equal(scene.version, "scene.v2");
  assert.deepEqual(scene.objects.map(o => o.id), [objectId]);
  const body = scene.objects[0];
  assert.equal(body.geometry.geometry_kind, "Cylinder");
  assert.equal(body.geometry.geometry_params.radius, 20e-9);
  assert.equal(body.geometry.geometry_params.height, 40e-9);
  assert.equal(body.object_mesh.order, 1);
  assert.equal(scene.study.shared_domain_mesh?.order ?? 1, 1);
  assert.equal(scene.study.requested_backend, "fem");
  assert.equal(scene.study.requested_device, "cpu");
  assert.equal(scene.study.requested_precision, "double");
  assert.equal(scene.study.exchange_enabled, true);
  assert.deepEqual(scene.study.external_field, [0.1, 0, 0]);
  assert.equal(scene.study.demag_enabled, true);
  assert.equal(scene.study.demag_realization, "poisson_robin");
  assert.equal(scene.study.fem_geometry_order, geometry);
  assert.equal(scene.study.fem_magnetization_order, magnetization);
}

// Keep the bytes on the exact header record that initiated their read.
// Reloading a session can reuse a hash while a previous body is in flight.
export async function observeTopology(records, scope, response) {
  const headers = response.headers();
  const request = response.request().headers();
  const hash = headers["x-fullmag-mesh-topology-hash"];
  const generation = headers["x-fullmag-domain-generation-id"];
  const etag = headers.etag;
  if (!hash || request["x-fullmag-session-scope"] !== scope
      || !etag?.startsWith('"') || !etag.endsWith('"')) return;
  const key = digest(hash);
  const record = records.get(key);
  const matches = record?.etag === etag && record.generation === generation;
  if (response.status() === 206 && request.range === "bytes=0-63") {
    if (!matches) records.set(key, { etag, generation });
  } else if (response.status() === 200 && matches) {
    try {
      record.bytes = await response.body();
    } catch {
      // Playwright can lose a cancelled transfer during navigation.
    }
  }
}

async function run(result) {
  const env = process.env;
  const timeout = Number(env.CONTROL_ROOM_BROWSER_QA_TIMEOUT_MS);
  assert(Number.isInteger(timeout) && timeout >= 30_000 && timeout <= 900_000);
  const deadline = Date.now() + timeout - 10_000;
  const budget = (limit = 60_000) => Math.min(limit, Math.max(100, deadline - Date.now()));
  assert.equal(env.CONTROL_ROOM_BROWSER_QA_SCENARIO, result.scenario);
  assert.equal(env.CONTROL_ROOM_EXPECTED_PLAYWRIGHT_VERSION, result.playwright_version);
  result.source_sha256_before = await hashes();
  assert.deepEqual(result.source_sha256_before, JSON.parse(env.CONTROL_ROOM_QUADRATIC_GEOMETRY_SOURCE_SHA256));
  const { chromium } = await import("playwright");
  const proxy = await startBrowserQaLoopbackProxy(result.public_url, result.probe_url);
  let browser;
  try {
    browser = await chromium.launch({ headless: true, args: [
      "--no-sandbox", "--disable-dev-shm-usage", "--enable-unsafe-swiftshader", "--use-angle=swiftshader-webgl",
    ] });
    const page = await browser.newPage({ viewport: { width: 1760, height: 1100 }, serviceWorkers: "block" });
    page.setDefaultTimeout(45_000);
    page.on("pageerror", e => {
      if (result.errors.length < 5) result.errors.push(String(e.message).slice(0, 256));
    });
    await page.addInitScript(instrumentDraw);
    const url = path => new URL(path, proxy.origin).href;
    const sessionScope = s => "session=" + encodeURIComponent(s.session_id)
      + "&epoch=" + encodeURIComponent(s.session_epoch) + "&request_scope_epoch=" + encodeURIComponent(s.request_scope_epoch);
    const read = async path => {
      const response = await page.request.get(url(root + path), {
        headers: result.session ? { "x-fullmag-session-scope": sessionScope(result.session) } : {},
        timeout: budget(20_000),
      });
      assert(response.ok(), path + " HTTP " + response.status());
      if (path === domain + "/manifest" && response.status() === 204) return {};
      return response.json();
    };
    const fixture = async () => {
      const { session, solver, lifecycle } = await read("/status");
      assert.equal(session.name, sessionName, "Select the disposable quadratic_geometry_qa session first");
      assert(["awaiting_command", "waiting_for_compute"].includes(solver.state));
      assert.equal(lifecycle.commandability, "allowed");
      const keys = ["session_id", "session_epoch", "request_scope_epoch", "name"];
      assert(keys.every(k => typeof session[k] === "string" && session[k].length > 0));
      return Object.fromEntries(keys.map(k => [k, session[k]]));
    };
    result.session = await fixture();
    const scene = () => read("/model/scene");
    const manifest = () => read(domain + "/manifest");
    const initial = await scene();
    assertCoupon(initial, "auto", 1);
    const scope = sessionScope(result.session);
    const localPath = resource => {
      const path = new URL(resource.url()).pathname;
      const specific = "/v2/sessions/" + encodeURIComponent(result.session.session_id);
      for (const prefix of [root, specific]) if (path.startsWith(prefix + "/")) return path.slice(prefix.length);
      return null;
    };
    let allowed;
    // Keep retries, other sessions, and Solve out of this live fixture.
    await page.route(/\/v2\/sessions\/[^/]+\/(?:model\/transactions|simulation\/commands)(?:\?|$)/, async route => {
      const request = route.request();
      if (request.method() === "GET") return route.continue();
      try {
        assert(allowed && allowed.path === localPath(request) && request.method() === "POST");
        assert.equal(request.headers()["x-fullmag-session-scope"], scope);
        const body = request.postDataJSON();
        if (allowed.path === transactions) {
          assert.deepEqual(body, { kind: "merge_patch", base_revision: allowed.revision, merge_patch: { study: allowed.change } });
          result.transactions++;
        } else {
          assert.equal(body.kind, "mesh_build");
          assert.equal(body.mesh_target?.kind, "study_domain");
          assert.equal(body.mesh_reason, "shared-domain");
          assert.equal(body.precondition?.scene_revision, allowed.revision);
          assert(body.client_intent_id && body.client_intent_id === request.headers()["idempotency-key"]);
          result.builds++;
        }
        allowed = null;
      } catch {
        result.violations.push("Unexpected write during " + result.phase);
        return route.abort("blockedbyclient");
      }
      return route.continue();
    });

    const received = new Map();
    const transfers = [];
    page.on("response", response => {
      if (localPath(response) !== "/data/domain/topology") return;
      const request = response.request().headers();
      const headers = response.headers();
      transfers.push({ phase: result.phase, status: response.status(), range: request.range,
        scoped: request["x-fullmag-session-scope"] === scope,
        hash: headers["x-fullmag-mesh-topology-hash"], generation: headers["x-fullmag-domain-generation-id"],
        tag: headers.etag && sha(headers.etag).slice(0, 12) });
      if (transfers.length > 12) transfers.shift();
      void observeTopology(received, scope, response);
    });
    await page.goto(url("/session/" + sessionName), { waitUntil: "domcontentloaded", timeout: budget(120_000) });
    const panel = page.locator(".fm-inspector");
    const node = id => page.locator('.fm-explorer [role=treeitem][data-node-id="' + id + '"]');
    async function select(parentId, childId) {
      const parent = node(parentId), child = node(childId);
      await parent.waitFor({ timeout: budget(90_000) });
      if (!await child.isVisible() && await parent.getAttribute("aria-expanded") === "false") {
        await parent.locator(".fm-explorer-tree-row__branch").click();
      }
      await child.locator(".fm-explorer-tree-row__label").click();
    }
    const group = name => panel.getByRole("radiogroup", { name, exact: true });
    const radio = (label, value) => group(label).locator('[data-value="' + value + '"]');
    const checkOrders = async (order, basis) => {
      for (const [label, value] of [["Geometry order", order], ["Magnetization order", basis]]) {
        await group(label).locator('[data-value="' + value + '"][aria-checked=true]').waitFor({ timeout: budget() });
        assert.equal(await group(label).locator("[aria-checked=true]").count(), 1);
      }
    };
    const execution = async (order, basis) => {
      await select("model:study", "model:study:execution");
      await checkOrders(order, basis);
    };
    async function submit(write, button) {
      assert.deepEqual(await fixture(), result.session);
      const fence = page.locator("[data-slot=no-divergence-fence-dialog]");
      const errors = panel.locator(
        "[data-notice-id=exec-authoring-err], [data-slot=inspector-commit-bar] [role=alert]",
      );
      const matches = request => request.method() === "POST" && localPath(request) === write.path;
      const events = [];
      let sent = false;
      const observe = request => {
        if (matches(request)) sent = true;
        if (request.method() === "GET" || events.length >= 8) return;
        const path = localPath(request);
        const kind = path === transactions || path === commands ? path
          : path?.includes("script") ? "script" : "other";
        events.push(request.method() + " " + kind);
      };
      page.on("request", observe);
      try {
        await button.waitFor({ state: "visible", timeout: budget(15_000) });
        allowed = write;
        const [response] = await Promise.all([
          page.waitForResponse(r => matches(r.request()), { timeout: budget() }),
          Promise.race([
            page.waitForRequest(matches, { timeout: budget(30_000) }),
            fence.or(errors).first().waitFor({ state: "visible", timeout: budget() }).then(() => {
              throw new Error("Inspector refused the edit or requires a script decision");
            }),
          ]),
          button.click({ timeout: budget(15_000) }),
        ]);
        assert(!allowed && response.ok(), write.path + " HTTP " + response.status());
        return await response.json();
      } catch (error) {
        const status = await read("/status").catch(() => null);
        const ops = status?.capabilities?.active_lane?.operations;
        const notes = await errors.allTextContents().catch(() => []);
        const diagnostics = {
          sent, events, fence: await fence.isVisible().catch(() => false),
          enabled: await button.isEnabled({ timeout: 1000 }).catch(() => null),
          relaxation: ops?.["study.relaxation"]?.state ?? null,
          integration: ops?.["study.time_integration"]?.state ?? null,
          error: notes.join(" ").replace(/Bearer\s+\S+/gi, "[redacted]").slice(0, 180),
        };
        result.submit_diagnostics = diagnostics;
        throw new Error(write.path + " " + JSON.stringify(diagnostics) + " " + error.message);
      } finally {
        allowed = null;
        page.off("request", observe);
      }
    }
    async function apply(order, basis, change) {
      const before = await scene();
      const existing = await manifest();
      assertCoupon(before, order, basis);
      await execution(order, basis);
      const shell = await panel.elementHandle();
      if (change.fem_geometry_order) await radio("Geometry order", change.fem_geometry_order).click();
      else await radio("Magnetization order", change.fem_magnetization_order).click();
      const nextOrder = change.fem_geometry_order ?? order, nextBasis = change.fem_magnetization_order ?? basis;
      await checkOrders(nextOrder, nextBasis);
      assert.equal((await scene()).revision, before.revision, "Draft leaked before Apply");
      const ack = await submit({ path: transactions, revision: before.revision, change },
        panel.locator("[data-slot=inspector-commit-bar]").getByRole("button", { name: /^Apply\b/ }));
      const after = await scene();
      assert(ack.scene_revision === after.revision && after.revision > before.revision);
      assertCoupon(after, nextOrder, nextBasis);
      if (change.fem_geometry_order) {
        const pending = await manifest();
        assert(!pending.generation_id || pending.generation_id === existing.generation_id,
          "Geometry Apply started a build without explicit confirmation");
        assert.notEqual(pending.validated_for_scene_revision, after.revision,
          "Old mesh incorrectly qualified for the new geometry");
      }
      await checkOrders(nextOrder, nextBasis);
      await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
      assert(await shell.evaluate(el => el.isConnected && el === document.querySelector(".fm-inspector")));
      await shell.dispose();
      return after;
    }
    async function build(current, previous) {
      await select("model:object:" + objectId, "model:object:" + objectId + ":mesh");
      await panel.getByText("Policy & Strategy", { exact: true }).first().click();
      await panel.getByRole("button", { name: "Build Shared-Domain Mesh", exact: true }).click();
      const footer = page.locator(".fm-mesh-build-confirm__footer");
      const action = previous?.generation_id ? "Rebuild Mesh" : "Accept & Build";
      const ack = await submit({ path: commands, revision: current.revision },
        footer.getByRole("button", { name: action, exact: true }));
      assert(ack.accepted && ack.command_id);
      while (budget() > 2_000) {
        const updated = await manifest();
        if (updated.generation_id && updated.generation_id !== previous?.generation_id) {
          if (await footer.isVisible()) await footer.getByRole("button", { name: "Close", exact: true }).click();
          return updated;
        }
        const detail = await read(commands + "/" + encodeURIComponent(ack.command_id));
        assert(!["failed", "cancelled", "rejected"].includes(detail.status), "Mesh Build " + detail.status);
        await sleep(600);
      }
      throw new Error("No replacement geometry was published before the timeout");
    }
    async function showMeshSurface() {
      // The default magnetization preview may own the authored CAD surface.
      // Select the solid FEM surface through the same controls as the user.
      const tab = page.getByRole("tablist", { name: "Ribbon tabs" }).getByRole("tab", { name: "View", exact: true });
      if (await tab.getAttribute("aria-selected") !== "true") await tab.click();
      for (const [action, role, name] of [
        ["view-texture", "menuitemradio", "Solid"],
        ["view-surface", "menuitemcheckbox", "Surface on/off"],
      ]) {
        await page.locator('[data-ribbon-action-id="' + action + '"]').click();
        const option = page.getByRole(role, { name, exact: true });
        await option.waitFor({ state: "visible", timeout: budget(10_000) });
        if (await option.getAttribute("aria-checked") !== "true") await option.click();
        if (await option.isVisible()) await page.keyboard.press("Escape");
        await option.waitFor({ state: "hidden", timeout: budget(10_000) });
      }
    }
    async function inspect(current, order, basis, version) {
      assertCoupon(await scene(), order, basis);
      assert.equal(current.topology_schema_version, version);
      const hash = digest(current.topology_fingerprint);
      assert.match(hash, /^[a-f0-9]{64}$/);
      const until = Date.now() + budget();
      while (!received.get(hash)?.bytes && Date.now() < until) await sleep(100);
      const evidence = received.get(hash);
      if (!evidence?.bytes) {
        result.topology_diagnostics = { hash, generation: current.generation_id, transfers,
          remaining_ms: deadline - Date.now(), header: Boolean(evidence) };
        result.failed_canvas = await screenshot().catch(() => null);
        assert.fail("Viewport did not fetch its current scoped FMMT bytes");
      }
      const { bytes, etag, generation } = evidence;
      assert.equal(etag.startsWith('"fmmt3:'), version === 3, "Stale topology ETag representation");
      if (version === 3) assert.equal(generation, current.generation_id, "Stale FMMT v3 generation");
      const { samples, flatVertices, ...geometry } = cylinderSamples(bytes, version);
      const hud = page.getByText("Quadratic geometry", { exact: true });
      await hud.waitFor({ state: version === 3 ? "visible" : "hidden", timeout: budget() });
      let rendered;
      try {
        await showMeshSurface();
        await page.evaluate(data => window.__armCylinder(data), { samples, flatVertices });
        // Request a real frame even when requestAnimationFrame is idle.
        await page.setViewportSize({ width: page.viewportSize().width + 30, height: 1100 });
        const draw = await page.waitForFunction(() => window.__cylinderProof(), null, { timeout: budget() });
        rendered = await draw.jsonValue();
        await draw.dispose();
      } catch (error) {
        result.draw_diagnostics = await page.evaluate(() => window.__cylinderDebug()).catch(() => null);
        result.failed_canvas = await screenshot().catch(() => null);
        throw error;
      }
      assert(rendered.fragments && rendered.matched >= 8 && rendered.canvas.visible);
      return { geometry: order, magnetization: basis, generation: current.generation_id, version,
        topology_sha256: hash, wire_sha256: sha(bytes), samples: samples.length, ...geometry, ...rendered };
    }

    async function screenshot() {
      const canvas = page.locator(".fm-viewport-3d canvas");
      assert.equal(await canvas.count(), 1);
      const png = await canvas.screenshot({ type: "png", timeout: budget() });
      assert(png.length >= 24 && png.length <= 512 * 1024, "Canvas exceeded the managed screenshot budget");
      return { media_type: "image/png", image_proof: true, state: "captured", width: png.readUInt32BE(16),
        height: png.readUInt32BE(20), byte_length: png.length, png_base64: png.toString("base64") };
    }

    result.phase = "automatic cylinder";
    let curved = await manifest();
    if (!curved.generation_id) curved = await build(initial, null);
    result.stages.push(await inspect(curved, "auto", 1, 3));

    result.phase = "linear mapping with P1";
    const linear = await apply("auto", 1, { fem_geometry_order: "linear" });
    const flat = await build(linear, curved);
    result.stages.push(await inspect(flat, "linear", 1, 2));

    result.phase = "field-only change to P2";
    await apply("linear", 1, { fem_magnetization_order: 2 });
    const preserved = await manifest();
    assert.equal(preserved.generation_id, flat.generation_id);
    assert.equal(preserved.topology_fingerprint, flat.topology_fingerprint);
    received.clear();
    await page.reload({ waitUntil: "domcontentloaded", timeout: budget() });
    await execution("linear", 2);
    result.stages.push(await inspect(preserved, "linear", 2, 2));
    result.linear_canvas = await screenshot();

    result.phase = "explicit curved mapping with P2";
    const quadratic = await apply("linear", 2, { fem_geometry_order: "quadratic" });
    const final = await build(quadratic, flat);
    result.stages.push(await inspect(final, "quadratic", 2, 3));

    result.phase = "portable project and session reload";
    const source = await scene();
    const post = async (suffix, data) => {
      const response = await page.request.post(url("/v2/persistence/projects" + suffix),
        { data, maxRetries: 0, timeout: budget() });
      assert(response.ok(), "Project " + suffix + " HTTP " + response.status());
      return response.json();
    };
    const blank = await post("", { name: "Quadratic geometry QA" });
    const display_name = "quadratic-geometry-qa.fms";
    const saved = await post("/authoring", {
      display_name, archive_base64: blank.archive_base64, expected_project_id: blank.project_id,
      expected_revision: blank.revision, scene_document: source,
    });
    const reopened = await post("/open", { display_name, archive_base64: saved.archive_base64 });
    const archive = sha(Buffer.from(saved.archive_base64, "base64"));
    assert.equal(reopened.project_id, blank.project_id);
    assert(reopened.revision === saved.revision && reopened.revision > blank.revision);
    assert.equal(digest(reopened.source_hash), archive);
    assert(reopened.authoring_scene_document, "The .fms archive did not expose a restorable scene");
    assertCoupon(reopened.authoring_scene_document, "quadratic", 2);
    assert.deepEqual(reopened.authoring_scene_document.objects[0].geometry, source.objects[0].geometry);
    received.clear();
    await page.reload({ waitUntil: "domcontentloaded", timeout: budget() });
    await execution("quadratic", 2);
    result.session_after = await fixture();
    assert.deepEqual(result.session_after, result.session);
    const reloaded = await manifest();
    assert.equal(reloaded.generation_id, final.generation_id);
    assert.equal(reloaded.topology_fingerprint, final.topology_fingerprint);
    const redraw = await inspect(reloaded, "quadratic", 2, 3);
    assert.equal(redraw.wire_sha256, result.stages.at(-1).wire_sha256);
    result.quadratic_canvas = await screenshot();
    const stored = reopened.authoring_scene_document;
    result.reopened = { archive_sha256: archive, geometry: stored.study.fem_geometry_order,
      magnetization: stored.study.fem_magnetization_order, order: stored.objects[0].object_mesh.order,
      session_reloaded: true, redraw };
    result.phase = "coupled preconditioner draft";
    // Exercise the real select (including its unset item) and validation.
    // This coupon may build a mesh but must never start a solver.
    const beforeDraft = await scene();
    await select("model:study:stages", "model:study:stages:stage:response");
    await panel.getByText("Solver & Outputs", { exact: true }).click({ timeout: budget(20_000) });
    const trigger = panel.locator('[data-row="solverPreconditioner"] [data-slot="select-trigger"]');
    const workspace = panel.locator('[data-row="solverPreconditionerWorkspaceBytes"]');
    const input = workspace.locator('input[type="text"]');
    const shell = await panel.elementHandle();
    const choose = async label => {
      await trigger.click({ timeout: budget(15_000) });
      await page.locator('[data-slot="select-item"]').filter({ hasText: label }).click({ timeout: budget(15_000) });
    };
    await choose(/Bernstein \+ Poisson FP32 factorization/);
    await input.fill("68719476737");
    await input.blur();
    await workspace.locator('[data-slot="field-error"]').waitFor({ timeout: budget(10_000) });
    await input.fill("30064771072");
    await input.blur();
    await panel.locator('[data-row="solverPreconditionerWorkspaceBytes"][data-invalid="false"]')
      .waitFor({ timeout: budget(10_000) });
    assert.equal(await input.inputValue(), "30064771072");
    await choose(/^Solver default$/);
    await input.waitFor({ state: "hidden", timeout: budget(10_000) });
    await choose(/Bernstein \+ Poisson FP32 factorization/);
    assert.equal(await input.inputValue(), "");
    await choose(/^Solver default$/);
    await input.waitFor({ state: "hidden", timeout: budget(10_000) });
    assert(await shell.evaluate(el => el.isConnected && el === document.querySelector(".fm-inspector")));
    await shell.dispose();
    assert.equal((await scene()).revision, beforeDraft.revision);
    assert.deepEqual(await fixture(), result.session);
    result.workspace_draft = { over_limit_rejected: true, bytes: 30064771072,
      cleared_when_default: true, revision_unchanged: true, panel_stable: true };
    result.source_sha256_after = await hashes();
    assert.deepEqual(result.source_sha256_before, result.source_sha256_after);
    result.proxy_failures = proxy.failures;
    assert.equal(result.errors.length + result.proxy_failures.length + result.violations.length, 0);
    result.state = "passed";
  } finally {
    await browser?.close();
    await proxy.close();
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const env = process.env;
  const result = {
    schema: "fullmag.docker-dev-quadratic-geometry-result.v1",
    scenario: "quadratic-geometry", phase: "admission", state: "failed", failure: null,
    public_url: env.CONTROL_ROOM_PUBLIC_URL, probe_url: env.CONTROL_ROOM_URL,
    browser_gpu_mode: env.CONTROL_ROOM_BROWSER_GPU_MODE,
    playwright_version: createRequire(import.meta.url)("playwright/package.json").version,
    object_id: objectId, errors: [], violations: [], stages: [], transactions: 0, builds: 0,
  };
  try {
    await run(result);
  } catch (error) {
    result.state = "failed";
    result.failure = result.phase + " · " + String(error.message).replace(/Bearer\s+\S+/gi, "[redacted]").slice(0, 500);
    process.exitCode = 1;
  }
  console.log(JSON.stringify(result));
}
