/**
 * Explicitly prepare one isolated verification slot through the real Control Room.
 * This is separate from the stateless browser QA runner. It selects a tab locally
 * but never creates, closes or solves a session. Run in the managed browser helper.
 */
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
import { readFile } from "node:fs/promises";
import { createHash } from "node:crypto";

const sha = value => createHash("sha256").update(value).digest("hex");
const RESULT_SCHEMA = "fullmag.docker-dev-magnetic-review-result.v1";
const CONFIG_PATH = "/opt/fullmag/magnetic-review-config.json";

const MODULE = "analysis.magnetic-textures";
const SCHEMAS = ["analysis.magnetic-textures.analysis-recipe.v1",
  "analysis.magnetic-textures.track-corrections.v1", "analysis.magnetic-textures.workspace-settings.v1"];
const ID = /^[A-Za-z0-9_.:-]{1,160}$/;
const HEX = /^[a-f0-9]{64}$/;
const fail = message => { throw new Error(message); };
const requireValue = (condition, message) => { if (!condition) fail(message); };

export function parseOptions(argv) {
  const keys = ["origin", "session-id", "scope", "run-id", "object-id", "baseline-session-id", "confirm-write-to-slot"];
  const values = {};
  for (let i = 0; i < argv.length; i += 2) {
    const key = argv[i]?.replace(/^--/, "");
    requireValue(argv[i] === "--" + key && keys.includes(key) && !(key in values) &&
      typeof argv[i + 1] === "string" && !argv[i + 1].startsWith("--"), "Invalid or duplicate option");
    values[key] = argv[i + 1];
  }
  requireValue(keys.every(k => values[k]), "All options are required: " + keys.map(k => "--" + k).join(" "));
  const origin = new URL(values.origin);
  requireValue(origin.protocol === "http:" && origin.hostname === "127.0.0.1" && origin.port &&
    origin.pathname === "/" && !origin.search && !origin.hash && !origin.username && !origin.password,
    "Origin must be an explicit loopback HTTP port");
  const sessionId = values["session-id"], baselineId = values["baseline-session-id"];
  requireValue(/^[A-Za-z0-9_-]+$/.test(sessionId) && /^[A-Za-z0-9_-]+$/.test(baselineId) &&
    sessionId !== baselineId && values["confirm-write-to-slot"] === sessionId &&
    ID.test(values["run-id"]) && ID.test(values["object-id"]), "Invalid or unconfirmed isolated identity");
  const scope = values.scope;
  const pairs = [...new URLSearchParams(scope)];
  requireValue(pairs.length === 3 && pairs[0][0] === "session" && pairs[0][1] === sessionId &&
    pairs[1][0] === "epoch" && pairs[2][0] === "request_scope_epoch" &&
    pairs.every(([,v]) => v.length > 0) && pairs.map(([k,v]) => encodeURIComponent(k) + "=" + encodeURIComponent(v)).join("&") === scope,
    "Scope must be canonical and belong to the confirmed slot");
  return {origin:origin.origin, sessionId, baselineId, scope, runId:values["run-id"], objectId:values["object-id"],
    epoch:pairs[1][1], requestEpoch:pairs[2][1]};
}

export function checkOwner(options, rows, status, run) {
  const current = rows.filter(r => r.current);
  const target = rows.filter(r => r.session_id === options.sessionId);
  requireValue(current.length === 1 && current[0].session_id === options.baselineId && target.length === 1 &&
    target[0].session_scope === options.scope &&
    /^Magnetic texture verification [a-f0-9]{32}$/.test(target[0].name ?? "") &&
    target[0].current === false, "Target is not the confirmed isolated verification slot");
  const session = status.session;
  requireValue(status.lifecycle?.session_resource === "active" && session?.session_id === options.sessionId &&
    session.session_epoch === options.epoch && session.request_scope_epoch === options.requestEpoch &&
    run.session_id === options.sessionId && run.run_id === options.runId &&
    ["completed", "succeeded"].includes(run.status), "Session, scope or completed run changed");
}

export function checkJob(options, path, body) {
  requireValue(path === "/v2/analysis/textures/jobs" && body?.operation === "track" &&
    body.source?.kind === "active_session" && !body.reference_source &&
    body.object_id === options.objectId && (!body.parameters?.object_id || body.parameters.object_id === options.objectId) &&
    !body.source.monitor_id && !body.source.stage_id &&
    Object.keys(body.source).every(k => ["kind","monitor_id","stage_id"].includes(k)) &&
    body.support == null && body.analysis_device === "cpu" &&
    Object.keys(body.parameters ?? {}).every(k => k === "object_id"),
    "Only one unmodified active-snapshot track job is allowed");
}

export function checkDefinition(body, allowedSchemas, resultId, proof) {
  const d = body?.definition;
  requireValue(Number.isSafeInteger(body?.expected_scene_revision) && body.expected_scene_revision >= 0 &&
    d?.module_id === MODULE && allowedSchemas.includes(d.definition_schema) && ID.test(d.definition_id ?? ""),
    "Unexpected definition or scene revision");
  if (d.definition_schema === SCHEMAS[0]) {
    const r = d.settings?.recipe;
    requireValue(r?.resultId === resultId && r.operation === "track" && validProof(r.sourceProof) &&
      sameProof(r.sourceProof, proof),
      "Recipe does not match the measured result");
  } else if (d.definition_schema === SCHEMAS[1]) {
    const r = d.settings, binding = r?.sceneBinding;
    requireValue(Array.isArray(r?.selectedTrackIds) && r.selectedTrackIds.length === 1 &&
      Boolean(binding?.tracks?.[r.selectedTrackIds[0]]) && HEX.test(binding?.digest ?? "") &&
      sameProof(binding?.sourceProof, proof),
      "Review must bind exactly one measured track");
  } else {
    requireValue(d.settings?.settings && typeof d.settings.settings === "object", "Workspace settings missing");
  }
  return d.definition_schema;
}

function sameProof(a, b) {
  return validProof(a) && validProof(b) && a.kind === b.kind && a.sha256 === b.sha256 &&
    a.discretization === b.discretization && a.scopeSha256 === b.scopeSha256 && a.execution === b.execution;
}

// Match the Control Room's canonical source proof, using the actual wire manifest.
export function proofFromManifest(manifest) {
  const source = manifest?.source, p = manifest?.provenance;
  const lane = (value, resolved) => {
    const fields = [value?.backend, value?.device, value?.precision, value?.mode];
    return fields.every(v => typeof v === "string" && /^[A-Za-z0-9_.-]+$/.test(v) &&
      !/^(?:unknown|unresolved)$/i.test(v) && (!resolved || !/^auto$/i.test(v))) &&
      typeof value?.lossy_fallback_used === "boolean" ? [...fields, value.lossy_fallback_used] : null;
  };
  const requested = lane(p?.requested_execution, false), resolved = lane(p?.resolved_execution, true);
  const device = p?.resolved_analysis_device ?? p?.analysis_device;
  if (source?.source_kind !== "active_session" || !HEX.test(source.portable_content_sha256 ?? "") ||
      !["fdm","fem"].includes(p?.discretization) || !requested || !resolved || !["cpu","gpu"].includes(device)) return null;
  const execution = JSON.stringify([requested,resolved,device,p.requested_analysis_device ?? null]);
  const scope = JSON.stringify({dataset:source.dataset_id ?? null,stage:source.stage_id ?? null,study:null});
  return {kind:"active_session",sha256:source.portable_content_sha256,discretization:p.discretization,
    // textureSourceProof hashes the canonical JSON of the execution string.
    scopeSha256:sha(scope),execution:sha(JSON.stringify(execution))};
}

function validProof(p) {
  return p?.kind === "active_session" && ["fdm","fem"].includes(p.discretization) &&
    [p.sha256, p.scopeSha256, p.execution].every(x => typeof x === "string" && HEX.test(x));
}

// Only fixed phase names and local script line numbers are safe in retained logs.
let phase = "config";
let blockedAt = null;
export function localFrame(error) {
  for (const line of String(error?.stack ?? "").split("\n")) {
    if (!/^\s*at /.test(line) || /^\s*at (?:fail|requireValue) \(/.test(line)) continue;
    const match = line.match(/prepare-magnetic-texture-review\.mjs:(\d+):\d+/);
    if (match) return match[1];
  }
  return "unknown";
}

async function main() {
  requireValue(process.argv.length === 2, "Unexpected arguments");
  const raw = await readFile(CONFIG_PATH);
  requireValue(raw.length <= 4096 && sha(raw) === process.env.CONTROL_ROOM_MAGNETIC_REVIEW_CONFIG_SHA256,
    "Configuration pin differs");
  const config = JSON.parse(raw.toString("utf8"));
  const expected = ["session_id","scope","run_id","object_id","baseline_session_id","confirm_write_to_slot"];
  requireValue(config && typeof config === "object" && !Array.isArray(config) &&
    Object.keys(config).length === expected.length && expected.every(k => typeof config[k] === "string"),
    "Invalid configuration");
  const options = parseOptions(["--origin",process.env.CONTROL_ROOM_PUBLIC_URL,
    "--session-id",config.session_id,"--scope",config.scope,"--run-id",config.run_id,
    "--object-id",config.object_id,"--baseline-session-id",config.baseline_session_id,
    "--confirm-write-to-slot",config.confirm_write_to_slot]);
  // The proxy accepts only the fixed private frontend and the specified loopback origin.
  const { startBrowserQaLoopbackProxy } = await import("./lib/browser-qa-loopback-proxy.mjs");
  phase = "proxy";
  const proxy = await startBrowserQaLoopbackProxy(options.origin, "http://frontend:8080");
  let browser, watchdog;
  try {
    const budget = Number(process.env.CONTROL_ROOM_BROWSER_QA_TIMEOUT_MS);
    requireValue(Number.isSafeInteger(budget) && budget >= 30000 && budget <= 900000, "Invalid browser budget");
    watchdog = setTimeout(() => { void browser?.close().catch(() => {}); }, budget - 5000);
    watchdog.unref();
    const require = createRequire(import.meta.url);
    phase = "playwright";
    const playwrightVersion = require("playwright/package.json").version;
    requireValue(playwrightVersion === process.env.CONTROL_ROOM_EXPECTED_PLAYWRIGHT_VERSION, "Playwright version differs");
    const { chromium } = await import("playwright");
    browser = await chromium.launch({headless:true, args:["--headless=new", "--disable-dev-shm-usage",
      "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist", "--no-sandbox",
      "--use-angle=swiftshader-webgl", "--use-gl=angle"]});
    const context = await browser.newContext({viewport:{width:1440,height:1000}, serviceWorkers:"block"});
    const page = await context.newPage();
    const timeout = Math.min(120000, budget - 10000);
    page.setDefaultTimeout(timeout);
    const get = async (path, scoped = true) => {
      const response = await context.request.get(options.origin + path, {timeout:30000,
        headers:scoped ? {"x-fullmag-session-scope":options.scope} : {}});
      requireValue(response.ok(), "GET " + path + " returned " + response.status());
      return response.json();
    };
    const target = "/v2/sessions/" + encodeURIComponent(options.sessionId);
    const owner = async () => {
      const rows = (await get("/v2/sessions", false)).sessions;
      requireValue(Array.isArray(rows), "Session list unavailable");
      checkOwner(options, rows, await get(target + "/status"),
        await get(target + "/simulation/runs/current"));
    };
    const definitions = async () => {
      const d = await get(target + "/analysis/postprocessing/definitions");
      requireValue(Array.isArray(d.definitions) && Number.isSafeInteger(d.scene_revision), "Definition registry unavailable");
      return d;
    };
    const textureDefs = d => d.definitions.filter(x => x.module_id === MODULE);
    await owner();
    phase = "preflight";
    const initial = await definitions();
    requireValue(textureDefs(initial).length === 0, "Slot already contains magnetic texture records");
    const initialRevision = initial.scene_revision;
    let jobIssued = false, jobId = null, resultId = null, proof = null;
    const created = new Set();
    let guardError = null;
    let reportBlock;
    const blocked = new Promise(resolve => { reportBlock = resolve; });
    await context.route("**/*", async route => {
      const request = route.request(), url = new URL(request.url()), method = request.method();
      if (url.origin !== options.origin) return route.abort("blockedbyclient");
      const path = url.pathname;
      if (["GET","HEAD","OPTIONS"].includes(method)) {
        if (path.startsWith("/v2/analysis/textures/") || path.startsWith(target + "/")) {
          const headers = {...await request.allHeaders(), "x-fullmag-session-scope":options.scope};
          return route.continue({headers});
        }
        return route.continue();
      }
      if (method === "POST" && path === "/v2/platform/microlab/session") {
        const body = request.postDataJSON();
        if (body?.device_login === true && Object.keys(body).length === 1) return route.fulfill({status:204});
        return route.abort("blockedbyclient");
      }
      if (method !== "POST" || !["/v2/analysis/textures/jobs",
        target + "/analysis/postprocessing/definitions"].includes(path)) {
        // Presentation, authentication and telemetry writes are never forwarded.
        return route.abort("blockedbyclient");
      }
      try {
        requireValue(!guardError, "A previous request failed");
        const body = request.postDataJSON();
        if (path === "/v2/analysis/textures/jobs") {
          requireValue(!jobIssued && created.size === 0, "A second job is forbidden");
          checkJob(options, path, body);
          await owner();
          requireValue(textureDefs(await definitions()).length === 0, "Slot acquired existing records");
          jobIssued = true;
          // Forward exactly once and bind the result to this newly accepted job.
          const headers = {...await request.allHeaders(), "x-fullmag-session-scope":options.scope};
          const response = await route.fetch({headers, maxRetries:0, maxRedirects:0, timeout:30000});
          if (!response.ok()) phase = "track-http-" + response.status();
          requireValue(response.ok(), "Track submission returned " + response.status());
          const job = await response.json();
          requireValue(job.operation === "track" && ID.test(job.job_id ?? "") && job.cache_hit === false,
            "Track job was not a new qualified computation");
          jobId = job.job_id;
          return route.fulfill({response});
        } else if (method === "POST" && path === target + "/analysis/postprocessing/definitions") {
          requireValue(jobIssued, "Definitions require a measured result");
          await owner();
          const registry = await definitions();
          const d = body?.definition;
          requireValue(body?.expected_scene_revision === registry.scene_revision &&
            registry.scene_revision === initialRevision + created.size &&
            textureDefs(registry).every(x => created.has(x.definition_schema)) &&
            !created.has(d?.definition_schema), "Registry changed or definition already exists");
          if (d?.definition_schema === SCHEMAS[0]) {
            resultId = d.settings?.recipe?.resultId;
            requireValue(typeof resultId === "string" && ID.test(resultId), "Invalid result ID");
            requireValue(jobId, "No confirmed track job");
            const job = await get("/v2/analysis/textures/jobs/" + encodeURIComponent(jobId));
            requireValue(job.status === "completed" && job.result_id === resultId && job.operation === "track" && job.cache_hit === false,
              "Recipe does not belong to the newly submitted track job");
            const m = await get("/v2/analysis/textures/results/" + encodeURIComponent(resultId));
            requireValue(m.result_id === resultId && m.operation === "track" &&
              m.source?.source_kind === "active_session" && m.source.session_id === options.sessionId &&
              m.source.run_id === options.runId && HEX.test(m.source.portable_content_sha256 ?? ""),
              "Result does not belong to the confirmed slot and run");
            proof = proofFromManifest(m);
            requireValue(proof, "Source execution evidence is not qualified");
          }
          requireValue(resultId && proof, "Save the measured recipe first");
          const schema = checkDefinition(body, SCHEMAS, resultId, proof);
          if (schema === SCHEMAS[1]) requireValue(created.has(SCHEMAS[0]), "Save recipe before review");
          if (schema === SCHEMAS[2]) requireValue(created.has(SCHEMAS[1]), "Save review before settings");
          created.add(schema);
        } else {
          // Navigation may attempt presentation and telemetry writes. No such
          // mutation is necessary for preparing the three scene definitions.
          return route.abort("blockedbyclient");
        }
        // Fence the current-route UI requests to the confirmed session epoch.
        const headers = {...await request.allHeaders(), "x-fullmag-session-scope":options.scope};
        return route.continue({headers});
      } catch (error) {
        blockedAt ??= localFrame(error);
        guardError = String(error.message ?? error);
        reportBlock();
        return route.abort("blockedbyclient");
      }
    });
    const checkGuard = () => requireValue(!guardError, guardError ?? "Request blocked");
    const waitForSchemas = async expected => {
      const end = Date.now() + timeout;
      while (Date.now() < end) {
        checkGuard();
        await owner();
        const ds = textureDefs(await definitions());
        if (expected.every(s => ds.some(d => d.definition_schema === s))) return ds;
        await new Promise(resolve => setTimeout(resolve, 750));
      }
      fail("Timed out waiting for scene definitions");
    };
    phase = "navigation";
    const response = await page.goto(options.origin, {waitUntil:"domcontentloaded", timeout});
    requireValue(response?.ok() && new URL(page.url()).pathname.startsWith("/workspace"), "Workspace did not open");
    const home = page.locator('.fm-home-overlay[data-state="home-overlay"]');
    // Select the isolated slot in this browser only. The server's default
    // session remains the baseline throughout.
    const slotTab = page.locator('[role="tab"][data-tab-kind="session"][data-session-id="' + options.sessionId + '"]');
    phase = "select-session";
    await slotTab.click();
    if (await home.isVisible()) await home.waitFor({state:"hidden", timeout});
    requireValue(await slotTab.getAttribute("aria-selected") === "true", "Target tab was not selected");
    await page.locator("#fm-main-content.fm-workspace-body").waitFor({state:"visible",timeout});
    phase = "open-studio";
    await page.getByRole("tab", {name:"Home",exact:true}).click();
    await home.waitFor({state:"visible",timeout});
    if (!await home.locator('[data-start-open-analyze-empty="true"]').isVisible()) {
      await home.locator('[data-command-id="start.analyze"]').first().click();
    }
    await home.locator('[data-start-open-analyze-empty="true"]').click();
    await home.waitFor({state:"hidden",timeout});
    await page.locator('[data-rail-item="analysis.magnetic-textures"]').click();
    await page.getByTestId("magnetic-textures-workspace").waitFor({state:"visible",timeout});
    await owner();
    phase = "select-source";
    await page.getByRole("button",{name:"Use current session",exact:true}).click();
    await page.getByLabel("Object ID",{exact:true}).fill(options.objectId);
    phase = "load-tracks";
    await page.getByRole("button",{name:"Load tracks",exact:true}).click();
    await Promise.race([blocked, page.waitForFunction(() => {
      const el = document.querySelector('[data-testid="magtex-measurement-summary"]');
      return Number(el?.dataset.trackCount ?? 0) > 0 && Boolean(el?.dataset.resultId);
    }, null, {timeout})]);
    checkGuard();
    phase = "save-recipe";
    await waitForSchemas([SCHEMAS[0]]);
    phase = "choose-track";
    const checks = page.locator('section[aria-label="Track and quantum number filter"] input[type="checkbox"]');
    requireValue(await checks.count() > 0, "No measured track selector");
    if (!await checks.first().isChecked()) await checks.first().check();
    for (let i = 1; i < await checks.count(); i++) if (await checks.nth(i).isChecked()) await checks.nth(i).uncheck();
    // The store retains the final selected track when it is toggled off.
    // Click it last so that the saved focused track is the retained one.
    await checks.first().click();
    requireValue(await checks.evaluateAll(xs => xs.filter(x => x.checked).length) === 1, "Could not select one track");
    phase = "save-selection";
    await page.getByRole("button",{name:"Save track selection",exact:true}).click();
    await waitForSchemas([SCHEMAS[0],SCHEMAS[1]]);
    phase = "save-workspace";
    await page.getByRole("button",{name:"Save workspace settings",exact:true}).click();
    phase = "confirm-definitions";
    const ds = await waitForSchemas(SCHEMAS);
    checkGuard();
    requireValue(jobIssued && created.size === 3 && ds.length === 3, "Unexpected number of writes");
    await owner();
    const final = await definitions();
    requireValue(final.scene_revision === initialRevision + 3 && textureDefs(final).length === 3,
      "Scene revision did not advance as expected");
    const bySchema = Object.fromEntries(ds.map(d=>[d.definition_schema,sha(d.definition_id)]));
    requireValue(SCHEMAS.every(s=>HEX.test(bySchema[s] ?? "")), "Definition evidence is incomplete");
    return {schema:RESULT_SCHEMA,state:"passed",scenario:"magnetic-review-prepare",
      public_url:options.origin,probe_url:"http://frontend:8080",config_sha256:sha(raw),
      session_sha256:sha(options.sessionId),baseline_sha256:sha(options.baselineId),
      run_sha256:sha(options.runId),object_sha256:sha(options.objectId),scope_sha256:sha(options.scope),
      job_sha256:sha(jobId),result_sha256:sha(resultId),source_sha256:proof.sha256,
      definition_sha256:bySchema,initial_scene_revision:initialRevision,final_scene_revision:final.scene_revision,
      track_count:1,job_cache_hit:false,run_unchanged:true,default_session_unchanged:true,
      playwright_version:playwrightVersion,
      browser_gpu_mode:"swiftshader-webgl-requested"};
  } finally {
    clearTimeout(watchdog);
    await browser?.close().catch(() => {});
    await proxy.close();
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main().then(result => console.log(JSON.stringify(result))).catch(error => {
    // Browser errors may contain scoped URLs or operator-provided identifiers.
    console.error(`Magnetic review failed during ${phase} (line ${localFrame(error)}, guard ${blockedAt ?? "none"}). Inspect the retained slot before retrying.`);
    process.exitCode = 1;
  });
}
