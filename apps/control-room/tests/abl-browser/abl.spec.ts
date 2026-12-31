import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import { test, expect, type APIResponse, type Request, type Response } from "playwright/test";
import { scalarColorRgb } from "../../src/shared/visualization/scalarColorPalette";
import { installFdmColorProbe } from "./renderedFdmColors";
import { installInspectorCommitTrace } from "../../scripts/lib/inspector-commit-trace.mjs";
import { decodeFieldVector } from "../../src/kernel/api/codecs/fieldVectorCodec";

type Profile = "logarithmic" | "tanh" | "custom";
type Face = "x+" | "x-";
type Layer = { profile: Profile; face: Face; amplitude: number; boundaryNm?: number };
type FieldCase = Layer | Layer[] | null;

test.use({
  browserName: "chromium",
  screenshot: "only-on-failure",
  viewport: { width: 1440, height: 1000 },
  launchOptions: {
    executablePath: process.env.FULLMAG_QA_CHROMIUM || undefined,
    args: ["--use-angle=swiftshader-webgl", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
  },
});

function expectedAlpha(x: number, layer: FieldCase): number {
  if (!layer) return 0.01;
  if (Array.isArray(layer)) return Math.max(0.01, ...layer.map(item => expectedAlpha(x, item)));
  const xNm = -80 + (x + 0.5) * 5;
  const boundary = layer.boundaryNm ?? (layer.face === "x-" ? -80 : 80);
  const distanceNm = layer.face === "x-" ? xNm - boundary : boundary - xNm;
  if (distanceNm < 0 || distanceNm > 40) return 0.01;
  const u = Math.max(0, Math.min(1, (40 - distanceNm) / 20));
  const weight = {
    logarithmic: Math.log1p(9 * u) / Math.log(10),
    tanh: (1 + Math.tanh(4 * u - 2) / Math.tanh(2)) / 2,
    custom: u ** 3,
  }[layer.profile];
  return 0.01 + layer.amplitude * weight;
}

test("ABL editor updates the live FDM damping field and canonical script", async ({ page }, info) => {
  test.setTimeout(360_000);
  const workspaceStartupTimeout = 120_000;
  const timeout = 30_000;
  page.setDefaultTimeout(timeout);
  expect(process.env.FULLMAG_QA_ALLOW_ABL_WRITE, "requires explicit writes to a seeded QA scene").toBe("1");
  const fixture = JSON.parse(await readFile(process.env.FULLMAG_QA_FIXTURE!, "utf8"));
  const origin = new URL(process.env.FULLMAG_QA_URL!);
  expect(["localhost", "127.0.0.1", "[::1]"]).toContain(origin.hostname);
  expect(origin.protocol).toBe("http:");
  expect(origin.port).toBeTruthy();
  expect(fixture.origin).toBe(origin.origin);
  expect(fixture.name).toMatch(/^ABL browser QA [0-9a-f]{32}$/);
  expect(fixture.object_id).toBe("ABL QA film");
  expect(fixture.baseline_grid_command).toBeTruthy();
  const url = (path: string) => new URL("/v2/sessions/current/" + path, origin).href;
  const pin = fixture.pin;
  const scope = new URLSearchParams({
    session: pin.session_id, epoch: pin.session_epoch, request_scope_epoch: pin.request_scope_epoch,
  }).toString();
  const headers = { "x-fullmag-session-scope": scope };
  const verifyIdentity = async () => {
    const response = await page.request.get(url("status"));
    expect(response.status()).toBe(200);
    const status = await response.json();
    expect(status.lifecycle.session_resource).toBe("active");
    for (const key of ["session_id", "session_epoch", "request_scope_epoch"]) {
      expect(typeof pin[key]).toBe("string");
      expect(pin[key]).toBeTruthy();
      expect(status.session[key]).toBe(pin[key]);
    }
    expect(status.session.name).toBe(fixture.name);
  };
  const readScene = async () => {
    await verifyIdentity();
    const response = await page.request.get(url("model/scene"), { headers });
    expect(response.status()).toBe(200);
    const scene = await response.json();
    expect(scene.scene.name).toBe(fixture.name);
    expect(scene.objects.map((obj: { id: string }) => obj.id)).toEqual([fixture.object_id]);
    return scene;
  };

  let revision = (await readScene()).revision;
  expect((await readScene()).objects[0].absorbing_boundary ?? null).toBeNull();
  // Inspector controls are optimistic. Wait for the persisted object settings
  // before making another edit, including when a previous PATCH is in flight.
  const waitForVisualization = async (expected: { surface_visible: boolean; active_quantity_id?: string }) => {
    await expect.poll(async () => {
      const response = await page.request.get(url("visualization/state"), { headers });
      try {
        expect(response.status()).toBe(200);
        const state = await response.json();
        const target = state.targets.objects.find(
          (item: { scope_id: string }) => item.scope_id === fixture.object_id,
        );
        return {
          surface_visible: target?.settings.surface_visible,
          active_quantity_id: target?.settings.active_quantity_id,
        };
      } finally {
        await response.dispose();
      }
    }, { timeout, message: "Wait for the object's committed surface and quantity" }).toMatchObject(expected);
  };
  const objectUrl = url("model/objects/" + encodeURIComponent(fixture.object_id));
  const samplesUrl = url("data/fields/mat_alpha/samples/vector");
  const viewport = page.locator(".fm-viewport-3d");
  const canvas = viewport.locator("canvas").first();
  const inspectField = async (
    response: Response | APIResponse,
    layer: FieldCase,
    expectedScope: "object" | "full",
  ) => {
    const bytes = await response.body();
    const packet = decodeFieldVector(Uint8Array.from(bytes).buffer);
    expect(packet.quantityId).toBe("mat_alpha");
    const grid = [32, 8, 2];
    const cellCount = grid[0] * grid[1] * grid[2];
    expect(packet.grid).toEqual(expectedScope === "object" ? [cellCount, 1, 1] : grid);
    expect(packet.nComp).toBe(1);
    expect(packet.scopeKind).toBe(expectedScope);
    if (expectedScope === "object") {
      expect(packet.scopeId).toBe(fixture.object_id);
      expect(packet.indexing).toBe("explicit_node_indices");
      expect(packet.nodeIndices).toHaveLength(cellCount);
    }
    const firstRow = new Array<number>(grid[0]);
    const coveredCells = new Uint8Array(cellCount);
    let maximumError = 0;
    for (let i = 0; i < packet.values.length; i++) {
      const cell = packet.nodeIndices?.[i] ?? i;
      coveredCells[cell] = 1;
      const alpha = packet.values[i];
      maximumError = Math.max(maximumError, Math.abs(alpha - expectedAlpha(cell % grid[0], layer)));
      if (cell < grid[0]) firstRow[cell] = alpha;
    }
    expect(coveredCells).toEqual(new Uint8Array(cellCount).fill(1));
    return { maximumError, etag: response.headers().etag, sha256: createHash("sha256").update(bytes).digest("hex"),
      firstRow };
  };
  await page.addInitScript(installFdmColorProbe);
  await installInspectorCommitTrace(page);
  const evidence: unknown[] = [];
  const observeChange = async (step: string, layer: FieldCase, action: () => Promise<void>) => {
    // Only traffic issued by this page after the edit counts. A separate API
    // poll could otherwise make a stale viewport look like an updated field.
    const issued = new WeakSet<Request>();
    const traffic: unknown[] = [];
    const record = (entry: unknown) => {
      if (traffic.length === 64) traffic.shift();
      traffic.push(entry);
    };
    const onRequest = (request: Request) => {
      if (request.url().split("?")[0] !== samplesUrl) return;
      issued.add(request);
      record({ event: "request", query: new URL(request.url()).search,
        ifNoneMatch: request.headers()["if-none-match"] });
    };
    const onResponse = (response: Response) => {
      if (issued.has(response.request())) record({ event: "response", status: response.status(),
        etag: response.headers().etag, revision: response.headers()["x-fullmag-field-revision"] });
    };
    const onFailure = (request: Request) => {
      if (issued.has(request)) record({ event: "failure", error: request.failure()?.errorText });
    };
    const beforeDraw = page.url() === "about:blank" ? 0 : await page.evaluate(() => {
      window.ablColorProbe.armed = true;
      return window.ablColorProbe.sequence;
    });
    page.on("request", onRequest);
    page.on("response", onResponse);
    page.on("requestfailed", onFailure);
    let lastObservation: Awaited<ReturnType<typeof inspectField>> | undefined;
    try {
      await Promise.all([
        page.waitForResponse(async (response) => {
          if (!issued.has(response.request()) || response.status() !== 200) return false;
          let sample: Awaited<ReturnType<typeof inspectField>>;
          try {
            sample = await inspectField(response, layer, "object");
          } catch (error) {
            // Chromium can evict the body of a superseded request. Recover only
            // the exact representation the page received, identified by its ETag.
            if (!String(error).includes("No data found for resource with given identifier")) throw error;
            const etag = response.headers().etag;
            if (!etag || etag.startsWith("W/")) return false;
            const replay = await page.request.get(response.url(), { headers });
            try {
              if (!replay.ok() || replay.headers().etag !== etag) return false;
              sample = await inspectField(replay, layer, "object");
            } finally {
              await replay.dispose();
            }
          }
          if (!(sample.maximumError < 2e-7)) return false;
          lastObservation = sample;
          return true;
        }, { timeout: step === "baseline" ? workspaceStartupTimeout + timeout : timeout }),
        action(),
      ]);
      // The clean fixture uses the default Viridis palette and automatic range.
      // Compare the FMVP row with RGB actually bound to a cuboid draw, ordered
      // by world x from its per-instance matrices. A stale redraw cannot pass.
      const row = lastObservation!.firstRow;
      const min = Math.min(...row), max = Math.max(...row);
      const expectedColors = row.map(alpha => scalarColorRgb(max === min ? 0.5 : (alpha - min) / (max - min), "viridis"));
      const matched = await page.waitForFunction(({ beforeDraw, expectedColors }) => {
        const draw = window.ablColorProbe.draw;
        if (!draw || draw.sequence <= beforeDraw || !(draw.spread <= 1e-5)) return false;
        return draw.row.every((rgb, x) =>
          rgb.every((channel, k) => Math.abs(channel - expectedColors[x][k]) < 1e-5)) ? draw : false;
      }, { beforeDraw, expectedColors }, { timeout });
      const rendered = await matched.jsonValue();
      await matched.dispose();
      await expect(viewport).toHaveAttribute("data-fdm-model-count", "512", { timeout });
      await expect(canvas).toBeVisible();
      const drawingBuffer = await canvas.evaluate((node: HTMLCanvasElement) => {
        const gl = node.getContext("webgl2") || node.getContext("webgl");
        return gl && !gl.isContextLost() ? [gl.drawingBufferWidth, gl.drawingBufferHeight] : [];
      });
      expect(drawingBuffer).toHaveLength(2);
      expect(Math.min(...drawingBuffer)).toBeGreaterThan(0);
      await canvas.screenshot({ path: info.outputPath(step + ".png") });
      evidence.push({ step, revision, layer, drawingBuffer, rendered, ...lastObservation });
    } catch (error) {
      const diagnostics: Record<string, unknown> = { revision, pin, traffic };
      try {
        await verifyIdentity();
        const meta = await page.request.get(url("data/fields/mat_alpha/meta"), { headers, timeout: 5000 });
        diagnostics.metaStatus = meta.status();
        if (meta.ok()) {
          const field = await meta.json();
          diagnostics.field = Object.fromEntries(["state", "field_revision", "source_revision", "domain_generation_id",
            "location", "stats", "materialization_reason_code"].map(key => [key, field[key]]));
        }
        const response = await page.request.get(samplesUrl + "?component=full", { headers, timeout: 5000 });
        diagnostics.directStatus = response.status();
        if (response.status() === 200) diagnostics.directField = await inspectField(response, layer, "full");
      } catch (probeError) {
        diagnostics.probeError = String(probeError);
      }
      await writeFile(info.outputPath(step + "-field-diagnostics.json"), JSON.stringify(diagnostics, null, 2));
      throw error;
    } finally {
      page.off("request", onRequest);
      page.off("response", onResponse);
      page.off("requestfailed", onFailure);
      if (!page.isClosed() && page.url() !== "about:blank") {
        const lastDraw = await page.evaluate(() => {
          window.ablColorProbe.armed = false;
          return window.ablColorProbe.draw;
        });
        await writeFile(info.outputPath(step + "-surface-rgb.json"), JSON.stringify(lastDraw));
      }
      await writeFile(info.outputPath(step + "-samples.json"), JSON.stringify(lastObservation ?? null));
    }
  };

  await observeChange("baseline", null, async () => {
    await page.goto(new URL("/workspace", origin).href, { waitUntil: "domcontentloaded", timeout: workspaceStartupTimeout });
    await expect(page.getByRole("tab", { name: fixture.name, exact: true })).toBeVisible({ timeout: workspaceStartupTimeout });
    const home = page.locator('.fm-home-overlay[data-state="home-overlay"]');
    if (await home.isVisible()) await page.getByRole("button", { name: "Back to simulation", exact: true }).click();
    await page.locator("#fm-main-content.fm-workspace-body").waitFor();
    await page.getByRole("tab", { name: "Workspace", exact: true }).click();
    await page.getByTitle("Expand All", { exact: true }).click();
    await page.locator(`[data-node-id="model:object:${fixture.object_id}:visualization"]`).click();
    const shaded = page.getByRole("radio", { name: "Shaded", exact: true });
    await page.getByRole("radio", { name: "Off", exact: true }).click();
    await expect(page.getByRole("radio", { name: "Off", exact: true })).toBeChecked();
    await waitForVisualization({ surface_visible: false });
    await shaded.click();
    await expect(shaded).toBeChecked();
    await waitForVisualization({ surface_visible: true });
    const quantity = page.getByRole("combobox", { name: "Quantity source", exact: true });
    await expect(quantity).toBeEnabled({ timeout });
    await quantity.click();
    await page.getByRole("option", { name: /material alpha|gilbert damping|α/i }).first().click();
    await expect(quantity).toContainText(/alpha|damping|α/i);
    await waitForVisualization({ surface_visible: true, active_quantity_id: "mat_alpha" });
    await expect(shaded).toBeChecked();
  });
  await page.screenshot({ path: info.outputPath("shaded-material-alpha.png") });
  const parentId = `model:object:${fixture.object_id}`;
  const parent = page.locator(`[data-node-id="${parentId}"]`);
  const child = page.locator(`[data-node-id="${parentId}:absorbing-boundary"]`);
  const enabled = page.getByRole("switch", { name: "Toggle Absorbing boundary (SAL)", exact: true });
  const save = page.locator('[data-slot="inspector-commit-bar"]').getByRole("button", { name: /^Apply\b/ });
  const field = (name: string) => page.locator("input,textarea").and(page.getByLabel(name, { exact: true }));
  const select = async (name: string, option: string) => {
    await page.getByRole("combobox", { name, exact: true }).click();
    await page.getByRole("option", { name: option, exact: true }).click();
  };
  await parent.click();
  await expect(enabled).toHaveAttribute("aria-checked", "false");
  await expect(child).toHaveCount(0);
  await expect(field("Ramp rise width")).toHaveCount(0);
  if (await parent.getAttribute("aria-expanded") === "true") {
    await parent.locator(".fm-explorer-tree-row__branch").click();
  }
  const [activation] = await Promise.all([
    page.waitForResponse(r => r.url() === objectUrl && r.request().method() === "PATCH"),
    enabled.click(),
  ]);
  expect(activation.status()).toBe(200);
  const activatedScene = await readScene();
  expect(activatedScene.revision).toBeGreaterThan(revision);
  revision = activatedScene.revision;
  const [initialLayer] = activatedScene.objects[0].absorbing_boundary.layers;
  expect(initialLayer.geometry).toEqual({ kind: "faces", faces: ["x+"] });
  await expect(parent).toHaveAttribute("aria-expanded", "true");
  await expect(child).toBeVisible();
  await child.click();
  const group = page.locator('[data-slot="inspector-root"]').filter({
    has: field("Maximum damping increment"),
  });
  await expect(group).toBeVisible();
  const panel = await group.elementHandle();
  const apply = async (step: string, layer: Layer | null) => {
    await readScene();
    const patch = layer ? { layers: [{
      layer_id: initialLayer.layer_id,
      name: initialLayer.name,
      enabled: true,
      geometry: { kind: "faces", faces: [layer.face] },
      total_width_m: 40e-9,
      ramp_width_m: 20e-9,
      max_damping: layer.amplitude,
      profile: layer.profile,
      frame: "universe",
      ...(layer.profile === "custom" ? { expression: "u**3" } : {}),
    }] } : null;
    await observeChange(step, layer, async () => {
      const [saved] = await Promise.all([
        page.waitForResponse((r) => r.url() === objectUrl && r.request().method() === "PATCH", { timeout }),
        layer ? save.click() : enabled.click(),
      ]);
      expect(saved.status()).toBe(200);
      expect(saved.request().postDataJSON().absorbing_boundary).toEqual(patch);
      const scene = await readScene();
      expect(scene.revision).toBeGreaterThan(revision);
      revision = scene.revision;
      expect(scene.objects[0].absorbing_boundary ?? null).toEqual(patch);
    });
    if (layer) {
      await expect(group).toBeVisible();
      expect(await group.evaluate((element, original) => element === original, panel)).toBe(true);
    } else {
      await expect(child).toHaveCount(0);
      await expect(enabled).toHaveAttribute("aria-checked", "false");
    }
    if (layer?.profile === "custom" || !layer) {
      const rendered = await page.request.post(url("model/syncs"), { headers, data: { expected_scene_revision: revision } });
      expect(rendered.status()).toBe(200);
      const { source } = await rendered.json();
      expect(typeof source).toBe("string");
      const calls = source.split("\n").filter((line: string) => line.includes(".alpha.absorbing_boundary("));
      expect(calls).toHaveLength(layer ? 1 : 0);
      if (layer) {
        expect(source).toContain("layers=[");
        expect(source).toMatch(/expression=["']u\*\*3["']/);
        expect(source).toMatch(/geometry=fm\.AbsorbingGeometry\.faces\(faces=\[["']x-["']\]\)/);
      }
      await writeFile(info.outputPath(step + "-export.py"), source);
    }
  };
  await field("Total absorbing width").fill("40");
  await field("Ramp rise width").fill("20");
  await field("Maximum damping increment").fill("0.5");
  await page.getByRole("radio", { name: "Universe world", exact: true }).click();
  await select("Ramp profile shape", "Logarithmic");
  await expect(field("Custom profile f(u) on u ∈ [0, 1]")).toHaveCount(0);
  await apply("added-x-plus", { profile: "logarithmic", face: "x+", amplitude: 0.5 });
  await page.getByRole("button", { name: "X-", exact: true }).click();
  await page.getByRole("button", { name: "X+", exact: true }).click();
  await select("Ramp profile shape", "Tanh");
  await field("Maximum damping increment").fill("0.8");
  await expect(field("Custom profile f(u) on u ∈ [0, 1]")).toHaveCount(0);
  await apply("moved-x-minus", { profile: "tanh", face: "x-", amplitude: 0.8 });
  await select("Ramp profile shape", "Custom");
  await field("Custom profile f(u) on u ∈ [0, 1]").fill("u**3");
  await apply("custom", { profile: "custom", face: "x-", amplitude: 0.8 });
  const left: Layer = { profile: "custom", face: "x-", amplitude: 0.8, boundaryNm: -80 };
  const right: Layer = { profile: "custom", face: "x+", amplitude: 0.3, boundaryNm: 40 };
  await select("Contour geometry", "Arbitrary cut plane");
  await field("Reference origin / center x").fill("-80");
  await page.getByRole("button", { name: "Reverse normal" }).click();
  await field("Layer name").fill("Left plane");
  await page.getByRole("button", { name: "Duplicate layer" }).click();
  await field("Layer name").fill("Interior plane");
  await field("Reference origin / center x").fill("40");
  await page.getByRole("button", { name: "Reverse normal" }).click();
  await field("Maximum damping increment").fill("0.3");
  // Hold the first collection PATCH to exercise draft focus and structural stability across pending and ACK.
  const inspectorSnapshot = () => group.evaluate(root => {
    const scrollArea = root.querySelector('[data-slot="inspector-scroll"]');
    if (!scrollArea) throw new Error("Missing Inspector scroll viewport");
    return {
      fields: [...root.querySelectorAll<HTMLInputElement | HTMLSelectElement>("input,select")].map(control => ({
        label: control.getAttribute("aria-label"), disabled: control.disabled, opacity: getComputedStyle(control).opacity,
      })),
      animations: root.getAnimations({ subtree: true }).filter(a =>
        a.effect instanceof KeyframeEffect && a.effect.getKeyframes().some(frame => "opacity" in frame)).length,
      scroll: scrollArea.scrollTop, focus: document.activeElement?.getAttribute("aria-label"),
    };
  });
  const commitCount = () => page.evaluate(() => {
    const trace = (window as Window & {
      __FULLMAG_INSPECTOR_COMMIT_TRACE__?: { commits: unknown[]; dropped: number; errors: number };
    }).__FULLMAG_INSPECTOR_COMMIT_TRACE__;
    if (!trace || trace.errors) throw new Error("Inspector render trace is unavailable");
    return trace.commits.length + trace.dropped;
  });
  const saveLayers = async (step: string, expected: Layer[], expectedCount: number) => {
    await verifyIdentity();
    await observeChange(step, expected, async () => {
      const [response] = await Promise.all([
        page.waitForResponse(r => r.url() === objectUrl && r.request().method() === "PATCH"),
        save.evaluate((button: HTMLButtonElement) => button.click()),
      ]);
      expect(response.status()).toBe(200);
      const scene = await readScene();
      expect(scene.revision).toBeGreaterThan(revision);
      revision = scene.revision;
      const layers = scene.objects[0].absorbing_boundary.layers;
      expect(layers).toEqual(response.request().postDataJSON().absorbing_boundary.layers);
      expect(new Set(layers.map((item: { layer_id: string }) => item.layer_id)).size).toBe(expectedCount);
      expect(layers[0]).toMatchObject({ name: "Left plane", enabled: true, geometry: { kind: "plane", normal: [-1, 0, 0], origin: [expect.any(Number), 0, 0] } });
      expect(layers[0].geometry.origin[0] * 1e9).toBeCloseTo(expectedCount === 2 ? -80 : -60, 10);
      if (expectedCount === 2) {
        expect(layers[1]).toMatchObject({ name: "Interior plane", enabled: expected.length === 2,
          geometry: { kind: "plane", normal: [1, 0, 0], origin: [4e-8, 0, 0] } });
      }
    });
    expect(await group.evaluate((element, original) => element === original, panel)).toBe(true);
  };
  await field("Reference origin / center x").focus();
  // Let transitions from the setup edits finish before measuring the save itself.
  await expect.poll(async () => (await inspectorSnapshot()).animations).toBe(0);
  const baseline = await inspectorSnapshot();
  expect(baseline.focus).toBe("Reference origin / center x");
  expect(baseline.animations).toBe(0);
  const beforeCommits = await commitCount();
  let patchCount = 0;
  await page.route(objectUrl, async route => {
    if (route.request().method() === "PATCH") {
      patchCount++;
      try {
        expect(await inspectorSnapshot()).toEqual(baseline);
        expect(await group.evaluate((element, original) => element === original, panel)).toBe(true);
      } finally {
        await route.continue();
      }
    } else {
      await route.continue();
    }
  });
  try {
    await saveLayers("two-distinct-planes", [left, right], 2);
    expect(await inspectorSnapshot()).toEqual(baseline);
    expect(patchCount).toBe(1);
    expect(await commitCount() - beforeCommits).toBeLessThanOrEqual(48);
    await page.screenshot({ path: info.outputPath("independent-planes-inspector.png") });
  } finally {
    await page.unroute(objectUrl);
  }
  await expect(page.getByRole("button", { name: "Interior plane", exact: true }))
    .toHaveAttribute("aria-pressed", "true");
  await expect(field("Reference origin / center x")).toHaveValue("40");
  await page.getByRole("switch", { name: "Enable absorbing layer", exact: true }).click();
  await saveLayers("interior-plane-disabled", [left], 2);
  await expect(page.getByRole("button", { name: "Interior plane (disabled)", exact: true }))
    .toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: "Remove active layer" }).click();
  await expect(page.getByRole("button", { name: "Left plane", exact: true }))
    .toHaveAttribute("aria-pressed", "true");
  // Reposition the remaining plane so its field changes after removal as well.
  await field("Reference origin / center x").fill("-60");
  await saveLayers("interior-plane-removed", [{ ...left, boundaryNm: -60 }], 1);
  await parent.click();
  await apply("removed", null);
  // Pick the rendered film, then add its absorber from the Physics ribbon.
  await canvas.click();
  const object = page.locator(`[data-node-id="model:object:${fixture.object_id}"]`);
  await expect(object).toHaveAttribute("aria-selected", "true");
  await page.getByRole("tab", { name: "Physics", exact: true }).click();
  const addBoundary = page.getByRole("button", { name: "Add ABL", exact: true });
  await expect(addBoundary).toBeEnabled();
  await page.screenshot({ path: info.outputPath("ribbon-selected-film.png") });
  const [created] = await Promise.all([
    page.waitForResponse(r => r.url() === objectUrl && r.request().method() === "PATCH"),
    addBoundary.click(),
  ]);
  expect(created.status()).toBe(200);
  const ribbonScene = await readScene();
  expect(ribbonScene.revision).toBeGreaterThan(revision);
  expect(ribbonScene.objects[0].absorbing_boundary).toEqual({
    faces: initialLayer.geometry.faces,
    frame: initialLayer.frame,
    profile: initialLayer.profile,
    total_width_m: initialLayer.total_width_m,
    ramp_width_m: initialLayer.ramp_width_m,
    max_damping: initialLayer.max_damping,
  });
  await expect(child).toHaveAttribute("aria-selected", "true");
  await expect(group).toBeVisible();
  await page.screenshot({ path: info.outputPath("ribbon-created-absorber.png") });

  await writeFile(info.outputPath("abl-field-evidence.json"), JSON.stringify({ session: pin, evidence }, null, 2));
});
