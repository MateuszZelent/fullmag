import { isMicroLabDeviceRead, NO_MICROLAB_ACCOUNT } from "./lib/microlab-device-fixture.mjs";
import { createSessionErrorHistoryFixture } from "./lib/session-error-history-fixture.mjs";
import { mkdir, writeFile } from "node:fs/promises";
import { PerspectiveCamera, Vector3 } from "three";
import { resolve } from "node:path";
import { startBrowserQaLoopbackProxy } from "./lib/browser-qa-loopback-proxy.mjs";
import { installInspectorCommitTrace } from "./lib/inspector-commit-trace.mjs";
import { verifyPendingMeshHistory, verifyReadOnlyNavigation } from "./lib/workspace-navigation-browser.mjs";

import {
  countInspectorActionRequests,
  createInspectorRequestBudgetState,
  inspectorVisualizationMutationTarget,
  isInspectorCameraPersistencePatch,
  recordInspectorRequestBudget,
  resetInspectorDocumentBudget,
} from "./lib/inspector-request-budget.mjs";

const workspaceUrl = process.env.CONTROL_ROOM_URL ?? "http://localhost:3100/workspace";
const outputDir = resolve(
  process.cwd(),
  process.env.CONTROL_ROOM_INSPECTOR_REPORT_DIR ?? ".fullmag/reports/inspector-2-browser",
);
const INSPECTOR_REQUEST_QUIET_MS = 500;
const INSPECTOR_REQUEST_TIMEOUT_MS = 5_000;
// Per-path request budget of one page lifecycle: counts restart at every
// load so the budget detects request storms, not the number of loads in a run.
const INSPECTOR_MAX_REQUESTS_PER_PATH = 8;
const INSPECTOR_SCENE_TRACE_LIMIT = 20;
const INSPECTOR_MODAL_FIELD_ID = "analysis:eigen:sample-0001:mode-0002";
const INSPECTOR_MODAL_FIELD_ARRAY_PATH =
  "eigen/mode_fields.zarr/sample_0001/mode_0002/vector_xyz_complex";
const INSPECTOR_MODAL_TOPOLOGY_COORDINATE_SCALE_M = 100e-9;
const INSPECTOR_MODAL_FIELD_PAYLOAD_PATH =
  `${INSPECTOR_MODAL_FIELD_ARRAY_PATH}/0.0.0`;
const INSPECTOR_DRIVEN_RESPONSE_FIELD_ID =
  "analysis:frequency-response:frequency-0007";
const INSPECTOR_DRIVEN_RESPONSE_POINT_INDEX = 7;
const INSPECTOR_RESPONSE_CANCEL_REQUESTED_PATH =
  "/v2/sessions/current/analysis/frequency-domain/response/cancel-requested.v1";
const INSPECTOR_RESPONSE_CANCEL_REQUESTED_NOT_FOUND_MESSAGE =
  "frequency-domain response cancel-requested progress artifact is missing";
const INSPECTOR_RESPONSE_CANCEL_REQUESTED_NOT_FOUND_BODY = Object.freeze({
  capability_reason: null,
  code: "not_found",
  diagnostics: null,
  error: INSPECTOR_RESPONSE_CANCEL_REQUESTED_NOT_FOUND_MESSAGE,
  message: INSPECTOR_RESPONSE_CANCEL_REQUESTED_NOT_FOUND_MESSAGE,
  request_id: null,
  revision_context: null,
});
const INSPECTOR_BROWSER_RESOURCE_404_ERROR =
  "Failed to load resource: the server responded with a status of 404 (Not Found)";
const INSPECTOR_DRIVEN_RESPONSE_ARTIFACT_OWNER = {
  artifact_set_id: "inspector-driven-response-artifact-set-run-7",
  mesh_generation_id: "1",
  run_id: "inspector-run",
  session_id: "inspector-routing-smoke",
  stage_id: "frequency-response",
};
const INSPECTOR_MODAL_DOMAIN_GENERATION_ID = "1";
const INSPECTOR_MODAL_MESH_TOPOLOGY_REVISION = 7;
const INSPECTOR_MODAL_TOPOLOGY_HASH = "0123456789abcdef".repeat(4);
const INSPECTOR_MODAL_TOPOLOGY_HEADER_HASH =
  `sha256:${INSPECTOR_MODAL_TOPOLOGY_HASH}`;
const INSPECTOR_FEM_DOMAIN_BOUNDS_MIN = [-500e-9, -500e-9, -500e-9];
const INSPECTOR_FEM_DOMAIN_BOUNDS_MAX = [500e-9, 500e-9, 500e-9];
const INSPECTOR_FILM_BOUNDS_MIN = [-100e-9, -40e-9, -2.5e-9];
const INSPECTOR_FILM_BOUNDS_MAX = [100e-9, 40e-9, 2.5e-9];
// Keep the semantic orphan part in the same FEM domain, one authored-film
// extent away from the Film object, without introducing a normalized mesh
// coordinate system into the SI fixture.
const INSPECTOR_ORPHAN_BOUNDS_MIN = [100e-9, 40e-9, 2.5e-9];
const INSPECTOR_ORPHAN_BOUNDS_MAX = [300e-9, 120e-9, 7.5e-9];
const INSPECTOR_REQUEST_LIMITS = new Map([
  [
    "GET /v2/sessions/current/model/regions",
    10,
  ],
  [
    "GET /v2/sessions/current/analysis/frequency-domain/response/progress.v1",
    10,
  ],
  [
    "POST /v2/sessions/current/model/transactions",
    1,
  ],
  [
    "POST /v2/sessions/current/model/syncs",
    1,
  ],
  [
    "POST /v2/sessions/current/simulation/commands",
    1,
  ],
  [
    "PATCH /v2/sessions/current/visualization/state",
    32,
  ],
  [
    "POST /v2/sessions/current/visualization/client-acks",
    32,
  ],
  [
    "GET /v2/platform/dsl-schema",
    16,
  ],
  [
    "GET /v2/sessions/current/model/script",
    16,
  ],
  [
    "POST /v2/sessions/current/model/script/analyze",
    32,
  ],
  [
    "POST /v2/sessions/current/model/script/patch",
    32,
  ],
]);
const INSPECTOR_MODAL_BRANCH_OWNER = {
  generation_id: `sha256:${"e".repeat(64)}`,
  generation_status: "member_verified_owner_bound",
  artifact_set_id: "inspector-modal-artifact-set-run-b",
  content_digest: "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  mesh_generation_id: INSPECTOR_MODAL_DOMAIN_GENERATION_ID,
  revision: "inspector-modal-branches-run-b-rev-4",
  run_id: "inspector-run",
  session_id: "inspector-routing-smoke",
  stage_id: "eigen-dispersion",
};
const INSPECTOR_MODAL_RESULT_OWNER = {
  generation_id: INSPECTOR_MODAL_BRANCH_OWNER.generation_id,
  generation_status: INSPECTOR_MODAL_BRANCH_OWNER.generation_status,
  artifact_set_id: INSPECTOR_MODAL_BRANCH_OWNER.artifact_set_id,
  content_digest: "sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
  mesh_generation_id: INSPECTOR_MODAL_DOMAIN_GENERATION_ID,
  revision: "inspector-modal-result-manifest-run-b-rev-2",
  run_id: INSPECTOR_MODAL_BRANCH_OWNER.run_id,
  session_id: INSPECTOR_MODAL_BRANCH_OWNER.session_id,
  stage_id: INSPECTOR_MODAL_BRANCH_OWNER.stage_id,
};
const INSPECTOR_MODAL_DISPERSION_OWNER_A = {
  generation_id: `sha256:${"f".repeat(64)}`,
  generation_status: "member_verified_owner_bound",
  artifact_set_id: "inspector-modal-artifact-set-run-a",
  content_digest: "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  mesh_generation_id: INSPECTOR_MODAL_DOMAIN_GENERATION_ID,
  revision: "inspector-modal-dispersion-run-a-rev-8",
  run_id: "inspector-run-a",
  session_id: "inspector-routing-smoke",
  stage_id: "eigen-dispersion",
};
const INSPECTOR_MODAL_DISPERSION_OWNER_B = {
  generation_id: INSPECTOR_MODAL_BRANCH_OWNER.generation_id,
  generation_status: INSPECTOR_MODAL_BRANCH_OWNER.generation_status,
  artifact_set_id: "inspector-modal-artifact-set-run-b",
  content_digest: "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  mesh_generation_id: INSPECTOR_MODAL_DOMAIN_GENERATION_ID,
  revision: "inspector-modal-dispersion-run-b-rev-11",
  run_id: "inspector-run",
  session_id: "inspector-routing-smoke",
  stage_id: "eigen-dispersion",
};
const fixture = createInspectorFixture();

async function loadPlaywright() {
  try {
    return await import("playwright");
  } catch {
    try {
      return await import("@playwright/test");
    } catch {
      return null;
    }
  }
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

async function writeResizeDomSnapshot(page, outputDir, label) {
  const snapshot = await page.evaluate(() => {
    const describe = (element) => {
      const rect = element.getBoundingClientRect();
      return {
        ariaDisabled: element.getAttribute("aria-disabled"),
        ariaLabel: element.getAttribute("aria-label"),
        dataPanel: element.getAttribute("data-panel"),
        dataSeparator: element.getAttribute("data-separator"),
        dataTestId: element.getAttribute("data-testid"),
        id: element.id,
        role: element.getAttribute("role"),
        rect: { height: rect.height, width: rect.width, x: rect.x, y: rect.y },
      };
    };
    return {
      inspectorPanel: (() => {
        const element = document.querySelector('[data-testid="panel-right"]');
        return element ? describe(element) : null;
      })(),
      roleSeparators: Array.from(document.querySelectorAll('[role="separator"]'), describe),
      dataSeparators: Array.from(document.querySelectorAll('[data-separator]'), describe),
      groups: Array.from(document.querySelectorAll('[data-group]'), (group) => ({
        childNodes: Array.from(group.children, (child) => ({
          dataPanel: child.getAttribute("data-panel"),
          dataSeparator: child.getAttribute("data-separator"),
          dataTestId: child.getAttribute("data-testid"),
          id: child.id,
          role: child.getAttribute("role"),
        })),
        dataTestId: group.getAttribute("data-testid"),
        id: group.id,
      })),
    };
  });
  console.log(`[inspector-resize:${label}] ${JSON.stringify(snapshot)}`);
  await writeFile(
    resolve(outputDir, `inspector-resize-${label}.json`),
    JSON.stringify(snapshot, null, 2),
  );
}

function isExactOptionalResponseAbsence(response) {
  const body = response.body;
  if (
    response.method !== "GET" ||
    response.path !== INSPECTOR_RESPONSE_CANCEL_REQUESTED_PATH ||
    response.search !== "" ||
    response.status !== 404 ||
    response.bodyError !== null ||
    !body ||
    typeof body !== "object" ||
    Array.isArray(body)
  ) {
    return false;
  }

  const actualKeys = Object.keys(body).sort();
  const expectedKeys = Object.keys(
    INSPECTOR_RESPONSE_CANCEL_REQUESTED_NOT_FOUND_BODY,
  ).sort();
  return (
    actualKeys.length === expectedKeys.length &&
    actualKeys.every(
      (key, index) =>
        key === expectedKeys[index] &&
        body[key] === INSPECTOR_RESPONSE_CANCEL_REQUESTED_NOT_FOUND_BODY[key],
    )
  );
}

async function classifyInspectorBrowserErrors() {
  await Promise.all(notFoundResponseEvidenceTasks);
  const optional404Responses = notFoundResponseEvidence.filter(
    isExactOptionalResponseAbsence,
  );
  const unexpected404Responses = notFoundResponseEvidence.filter(
    (response) => !isExactOptionalResponseAbsence(response),
  );
  const optional404ConsoleErrors = consoleErrorEvents.filter(
    (event) =>
      event.source === "console" &&
      event.text === INSPECTOR_BROWSER_RESOURCE_404_ERROR,
  );
  const expectedConflictErrors = consoleErrorEvents.filter(
    (event) =>
      event.source === "console" &&
      event.text.includes("the server responded with a status of 409 (Conflict)"),
  );
  const unexpectedBrowserErrors = consoleErrorEvents
    .filter((event) => {
      if (event.source === "pageerror") return true;
      if (event.text === INSPECTOR_BROWSER_RESOURCE_404_ERROR) return false;
      if (event.text.includes("the server responded with a status of 409 (Conflict)")) {
        return false;
      }
      return true;
    })
    .map((event) => event.text);

  return {
    expectedConflictErrors: expectedConflictErrors.map((event) => event.text),
    optional404ConsoleErrors: optional404ConsoleErrors.map((event) => event.text),
    optional404Responses,
    unexpected404Responses,
    unexpectedBrowserErrors,
  };
}

function optionalResponseAbsenceSummary(classification) {
  return {
    matchedConsoleErrorCount: classification.optional404ConsoleErrors.length,
    responses: classification.optional404Responses.map((response) => ({
      bodyKeys: Object.keys(response.body).sort(),
      code: response.body.code,
      message: response.body.message,
      method: response.method,
      path: response.path,
      status: response.status,
    })),
  };
}

const playwright = await loadPlaywright();
if (!playwright?.chromium) {
  console.error("Inspector smoke requires Playwright or @playwright/test.");
  process.exit(2);
}

await mkdir(outputDir, { recursive: true });
const loopbackProxy = process.env.CONTROL_ROOM_UPSTREAM_URL
  ? await startBrowserQaLoopbackProxy(
      new URL(workspaceUrl).origin,
      process.env.CONTROL_ROOM_UPSTREAM_URL,
    )
  : null;
const browser = await playwright.chromium.launch({
  headless: true,
  ...(process.env.CONTROL_ROOM_BROWSER_GPU_MODE === "swiftshader-webgl-requested"
    ? {
        args: [
          "--disable-dev-shm-usage",
          "--enable-unsafe-swiftshader",
          "--ignore-gpu-blocklist",
          "--no-sandbox",
          "--use-angle=swiftshader-webgl",
        ],
      }
    : {}),
  ...(process.env.CONTROL_ROOM_INSPECTOR_BROWSER_CHANNEL
    ? { channel: process.env.CONTROL_ROOM_INSPECTOR_BROWSER_CHANNEL }
    : {}),
});
const preparationRecovery = process.env.CONTROL_ROOM_INSPECTOR_STAGE_RECOVERY === "preparation";
const page = await browser.newPage({
  viewport: { width: 1600, height: 900 },
  ...(preparationRecovery && { serviceWorkers: "block" }),
});
if (process.env.CONTROL_ROOM_INSPECTOR_COMMIT_TRACE === "1") {
  await installInspectorCommitTrace(page);
}
const consoleErrors = [];
const consoleErrorEvents = [];
const notFoundResponses = [];
const notFoundResponseEvidence = [];
const notFoundResponseEvidenceTasks = [];
const optionalResponseAbsenceProof = [];
const previewRequests = [];

page.on("console", (message) => {
  if (message.type() === "error") {
    const text = message.text();
    consoleErrors.push(text);
    consoleErrorEvents.push({ source: "console", text });
  }
});
page.on("pageerror", (error) => {
  const text = error.stack ?? error.message;
  consoleErrors.push(text);
  consoleErrorEvents.push({ source: "pageerror", text });
});
page.on("response", (response) => {
  if (response.status() === 404) {
    const request = response.request();
    const url = new URL(response.url());
    notFoundResponses.push(`${request.method()} ${response.url()}`);
    const evidence = {
      body: null,
      bodyError: null,
      method: request.method(),
      path: url.pathname,
      search: url.search,
      status: response.status(),
    };
    notFoundResponseEvidence.push(evidence);
    notFoundResponseEvidenceTasks.push(
      response
        .json()
        .then((body) => {
          evidence.body = body;
        })
        .catch((error) => {
          evidence.bodyError = String(error?.stack ?? error);
        }),
    );
  }
});
page.on("request", (request) => {
  const url = request.url();
  if (/inspector.*(?:thumbnail|screenshot|snapshot)|(?:thumbnail|screenshot).*inspector/i.test(url)) {
    previewRequests.push(url);
  }
});

await page.addInitScript((baseUrl) => {
  window.__FULLMAG_REACT_PROFILER__ = true;
  window.__FULLMAG_CONFIG__ = {
    ...(window.__FULLMAG_CONFIG__ ?? {}),
    allowMissingSessionSmoke: true,
    controlRoomApiBase: baseUrl,
    disableRealtime:
      new URL(window.location.href).searchParams.get("inspectorRealtimeFixture") !== "1",
    enableDiagnosticRecorder: true,
  };
}, new URL(workspaceUrl).origin);
await page.addInitScript(() => {
  const wavevectorUniforms = [];
  const uniformNames = new WeakMap();
  window.__FULLMAG_INSPECTOR_WAVEVECTOR_UNIFORMS__ = wavevectorUniforms;
  const capture = (location, values, sourceOffset = 0, sourceLength = undefined) => {
    if (!location || uniformNames.get(location) !== "fmWavevectorKf") return;
    const source = Array.from(values);
    const end = sourceLength === undefined ? undefined : sourceOffset + sourceLength;
    wavevectorUniforms.push(source.slice(sourceOffset, end));
    if (wavevectorUniforms.length > 1024) wavevectorUniforms.shift();
  };
  const prototypes = new Set([
    globalThis.WebGLRenderingContext?.prototype,
    globalThis.WebGL2RenderingContext?.prototype,
  ]);
  for (const prototype of prototypes) {
    if (!prototype) continue;
    const getUniformLocation = prototype.getUniformLocation;
    if (typeof getUniformLocation === "function" &&
        Object.prototype.hasOwnProperty.call(prototype, "getUniformLocation")) {
      prototype.getUniformLocation = function (...args) {
        const location = Reflect.apply(getUniformLocation, this, args);
        const name = args[1];
        if (location && (name === "fmWavevectorKf" || name === "fmWavevectorKf[0]")) {
          uniformNames.set(location, "fmWavevectorKf");
        }
        return location;
      };
    }
    const uniform3fv = prototype.uniform3fv;
    if (typeof uniform3fv === "function" &&
        Object.prototype.hasOwnProperty.call(prototype, "uniform3fv")) {
      prototype.uniform3fv = function (...args) {
        capture(args[0], args[1], args[2] ?? 0, args[3]);
        return Reflect.apply(uniform3fv, this, args);
      };
    }
    const uniform3f = prototype.uniform3f;
    if (typeof uniform3f === "function" &&
        Object.prototype.hasOwnProperty.call(prototype, "uniform3f")) {
      prototype.uniform3f = function (...args) {
        capture(args[0], args.slice(1, 4));
        return Reflect.apply(uniform3f, this, args);
      };
    }
  }
});
await page.context().grantPermissions(["clipboard-read", "clipboard-write"], {
  origin: new URL(workspaceUrl).origin,
});
await installInspectorFixtureApi(page, fixture);

if (preparationRecovery || process.env.CONTROL_ROOM_INSPECTOR_STAGE_RECOVERY === "1") {
  try {
    const { qualifyStageRecovery } = await import("./lib/stage-recovery-browser.mjs");
    await qualifyStageRecovery({
      preparationRecovery,
      page,
      workspaceUrl,
      outputDir,
      sessionStatus: inspectorSessionStatus(fixture),
      normalizePath: normalizeInspectorFixtureSessionPath,
      fulfillJson,
    });
  } finally {
    await browser.close();
  }
  process.exit(0);
}

if (process.env.CONTROL_ROOM_INSPECTOR_FDM_BUILD_GRID === "1") {
  try {
    const { qualifyFdmBuildGrid } = await import("./lib/fdm-build-grid-browser.mjs");
    await qualifyFdmBuildGrid({
      consoleErrors,
      fixture,
      notFoundResponses,
      outputDir,
      page,
      workspaceUrl,
    });
  } finally {
    await browser.close();
  }
  process.exit(0);
}

if (process.env.CONTROL_ROOM_INSPECTOR_MESH_ONLY === "1") {
  try {
    resetInspectorDocumentBudget(fixture.requestBudget, "mesh-policy-workspace");
    const { qualifyMeshPolicyEditing } = await import("./lib/mesh-policy-browser.mjs");
    await qualifyMeshPolicyEditing({ page, fixture, outputDir, workspaceUrl, fulfillJson, fulfillTopology });
  } finally {
    await browser.close();
  }
  process.exit(0);
}

try {
  await gotoInspectorDocument(page, fixture, workspaceUrl, {
    waitUntil: "domcontentloaded",
    timeout: 60_000,
  }, "initial-workspace");
  // Inactive Inspector tabs retain their drafts in hidden, inert panels.
  const inspector = page.locator(".fm-inspector:visible");
  try {
    await inspector.waitFor({ state: "visible", timeout: 30_000 });
  } catch (error) {
    const bodyText = await page.locator("body").textContent();
    throw new Error(
      `Inspector did not mount. Fixture requests: ${JSON.stringify(fixture.requests.slice(-40))}. Browser errors: ${JSON.stringify(consoleErrors)}. Body text: ${JSON.stringify(bodyText?.slice(0, 3000))}. ${error}`,
    );
  }
  if (fixture.materialBoundaryAuditEnabled) {
    const requestStart = fixture.requests.length;
    const visualizationMutationStart = fixture.visualizationMutationBodies.length;
    try {
      await requireFemStatusBar(page);

      // Qualify Object/Airbox against the fresh visualization topology before
      // the region metadata PATCH advances the fixture scene revision.
      const visualizationObservations = await qualifyVisualizationMutationStability(page, inspector, fixture);
      const regionProof = await qualifyRegionMaterialMetadataStability(page, inspector, fixture);
      await waitForInspectorRequestQuiet(page, fixture);
      const browserErrors = await classifyInspectorBrowserErrors();
      assert(fixture.requestBudgetViolation === null,
        `Material-boundary Inspector request budget exceeded: ${JSON.stringify(inspectorRequestBudgetDiagnostics(fixture))}`);
      assert(fixture.unknownGetPaths.length === 0,
        `Material-boundary fixture received unknown GET resources: ${JSON.stringify(fixture.unknownGetPaths)}`);
      assert(fixture.unknownMutationPaths.length === 0,
        `Material-boundary fixture received unknown mutations: ${JSON.stringify(fixture.unknownMutationPaths)}`);
      assert(previewRequests.length === 0,
        `Material-boundary Inspector requested preview media: ${previewRequests.join(", ")}`);
      assert(browserErrors.unexpected404Responses.length === 0 &&
          browserErrors.optional404ConsoleErrors.length === browserErrors.optional404Responses.length,
        `Material-boundary fixture had unexpected 404 evidence: ${JSON.stringify(browserErrors)}`);
      assert(browserErrors.unexpectedBrowserErrors.length === 0,
        `Material-boundary browser errors: ${browserErrors.unexpectedBrowserErrors.join("\n")}`);
      assert(browserErrors.expectedConflictErrors.length <= 1,
        `Material-boundary browser had repeated expected conflict responses: ${JSON.stringify(browserErrors.expectedConflictErrors)}`);
      const scopedRequests = fixture.requests.slice(requestStart);
      const countRequest = (entry) => scopedRequests.filter((request) => request === entry).length;
      const visualizationPatchCount = countRequest("PATCH /v2/sessions/current/visualization/state");
      const objectVisualization = visualizationObservations.find(({ target }) => target === "Object");
      const airboxVisualization = visualizationObservations.find(({ target }) => target === "Airbox");
      const targetedVisualizationPatchCount = visualizationObservations.reduce(
        (total, observation) => total + observation.patchCount,
        0,
      );
      assert(
        objectVisualization && airboxVisualization &&
          objectVisualization.patchCount > 0 &&
          objectVisualization.patchCount <= objectVisualization.interactions &&
          airboxVisualization.patchCount > 0 &&
          airboxVisualization.patchCount <= airboxVisualization.interactions &&
          targetedVisualizationPatchCount <= 20 && visualizationPatchCount <= 20,
        `Object/Airbox visualization request budget or target coverage failed: ${JSON.stringify({
          object: objectVisualization ?? null,
          airbox: airboxVisualization ?? null,
          targetedVisualizationPatchCount,
          scopedVisualizationPatchCount: visualizationPatchCount,
          unattributedPatchKeys: fixture.visualizationMutationBodies
            .slice(visualizationMutationStart)
            .filter((patch) => inspectorVisualizationMutationTarget(patch) === null)
            .map((patch) => Object.keys(patch)),
        })}`,
      );
      const proof = {
        schema: "material_boundaries_inspector_browser_proof.v1",
        qualification: "fixture_only_playwright_browser",
        live_api_verified: false,
        science_verified: false,
        gpu_verified: false,
        production_verified: false,
        region: regionProof,
        visualization_stability: {
          targets: visualizationObservations,
          targeted_visualization_patch_count: targetedVisualizationPatchCount,
          scoped_visualization_patch_count: visualizationPatchCount,
        },
        scoped_request_count: scopedRequests.length,
        scoped_requests: scopedRequests,
        request_budget_violation: fixture.requestBudgetViolation,
        unknown_get_paths: fixture.unknownGetPaths,
        unknown_mutation_paths: fixture.unknownMutationPaths,
        preview_request_count: previewRequests.length,
        browser_errors: browserErrors,
      };
      await writeFile(resolve(outputDir, "material-boundaries-inspector-browser-proof.json"),
        JSON.stringify(proof, null, 2) + "\n", "utf8");
      console.log(JSON.stringify(proof, null, 2));
    } finally {
      await browser.close();
    }
    process.exit(0);
  }
  const screenshotFiles = [];
  const simulationMethod = await requireFemStatusBar(page);
  const methodScreenshot = "simulation-method-status-bar.png";
  await page.locator(".fm-status-bar").screenshot({ path: resolve(outputDir, methodScreenshot) });
  screenshotFiles.push(methodScreenshot);
  await writeFile(resolve(outputDir, "simulation-method-status-bar-proof.json"), JSON.stringify({
    schema: "fullmag_simulation_method_browser_proof_v1",
    ...simulationMethod,
    qualification: "production_status_bar_with_mock_api_legacy_fem_status",
    real_backend_verified: false,
  }, null, 2));
  await qualifyFirstRunGuideRouting(page, inspector, screenshotFiles, fixture);
  await qualifyExplorerKeyboardNavigation(page);
  await qualifyInspectorRoutingMatrix(page, inspector, screenshotFiles, fixture);
  const resonanceLeafRoutingProof = await qualifyInspectorResonanceLeafRouting(
    browser,
    workspaceUrl,
    outputDir,
  );
  screenshotFiles.push(...resonanceLeafRoutingProof.screenshots);
  await qualifyMagneticTextureMutationStability(page, inspector, fixture);
  const objectMoveProof = await qualifyObjectMoveGestureAndSharedApply(
    page,
    inspector,
    fixture,
    screenshotFiles,
  );

  await ensureModelNodeVisible(page, "model:object:film:visualization");
  const visualizationNode = page.locator(
    '[data-node-id="model:object:film:visualization"]',
  ).first();
  assert(await visualizationNode.count(), "Visualization Explorer node is required for the Inspector smoke.");
  await visualizationNode.click();
  await page.waitForTimeout(500);

  const expectedTabs = [];
  const tabLabels = await inspector.locator('[role="tab"]').allTextContents();
  assert(
    JSON.stringify(tabLabels) === JSON.stringify(expectedTabs),
    `Unexpected Visualization tabs: ${JSON.stringify(tabLabels)}`,
  );

  const overview = inspector.locator(
    '[data-slot="object-visualization-overview"]',
  );
  assert(
    (await overview.count()) === 1,
    "Visualization Inspector must expose exactly one reference Overview.",
  );
  assert(
    (await overview
      .locator('[data-slot="inspector-group"]')
      .filter({ has: page.getByRole("heading", { name: "Display", exact: true }) })
      .count()) === 1,
    "Visualization Overview must expose exactly one Display group.",
  );
  assert(
    (await overview.locator(".fm-inspector-section").count()) === 0,
    "Visualization Inspector contains obsolete compatibility sections.",
  );
  assert(
    (await inspector.locator("img, canvas").count()) === 0,
    "Inspector rendered preview media.",
  );

  const geometry = await overview.evaluate((element) => {
    const frame = element.querySelector('[data-slot="inspector-overview-frame"]') ?? element;
    const labels = Array.from(
      element.querySelectorAll('[data-slot="inspector-property-label"]'),
    );
    const controls = Array.from(
      element.querySelectorAll(
        '.fm-visualization-toggle, [data-slot="segmented-control-item"], select',
      ),
    ).filter((control) => control.getBoundingClientRect().height > 0);
    const groups = Array.from(
      element.querySelectorAll('[data-slot="inspector-group"]'),
    );
    const segmented = element.querySelector('[data-slot="segmented-control"]');
    const segmentedItems = Array.from(
      element.querySelectorAll('[data-slot="segmented-control-item"]'),
    );
    const overviewRect = frame.getBoundingClientRect();
    const segmentedRect = segmented?.getBoundingClientRect();
    return {
      groupShadows: groups.map((group) => getComputedStyle(group).boxShadow),
      groupSpacing: Number.parseFloat(getComputedStyle(frame).rowGap),
      labelSizes: labels.map((label) => Number.parseFloat(getComputedStyle(label).fontSize)),
      controlHeights: controls.map((control) => ({
        className: control.className,
        element: control.tagName.toLowerCase(),
        height: control.getBoundingClientRect().height,
        slot: control.getAttribute("data-slot"),
      })),
      minControlHeight: Math.min(
        ...controls.map((control) => control.getBoundingClientRect().height),
      ),
      segmentedFits:
        !segmentedRect || segmentedRect.right <= overviewRect.right + 0.5,
      segmentedLabelsTruncate: segmentedItems.length > 0 && segmentedItems.every((item) => {
        const style = getComputedStyle(item);
        return ["hidden", "clip"].includes(style.overflowX) &&
          style.textOverflow === "ellipsis" && style.whiteSpace === "nowrap";
      }),
      segmentedItemsFit: segmentedItems.every(
        (item) =>
          item.scrollWidth <= item.clientWidth &&
          item.scrollHeight <= item.clientHeight,
      ),
    };
  });
  assert(
    geometry.labelSizes.length > 0 && geometry.labelSizes.every((size) => size >= 10.5),
    `Inspector field labels are too small: ${JSON.stringify(geometry.labelSizes)}`,
  );
  assert(
    geometry.minControlHeight >= 26,
    `Inspector control height is below 26px: ${JSON.stringify(geometry.controlHeights)}.`,
  );
  assert(
    geometry.groupSpacing >= 10,
    `Inspector group spacing is below 10px: ${geometry.groupSpacing}px.`,
  );
  assert(
    geometry.groupShadows.every((shadow) => shadow === "none"),
    `Ordinary Inspector groups must not have shadows: ${JSON.stringify(geometry.groupShadows)}`,
  );
  assert(geometry.segmentedLabelsTruncate, "Display mode labels must use a single line with ellipsis when clipped.");
  assert(geometry.segmentedFits, "Render Mode segmented control is clipped.");
  assert(
    geometry.segmentedItemsFit,
    "Display mode label overflows its segmented-control item.",
  );

  const panel = page.locator('[data-panel-frame="panel-right"]');
  const resizeHandle = page.getByRole("separator", { name: /Inspector/ }).last();
  await writeResizeDomSnapshot(page, outputDir, "before-hide");
  const visibleToggle = overview.getByRole("button", {
    name: "Toggle target visibility",
    exact: true,
  });
  const resetButton = panel.getByRole("button", { name: "Reset display", exact: true });
  const initialVisible = (await visibleToggle.getAttribute("aria-pressed")) === "true";
  if (!initialVisible) {
    await visibleToggle.click();
    await page.waitForTimeout(150);
  }
  const viewportBeforePanelToggle = await page
    .locator('[data-slot-id="viewport-main"]')
    .boundingBox();
  const hideInspectorButton = page.getByRole("button", {
    name: "Hide Inspector",
    exact: true,
  });
  assert(
    await hideInspectorButton.count() === 1,
    "Inspector must expose exactly one Hide Inspector button.",
  );
  await hideInspectorButton.click();
  await page.waitForTimeout(150);
  assert(
    !(await panel.isVisible()),
    "Hide Inspector did not remove the right panel from the workspace.",
  );
  await writeResizeDomSnapshot(page, outputDir, "after-hide");
  const viewportAfterPanelHide = await page
    .locator('[data-slot-id="viewport-main"]')
    .boundingBox();
  assert(
    viewportBeforePanelToggle &&
      viewportAfterPanelHide &&
      viewportAfterPanelHide.width >= viewportBeforePanelToggle.width,
    "Hiding Inspector did not preserve or expand the viewport.",
  );
  // The object-move reload retains Geometry. Panel belongs to Workspace.
  await page.locator("#fm-ribbon-tab-home").click();
  await page.locator('#fm-ribbon-tab-home[aria-selected="true"]').waitFor({ state: "visible" });
  const panelAction = page.locator('[data-action-id="ws-panel"]').first();
  assert(await panelAction.count() === 1, "Ribbon Panel action is unavailable.");
  await panelAction.click();
  const inspectorMenuItem = page.getByRole("menuitemcheckbox", {
    name: "Inspector",
    exact: true,
  });
  assert(
    await inspectorMenuItem.count() === 1 &&
      (await inspectorMenuItem.getAttribute("aria-checked")) === "false",
    "Ribbon Panel menu did not report Inspector as hidden.",
  );
  await inspectorMenuItem.click();
  assert(
    (await inspectorMenuItem.getAttribute("aria-checked")) === "true",
    "Ribbon Panel menu did not report Inspector as restored.",
  );
  await page.keyboard.press("Escape");
  await page.getByRole("menu").waitFor({ state: "hidden" });
  await page.waitForTimeout(150);
  assert(await panel.isVisible(), "Ribbon Panel menu did not restore Inspector.");
  await writeResizeDomSnapshot(page, outputDir, "after-restore");
  assert(
    (await page.getByRole("dialog", { name: "Airbox visualization diagnostic" }).count()) === 0,
    "Visible must not open the removed Airbox diagnostic dialog.",
  );
  const widthThemeObservations = [];
  for (const width of [280, 320, 440]) {
    const handleBox = await resizeHandle.boundingBox();
    const panelBox = await panel.boundingBox();
    assert(handleBox && panelBox, "Inspector resize geometry is unavailable.");
    const targetHandleCenter = panelBox.x + panelBox.width - width - handleBox.width / 2;
    await page.mouse.move(handleBox.x + handleBox.width / 2, handleBox.y + handleBox.height / 2);
    await page.mouse.down();
    await page.mouse.move(targetHandleCenter, handleBox.y + handleBox.height / 2, { steps: 8 });
    await page.mouse.up();
    await page.waitForTimeout(150);
    const resized = await panel.boundingBox();
    assert(resized, `Inspector geometry missing after resizing to ${width}px.`);
    assert(
      Math.abs(resized.width - width) <= 3,
      `Inspector width ${resized.width}px does not match ${width}px.`,
    );
    assert(
      await inspector.evaluate((element) => element.scrollWidth <= element.clientWidth),
      `Inspector overflows horizontally at ${width}px.`,
    );
    for (const theme of ["light", "dark"]) {
      await page.evaluate((nextTheme) => {
        document.documentElement.dataset.theme = nextTheme;
      }, theme);
      await page.waitForTimeout(100);
      const visibleText = await inspector.innerText();
      assert(
        !/\b(unknown|unavailable)\b/i.test(visibleText),
        `Inspector exposed forbidden fallback text at ${width}px (${theme}): ${visibleText.slice(0, 240)}`,
      );
      const commitBarGeometry = await assertDockedCommitBarNonOcclusion(
        inspector,
        `visualization-${theme}-${width}px`,
      );
      const webglAtWidth = await assertHealthyViewportCanvas(
        page,
        `visualization-${theme}-${width}px`,
      );
      widthThemeObservations.push({
        commitBarNonOccluding: commitBarGeometry.nonOccluding,
        noForbiddenFallbackText: true,
        noHorizontalOverflow: true,
        panelWidthPx: Number(resized.width.toFixed(1)),
        surface: "object-visualization",
        targetWidthPx: width,
        theme,
        webgl: webglAtWidth,
      });
      const fileName = `visualization-overview-${theme}-${width}.png`;
      await panel.screenshot({ path: resolve(outputDir, fileName) });
      screenshotFiles.push(fileName);
    }
  }

  const containerBreakpointMatrix = await qualifyCanonicalContainerBreakpointMatrix(
    page,
    inspector,
    panel,
    resizeHandle,
    screenshotFiles,
  );
  widthThemeObservations.push(...containerBreakpointMatrix);

  await selectInspectorNode(page, inspector, "model:object:film:visualization", {
    owner: "object-visualization",
    label: "Film",
  });
  await resizeHandle.dblclick();
  await page.waitForTimeout(150);
  const resetWidth = await panel.boundingBox();
  assert(resetWidth && Math.abs(resetWidth.width - 416) <= 3, "Double-click did not restore 416px.");

  await page.setViewportSize({ height: 900, width: 800 });
  await page.evaluate(() => {
    document.body.style.zoom = "200%";
  });
  await page.waitForTimeout(150);
  const zoomGeometry = await inspector.evaluate((element) => {
    const bounds = element.getBoundingClientRect();
    const visibleControls = Array.from(
      element.querySelectorAll("button, input, select, [role=\"slider\"]"),
    ).filter((control) => {
      const rect = control.getBoundingClientRect();
      return rect.width > 0 && rect.height > 0;
    });
    return {
      controlsFit: visibleControls.every((control) => {
        const rect = control.getBoundingClientRect();
        return rect.left >= bounds.left - 1 && rect.right <= bounds.right + 1;
      }),
      inspectorFits: element.scrollWidth <= element.clientWidth,
    };
  });
  assert(
    zoomGeometry.inspectorFits && zoomGeometry.controlsFit,
    `Inspector overflows at 200% zoom: ${JSON.stringify(zoomGeometry)}`,
  );
  await panel.screenshot({
    path: resolve(outputDir, "visualization-overview-zoom-200.png"),
  });
  screenshotFiles.push("visualization-overview-zoom-200.png");
  await page.evaluate(() => {
    document.body.style.zoom = "";
  });
  await page.setViewportSize({ height: 900, width: 1600 });
  await page.waitForTimeout(150);

  await page.evaluate(() => {
    document.documentElement.dataset.theme = "light";
  });
  const overviewContent = inspector.locator(
    '[data-slot="inspector-scroll"], .fm-inspector__scroll, .fm-inspector__content > .fm-scroll-area__viewport',
  ).first();
  await overviewContent.evaluate((element) => {
    element.scrollTop = 140;
  });
  await page.waitForTimeout(100);
  const controlsGeometry = await overview.evaluate((element) => {
    const segmented = element.querySelector('[data-slot="segmented-control"]');
    const quantity = element.querySelector('[role="combobox"][aria-label="Quantity source"]');
    const renderMode = element.querySelector('[role="radiogroup"][aria-label="Render mode"]');
    return {
      overview: element.getBoundingClientRect().toJSON(),
      quantity: quantity?.getBoundingClientRect().toJSON() ?? null,
      segmented: (renderMode ?? segmented)?.getBoundingClientRect().toJSON() ?? null,
    };
  });
  assert(
    controlsGeometry.segmented && controlsGeometry.quantity,
    `Overview controls are missing after scroll: ${JSON.stringify(controlsGeometry)}`,
  );
  await panel.screenshot({
    path: resolve(outputDir, "visualization-overview-controls-light-416.png"),
  });
  await overviewContent.evaluate((element) => {
    element.scrollTop = 0;
  });

  const surfaceDisclosure = overview
    .locator('[data-slot="inspector-group-trigger"]')
    .filter({ hasText: "Surface Coloring" });
  await surfaceDisclosure.click();
  await surfaceDisclosure.evaluate((element) => {
    element.scrollIntoView({ block: "start" });
  });
  await page.waitForTimeout(100);
  const surfaceFile = "visualization-surface-coloring-light-416.png";
  await panel.screenshot({ path: resolve(outputDir, surfaceFile) });
  screenshotFiles.push(surfaceFile);
  await surfaceDisclosure.click();

  const vectorsToggle = overview.getByRole("button", {
    name: "Toggle vector field arrows",
    exact: true,
  });
  if ((await vectorsToggle.getAttribute("aria-pressed")) !== "true") {
    if (await vectorsToggle.isDisabled()) {
      const passState = await overview.locator('[data-slot="visualization-display-passes"]').first().evaluate((element) => ({
        buttons: Array.from(element.querySelectorAll("button")).map((button) => ({
          disabled: button.disabled,
          label: button.getAttribute("aria-label"),
          pressed: button.getAttribute("aria-pressed"),
        })),
        text: element.textContent,
      }));
      throw new Error(
        `Vector toggle remained disabled. Display passes: ${JSON.stringify(passState)}. ` +
        `Recent requests: ${JSON.stringify(fixture.requests.slice(-30))}.`,
      );
    }
    await vectorsToggle.click();
    await page.waitForTimeout(150);
  }
  assert(
    (await page.getByRole("dialog", { name: "Airbox visualization diagnostic" }).count()) === 0,
    "Vectors must not open the removed Airbox diagnostic dialog.",
  );
  const vectorsDisclosure = overview
    .locator('[data-slot="inspector-group-trigger"]')
    .filter({ hasText: "Vectors" })
    .first();
  if ((await vectorsDisclosure.getAttribute("aria-expanded")) !== "true") {
    await vectorsDisclosure.click();
  }
  await vectorsDisclosure.evaluate((element) => {
    element.scrollIntoView({ block: "start" });
  });
  const vectorSliders = overview.locator(
    '[data-slot="visualization-number-control"]:visible',
  );
  await vectorSliders.first().waitFor({ state: "visible", timeout: 5_000 });
  assert(
    (await overview.locator(".fm-radio-group, .fm-visualization-range").count()) === 0,
    "Vectors still renders legacy radio or range controls.",
  );
  assert(
    (await vectorSliders.count()) >= 4,
    `Vectors must expose shared numeric sliders (found ${await vectorSliders.count()}).`,
  );
  const vectorSliderHeights = await vectorSliders.evaluateAll((elements) =>
    elements.map((element) => element.getBoundingClientRect().height),
  );
  assert(
    vectorSliderHeights.every((height) => height >= 28),
    `Vector slider hit area is below 28px: ${JSON.stringify(vectorSliderHeights)}`,
  );
  const vectorsTopFile = "visualization-vectors-light-416.png";
  await panel.screenshot({ path: resolve(outputDir, vectorsTopFile) });
  screenshotFiles.push(vectorsTopFile);

  const vectorThicknessSlider = overview.getByRole("slider", { name: "Thickness" });
  const vectorThicknessRow = vectorThicknessSlider.locator(
    'xpath=ancestor::*[@data-slot="inspector-property-row"]',
  );
  await vectorThicknessRow.evaluate((element) => {
    element.scrollIntoView({ block: "start" });
  });
  await page.waitForTimeout(100);
  const vectorsControlsFile = "visualization-vectors-controls-light-416.png";
  await panel.screenshot({ path: resolve(outputDir, vectorsControlsFile) });
  screenshotFiles.push(vectorsControlsFile);
  await page.evaluate(() => {
    document.documentElement.dataset.theme = "dark";
  });
  await page.waitForTimeout(100);
  const vectorsDarkFile = "visualization-vectors-controls-dark-416.png";
  await panel.screenshot({ path: resolve(outputDir, vectorsDarkFile) });
  screenshotFiles.push(vectorsDarkFile);
  await overviewContent.evaluate((element) => {
    element.scrollTop = 0;
  });

  await page.evaluate(() => {
    document.documentElement.dataset.theme = "light";
  });
  const renderModeControl = overview.locator(
    '[role="radiogroup"][aria-label="Render mode"]',
  );
  const initialRenderMode = await renderModeControl
    .locator('[role="radio"][aria-checked="true"]')
    .getAttribute("aria-label");
  assert(
    (await overview.getByRole("button", { name: /^(Surface|Wireframe|Points)$/ }).count()) === 0,
    "Drawable passes must not have duplicate toggle buttons beside Display mode.",
  );
  const vectorsBeforeOff = await vectorsToggle.getAttribute("aria-pressed");
  await renderModeControl.getByRole("radio", { name: "Off", exact: true }).click();
  await page.waitForTimeout(500);
  assert(
    (await renderModeControl
      .locator('[role="radio"][aria-checked="true"]')
      .getAttribute("aria-label")) === "Off",
    "Display mode did not remain Off after the resource update settled.",
  );
  assert(
    (await vectorsToggle.getAttribute("aria-pressed")) === vectorsBeforeOff,
    "Display mode Off changed the independent Vectors overlay.",
  );
  if (initialRenderMode && initialRenderMode !== "off") {
    await renderModeControl.getByRole("radio", { name: initialRenderMode, exact: true }).click();
    await page.waitForTimeout(200);
  }
  if ((await visibleToggle.getAttribute("aria-pressed")) === "true") {
    await visibleToggle.click();
  }
  await resetButton.waitFor({ state: "visible", timeout: 5_000 });
  const resetElement = await resetButton.elementHandle();
  assert(resetElement, "Reset control is unavailable after a live display change.");
  await page.waitForFunction((button) => !button.disabled, resetElement, { timeout: 5_000 });
  assert(!(await resetButton.isDisabled()), "A live display change did not enable Reset.");
  const disabledControl = overview
    .locator('[role="combobox"]:disabled, select:disabled')
    .first();
  assert(await disabledControl.count(), "Hidden target did not expose a disabled readable control.");
  const disabledStyle = await disabledControl.evaluate((element) => {
    const style = getComputedStyle(element);
    return { color: style.color, opacity: Number.parseFloat(style.opacity) };
  });
  assert(
    disabledStyle.color !== "transparent" && disabledStyle.opacity >= 0.7,
    `Disabled control is unreadable: ${JSON.stringify(disabledStyle)}`,
  );
  const disabledFile = "visualization-overview-light-disabled-416.png";
  await panel.screenshot({ path: resolve(outputDir, disabledFile) });
  screenshotFiles.push(disabledFile);
  const currentResetState = () => resetButton.evaluateAll(([button]) =>
    button
      ? {
          ariaDisabled: button.getAttribute("aria-disabled"),
          disabled: button.disabled,
          unmountedWhenClean: false,
        }
      : { ariaDisabled: "true", disabled: true, unmountedWhenClean: true },
  );
  if (!(await currentResetState()).disabled) await resetButton.click();
  const resetDeadline = Date.now() + 3_000;
  let resetState = await currentResetState();
  while (!resetState.disabled && Date.now() < resetDeadline) {
    await page.waitForTimeout(100);
    resetState = await currentResetState();
  }
  assert(
    resetState.disabled,
    `Visualization Reset did not restore the applied baseline: ${JSON.stringify({
      requests: fixture.requests.slice(-8),
      resetState,
      visualizationRevision: await panel.getAttribute("data-visualization-revision"),
    })}`,
  );
  const resetRenderMode = await renderModeControl
    .locator('[role="radio"][aria-checked="true"]')
    .getAttribute("aria-label");
  assert(
    resetRenderMode === initialRenderMode,
    `Visualization Reset changed the initial render mode from ${initialRenderMode} to ${resetRenderMode}: ${JSON.stringify(fixture.visualizationMutationBodies.slice(-6))}.`,
  );

  if ((await visibleToggle.getAttribute("aria-pressed")) !== "true") {
    await visibleToggle.click();
    await page.waitForTimeout(200);
  }

  await page.evaluate(() => {
    document.documentElement.dataset.theme = "dark";
  });
  const degradedFile = "visualization-overview-dark-degraded-416.png";
  await panel.screenshot({ path: resolve(outputDir, degradedFile) });
  screenshotFiles.push(degradedFile);

  const segmentedItem = renderModeControl
    .locator('[role="radio"][aria-checked="true"]')
    .first();
  const initialFocusedMode = await segmentedItem.getAttribute("aria-label");
  await segmentedItem.focus();
  await segmentedItem.press("Tab");
  await page.waitForTimeout(200);
  assert(
    await page.evaluate(() => document.activeElement?.getAttribute("aria-label")) !== initialFocusedMode,
    "Render Mode controls did not respond to keyboard focus navigation.",
  );
  if ((await resetButton.count()) > 0 && !(await resetButton.isDisabled())) {
    await resetButton.click();
  }

  const headerTop = await inspector.locator(".fm-inspector__header").boundingBox();
  const commitBarLocator = inspector.locator(
    '[data-slot="inspector-commit-bar"], .fm-inspector__commit-bar, .fm-inspector__action-bar',
  ).first();
  const actionsTop = await commitBarLocator.boundingBox();
  assert(
    (await inspector.locator(".fm-inspector__tabs").count()) === 0,
    "Visualization must use one continuous surface without shell tabs.",
  );
  const continuousFile = "visualization-continuous-light-416.png";
  await panel.screenshot({ path: resolve(outputDir, continuousFile) });
  screenshotFiles.push(continuousFile);

  const content = inspector.locator(
    '[data-slot="inspector-scroll"], .fm-inspector__scroll, .fm-inspector__content',
  ).first();
  await content.hover();
  await page.mouse.wheel(0, 800);
  await page.waitForTimeout(100);
  const stableHeader = await inspector.locator(".fm-inspector__header").boundingBox();
  const stableActions = await commitBarLocator.boundingBox();
  assert(stableHeader?.y === headerTop?.y, "Inspector header moved with content scroll.");
  assert(stableActions?.y === actionsTop?.y, "Inspector commit bar moved with content scroll.");

  const visualizationStabilityObservations = await qualifyVisualizationMutationStability(page, inspector, fixture);
  const planarLayerStabilityObservations = await qualifyPlanarLayerListStability(page, inspector, fixture);

  const pendingHistory = await verifyReadOnlyNavigation(page, () =>
    verifyPendingMeshHistory(page, inspector, selectInspectorNode, () =>
      reloadInspectorDocument(page, fixture, {
        waitUntil: "domcontentloaded",
        timeout: 60_000,
      }, "mesh-policy-reset"),
    ),
  );
  const geometryNode = page.locator('[data-node-id="model:object:film:geometry"]').first();
  await geometryNode.click();
  const dirtyDialog = page.locator('[role="alertdialog"], [role="dialog"]').filter({
    hasText: /Unapplied Inspector changes/,
  });
  await dirtyDialog.waitFor({ state: "visible", timeout: 5_000 });
  assert(
    (await inspector.getAttribute("data-inspector-owner")) === "object-mesh-policy",
    "Dirty selection changed before the user decided what to do.",
  );
  const keepEditingBtn = dirtyDialog.getByRole("button", {
    name: /^(?:Keep editing|Cancel)$/,
  });
  await keepEditingBtn.click();
  await dirtyDialog.waitFor({ state: "hidden", timeout: 5_000 });

  await geometryNode.click();
  await dirtyDialog.waitFor({ state: "visible", timeout: 5_000 });
  await dirtyDialog.getByRole("button", { name: /^Discard\b/ }).click();
  await page.waitForFunction(
    () => document.querySelector(".fm-inspector")?.getAttribute("data-inspector-owner") === "geometry-object",
    undefined,
    { timeout: 5_000 },
  );

  const webglPreFinal = await assertHealthyViewportCanvas(page, "pre-physics-guard");
  objectMoveProof.objectAndAirboxStability =
    "The existing Object and Airbox visualization mutation checks also passed in this smoke.";
  objectMoveProof.reportFile = "object-move-gesture-proof.json";
  await writeFile(
    resolve(outputDir, objectMoveProof.reportFile),
    JSON.stringify(objectMoveProof, null, 2) + "\n",
    "utf8",
  );
  await writeFile(
    resolve(outputDir, "inspector-width-theme-webgl-proof.json"),
    JSON.stringify(
      {
        schema: "fullmag_inspector_width_theme_webgl_proof_v1",
        themes: ["light", "dark"],
        widths: [280, 320, 440],
        widthThemeObservations,
        visualizationStabilityObservations,
        planarLayerStabilityObservations,
        dirtySelectionGuard: "verified",
        pendingHistory,
        webglHealth: webglPreFinal,
      },
      null,
      2,
    ) + "\n",
    "utf8",
  );

  await qualifyPhysicsScopeExclusivity(page, inspector, fixture);

  assert((await inspector.locator("img, canvas").count()) === 0, "Inspector rendered preview media.");
  await waitForInspectorRequestQuiet(page, fixture);
  assert(
    fixture.requestBudgetViolation === null,
    `Inspector request budget exceeded: ${JSON.stringify(inspectorRequestBudgetDiagnostics(fixture))}`,
  );
  assert(
    fixture.unknownGetPaths.length === 0,
    `Inspector fixture received unknown GET resources: ${JSON.stringify(fixture.unknownGetPaths)}`,
  );
  assert(
    fixture.unknownMutationPaths.length === 0,
    `Inspector fixture received unknown mutations: ${JSON.stringify(fixture.unknownMutationPaths)}`,
  );
  assert(previewRequests.length === 0, `Inspector caused preview requests: ${previewRequests.join(", ")}`);
  const finalBrowserErrors = await classifyInspectorBrowserErrors();
  assert(
    finalBrowserErrors.unexpected404Responses.length === 0 &&
      finalBrowserErrors.optional404ConsoleErrors.length ===
        finalBrowserErrors.optional404Responses.length,
    `Unexpected optional 404 response/console evidence: ${JSON.stringify({
      console404Errors: finalBrowserErrors.optional404ConsoleErrors,
      expectedResponses: finalBrowserErrors.optional404Responses,
      unexpectedResponses: finalBrowserErrors.unexpected404Responses,
      all404Responses: notFoundResponses,
    })}`,
  );
  const unexpectedConsoleErrors = finalBrowserErrors.unexpectedBrowserErrors;
  const expectedConflictErrors = finalBrowserErrors.expectedConflictErrors;
  assert(
    unexpectedConsoleErrors.length === 0,
    `Browser errors:\n${unexpectedConsoleErrors.join("\n")}`,
  );
  assert(
    expectedConflictErrors.length <= 1,
    `Unexpected repeated 409 responses:\n${expectedConflictErrors.join("\n")}`,
  );
  optionalResponseAbsenceProof.push(
    optionalResponseAbsenceSummary(finalBrowserErrors),
  );

  const viewportCanvas = page.locator('[data-testid="panel-viewport-main"] canvas, [data-testid="viewport-3d-canvas"], canvas').first();
  let finalWebgl = null;
  if (await viewportCanvas.count()) {
    finalWebgl = await viewportCanvas.evaluate((canvas) => {
      const context = canvas.getContext("webgl2") ?? canvas.getContext("webgl");
      return context
        ? {
            height: context.drawingBufferHeight,
            lost: context.isContextLost(),
            width: context.drawingBufferWidth,
          }
        : null;
    });
    assert(finalWebgl && !finalWebgl.lost && finalWebgl.width > 0 && finalWebgl.height > 0, "Viewport WebGL is not healthy.");
  }

  objectMoveProof.objectAndAirboxStability =
    "The existing Object and Airbox visualization mutation checks also passed in this smoke.";
  objectMoveProof.reportFile = "object-move-gesture-proof.json";
  await writeFile(
    resolve(outputDir, objectMoveProof.reportFile),
    JSON.stringify(objectMoveProof, null, 2) + "\n",
    "utf8",
  );

  console.log(
    JSON.stringify(
      {
        consoleErrors: consoleErrors.length,
        optionalResponseAbsenceProof,
        objectMoveGesture: objectMoveProof,
        dirtySelectionGuard: "verified",
        pendingHistory,
        inspectorPanelToggle: "verified; header icon and ribbon restore",
        previewRequests: previewRequests.length,
        physicsScopeExclusivity: "verified; both directions blocked before mutation",
        resonanceLeafRouting: {
          proofFile: resonanceLeafRoutingProof.proofFile,
          cases: resonanceLeafRoutingProof.cases.length,
        },
        screenshots: screenshotFiles,
        tabs: expectedTabs,
        themes: ["light", "dark"],
        visualizationReset: "verified",
        visualizationMutationStability: "verified; mutation budget: 20",
        visualizationStabilityObservations,
        planarLayerStabilityObservations,
        widthThemeMatrixCount: widthThemeObservations.length,
        webglHealth: finalWebgl,
        widths: [280, 320, 440],
      },
      null,
      2,
    ),
  );
} finally {
  await browser.close();
  if (loopbackProxy) {
    await loopbackProxy.close();
  }
}

async function assertDockedCommitBarNonOcclusion(inspector, contextLabel) {
  const result = await inspector.evaluate((root) => {
    const commitBar = root.querySelector('[data-slot="inspector-commit-bar"]');
    const scrollArea = root.querySelector('[data-slot="inspector-scroll"]');
    if (!commitBar || !scrollArea) {
      return {
        hasCommitBar: Boolean(commitBar),
        nonOccluding: true,
      };
    }
    const barStyle = getComputedStyle(commitBar);
    const barRect = commitBar.getBoundingClientRect();
    const scrollRect = scrollArea.getBoundingClientRect();
    if (barRect.height === 0 || barStyle.display === "none") {
      return { hasCommitBar: true, nonOccluding: true };
    }
    const previousScrollTop = scrollArea.scrollTop;
    scrollArea.scrollTop = scrollArea.scrollHeight;
    const interactiveControls = Array.from(
      scrollArea.querySelectorAll(
        'button, input, select, textarea, [role="combobox"], [role="slider"], [role="switch"], [role="radio"]',
      ),
    ).filter((el) => {
      const r = el.getBoundingClientRect();
      return (
        r.width > 0 &&
        r.height > 0 &&
        r.bottom > scrollRect.top + 1 &&
        r.top < scrollRect.bottom - 1
      );
    });
    const occludedControls = interactiveControls
      .filter((el) => {
        const r = el.getBoundingClientRect();
        return r.bottom > barRect.top + 1;
      })
      .map((el) => el.getAttribute("aria-label") || el.tagName.toLowerCase());
    scrollArea.scrollTop = previousScrollTop;
    const isDocked = barStyle.position !== "absolute" && barStyle.position !== "fixed";
    const nonOverlappingScroll = barRect.top >= scrollRect.bottom - 1.5;
    return {
      barPosition: barStyle.position,
      barTop: barRect.top,
      hasCommitBar: true,
      isDocked,
      nonOccluding: isDocked && nonOverlappingScroll && occludedControls.length === 0,
      nonOverlappingScroll,
      occludedControls,
      scrollBottom: scrollRect.bottom,
    };
  });
  assert(
    result.nonOccluding,
    `Docked CommitBar occluded Inspector controls (${contextLabel}): ${JSON.stringify(result)}`,
  );
  return result;
}

async function qualifyCanonicalContainerBreakpointMatrix(
  page,
  inspector,
  panel,
  resizeHandle,
  screenshotFiles,
) {
  await expandInspectorNode(page, "model:objects");
  await expandInspectorNode(page, "model:object:film");
  await selectInspectorNode(page, inspector, "model:object:film:geometry", {
    owner: "geometry-object",
    label: "Film Geometry",
  });
  // Stage a reversible dirty edit so CommitBar displays both Revert and Apply buttons
  // while testing narrow (280px), default (320px), and wide (440px) container breakpoints.
  const firstQuantityInput = inspector
    .locator('[data-slot="inspector-scroll"] .fm-inspector-field__input')
    .first();
  let dirtied = false;
  if (await firstQuantityInput.count()) {
    const prevValue = await firstQuantityInput.inputValue();
    await firstQuantityInput.fill(prevValue === "123" ? "124" : "123");
    await firstQuantityInput.blur();
    dirtied = true;
  }

  const observations = [];
  for (const width of [280, 320, 440]) {
    const handleBox = await resizeHandle.boundingBox();
    const panelBox = await panel.boundingBox();
    assert(handleBox && panelBox, `Geometry Inspector resize handle unavailable at ${width}px.`);
    const targetHandleCenter = panelBox.x + panelBox.width - width - handleBox.width / 2;
    await page.mouse.move(handleBox.x + handleBox.width / 2, handleBox.y + handleBox.height / 2);
    await page.mouse.down();
    await page.mouse.move(targetHandleCenter, handleBox.y + handleBox.height / 2, { steps: 8 });
    await page.mouse.up();
    await page.waitForTimeout(150);
    const resized = await panel.boundingBox();
    assert(
      resized && Math.abs(resized.width - width) <= 3,
      `Geometry Inspector width ${resized?.width ?? "null"}px did not match ${width}px.`,
    );

    const expectedColumns = width >= 352 ? 2 : 1;
    for (const theme of ["light", "dark"]) {
      await page.evaluate((nextTheme) => {
        document.documentElement.dataset.theme = nextTheme;
      }, theme);
      await page.waitForTimeout(100);
      const layoutMetrics = await inspector.evaluate((root) => {
        const standardRows = Array.from(
          root.querySelectorAll(
            ".fm-inspector-row:not(.fm-inspector-row--wide):not(.fm-inspector-row--vector3):not(.fm-inspector-row--switch)",
          ),
        ).filter((row) => row.getBoundingClientRect().height > 0);
        const trackCounts = standardRows.map((row) =>
          getComputedStyle(row).gridTemplateColumns.trim().split(/\s+/).filter(Boolean).length,
        );
        return {
          clientWidth: root.clientWidth,
          rowCount: standardRows.length,
          scrollWidth: root.scrollWidth,
          trackCounts,
        };
      });
      assert(
        layoutMetrics.scrollWidth <= layoutMetrics.clientWidth,
        `Geometry Inspector overflowed horizontally at ${width}px (${theme}): ${JSON.stringify(layoutMetrics)}`,
      );
      assert(
        layoutMetrics.rowCount > 0 &&
          layoutMetrics.trackCounts.every((count) => count === expectedColumns),
        `@container inspector expected ${expectedColumns}-column PropertyRow layout at ${width}px (${theme}), got: ${JSON.stringify(layoutMetrics)}`,
      );
      const visibleText = await inspector.innerText();
      assert(
        !/\b(unknown|unavailable)\b/i.test(visibleText),
        `Geometry Inspector exposed forbidden fallback text at ${width}px (${theme}): ${visibleText.slice(0, 240)}`,
      );
      const commitBarCheck = await assertDockedCommitBarNonOcclusion(
        inspector,
        `geometry-${theme}-${width}px`,
      );
      const webgl = await assertHealthyViewportCanvas(page, `geometry-${theme}-${width}px`);
      const shot = `canonical-geometry-${theme}-${width}.png`;
      await panel.screenshot({ path: resolve(outputDir, shot) });
      screenshotFiles.push(shot);
      observations.push({
        commitBarNonOccluding: commitBarCheck.nonOccluding,
        containerColumns: expectedColumns,
        noForbiddenFallbackText: true,
        noHorizontalOverflow: true,
        panelWidthPx: Number(resized.width.toFixed(1)),
        rowCount: layoutMetrics.rowCount,
        surface: "geometry-object",
        targetWidthPx: width,
        theme,
        webgl,
      });
    }
  }

  if (dirtied) {
    const revertBtn = inspector.getByRole("button", { name: "Revert", exact: true });
    if ((await revertBtn.count()) > 0 && !(await revertBtn.isDisabled())) {
      await revertBtn.click();
      await page.waitForTimeout(100);
    }
  }
  return observations;
}

async function qualifyRegionMaterialMetadataStability(page, inspector, fixture) {
  const regionId = "material-audit-core";
  const regionNodeId = "model:object:film:regions:" + regionId;
  const materialNodeId = regionNodeId + ":magnetic-parameters";
  const identity = "region-material-metadata-stability";
  const renamedRegion = "Material Audit Core Renamed";
  const expectedOverrides = structuredClone(fixture.materialAuditOriginalOverrides);

  await page.setViewportSize({ width: 1600, height: 660 });
  try {
    for (const id of ["model:objects", "model:object:film", "model:object:film:regions", regionNodeId]) {
      await expandInspectorNode(page, id, fixture);
    }
    await selectInspectorNode(page, inspector, regionNodeId, { owner: "object-region", label: "Object region" });
    const name = inspector.getByRole("textbox", { name: "Region name", exact: true });
    const coordinateFrame = inspector.getByRole("radiogroup", { name: "Coordinate frame", exact: true });
    const objectLocal = coordinateFrame.getByRole("radio", { name: "Object local", exact: true });
    await name.waitFor({ state: "visible" });
    await objectLocal.waitFor({ state: "visible" });
    assert((await name.inputValue()) === "Material Audit Core", "Authored region fixture did not mount.");

    await name.fill(renamedRegion);
    const apply = inspector.locator('[data-slot="commit-bar-staged-actions"] button').last();
    assert((await apply.innerText()).includes("Apply"), "Region metadata Apply action did not mount.");
    assert(!(await apply.isDisabled()), "Region name edit did not enable Apply.");
    await name.focus();
    const baseline = await captureInspectorMutationSnapshot(inspector, { marker: identity, scrollTop: 80 });
    assert(baseline.scrollTop > 0, "Region Inspector fixture was not scrollable.");
    const requestStart = fixture.requests.length;
    fixture.regionPatchDelayMs = 350;
    await apply.evaluate((button) => button.click());
    await waitForFixtureCondition(() => fixture.regionMutationBodies.length === 1, "Region PATCH was not observed.");
    await page.waitForTimeout(45);
    const during = await captureInspectorMutationSnapshot(inspector);
    assertRegionMetadataStable(baseline, during, identity, "pending");
    assert(await objectLocal.isEnabled(), "Pending metadata Apply disabled the unrelated Coordinate frame control.");
    assert(await apply.isDisabled() && (await apply.innerText()).includes("Applying"),
      "The staged region Apply action did not remain pending during delayed ACK.");

    await inspector.locator(".fm-inspector__commit-status--applied")
      .waitFor({ state: "visible", timeout: 10_000 });
    const afterAck = await captureInspectorMutationSnapshot(inspector);
    assertRegionMetadataStable(baseline, afterAck, identity, "ACK");
    assert((await name.inputValue()) === renamedRegion, "Acknowledged region name was not displayed.");

    const requests = fixture.requests.slice(requestStart);
    const transactionPath = "POST /v2/sessions/current/model/transactions";
    const regionTransactions = requests.filter((entry) =>
      entry === transactionPath || entry.startsWith(transactionPath + "?"),
    );
    assert(
      regionTransactions.length === 1 &&
        fixture.regionMutationBodies[0]?.kind === "patch_object_region" &&
        fixture.regionMutationBodies[0]?.object_id === "film" &&
        fixture.regionMutationBodies[0]?.region_id === regionId &&
        requests.filter((entry) => entry === "POST /v2/sessions/current/model/syncs").length === 1 &&
        countInspectorActionRequests(requests) <= 14,
      "Region metadata request budget failed: " + JSON.stringify(requests),
    );
    const metadataPatch = fixture.regionMutationBodies[0]?.patch ?? {};
    const metadataPatchKeys = new Set(["enabled", "frame", "name", "priority", "shape"]);
    assert(
      Object.keys(metadataPatch).length > 0 &&
        Object.keys(metadataPatch).every((key) => metadataPatchKeys.has(key)) &&
        !Object.hasOwn(metadataPatch, "material_overrides") &&
        metadataPatch.name === renamedRegion,
      "Region overview Apply did not send a metadata-only partial patch: " + JSON.stringify(metadataPatch),
    );
    const sceneRegion = fixture.scene.objects.find((item) => item.id === "film")
      ?.regions?.find((region) => region.region_id === regionId);
    const committedOverrides = sceneRegion?.material_overrides ?? [];
    const materialResourceOverrides = fixture.materialAuditRegionResources
      .find((region) => region.region_id === regionId)?.material_overrides ?? [];
    assert(
      JSON.stringify(committedOverrides) === JSON.stringify(expectedOverrides) &&
        JSON.stringify(materialResourceOverrides) === JSON.stringify(expectedOverrides),
      "Metadata Apply changed the committed constitutive overrides or their profiles.",
    );

    await page.locator('[data-node-id="' + materialNodeId + '"]').click();
    await inspector.getByRole("heading", { name: renamedRegion + " · Material", exact: true }).waitFor();
    const overridesSection = inspector.locator('[data-section-id="region-constitutive-overrides"]');
    const overridesTrigger = overridesSection.getByRole("button", {
      name: /^Constitutive region overrides \(material_overrides\)/,
    });
    await overridesTrigger.waitFor({ state: "visible" });
    if ((await overridesTrigger.getAttribute("aria-expanded")) !== "true") {
      await overridesTrigger.click();
    }
    const scalarOverrides = [];
    for (const [parameter, expected] of [
      ["aex", { value: "0", priority: "1" }],
      ["alpha", { value: "0", priority: "2" }],
    ]) {
      const card = inspector.locator('[data-override-parameter="' + parameter + '"]');
      await card.waitFor({ state: "visible" });
      const value = await card.getByLabel("Constitutive value " + parameter, { exact: true }).inputValue();
      const priority = await card.getByLabel("Constitutive priority " + parameter, { exact: true }).inputValue();
      const conflict = await card.getByRole("combobox", {
        name: "Constitutive conflict policy " + parameter, exact: true,
      }).innerText();
      scalarOverrides.push({ parameter, value, priority, conflict });
      assert(
        value === expected.value && priority === expected.priority && conflict === "Report conflict error",
        "Aex/alpha zero or canonical priority/conflict metadata changed after region rename: " +
          JSON.stringify(scalarOverrides),
      );
    }
    const profiles = [];
    for (const [parameter, kind] of [["ms", "linear"], ["ku1", "radial"]]) {
      const card = inspector.locator('[data-override-parameter="' + parameter + '"]');
      await card.waitFor({ state: "visible" });
      const text = (await card.innerText()).replace(/\s+/g, " ").trim();
      const inputs = await card.locator("input").count();
      const removable = await card.getByRole("button", {
        name: "Remove constitutive override " + parameter, exact: true,
      }).isVisible();
      profiles.push({ parameter, kind, inputs, removable, text });
      assert(
        inputs === 0 && removable && text.includes("(" + kind + ") preserved verbatim in SceneDocument."),
        "The " + kind + " profile was not preserved as a read-only removable constitutive card: " + text,
      );
    }
    const removeCount = await inspector.getByRole("button", {
      name: /^Remove constitutive override /,
    }).count();
    assert(removeCount === 4, "The Inspector did not expose a removal action for every constitutive override card.");

    const ku1ParentRegionId = "material-audit-ku1-parent";
    const ku1ParentRegionNodeId = "model:object:film:regions:" + ku1ParentRegionId;
    const ku1ParentMaterialNodeId = ku1ParentRegionNodeId + ":magnetic-parameters";
    await selectInspectorNode(page, inspector, ku1ParentRegionNodeId, {
      owner: "object-region", label: "Ku1 parent region",
    });
    await expandInspectorNode(page, ku1ParentRegionNodeId, fixture);
    await page.locator('[data-node-id="' + ku1ParentMaterialNodeId + '"]').click();
    await inspector.getByRole("heading", { name: "Ku1 Parent · Material", exact: true }).waitFor();
    const ku1Mode = inspector.getByRole("combobox", {
      name: "First-order uniaxial Ku1", exact: true,
    });
    assert((await ku1Mode.innerText()).trim() === "Inherited from Object",
      "Ku1 regional mode did not start inherited from the Object.");
    const owner = fixture.scene.objects.find((item) => item.id === "film");
    const ownerPhysicsStack = structuredClone(owner?.physics_stack ?? []);
    const interactionRequestStart = fixture.requests.length;
    await ku1Mode.click();
    await page.getByRole("option", { name: "Constant regional override", exact: true }).click();
    const localKu1 = inspector.getByLabel("Regional Ku1 (base / inner)", { exact: true });
    await localKu1.waitFor({ state: "visible" });
    const localKu1Value = await localKu1.inputValue();
    const localKu1Unit = await inspector.getByRole("button", {
      name: "Regional Ku1 (base / inner) unit", exact: true,
    }).innerText();
    const localDraftWrites = fixture.requests.slice(interactionRequestStart)
      .filter((request) => !request.startsWith("GET ") && !request.startsWith("OPTIONS ") &&
        request !== "POST /v2/sessions/current/model/script/analyze");
    assert(
      Number(localKu1Value) === 31 && localKu1Unit.trim() === "kJ/m³" &&
        localDraftWrites.length === 0 &&
        JSON.stringify(owner?.physics_stack ?? []) === JSON.stringify(ownerPhysicsStack),
      "Selecting a constant Ku1 override did not stage the inherited 31 kJ/m³ value locally: " +
        JSON.stringify({ localKu1Value, localKu1Unit, localDraftWrites }),
    );
    await inspector.getByRole("button", {
      name: "Revert First-order uniaxial Ku1", exact: true,
    }).click();
    assert((await ku1Mode.innerText()).trim() === "Inherited from Object",
      "Ku1 local draft did not revert to inherited mode.");
    const localDraftWritesAfterRevert = fixture.requests.slice(interactionRequestStart)
      .filter((request) => !request.startsWith("GET ") && !request.startsWith("OPTIONS ") &&
        request !== "POST /v2/sessions/current/model/script/analyze");
    assert(
      localDraftWritesAfterRevert.length === 0 &&
        JSON.stringify(owner?.physics_stack ?? []) === JSON.stringify(ownerPhysicsStack),
      "Reverting the local Ku1 draft wrote to the API or changed the owner physics stack.",
    );
    const ku1Inheritance = {
      initial_mode: "inherited",
      local_override_value: Number(localKu1Value),
      local_override_unit: localKu1Unit.trim(),
      local_draft_write_count: localDraftWrites.length,
      writes_after_revert: localDraftWritesAfterRevert.length,
      owner_stack_unchanged: JSON.stringify(owner?.physics_stack ?? []) === JSON.stringify(ownerPhysicsStack),
    };

    const screenshot = "region-material-metadata-stability.png";
    await inspector.screenshot({ path: resolve(outputDir, screenshot) });
    await writeFile(resolve(outputDir, "region-material-metadata-browser-proof.json"), JSON.stringify({
      schema: "material_boundary_region_metadata_browser_proof.v1",
      fixture_only: true, live_api_verified: false, science_verified: false, gpu_verified: false,
      region_id: regionId, acknowledged_name: renamedRegion, metadata_patch: metadataPatch,
      retained_overrides: committedOverrides,
      ku1_inheritance: ku1Inheritance,
      scalar_overrides_visible: scalarOverrides, preserved_profiles: profiles.map((item) => item.text),
      requests, baseline, during, afterAck, screenshot,
    }, null, 2) + "\n", "utf8");
    return { screenshot, regionId, requestCount: requests.length, scalarOverrides, ku1Inheritance };
  } finally {
    fixture.regionPatchDelayMs = 0;
    await page.setViewportSize({ width: 1600, height: 900 });
  }
}

function assertRegionMetadataStable(before, after, identity, phase) {
  assert(after.connected && after.marker === identity && after.owner === before.owner,
    "Object region Inspector root changed during " + phase + ".");
  assert(after.focusedLabel === "Region name", "Region name focus was lost during " + phase + ".");
  assert(after.opacity === before.opacity && before.rootOpacityAnimationDetails.length === 0 &&
    after.rootOpacityAnimationDetails.length === 0,
    "Region Inspector opacity changed or animated during " + phase + ": " + JSON.stringify({
      baseline: {
        opacity: before.opacity,
        rootOpacityAnimations: before.rootOpacityAnimationDetails,
        subtreeOpacityAnimations: before.opacityAnimationDetails,
      },
      current: {
        opacity: after.opacity,
        rootOpacityAnimations: after.rootOpacityAnimationDetails,
        subtreeOpacityAnimations: after.opacityAnimationDetails,
      },
    }));
  assert(Math.abs(after.scrollTop - before.scrollTop) <= 1,
    "Region Inspector scroll changed during " + phase + ".");
}

async function captureInspectorMutationSnapshot(locator, options = {}) {
  return locator.evaluate((element, settings) => {
    if (settings.marker) element.dataset.mutationStabilityMarker = settings.marker;
    const inspectorRoot = element.closest(".fm-inspector") ?? element;
    const scroller = inspectorRoot.querySelector(
      '[data-slot="inspector-scroll"], .fm-inspector__scroll, .fm-scroll-area__viewport',
    );
    if (typeof settings.scrollTop === "number" && scroller) {
      scroller.scrollTop = Math.min(
        settings.scrollTop,
        Math.max(0, scroller.scrollHeight - scroller.clientHeight),
      );
    }
    const opacityAnimations = element
      .getAnimations({ subtree: true })
      .filter((animation) => (animation.effect?.getKeyframes?.() ?? [])
        .some((frame) => Object.hasOwn(frame, "opacity")));
    const describeOpacityAnimation = (animation) => {
      const target = animation.effect?.target;
      const targetElement = target instanceof Element ? target : null;
      return {
        currentTime: animation.currentTime,
        opacityKeyframes: (animation.effect?.getKeyframes?.() ?? [])
          .filter((frame) => Object.hasOwn(frame, "opacity"))
          .map((frame) => ({ opacity: frame.opacity, offset: frame.offset })),
        playState: animation.playState,
        targetClass: targetElement?.getAttribute("class") ?? null,
        targetDataSlot: targetElement?.getAttribute("data-slot") ?? null,
        targetTag: targetElement?.tagName.toLowerCase() ?? null,
      };
    };
    const rootOpacityAnimations = element.getAnimations()
      .filter((animation) => (animation.effect?.getKeyframes?.() ?? [])
        .some((frame) => Object.hasOwn(frame, "opacity")));
    return {
      connected: element.isConnected,
      focusedLabel: document.activeElement?.getAttribute("aria-label") ??
        document.activeElement?.labels?.[0]?.textContent?.trim() ?? null,
      marker: element.dataset.mutationStabilityMarker,
      opacity: getComputedStyle(element).opacity,
      opacityAnimations: opacityAnimations.length,
      opacityAnimationDetails: opacityAnimations.map(describeOpacityAnimation),
      rootOpacityAnimationDetails: rootOpacityAnimations.map(describeOpacityAnimation),
      owner: inspectorRoot.getAttribute("data-inspector-owner"),
      scrollTop: scroller?.scrollTop ?? 0,
    };
  }, options);
}

async function qualifyVisualizationMutationStability(page, inspector, fixture) {
  const targets = [
    { iterations: 4, label: "Object", nodeId: "model:object:film:visualization" },
    { iterations: 16, label: "Airbox", nodeId: "model:airbox:visualization" },
  ];
  fixture.visualizationPatchDelayMs = 180;
  fixture.visualizationPatchRejectOnce = true;
  const observations = [];
  try {
    for (const target of targets) {
      await waitForInspectorRequestQuiet(page, fixture);
      const targetMutationStart = fixture.visualizationMutationBodies.length;
      const targetMutationCount = () => fixture.visualizationMutationBodies
        .slice(targetMutationStart)
        .filter((patch) => inspectorVisualizationMutationTarget(patch) === target.label)
        .length;
      await selectInspectorNode(page, inspector, target.nodeId, {
        owner: target.label === "Airbox" ? "airbox-visualization" : "object-visualization",
        label: target.label === "Airbox" ? "Airbox" : "Film",
      });
      const overview = inspector.locator('[data-slot="object-visualization-overview"]');
      await overview.waitFor({ state: "visible" });
      const unrelatedVisibility = overview.getByRole("button", {
        name: "Toggle target visibility",
        exact: true,
      });
      let mutationControl;
      let focusControl;
      let expectedFocusedLabel;
      if (target.label === "Object") {
        const surfaceGroup = overview
          .locator('[data-slot="inspector-group"]')
          .filter({ hasText: "Surface Coloring" });
        const surfaceTrigger = surfaceGroup.locator('[data-slot="inspector-group-trigger"]');
        if ((await surfaceTrigger.getAttribute("aria-expanded")) !== "true") {
          await surfaceTrigger.click();
        }
        mutationControl = surfaceGroup.locator(
          '[role="combobox"][aria-label="Color source"], select[aria-label="Color source"]',
        ).first();
        focusControl = mutationControl;
        expectedFocusedLabel = "Color source";
      } else {
        mutationControl = overview.getByRole("button", {
          name: "Toggle target bounds",
          exact: true,
        });
        focusControl = unrelatedVisibility;
        expectedFocusedLabel = "Toggle target visibility";
      }
      await mutationControl.waitFor({ state: "visible" });

      const identity = `${target.label.toLowerCase()}-visualization-stability`;
      const mutationUsesCombobox =
        target.label === "Object" &&
        (await mutationControl.getAttribute("role")) === "combobox";
      await mutationControl.scrollIntoViewIfNeeded();
      await focusControl.focus();
      const baseline = await captureInspectorMutationSnapshot(
        overview,
        mutationUsesCombobox
          ? { marker: identity }
          : { marker: identity, scrollTop: 80 },
      );

      for (let iteration = 0; iteration < target.iterations; iteration += 1) {
        await focusControl.focus();
        let beforeMutation = baseline;
        const patchGate = target.label === "Object" ? Promise.withResolvers() : null;
        const patchResponse = patchGate
          ? page.waitForResponse(
              (response) => response.request().method() === "PATCH" &&
                normalizeInspectorFixtureSessionPath(new URL(response.url()).pathname) ===
                  "/v2/sessions/current/visualization/state" &&
                inspectorVisualizationMutationTarget(response.request().postDataJSON()) === target.label,
              { timeout: 10_000 },
            ).catch(() => null)
          : null;
        if (patchGate) fixture.visualizationPatchBarrier = patchGate.promise;

        try {
          const requestCount = targetMutationCount();
          // Exercise one sampled component as well as display-only changes.
          const colorChoices = iteration === 1
            ? [{ label: "Component X", value: "component_x" }, { label: "Component Y", value: "component_y" }]
            : [{ label: "Solid (plain material)", value: "solid" }, { label: "HSL orientation", value: "orientation" }];
          if (mutationUsesCombobox) {
            const currentLabel = (await mutationControl.innerText()).trim();
            const nextLabel = colorChoices[currentLabel === colorChoices[0].label ? 1 : 0].label;
            await mutationControl.click();
            const option = page.getByRole("option", { name: nextLabel, exact: true });
            await option.scrollIntoViewIfNeeded();
            // Opening the select can scroll the Inspector before any settings change.
            beforeMutation = await captureInspectorMutationSnapshot(overview);
            await option.click();
            await page.waitForFunction(({ identity, label }) => {
              const focused = document.activeElement;
              return focused?.getAttribute("aria-label") === label &&
                focused.getAttribute("aria-expanded") === "false" &&
                focused.closest("[data-mutation-stability-marker]")?.dataset.mutationStabilityMarker === identity;
            }, { identity, label: expectedFocusedLabel }, { timeout: 5_000 });
          } else if (patchGate) {
            const currentValue = await mutationControl.inputValue();
            await mutationControl.selectOption(colorChoices[currentValue === colorChoices[0].value ? 1 : 0].value);
          } else {
            await mutationControl.evaluate((control) => control.click());
          }
          if (patchGate) {
            await waitForFixtureCondition(
              () => targetMutationCount() > requestCount,
              "Object: visualization PATCH did not arrive with the response held.",
            );
            assert(
              targetMutationCount() === requestCount + 1,
              "Object: expected a single visualization PATCH while the response is held.",
            );
          } else {
            await page.waitForTimeout(40);
          }

          const duringMutation = await captureInspectorMutationSnapshot(overview);
          assert(
            duringMutation.connected && duringMutation.marker === identity,
            `${target.label}: Visualization Inspector remounted during mutation.`,
          );
          assert(
            !(await unrelatedVisibility.isDisabled()),
            `${target.label}: unrelated visibility control was disabled during mutation.`,
          );
          assert(
            duringMutation.opacity === baseline.opacity && duringMutation.opacityAnimations === 0,
            `${target.label}: mutation changed Inspector opacity or started an opacity animation.`,
          );
          assert(
            Math.abs(duringMutation.scrollTop - beforeMutation.scrollTop) <= 1,
            `${target.label}: mutation changed Inspector scroll position: baseline=${beforeMutation.scrollTop}, ` +
              `during=${duringMutation.scrollTop}, delta=${duringMutation.scrollTop - beforeMutation.scrollTop}.`,
          );
          assert(
            duringMutation.focusedLabel === expectedFocusedLabel,
            `${target.label}: mutation lost control focus.`,
          );
        } finally {
          patchGate?.resolve();
          fixture.visualizationPatchBarrier = null;
        }

        if (patchResponse) {
          const response = await patchResponse;
          const expectedStatus = iteration === 0 ? 409 : 200;
          assert(response?.status() === expectedStatus,
            `Object: expected visualization PATCH HTTP ${expectedStatus}, received ${response?.status()}.`);
          await response.finished();
          await waitForInspectorRequestQuiet(page, fixture);
          const afterMutation = await captureInspectorMutationSnapshot(overview);
          assert(afterMutation.focusedLabel === expectedFocusedLabel,
            "Object: mutation lost control focus after the response.");
        } else {
          await page.waitForTimeout(fixture.visualizationPatchDelayMs + 80);
        }
        assert(
          (await overview.getAttribute("data-mutation-stability-marker")) === identity,
          `${target.label}: Visualization Inspector remounted after mutation ACK.`,
        );
        if (target.label === "Object" && iteration === 0) {
          assert(
            !(await unrelatedVisibility.isDisabled()),
            "Object: unrelated visibility control was disabled after mutation reject.",
          );
        }
      }
      await waitForInspectorRequestQuiet(page, fixture);
      observations.push({
        target: target.label,
        interactions: target.iterations,
        patchCount: targetMutationCount(),
      });
    }
    return observations;
  } finally {
    fixture.visualizationPatchDelayMs = 0;
    fixture.visualizationPatchRejectOnce = false;
  }
}

function inspectorPlanarFieldLayer(id, viewScope, quantityId, colormap) {
  return {
    id,
    view_scope: viewScope,
    quantity_id: quantityId,
    component: "magnitude",
    colormap,
    range: { mode: "auto", min: null, max: null },
    raster_opacity: 1,
    visible: true,
    raster_visible: true,
    vectors_visible: false,
    points_visible: false,
    mesh_visible: false,
    contours_visible: false,
    streamlines_visible: false,
    vector_style: {
      color_mode: "orientation",
      length_mode: "uniform",
      monochrome_color: "#cdd6f4",
      opacity: 1,
      scale: 1,
      thickness: 1,
    },
  };
}

/** Planar state of the layer-list regression: field-layer model with Object and Airbox rows. */
function inspectorPlanarLayerState() {
  return {
    visible: true,
    layer_model: "layers",
    colormap: "hsl_direction",
    component: "magnitude",
    display_unit: null,
    crop: null,
    layers: {
      boundaries: false,
      bounds: false,
      contours: false,
      mesh: false,
      points: false,
      probes: true,
      raster: true,
      streamlines: false,
      vectors: false,
    },
    quantity_id: "m",
    source: { kind: "default" },
    default_slice: { operator: { kind: "plane_sample" }, plane: "xy", position_fraction: 0.5 },
    range: { mode: "auto", min: null, max: null },
    raster_opacity: 1,
    viewport_colorbar_visible: true,
    wireframe_style: { color: "#94a3b8", opacity: 1 },
    target_overrides: [],
    point_style: { color: "#89b4fa", opacity: 1, size: 3 },
    interaction: { pan_u_m: 0, pan_v_m: 0, zoom: 1 },
    quality: "interactive",
    resolution: { height: 256, vector_budget: 0, width: 256 },
    vector_style: {
      color_mode: "orientation",
      length_mode: "uniform",
      monochrome_color: "#cdd6f4",
      opacity: 1,
      scale: 1,
      thickness: 1,
    },
    field_overlays: [
      inspectorPlanarFieldLayer("object:film", { kind: "object", scope_id: "film" }, "m", "hsl_direction"),
      inspectorPlanarFieldLayer("airbox", { kind: "airbox" }, "H_demag", "viridis"),
      inspectorPlanarFieldLayer("all", { kind: "monitor_target" }, "m", "hsl_direction"),
    ],
    multislice: { enabled: false, position_fractions: [0.25, 0.5, 0.75] },
    view_scope: { kind: "monitor_target" },
  };
}

/**
 * Plan 2026-11-12 Task 12 Step 2: the 2D field-layer list of the Object and
 * Airbox visualization Inspectors keeps its panel mounted and its scroll
 * position while a layer mutation is pending and after its ACK. The 2D stage
 * has no planar samples in this fixture; its planar data reads are answered
 * with 409 and kept out of the Inspector request budget and error evidence.
 */
async function qualifyPlanarLayerListStability(page, inspector, fixture) {
  const consoleStart = consoleErrorEvents.length;
  const previousVisualization = structuredClone(fixture.visualization);
  fixture.visualization = { ...fixture.visualization, planar: inspectorPlanarLayerState() };
  fixture.planarLayerListEnabled = true;
  fixture.visualizationPatchDelayMs = 180;
  const targets = [
    { label: "Object", layerId: "object:film", name: "Film", nodeId: "model:object:film:visualization", owner: "object-visualization" },
    { label: "Airbox", layerId: "airbox", name: "Airbox", nodeId: "model:airbox:visualization", owner: "airbox-visualization" },
  ];
  const observations = [];
  try {
    await reloadInspectorDocument(page, fixture, {
      waitUntil: "domcontentloaded",
      timeout: 60_000,
    }, "planar-layer-list");
    await inspector.waitFor({ state: "visible" });
    for (const target of targets) {
      await waitForInspectorRequestQuiet(page, fixture);
      await selectInspectorNode(page, inspector, target.nodeId, { owner: target.owner, label: target.name });
      const planarContext = inspector
        .getByRole("radiogroup", { name: "Visualization context" })
        .getByRole("radio", { name: "2D", exact: true });
      if ((await planarContext.getAttribute("aria-checked")) !== "true") await planarContext.click();
      await openPlanarViewGroup(inspector);
      const list = inspector.locator('[data-slot="planar-field-layer-list"]');
      await list.waitFor({ state: "visible", timeout: 30_000 });
      const row = list.locator(`li[data-layer-id="${target.layerId}"]`);
      await row.waitFor({ state: "visible" });
      const panel = inspector.locator('[data-slot="inspector-scroll"], .fm-inspector-panel').first();
      const eye = row.getByRole("button", { name: /^(Show|Hide) / });
      await eye.scrollIntoViewIfNeeded();
      const identity = `${target.label.toLowerCase()}-planar-layer-list-stability`;
      const baseline = await captureInspectorMutationSnapshot(panel, { marker: identity, scrollTop: 80 });
      assert(baseline.scrollTop > 0, `${target.label}: 2D Inspector fixture was not scrollable.`);
      const requestStart = fixture.requests.length;
      for (let iteration = 0; iteration < 4; iteration += 1) {
        await eye.evaluate((control) => control.click());
        await page.waitForTimeout(40);
        const duringMutation = await captureInspectorMutationSnapshot(panel);
        assert(
          duringMutation.connected && duringMutation.marker === identity,
          `${target.label}: 2D layer list Inspector remounted during mutation.`,
        );
        assert(
          duringMutation.opacity === baseline.opacity && duringMutation.opacityAnimations === 0,
          `${target.label}: 2D layer mutation changed Inspector opacity or started an opacity animation.`,
        );
        assert(
          Math.abs(duringMutation.scrollTop - baseline.scrollTop) <= 1,
          `${target.label}: 2D layer mutation reset Inspector scroll: baseline=${baseline.scrollTop}, during=${duringMutation.scrollTop}.`,
        );
        await page.waitForTimeout(fixture.visualizationPatchDelayMs + 80);
        const afterAck = await captureInspectorMutationSnapshot(panel);
        assert(
          afterAck.connected && afterAck.marker === identity,
          `${target.label}: 2D layer list Inspector remounted after mutation ACK.`,
        );
        assert(
          Math.abs(afterAck.scrollTop - baseline.scrollTop) <= 1,
          `${target.label}: 2D layer mutation ACK reset Inspector scroll: baseline=${baseline.scrollTop}, after=${afterAck.scrollTop}.`,
        );
      }
      await waitForInspectorRequestQuiet(page, fixture);
      const visible = fixture.visualization.planar.field_overlays
        .find((layer) => layer.id === target.layerId)?.visible;
      assert(visible === true, `${target.label}: four visibility toggles did not return the layer to visible.`);
      observations.push({
        target: target.label,
        interactions: 4,
        patchCount: fixture.requests
          .slice(requestStart)
          .filter((request) => request === "PATCH /v2/sessions/current/visualization/state")
          .length,
        scrollTop: baseline.scrollTop,
      });
    }
    return observations;
  } finally {
    const threeD = inspector
      .getByRole("radiogroup", { name: "Visualization context" })
      .getByRole("radio", { name: "3D", exact: true });
    if (await threeD.count() === 1 && (await threeD.getAttribute("aria-checked")) !== "true") {
      await threeD.click().catch(() => {});
    }
    fixture.visualizationPatchDelayMs = 0;
    fixture.planarLayerListEnabled = false;
    fixture.visualization = { ...previousVisualization, revision: fixture.visualization.revision };
    // The 2D stage's planar reads are answered with 409 on purpose; their
    // console echoes belong to this scenario, not to the Inspector.
    for (let index = consoleErrorEvents.length - 1; index >= consoleStart; index -= 1) {
      if (consoleErrorEvents[index].text.includes("the server responded with a status of 409 (Conflict)")) {
        consoleErrorEvents.splice(index, 1);
      }
    }
  }
}

async function requireFemStatusBar(page) {
  // The compact button can show engine metadata in place of the method text.
  // Read the resolved method in its accessible details as well as on the
  // compact control, not the label of the retired standalone badge.
  const method = page.locator('.fm-status-bar .fm-status-bar__engine[data-method="fem"]');
  await method.waitFor({ state: "visible", timeout: 30_000 });
  const trigger = page.getByRole("button", { name: "Session status details", exact: true });
  await trigger.click();
  const details = page.locator('.fm-status-bar__details[aria-label="Session status details"]');
  await details.waitFor({ state: "visible", timeout: 10_000 });
  const methodValue = details.getByText("Method", { exact: true })
    .locator("..").locator("dd");
  await methodValue.waitFor({ state: "visible", timeout: 10_000 });
  const visibleLabel = await methodValue.evaluate((element) =>
    [...element.childNodes]
      .filter((node) => node.nodeType === Node.TEXT_NODE)
      .map((node) => node.textContent)
      .join("").trim(),
  );
  assert(visibleLabel === "FEM", `Status details must identify the FEM method, found: ${visibleLabel}`);
  const result = { method: await method.getAttribute("data-method"), visibleLabel };
  await page.keyboard.press("Escape");
  await details.waitFor({ state: "hidden", timeout: 10_000 });
  return result;
}

async function qualifyObjectMoveGestureAndSharedApply(page, inspector, fixture, screenshotFiles) {
  const fixtureSnapshot = structuredClone({
    manifest: fixture.manifest,
    revision: fixture.revision,
    scene: fixture.scene,
    visualization: fixture.visualization,
  });
  const object = fixture.scene.objects.find((candidate) => candidate.id === "film");
  assert(object, "The move fixture requires the canonical Film object.");
  const originalTransform = structuredClone(object.transform);
  const geometrySize = object.geometry?.geometry_params?.size;
  assert(
    Array.isArray(geometrySize) &&
      geometrySize.length === 3 &&
      geometrySize.every((value) => Number.isFinite(value) && value > 0),
    "The move fixture requires a finite Box geometry size.",
  );
  const axisLength = Math.max(Math.max(...geometrySize) * 0.7, 1e-12);
  const requestStart = fixture.requests.length;
  fixture.requestCounts.clear();
  fixture.geometryMutationBodies.length = 0;
  fixture.geometryPatchPending = false;
  fixture.geometryPatchDelayMs = 0;

  await selectInspectorNode(page, inspector, "model:object:film", {
    owner: "object-general",
    label: "Film",
  });
  await page.getByRole("tab", { name: "Geometry", exact: true }).click();
  await inspector.getByRole("button", { name: /^Fit view(?: to selection)?$/ }).click();
  await page.waitForFunction((maximumDistance) => {
    const viewport = document.querySelector(".fm-viewport-3d");
    const position = viewport?.getAttribute("data-camera-position")?.trim().split(/\s+/).map(Number);
    const target = viewport?.getAttribute("data-camera-target")?.trim().split(/\s+/).map(Number);
    if (position?.length !== 3 || target?.length !== 3) return false;
    const distance = Math.hypot(...position.map((value, index) => value - target[index]));
    return Number.isFinite(distance) && distance > 0 && distance < maximumDistance;
  }, axisLength * 100, { timeout: 10_000 });
  // Fit frames the scene, not just the Film. OrbitControls applies one
  // 0.95x dolly step per wheel event, independent of the delta magnitude.
  // Wait on a measured decrease in camera distance for each native event.
  const projectedShaftRadius = (diagnostics) => {
    const distance = Math.hypot(...diagnostics.cameraPosition.map(
      (coordinate, axis) => coordinate - diagnostics.cameraTarget[axis]));
    return (axisLength * 0.035 * diagnostics.canvasRect.height) /
      (2 * Math.tan(42 * Math.PI / 360) * distance);
  };
  const minimumShaftRadius = 2;
  let framed = await readViewportProjectionDiagnostics(page);
  const initialRadius = projectedShaftRadius(framed);
  let wheelCount = 0;
  while (projectedShaftRadius(framed) < minimumShaftRadius && wheelCount < 40) {
    const rect = framed.canvasRect;
    const distance = Math.hypot(...framed.cameraPosition.map(
      (coordinate, axis) => coordinate - framed.cameraTarget[axis]));
    await page.mouse.move(rect.left + rect.width / 2, rect.top + rect.height / 2);
    await page.mouse.wheel(0, -100);
    wheelCount += 1;
    await page.waitForFunction((previous) => {
      const viewport = document.querySelector(".fm-viewport-3d");
      const position = viewport?.getAttribute("data-camera-position")?.trim().split(/\s+/).map(Number);
      const target = viewport?.getAttribute("data-camera-target")?.trim().split(/\s+/).map(Number);
      if (position?.length !== 3 || target?.length !== 3) return false;
      return Math.hypot(...position.map((coordinate, axis) => coordinate - target[axis])) <
        previous * 0.99;
    }, distance, { timeout: 5_000 });
    framed = await readViewportProjectionDiagnostics(page);
  }
  assert(projectedShaftRadius(framed) >= minimumShaftRadius,
    `The production X-axis handle is too small for a stable native pointer hit: ` +
      `${initialRadius.toFixed(2)} → ${projectedShaftRadius(framed).toFixed(2)} CSS px after ${wheelCount} steps.`);
  const moveAction = page.locator('button[data-action-id="builder-tool-move"]');
  await moveAction.waitFor({ state: "visible", timeout: 60_000 });
  await moveAction.click();
  await page
    .locator('button[data-action-id="builder-tool-move"][data-active="true"]')
    .waitFor({ state: "visible", timeout: 10_000 });

  // The tool can become active before the camera and gizmo finish rendering.
  // Require a stable projection across painted frames before targeting the shaft.
  await page.waitForFunction(async () => {
    const sample = () => {
      const viewport = document.querySelector(".fm-viewport-3d");
      const canvas = viewport?.querySelector("canvas");
      if (!canvas) return null;
      const { left, top, width, height } = canvas.getBoundingClientRect();
      return JSON.stringify([left, top, width, height, viewport.dataset.cameraPosition,
        viewport.dataset.cameraTarget, viewport.dataset.cameraUp]);
    };
    const before = sample();
    for (let frame = 0; frame < 3; frame += 1) {
      await new Promise((resolve) => requestAnimationFrame(resolve));
      if (!before || sample() !== before) return false;
    }
    return true;
  }, undefined, { timeout: 10_000 });
  const webglBefore = await assertHealthyViewportCanvas(page, "Object move before drag");
  const initialDiagnostics = await readViewportProjectionDiagnostics(page);
  const renderedObjectIds = initialDiagnostics.primitiveObjectIds
    .split(/[\s,]+/)
    .filter(Boolean);
  assert(
    renderedObjectIds.includes("film"),
    "The live viewport diagnostics do not show the Film primitive.",
  );

  const panel = inspector;
  await panel.waitFor({ state: "visible" });
  const panelMarker = "object-move-shared-apply-stability";
  await panel.evaluate((element, marker) => {
    element.dataset.objectMoveStabilityMarker = marker;
  }, panelMarker);
  const panelBaseline = await panel.evaluate((element) => {
    const inspectorRoot = element.closest(".fm-inspector") ?? element;
    const scroller =
      inspectorRoot.querySelector('[data-slot="inspector-scroll"], .fm-inspector__scroll') ??
      inspectorRoot;
    return {
      opacity: getComputedStyle(element).opacity,
      opacityAnimations: element
        .getAnimations({ subtree: true })
        .filter((animation) => {
          const frames = animation.effect?.getKeyframes?.() ?? [];
          return frames.some((frame) => Object.hasOwn(frame, "opacity"));
        }).length,
      scrollTop: scroller?.scrollTop ?? 0,
    };
  });

  const pointerStatsKey = "__FULLMAG_OBJECT_MOVE_R1_POINTER_STATS__";
  const canvas = page.locator(".fm-viewport-3d canvas").first();
  await canvas.evaluate((node, statsKey) => {
    const stats = { nativePointerDowns: 0 };
    // Observe before the production canvas capture handler stops Orbit input.
    // Count only trusted native left-button events targeting this actual canvas.
    document.addEventListener("pointerdown", (event) => {
      if (event.target === node && event.isTrusted && event.button === 0) {
        stats.nativePointerDowns += 1;
      }
    }, true);
    Object.defineProperty(window, statsKey, {
      configurable: true,
      value: stats,
    });
  }, pointerStatsKey);

  const startWorld = [...originalTransform.translation];
  const endWorld = [...originalTransform.translation];
  // The inner half overlaps the primitive, whose pointer handler stops propagation.
  // Hit the exposed outer shaft with native input, then drag from the captured handle.
  startWorld[0] += axisLength * 0.9;
  // Drag the captured shaft inward. Moving outward displaces the next
  // handle toward the bottom edge and can put the pending drag off-canvas.
  endWorld[0] += axisLength * 0.3;
  const startPoint = projectViewportWorldPoint(initialDiagnostics, startWorld);
  const endPoint = projectViewportWorldPoint(initialDiagnostics, endWorld);
  assertProjectedPointInCanvas(initialDiagnostics, startPoint, "X-axis drag start");
  assertProjectedPointInCanvas(initialDiagnostics, endPoint, "X-axis drag end");
  assert(
    Math.hypot(endPoint.x - startPoint.x, endPoint.y - startPoint.y) > 3,
    "The framed native move must exceed the production drag threshold in CSS pixels.",
  );

  const pointerUpRequestStart = fixture.requests.length;
  await page.mouse.move(startPoint.x, startPoint.y);
  await page.mouse.down();
  await page.mouse.move(endPoint.x, endPoint.y, { steps: 8 });
  await page.mouse.up();

  const stagedBanner = inspector.locator(
    '[data-notice-id="pending-object-edit-session"]',
  );
  try {
    await stagedBanner.waitFor({ state: "visible", timeout: 10_000 });
  } catch (error) {
    await page.screenshot({ path: resolve(outputDir, "object-move-staging-failure.png") });
    await writeFile(resolve(outputDir, "object-move-staging-failure.json"), JSON.stringify({
      apiBackend: "mocked v2 fixture",
      initialDiagnostics, startWorld, endWorld, startPoint, endPoint,
      afterDrag: await readViewportProjectionDiagnostics(page),
      pointerStats: await readMovePointerStats(page, pointerStatsKey),
      inspectorText: await inspector.innerText(),
      modelWrites: sessionModelWriteRequests(fixture.requests.slice(pointerUpRequestStart)),
    }, null, 2) + "\n");
    throw error;
  }
  const applyButton = inspector
    .locator('[data-slot="commit-bar-staged-actions"] button')
    .last();
  assert(
    await applyButton.isEnabled(),
    "A real viewport drag did not stage an Inspector draft for the shared Apply action.",
  );
  const pointerStatsAfterDrag = await readMovePointerStats(page, pointerStatsKey);
  assert(
    pointerStatsAfterDrag.nativePointerDowns === 1,
    "The initial move did not dispatch one native pointerdown to the production canvas.",
  );

  await waitForInspectorRequestQuiet(page, fixture);
  const pointerUpModelWrites = sessionModelWriteRequests(
    fixture.requests.slice(pointerUpRequestStart),
  );
  assert(
    pointerUpModelWrites.length === 0 &&
      fixture.geometryMutationBodies.length === 0 &&
      fixture.revision === fixtureSnapshot.revision,
    "Move pointerup wrote to the model before the shared Apply action.",
  );
  const stagedDiagnostics = await readViewportProjectionDiagnostics(page);
  assertCameraPoseStable(initialDiagnostics, stagedDiagnostics, "after local pointerup");

  const stagedScreenshot = "object-move-gesture-staged.png";
  await page.screenshot({ path: resolve(outputDir, stagedScreenshot) });
  screenshotFiles.push(stagedScreenshot);

  fixture.geometryPatchDelayMs = 2_200;
  const applyRequestStart = fixture.requests.length;
  await applyButton.click();
  await waitForFixtureCondition(
    () => fixture.geometryPatchPending && fixture.geometryMutationBodies.length === 1,
    "The shared Apply did not start one pending object-geometry transaction.",
  );
  assert(
    await applyButton.isDisabled(),
    "Apply should remain pending while the fixture delays its transaction acknowledgement.",
  );

  const submittedBody = structuredClone(fixture.geometryMutationBodies.at(-1));
  const submittedTranslation = submittedBody?.transform?.translation;
  assert(
    Array.isArray(submittedTranslation) && submittedTranslation.length === 3,
    "The pending geometry transaction has no complete translation.",
  );
  const pendingDiagnostics = await readViewportProjectionDiagnostics(page);
  const pendingAxisCenterWorld = [
    submittedTranslation[0] + axisLength * 0.9,
    submittedTranslation[1],
    submittedTranslation[2],
  ];
  const pendingAttemptEndWorld = [
    pendingAxisCenterWorld[0] + axisLength * 0.2,
    pendingAxisCenterWorld[1],
    pendingAxisCenterWorld[2],
  ];
  const pendingStartPoint = projectViewportWorldPoint(
    pendingDiagnostics,
    pendingAxisCenterWorld,
  );
  const pendingEndPoint = projectViewportWorldPoint(
    pendingDiagnostics,
    pendingAttemptEndWorld,
  );
  assertProjectedPointInCanvas(pendingDiagnostics, pendingStartPoint, "pending X-axis drag start");
  assertProjectedPointInCanvas(pendingDiagnostics, pendingEndPoint, "pending X-axis drag end");

  const pendingCanvasBefore = "object-move-pending-apply-before-gesture.png";
  const pendingCanvasDuring = "object-move-pending-apply-during-gesture.png";
  await page.mouse.move(pendingEndPoint.x, pendingEndPoint.y);
  await page.waitForTimeout(60);
  const pendingCanvasBeforeBytes = await canvas.screenshot({
    path: resolve(outputDir, pendingCanvasBefore),
  });
  screenshotFiles.push(pendingCanvasBefore);

  await page.mouse.move(pendingStartPoint.x, pendingStartPoint.y);
  await page.mouse.down();
  await page.mouse.move(pendingEndPoint.x, pendingEndPoint.y, { steps: 5 });
  await page.waitForTimeout(80);
  const pendingCanvasDuringBytes = await canvas.screenshot({
    path: resolve(outputDir, pendingCanvasDuring),
  });
  screenshotFiles.push(pendingCanvasDuring);
  await page.mouse.up();

  assert(
    Buffer.compare(pendingCanvasBeforeBytes, pendingCanvasDuringBytes) === 0,
    "A canvas drag during pending Apply changed the production viewport preview.",
  );
  const pointerStatsAfterPendingAttempt = await readMovePointerStats(page, pointerStatsKey);
  assert(
    pointerStatsAfterPendingAttempt.nativePointerDowns ===
      pointerStatsAfterDrag.nativePointerDowns + 1,
    "The pending-Apply attempt did not dispatch a real pointerdown to the production canvas.",
  );
  assert(
    fixture.geometryMutationBodies.length === 1 &&
      sessionModelWriteRequests(fixture.requests.slice(applyRequestStart)).length === 1,
    "A gesture during pending Apply produced an additional model write.",
  );

  const pendingScreenshot = "object-move-pending-apply.png";
  await page.screenshot({ path: resolve(outputDir, pendingScreenshot) });
  screenshotFiles.push(pendingScreenshot);

  await page.waitForFunction(
    () => {
      const commitBar = document.querySelector('[data-slot="inspector-commit-bar"]');
      const pendingNotice = document.querySelector('[data-notice-id="pending-object-edit-session"]');
      return commitBar?.getAttribute("data-tone") === "applied" || !pendingNotice;
    },
    undefined,
    { timeout: 10_000 },
  );
  fixture.geometryPatchDelayMs = 0;

  const geometryBodies = fixture.geometryMutationBodies;
  const modelWritesAfterApply = sessionModelWriteRequests(
    fixture.requests.slice(requestStart),
  );
  assert(
    geometryBodies.length === 1 &&
      modelWritesAfterApply.length === 1 &&
      modelWritesAfterApply[0] === "POST /v2/sessions/current/model/transactions",
    "Shared Apply must send exactly one model transaction: " +
      JSON.stringify({ geometryBodies: geometryBodies.length, modelWritesAfterApply }),
  );
  const body = geometryBodies[0];
  const currentObject = fixture.scene.objects.find((candidate) => candidate.id === "film");
  assert(
    body.kind === "patch_object_geometry" &&
      body.object_id === "film" &&
      body.base_revision === fixtureSnapshot.revision,
    "Shared Apply did not submit patch_object_geometry for Film at the captured base revision.",
  );
  assert(
    body.geometry?.geometry_kind === object.geometry.geometry_kind &&
      JSON.stringify(body.geometry?.geometry_params) ===
        JSON.stringify(object.geometry.geometry_params),
    "A move gesture unexpectedly changed the object's canonical geometry.",
  );
  const transformArrays = {
    pivot: body.transform?.pivot,
    rotation_quat: body.transform?.rotation_quat,
    scale: body.transform?.scale,
    translation: body.transform?.translation,
  };
  const expectedTransformLengths = {
    pivot: 3,
    rotation_quat: 4,
    scale: 3,
    translation: 3,
  };
  for (const [field, length] of Object.entries(expectedTransformLengths)) {
    const values = transformArrays[field];
    assert(
      Array.isArray(values) &&
        values.length === length &&
        values.every(Number.isFinite),
      "Shared Apply omitted finite full-transform field " + field + ".",
    );
  }
  assert(
    Math.abs(body.transform.translation[0] - originalTransform.translation[0]) > 1e-12 &&
      body.transform.translation[1] === originalTransform.translation[1] &&
      body.transform.translation[2] === originalTransform.translation[2],
    "The real X-axis drag did not update only the staged X translation.",
  );
  assert(
    currentObject &&
      JSON.stringify(currentObject.geometry) === JSON.stringify(body.geometry) &&
      JSON.stringify(currentObject.transform) === JSON.stringify(body.transform) &&
      fixture.scene.revision === fixtureSnapshot.revision + 1 &&
      fixture.revision === fixtureSnapshot.revision + 1 &&
      fixture.manifest.source_scene_revision === fixture.revision,
    "The mock Apply acknowledgement did not echo one complete object update and revision.",
  );
  assert(
    (await panel.getAttribute("data-object-move-stability-marker")) === panelMarker,
    "The Object Inspector panel remounted during geometry Apply acknowledgement.",
  );
  const panelAfterApply = await panel.evaluate((element) => {
    const inspectorRoot = element.closest(".fm-inspector") ?? element;
    const scroller =
      inspectorRoot.querySelector('[data-slot="inspector-scroll"], .fm-inspector__scroll') ??
      inspectorRoot;
    return {
      opacity: getComputedStyle(element).opacity,
      opacityAnimations: element
        .getAnimations({ subtree: true })
        .filter((animation) => {
          const frames = animation.effect?.getKeyframes?.() ?? [];
          return frames.some((frame) => Object.hasOwn(frame, "opacity"));
        }).length,
      scrollTop: scroller?.scrollTop ?? 0,
    };
  });
  assert(
    panelAfterApply.opacity === panelBaseline.opacity &&
      panelAfterApply.opacityAnimations === 0 &&
      Math.abs(panelAfterApply.scrollTop - panelBaseline.scrollTop) <= 1,
    "Object geometry acknowledgement changed Inspector opacity, animated opacity, or scroll position.",
  );
  assert(
    await applyButton.evaluate((button) => button.disabled),
    "The acknowledged placement should leave the shared Apply action clean.",
  );
  const webglAfter = await assertHealthyViewportCanvas(page, "Object move after Apply");
  const appliedScreenshot = "object-move-gesture-applied.png";
  await page.screenshot({ path: resolve(outputDir, appliedScreenshot) });
  screenshotFiles.push(appliedScreenshot);

  const proof = {
    apiBackend: "intercepted v2 fixture; mocked API only",
    realBackendQualification: false,
    path: "Playwright mouse input on the production .fm-viewport-3d canvas and MoveObjectGizmo",
    viewportDiagnostics: {
      cameraPosition: initialDiagnostics.cameraPosition,
      cameraProjection: initialDiagnostics.cameraProjection,
      cameraTarget: initialDiagnostics.cameraTarget,
      cameraUp: initialDiagnostics.cameraUp,
      canvasRectCssPixels: initialDiagnostics.canvasRect,
      perspectiveFovDegrees: 42,
      viewportBounds: initialDiagnostics.viewportBounds,
      primitiveObjectIds: renderedObjectIds,
      xAxisStartCssPixels: startPoint,
      xAxisEndCssPixels: endPoint,
    },
    webgl: {
      before: webglBefore,
      after: webglAfter,
    },
    pointerUp: {
      nativeCanvasPointerDowns: pointerStatsAfterDrag.nativePointerDowns,
      modelWrites: pointerUpModelWrites,
      stagedInspectorBanner: true,
      sharedApplyEnabled: true,
    },
    pendingApplyGesture: {
      nativeCanvasPointerDowns: pointerStatsAfterPendingAttempt.nativePointerDowns,
      canvasPreviewUnchanged: true,
      additionalModelWrites: 0,
      pendingAxisStartCssPixels: pendingStartPoint,
      pendingAxisEndCssPixels: pendingEndPoint,
    },
    sharedApply: {
      transactionCount: geometryBodies.length,
      transactionKind: body.kind,
      objectId: body.object_id,
      baseRevision: body.base_revision,
      committedRevision: fixture.revision,
      geometryKind: body.geometry.geometry_kind,
      transformFields: Object.keys(transformArrays),
      translation: body.transform.translation,
      inspectorPanelStable: true,
      objectAndAirboxStability: "covered by the existing Object and Airbox mutation regression in this smoke",
    },
    screenshots: [
      stagedScreenshot,
      pendingCanvasBefore,
      pendingCanvasDuring,
      pendingScreenshot,
      appliedScreenshot,
    ],
    reportFile: "object-move-gesture-proof.json",
  };

  fixture.manifest = fixtureSnapshot.manifest;
  fixture.revision = fixtureSnapshot.revision;
  fixture.scene = fixtureSnapshot.scene;
  fixture.visualization = fixtureSnapshot.visualization;
  fixture.geometryPatchPending = false;
  fixture.geometryPatchDelayMs = 0;
  fixture.geometryMutationBodies.length = 0;
  fixture.requestCounts.clear();
  const geometryTab = page.locator('#fm-ribbon-tab-geometry[aria-selected="true"]');
  await geometryTab.waitFor({ state: "visible", timeout: 30_000 });
  await page.waitForURL((url) => url.searchParams.get("context") === "geometry");
  await page.reload({ waitUntil: "domcontentloaded", timeout: 60_000 });
  await waitForPresentedWorkspace(page);
  await geometryTab.waitFor({ state: "visible", timeout: 30_000 });
  assert(new URL(page.url()).searchParams.get("context") === "geometry",
    "Object move reload lost the Geometry ribbon tab address.");
  await inspector.waitFor({ state: "visible", timeout: 30_000 });
  return proof;
}

function sessionModelWriteRequests(entries) {
  return entries.filter((entry) =>
    /^(?:POST|PATCH|PUT|DELETE) \/v2\/sessions\/current\/model(?:\/|$)/.test(entry) &&
      entry !== "POST /v2/sessions/current/model/script/analyze" &&
      entry !== "POST /v2/sessions/current/model/script/patch",
  );
}

async function waitForFixtureCondition(predicate, message, timeoutMs = 5_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await new Promise((resolveDelay) => setTimeout(resolveDelay, 20));
  }
  throw new Error(message);
}

async function readMovePointerStats(page, statsKey) {
  return page.evaluate((key) => {
    return { ...window[key] };
  }, statsKey);
}

async function readViewportProjectionDiagnostics(page) {
  const viewport = page.locator(".fm-viewport-3d");
  await viewport.waitFor({ state: "visible", timeout: 60_000 });
  const diagnostics = await viewport.evaluate((section) => {
    const canvas = section.querySelector("canvas");
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();
    return {
      cameraPosition: section.getAttribute("data-camera-position"),
      cameraProjection: section.getAttribute("data-camera-projection"),
      cameraTarget: section.getAttribute("data-camera-target"),
      cameraUp: section.getAttribute("data-camera-up"),
      primitiveObjectIds: section.getAttribute("data-primitive-object-ids") ?? "",
      viewportBounds: section.getAttribute("data-viewport-bounds") ?? "",
      canvasRect: {
        bottom: rect.bottom,
        height: rect.height,
        left: rect.left,
        right: rect.right,
        top: rect.top,
        width: rect.width,
      },
    };
  });
  assert(diagnostics, "The production viewport did not expose its canvas and projection diagnostics.");
  assert(
    diagnostics.cameraProjection === "perspective",
    "The deterministic Inspector fixture requires the production perspective camera.",
  );
  return {
    ...diagnostics,
    cameraPosition: parseViewportVector(diagnostics.cameraPosition, "camera position"),
    cameraTarget: parseViewportVector(diagnostics.cameraTarget, "camera target"),
    cameraUp: parseViewportVector(diagnostics.cameraUp, "camera up"),
  };
}

function parseViewportVector(value, label) {
  const vector = String(value ?? "")
    .trim()
    .split(/\s+/)
    .map(Number);
  assert(
    vector.length === 3 && vector.every(Number.isFinite),
    "Invalid " + label + " viewport diagnostic: " + String(value),
  );
  return vector;
}

function projectViewportWorldPoint(diagnostics, point) {
  const rect = diagnostics.canvasRect;
  const camera = new PerspectiveCamera(42, rect.width / rect.height, 0.1, 1000);
  camera.position.fromArray(diagnostics.cameraPosition);
  camera.up.fromArray(diagnostics.cameraUp);
  camera.lookAt(new Vector3(...diagnostics.cameraTarget));
  camera.updateProjectionMatrix();
  camera.updateMatrixWorld(true);
  const projected = new Vector3(...point).project(camera);
  return {
    x: rect.left + ((projected.x + 1) * rect.width) / 2,
    y: rect.top + ((1 - projected.y) * rect.height) / 2,
  };
}

function assertProjectedPointInCanvas(diagnostics, point, label) {
  const rect = diagnostics.canvasRect;
  assert(
    point.x > rect.left + 1 &&
      point.x < rect.right - 1 &&
      point.y > rect.top + 1 &&
      point.y < rect.bottom - 1,
    label + " is outside the live viewport canvas: " + JSON.stringify({ point, rect }),
  );
}

function assertCameraPoseStable(before, after, label) {
  const fields = ["cameraPosition", "cameraTarget", "cameraUp"];
  for (const field of fields) {
    const first = before[field];
    const second = after[field];
    assert(
      first.every((value, index) => Math.abs(value - second[index]) <= 1e-12),
      "The production camera changed " + field + " " + label + ".",
    );
  }
}

async function qualifyMagneticTextureMutationStability(page, inspector, fixture) {
  const fixtureSnapshot = structuredClone({
    manifest: fixture.manifest,
    revision: fixture.revision,
    scene: fixture.scene,
    visualization: fixture.visualization,
  });
  const nodeId = "model:object:film:magnetic-texture";
  await selectInspectorNode(page, inspector, nodeId, {
    owner: "object-magnetic-texture",
    label: "Vortex wall texture",
  });
  const panel = inspector;
  await panel.waitFor({ state: "visible" });
  const presetTile = panel.locator('[data-preset-tile="vortex_wall"]');
  const unrelatedControl = panel.locator('input[aria-label="Name"]');
  const saveButton = inspector
    .locator('[data-slot="commit-bar-staged-actions"] button')
    .last();
  await presetTile.click();
  await unrelatedControl.fill("Vortex wall browser regression");

  const identity = "object-magnetic-texture-mutation-stability";
  const baseline = await panel.evaluate((element, marker) => {
    element.dataset.mutationStabilityMarker = marker;
    const inspectorRoot = element.closest(".fm-inspector") ?? element;
    const scroller =
      inspectorRoot.querySelector('[data-slot="inspector-scroll"], .fm-inspector__scroll') ??
      inspectorRoot;
    if (scroller) scroller.scrollTop = Math.min(80, scroller.scrollHeight - scroller.clientHeight);
    for (const entry of performance
      .getEntriesByType("measure")
      .filter((entry) => entry.name.startsWith("fullmag.react.render.InspectorModule"))) {
      performance.clearMeasures(entry.name);
    }
    return {
      opacity: getComputedStyle(element).opacity,
      measuredAt: performance.now(),
      scrollTop: scroller?.scrollTop ?? 0,
    };
  }, identity);
  await page.evaluate(() => {
    const trace = window.__FULLMAG_INSPECTOR_COMMIT_TRACE__;
    if (trace) { trace.commits = []; trace.dropped = 0; trace.errors = 0; }
  });
  await page.waitForTimeout(1_100);
  const requestStart = fixture.requests.length;
  fixture.texturePatchDelayMs = 180;
  await unrelatedControl.focus();
  await page.evaluate(() => {
    for (const entry of performance
      .getEntriesByType("measure")
      .filter((entry) => entry.name.startsWith("fullmag.react.render.InspectorModule"))) {
      performance.clearMeasures(entry.name);
    }
  });
  await saveButton.evaluate((button) => button.click());
  await page.waitForTimeout(40);

  const duringMutation = await panel.evaluate((element) => {
    const inspectorRoot = element.closest(".fm-inspector") ?? element;
    const scroller =
      inspectorRoot.querySelector('[data-slot="inspector-scroll"], .fm-inspector__scroll') ??
      inspectorRoot;
    const opacityAnimations = element
      .getAnimations({ subtree: true })
      .filter((animation) => {
        const frames = animation.effect?.getKeyframes?.() ?? [];
        return frames.some((frame) => Object.hasOwn(frame, "opacity"));
      });
    return {
      connected: element.isConnected,
      focusedLabel:
        document.activeElement?.getAttribute("aria-label") ??
        document.activeElement?.textContent?.trim() ??
        null,
      marker: element.dataset.mutationStabilityMarker,
      opacity: getComputedStyle(element).opacity,
      opacityAnimations: opacityAnimations.length,
      scrollTop: scroller?.scrollTop ?? 0,
    };
  });
  assert(
    duringMutation.connected && duringMutation.marker === identity,
    "Magnetic Texture Inspector remounted during mutation.",
  );
  assert(
    !(await unrelatedControl.isDisabled()),
    "Magnetic Texture: unrelated Asset label control was disabled during mutation.",
  );
  assert(
    duringMutation.opacity === baseline.opacity && duringMutation.opacityAnimations === 0,
    "Magnetic Texture mutation changed Inspector opacity or started an opacity animation.",
  );
  assert(
    Math.abs(duringMutation.scrollTop - baseline.scrollTop) <= 1,
    "Magnetic Texture mutation changed Inspector scroll position.",
  );
  assert(
    duringMutation.focusedLabel === "Name",
    "Magnetic Texture mutation lost control focus.",
  );

  try {
    await page.waitForFunction(
      () => document.querySelector(".fm-inspector")?.textContent?.includes(
        "Magnetic texture applied. Initial magnetization is pending.",
      ),
      undefined,
      { timeout: 5_000 },
    );
  } catch (error) {
    const panelText = await panel.textContent();
    throw new Error(
      `Magnetic Texture save did not acknowledge. Requests: ${JSON.stringify(fixture.requests.slice(requestStart))}. ` +
      `Unknown mutations: ${JSON.stringify(fixture.unknownMutationPaths)}. Panel: ${JSON.stringify(panelText)}. ${error}`,
    );
  }
  assert(
    (await panel.getAttribute("data-mutation-stability-marker")) === identity,
    "Magnetic Texture Inspector remounted after mutation ACK.",
  );
  const evidence = await panel.evaluate((element) => {
    const inspectorRoot = element.closest(".fm-inspector") ?? element;
    const scroller =
      inspectorRoot.querySelector('[data-slot="inspector-scroll"], .fm-inspector__scroll') ??
      inspectorRoot;
    return {
      focusedLabel: document.activeElement?.getAttribute("aria-label") ?? null,
      opacity: getComputedStyle(element).opacity,
      opacityAnimations: element
        .getAnimations({ subtree: true })
        .filter((animation) => {
          const frames = animation.effect?.getKeyframes?.() ?? [];
          return frames.some((frame) => Object.hasOwn(frame, "opacity"));
        }).length,
      renderCount: performance
        .getEntriesByType("measure")
        .filter((entry) => entry.name.startsWith("fullmag.react.render.InspectorModule")).length,
      renderMeasures: performance
        .getEntriesByType("measure")
        .filter((entry) => entry.name.startsWith("fullmag.react.render.InspectorModule"))
        .slice(-32)
        .map((entry) => ({ name: entry.name, startTime: entry.startTime, duration: entry.duration })),
      measuredAt: performance.now(),
      commitTrace: window.__FULLMAG_INSPECTOR_COMMIT_TRACE__ ?? null,
      scrollTop: scroller?.scrollTop ?? 0,
    };
  });
  const mutationRequests = fixture.requests.slice(requestStart);
  const actionRequestCount = countInspectorActionRequests(mutationRequests);
  await writeFile(resolve(outputDir, "magnetic-texture-mutation-evidence.json"),
    JSON.stringify({ baseline, duringMutation, evidence, actionRequestCount,
      requests: mutationRequests.slice(0, 32) }, null, 2));
  assert(evidence.opacity === baseline.opacity && evidence.opacityAnimations === 0,
    "Magnetic Texture mutation changed Inspector opacity after ACK.");
  assert(Math.abs(evidence.scrollTop - baseline.scrollTop) <= 1,
    "Magnetic Texture mutation changed Inspector scroll position after ACK.");
  assert(evidence.focusedLabel === "Name",
    "Magnetic Texture mutation lost control focus after ACK.");
  assert(evidence.renderCount <= 6,
    `Magnetic Texture render count exceeded budget: ${evidence.renderCount}.`);
  assert(
    fixture.manifest.source_scene_revision === fixtureSnapshot.manifest.source_scene_revision &&
      fixture.manifest.validated_for_scene_revision === fixture.revision,
    "Magnetic texture Apply must retain the mesh build and advance its scene validation.",
  );
  assert(actionRequestCount <= 14,
    `Magnetic texture request budget exceeded (${actionRequestCount}): ${JSON.stringify(mutationRequests)}.`);
  assert(!mutationRequests.includes("GET /v2/sessions/current/workspace/limit-approvals"),
    "Editing Magnetic Texture refreshed budget approvals for the existing idle run.");
  assert(!mutationRequests.some((entry) => entry.includes("/data/fields/m/samples/vector")),
    "Viewport requested magnetization vectors while the applied initial state was pending.");
  const transactionMutationCount = mutationRequests.filter(
    (entry) => entry === "POST /v2/sessions/current/model/transactions",
  ).length;
  const syncMutationCount = mutationRequests.filter(
    (entry) => entry === "POST /v2/sessions/current/model/syncs",
  ).length;
  assert(
    transactionMutationCount === 1 && syncMutationCount === 1,
    `Magnetic texture request budget did not contain exactly one model transaction and sync: ${JSON.stringify(mutationRequests)}.`,
  );
  fixture.texturePatchDelayMs = 0;
  fixture.textureInitialStatePending = false;
  fixture.manifest = fixtureSnapshot.manifest;
  fixture.revision = fixtureSnapshot.revision;
  fixture.scene = fixtureSnapshot.scene;
  fixture.visualization = fixtureSnapshot.visualization;
  await reloadInspectorDocument(page, fixture, {
    waitUntil: "domcontentloaded",
    timeout: 60_000,
  }, "texture-mutation-reset");
  await page.locator(".fm-inspector:visible").waitFor({ state: "visible", timeout: 60_000 });
  const resetBrowserErrors = await classifyInspectorBrowserErrors();
  assert(
    resetBrowserErrors.unexpected404Responses.length === 0 &&
      resetBrowserErrors.optional404ConsoleErrors.length ===
        resetBrowserErrors.optional404Responses.length,
    `Unexpected optional 404 response/console evidence before fixture reset: ${JSON.stringify({
      console404Errors: resetBrowserErrors.optional404ConsoleErrors,
      expectedResponses: resetBrowserErrors.optional404Responses,
      unexpectedResponses: resetBrowserErrors.unexpected404Responses,
      all404Responses: notFoundResponses,
    })}`,
  );
  assert(
    resetBrowserErrors.unexpectedBrowserErrors.length === 0,
    `Unexpected browser errors before fixture reset: ${resetBrowserErrors.unexpectedBrowserErrors.join("\n")}`,
  );
  optionalResponseAbsenceProof.push(
    optionalResponseAbsenceSummary(resetBrowserErrors),
  );
  consoleErrors.length = 0;
  consoleErrorEvents.length = 0;
  notFoundResponses.length = 0;
  notFoundResponseEvidence.length = 0;
  notFoundResponseEvidenceTasks.length = 0;
}

// CameraRegistryController uses an 8s idle flush. Let earlier viewport work
// settle before measuring the physics action, validating every camera payload.
// The guard itself still rejects every mutation except the existing read-only
// client acknowledgement and script analysis requests.
async function waitForPhysicsGuardViewportIdle(page, fixture) {
  const requestStart = fixture.requests.length;
  const bodyStart = fixture.visualizationMutationBodies.length;
  const deadline = Date.now() + 30_000;
  let quietSince = Date.now();
  let previousPatchCount = 0;
  while (Date.now() < deadline) {
    const mutations = fixture.requests.slice(requestStart)
      .filter((request) => /^(PATCH|POST|PUT|DELETE) /.test(request));
    const cameraRequests = mutations.filter((request) =>
      request === "PATCH /v2/sessions/current/visualization/state");
    const unexpected = mutations.filter((request) =>
      request !== "PATCH /v2/sessions/current/visualization/state" &&
      request !== "POST /v2/sessions/current/visualization/client-acks" &&
      request !== "POST /v2/sessions/current/model/script/analyze");
    const bodies = fixture.visualizationMutationBodies.slice(bodyStart);
    assert(unexpected.length === 0, `Unexpected mutation before physics guard: ${JSON.stringify(unexpected)}.`);
    assert(bodies.length === cameraRequests.length && bodies.every(isInspectorCameraPersistencePatch),
      `Non-camera or invalid visualization mutation before physics guard: ${JSON.stringify(bodies)}.`);
    if (cameraRequests.length !== previousPatchCount) {
      previousPatchCount = cameraRequests.length;
      quietSince = Date.now();
    }
    if (Date.now() - quietSince >= 8_500) return;
    await page.waitForTimeout(100);
  }
  throw new Error("Viewport did not become idle before the physics guard.");
}

async function stageConflictingPhysicsTerm(page, inspector, fixture, conflictMessage, label) {
  const section = inspector.locator('[data-section-id="physics-module-params"]');
  const sectionTrigger = section.getByRole("button", {
    name: "Interaction parameters",
    exact: true,
  });
  await sectionTrigger.waitFor({ state: "visible", timeout: 30_000 });
  if ((await sectionTrigger.getAttribute("aria-expanded")) !== "true") {
    await sectionTrigger.click();
  }

  const enableTerm = section.getByRole("switch", {
    name: "Enable Hamiltonian term",
    exact: true,
  });
  await enableTerm.waitFor({ state: "visible", timeout: 30_000 });
  assert(
    (await enableTerm.getAttribute("aria-checked")) === "false",
    `${label} must start disabled in the fixture.`,
  );

  await waitForPhysicsGuardViewportIdle(page, fixture);
  const requestStart = fixture.requests.length;
  const bodyStart = fixture.visualizationMutationBodies.length;
  await enableTerm.click();
  await inspector.getByText(conflictMessage).first().waitFor({ state: "visible", timeout: 5_000 });
  assert(
    (await enableTerm.getAttribute("aria-checked")) === "true",
    `${label} did not stage an enabled draft.`,
  );
  const stagedApply = inspector
    .locator('[data-slot="commit-bar-staged-actions"]')
    .getByRole("button", { name: /^Apply(?:\s|$)/ });
  await stagedApply.waitFor({ state: "visible", timeout: 5_000 });
  assert(
    await stagedApply.isDisabled(),
    `${label} must lock Apply while the DMI scopes conflict.`,
  );
  return { requestStart, bodyStart };
}

async function qualifyPhysicsScopeExclusivity(page, inspector, fixture) {
  fixture.physicsGuardEnabled = true;
  await reloadInspectorDocument(page, fixture, {
    waitUntil: "domcontentloaded",
    timeout: 60_000,
  }, "physics-guard-entry");
  await inspector.waitFor({ state: "visible", timeout: 30_000 });

  const objectDmiNodeId = "model:object:film:physics:interfacial_dmi";
  const globalRotatedNodeId = "model:physics:rotated_interfacial_dmi";

  // The ribbon command is the canonical producer of global interaction
  // selections (model:physics:${interactionId}); exercise that route rather
  // than fabricating a tree row for a global term.
  await page.getByRole("tab", { name: "Physics", exact: true }).click();
  const globalPhysics = page.locator('button[data-action-id="physics-global"]');
  await globalPhysics.waitFor({ state: "visible", timeout: 60_000 });
  await globalPhysics.click();
  const globalRotatedItem = page.getByRole("menuitem", {
    name: "Rotated interfacial DMI",
    exact: true,
  });
  await globalRotatedItem.waitFor({ state: "visible", timeout: 60_000 });
  await globalRotatedItem.click();
  await page.waitForFunction(
    (expectedNodeId) => {
      const inspector = document.querySelector(".fm-inspector");
      const owner = inspector?.getAttribute("data-inspector-owner");
      if (owner !== "physics-graph-module" && owner !== "physics-interaction") return false;
      const metaMatch = Array.from(
        inspector.querySelectorAll(".fm-inspector__metadata-item dd"),
      ).some(
        (node) =>
          (node.getAttribute("data-metadata-value") ??
            node.getAttribute("title") ??
            node.textContent?.trim()) === expectedNodeId,
      );
      if (metaMatch) return true;
      const title = inspector.querySelector(".fm-inspector__title")?.textContent?.trim() ?? "";
      return /Rotated interfacial DMI/i.test(title);
    },
    globalRotatedNodeId,
    { timeout: 60_000 },
  );

  const { requestStart, bodyStart } = await stageConflictingPhysicsTerm(
    page,
    inspector,
    fixture,
    /Rotated interfacial DMI conflicts with active object-scoped interfacial_dmi/,
    "Rotated interfacial DMI",
  );
  await page.waitForTimeout(200);
  // Client acknowledgements and script analysis do not author physics.
  const guardRequests = fixture.requests
    .slice(requestStart)
    .filter((request) => /^(PATCH|POST|PUT|DELETE) /.test(request) &&
      request !== "POST /v2/sessions/current/visualization/client-acks" &&
      request !== "POST /v2/sessions/current/model/script/analyze");
  assert(
    guardRequests.length === 0,
    `Rotated DMI guard emitted a mutation: ${JSON.stringify(guardRequests)}; visualization payloads: ${JSON.stringify(fixture.visualizationMutationBodies.slice(bodyStart))}.`,
  );
  assert(
    fixture.scene.study.rotated_interfacial_dmi === undefined,
    "Rotated DMI guard changed the fixture study without an API transaction.",
  );

  const object = fixture.scene.objects[0];
  const objectDmi = object.physics_stack.find(
    (entry) => entry.kind === "interfacial_dmi",
  );
  assert(objectDmi, "Physics guard fixture lost its interfacial DMI entry.");
  objectDmi.enabled = false;
  fixture.scene.study.rotated_interfacial_dmi = -0.003;

  await reloadInspectorDocument(page, fixture, {
    waitUntil: "domcontentloaded",
    timeout: 60_000,
  }, "physics-guard-recovery");
  await inspector.waitFor({ state: "visible", timeout: 30_000 });
  await expandInspectorNode(page, "model:objects");
  await expandInspectorNode(page, "model:object:film");
  await expandInspectorNode(page, "model:object:film:physics");
  await selectInspectorNode(page, inspector, objectDmiNodeId, {
    owner: "physics-graph-module",
    label: "Object interfacial DMI recovery",
  });
  const { requestStart: inverseRequestStart, bodyStart: inverseBodyStart } = await stageConflictingPhysicsTerm(
    page,
    inspector,
    fixture,
    /Object-scoped interfacial_dmi conflicts with active study-level rotated interfacial DMI/,
    "Object-scoped interfacial DMI",
  );
  await page.waitForTimeout(200);
  const inverseRequests = fixture.requests
    .slice(inverseRequestStart)
    .filter((request) => /^(PATCH|POST|PUT|DELETE) /.test(request) &&
      request !== "POST /v2/sessions/current/visualization/client-acks" &&
      request !== "POST /v2/sessions/current/model/script/analyze");
  assert(
    inverseRequests.length === 0,
    `Object DMI inverse guard emitted a mutation: ${JSON.stringify(inverseRequests)}; visualization payloads: ${JSON.stringify(fixture.visualizationMutationBodies.slice(inverseBodyStart))}.`,
  );
  assert(
    objectDmi.enabled === false,
    "Object DMI inverse guard changed the fixture without an API transaction.",
  );
}

async function qualifyInspectorRoutingMatrix(page, inspector, screenshotFiles, fixture) {
  await selectInspectorNode(page, inspector, "model:airbox:visualization", {
    owner: "airbox-visualization",
    label: "Airbox",
  });
  await selectInspectorNode(page, inspector, "model:object:film:visualization", {
    owner: "object-visualization",
    label: "Film",
  });
  await selectInspectorNode(page, inspector, "model:mesh:unassigned:orphan-part", {
    owner: "mesh-unassigned-part",
    label: "Orphan Mesh Part",
  });

  await openResultsExplorerTab(page);
  const resultRootId = "results:run:inspector-run";
  const resonanceRootId = `${resultRootId}:resonance`;
  const drivenStageId = `${resonanceRootId}:stage:frequency-response:driven_response`;
  await expandInspectorNode(page, resultRootId);
  await expandInspectorNode(page, resonanceRootId);
  await expandInspectorNode(page, drivenStageId);

  const responseSweepNode = page.locator(
    `[data-node-id="${drivenStageId}:frequency-points"]`,
  );
  await responseSweepNode.waitFor({ state: "visible", timeout: 60_000 });
  await responseSweepNode.click();
  await page.waitForFunction(
    () =>
      document.querySelector(".fm-inspector")?.getAttribute("data-inspector-owner") ===
      "frequency-domain-results-resonance-driven-spectrum",
    { timeout: 60_000 },
  );
  await inspector
    .getByRole("heading", { exact: true, level: 2, name: "Frequency Points" })
    .waitFor();
  const frequencyPointsScreenshot = "physics-first-frequency-points-416.png";
  await inspector.screenshot({ path: resolve(outputDir, frequencyPointsScreenshot) });
  screenshotFiles.push(frequencyPointsScreenshot);
  const responsePointPlotButton = inspector.getByRole("button", {
    name: /Plot this response field with phase-rotated real display at 12\.5 GHz/,
  }).first();
  await responsePointPlotButton.focus();
  await responsePointPlotButton.press("Space");
  const inspectorViewport = inspector.locator(
    '[data-slot="inspector-scroll"], .fm-inspector__scroll, .fm-scroll-area__viewport',
  ).first();
  await inspectorViewport.evaluate((element) => element.scrollTo({ top: element.scrollHeight }));
  assert(
    await inspectorViewport.evaluate((element) => element.scrollTop > 0),
    "Inspector fixture did not create a non-zero scroll position.",
  );

  const responseFieldsNode = page.locator(
    `[data-node-id="${drivenStageId}:response-fields"]`,
  );
  await responseFieldsNode.waitFor({ state: "visible", timeout: 60_000 });
  await responseFieldsNode.click();
  await page.waitForFunction(
    () =>
      document.querySelector(".fm-inspector")?.getAttribute("data-inspector-owner") ===
      "frequency-domain-results-resonance-driven-fields",
    { timeout: 60_000 },
  );
  await inspector
    .getByRole("heading", { exact: true, level: 2, name: "Response Fields" })
    .waitFor();
  assert(
    await inspectorViewport.evaluate((element) => element.scrollTop === 0),
    "Inspector did not reset scroll position after selecting a new physics result.",
  );
  const responseFieldsScreenshot = "physics-first-response-fields-416.png";
  await inspector.screenshot({ path: resolve(outputDir, responseFieldsScreenshot) });
  screenshotFiles.push(responseFieldsScreenshot);
  const plotButton = inspector.getByRole("button", {
    name: /Plot this response field with phase-rotated real display at 12\.5 GHz/,
  });
  await plotButton.waitFor({ state: "visible", timeout: 60_000 });
  assert(await plotButton.isEnabled(), "Mode visualization Plot 3D action is disabled.");
  await plotButton.focus();
  await plotButton.press("Enter");

  const modelTab = page
    .locator('.fm-side-rail[data-side="left"] [data-rail-item="model"]');
  if ((await modelTab.getAttribute("data-active")) !== "true") await modelTab.click();
  await expandInspectorNode(page, "model:objects");
  await expandInspectorNode(page, "model:object:film");
  await openActiveModeVisualizationInspector(page, inspector, {
    nodeId: "model:object:film:visualization:mode-visualization",
    owner: "object-mode-visualization-overview",
    label: "Film",
  });
  await assertHealthyViewportCanvas(page, "mode visualization");
  const phaseSlider = inspector.getByRole("slider", {
    name: "Mode visualization phase slider",
  });
  await phaseSlider.focus();
  await phaseSlider.press("ArrowRight");
  const playPhase = inspector.getByRole("button", {
    name: "Play mode phase animation",
  });
  await playPhase.focus();
  await playPhase.press("Enter");
  try {
    await inspector.getByRole("button", { name: "Pause mode phase animation" }).waitFor();
  } catch (error) {
    const modeStatus = await inspector.locator('[role="status"]').allTextContents();
    const phaseButtons = await inspector.locator('[aria-label*="mode phase"]').evaluateAll((elements) =>
      elements.map((element) => ({
        ariaLabel: element.getAttribute("aria-label"),
        disabled: element.hasAttribute("disabled"),
      })),
    );
    throw new Error(
      `Mode phase animation did not activate. Status: ${JSON.stringify(modeStatus)}. Controls: ${JSON.stringify(phaseButtons)}. Metadata requests: ${JSON.stringify(fixture.requests.filter((entry) => entry.includes("/meta")))}. Recent fixture requests: ${JSON.stringify(fixture.requests.slice(-30))}. ${error}`,
    );
  }
  const loopPhase = inspector.getByRole("button", {
    name: "Loop mode phase animation",
  });
  assert(
    (await loopPhase.getAttribute("aria-pressed")) === "true",
    "Mode phase animation is not loop-enabled by default.",
  );
  await loopPhase.click();
  assert(
    (await loopPhase.getAttribute("aria-pressed")) === "false",
    "Mode phase animation loop toggle did not update.",
  );
  const modeViewScreenshot = "mode-visualization-phase-controls-416.png";
  await inspector.screenshot({ path: resolve(outputDir, modeViewScreenshot) });
  screenshotFiles.push(modeViewScreenshot);
  assert(
    await inspector.evaluate((element) => element.scrollWidth <= element.clientWidth),
    "Mode visualization Inspector has horizontal overflow.",
  );

  await selectInspectorNode(page, inspector, "model:object:film:visualization", {
    owner: "object-visualization",
    label: "Film after mode return",
  });
  await assertHealthyViewportCanvas(page, "return to object viewport");
  await qualifyModalDispersionAndPostprocessing(page, inspector, screenshotFiles, fixture);
}

async function qualifyInspectorResonanceLeafRouting(browser, workspaceUrl, outputDir) {
  const proofFile = "analysis-resonance-leaf-routing-proof.json";
  const cases = [
    {
      id: "modal-mode-field",
      analysisProduct: "modal_eigen",
      modalResonanceQualification: true,
      studyProduct: "modal_eigen",
      stageId: "eigen-dispersion",
      kind: "results.resonance.modal.mode",
      suffix: "modes",
      childGroup: "modes",
      fieldSource: "eigen-mode",
      fieldId: "analysis:eigen:sample-0000:mode-0002",
      owner: "frequency-domain-results-resonance-modal-mode",
      heading: /^Mode 3 · 12\.50\s*GHz(?:\s*·\s*.*)?$/,
      label: "Modal eigenmode field",
    },
    {
      id: "modal-rf-coupling",
      analysisProduct: "modal_eigen",
      modalResonanceQualification: true,
      studyProduct: "modal_eigen",
      stageId: "eigen-dispersion",
      kind: "results.resonance.modal.coupling",
      suffix: "rf-coupling",
      owner: "frequency-domain-results-resonance-modal-coupling",
      heading: "RF Coupling / FMR Activity",
      label: "Modal RF coupling",
    },
    {
      id: "driven-response-field",
      analysisProduct: "driven_response",
      studyProduct: "driven_response",
      stageId: "frequency-response",
      kind: "results.resonance.driven.field",
      suffix: "response-fields",
      childGroup: "response-fields",
      fieldSource: "frequency-response",
      fieldId: INSPECTOR_DRIVEN_RESPONSE_FIELD_ID,
      owner: "frequency-domain-results-resonance-driven-field",
      heading: /^Response · 12\.50\s*GHz(?:\s*·\s*.*)?$/,
      label: "Driven response field",
    },
    {
      id: "driven-frequency-points",
      analysisProduct: "driven_response",
      studyProduct: "driven_response",
      stageId: "frequency-response",
      kind: "results.resonance.driven.frequency_points",
      suffix: "frequency-points",
      owner: "frequency-domain-results-resonance-driven-spectrum",
      heading: "Frequency Points",
      label: "Driven response frequency points",
    },
    {
      id: "driven-peaks",
      analysisProduct: "driven_response",
      studyProduct: "driven_response",
      stageId: "frequency-response",
      kind: "results.resonance.driven.peaks",
      suffix: "peaks",
      owner: "frequency-domain-results-resonance-driven-peaks",
      heading: "Resonance Peaks",
      label: "Driven resonance peaks",
    },
  ];
  const proof = {
    schema_version: "analysis_resonance_leaf_routing_browser_proof.v1",
    cases: [],
  };
  const screenshots = [];
  const proofPath = resolve(outputDir, proofFile);

  for (const resultCase of cases) {
    const fixture = createInspectorFixture();
    fixture.analysisProduct = resultCase.analysisProduct;
    fixture.modalResonanceQualification =
      resultCase.modalResonanceQualification === true;
    const manifestPayload = inspectorFrequencyManifest(fixture).result_manifest.payload;
    const spectrumMode = inspectorFrequencySpectrum().payload.modes[0] ?? null;
    const responseSweep = inspectorFrequencyResponseSweep(fixture);
    const responsePoint = responseSweep.payload?.points?.[0] ?? null;
    const fixtureEvidence = {
      boundaryContext: manifestPayload.requested_execution.boundary_context,
      calculationMode: manifestPayload.requested_execution.calculation_mode,
      observables: manifestPayload.observables,
      modeFieldId: spectrumMode?.mode_field_id ?? null,
      responseFieldId: responsePoint?.field_id ?? null,
      responseFrequencyIndex: responsePoint?.frequency_index ?? null,
    };
    if (resultCase.analysisProduct === "modal_eigen") {
      assert(
        fixtureEvidence.boundaryContext === "finite_open" &&
          fixtureEvidence.calculationMode === "fmr_modal" &&
          fixtureEvidence.observables.some((observable) => observable.kind === "rf_coupling") &&
          Boolean(fixtureEvidence.modeFieldId),
        `Modal resonance case is missing finite-FMR, rf_coupling, or mode-field evidence: ${JSON.stringify(fixtureEvidence)}`,
      );
    } else {
      assert(
        fixtureEvidence.boundaryContext === "finite_open" &&
          fixtureEvidence.calculationMode === "fmr_response" &&
          Boolean(fixtureEvidence.responseFieldId),
        `Driven resonance case is missing finite response-sweep field evidence: ${JSON.stringify(fixtureEvidence)}`,
      );
    }
    const context = await browser.newContext({
      viewport: { width: 1600, height: 900 },
    });
    const page = await context.newPage();
    const pageErrors = [];
    const consoleErrors = [];
    const missingApiResponses = [];
    const expectedMissingApiResponses = [];
    page.on("console", (message) => {
      if (message.type() === "error") consoleErrors.push(message.text());
    });
    page.on("pageerror", (error) => {
      pageErrors.push(error.stack ?? error.message);
    });
    page.on("response", (response) => {
      if (
        response.status() === 404 &&
        new URL(response.url()).pathname.startsWith("/v2/")
      ) {
        const path = normalizeInspectorFixtureSessionPath(new URL(response.url()).pathname);
        const request = `${response.request().method()} ${path}`;
        if (
          response.request().method() === "GET" &&
          path === INSPECTOR_RESPONSE_CANCEL_REQUESTED_PATH
        ) {
          expectedMissingApiResponses.push(request);
        } else {
          missingApiResponses.push(request);
        }
      }
    });

    let expectedNodeId = null;
    try {
      await page.addInitScript((baseUrl) => {
        window.__FULLMAG_CONFIG__ = {
          ...(window.__FULLMAG_CONFIG__ ?? {}),
          allowMissingSessionSmoke: true,
          controlRoomApiBase: baseUrl,
          disableRealtime: true,
        };
        // A stored surface must neither bypass the chooser nor win over an explicit
        // Results selection once the live chart is mounted (ADR 0054 stage 3b).
        try {
          window.localStorage.setItem(
            "fm:analysis-view-preferences:v2",
            JSON.stringify({ schemaVersion: 2, activeSurface: "dispersion" }),
          );
        } catch {
          // Storage unavailable: the "before" assertion below reports it.
        }
      }, new URL(workspaceUrl).origin);
      await installInspectorFixtureApi(page, fixture);
      await gotoInspectorDocument(
        page,
        fixture,
        workspaceUrl,
        { waitUntil: "domcontentloaded", timeout: 60_000 },
        `resonance-leaf-${resultCase.id}`,
      );
      const inspector = page.locator(".fm-inspector:visible");
      await inspector.waitFor({ state: "visible", timeout: 30_000 });
      await openAnalysisPlotsForResonanceLeafProof(page);
      const before = await inspectorResonanceLeafRoutingState(page);
      assert(
        before.activeViewportModule === "analysis-plots" &&
          before.storedSurface === "dispersion" &&
          before.entrySections.join(",") === "solver-results,postprocessing,analytical-studies" &&
          before.analysisSurface === null &&
          before.surfaceTitle === null,
        `${resultCase.label}: Analyze did not start at the three-section chooser with the saved Dispersion preference: ${JSON.stringify(before)}`,
      );

      await openResultsExplorerTab(page);
      const resultRootId = "results:run:inspector-run";
      const resonanceRootId = `${resultRootId}:resonance`;
      const stageId =
        `${resonanceRootId}:stage:${resultCase.stageId}:${resultCase.studyProduct}`;
      await expandInspectorNode(page, resultRootId, fixture);
      await expandInspectorNode(page, resonanceRootId, fixture);
      await expandInspectorNode(page, stageId, fixture);

      const nodeId = resultCase.fieldSource
        ? `${stageId}:${resultCase.childGroup}:${resultCase.fieldSource}:${encodeURIComponent(resultCase.fieldId)}`
        : `${stageId}:${resultCase.suffix}`;
      expectedNodeId = nodeId;
      if (resultCase.childGroup) {
        await expandInspectorNode(
          page,
          `${stageId}:${resultCase.childGroup}`,
          fixture,
        );
      }
      await selectResultInspectorNode(page, inspector, nodeId, {
        owner: resultCase.owner,
        heading: resultCase.heading,
        label: resultCase.label,
      });
      const resultView = page.locator(
        '[data-slot-id="viewport-main"][data-active-module-id="analysis-plots"] ' +
          '.fm-analyze-studio [data-analyze-selection-kind="explorer-result"] .fm-analysis-plots',
      );
      await resultView.locator('[data-analysis-surface="resonance-fmr"]').waitFor({
        state: "visible",
        timeout: 60_000,
      });
      await resultView.locator('[data-analysis-surface-title="resonance-fmr"]').waitFor({
        state: "visible",
        timeout: 60_000,
      });
      assert(
        (await resultView.locator('[role="tablist"]').count()) === 0,
        `${resultCase.label}: Explorer selection must own the Analysis surface without surface tabs`,
      );
      await page.waitForFunction(
        () =>
          document
            .querySelector("#fm-ribbon-tab-analysis-context")
            ?.getAttribute("aria-selected") === "true",
        undefined,
        { timeout: 60_000 },
      );
      await waitForInspectorRequestQuiet(page, fixture);

      const expectedSubview = resultCase.analysisProduct === "modal_eigen"
        ? "resonance.eigenmodes"
        : "resonance.frequency-response";
      await resultView.locator(`[data-analysis-subview="${expectedSubview}"]`).waitFor({
        state: "visible",
        timeout: 60_000,
      });
      const requiredAnalysisPath =
        resultCase.analysisProduct === "modal_eigen"
          ? "/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v2"
          : "/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep";
      assert(
        fixture.requests.some((request) => request.startsWith(`GET ${requiredAnalysisPath}`)),
        `${resultCase.label}: required frequency artifact was not requested: ${requiredAnalysisPath}`,
      );
      assert(
        fixture.requestBudgetViolation === null && fixture.unknownMutationPaths.length === 0,
        `${resultCase.label}: fixture request/mutation budget was violated: ${JSON.stringify({ budget: fixture.requestBudgetViolation, mutations: fixture.unknownMutationPaths })}`,
      );

      const after = await inspectorResonanceLeafRoutingState(page, nodeId);
      assert(
        after.activeViewportModule === "analysis-plots" &&
          after.entrySections.length === 0 &&
          after.analysisSurface === "resonance-fmr" &&
          after.resonanceSelected === true &&
          after.dispersionSelected === false,
        `${resultCase.label}: selected Results leaf did not route Analysis to Resonance & FMR: ${JSON.stringify(after)}`,
      );
      assert(
        after.ribbonContextual === "true" &&
          after.ribbonSelected === "true" &&
          (after.ribbonLabel === "FMR & Resonance" ||
            after.ribbonLabel === "Resonance & FMR"),
        `${resultCase.label}: Analysis Ribbon context is incorrect: ${JSON.stringify(after)}`,
      );
      assert(
        after.selectedNodeId === nodeId && after.selectedNodeAriaSelected === "true",
        `${resultCase.label}: the clicked Results leaf is not the selected tree node: ${JSON.stringify(after)}`,
      );
      assert(
        after.inspectorOwner === resultCase.owner,
        `${resultCase.label}: wrong Inspector owner ${after.inspectorOwner ?? "none"}`,
      );
      assert(
        after.visibleErrorNotifications === 0,
        `${resultCase.label}: browser displayed an error notification toast: ${JSON.stringify(
          after.notifications,
        )}`,
      );
      assert(
        pageErrors.length === 0,
        `${resultCase.label}: browser page errors: ${pageErrors.join("\n")}`,
      );
      // In a one-point sweep the current frequency equals the whole range.
      const progressChips = await page.locator(
        ".fm-footer-telemetry__freq-strip:visible",
      ).evaluateAll((strips) => strips.map((strip) =>
        Array.from(strip.querySelectorAll(".fm-footer-telemetry__freq-strip-chip"), (chip) => chip.textContent),
      ));
      assert(
        progressChips.every((labels) => new Set(labels).size === labels.length) &&
          !consoleErrors.some((text) => text.includes("two children with the same key")),
        `${resultCase.label}: duplicated frequency progress labels: ${JSON.stringify(progressChips)}`,
      );
      const expectedCancelAbsenceCount =
        resultCase.id === "driven-frequency-points" ? 1 : 0;
      assert(
        expectedMissingApiResponses.length === expectedCancelAbsenceCount &&
          expectedMissingApiResponses.every(
            (request) => request === `GET ${INSPECTOR_RESPONSE_CANCEL_REQUESTED_PATH}`,
          ),
        `${resultCase.label}: unexpected optional cancellation-resource absence: ${JSON.stringify(expectedMissingApiResponses)}`,
      );
      assert(
        missingApiResponses.length === 0 && fixture.unknownGetPaths.length === 0,
        `${resultCase.label}: missing/unknown API resources: ${JSON.stringify({ missingApiResponses, unknownGetPaths: fixture.unknownGetPaths })}`,
      );

      const screenshot = `analysis-resonance-leaf-${resultCase.id}.png`;
      await page.screenshot({ path: resolve(outputDir, screenshot) });
      screenshots.push(screenshot);
      proof.cases.push({
        id: resultCase.id,
        kind: resultCase.kind,
        fieldId: resultCase.fieldId ?? null,
        fieldSource: resultCase.fieldSource ?? null,
        fixtureEvidence,
        frequencyResourceRequests: fixture.requests.filter((request) =>
          request.includes("/analysis/frequency-domain/"),
        ),
        expectedNodeId: nodeId,
        before: {
          ...before,
          resultKind: null,
          resultNodeId: null,
        },
        after: {
          ...after,
          resultKind: resultCase.kind,
          resultNodeId: after.selectedNodeId,
        },
        screenshot,
        pageErrors,
        consoleErrors,
        expectedMissingApiResponses,
        missingApiResponses,
        unknownGetPaths: [...fixture.unknownGetPaths],
      });
      await writeFile(proofPath, `${JSON.stringify(proof, null, 2)}\n`, "utf8");
    } catch (error) {
      // Retain the failed mounted-UI state before closing this isolated context.
      try {
        const failure = {
          id: resultCase.id,
          kind: resultCase.kind,
          expectedNodeId,
          fixtureEvidence,
          error: String(error?.stack ?? error),
          state: await inspectorResonanceLeafRoutingState(page, expectedNodeId),
          ribbonTabs: await page.locator(".fm-ribbon__tab").evaluateAll((tabs) =>
            tabs.map((tab) => ({
              id: tab.id,
              label: tab.textContent?.trim(),
              selected: tab.getAttribute("aria-selected"),
              contextual: tab.getAttribute("data-contextual"),
              visible: tab.getBoundingClientRect().width > 0 && tab.getBoundingClientRect().height > 0,
            })),
          ),
          requests: [...fixture.requests],
          pageErrors,
          consoleErrors,
          missingApiResponses,
          expectedMissingApiResponses,
          unknownGetPaths: [...fixture.unknownGetPaths],
        };
        await writeFile(
          resolve(outputDir, `analysis-resonance-leaf-${resultCase.id}-failure.json`),
          `${JSON.stringify(failure, null, 2)}\n`,
          "utf8",
        );
        await page.screenshot({
          path: resolve(outputDir, `analysis-resonance-leaf-${resultCase.id}-failure.png`),
        });
      } catch (captureError) {
        console.error("Resonance leaf failure capture failed:", captureError);
      }
      throw error;
    } finally {
      await context.close();
    }
  }

  assert(proof.cases.length === 5, `Expected five resonance leaf cases, got ${proof.cases.length}.`);
  return { cases: proof.cases, proofFile, screenshots };
}

async function openResultsExplorerTab(page) {
  const resultsRibbonTab = page.locator("#fm-ribbon-tab-results");
  await resultsRibbonTab.waitFor({ state: "visible", timeout: 60_000 });
  await resultsRibbonTab.click({ timeout: 60_000 });
  await page.waitForFunction(
    () =>
      document.querySelector(".fm-explorer .fm-explorer-tabs__title")?.textContent?.trim() ===
      "Results",
    undefined,
    { timeout: 60_000 },
  );
}

async function openAnalysisPlotsForResonanceLeafProof(page) {
  const analysisTab = page.locator(
    '.fm-viewport-tabs__trigger[data-viewport-tab-id="analysis-plots"]',
  );
  await analysisTab
    .first()
    .waitFor({ state: "visible", timeout: 60_000 });
  await analysisTab.first().click({ timeout: 60_000 });
  await page
    .locator("[data-slot-id='viewport-main'][data-active-module-id='analysis-plots']")
    .waitFor({ state: "attached", timeout: 60_000 });
  const chooser = page.locator(
    '[data-slot-id="viewport-main"][data-active-module-id="analysis-plots"] ' +
      '.fm-analyze-studio [data-analyze-entry-sections="true"]',
  );
  for (const section of ["solver-results", "postprocessing", "analytical-studies"]) {
    await chooser.locator(`[data-analyze-entry-section="${section}"]`).waitFor({
      state: "visible",
      timeout: 60_000,
    });
  }
}

async function inspectorResonanceLeafRoutingState(page, expectedNodeId = null) {
  return page.evaluate((expectedNodeId) => {
    const viewport = document.querySelector('[data-slot-id="viewport-main"]');
    const studio = viewport?.querySelector(".fm-analyze-studio");
    const surface = studio?.querySelector(".fm-analysis-plots [data-analysis-surface]");
    const surfaceTitle = studio
      ?.querySelector(".fm-analysis-plots__surface-title")
      ?.getAttribute("data-analysis-surface-title") ?? null;
    let storedSurface = null;
    try {
      storedSurface = JSON.parse(
        window.localStorage.getItem("fm:analysis-view-preferences:v2") ?? "null",
      )?.activeSurface ?? null;
    } catch {
      // Report the missing preference in the before-state proof.
    }
    const entrySections = Array.from(
      studio?.querySelectorAll("[data-analyze-entry-section]") ?? [],
      (node) => node.getAttribute("data-analyze-entry-section"),
    );
    const ribbon = document.querySelector("#fm-ribbon-tab-analysis-context");
    const selectedNode = expectedNodeId
      ? document.querySelector(`[data-node-id="${expectedNodeId}"]`)
      : document.querySelector(
          '.fm-explorer [role="treeitem"][aria-selected="true"]',
        );
    const inspector = document.querySelector(
      ".fm-inspector-contexts__content:not([hidden]):not([inert]) .fm-inspector",
    );
    return {
      storedSurface,
      entrySections,
      activeViewportModule: viewport?.getAttribute("data-active-module-id") ?? null,
      analysisSurface: surface?.getAttribute("data-analysis-surface") ?? null,
      surfaceTitle,
      resonanceSelected: surfaceTitle === "resonance-fmr",
      dispersionSelected: surfaceTitle === "dispersion",
      ribbonContextual: ribbon?.getAttribute("data-contextual") ?? null,
      ribbonSelected: ribbon?.getAttribute("aria-selected") ?? null,
      ribbonLabel: ribbon?.textContent?.trim() ?? null,
      selectedNodeId: selectedNode?.getAttribute("data-node-id") ?? null,
      selectedNodeAriaSelected: selectedNode?.getAttribute("aria-selected") ?? null,
      selectedNodeLabel: selectedNode?.textContent?.trim() ?? null,
      inspectorOwner: inspector?.getAttribute("data-inspector-owner") ?? null,
      inspectorTitle:
        inspector?.querySelector(".fm-inspector__title")?.textContent?.trim() ?? null,
      notifications: [...document.querySelectorAll(".fm-toast")].map(
        (toast) => ({
          source: toast.getAttribute("data-toast-source"),
          title:
            toast
              .querySelector(".fm-toast__title")
              ?.textContent?.trim() ?? null,
          variant: toast.getAttribute("data-variant"),
        }),
      ),
      visibleErrorNotifications: document.querySelectorAll(
        '.fm-toast[data-variant="error"]',
      ).length,
      visibleNotifications: document.querySelectorAll(".fm-toast").length,
      visibleSuccessNotifications: document.querySelectorAll(
        '.fm-toast[data-variant="success"]',
      ).length,
    };
  }, expectedNodeId);
}

async function qualifyModalDispersionAndPostprocessing(page, inspector, screenshotFiles, fixture) {
  fixture.analysisProduct = "modal_eigen";
  fixture.modalDispersionOwnershipRegression = true;
  fixture.modalBranchPlotRealtime = { connectionCount: 0, socket: null };
  await page.routeWebSocket(
    (url) =>
      normalizeInspectorFixtureSessionPath(new URL(url).pathname) ===
      "/v2/sessions/current/events/ws",
    (websocket) => {
      assert(
        websocket.protocols().includes("fullmag.live.v1"),
        "The stale branch Plot 3D fixture websocket omitted fullmag.live.v1.",
      );
      fixture.modalBranchPlotRealtime.connectionCount += 1;
      fixture.modalBranchPlotRealtime.socket = websocket;
    },
  );
  let releaseOldCsv;
  const oldCsvGate = new Promise((resolve) => {
    releaseOldCsv = resolve;
  });
  fixture.modalDispersionRace = {
    oldCsvGate,
    phase: "run-a-delayed",
    runARequestCount: 0,
    runAResponseCount: 0,
  };
  const realtimeWorkspaceUrl = new URL(page.url());
  realtimeWorkspaceUrl.searchParams.set("inspectorRealtimeFixture", "1");
  await gotoInspectorDocument(page, fixture, realtimeWorkspaceUrl.toString(), {
    waitUntil: "domcontentloaded",
    timeout: 60_000,
  }, "modal-eigen-realtime");
  await inspector.waitFor({ state: "visible", timeout: 30_000 });
  await waitForInspectorRealtimeConnection(fixture, 1);
  sendInspectorRealtimeHello(fixture, 1);

  const runADispersionRequest = page.waitForRequest((request) =>
    normalizeInspectorFixtureSessionPath(new URL(request.url()).pathname) ===
      "/v2/sessions/current/analysis/frequency-domain/eigen/dispersion",
    { timeout: 60_000 },
  );
  await openResultsExplorerTab(page);
  const resultRootId = "results:run:inspector-run";
  const dispersionRootId = `${resultRootId}:k-resolved`;
  const modalStageId = `${dispersionRootId}:stage:eigen-dispersion:modal_eigen`;
  await expandInspectorNode(page, resultRootId);
  await expandInspectorNode(page, dispersionRootId);
  await expandInspectorNode(page, modalStageId);
  await selectInspectorResultBranch(page, inspector, resultRootId, dispersionRootId, modalStageId);
  await runADispersionRequest;
  assert(
    fixture.modalDispersionRace.runARequestCount > 0,
    "The old run A dispersion CSV request did not enter the delayed fixture route.",
  );

  await qualifyModalArtifactOwnershipRace(page, inspector, fixture, {
    dispersionRootId,
    modalStageId,
    releaseOldCsv,
    resultRootId,
  });

  await selectResultInspectorNode(page, inspector, `${modalStageId}:dispersion`, {
    owner: "frequency-domain-results-dispersion-modal-relation",
    heading: "Dispersion Relation",
    label: "Modal dispersion relation",
  });
  const dispersionScreenshot = "physics-first-dispersion-relation-416.png";
  await inspector.screenshot({ path: resolve(outputDir, dispersionScreenshot) });
  screenshotFiles.push(dispersionScreenshot);

  await selectResultInspectorNode(page, inspector, `${modalStageId}:branches`, {
    owner: "frequency-domain-results-dispersion-modal-branches",
    heading: "Mode Branches",
    label: "Modal mode branches",
  });
  const branchesScreenshot = "physics-first-mode-branches-416.png";
  await inspector.screenshot({ path: resolve(outputDir, branchesScreenshot) });
  screenshotFiles.push(branchesScreenshot);

  for (const [suffix, label] of [
    ["analysis-views", "Analysis Views"],
    ["derived-values", "Derived Values"],
  ]) {
    assert(
      (await page.locator(`[data-node-id="${resultRootId}:${suffix}"]`).count()) === 0,
      `${label} contract-gap placeholder must stay hidden when no definitions are published.`,
    );
  }
  for (const [suffix, heading, owner, label] of [
    ["tables", "Tables", "frequency-domain-results-tables-root", "Tables"],
    ["exports", "Exports", "frequency-domain-results-exports-root", "Exports"],
  ]) {
    await selectResultInspectorNode(page, inspector, `${resultRootId}:${suffix}`, {
      owner,
      heading,
      label,
    });
  }

  fixture.analysisProduct = "driven_response";
  await reloadInspectorDocument(page, fixture, {
    waitUntil: "domcontentloaded",
    timeout: 60_000,
  }, "modal-driven-response");
  await inspector.waitFor({ state: "visible", timeout: 30_000 });
  const modelTab = page
    .locator('.fm-side-rail[data-side="left"] [data-rail-item="model"]');
  if ((await modelTab.getAttribute("data-active")) !== "true") await modelTab.click();
  await expandInspectorNode(page, "model:objects");
  await expandInspectorNode(page, "model:object:film");
  await page.locator('[data-node-id="model:object:film:visualization"]').waitFor({
    state: "visible",
    timeout: 60_000,
  });
}

async function waitForInspectorRealtimeConnection(fixture, minimumConnectionCount) {
  const deadline = Date.now() + 60_000;
  while (
    fixture.modalBranchPlotRealtime.connectionCount < minimumConnectionCount &&
    Date.now() < deadline
  ) {
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  assert(
    fixture.modalBranchPlotRealtime.connectionCount >= minimumConnectionCount,
    `Realtime fixture did not connect ${minimumConnectionCount} time(s).`,
  );
}

function sendInspectorRealtimeHello(fixture, sequence) {
  const socket = fixture.modalBranchPlotRealtime.socket;
  assert(socket, "Realtime fixture socket is not connected.");
  socket.send(JSON.stringify({
    contract_version: "1.0.0",
    payload: { request_scope_epoch: "inspector-request-scope-1" },
    run_id: "inspector-run",
    seq: sequence,
    session_id: "inspector-routing-smoke",
    type: "hello",
  }));
}

function sendInspectorBranchPlotInvalidation(fixture, sequence) {
  const socket = fixture.modalBranchPlotRealtime.socket;
  assert(socket, "Realtime fixture socket is not connected.");
  const revision = fixture.revision + sequence;
  socket.send(JSON.stringify({
    contract_version: "1.0.0",
    payload: {
      changes: [
        {
          recommended_fetch: "/v2/sessions/current/analysis/frequency-domain/manifest.v1",
          resource: "analysis",
          resource_id: "frequency_domain_manifest",
          revision,
        },
        {
          recommended_fetch: "/v2/sessions/current/analysis/frequency-domain/eigen/branches.v2",
          resource: "analysis",
          resource_id: "eigen_branches",
          revision,
        },
      ],
    },
    run_id: "inspector-run",
    seq: sequence,
    session_id: "inspector-routing-smoke",
    type: "resource.batch_changed",
  }));
}

function createInspectorBranchPlotRefreshGate() {
  const expectedPaths = new Set([
    "/v2/sessions/current/analysis/frequency-domain/manifest.v1",
    "/v2/sessions/current/analysis/frequency-domain/eigen/branches.v2",
  ]);
  let resolveBothHeld;
  const bothHeld = new Promise((resolve) => {
    resolveBothHeld = resolve;
  });
  const gate = {
    bothHeld,
    expectedPaths,
    heldPaths: new Set(),
    phase: "holding",
    pendingResponses: [],
    releaseBothHeld: resolveBothHeld,
    async release() {
      if (gate.phase === "released") return;
      gate.phase = "released";
      await Promise.all(gate.pendingResponses.splice(0).map((release) => release()));
    },
  };
  return gate;
}

async function fulfillOrHoldModalBranchPlotRefresh(route, fixture, path, payload) {
  const gate = fixture.modalBranchPlotRefreshGate;
  if (!gate || gate.phase !== "holding" || !gate.expectedPaths.has(path)) {
    await fulfillJson(route, payload);
    return;
  }

  gate.heldPaths.add(path);
  const response = new Promise((resolve, reject) => {
    gate.pendingResponses.push(async () => {
      try {
        await fulfillJson(route, payload);
        resolve();
      } catch (error) {
        reject(error);
      }
    });
  });
  if ([...gate.expectedPaths].every((expectedPath) => gate.heldPaths.has(expectedPath))) {
    gate.releaseBothHeld();
  }
  await response;
}

async function waitForInspectorBranchPlotRefreshesHeld(gate) {
  let timeout;
  try {
    await Promise.race([
      gate.bothHeld,
      new Promise((_, reject) => {
        timeout = setTimeout(
          () => reject(new Error(
            `Branch/manifest refreshes did not both enter the stale hold: ${JSON.stringify([...gate.heldPaths])}`,
          )),
          60_000,
        );
      }),
    ]);
  } finally {
    if (timeout) clearTimeout(timeout);
  }
}

async function qualifyModalArtifactOwnershipRace(
  page,
  inspector,
  fixture,
  { dispersionRootId, modalStageId, releaseOldCsv, resultRootId },
) {
  const oldRunPlotButton = inspector.getByRole("button", {
    name: "Plot sample 1 mode 2 in 3D",
  });
  await oldRunPlotButton.waitFor({ state: "visible", timeout: 60_000 });
  assert(
    !(await oldRunPlotButton.isEnabled()),
    "A run A dispersion artifact must not enable the run B branch's 3D action.",
  );
  const staleCaptureStart = await page.evaluate(
    () => window.__FULLMAG_INSPECTOR_WAVEVECTOR_UNIFORMS__?.length ?? 0,
  );
  const staleModeFieldRequestCount = inspectorModeFieldVectorRequestCount(fixture);

  const modelTab = page
    .locator('.fm-side-rail[data-side="left"] [data-rail-item="model"]');
  if ((await modelTab.getAttribute("data-active")) !== "true") await modelTab.click();
  await selectInspectorNode(page, inspector, "model:object:film:visualization", {
    owner: "object-visualization",
    label: "Object viewport with unmatched run A artifact",
  });
  await assertHealthyViewportCanvas(page, "unmatched run A modal artifacts");
  const staleUniforms = await page.evaluate(
    (start) => window.__FULLMAG_INSPECTOR_WAVEVECTOR_UNIFORMS__?.slice(start) ?? [],
    staleCaptureStart,
  );
  assert(
    !staleUniforms.some((vector) => closeVector(vector, [-2e7, 0, 0])),
    `A run A wavevector reached the 3D shader while run B branches were selected: ${JSON.stringify(staleUniforms)}`,
  );
  assert(
    inspectorModeFieldVectorRequestCount(fixture) === staleModeFieldRequestCount,
    "A disabled stale branch action must not hand off or request the candidate modal field.",
  );

  await selectInspectorResultBranch(page, inspector, resultRootId, dispersionRootId, modalStageId);
  const pendingCsv = await exportBranchSampleCsv(page, inspector, 1, 2);
  assertBranchCsvHasNoK(pendingCsv, "A delayed run A CSV must not enrich run B branch rows while pending.");

  const runAResponse = page.waitForResponse((response) =>
    normalizeInspectorFixtureSessionPath(new URL(response.url()).pathname) ===
      "/v2/sessions/current/analysis/frequency-domain/eigen/dispersion" &&
    response.status() === 200,
    { timeout: 60_000 },
  );
  releaseOldCsv();
  await runAResponse;
  await waitForInspectorRequestQuiet(page, fixture);
  assert(
    fixture.modalDispersionRace.runAResponseCount > 0,
    "The delayed run A CSV fixture response was not served.",
  );
  const mismatchedCsv = await exportBranchSampleCsv(page, inspector, 1, 2);
  assertBranchCsvHasNoK(mismatchedCsv, "A completed run A CSV must not enrich run B branch rows.");

  fixture.modalDispersionRace.phase = "run-b-matched";
  const matchedModalFieldNetworkTrace = captureInspectorModalFieldNetwork(page);
  const matchedModalFieldDiagnostic = { phase: "run-b-reload" };
  try {
    await qualifyMatchedRunBModalArtifact(
      page,
      inspector,
      fixture,
      { dispersionRootId, modalStageId, resultRootId },
      matchedModalFieldDiagnostic,
    );
  } catch (error) {
    const details = await inspectorModalFieldFailureDetails(
      page,
      fixture,
      matchedModalFieldNetworkTrace.events,
      error,
      matchedModalFieldDiagnostic.phase,
    );
    throw new Error(
      `Matched run B modal-field handoff failed. Diagnostics: ${JSON.stringify(details)}`,
    );
  } finally {
    matchedModalFieldNetworkTrace.dispose();
  }
}

async function qualifyMatchedRunBModalArtifact(
  page,
  inspector,
  fixture,
  { dispersionRootId, modalStageId, resultRootId },
  diagnostic,
) {
  const realtimeConnectionsBeforeReload =
    fixture.modalBranchPlotRealtime.connectionCount;
  const runBResponse = page.waitForResponse((response) =>
    normalizeInspectorFixtureSessionPath(new URL(response.url()).pathname) ===
      "/v2/sessions/current/analysis/frequency-domain/eigen/dispersion" &&
    response.status() === 200,
    { timeout: 60_000 },
  );
  // Prevent an earlier failure from surfacing as an unhandled rejection when
  // the browser closes before `await runBResponse` is reached.
  runBResponse.catch(() => {});
  await reloadInspectorDocument(page, fixture, {
    waitUntil: "domcontentloaded",
    timeout: 60_000,
  }, "modal-eigen-run-b-artifacts");
  await waitForInspectorRealtimeConnection(
    fixture,
    realtimeConnectionsBeforeReload + 1,
  );
  sendInspectorRealtimeHello(
    fixture,
    realtimeConnectionsBeforeReload + 1,
  );
  const modelTab = page
    .locator('.fm-side-rail[data-side="left"] [data-rail-item="model"]');
  diagnostic.phase = "select-results-tab";
  await openResultsExplorerTab(page);
  diagnostic.phase = "wait-run-b-dispersion-response";
  await runBResponse;
  diagnostic.phase = "wait-run-b-request-quiet";
  await waitForInspectorRequestQuiet(page, fixture);
  diagnostic.phase = "select-run-b-results-branch";
  await selectInspectorResultBranch(page, inspector, resultRootId, dispersionRootId, modalStageId);
  diagnostic.phase = "export-run-b-branch-csv";
  const matchedCsv = await exportBranchSampleCsv(page, inspector, 1, 2);
  const matchedRow = branchCsvSampleRow(matchedCsv, 1, 2);
  assert(
    matchedRow?.[5] === "30000000" &&
      matchedRow.slice(6, 9).join(",") === "0,0,30000000",
    `Matched run B CSV did not supply its own nonzero path/k identity: ${JSON.stringify(matchedRow)}`,
  );

  const plotModeButton = inspector.getByRole("button", {
    name: "Plot sample 1 mode 2 in 3D",
  });
  assert(
    await plotModeButton.isEnabled(),
    "The matching ready run B branch must enable its 3D mode handoff.",
  );
  diagnostic.phase = "settle-ready-branch-resources";
  await waitForInspectorRequestQuiet(page, fixture);
  const modeFieldRequestCountBeforeStaleHandoff =
    inspectorModeFieldVectorRequestCount(fixture);
  const staleRefreshGate = createInspectorBranchPlotRefreshGate();
  fixture.modalBranchPlotRefreshGate = staleRefreshGate;
  try {
    diagnostic.phase = "invalidate-branch-and-manifest";
    sendInspectorBranchPlotInvalidation(
      fixture,
      fixture.modalBranchPlotRealtime.connectionCount + 1,
    );
    diagnostic.phase = "hold-both-stale-resource-refreshes";
    await waitForInspectorBranchPlotRefreshesHeld(staleRefreshGate);
    assert(
      staleRefreshGate.heldPaths.size === 2,
      `Both stale owner resources must be refreshing before Plot 3D: ${JSON.stringify([...staleRefreshGate.heldPaths])}`,
    );
    assert(
      await plotModeButton.isEnabled(),
      "The matched branch Plot 3D action must remain enabled while its branch and manifest hooks retain stale snapshots.",
    );
    assert(
      inspectorModeFieldVectorRequestCount(fixture) ===
        modeFieldRequestCountBeforeStaleHandoff,
      "The stale Plot 3D proof must observe a real click, not a prior field request.",
    );

    diagnostic.phase = "capture-stale-mode-field-observers";
    const matchedCaptureStart = await page.evaluate(
      () => window.__FULLMAG_INSPECTOR_WAVEVECTOR_UNIFORMS__?.length ?? 0,
    );
    const matchedModeFieldMetadataResponse = observeInspectorResponse(
      page.waitForResponse((response) =>
        normalizeInspectorFixtureSessionPath(new URL(response.url()).pathname) ===
          "/v2/sessions/current/analysis/frequency-domain/eigen/mode-field/1/2/meta" &&
        response.status() === 200,
        { timeout: 60_000 },
      ),
    );
    const matchedModeFieldVectorResponse = observeInspectorResponse(
      page.waitForResponse((response) =>
        normalizeInspectorFixtureSessionPath(new URL(response.url()).pathname) ===
          `/v2/sessions/current/data/fields/${encodeURIComponent(INSPECTOR_MODAL_FIELD_ID)}/samples/vector` &&
        response.status() === 200,
        { timeout: 60_000 },
      ),
    );
    diagnostic.phase = "click-plot-mode-field-while-stale";
    await plotModeButton.click();
    diagnostic.phase = "switch-to-model-tab";
    if ((await modelTab.getAttribute("data-active")) !== "true") await modelTab.click();
    diagnostic.phase = "select-mode-visualization-node";
    await openActiveModeVisualizationInspector(page, inspector, {
      nodeId: "model:object:film:visualization:mode-visualization",
      owner: "object-mode-visualization-overview",
      label: "Matched run B mode field from retained branch snapshot",
    });
    diagnostic.phase = "assert-viewport-canvas";
    await assertHealthyViewportCanvas(page, "matched run B nonzero-k stale modal handoff");
    diagnostic.phase = "wait-mode-field-metadata";
    const modeFieldMetadataResponse = await requireInspectorResponse(
      matchedModeFieldMetadataResponse,
      "matched run B stale mode-field metadata",
    );
    diagnostic.phase = "validate-mode-field-metadata";
    const modeFieldMetadata = await modeFieldMetadataResponse.json();
    assertInspectorModalModeFieldMetadata(modeFieldMetadata);
    diagnostic.phase = "wait-wavevector-uniform";
    await page.waitForFunction(
      ({ start, expected }) =>
        (window.__FULLMAG_INSPECTOR_WAVEVECTOR_UNIFORMS__ ?? [])
          .slice(start)
          .some((vector) => Array.isArray(vector) && vector.length === 3 &&
            expected.every((value, index) =>
              Math.abs(vector[index] - value) <= Math.max(1e-3, Math.abs(value) * 1e-6),
            )),
      { start: matchedCaptureStart, expected: [0, 0, 3e7] },
      { timeout: 30_000 },
    );
    diagnostic.phase = "wait-mode-field-vector";
    await assertInspectorModalModeFieldVectorResponse(
      await requireInspectorResponse(
        matchedModeFieldVectorResponse,
        "matched run B stale mode-field vector",
      ),
      fixture,
    );
    assert(
      inspectorModeFieldVectorRequestCount(fixture) >
        modeFieldRequestCountBeforeStaleHandoff,
      "The stale branch handoff did not request its matching run B mode-field vector.",
    );
    diagnostic.phase = "assert-valid-result-context";
    assert(
      await inspector.getByRole("alert", {
        name: "Active Analysis Overlay context warning",
      }).count() === 0,
      "Matched run B stale branch handoff is outside its valid 3D result context.",
    );
  } finally {
    diagnostic.phase = "release-stale-resource-refreshes";
    await staleRefreshGate.release();
    if (fixture.modalBranchPlotRefreshGate === staleRefreshGate) {
      fixture.modalBranchPlotRefreshGate = null;
    }
  }
  diagnostic.phase = "wait-stale-refresh-completion";
  await waitForInspectorRequestQuiet(page, fixture);

  diagnostic.phase = "restore-results-branch";
  await openResultsExplorerTab(page);
  await selectInspectorResultBranch(page, inspector, resultRootId, dispersionRootId, modalStageId);
}

async function selectInspectorResultBranch(
  page,
  inspector,
  resultRootId,
  dispersionRootId,
  modalStageId,
) {
  let phase = "select-dispersion-result";
  try {
    await openResultsExplorerTab(page);
    await expandInspectorNode(page, resultRootId);
    await expandInspectorNode(page, dispersionRootId);
    await expandInspectorNode(page, modalStageId);
    await selectResultInspectorNode(page, inspector, `${modalStageId}:dispersion`, {
      owner: "frequency-domain-results-dispersion-modal-relation",
      heading: "Dispersion Relation",
      label: "Modal dispersion relation before branch selection",
    });

    phase = "expand-branch-table-section";
    const branchTableSection = inspector.getByRole("button", {
      name: /^Dispersion Branch Table/,
    });
    assert(
      await branchTableSection.count() === 1,
      "Dispersion Inspector must expose its branch-table navigation section.",
    );
    if ((await branchTableSection.getAttribute("aria-expanded")) !== "true") {
      await branchTableSection.click();
    }
    await page.waitForFunction(
      () => [...document.querySelectorAll('.fm-inspector [data-slot="inspector-group"]')]
        .some((section) => {
          const trigger = section.querySelector('[data-slot="inspector-group-trigger"]');
          const content = section.querySelector('[data-slot="inspector-group-content"]');
          return trigger?.textContent?.includes("Dispersion Branch Table") &&
            trigger.getAttribute("aria-expanded") === "true" &&
            content instanceof HTMLElement && !content.hidden;
        }),
      undefined,
      { timeout: 60_000 },
    );

    phase = "assert-rendered-branch-row";
    const branchTable = inspector.getByRole("table", {
      name: "Frequency-domain branch table",
      exact: true,
    });
    await branchTable.waitFor({ state: "visible", timeout: 60_000 });
    const branchRow = branchTable.getByRole("row").filter({ hasText: "branch-0" });
    assert(
      await branchRow.count() === 1,
      "The visible dispersion branch table must contain the fixture-owned branch-0 row.",
    );

    phase = "select-rendered-branch-row";
    await branchRow.getByRole("button", {
      name: "Select branch branch-0 for inspector controls",
      exact: true,
    }).click();
    const branchInspector = inspector.locator(
      '[data-inspector-owner="frequency-domain.eigen-branch"][data-inspector-surface="eigen-branch-detail"]',
    );
    await branchInspector.waitFor({ state: "visible", timeout: 60_000 });
    await branchInspector.getByRole("heading", {
      exact: true,
      level: 3,
      name: "Eigen Branch Detail",
    }).waitFor();
    await branchInspector.getByText("branch-0; Acoustic branch", {
      exact: true,
    }).waitFor();
    assert(
      (await branchInspector.getAttribute("data-inspector-owner")) ===
        "frequency-domain.eigen-branch" &&
        (await branchInspector.getAttribute("data-inspector-surface")) ===
          "eigen-branch-detail",
      "The branch-table action did not select the owned branch detail Inspector.",
    );
  } catch (error) {
    try {
      const failure = {
        phase,
        error: String(error?.stack ?? error),
        inspectorOwner: await inspector.getAttribute("data-inspector-owner"),
        inspectorHtml: (await inspector.evaluate((element) => element.outerHTML)).slice(0, 30_000),
        branchGroups: await inspector.evaluate((element) =>
          [...element.querySelectorAll('[data-slot="inspector-group"]')].map((section) => {
            const trigger = section.querySelector('[data-slot="inspector-group-trigger"]');
            const content = section.querySelector('[data-slot="inspector-group-content"]');
            return {
              expanded: trigger?.getAttribute("aria-expanded") ?? null,
              hidden: content?.hasAttribute("hidden") ?? null,
              title: trigger?.textContent?.trim() ?? null,
            };
          }),
        ),
        branchActions: await inspector.locator('button[aria-label^="Select branch "]')
          .evaluateAll((buttons) => buttons.map((button) => {
            const rect = button.getBoundingClientRect();
            const content = button.closest('[data-slot="inspector-group-content"]');
            return {
              label: button.getAttribute("aria-label"),
              visible: rect.width > 0 && rect.height > 0 && !content?.hasAttribute("hidden"),
            };
          })),
      };
      await writeFile(
        resolve(outputDir, "modal-branch-selection-failure.json"),
        `${JSON.stringify(failure, null, 2)}\n`,
        "utf8",
      );
      await page.screenshot({
        path: resolve(outputDir, "modal-branch-selection-failure.png"),
      });
    } catch (captureError) {
      console.error("Modal branch selection failure capture failed:", captureError);
    }
    throw error;
  }
}

async function exportBranchSampleCsv(page, inspector, sampleIndex, rawModeIndex) {
  await page.evaluate(() => navigator.clipboard.writeText(""));
  await inspector.getByRole("button", { name: "Export branch CSV" }).click();
  await page.waitForFunction(
    async ({ sampleIndex: expectedSampleIndex, rawModeIndex: expectedModeIndex }) =>
      (await navigator.clipboard.readText()).includes(
        `branch-0,${expectedSampleIndex},sample-${String(expectedSampleIndex).padStart(4, "0")},${expectedModeIndex},`,
      ),
    { sampleIndex, rawModeIndex },
    { timeout: 10_000 },
  );
  return page.evaluate(() => navigator.clipboard.readText());
}

function inspectorModeFieldVectorRequestCount(fixture) {
  const path = `/v2/sessions/current/data/fields/${encodeURIComponent(INSPECTOR_MODAL_FIELD_ID)}/samples/vector`;
  return fixture.requests.filter((request) => request.includes(path)).length;
}

function normalizeInspectorFixtureSessionPath(pathname) {
  return pathname.replace(
    /^\/v2\/sessions\/inspector-routing-smoke(?=\/|$)/,
    "/v2/sessions/current",
  );
}

function inspectorModalFieldPath(urlValue) {
  try {
    const path = normalizeInspectorFixtureSessionPath(
      new URL(urlValue, "http://fullmag.invalid").pathname,
    );
    const modeFieldMatch = path.match(
      /^\/v2\/sessions\/current\/analysis\/frequency-domain\/eigen\/mode-field\/([^/]+)\/([^/]+)\/meta$/,
    );
    if (modeFieldMatch) {
      return {
        endpoint: "mode-field-meta",
        modeIndex: modeFieldMatch[2],
        path,
        sampleIndex: modeFieldMatch[1],
      };
    }
    const fieldMatch = path.match(
      /^\/v2\/sessions\/current\/data\/fields\/([^/]+)\/(meta|samples\/vector)$/,
    );
    if (!fieldMatch) return null;
    const encodedFieldId = fieldMatch[1];
    const fieldId = decodeURIComponent(encodedFieldId);
    if (!fieldId.startsWith("analysis:eigen:")) return null;
    return {
      encodedPrefix: encodedFieldId.slice(0, 96),
      endpoint: fieldMatch[2] === "meta" ? "field-meta" : "field-vector",
      fieldId: fieldId.slice(0, 192),
      path,
    };
  } catch {
    return null;
  }
}

function captureInspectorModalFieldNetwork(page) {
  const events = [];
  const record = (event) => {
    events.push(event);
    if (events.length > 32) events.splice(0, events.length - 32);
  };
  const onRequest = (request) => {
    const endpoint = inspectorModalFieldPath(request.url());
    if (endpoint) {
      record({
        ...endpoint,
        kind: "request",
        method: request.method(),
      });
    }
  };
  const onResponse = (response) => {
    const endpoint = inspectorModalFieldPath(response.url());
    if (endpoint) {
      record({
        ...endpoint,
        kind: "response",
        method: response.request().method(),
        status: response.status(),
      });
    }
  };
  const onRequestFailed = (request) => {
    const endpoint = inspectorModalFieldPath(request.url());
    if (!endpoint) return;
    const failure = request.failure();
    record({
      ...endpoint,
      failure:
        typeof failure === "string"
          ? failure.slice(0, 160)
          : failure?.errorText?.slice(0, 160) ?? null,
      kind: "requestfailed",
      method: request.method(),
    });
  };
  page.on("request", onRequest);
  page.on("response", onResponse);
  page.on("requestfailed", onRequestFailed);
  return {
    dispose() {
      page.off("request", onRequest);
      page.off("response", onResponse);
      page.off("requestfailed", onRequestFailed);
    },
    events,
  };
}

async function inspectorModalFieldFailureDetails(page, fixture, networkEvents, error, phase) {
  const fixturePaths = fixture.requests
    .map((entry) => entry.split(/\s+/, 2)[1])
    .filter((path) => path && inspectorModalFieldPath(path))
    .map((path) => inspectorModalFieldPath(path))
    .slice(-32);
  let ui = null;
  try {
    ui = await page.evaluate(() => {
      const artifact = window.__FULLMAG_DIAGNOSTIC_RECORDER_EXPORT__?.();
      const relevantNames = new Set([
        "viewport-3d.mode-field-overlay.owner-gate",
        "viewport-3d.mode-field-overlay.resource-state",
      ]);
      const modeFieldEvents = Object.values(artifact?.streams ?? {})
        .flat()
        .filter((event) => relevantNames.has(event?.name))
        .slice(-16)
        .map((event) => {
          const detail = event?.detail ?? {};
          return {
            timestampMs: Number.isFinite(event?.timestampMs)
              ? event.timestampMs
              : null,
            name: event?.name ?? null,
            detail: {
              controllerHasError:
                typeof detail.controllerHasError === "boolean"
                  ? detail.controllerHasError
                  : null,
              controllerErrorName:
                typeof detail.controllerErrorName === "string"
                  ? detail.controllerErrorName.slice(0, 80)
                  : null,
              controllerErrorMessage:
                typeof detail.controllerErrorMessage === "string"
                  ? detail.controllerErrorMessage.slice(0, 160)
                  : null,
              controllerStatus:
                typeof detail.controllerStatus === "string"
                  ? detail.controllerStatus.slice(0, 24)
                  : null,
              enabled:
                typeof detail.enabled === "boolean" ? detail.enabled : null,
              hasIntent:
                typeof detail.hasIntent === "boolean" ? detail.hasIntent : null,
              hasSession:
                typeof detail.hasSession === "boolean" ? detail.hasSession : null,
              hasTopology:
                typeof detail.hasTopology === "boolean" ? detail.hasTopology : null,
              ownerReason:
                typeof detail.ownerReason === "string"
                  ? detail.ownerReason.slice(0, 160)
                  : null,
              ownerResultRunId:
                typeof detail.ownerResultRunId === "string"
                  ? detail.ownerResultRunId.slice(0, 120)
                  : null,
              ownerStatus:
                typeof detail.ownerStatus === "string"
                  ? detail.ownerStatus.slice(0, 24)
                  : null,
              topologyCurrent:
                typeof detail.topologyCurrent === "boolean"
                  ? detail.topologyCurrent
                  : null,
              topologyIdentityComplete:
                typeof detail.topologyIdentityComplete === "boolean"
                  ? detail.topologyIdentityComplete
                  : null,
            },
          };
        });
      const analysisOverlayOwnership = Array.from(
        document.querySelectorAll(".fm-analysis-overlay-context-notice"),
      )
        .slice(-4)
        .map((element) => ({
          reason:
            element
              .querySelector(".fm-analysis-overlay-context-notice__reason")
              ?.textContent?.trim()
              .slice(0, 240) ?? null,
          rebindReason:
            element
              .querySelector(".fm-analysis-overlay-context-notice__rebind-reason")
              ?.textContent?.trim()
              .slice(0, 240) ?? null,
          text: element.textContent?.trim().slice(0, 400) ?? "",
        }));
      return {
        alerts: Array.from(document.querySelectorAll('[role="alert"]'))
          .map((element) => element.textContent?.trim() ?? "")
          .filter(Boolean)
          .map((text) => text.slice(0, 400))
          .slice(-8),
        statuses: Array.from(document.querySelectorAll('[role="status"]'))
          .map((element) => element.textContent?.trim() ?? "")
          .filter(Boolean)
          .map((text) => text.slice(0, 400))
          .slice(-8),
        selectedExplorerNodeIds: Array.from(
          document.querySelectorAll('[role="treeitem"][aria-selected="true"][data-node-id]'),
        )
          .map((element) => element.getAttribute("data-node-id"))
          .filter((nodeId) => typeof nodeId === "string")
          .slice(-16),
        wavevectorUniforms:
          window.__FULLMAG_INSPECTOR_WAVEVECTOR_UNIFORMS__?.slice(-8) ?? [],
        analysisOverlayOwnership,
        modeFieldEvents,
      };
    });
  } catch {
    ui = null;
  }
  const errorMessage = error instanceof Error ? error.message : String(error);
  const errorStack = error instanceof Error && typeof error.stack === "string"
    ? error.stack.slice(0, 2_000).replace(/\?[^\s"'`]+/g, "?[redacted]")
    : null;
  return {
    error: `${error instanceof Error ? error.name : "Error"}: ${errorMessage.split("?")[0].slice(0, 400)}`,
    errorStack,
    fixturePaths,
    networkEvents: networkEvents.slice(-32),
    phase,
    ui,
  };
}

function observeInspectorResponse(promise) {
  return promise.then(
    (response) => ({ response }),
    (error) => ({ error }),
  );
}

async function requireInspectorResponse(outcomePromise, label) {
  const outcome = await outcomePromise;
  if (outcome.error) {
    throw new Error(`${label} response was not observed: ${outcome.error}`);
  }
  return outcome.response;
}

function branchCsvSampleRow(csv, sampleIndex, rawModeIndex) {
  return csv.split(/\r?\n/)
    .find((line) => line.startsWith(`branch-0,${sampleIndex},sample-${String(sampleIndex).padStart(4, "0")},${rawModeIndex},`))
    ?.split(",");
}

function assertBranchCsvHasNoK(csv, message) {
  const row = branchCsvSampleRow(csv, 1, 2);
  assert(
    row?.[5] === "" && row.slice(6, 9).every((value) => value === ""),
    `${message} Exported row: ${JSON.stringify(row)}`,
  );
}

function closeVector(actual, expected) {
  return Array.isArray(actual) && actual.length === 3 &&
    expected.every((value, index) =>
      Math.abs(actual[index] - value) <= Math.max(1e-3, Math.abs(value) * 1e-6),
    );
}

async function selectResultInspectorNode(page, inspector, nodeId, { owner, heading, label }) {
  await ensureModelNodeVisible(page, nodeId);
  const node = page.locator(`[data-node-id="${nodeId}"]`);
  await node.click();
  await page.waitForFunction(
    (id) => document.querySelector(`[data-node-id="${id}"]`)?.getAttribute("aria-selected") === "true",
    nodeId,
    { timeout: 60_000 },
  );
  await page.waitForFunction(
    (expectedOwner) =>
      document
        .querySelector(".fm-inspector-contexts__content:not([hidden]):not([inert]) .fm-inspector")
        ?.getAttribute("data-inspector-owner") === expectedOwner,
    owner,
    { timeout: 60_000 },
  );
  const headingMatcher =
    typeof heading === "string"
      ? new RegExp(`^${heading.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}(?:\\s*·\\s*.*)?$`)
      : heading;
  await inspector.getByRole("heading", { level: 2, name: headingMatcher }).waitFor();
  assert(
    (await inspector.getAttribute("data-inspector-owner")) === owner,
    `${label} resolved to the wrong Inspector owner: ${await inspector.getAttribute("data-inspector-owner") ?? "none"}.`,
  );
}

async function qualifyExplorerKeyboardNavigation(page) {
  const tree = page.locator('[role="tree"][aria-label="Explorer tree"]').first();
  const session = tree.locator('[data-node-id="model:session"]');
  await session.waitFor({ state: "visible", timeout: 60_000 });
  await session.focus();
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  assert(
    await tree.locator('[role="treeitem"]:focus').count() === 1,
    "Explorer tree keyboard navigation did not retain a focused tree row.",
  );
}

async function openActiveModeVisualizationInspector(
  page,
  inspector,
  { nodeId, owner, label },
) {
  await selectInspectorNode(page, inspector, "model:object:film:visualization", {
    owner: "object-visualization",
    label: `${label} object visualization`,
  });
  const modeAction = inspector.locator(`[data-target-node-id="${nodeId}"]`);
  await modeAction.waitFor({ state: "visible", timeout: 60_000 });
  await modeAction.click();
  await page.waitForFunction(
    (expectedOwner) =>
      Array.from(document.querySelectorAll("[data-inspector-owner]")).some(
        (element) => element.getAttribute("data-inspector-owner") === expectedOwner,
      ),
    owner,
    { timeout: 60_000 },
  );
  await inspector.waitFor({ state: "visible", timeout: 60_000 });
  const title = await inspector.evaluate((root) => {
    const heading = root.querySelector(".fm-inspector__title");
    if (heading?.textContent?.trim()) return heading.textContent.trim();
    const rename = root.querySelector(".fm-inspector__rename-input");
    return rename instanceof HTMLInputElement ? rename.value.trim() : "";
  });
  const breadcrumbs = await inspector
    .locator('[aria-label="Inspector breadcrumb"], [aria-label="Selection path"]')
    .allTextContents();
  const identityText = [title, ...breadcrumbs].join(" ");
  assert(
    (await inspector.getAttribute("data-inspector-owner")) === owner,
    `${label} selection resolved to the wrong Inspector owner: ${await inspector.getAttribute("data-inspector-owner") ?? "none"}.`,
  );
  assert(title.length > 0, `${label} selection has no Inspector title.`);
  assert(
    !/^(?:Selection|Placeholder|Nothing selected)$/i.test(title) &&
      !/placeholder/i.test(identityText),
    `No placeholder Inspector may own ${label} selection: ${identityText}`,
  );
  assert(breadcrumbs.length > 0, `${label} selection has no breadcrumb identity.`);
  const fitView = inspector.getByRole("button", { name: /^Fit view(?: to selection)?$/ });
  assert(await fitView.isVisible(), `${label} selection has no visible Fit view action.`);
}

async function selectInspectorNode(page, inspector, nodeId, { owner, label }) {
  await ensureModelNodeVisible(page, nodeId);
  const node = page.locator(`[data-node-id="${nodeId}"]`);
  await node.click();
  await page.waitForFunction(
    (id) => document.querySelector(`[data-node-id="${id}"]`)?.getAttribute("aria-selected") === "true",
    nodeId,
    { timeout: 60_000 },
  );
  await inspector.waitFor({ state: "visible", timeout: 60_000 });
  const title = await inspector.evaluate((root) => {
    const heading = root.querySelector(".fm-inspector__title");
    if (heading?.textContent?.trim()) return heading.textContent.trim();
    const rename = root.querySelector(".fm-inspector__rename-input");
    return rename instanceof HTMLInputElement ? rename.value.trim() : "";
  });
  const breadcrumbs = await inspector
    .locator('[aria-label="Inspector breadcrumb"], [aria-label="Selection path"]')
    .allTextContents();
  const identityText = [title, ...breadcrumbs].join(" ");
  assert(
    inspector.getAttribute("data-inspector-owner")
      ? (await inspector.getAttribute("data-inspector-owner")) === owner
      : false,
    `${label} selection resolved to the wrong Inspector owner: ${await inspector.getAttribute("data-inspector-owner") ?? "none"}.`,
  );
  assert(title.length > 0, `${label} selection has no Inspector title.`);
  assert(
    !/^(?:Selection|Placeholder|Nothing selected)$/i.test(title) &&
      !/placeholder/i.test(identityText),
    `No placeholder Inspector may own ${label} selection: ${identityText}`,
  );
  assert(breadcrumbs.length > 0, `${label} selection has no breadcrumb identity.`);
  const fitView = inspector.getByRole("button", { name: /^Fit view(?: to selection)?$/ });
  assert(await fitView.isVisible(), `${label} selection has no visible Fit view action.`);
}

async function ensureModelNodeVisible(page, nodeId) {
  if (nodeId.startsWith("results:")) return;
  const modelTab = page
    .locator('.fm-side-rail[data-side="left"] [data-rail-item="model"]');
  if (await modelTab.count() && await modelTab.getAttribute("data-active") !== "true") {
    if ((await modelTab.getAttribute("data-active")) !== "true") await modelTab.click();
  }
  const parentIds = nodeId.startsWith("model:airbox:")
    ? ["model:universe", "model:airbox"]
    : nodeId.startsWith("model:object:film:magnetic-texture:")
      ? ["model:objects", "model:object:film", "model:object:film:magnetic-texture"]
      : nodeId.startsWith("model:object:film:visualization:")
        ? ["model:objects", "model:object:film", "model:object:film:visualization"]
      : nodeId.startsWith("model:object:film:")
        ? ["model:objects", "model:object:film"]
      : nodeId.startsWith("model:mesh:unassigned:")
        ? ["model:mesh", "model:mesh:unassigned"]
        : [];
  for (const parentId of parentIds) {
    if (parentId === nodeId) continue;
    await expandInspectorNode(page, parentId);
  }
  const node = page.locator(`[data-node-id="${nodeId}"]`);
  await node.waitFor({ state: "visible", timeout: 60_000 });
  await node.scrollIntoViewIfNeeded();
}

async function expandInspectorNode(page, nodeId, fixtureState = fixture) {
  const node = page.locator(`[data-node-id="${nodeId}"]`);
  try {
    await node.waitFor({ state: "visible", timeout: 60_000 });
  } catch (error) {
    const treeState = await page.locator('[role="treeitem"]').evaluateAll((items) =>
      items.slice(0, 80).map((item) => ({
        id: item.getAttribute("data-node-id"),
        label: item.textContent?.trim(),
        selected: item.getAttribute("aria-selected"),
      })),
    );
    throw new Error(
      `Explorer node ${nodeId} did not become visible. Tree snapshot: ${JSON.stringify(treeState)}. ` +
        `Fixture diagnostics: ${JSON.stringify(inspectorRequestBudgetDiagnostics(fixtureState))}. ${error}`,
    );
  }
  if ((await node.getAttribute("aria-expanded")) !== "false") return;
  // Expansion can change while model defaults/selection reveal settle. The
  // keyboard contract expands a collapsed row without closing an open one.
  await node.focus();
  await node.press("ArrowRight");
  try {
    await page.waitForFunction(
      (id) => document.querySelector(`[data-node-id="${id}"]`)?.getAttribute("aria-expanded") === "true",
      nodeId,
      { timeout: 60_000 },
    );
  } catch (error) {
    const state = await node.evaluate((row) => ({
      expanded: row.getAttribute("aria-expanded"),
      focused: document.activeElement === row,
      label: row.textContent?.trim(),
    }));
    throw new Error(`Explorer node ${nodeId} did not expand: ${JSON.stringify(state)}. ${error}`);
  }
}

function recordInspectorSceneResponse(
  fixture,
  { count, cumulativeCount, documentId, limit, status },
) {
  const scene = fixture.scene;
  const objectIds = Array.isArray(scene?.objects)
    ? scene.objects
      .map((object) => (
        object && typeof object === "object" && typeof object.id === "string"
          ? object.id
          : null
      ))
      .filter((objectId) => objectId !== null)
      .slice(0, 32)
    : [];
  fixture.sceneResponseTrace.push({
    count,
    cumulativeCount,
    documentId,
    limit,
    objectIds,
    revision: scene?.revision ?? fixture.revision ?? null,
    status,
  });
  if (fixture.sceneResponseTrace.length > INSPECTOR_SCENE_TRACE_LIMIT) {
    fixture.sceneResponseTrace.splice(
      0,
      fixture.sceneResponseTrace.length - INSPECTOR_SCENE_TRACE_LIMIT,
    );
  }
}

function inspectorRequestBudgetDiagnostics(fixture) {
  return {
    documentId: fixture.requestBudget.documentId,
    documentLabel: fixture.requestBudget.documentLabel,
    documentRequestCounts: Object.fromEntries(fixture.requestBudget.documentCounts),
    requestBudgetViolation: fixture.requestBudgetViolation,
    requestCounts: Object.fromEntries(fixture.requestCounts),
    sceneResponseTrace: fixture.sceneResponseTrace,
  };
}

// The scene and its tree can mount underneath the startup dialog. Until it
// leaves the top layer the browser keeps that tree inert, including for focus().
async function waitForPresentedWorkspace(page) {
  await page.locator("dialog.fm-assembly").waitFor({ state: "detached", timeout: 60_000 });
}

// Only explicit page.goto/page.reload calls reset the document GET budget.
// Same-document history/hash navigation cannot mask request growth. The
// cumulative counters and mutation caps remain scenario-scoped.
async function gotoInspectorDocument(page, fixture, url, options, label) {
  resetInspectorDocumentBudget(fixture.requestBudget, label);
  const response = await page.goto(url, options);
  await waitForPresentedWorkspace(page);
  return response;
}

async function reloadInspectorDocument(page, fixture, options, label) {
  resetInspectorDocumentBudget(fixture.requestBudget, label);
  const response = await page.reload(options);
  await waitForPresentedWorkspace(page);
  return response;
}

async function assertHealthyViewportCanvas(page, label) {
  const canvas = page.locator(".fm-viewport-3d canvas").first();
  await canvas.waitFor({ state: "visible", timeout: 60_000 });
  const state = await canvas.evaluate((node) => {
    const gl = node.getContext("webgl2") ?? node.getContext("webgl");
    return {
      drawingBufferHeight: gl?.drawingBufferHeight ?? 0,
      drawingBufferWidth: gl?.drawingBufferWidth ?? 0,
      isContextLost: gl?.isContextLost() ?? true,
    };
  });
  assert(
    !state.isContextLost && state.drawingBufferWidth > 0 && state.drawingBufferHeight > 0,
    `${label}: viewport WebGL failed: ${JSON.stringify(state)}`,
  );
  return state;
}

function createInspectorFixture() {
  const fdmBuildGridMode =
    process.env.CONTROL_ROOM_INSPECTOR_FDM_BUILD_GRID === "1";
  const materialBoundaryAuditEnabled =
    process.env.CONTROL_ROOM_INSPECTOR_MATERIAL_AUDIT === "1";
  const revision = 12;
  const materialAuditOriginalOverrides = [
    { parameter: "aex", priority: 1, conflict_policy: "error", value: { kind: "constant", value: 0, unit: "J/m" } },
    { parameter: "alpha", priority: 2, conflict_policy: "error", value: { kind: "constant", value: 0, unit: "" } },
    { parameter: "ms", priority: 3, conflict_policy: "error", value: { kind: "linear", base: 800e3, gradient: [2e9, 0, 0], frame: "object", unit: "A/m" } },
    { parameter: "ku1", priority: 4, conflict_policy: "error", value: { kind: "radial", center: [0, 0, 0], inside: 1e4, outside: 2e4, radius: 20e-9, frame: "object", unit: "J/m^3" } },
  ];
  const materialAuditSceneRegion = {
    enabled: true, frame: "object", material_overrides: structuredClone(materialAuditOriginalOverrides),
    name: "Material Audit Core", priority: 2, region_id: "material-audit-core",
    shape: { kind: "box", center: [0, 0, 0], size: [40e-9, 20e-9, 1e-9] },
  };
  const materialAuditKu1ParentRegion = {
    enabled: true, frame: "object", material_overrides: [],
    name: "Ku1 Parent", priority: 3, region_id: "material-audit-ku1-parent",
    shape: { kind: "box", center: [65e-9, 0, 0], size: [20e-9, 20e-9, 1e-9] },
  };
  const materialAuditRegionResources = materialBoundaryAuditEnabled ? [{
    bounds_max: [20e-9, 10e-9, 0.5e-9], bounds_min: [-20e-9, -10e-9, -0.5e-9],
    enabled: true, interaction_refs: [], material_overrides: structuredClone(materialAuditOriginalOverrides),
    material_ref: "unassigned", mesh_part_ids: [], name: materialAuditSceneRegion.name,
    owner_object_id: "film", priority: materialAuditSceneRegion.priority,
    region_id: materialAuditSceneRegion.region_id, shape: structuredClone(materialAuditSceneRegion.shape),
    source: "authored_object_region", source_body_ids: [], source_object_ids: ["film"],
  }, {
    bounds_max: [75e-9, 10e-9, 0.5e-9], bounds_min: [55e-9, -10e-9, -0.5e-9],
    enabled: true, interaction_refs: [], material_overrides: [],
    material_ref: "unassigned", mesh_part_ids: [], name: materialAuditKu1ParentRegion.name,
    owner_object_id: "film", priority: materialAuditKu1ParentRegion.priority,
    region_id: materialAuditKu1ParentRegion.region_id,
    shape: structuredClone(materialAuditKu1ParentRegion.shape),
    source: "authored_object_region", source_body_ids: [], source_object_ids: ["film"],
  }] : [];
  const scene = {
    metadata: {
      authoring_schema: "scene-document.v1",
      id: "inspector-routing-smoke",
      name: "Inspector routing smoke",
      source_of_truth: "fixture",
    },
    revision,
    current_modules: { excitation_analysis: null, modules: [] },
    editor: {},
    magnetization_assets: [
      {
        id: "inspector-vortex-wall",
        kind: "preset_texture",
        mapping: { clamp_mode: "none", projection: "object_local", space: "object" },
        preset_kind: "vortex_wall",
        preset_params: {
          circulation: 1,
          core_polarity: 1,
          core_radius: 1e-9,
          left_mx: 1,
          plane: "xy",
          right_mx: -1,
          wall_half_width: 25e-9,
        },
        preset_version: 2,
        preview_proxy: "box",
        texture_transform: {
          pivot: [0, 0, 0],
          rotation_quat: [0, 0, 0, 1],
          scale: [1, 1, 1],
          translation: [0, 0, 0],
        },
        ui_label: "Vortex wall texture",
      },
    ],
    materials: [],
    objects: [
      {
        geometry: {
          geometry_kind: "Box",
          geometry_params: { size: [200e-9, 80e-9, 5e-9] },
        },
        id: "film",
        magnetization_ref: "inspector-vortex-wall",
        material_ref: null,
        name: "Film",
        region_name: "film",
        regions: materialBoundaryAuditEnabled
          ? [structuredClone(materialAuditSceneRegion), structuredClone(materialAuditKu1ParentRegion)]
          : [],
        role: "magnet",
        physics_stack: [
          {
            enabled: true,
            kind: "interfacial_dmi",
            params: { dind: 0.003 },
          },
          ...(materialBoundaryAuditEnabled ? [{
            enabled: false,
            kind: "uniaxial_anisotropy",
            params: { axis: [0, 0, 1], ku1: 31_000 },
          }] : []),
        ],
        tags: ["mesh:ready"],
        transform: {
          pivot: [0, 0, 0],
          rotation_quat: [0, 0, 0, 1],
          scale: [1, 1, 1],
          translation: [0, 0, 0],
        },
      },
    ],
    outputs: { items: [] },
    study: {
      requested_backend: fdmBuildGridMode ? "fdm" : "fem",
      requested_device: "cpu",
      requested_mode: "strict",
      requested_precision: "double",
      stages: [],
    },
    universe: {
      id: "universe",
      name: "Universe",
      size: [1e-6, 1e-6, 1e-6],
    },
  };
  const requestBudget = createInspectorRequestBudgetState();
  const topology = inspectorTopologyBuffer();
  assertInspectorTopologyGeometry(
    topology,
    scene.objects[0].geometry.geometry_params.size,
    scene.universe.size,
  );
  return {
    fdmBuildGridMode,
    materialBoundaryAuditEnabled,
    materialAuditOriginalOverrides,
    materialAuditRegionResources,
    regionMutationBodies: [],
    regionPatchDelayMs: 0,
    gridCommandBodies: [],
    manifest: {
      generation_id: INSPECTOR_MODAL_DOMAIN_GENERATION_ID,
      mesh_name: "Inspector fixture mesh",
      mesh_parts: [
        inspectorMeshPart("airbox", "airbox", null, 0),
        inspectorMeshPart("film-part", "magnetic", "film", 1),
        inspectorMeshPart("orphan-part", "volume", null, 2),
      ],
      object_segments: [
        {
          element_count: 1,
          element_start: 1,
          id: "film-segment",
          node_count: 4,
          node_start: 4,
          object_id: "film",
          region_ids: [],
        },
      ],
      regions: [],
      revision: 7,
      source_scene_revision: revision,
      topology_fingerprint: INSPECTOR_MODAL_TOPOLOGY_HASH,
    },
    requests: [],
    visualizationMutationBodies: [],
    requestBudget,
    requestCounts: requestBudget.cumulativeCounts,
    requestBudgetViolation: null,
    sceneResponseTrace: [],
    analysisProduct: "driven_response",
    modalResonanceQualification: false,
    modalDispersionOwnershipRegression: false,
    modalDispersionRace: null,
    unknownMutationPaths: [],
    unknownGetPaths: [],
    revision,
    scene,
    topology,
    texturePatchDelayMs: 0,
    textureInitialStatePending: false,
    geometryPatchDelayMs: 0,
    geometryPatchPending: false,
    geometryMutationBodies: [],
    textureMutationBodies: [],
    physicsGuardEnabled: false,
    visualizationPatchBarrier: null,
    visualizationPatchDelayMs: 0,
    visualizationPatchRejectOnce: false,
    visualization: inspectorVisualizationState(),
    planarLayerListEnabled: false,
    planarDataRequests: [],
  };
}

function inspectorMaterialAuditMembership(fixture, regionId) {
  // Authored regions share the coarse fixture element. This smoke checks
  // authoring and Inspector behavior, not geometric region classification.
  return {
    boundary_face_indices: [4, 5, 6, 7],
    element_indices: [1],
    freshness: "current",
    mesh_generation_id: fixture.manifest.generation_id,
    mesh_id: "inspector-fixture-mesh",
    mesh_part_ids: ["film-part"],
    mesh_revision: fixture.manifest.revision,
    node_indices: [4, 5, 6, 7],
    owner_object_id: "film",
    realization: "certified",
    realization_method: "fixture-authored-region",
    realization_warnings: [],
    region_id: regionId,
    region_membership_revision: fixture.revision,
    source: "fixture",
    topology_fingerprint: fixture.manifest.topology_fingerprint,
  };
}

function inspectorMeshPart(id, role, objectId, ordinal) {
  const bounds = id === "airbox"
    ? { max: INSPECTOR_FEM_DOMAIN_BOUNDS_MAX, min: INSPECTOR_FEM_DOMAIN_BOUNDS_MIN }
    : id === "film-part"
      ? { max: INSPECTOR_FILM_BOUNDS_MAX, min: INSPECTOR_FILM_BOUNDS_MIN }
      : { max: INSPECTOR_ORPHAN_BOUNDS_MAX, min: INSPECTOR_ORPHAN_BOUNDS_MIN };
  return {
    boundary_face_count: 4,
    boundary_face_indices: [0, 1, 2, 3].map((index) => index + ordinal * 4),
    boundary_face_start: ordinal * 4,
    bounds_max: [...bounds.max],
    bounds_min: [...bounds.min],
    element_count: 1,
    element_start: ordinal,
    id,
    node_count: 4,
    node_indices: [0, 1, 2, 3].map((index) => index + ordinal * 4),
    node_start: ordinal * 4,
    object_id: objectId,
    role,
    surface_faces: [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]],
    topology: "tet4",
  };
}

function inspectorVisualizationState() {
  return {
    active_quantity_id: "m",
    auto_contrast: true,
    camera: {
      fov_degrees: 45,
      orthographic_scale: null,
      position: [0, 0, 1],
      projection: "perspective",
      target: [0, 0, 0],
      up: [0, 1, 0],
    },
    clip: { axis: "x", enabled: false, flipped: false, position_percent: 50 },
    colormap: "viridis",
    contrast_max: null,
    contrast_min: null,
    diagnostics: { degraded_reasons: [], warnings: [] },
    domains: { active_scope: { object_id: null, part_id: null, scope: "full" }, topology_mode: "auto" },
    field_component: "magnitude",
    layers: {
      airbox: { render_mode: "wireframe", show_airbox: true, show_airbox_vectors: false },
      bounds: { visible: false },
      points: { visible: false },
      primitives: { visible: true },
      quantity: { visible: true },
      surface: { opacity: 1, visible: true },
      vectors: { density: 50, domain: "auto", visible: false },
      wireframe: { visible: false },
    },
    max_points: 16_384,
    overrides: [],
    quantity: {
      active_quantity_id: "m",
      auto_contrast: true,
      colormap: "viridis",
      component: "magnitude",
      contrast_max: null,
      contrast_min: null,
      field_component: "magnitude",
    },
    revision: 1,
    sampling: { max_glyphs: 16_384, max_points: 16_384, profile: "balanced", progressive: true },
    schema_version: 5,
  };
}

function inspectorModeComposition(fixture) {
  return {
    artifact_revision: "",
    composition_id: "active",
    layers: [],
    lifecycle: {
      artifact_revision: 0,
      mesh_revision: fixture.manifest.revision,
      run_id: null,
      session_id: "inspector-routing-smoke",
    },
    phase_clock: { master_rate_hz: 1, synchronized: true },
    revision: fixture.revision,
    run_id: "",
    schema_version: "mode-composition.v1",
    stage_id: "",
  };
}

async function installInspectorFixtureApi(page, fixture) {
  const sessionErrors = createSessionErrorHistoryFixture(inspectorSessionStatus(fixture).session.session_id);
  await page.route("**/v2/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const path = normalizeInspectorFixtureSessionPath(url.pathname);
    // The mounted 2D stage also reads the geometry realization for its object
    // section list; this fixture has none, so it is unavailable like the samples.
    if (
      fixture.planarLayerListEnabled &&
      request.method() === "GET" &&
      (/\/planar-(default|monitors)\//.test(path) ||
        path === "/v2/sessions/current/model/geometry/realizations/current")
    ) {
      fixture.planarDataRequests.push(`${request.method()} ${path}`);
      return fulfillJson(
        route,
        { code: "inspector_fixture_planar_unavailable", message: "The Inspector fixture has no planar samples." },
        409,
      );
    }
    fixture.requests.push(`${request.method()} ${path}${url.search}`);
    const requestKey = `${request.method()} ${path}`;
    const requestLimit =
      INSPECTOR_REQUEST_LIMITS.get(requestKey) ??
      INSPECTOR_MAX_REQUESTS_PER_PATH;
    const budget = recordInspectorRequestBudget(fixture.requestBudget, {
      method: request.method(),
      requestKey,
      requestLimit,
    });
    if (budget.exceeded) {
      fixture.requestBudgetViolation ??= {
        count: budget.count,
        cumulativeCount: budget.cumulativeCount,
        documentId: budget.documentId,
        documentLabel: fixture.requestBudget.documentLabel,
        key: requestKey,
        limit: requestLimit,
        recent: fixture.requests.slice(-20),
        scope: budget.scope,
      };
      if (path === "/v2/sessions/current/model/scene" && request.method() === "GET") {
        recordInspectorSceneResponse(fixture, {
          count: budget.count,
          cumulativeCount: budget.cumulativeCount,
          documentId: budget.documentId,
          limit: requestLimit,
          status: 508,
        });
      }
      return fulfillJson(
        route,
        { error: { code: "inspector_fixture_request_budget_exceeded" } },
        508,
      );
    }
    if (request.method() === "OPTIONS") return fulfillEmpty(route, 204);
    // The fixture run has no durable observation frames.
    if (path === "/v2/sessions/current/data/observation-frames" && request.method() === "GET") {
      return fulfillJson(route, {
        frames: [],
        run_id: url.searchParams.get("run_id") ?? "inspector-run",
      });
    }
    if (path === "/v2/sessions" && request.method() === "GET") {
      return fulfillJson(route, {
        schema_version: "2.0.0",
        sessions: [{
          current: true,
          name: "Inspector routing smoke",
          session_id: "inspector-routing-smoke",
          status: "active",
        }],
      });
    }
    // Home stays mounted while session bootstrap is loading. These are
    // read-only startup resources, so keep their fixture responses explicit;
    // the catch-all below must continue to reject route drift.
    if (path === "/v2/workspace/settings/telemetry.enabled" && request.method() === "GET") {
      return fulfillJson(route, {
        is_default: true,
        key: "telemetry.enabled",
        value: false,
        writable: true,
      });
    }
    if (path === "/v2/workspace/settings/update.available" && request.method() === "GET") {
      return fulfillJson(route, {
        is_default: true,
        key: "update.available",
        value: null,
        writable: false,
      });
    }
    if (path === "/v2/workspace/items" && request.method() === "GET") {
      return fulfillJson(route, { items: [], outcome: { state: "ready" } });
    }
    if (path === "/v2/workspace/analytical-models" && request.method() === "GET") {
      return fulfillJson(route, {
        revision: 1,
        contract_version: "fullmag.analytical_model_contract.v2",
        implementation_version: "fullmag-analytical-models/0.2.0",
        models: [],
        user_models: [],
      });
    }
    if (path === "/v2/analysis/runs/inspector-run/datasets" && request.method() === "GET") {
      // The fixture publishes frequency artifacts but no indexed datasets.
      return fulfillJson(route, {
        schema_version: "fullmag.analysis.result_dataset_index.v1",
        run_id: "inspector-run",
        revision: "inspector-run-datasets-v1",
        status: "unsupported",
        items: [],
        next_cursor: null,
        total_count: 0,
        unsupported_reason: "no validated result dataset artifacts are published",
      });
    }
    if (path === "/v2/analysis/runs" && request.method() === "GET") {
      return fulfillJson(route, {
        schema_version: "analysis_run_catalog.v1",
        total_runs: 0,
        runs: [],
      });
    }
    if (
      /^\/v2\/analysis\/runs\/[^/]+\/frequency-domain\/(?:eigen\/fourier-spectrum\.v1|response\/magnetic-sweep|fmr\/peaks)$/.test(
        path,
      ) &&
      request.method() === "GET"
    ) {
      return fulfillJson(route, {
        schema_version: "frequency_domain_json_artifact.v1",
        status: "missing",
        payload: null,
      });
    }
    if (
      (path === "/v2/analysis/postprocessing/trajectories/list" ||
        path === "/v2/sessions/current/analysis/postprocessing/trajectories/list") &&
      request.method() === "GET"
    ) {
      return fulfillJson(route, { trajectories: [], scanned_roots: [] });
    }
    if (path === "/v2/sessions/current/diagnostics/cpu" && request.method() === "GET") {
      return fulfillJson(route, {
        logical_cpus: 0,
        memory_total_mb: 0,
        memory_used_mb: 0,
        model_name: null,
        process_cpu_percent: 0,
        process_rss_mb: 0,
        process_threads: 0,
        reason: "Inspector fixture does not probe host telemetry.",
        sample_time_unix_ms: 1,
        status: "unavailable",
        utilization_cpu_percent: 0,
      });
    }
    const sessionErrorResponse = sessionErrors(request, path);
    if (sessionErrorResponse) {
      return fulfillJson(route, sessionErrorResponse.body, sessionErrorResponse.status);
    }
    if (path === "/v2/sessions/current/diagnostics/performance" && request.method() === "GET") {
      // The fixture has no native worker or performance samples. Keep the
      // resource explicit while the catch-all continues to reject route drift.
      return fulfillJson(route, {
        elapsed_monotonic_ns: 0,
        gpu_scope: "unavailable",
        points: [],
        reason: "Inspector fixture does not run a native worker.",
        revision: `inspector-performance-${fixture.revision}`,
        rows_dropped: 0,
        sample_sequence: 0,
        state: "unavailable",
        unique_step_callback_records: 0,
      });
    }
    if (path === "/v2/sessions/current/diagnostics/gpu" && request.method() === "GET") {
      return fulfillJson(route, {
        devices: [],
        reason: "Inspector fixture does not probe host telemetry.",
        sample_time_unix_ms: 1,
        status: "unavailable",
      });
    }
    if (path === "/v2/platform/capabilities" && request.method() === "GET") {
      return fulfillJson(route, { engines: [], profile_version: "fixture.v1" });
    }
    if (path === "/v2/platform/instances" && request.method() === "GET") {
      return fulfillJson(route, {
        first_port: 3197,
        instances: [],
        last_port: 3260,
        schema_version: "1.0.0",
        self_api_instance_id: "fixture-instance",
      });
    }
    if (path === "/v2/platform/health" && request.method() === "GET") {
      return fulfillJson(route, {
        active_session: true,
        api_contract_version: "1.0.0",
        status: "ok",
        uptime_seconds: 1,
      });
    }
    if (isMicroLabDeviceRead(path, request.method())) {
      return fulfillJson(route, NO_MICROLAB_ACCOUNT);
    }
    if (path === "/v2/platform/public-context" && request.method() === "GET") {
      return fulfillJson(route, {
        schema_version: "1.0.0",
        server_mode: "local",
        auth_required: false,
        static_ui_enabled: true,
      });
    }
    if (path === "/v2/platform/runtime-context" && request.method() === "GET") {
      return fulfillJson(route, {
        schema_version: "1.0.0",
        server_mode: "local",
        hostname: "fixture-host",
        platform_os: "linux",
        path_separator: "/",
        data_root: "/tmp/fullmag-fixture",
        extra_data_roots: [],
        browse_root_locked: false,
        max_upload_bytes: 536870912,
        max_text_read_bytes: 8388608,
        static_ui_enabled: true,
        auth_required: false,
        capabilities: {
          server_file_browser: true,
          server_project_io: true,
          session_files: true,
          multipart_upload: true,
          streaming_download: true,
        },
      });
    }
    if (path === "/v2/platform/dsl-schema" && request.method() === "GET") {
      return fulfillJson(route, {
        attributes: {},
        commands: {},
        enums: {},
        param_groups: {},
        quantities: [],
        schema_sha256: "fixture-dsl-schema-sha256",
        schema_version: "dsl_schema.v1",
      });
    }
    if (path === "/v2/platform/compute/nodes" && request.method() === "GET") {
      return fulfillJson(route, {
        nodes: [],
        schema_version: "compute_nodes.v1",
        stale_after_seconds: 30,
        state: "not_probed",
      });
    }
    if (path === "/v2/sessions/current/visualization/mode-compositions/active") {
      if (request.method() === "GET") {
        return fulfillJson(route, inspectorModeComposition(fixture));
      }
      if (request.method() === "PATCH") {
        const patch = request.postDataJSON() ?? {};
        const composition = inspectorModeComposition(fixture);
        return fulfillJson(route, {
          ...composition,
          revision: composition.revision + 1,
          ...(patch.phase_clock ? { phase_clock: patch.phase_clock } : {}),
        });
      }
    }
    if (path === "/v2/sessions/current/visualization/state" && request.method() === "PATCH") {
      const patch = request.postDataJSON() ?? {};
      fixture.visualizationMutationBodies.push(patch);
      const objectMutation = inspectorVisualizationMutationTarget(patch) === "Object";
      const reject = objectMutation && fixture.visualizationPatchRejectOnce;
      if (reject) fixture.visualizationPatchRejectOnce = false;
      if (!reject) {
        fixture.visualization = mergeInspectorVisualizationState(fixture.visualization, patch);
        fixture.visualization.revision += 1;
      }
      if (objectMutation && fixture.visualizationPatchBarrier) {
        await fixture.visualizationPatchBarrier;
      } else if (fixture.visualizationPatchDelayMs > 0) {
        await new Promise((resolveDelay) => setTimeout(resolveDelay, fixture.visualizationPatchDelayMs));
      }
      if (reject) {
        return fulfillJson(route, { error: { code: "fixture_visualization_reject" } }, 409);
      }
      return fulfillJson(route, fixture.visualization);
    }
    if (path === "/v2/sessions/current/visualization/client-acks" && request.method() === "POST") {
      const body = request.postDataJSON() ?? {};
      return fulfillJson(route, {
        client_id: body.client_id ?? "fixture-client",
        revision: body.revision ?? fixture.revision,
        status: body.status ?? "ready",
      });
    }
    if (path === "/v2/sessions/current/model/transactions" && request.method() === "POST") {
      const body = request.postDataJSON() ?? {};
      if (body.kind === "patch_object_region") {
        const patch = body.patch;
        const patchKeys = patch && typeof patch === "object" && !Array.isArray(patch)
          ? Object.keys(patch)
          : [];
        const metadataPatchKeys = new Set(["enabled", "frame", "name", "priority", "shape"]);
        const object = fixture.scene.objects.find((item) => item.id === body.object_id);
        const sceneRegion = object?.regions?.find((region) => region.region_id === body.region_id);
        const materialRegion = fixture.materialAuditRegionResources.find(
          (region) => region.region_id === body.region_id,
        );
        if (
          !fixture.materialBoundaryAuditEnabled ||
          body.object_id !== "film" ||
          body.region_id !== "material-audit-core" ||
          body.base_revision !== fixture.revision ||
          typeof patch?.name !== "string" ||
          patchKeys.length === 0 ||
          patchKeys.some((key) => !metadataPatchKeys.has(key)) ||
          Object.hasOwn(patch ?? {}, "material_overrides") ||
          !sceneRegion ||
          !materialRegion ||
          fixture.regionMutationBodies.length > 0
        ) {
          fixture.unknownMutationPaths.push(
            request.method() + " " + path + ":invalid-region-metadata-transaction",
          );
          return fulfillJson(
            route,
            { error: { code: "inspector_fixture_invalid_region_patch" } },
            422,
          );
        }
        fixture.regionMutationBodies.push(structuredClone(body));
        const retainedOverrides = structuredClone(sceneRegion.material_overrides ?? []);
        if (fixture.regionPatchDelayMs > 0) {
          await new Promise((done) => setTimeout(done, fixture.regionPatchDelayMs));
        }
        object.regions = object.regions.map((region) =>
          region.region_id === body.region_id
            ? { ...region, ...structuredClone(patch), material_overrides: structuredClone(retainedOverrides) }
            : region,
        );
        Object.assign(materialRegion, structuredClone(patch), {
          material_overrides: structuredClone(retainedOverrides),
        });
        fixture.revision += 1;
        fixture.scene.revision = fixture.revision;
        fixture.manifest.source_scene_revision = fixture.revision;
        fixture.visualization.revision = fixture.revision;
        return fulfillJson(route, {
          committed_scene: fixture.scene,
          scene_revision: fixture.revision,
          transaction_kind: body.kind,
        });
      }
      if (body.kind === "patch_object_geometry") {
        const objectMatches = fixture.scene.objects.filter(
          (candidate) => candidate.id === body.object_id,
        );
        const transform = body.transform;
        const geometry = body.geometry;
        const validTransform = Boolean(
          transform &&
            Array.isArray(transform.pivot) &&
            transform.pivot.length === 3 &&
            transform.pivot.every(Number.isFinite) &&
            Array.isArray(transform.rotation_quat) &&
            transform.rotation_quat.length === 4 &&
            transform.rotation_quat.every(Number.isFinite) &&
            Array.isArray(transform.scale) &&
            transform.scale.length === 3 &&
            transform.scale.every(Number.isFinite) &&
            Array.isArray(transform.translation) &&
            transform.translation.length === 3 &&
            transform.translation.every(Number.isFinite),
        );
        const validGeometry = Boolean(
          geometry?.geometry_kind &&
            geometry?.geometry_params &&
            Array.isArray(geometry.geometry_params.size) &&
            geometry.geometry_params.size.length === 3 &&
            geometry.geometry_params.size.every(
              (value) => Number.isFinite(value) && value > 0,
            ),
        );
        if (
          body.object_id !== "film" ||
          objectMatches.length !== 1 ||
          body.base_revision !== fixture.revision ||
          !validTransform ||
          !validGeometry ||
          fixture.geometryMutationBodies.length > 0
        ) {
          fixture.unknownMutationPaths.push(
            request.method() + " " + path + url.search + ":invalid-or-multiple-object-geometry-write",
          );
          return fulfillJson(
            route,
            { error: { code: "inspector_fixture_invalid_object_geometry_patch" } },
            422,
          );
        }
        fixture.geometryMutationBodies.push(structuredClone(body));
        fixture.geometryPatchPending = true;
        if (fixture.geometryPatchDelayMs > 0) {
          await new Promise((resolveDelay) =>
            setTimeout(resolveDelay, fixture.geometryPatchDelayMs),
          );
        }
        const targetIndex = fixture.scene.objects.findIndex(
          (candidate) => candidate.id === body.object_id,
        );
        fixture.scene.objects[targetIndex] = {
          ...fixture.scene.objects[targetIndex],
          geometry: structuredClone(geometry),
          transform: structuredClone(transform),
        };
        fixture.revision += 1;
        fixture.scene.revision = fixture.revision;
        fixture.manifest.source_scene_revision = fixture.revision;
        fixture.visualization.revision = fixture.revision;
        fixture.geometryPatchPending = false;
        return fulfillJson(route, {
          committed_scene: fixture.scene,
          scene_revision: fixture.revision,
          transaction_kind: body.kind,
        });
      }
      const target = body.target;
      const operationId = body.operation_id;
      const headers = request.headers();
      if (
        body.kind !== "apply_magnetization" ||
        target?.kind !== "object" || target.object_id !== "film" ||
        body.base_revision !== fixture.revision ||
        !/^[a-f0-9]{32}$/.test(operationId) ||
        headers["idempotency-key"] !== operationId ||
        !headers["x-fullmag-session-scope"]
      ) {
        fixture.unknownMutationPaths.push(request.method() + " " + path + url.search);
        return fulfillJson(
          route,
          { error: { code: "inspector_fixture_unknown_transaction", kind: body.kind ?? null } },
          422,
        );
      }
      fixture.textureMutationBodies.push(body);
      if (fixture.texturePatchDelayMs > 0) {
        await new Promise((resolveDelay) => setTimeout(resolveDelay, fixture.texturePatchDelayMs));
      }
      const asset = target.asset;
      const object = fixture.scene.objects.find((candidate) => candidate.id === target.object_id);
      if (!object) return fulfillJson(route, { error: { code: "inspector_fixture_object_missing" } }, 404);
      fixture.revision += 1;
      fixture.scene.revision = fixture.revision;
      fixture.manifest.validated_for_scene_revision = fixture.revision;
      fixture.textureInitialStatePending = true;
      if (asset) {
        fixture.scene.magnetization_assets = [
          ...(fixture.scene.magnetization_assets ?? []).filter((existing) => existing.id !== asset.id),
          asset,
        ];
      }
      object.magnetization_ref = asset?.id ?? null;
      return fulfillJson(route, {
        committed_scene: fixture.scene,
        scene_revision: fixture.revision,
        transaction_kind: body.kind,
        magnetization_apply: {
          operation_id: operationId,
          scene_revision: fixture.revision,
          scopes: [{ object_id: target.object_id }],
          status: "initial_state_pending",
        },
      });
    }
    if (path === "/v2/sessions/current/model/syncs" && request.method() === "POST") {
      return fulfillJson(route, {
        revision: fixture.revision,
        status: "synced",
      });
    }
    if (
      path === "/v2/sessions/current/simulation/commands" &&
      request.method() === "POST" &&
      fixture.fdmBuildGridMode
    ) {
      const body = request.postDataJSON() ?? {};
      fixture.gridCommandBodies.push(body);
      return fulfillJson(route, {
        accepted: true,
        command_id: "fixture-fdm-grid-command",
        error: null,
        request_id: body.client_intent_id ?? null,
      });
    }
    const objectInteractionMatch =
      /^\/v2\/sessions\/current\/model\/objects\/([^/]+)\/interactions\/([^/]+)$/.exec(path);
    if (objectInteractionMatch && request.method() === "GET") {
      const objectId = decodeURIComponent(objectInteractionMatch[1]);
      const interactionKind = decodeURIComponent(objectInteractionMatch[2]);
      const object = fixture.scene.objects.find((candidate) => candidate.id === objectId);
      const entry = object?.physics_stack?.find(
        (candidate) => candidate.kind === interactionKind,
      );
      return fulfillJson(route, {
        enabled: Boolean(entry && entry.enabled !== false),
        interaction_kind: interactionKind,
        object_id: objectId,
        params: entry?.params ?? {},
        present: Boolean(entry),
        scene_revision: fixture.revision,
      });
    }
    if (path === "/v2/sessions/current/model/script/analyze" && request.method() === "POST") {
      const body = request.postDataJSON() ?? {};
      const source = typeof body?.source === "string"
        ? body.source
        : "import fullmag as fm\nstudy = fm.study(\"inspector-fixture\")\n";
      const lineCount = source.split("\n").length;
      return fulfillJson(route, {
        analysis: {
          bindings: [],
          cells: [],
          commands: [],
          constants: [],
          cursor_context: {
            cursor_byte: typeof body?.cursor_byte === "number" ? body.cursor_byte : 0,
            kind: "document",
            position: { col: 0, line: 1 },
            span: { end: 0, start: 0 },
          },
          diagnostics: [],
          has_syntax_errors: false,
          line_count: lineCount,
          style: {
            fm_alias: "fm",
            has_bom: false,
            indent_width: 4,
            line_ending: "lf",
            quote_style: "double",
            study_var: "study",
            trailing_comma: false,
            uses_tabs: false,
          },
          surface: "study_builder",
        },
        matches_applied: true,
        scene_revision: fixture.revision,
        script_revision: fixture.scriptRevision ?? 1,
        source_sha256: "fixture-script-source-sha256",
      });
    }
    if (path === "/v2/sessions/current/model/script/patch" && request.method() === "POST") {
      const body = request.postDataJSON() ?? {};
      const source = typeof body?.source === "string"
        ? body.source
        : "import fullmag as fm\nstudy = fm.study(\"inspector-fixture\")\n";
      const commit = Boolean(body?.commit);
      if (commit) {
        fixture.scriptRevision = (fixture.scriptRevision ?? 1) + 1;
      }
      return fulfillJson(route, {
        base_scene_revision: body?.base_scene_revision ?? fixture.revision,
        committed: commit,
        derived_ops: [],
        patched_source_sha256: "fixture-script-source-sha256",
        result: {
          applied_ops: 0,
          edits: [],
          patched_source: source,
          rebase_conflicts: [],
          rebase_safe: true,
          unpatchable: [],
        },
        script_revision: fixture.scriptRevision ?? 1,
        source_sha256: "fixture-script-source-sha256",
        target_scene_revision: body?.target_scene_revision ?? fixture.revision,
        unpatched_scene_drift: false,
      });
    }
    if (request.method() !== "GET") {
      fixture.unknownMutationPaths.push(`${request.method()} ${path}${url.search}`);
      return fulfillJson(
        route,
        { error: { code: "inspector_fixture_unknown_mutation", path } },
        405,
      );
    }
    if (path === "/v2/sessions") return fulfillJson(route, {
      schema_version: "2.0.0",
      sessions: [{ current: true, name: "Inspector routing smoke", session_id: "inspector-routing-smoke", status: "active" }],
    });
    if (path === "/v2/sessions/current/status") return fulfillJson(route, inspectorSessionStatus(fixture));
    if (path === "/v2/sessions/current/workspace/limit-approvals") return fulfillJson(route, []);
    if (path === "/v2/sessions/current/data/quantities") return fulfillJson(route, {
      quantities: [{
        capability_state: "supported",
        description: "Magnetization",
        domain: "magnetic_only",
        id: "m",
        interactive_preview: true,
        label: "Magnetization",
        location: "cell",
        materializable: true,
        materialization_reason_code: null,
        materialization_state: "complete",
        n_comp: 3,
        normalization_hint: "unit_vector",
        quick_access_label: "m",
        scalar_metric_key: null,
        shape: "vector_field",
        solver_capability: "supported",
        requestable: true,
        renderable: true,
        publication_state: "interactive",
        supports_export: true,
        supports_history: true,
        supports_preview_2d: true,
        supports_preview_3d: true,
        unit: "1",
      }],
      schema_version: "1.0",
    });
    if (/^\/v2\/sessions\/current\/data\/fields\/[^/]+\/availability$/.test(path)) {
      const quantityId = decodeURIComponent(path.split("/").at(-2) ?? "m");
      return fulfillJson(route, {
        carrier_id: url.searchParams.get("scope_id"),
        generation: "inspector-field-generation",
        materialized: true,
        pending: false,
        quantity_id: quantityId,
        reason_code: null,
        revision: fixture.revision,
        scope_id: url.searchParams.get("scope_id"),
        scope_kind: url.searchParams.get("scope_kind") ?? "object",
        state: "ready",
        supported: true,
        target_id: url.searchParams.get("target_id") ?? "object:film",
      });
    }
    if (path === "/v2/sessions/current/model/scene" && request.method() === "GET") {
      recordInspectorSceneResponse(fixture, {
        count: budget.count,
        cumulativeCount: budget.cumulativeCount,
        documentId: budget.documentId,
        limit: requestLimit,
        status: 200,
      });
      return fulfillJson(route, fixture.scene);
    }
    if (path === "/v2/sessions/current/model/script" && request.method() === "GET") {
      const source = "import fullmag as fm\nstudy = fm.study(\"inspector-fixture\")\n";
      return fulfillJson(route, {
        binding_revision: 1,
        bindings: [],
        bytes: Buffer.byteLength(source),
        canonical: true,
        disk_drift: false,
        disk_sha256: null,
        disk_source: null,
        disk_write_policy: "host_dialog_required",
        managed_copy_path: null,
        origin: "generated",
        scene_revision: fixture.revision,
        script_binding_id: "inspector-fixture-binding",
        script_path: "/tmp/inspector-fixture.py",
        script_revision: fixture.scriptRevision ?? 1,
        source,
        source_sha256: "fixture-script-source-sha256",
        unpatched_scene_drift: false,
        unsaved_to_disk: true,
      });
    }
    if (path === "/v2/sessions/current/model/readiness") return fulfillJson(route, {
      blockers: [],
      capabilities: {
        move: { available: true, reason: null },
        rotate: { available: true, reason: null },
        scale: { available: true, reason: null },
      },
      checks: [
        { id: "method", label: "Simulation method", state: "complete", target_resource: "model/study" },
        { id: "domain", label: "Domain policy", state: "complete", target_resource: "meshing/policies/universe", reason: "Automatic domain follows authored geometry." },
        { id: "geometry", label: "Geometry", state: "complete", target_resource: "model/scene" },
        { id: "material", label: "Material", state: "blocked", target_resource: "model/objects/film", reason: "Assign a material to Film." },
        { id: "texture", label: "Initial magnetization", state: "complete", target_resource: "model/objects/film" },
        { id: "interactions", label: "Interactions", state: "complete", target_resource: "model/objects/film" },
        { id: "discretization", label: "Discretization", state: "complete", target_resource: fixture.fdmBuildGridMode ? "model/study" : "meshing/builds/current" },
        { id: "study", label: "Study", state: "blocked", target_resource: "model/study", reason: "Add a study stage." },
        { id: "execution", label: "Execution request", state: "complete", target_resource: "model/study", reason: "Device support is checked during preparation for each run." },
      ],
      ready_to_export: true,
      ready_to_run: false,
      scene_revision: fixture.revision,
    });
    if (path === "/v2/sessions/current/model/frozen-spins") return fulfillJson(route, {
      count: 0,
      definitions: [],
      revision: fixture.revision,
    });
    if (path === "/v2/sessions/current/model/regions") {
      if (!fixture.materialBoundaryAuditEnabled) {
        return fulfillJson(route, { regions: [], revision: fixture.revision });
      }
      return fulfillJson(route, {
        geometry_realization_revision: fixture.revision,
        region_coefficients_revision: fixture.revision,
        region_initial_state_revision: fixture.revision,
        region_membership_revision: fixture.revision,
        region_topology_revision: fixture.revision,
        regions: fixture.materialAuditRegionResources,
        scene_revision: fixture.revision,
      });
    }
    if (
      fixture.materialBoundaryAuditEnabled &&
      path === "/v2/sessions/current/model/region-diagnostics" &&
      request.method() === "GET"
    ) {
      return fulfillJson(route, {
        diagnostics: [],
        region_coefficients_revision: fixture.revision,
        region_initial_state_revision: fixture.revision,
        region_membership_revision: fixture.revision,
        region_topology_revision: fixture.revision,
        scene_revision: fixture.revision,
      });
    }
    if (
      fixture.materialBoundaryAuditEnabled &&
      path === "/v2/sessions/current/data/mesh-region-memberships" &&
      request.method() === "GET"
    ) {
      return fulfillJson(route, {
        mesh_id: "inspector-fixture-mesh",
        mesh_revision: fixture.manifest.revision,
        memberships: fixture.materialAuditRegionResources.map((region) =>
          inspectorMaterialAuditMembership(fixture, region.region_id)),
        unresolved_regions: [],
      });
    }
    const materialMembershipMatch =
      /^\/v2\/sessions\/current\/data\/mesh-region-membership\/([^/]+)$/.exec(path);
    if (
      fixture.materialBoundaryAuditEnabled &&
      request.method() === "GET" &&
      materialMembershipMatch &&
      fixture.materialAuditRegionResources.some((region) =>
        region.region_id === decodeURIComponent(materialMembershipMatch[1])) &&
      url.searchParams.get("owner_object_id") === "film"
    ) {
      return fulfillJson(route, inspectorMaterialAuditMembership(
        fixture, decodeURIComponent(materialMembershipMatch[1]),
      ));
    }
    if (path === "/v2/sessions/current/model/material-fields") return fulfillJson(route, { fields: [], revision: fixture.revision });
    if (path === "/v2/sessions/current/model/couplings") return fulfillJson(route, { couplings: [], revision: fixture.revision });
    if (path === "/v2/sessions/current/model/physics-graph") return fulfillJson(route, { interactions: [], revision: fixture.revision });
    if (path === "/v2/sessions/current/model/current-transports") return fulfillJson(route, { items: [], scene_revision: fixture.revision });
    if (path === "/v2/sessions/current/model/geometry/capabilities") return fulfillJson(route, { csg_capabilities: [], primitive_capabilities: [], revision: fixture.revision });
    if (path === "/v2/sessions/current/model/geometry/validation") return fulfillJson(route, { diagnostics: [], revision: fixture.revision, valid: true });
    if (path === "/v2/sessions/current/model/geometry/diagnostics") {
      return fulfillJson(route, {
        backend_target: fixture.fdmBuildGridMode ? "fdm" : "fem",
        diagnostics: fixture.fdmBuildGridMode
          ? [{
              blocks: ["grid"],
              code: "GRID_EXTENT_REVIEW_REQUIRED",
              geometry_path: "objects/film",
              id: "fixture-grid-extent-problem",
              message: "Grid extent requires operator review.",
              object_id: "film",
              severity: "error",
            }]
          : [],
        scene_revision: fixture.revision,
        status: fixture.fdmBuildGridMode ? "invalid" : "valid",
      });
    }
    if (path === "/v2/sessions/current/model/planar-monitors") return fulfillJson(route, { count: 0, monitors: [], scene_revision: fixture.revision });
    if (path === "/v2/sessions/current/model/universe") return fulfillJson(route, {
      mesh_dirty: false,
      object_bounds_max: INSPECTOR_FILM_BOUNDS_MAX,
      object_bounds_min: INSPECTOR_FILM_BOUNDS_MIN,
      scene_revision: fixture.revision,
      study_universe_mesh: null,
      universe: null,
    });
    if (path === "/v2/sessions/current/simulation/preparation") return fulfillJson(route, inspectorPreparationResource());
    if (path === "/v2/sessions/current/data/domain/meta") return fulfillJson(route, inspectorDomainMeta(fixture));
    if (
      path === "/v2/sessions/current/data/domain/fdm-multilayer-layout" &&
      fixture.fdmBuildGridMode
    ) {
      return fulfillJson(route, {
        airbox: null,
        available: false,
        backend: "fdm",
        common_transform_layout: null,
        domain_generation_id: "1",
        execution_revision: fixture.revision,
        layers: [],
        layout_fingerprint: null,
        layout_revision: fixture.revision,
        observation_revision: fixture.revision,
        requested_mode: "single_grid",
        resolved_mode: "single_grid",
        schema_version: "fdm-multilayer-layout.v1",
        strategy: "single_grid",
        unavailable_reason: "single_grid_session",
      });
    }
    if (
      path === "/v2/sessions/current/data/fdm-region-memberships" &&
      fixture.fdmBuildGridMode
    ) {
      return fulfillEmpty(route, 204);
    }
    if (path === "/v2/sessions/current/data/fields") return fulfillJson(route, inspectorFieldCatalog(fixture));
    if (path === "/v2/sessions/current/visualization/state") return fulfillJson(route, fixture.visualization);
    if (path === "/v2/sessions/current/meshing/meshes/shared-domain/manifest") return fulfillJson(route, fixture.manifest);
    if (path === "/v2/sessions/current/meshing/builds") return fulfillJson(route, { history: [], revision: 7 });
    if (path === "/v2/sessions/current/meshing/capabilities") return fulfillJson(route, { mesh_adaptivity_state: null, mesh_capabilities: null, revision: 7 });
    if (path === "/v2/sessions/current/meshing/mesh/periodic_pairs.v1") return fulfillJson(route, {
      pairs: [],
      revision: 7,
      schema_version: "periodic_pairs.v1",
      status: "unavailable",
      status_reasons: ["Fixture mesh has no periodic boundaries."],
    });
    if (path === "/v2/sessions/current/meshing/policies/universe") return fulfillJson(route, { config: { hmax: 1e-8 }, revision: 7 });
    if (/^\/v2\/sessions\/current\/meshing\/policies\/objects\/[^/]+$/.test(path)) {
      return fulfillJson(route, { config: null, inherited_config: { hmax: 1e-8 }, revision: 7 });
    }
    if (path === "/v2/sessions/current/meshing/semantics") return fulfillJson(route, {
      mesh_build_diagnostics: null,
      object_configs: [],
      render_only_controls_do_not_change_solver_domain: true,
      revision: 7,
      shared_domain_config: {},
      solver_mesh: null,
      universe_config: null,
    });
    if (path === "/v2/sessions/current/meshing/summary") return fulfillJson(route, { effective_airbox_target: { hmax: 1e-8 }, revision: 7 });
    if (path === "/v2/sessions/current/meshing/quality-gates") return fulfillJson(route, { gates: { status: "pass", checks: [] }, revision: 7 });
    if (path === "/v2/sessions/current/meshing/size-fields") return fulfillJson(route, { realized_size_fields: { fields: [] }, revision: 7 });
    if (path === "/v2/sessions/current/meshing/meshes/shared-domain/quality-gates") return fulfillJson(route, {
      gates: null,
      mixed_certificate: {
        certificate_fingerprint: null,
        certificate_schema_version: null,
        certificate_status: null,
        family_gates: [],
        mesh_revision: 7,
        reason: "Fixture mesh has no certified quality-gate certificate.",
        status: "unavailable",
        topology_fingerprint: null,
      },
      revision: 7,
    });
    if (path === "/v2/sessions/current/meshing/meshes/shared-domain/realized-size-fields") return fulfillJson(route, {
      realized_size_fields: {
        fields: [],
        reason: "Fixture mesh has no realized size fields.",
        source: "fixture",
      },
      revision: 7,
    });
    if (path === "/v2/sessions/current/meshing/meshes/shared-domain/report") return fulfillJson(route, { report: null, revision: 7 });
    if (path === "/v2/sessions/current/meshing/meshes/shared-domain/quality") return fulfillJson(route, { quality: null, revision: 7 });
    if (path === "/v2/sessions/current/meshing/meshes/universe/report") return fulfillJson(route, { report: null, revision: 7 });
    if (path === "/v2/sessions/current/meshing/meshes/universe/quality") return fulfillJson(route, { quality: null, revision: 7 });
    if (/^\/v2\/sessions\/current\/meshing\/meshes\/objects\/[^/]+\/report$/.test(path)) {
      return fulfillJson(route, { report: null, revision: 7 });
    }
    if (/^\/v2\/sessions\/current\/meshing\/meshes\/objects\/[^/]+\/quality$/.test(path)) {
      return fulfillJson(route, { quality: null, revision: 7 });
    }
    if (/^\/v2\/sessions\/current\/meshing\/meshes\/objects\/[^/]+\/size-field$/.test(path)) {
      return fulfillJson(route, { size_field: null, revision: 7 });
    }
    if (/^\/v2\/sessions\/current\/meshing\/meshes\/objects\/[^/]+\/topology$/.test(path)) {
      return fulfillTopology(route, fixture.topology, fixture.manifest);
    }
    if (path === "/v2/sessions/current/meshing/builds/current") {
      const failedCandidate = process.env.CONTROL_ROOM_INSPECTOR_RETAINED_MESH === "1";
      return fulfillJson(route, {
        active_build: null,
        last_build_error: failedCandidate ? "fixture mesher rejected the candidate" : null,
        last_build_summary: {
          build_id: "mesh:inspector-good",
          mesh_name: fixture.manifest.mesh_name,
          source_scene_revision: fixture.revision,
          status: "completed",
        },
        mesh_pipeline_status: [{ id: "fixture-complete", status: failedCandidate ? "failed" : "completed" }],
        revision: 7,
      });
    }
    if (path === "/v2/sessions/current/meshing/builds/latest-successful") {
      const failedCandidate = process.env.CONTROL_ROOM_INSPECTOR_RETAINED_MESH === "1";
      return fulfillJson(route, {
        last_build_error: failedCandidate ? "fixture mesher rejected the candidate" : null,
        last_success: {
          build_id: "mesh:inspector-good",
          mesh_name: fixture.manifest.mesh_name,
          provenance: { scene_revision: fixture.revision },
          source_scene_revision: fixture.revision,
          status: "completed",
        },
        revision: 7,
        source_scene_revision: fixture.revision,
      });
    }
    if (path === "/v2/sessions/current/meshing/region-memberships") return fulfillJson(route, { memberships: [], revision: 7 });
    if (path === "/v2/sessions/current/simulation/stages/results") {
      return fulfillJson(route, {
        revision: "study-results:" + fixture.revision,
        project_id: "inspector-routing-smoke",
        scene_revision: fixture.revision,
        authored_input_sha256: null,
        authored_stage_ids: [],
        results: [],
        next_cursor: null,
      });
    }
    if (path === "/v2/sessions/current/simulation/stages/execution") {
      const modal = fixture.analysisProduct === "modal_eigen";
      const stageId = modal ? "eigen-dispersion" : "frequency-response";
      const stageKind = modal ? "eigenmodes" : "frequency_response";
      return fulfillJson(route, {
        active_stage_index: null,
        active_stage_kind: null,
        completed_stage_indexes: [0],
        revision: fixture.revision,
        run_id: "inspector-run",
        runtime_state: "completed",
        session_epoch: "inspector-session-epoch-1",
        session_id: "inspector-routing-smoke",
        stage_statuses: ["completed"],
        stages: [
          {
            converged: true,
            index: 0,
            kind: stageKind,
            label: modal ? "Finite FMR Modes" : "Frequency Response",
            stage_id: stageId,
            status: "completed",
          },
        ],
        total_stages: 1,
      });
    }
    if (path === "/v2/sessions/current/simulation/solver/status") return fulfillJson(route, { can_accept_commands: true, is_busy: false, runtime_state: "idle", revision: fixture.revision });
    if (
      path === "/v2/sessions/current/simulation/commands/fixture-fdm-grid-command" &&
      fixture.fdmBuildGridMode
    ) {
      const requestBody = fixture.gridCommandBodies.at(-1) ?? {};
      return fulfillJson(route, {
        client_intent_id: requestBody.client_intent_id ?? null,
        command_id: "fixture-fdm-grid-command",
        completion_status: "completed",
        kind: "fdm_grid_refresh",
        reason: "explicit_build_grid",
        resource_invalidations: [
          { resource_key: "data/domain/meta", revision: fixture.revision + 1 },
        ],
        seq: fixture.revision + 1,
        status: "completed",
      });
    }
    if (path === "/v2/sessions/current/simulation/commands") {
      const commandBody = fixture.fdmBuildGridMode
        ? fixture.gridCommandBodies.at(-1)
        : null;
      const commands = commandBody
        ? [{
            client_intent_id: commandBody.client_intent_id ?? null,
            command_id: "fixture-fdm-grid-command",
            completed_at_unix_ms: Date.now(),
            completion_status: "completed",
            created_at_unix_ms: Date.now(),
            kind: "fdm_grid_refresh",
            reason: "explicit_build_grid",
            seq: fixture.revision + 1,
            status: "completed",
          }]
        : [];
      return fulfillJson(route, {
        accepted_count: 0,
        can_accept_commands: true,
        commands,
        completed_count: commands.length,
        dispatched_count: 0,
        failed_count: 0,
        pending_count: 0,
        rejected_count: 0,
        revision: fixture.revision + commands.length,
        running_count: 0,
        runtime_controls: [],
      });
    }
    if (
      path === "/v2/sessions/current/diagnostics/engine-log" &&
      fixture.fdmBuildGridMode
    ) {
      return fulfillJson(route, { entries: [], revision: 1, total: 0 });
    }
    if (path === "/v2/sessions/current/data/artifacts") return fulfillJson(route, []);
    if (path === "/v2/sessions/current/data/scalars") return fulfillJson(route, {
      columns: (url.searchParams.get("columns") ?? "").split(",").filter(Boolean),
      returned_rows: 0,
      revision: fixture.revision,
      rows: [],
      total_rows: 0,
    });
    if (path === "/v2/sessions/current/data/tables") return fulfillJson(route, { revision: fixture.revision, tables: [] });
    if (path === "/v2/sessions/current/persistence/checkpoints") return fulfillJson(route, { checkpoints: [], revision: fixture.revision });
    if (
      request.method() === "GET" &&
      (path === "/v2/sessions/current/simulation/runs/current" ||
        path === "/v2/sessions/current/simulation/runs/inspector-run")
    ) {
      return fulfillJson(route, {
        artifact_dir: "/tmp/inspector-run",
        requested_backend: "fem",
        requested_device: "cpu",
        requested_mode: "frequency-domain",
        requested_precision: "double",
        revision: fixture.revision,
        run_id: "inspector-run",
        session_id: "inspector-routing-smoke",
        started_at: "2026-08-11T12:00:00Z",
        status: "completed",
        total_steps: 1,
      });
    }
    if (path === "/v2/sessions/current/simulation/objects/film/metrics") return fulfillJson(route, inspectorObjectMetrics());
    if (/^\/v2\/sessions\/current\/analysis\/results\/runs\/[^/]+\/datasets$/.test(path)) {
      return fulfillJson(route, {
        items: [],
        next_cursor: null,
        revision: "inspector-fixture",
        run_id: path.split("/")[6],
        schema_version: "analysis-result-index.v1",
        status: "ready",
        total_count: 0,
      });
    }
    if (path === "/v2/sessions/current/analysis/references/analytic-models") {
      return fulfillJson(route, { models: [], schema_version: "analytic-reference-models.v1" });
    }
    if (path === "/v2/sessions/current/analysis/postprocessing/definitions") {
      return fulfillJson(route, {
        count: 0,
        definitions: [],
        scene_revision: fixture.scene.revision,
      });
    }
    if (path === "/v2/sessions/current/analysis/frequency-domain/manifest.v1") {
      await fulfillOrHoldModalBranchPlotRefresh(
        route,
        fixture,
        path,
        inspectorFrequencyManifest(fixture),
      );
      return;
    }
    if (path === "/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v2") return fulfillJson(route, inspectorFrequencySpectrum(fixture));
    if (path === "/v2/sessions/current/analysis/frequency-domain/eigen/branches.v2") {
      await fulfillOrHoldModalBranchPlotRefresh(
        route,
        fixture,
        path,
        inspectorFrequencyBranches(fixture),
      );
      return;
    }
    const eigenModeMatch = /^\/v2\/sessions\/current\/analysis\/frequency-domain\/eigen\/modes\/(\d+)\/(\d+)$/.exec(path);
    if (eigenModeMatch) {
      return fulfillJson(route, inspectorFrequencyMode(
        fixture,
        Number(eigenModeMatch[1]),
        Number(eigenModeMatch[2]),
      ));
    }
    if (path === "/v2/sessions/current/analysis/frequency-domain/eigen/dispersion") {
      const race = fixture.modalDispersionRace;
      if (fixture.analysisProduct === "modal_eigen" && race?.phase === "run-a-delayed") {
        race.runARequestCount += 1;
        const runAResponse = inspectorFrequencyDispersion(
          fixture,
          INSPECTOR_MODAL_DISPERSION_OWNER_A,
        );
        await race.oldCsvGate;
        race.runAResponseCount += 1;
        return fulfillJson(route, runAResponse);
      }
      return fulfillJson(
        route,
        inspectorFrequencyDispersion(
          fixture,
          fixture.analysisProduct === "modal_eigen"
            ? INSPECTOR_MODAL_DISPERSION_OWNER_B
            : null,
        ),
      );
    }
    if (path === "/v2/sessions/current/analysis/frequency-domain/eigen/diagnostics.v2") return fulfillJson(route, inspectorFrequencyDiagnostics());
    if (path === "/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep") return fulfillJson(route, inspectorFrequencyResponseSweep(fixture));
    const responsePointMatch = /^\/v2\/sessions\/current\/analysis\/frequency-domain\/response\/frequency-points\/(\d+)$/.exec(path);
    if (
      fixture.analysisProduct === "driven_response" &&
      responsePointMatch &&
      String(Number(responsePointMatch[1])) === responsePointMatch[1]
    ) {
      const responsePoint = inspectorFrequencyResponsePointResource(
        fixture,
        Number(responsePointMatch[1]),
      );
      if (responsePoint) return fulfillJson(route, responsePoint);
    }
    if (
      request.method() === "GET" &&
      path === INSPECTOR_RESPONSE_CANCEL_REQUESTED_PATH
    ) {
      return fulfillJson(route, {
        ...INSPECTOR_RESPONSE_CANCEL_REQUESTED_NOT_FOUND_BODY,
      }, 404);
    }
    if (path === "/v2/sessions/current/analysis/frequency-domain/response/progress.v1") {
      return fulfillJson(route, inspectorFrequencyResponseProgress(fixture));
    }
    if (path.includes("/analysis/frequency-domain/") && path.endsWith("/meta")) {
      return fulfillJson(route, inspectorFieldMeta(path, fixture));
    }
    if (path.includes("/data/fields/") && path.endsWith("/meta")) return fulfillJson(route, inspectorFieldMeta(path, fixture));
    if (path.includes("/data/fields/") && path.endsWith("/samples/vector")) {
      if (fixture.textureInitialStatePending) return fulfillEmpty(route, 204);
      const fieldVector = inspectorFieldVector(path, fixture);
      return fulfillBinary(route, fieldVector.buffer, 200, fieldVector.headers);
    }
    if (path === "/v2/sessions/current/data/domain/topology") {
      return fulfillTopology(route, fixture.topology, fixture.manifest);
    }
    fixture.unknownGetPaths.push(`${request.method()} ${path}${url.search}`);
    return fulfillJson(
      route,
      { error: { code: "inspector_fixture_unknown_resource", path } },
      404,
    );
  });
}

async function waitForInspectorRequestQuiet(page, fixture) {
  const deadline = Date.now() + INSPECTOR_REQUEST_TIMEOUT_MS;
  let previousCount = fixture.requests.length;
  let quietSince = Date.now();
  while (Date.now() < deadline) {
    await page.waitForTimeout(100);
    if (fixture.requests.length !== previousCount) {
      previousCount = fixture.requests.length;
      quietSince = Date.now();
      continue;
    }
    if (Date.now() - quietSince >= INSPECTOR_REQUEST_QUIET_MS) return;
  }
  throw new Error(
    `Inspector requests did not settle before smoke completion: ${JSON.stringify(fixture.requests.slice(-20))}`,
  );
}

function mergeInspectorVisualizationState(state, patch) {
  return {
    ...state,
    ...patch,
    layers: { ...state.layers, ...(patch.layers ?? {}) },
    ...(patch.planar && state.planar
      ? {
          planar: {
            ...state.planar,
            ...patch.planar,
            layers: { ...state.planar.layers, ...(patch.planar.layers ?? {}) },
          },
        }
      : {}),
    quantity: { ...state.quantity, ...(patch.quantity ?? {}) },
    revision: state.revision,
  };
}

function inspectorSessionStatus(fixture) {
  const discretization = fixture.fdmBuildGridMode ? "fdm" : "fem";
  return {
    api_contract_version: "1.0.0",
    capabilities: {
      algorithms_available: ["llg_overdamped", "projected_gradient_bb"],
      binary_fields: true,
      cell_fields: true,
      eigen_modes: true,
      explicit_topology: !fixture.fdmBuildGridMode,
      gpu_telemetry: false,
      node_fields: true,
      preview_2d: true,
      preview_3d: true,
      scalar_history: true,
      structured_grid: fixture.fdmBuildGridMode,
      ...(fixture.physicsGuardEnabled
        ? { active_lane: inspectorPhysicsGuardLane() }
        : {}),
    },
    display: { active_quantity_id: "m", field_component: "magnitude", view_mode: "3d", vector_glyphs: true },
    domain: {
      cell_count: fixture.fdmBuildGridMode ? 32 : 3,
      discretization,
      generation_id: 1,
    },
    energies: {},
    lifecycle: {
      commandability: "allowed",
      connectivity: "connected",
      session_resource: "active",
      solver: "idle",
    },
    metrics: { steps_per_second: null, total: { steps: 0, time_seconds: 0 }, total_steps: 0, uptime_seconds: 0 },
    resources: {
      artifact_revision: 0,
      artifacts_revision: 0,
      command_completion_revision: 0,
      commands_revision: fixture.revision,
      display_revision: fixture.visualization.revision,
      domain_generation_id: 1,
      engine_log_revision: 0,
      field_catalog_revision: 1,
      field_revision: 1,
      fields_revision: 1,
      mesh_build_revision: 7,
      mesh_revision: 7,
      scalars_revision: 0,
      scene_revision: fixture.revision,
      simulation_preparation_revision: 1,
      solver_profile_revision: 0,
      stages_revision: fixture.revision,
      topology_revision: 7,
      visualization_state_revision: fixture.visualization.revision,
      workspace_revision: 1,
    },
    // Analyze resolves the same run both as current and by its published ID.
    run: {
      requested_device: "cpu",
      resolved_device: "cpu",
      run_id: "inspector-run",
      selection_reason: "fixture",
      solver_steps: 1,
      solver_time: 0,
      stage_count: 1,
      stage_index: 0,
      stage_label: "frequency-domain",
      started_at: "2026-08-11T12:00:00Z",
    },
    runtime_bundle_version: "inspector-routing-smoke",
    session: {
      created_at: "2026-08-11T00:00:00.000Z",
      name: "Inspector routing smoke",
      request_scope_epoch: "inspector-request-scope-1",
      session_epoch: "inspector-session-epoch-1",
      session_id: "inspector-routing-smoke",
      workspace_root: "/tmp/fullmag-inspector-routing-smoke",
    },
    solver: { state: "idle" },
  };
}

function inspectorPhysicsGuardLane() {
  const supported = (reason) => ({
    reason,
    reason_code: "capability_supported",
    requires: ["discretization:fem"],
    state: "supported",
  });
  return {
    authored: {
      backend: "fem",
      discretization: "fem",
      device: "cpu",
      mode: "strict",
      precision: "double",
    },
    operations: {
      "interaction.bulk_dmi": supported("Bulk DMI is visible in the FEM authoring catalog."),
      "interaction.cubic_anisotropy": supported("Cubic anisotropy is visible in the FEM authoring catalog."),
      "interaction.demag": supported("Demagnetization is supported by the FEM fixture lane."),
      "interaction.exchange": supported("Exchange is supported by the FEM fixture lane."),
      "interaction.interfacial_dmi": supported("Interfacial DMI is supported by the FEM fixture lane."),
      "interaction.magnetoelastic": supported("Magnetoelasticity is visible in the FEM authoring catalog."),
      "interaction.oersted_field": supported("Oersted fields are visible in the FEM authoring catalog."),
      "interaction.rotated_interfacial_dmi": supported("Rotated interfacial DMI is supported by the FEM fixture lane."),
      "interaction.spin_torque": supported("Spin torque is visible in the FEM authoring catalog."),
      "interaction.current_transport": supported("Current transport is visible in the FEM authoring catalog."),
      "interaction.uniaxial_anisotropy": supported("Uniaxial anisotropy is supported by the FEM fixture lane."),
      "interaction.zeeman": supported("Zeeman field is supported by the FEM fixture lane."),
    },
    qualification: {
      reason: "Smoke fixture checks authoring guards only; scientific qualification is not asserted.",
      status: "not_asserted",
    },
    requested: {
      backend: "fem",
      discretization: "fem",
      device: "cpu",
      mode: "strict",
      precision: "double",
    },
    resolved: {
      backend: "fem",
      discretization: "fem",
      device: "cpu",
      mode: "strict",
      precision: "double",
    },
    schema_version: "active-lane-capabilities.v2",
    source: {
      authored_intent: "problem_ir.runtime_selection",
      capability_profile_version: "inspector-smoke",
      effective_request: "session.runtime_resolution",
      engine_id: "fem_cpu_reference",
      // Simulate the planner-owned API resource; this is not a scientific solve.
      kind: "planner",
    },
  };
}

function inspectorPreparationResource() {
  return {
    active_stage_id: null,
    completed_at_unix_ms: 1,
    failure: null,
    log_tail: [],
    preparation_id: "inspector-routing-preparation",
    requested_execution: null,
    resolved_execution: null,
    revision: 1,
    started_at_unix_ms: 0,
    stages: [],
    status: "ready",
  };
}

function inspectorObjectMetrics() {
  return {
    energies: {
      anisotropy: null,
      demag: null,
      dmi: null,
      exchange: null,
      total: null,
      zeeman: null,
    },
    has_solver_sample: false,
    magnetization_average: { mx: 1, my: 0, mz: 0 },
    object_id: "film",
    revision: 1,
    source: "fixture",
    step: 0,
    time_seconds: 0,
  };
}

function inspectorDomainMeta(fixture) {
  if (fixture.fdmBuildGridMode) {
    return {
      bounds: { max: [8e-9, 4e-9, 1e-9], min: [0, 0, 0] },
      coordinate_system: "cartesian",
      counts: { cells: 32 },
      dimension: 3,
      discretization: "fdm",
      domain_id: "inspector-routing-fdm-domain",
      generation_id: 1,
      grid: {
        origin: [0, 0, 0],
        shape: [8, 4, 1],
        spacing: [1e-9, 1e-9, 1e-9],
      },
      units: { length: "m" },
    };
  }
  return {
    bounds: { max: [5e-7, 5e-7, 5e-7], min: [-5e-7, -5e-7, -5e-7] },
    counts: { cells: 3, nodes: 12 },
    discretization: "fem",
    domain_id: "inspector-routing-domain",
    generation_id: 1,
    units: "m",
  };
}

function inspectorFieldCatalog(fixture) {
  if (fixture.textureInitialStatePending) {
    return { domain_generation_id: 1, quantities: [], revision: fixture.revision };
  }
  return {
    domain_generation_id: 1,
    quantities: ["m", "H_eff", "H_demag", "H_ext"].map((quantity_id) => ({
      available: true,
      components: 3,
      domain_generation_id: 1,
      field_revision: 1,
      kind: "vector",
      label: quantity_id,
      location: fixture.fdmBuildGridMode ? "cells" : "nodes",
      quantity_id,
      state: "complete",
      unit: quantity_id === "m" ? "1" : "A/m",
    })),
    revision: 1,
  };
}

function inspectorFieldMeta(path, fixture = {}) {
  const encoded = path.split("/data/fields/")[1]?.split("/")[0] ?? "m";
  const eigenMatch = /\/eigen\/mode-field\/(\d+)\/(\d+)\/meta$/.exec(path);
  const responseMatch = /\/response\/field\/(\d+)\/meta$/.exec(path);
  const responseField = responseMatch !== null;
  const responseIndex = responseField ? Number(responseMatch[1]) : null;
  const responseArrayPath = responseIndex == null
    ? null
    : `response/field_payloads.zarr/frequency_${String(responseIndex).padStart(4, "0")}/vector_xyz_complex`;
  const fieldId = eigenMatch
    ? `analysis:eigen:sample-${eigenMatch[1].padStart(4, "0")}:mode-${eigenMatch[2].padStart(4, "0")}`
    : responseMatch
      ? `analysis:frequency-response:frequency-${responseMatch[1].padStart(4, "0")}`
      : decodeURIComponent(encoded);
  if (fixture.modalDispersionOwnershipRegression && eigenMatch) {
    return {
      artifact_path: INSPECTOR_MODAL_FIELD_PAYLOAD_PATH,
      available_views: [
        "complex",
        "real",
        "imag",
        "abs",
        "amplitude",
        "phase",
        "phase_rotated_real",
      ],
      binary_layout: "complex_f64_pairs_little_endian",
      component_basis: "global_xyz",
      component_count: 3,
      components: ["x", "y", "z"],
      complex_pair_count: 36,
      default_phase_rad: 0,
      default_view: "phase_rotated_real",
      field_id: fieldId,
      missing_reason: null,
      payload_encoding: "f64_interleaved_real_imag_xyz",
      payload_value_count: 72,
      quantity: "delta_m",
      resource_key: `/v2/sessions/current/data/fields/${encodeURIComponent(fieldId)}/samples/vector?view=phase_rotated_real&phase_rad=0`,
      schema_version: "frequency_domain_mode_field.v1",
      source_family: "analysis/eigen",
      status: "ready",
      storage_format: "zarr",
      value_kind: "complex_spatial_vector",
      zarr_array_path: INSPECTOR_MODAL_FIELD_ARRAY_PATH,
      zarr_chunk_path: INSPECTOR_MODAL_FIELD_PAYLOAD_PATH,
      zarr_chunk_shape: [12, 3, 2],
      zarr_compressor: null,
      zarr_dtype: "<f8",
      zarr_shape: [12, 3, 2],
      zarr_store_path: "eigen/mode_fields.zarr",
    };
  }
  const resourceKey = `/v2/sessions/current/data/fields/${responseField ? fieldId : encodeURIComponent(fieldId)}/samples/vector?view=phase_rotated_real&phase_rad=0`;
  return {
    artifact_path: responseIndex != null
      ? inspectorFrequencyResponseFieldPayloadPath(responseIndex)
      : `${fieldId}.field.v2.bin`,
    available_views: responseField
      ? ["complex", "real", "imag", "abs", "amplitude", "phase", "phase_rotated_real"]
      : ["complex", "real", "imag", "abs", "phase_rotated_real"],
    binary_layout: responseField ? "complex_f64_pairs_little_endian" : undefined,
    component_basis: "global_xyz",
    component_count: 3,
    components: ["x", "y", "z"],
    complex_pair_count: responseField ? 96 : undefined,
    default_phase_rad: 0,
    default_view: "phase_rotated_real",
    field_id: fieldId,
    missing_reason: null,
    payload_encoding: responseField ? "f64_interleaved_real_imag_xyz" : undefined,
    payload_value_count: responseField ? 192 : undefined,
    quantity: "delta_m",
    resource_key: resourceKey,
    schema_version: eigenMatch
      ? "frequency_domain_eigen_mode_field.v1"
      : "frequency_domain_response_field.v1",
    source_family: eigenMatch
      ? "analysis/eigen"
      : "analysis/frequency-response",
    stats: { max: 1, min: 0 },
    status: "ready",
    storage_format: responseField ? "zarr" : undefined,
    unit: "1",
    value_kind: responseField ? "complex_spatial_vector" : "complex_vector",
    zarr_array_path: responseArrayPath ?? undefined,
    zarr_chunk_path: responseIndex == null
      ? undefined
      : inspectorFrequencyResponseFieldPayloadPath(responseIndex),
    zarr_chunk_shape: responseField ? [32, 3, 2] : undefined,
    zarr_compressor: responseField ? null : undefined,
    zarr_dtype: responseField ? "<f8" : undefined,
    zarr_shape: responseField ? [32, 3, 2] : undefined,
    zarr_store_path: responseField ? "response/field_payloads.zarr" : undefined,
  };
}

function inspectorFieldVector(path, fixture = {}) {
  const encoded = path.split("/data/fields/")[1]?.split("/")[0] ?? "m";
  const quantityId = decodeURIComponent(encoded);
  if (
    fixture.modalDispersionOwnershipRegression &&
    quantityId === INSPECTOR_MODAL_FIELD_ID
  ) {
    const modeField = makeInspectorModalModeFieldVector(quantityId);
    return {
      buffer: modeField.buffer,
      headers: {
        "x-fullmag-component": "full",
        "x-fullmag-domain-generation-id": INSPECTOR_MODAL_DOMAIN_GENERATION_ID,
        "x-fullmag-encoding": "FMVP;version=5",
        "x-fullmag-field-indexing": "full_domain",
        "x-fullmag-field-revision": modeField.fieldRevision,
        "x-fullmag-mesh-topology-hash": INSPECTOR_MODAL_TOPOLOGY_HEADER_HASH,
        "x-fullmag-n-comp": "6",
        "x-fullmag-payload-state": "current",
        "x-fullmag-point-count": "12",
        "x-fullmag-quantity-id": quantityId,
        "x-fullmag-value-count": "72",
      },
    };
  }
  const grid = [8, 4, 1];
  const valueCount = grid[0] * grid[1] * grid[2] * 3;
  const buffer = new ArrayBuffer(48 + valueCount * Float64Array.BYTES_PER_ELEMENT);
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMVP"].entries()) view.setUint8(index, code.charCodeAt(0));
  view.setUint8(4, 2);
  view.setUint8(5, 1);
  view.setUint8(6, 3);
  view.setUint32(12, valueCount, true);
  view.setUint32(16, grid[0], true);
  view.setUint32(20, grid[1], true);
  view.setUint32(24, grid[2], true);
  new TextEncoder().encodeInto(quantityId, new Uint8Array(buffer, 28, 16));
  const values = new Float64Array(buffer, 48);
  for (let index = 0; index < valueCount; index += 3) {
    values[index] = 1;
    values[index + 1] = 0.2;
    values[index + 2] = 0.1;
  }
  return { buffer, headers: {} };
}

function makeInspectorModalModeFieldVector(quantityId) {
  const encoder = new TextEncoder();
  const scopeKindBytes = encoder.encode("full");
  const domainGenerationIdBytes = encoder.encode(
    INSPECTOR_MODAL_DOMAIN_GENERATION_ID,
  );
  const quantityIdBytes = encoder.encode(quantityId);
  const metadataLength =
    (88 + scopeKindBytes.byteLength + domainGenerationIdBytes.byteLength + quantityIdBytes.byteLength + 7) &
    ~7;
  const grid = [12, 1, 1];
  const valueCount = 72;
  const valuesOffset = 48 + metadataLength;
  const buffer = new ArrayBuffer(
    valuesOffset + valueCount * Float64Array.BYTES_PER_ELEMENT,
  );
  const header = new DataView(buffer);
  for (const [index, code] of [..."FMVP"].entries()) {
    header.setUint8(index, code.charCodeAt(0));
  }
  header.setUint8(4, 5);
  header.setUint8(5, 1);
  header.setUint8(6, 6);
  header.setUint32(8, metadataLength, true);
  header.setUint32(12, valueCount, true);
  header.setUint32(16, grid[0], true);
  header.setUint32(20, grid[1], true);
  header.setUint32(24, grid[2], true);
  new Uint8Array(buffer, 28, 16).set(quantityIdBytes.subarray(0, 16));

  const metadata = new DataView(buffer, 48, metadataLength);
  for (const [index, code] of [..."FMMI"].entries()) {
    metadata.setUint8(index, code.charCodeAt(0));
  }
  metadata.setUint16(4, 4, true);
  metadata.setUint16(8, domainGenerationIdBytes.byteLength, true);
  metadata.setBigUint64(16, BigInt(INSPECTOR_MODAL_MESH_TOPOLOGY_REVISION), true);
  const topologyHashBytes = new Uint8Array(32);
  for (let index = 0; index < topologyHashBytes.length; index += 1) {
    topologyHashBytes[index] = Number.parseInt(
      INSPECTOR_MODAL_TOPOLOGY_HASH.slice(index * 2, index * 2 + 2),
      16,
    );
  }
  new Uint8Array(buffer, 48 + 24, 32).set(topologyHashBytes);
  metadata.setUint32(56, 0, true);
  metadata.setUint32(60, 0, true);
  metadata.setUint16(64, scopeKindBytes.byteLength, true);
  metadata.setBigUint64(68, BigInt(0), true);
  metadata.setUint16(80, quantityIdBytes.byteLength, true);

  let stringOffset = 48 + 88;
  new Uint8Array(buffer, stringOffset, scopeKindBytes.byteLength).set(scopeKindBytes);
  stringOffset += scopeKindBytes.byteLength;
  // scope_id is intentionally empty for this full-domain field.
  new Uint8Array(buffer, stringOffset, domainGenerationIdBytes.byteLength).set(
    domainGenerationIdBytes,
  );
  stringOffset += domainGenerationIdBytes.byteLength;
  // The optional source metadata group is wholly absent.
  new Uint8Array(buffer, stringOffset, quantityIdBytes.byteLength).set(
    quantityIdBytes,
  );

  const payloadView = new DataView(buffer, valuesOffset);
  for (let point = 0; point < grid[0]; point += 1) {
    const phase = (point / grid[0]) * Math.PI * 2;
    const amplitude = 0.35 + point * 0.01;
    for (let component = 0; component < 3; component += 1) {
      const componentPhase = phase + component * 0.4;
      const valueOffset = (point * 6 + component * 2) * Float64Array.BYTES_PER_ELEMENT;
      payloadView.setFloat64(valueOffset, amplitude * Math.cos(componentPhase), true);
      payloadView.setFloat64(
        valueOffset + Float64Array.BYTES_PER_ELEMENT,
        amplitude * Math.sin(componentPhase),
        true,
      );
    }
  }

  return {
    buffer,
    fieldRevision: inspectorAnalysisPayloadRevision(
      INSPECTOR_MODAL_FIELD_PAYLOAD_PATH,
      valueCount * Float64Array.BYTES_PER_ELEMENT,
    ),
  };
}

function inspectorAnalysisPayloadRevision(relativePath, byteLength) {
  const hashPrime = BigInt("1099511628211");
  let domainRevision = BigInt("1469598103934665603");
  for (const byte of new TextEncoder().encode(INSPECTOR_MODAL_DOMAIN_GENERATION_ID)) {
    domainRevision ^= BigInt(byte);
    domainRevision = BigInt.asUintN(64, domainRevision * hashPrime);
  }
  if (domainRevision === BigInt(0)) domainRevision = BigInt(1);

  let hash = domainRevision ^ BigInt(byteLength);
  for (const byte of new TextEncoder().encode(relativePath)) {
    hash = BigInt.asUintN(64, hash * hashPrime + BigInt(byte));
  }
  return hash.toString();
}

function assertInspectorModalModeFieldMetadata(metadata) {
  const requiredViews = [
    "complex",
    "real",
    "imag",
    "abs",
    "amplitude",
    "phase",
    "phase_rotated_real",
  ];
  assert(
    metadata.schema_version === "frequency_domain_mode_field.v1" &&
      metadata.status === "ready" &&
      metadata.field_id === INSPECTOR_MODAL_FIELD_ID &&
      metadata.value_kind === "complex_spatial_vector" &&
      metadata.component_basis === "global_xyz" &&
      metadata.component_count === 3 &&
      Array.isArray(metadata.components) &&
      metadata.components.join(",") === "x,y,z" &&
      metadata.payload_encoding === "f64_interleaved_real_imag_xyz" &&
      metadata.binary_layout === "complex_f64_pairs_little_endian" &&
      metadata.complex_pair_count === 36 &&
      metadata.payload_value_count === 72 &&
      Array.isArray(metadata.available_views) &&
      requiredViews.every((view) => metadata.available_views.includes(view)),
    `Matched mode-field metadata does not satisfy the canonical complex XYZ contract: ${JSON.stringify(metadata)}`,
  );
}

async function assertInspectorModalModeFieldVectorResponse(response, fixture) {
  assert(response.status() === 200, "Matched modal field vector response was not successful.");
  const headers = response.headers();
  const body = await response.body();
  const view = new DataView(body.buffer, body.byteOffset, body.byteLength);
  const expectedFieldRevision = inspectorAnalysisPayloadRevision(
    INSPECTOR_MODAL_FIELD_PAYLOAD_PATH,
    72 * Float64Array.BYTES_PER_ELEMENT,
  );
  const expectedHeaders = {
    "x-fullmag-component": "full",
    "x-fullmag-domain-generation-id": INSPECTOR_MODAL_DOMAIN_GENERATION_ID,
    "x-fullmag-encoding": "FMVP;version=5",
    "x-fullmag-field-indexing": "full_domain",
    "x-fullmag-field-revision": expectedFieldRevision,
    "x-fullmag-mesh-topology-hash": INSPECTOR_MODAL_TOPOLOGY_HEADER_HASH,
    "x-fullmag-n-comp": "6",
    "x-fullmag-payload-state": "current",
    "x-fullmag-point-count": "12",
    "x-fullmag-quantity-id": INSPECTOR_MODAL_FIELD_ID,
    "x-fullmag-value-count": "72",
  };
  for (const [name, expected] of Object.entries(expectedHeaders)) {
    assert(
      headers[name] === expected,
      `Matched modal field response header ${name} did not match ${expected}: ${headers[name]}`,
    );
  }

  assert(body.byteLength >= 48, "Matched mode field must include the FMVP header.");
  assert(
    new TextDecoder().decode(body.subarray(0, 4)) === "FMVP" &&
      view.getUint8(4) === 5 &&
      view.getUint8(5) === 1 &&
      view.getUint8(6) === 6 &&
      view.getUint8(7) === 0,
    "Matched mode field must be an FMVP v5 float64 six-component vector.",
  );
  const metadataLength = view.getUint32(8, true);
  const valueCount = view.getUint32(12, true);
  const grid = [view.getUint32(16, true), view.getUint32(20, true), view.getUint32(24, true)];
  const valuesOffset = 48 + metadataLength;
  assert(
    grid.join(",") === "12,1,1" &&
      valueCount === 72 &&
      valueCount === grid[0] * grid[1] * grid[2] * 6 &&
      valuesOffset + valueCount * Float64Array.BYTES_PER_ELEMENT === body.byteLength,
    `Matched mode field dimensions/counts are inconsistent: ${JSON.stringify({ grid, valueCount, metadataLength, bytes: body.byteLength })}`,
  );

  const fullQuantityIdBytes = new TextEncoder().encode(INSPECTOR_MODAL_FIELD_ID);
  assert(
    body.subarray(28, 44).equals(Buffer.from(fullQuantityIdBytes.subarray(0, 16))),
    "FMVP header’s legacy prefix must contain the first 16 bytes of the full quantity ID.",
  );
  const metadataStart = 48;
  const metadataEnd = metadataStart + metadataLength;
  assert(metadataEnd <= body.byteLength && metadataLength >= 88 && metadataLength % 8 === 0);
  const metadata = new DataView(body.buffer, body.byteOffset + metadataStart, metadataLength);
  assert(
    new TextDecoder().decode(body.subarray(metadataStart, metadataStart + 4)) === "FMMI" &&
      metadata.getUint16(4, true) === 4 &&
      metadata.getUint16(6, true) === 0 &&
      metadata.getBigUint64(16, true) === BigInt(INSPECTOR_MODAL_MESH_TOPOLOGY_REVISION) &&
      metadata.getUint32(56, true) === 0 &&
      metadata.getUint32(60, true) === 0 &&
      metadata.getUint16(80, true) === fullQuantityIdBytes.byteLength,
    "FMVP v5 metadata version, topology, indexing, or full quantity length is inconsistent.",
  );
  assert(
    metadata.getUint16(10, true) === 0 &&
      metadata.getUint16(12, true) === 0 &&
      metadata.getUint16(14, true) === 0 &&
      metadata.getBigUint64(68, true) === BigInt(0),
    "The v5 source identity group must be wholly absent with revision zero.",
  );
  assert(
    metadata.getUint16(64, true) === 4 &&
      metadata.getUint16(66, true) === 0 &&
      metadata.getUint16(8, true) === 1,
    "Matched mode field scope/domain string lengths are inconsistent.",
  );
  const actualTopologyHash = Array.from(
    new Uint8Array(body.buffer, body.byteOffset + metadataStart + 24, 32),
    (byte) => byte.toString(16).padStart(2, "0"),
  ).join("");
  assert(
    actualTopologyHash === INSPECTOR_MODAL_TOPOLOGY_HASH,
    "FMVP metadata topology hash does not match the manifest hash.",
  );

  let stringOffset = 88;
  const readMetadataString = (length) => {
    const start = metadataStart + stringOffset;
    stringOffset += length;
    return new TextDecoder("utf-8", { fatal: true }).decode(body.subarray(start, start + length));
  };
  const scopeKind = readMetadataString(metadata.getUint16(64, true));
  const scopeId = readMetadataString(metadata.getUint16(66, true));
  const domainGenerationId = readMetadataString(metadata.getUint16(8, true));
  const sourceKind = readMetadataString(metadata.getUint16(10, true));
  const sourceId = readMetadataString(metadata.getUint16(12, true));
  const fieldGenerationId = readMetadataString(metadata.getUint16(14, true));
  const fullQuantityId = readMetadataString(metadata.getUint16(80, true));
  assert(
    scopeKind === "full" &&
      scopeId === "" &&
      domainGenerationId === INSPECTOR_MODAL_DOMAIN_GENERATION_ID &&
      sourceKind === "" &&
      sourceId === "" &&
      fieldGenerationId === "" &&
      fullQuantityId === INSPECTOR_MODAL_FIELD_ID,
    "FMVP v5 variable strings do not match the field and topology identities.",
  );
  assert(
    body.subarray(metadataStart + 76, metadataStart + 80).every((byte) => byte === 0) &&
      body.subarray(metadataStart + 82, metadataStart + 88).every((byte) => byte === 0) &&
      body.subarray(metadataStart + stringOffset, metadataEnd).every((byte) => byte === 0),
    "FMVP v5 reserved bytes and alignment padding must be zero.",
  );
  const fieldValues = new DataView(body.buffer, body.byteOffset + valuesOffset, valueCount * 8);
  let nonzeroValueFound = false;
  for (let index = 0; index < valueCount; index += 1) {
    const value = fieldValues.getFloat64(index * 8, true);
    assert(Number.isFinite(value), `FMVP mode field value ${index} is not finite.`);
    if (value !== 0) nonzeroValueFound = true;
  }
  assert(nonzeroValueFound, "Matched FMVP mode field should contain a nonzero complex XYZ vector.");

  const topology = new DataView(fixture.topology);
  assert(
    new TextDecoder().decode(new Uint8Array(fixture.topology, 0, 4)) === "FMMT" &&
      topology.getUint32(8, true) === 12 &&
      fixture.manifest.generation_id === INSPECTOR_MODAL_DOMAIN_GENERATION_ID &&
      fixture.manifest.revision === INSPECTOR_MODAL_MESH_TOPOLOGY_REVISION &&
      fixture.manifest.topology_fingerprint === INSPECTOR_MODAL_TOPOLOGY_HASH,
    "The active mesh fixture must contain 12 nodes and declare the same generation, revision, and 64-hex topology hash.",
  );
}

async function fulfillJson(route, body, status = 200) {
  await route.fulfill({
    body: JSON.stringify(body),
    contentType: "application/json",
    headers: { "access-control-allow-origin": "*", "x-api-contract-version": "1.0.0" },
    status,
  });
}

async function fulfillBinary(route, body, status = 200, extraHeaders = {}) {
  await route.fulfill({
    body: Buffer.from(body),
    contentType: "application/octet-stream",
    headers: {
      "access-control-allow-origin": "*",
      "x-api-contract-version": "1.0.0",
      ...extraHeaders,
    },
    status,
  });
}

async function fulfillEmpty(route, status) {
  await route.fulfill({ body: "", headers: { "access-control-allow-origin": "*" }, status });
}

async function fulfillTopology(route, topology, manifest) {
  const etag = `"fullmag:${manifest.generation_id}:${manifest.revision}:${manifest.topology_fingerprint}"`;
  const range = route.request().headers().range;
  if (!range) return fulfillBinary(route, topology, 200, { etag });
  const match = /^bytes=(\d+)-(\d+)$/.exec(range);
  if (!match) return fulfillEmpty(route, 416);
  const start = Number(match[1]);
  const end = Math.min(Number(match[2]), topology.byteLength - 1);
  return route.fulfill({
    body: Buffer.from(topology.slice(start, end + 1)),
    contentType: "application/octet-stream",
    headers: {
      "access-control-allow-origin": "*",
      "accept-ranges": "bytes",
      "content-range": `bytes ${start}-${end}/${topology.byteLength}`,
      etag,
      "x-api-contract-version": "1.0.0",
    },
    status: 206,
  });
}

function assertInspectorTopologyGeometry(topology, filmSize, universeSize) {
  const values = Array.from(new Float64Array(topology, 32, 12 * 3));
  const spans = [0, 1, 2].map((axis) => {
    const axisValues = values.filter((_, index) => index % 3 === axis);
    return Math.max(...axisValues) - Math.min(...axisValues);
  });
  const largestSpan = Math.max(...spans);
  const filmLargestAxis = Math.max(...filmSize);
  const universeLargestAxis = Math.max(...universeSize);
  assert(
    values.every((value) => Number.isFinite(value)) &&
      spans.every((span) => Number.isFinite(span) && span > 0) &&
      largestSpan <= filmLargestAxis * 2 &&
      largestSpan <= universeLargestAxis,
    `The Inspector topology fixture must stay in finite SI scene scale: ${JSON.stringify({
      filmLargestAxis,
      largestSpan,
      spans,
      universeLargestAxis,
    })}`,
  );
}

function inspectorTopologyBuffer() {
  const nodeCount = 12;
  const elementCount = 3;
  const boundaryFaceCount = 12;
  const buffer = new ArrayBuffer(
    32 + nodeCount * 3 * 8 + elementCount * 4 * 4 + boundaryFaceCount * 3 * 4 + elementCount * 4 * 2,
  );
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMMT"].entries()) view.setUint8(index, code.charCodeAt(0));
  view.setUint8(4, 1);
  view.setUint8(5, 1);
  view.setUint32(8, nodeCount, true);
  view.setUint32(12, elementCount, true);
  view.setUint32(16, boundaryFaceCount, true);
  view.setUint32(20, elementCount, true);
  view.setUint32(24, elementCount, true);
  let offset = 32;
  const scale = INSPECTOR_MODAL_TOPOLOGY_COORDINATE_SCALE_M;
  new Float64Array(buffer, offset, nodeCount * 3).set([
    // The synthetic topology remains structurally identical, but its node
    // coordinates are expressed in the scene's SI metre scale.
    0, 0, 0, scale, 0, 0, 0, scale, 0, 0, 0, scale,
    -scale, -scale, -scale, 2 * scale, -scale, -scale,
    -scale, 2 * scale, -scale, -scale, -scale, 2 * scale,
    0, 0, scale, scale, 0, scale, 0, scale, scale, 0, 0, 2 * scale,
  ]);
  offset += nodeCount * 3 * Float64Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, elementCount * 4).set([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
  offset += elementCount * 4 * Uint32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, boundaryFaceCount * 3).set([
    0, 1, 2, 0, 1, 3, 0, 2, 3, 1, 2, 3,
    4, 5, 6, 4, 5, 7, 4, 6, 7, 5, 6, 7,
    8, 9, 10, 8, 9, 11, 8, 10, 11,
  ]);
  offset += boundaryFaceCount * 3 * Uint32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, elementCount).set([1, 0, 2]);
  offset += elementCount * Uint32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, elementCount).set([1, 0, 2]);
  return buffer;
}

function inspectorFrequencyCapability(status) {
  return { reason: "", status };
}

function inspectorFrequencyManifest(fixture = { analysisProduct: "driven_response" }) {
  const modal = fixture.analysisProduct === "modal_eigen";
  const modalResonance = modal && fixture.modalResonanceQualification === true;
  const resultPayload = modal
    ? {
        equilibrium_identity: "equilibrium-1",
        observables: modalResonance
          ? [{ identity: "rf-coupling", kind: "rf_coupling", unit: "1" }]
          : [],
        requested_execution: modalResonance
          ? { boundary_context: "finite_open", calculation_mode: "fmr_modal" }
          : {
              boundary_context: "floquet_periodic",
              calculation_mode: "eigenmodes",
              k_sampling: { kind: "path", sample_count: 2 },
            },
        analysis_family: "magnetic_frequency_domain",
        artifacts: { spectrum_v2_path: "eigen/spectrum.v2.json" },
        physics: {
          analysis_family: "magnetic_frequency_domain",
          field_units: "dimensionless_delta_m",
          frequency_units: "Hz",
          normalization: "unit_l2",
          phase_convention: "exp_minus_i_omega_t",
        },
        revision: "result-modal-7",
        run_id: INSPECTOR_MODAL_BRANCH_OWNER.run_id,
        schema_version: "frequency_domain_manifest.v1",
        stage_id: "eigen-dispersion",
        stage_kind: "eigenmodes",
        stage_label: modalResonance ? "Finite FMR Modes" : "Dispersion Eigenmodes",
        study_product: "modal_eigen",
      }
    : {
        equilibrium_identity: "equilibrium-1",
        observables: [{ identity: "absorbed-power", kind: "absorbed_power", unit: "W" }],
        requested_execution: { boundary_context: "finite_open", calculation_mode: "fmr_response" },
        analysis_family: "magnetic_frequency_domain",
        artifacts: { response_sweep_v2_path: "response/magnetic_response_sweep.v2.json" },
        physics: {
          analysis_family: "magnetic_frequency_domain",
          field_units: "dimensionless_delta_m",
          frequency_units: "Hz",
          normalization: "unit_l2",
          phase_convention: "exp_minus_i_omega_t",
        },
        revision: "result-7",
        run_id: "inspector-run",
        schema_version: "frequency_domain_manifest.v1",
        stage_id: "frequency-response",
        stage_kind: "frequency_response",
        stage_label: "Frequency Response",
        study_product: "driven_response",
      };
  return {
    capabilities: {
      modal: {
        mode_field_payload: inspectorFrequencyCapability("reference_executable"),
        mode_tracking: inspectorFrequencyCapability("reference_executable"),
      },
      response: { frequency_sweep: inspectorFrequencyCapability("reference_executable") },
      visualization: {
        mode_3d_overlay: inspectorFrequencyCapability("reference_executable"),
        modal_spectrum_chart: inspectorFrequencyCapability("reference_executable"),
        mode_table: inspectorFrequencyCapability("reference_executable"),
      },
    },
    eigenmodes: { modal_solver_available: true, reason: "", status: "ok", study_kind: "eigenmodes" },
    response: { driven_response_available: true, reason: "", status: "ok", study_kind: "frequency_response" },
    result_manifest: {
      ...(modal
        ? INSPECTOR_MODAL_RESULT_OWNER
        : {
            ...INSPECTOR_DRIVEN_RESPONSE_ARTIFACT_OWNER,
            content_digest: `sha256:${"a".repeat(64)}`,
            revision: `sha256:${"a".repeat(64)}`,
          }),
      artifact_path: "frequency_domain/manifest.v1.json",
      missing_reason: null,
      payload: resultPayload,
      resource_key: "/v2/sessions/current/analysis/frequency-domain/manifest.v1",
      schema_version: "frequency_domain_manifest.v1",
      status: "ready",
    },
    requested_execution: resultPayload.requested_execution,
    response_cancel_requested: null,
    response_progress: inspectorFrequencyResponseProgress(fixture),
    resources: { response_field_resources: [] },
    artifacts: modal
      ? {
          branches_v2_path: "eigen/branches.v2.json",
          dispersion_csv_path: "eigen/dispersion.csv",
          eigen_diagnostics_v2_path: "eigen/diagnostics.v2.json",
          response_sweep_v2_path: null,
          spectrum_v2_path: "eigen/spectrum.v2.json",
        }
      : {
          branches_v2_path: null,
          dispersion_csv_path: null,
          eigen_diagnostics_v2_path: null,
          response_sweep_v2_path: "response/magnetic_response_sweep.v2.json",
          spectrum_v2_path: null,
        },
    schema_version: "frequency_domain_manifest.v1",
  };
}

function inspectorFrequencySpectrum() {
  return {
    artifact_path: "eigen/spectrum.v2.json",
    missing_reason: null,
    payload: {
      modes: [{
        branch_id: "branch-0",
        damping_rate_hz: 12e6,
        frequency_hz: 12.5e9,
        mode_field_id: "analysis:eigen:sample-0000:mode-0002",
        mode_field_resource_key: "/v2/sessions/current/data/fields/analysis%3Aeigen%3Asample-0000%3Amode-0002/samples/vector?view=phase_rotated_real&phase_rad=0",
        raw_mode_index: 2,
        residual_norm: 1e-8,
        sample_index: 0,
        tangent_leakage_max: 2e-9,
      }],
      schema_version: "eigen_spectrum.v2",
    },
    resource_key: "/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v2",
    schema_version: "frequency_domain_eigen_spectrum.v1",
    status: "ready",
  };
}

function inspectorFrequencyResponsePointArtifactPath(frequencyIndex) {
  return `response/frequency_points/frequency_${String(frequencyIndex).padStart(4, "0")}.json`;
}

function inspectorFrequencyResponseFieldPayloadPath(frequencyIndex) {
  return `response/field_payloads.zarr/frequency_${String(frequencyIndex).padStart(4, "0")}/vector_xyz_complex/0.0.0`;
}

function inspectorFrequencyResponseFieldId(frequencyIndex) {
  return frequencyIndex === INSPECTOR_DRIVEN_RESPONSE_POINT_INDEX
    ? INSPECTOR_DRIVEN_RESPONSE_FIELD_ID
    : `analysis:frequency-response:frequency-${String(frequencyIndex).padStart(4, "0")}`;
}

function inspectorAvailableResponseFrequencyPoints(fixture) {
  if (fixture.analysisProduct !== "driven_response") return [];
  const sweep = inspectorFrequencyResponseSweep(fixture);
  return (sweep.payload?.points ?? []).filter((point) => {
    const frequencyIndex = point.frequency_index;
    return Number.isSafeInteger(frequencyIndex) &&
      frequencyIndex >= 0 &&
      point.frequency_point_artifact_path ===
        inspectorFrequencyResponsePointArtifactPath(frequencyIndex) &&
      point.field_id === inspectorFrequencyResponseFieldId(frequencyIndex) &&
      point.response_field_payload_path ===
        inspectorFrequencyResponseFieldPayloadPath(frequencyIndex);
  });
}

function inspectorFrequencyResponsePointResource(fixture, frequencyIndex) {
  const point = inspectorAvailableResponseFrequencyPoints(fixture).find(
    (candidate) => candidate.frequency_index === frequencyIndex,
  );
  if (!point) return null;

  const artifactPath = point.frequency_point_artifact_path;
  const fieldMetadata = inspectorFieldMeta(
    `/v2/sessions/current/analysis/frequency-domain/response/field/${frequencyIndex}/meta`,
    fixture,
  );
  const contentDigest = `sha256:${"e".repeat(64)}`;
  return {
    ...INSPECTOR_DRIVEN_RESPONSE_ARTIFACT_OWNER,
    artifact_path: artifactPath,
    content_digest: contentDigest,
    missing_reason: null,
    payload: {
      angular_frequency_rad_per_s: 2 * Math.PI * point.frequency_hz,
      available_views: fieldMetadata.available_views,
      binary_layout: fieldMetadata.binary_layout,
      component_basis: fieldMetadata.component_basis,
      component_count: fieldMetadata.component_count,
      components: fieldMetadata.components,
      complex_pair_count: fieldMetadata.complex_pair_count,
      default_phase_rad: fieldMetadata.default_phase_rad,
      default_view: fieldMetadata.default_view,
      field_id: point.field_id,
      field_payload_path: fieldMetadata.artifact_path,
      frequency_hz: point.frequency_hz,
      frequency_index: point.frequency_index,
      payload_encoding: fieldMetadata.payload_encoding,
      payload_value_count: fieldMetadata.payload_value_count,
      point: {
        absorbed_power_density: point.absorbed_power_density,
        frequency_hz: point.frequency_hz,
        angular_frequency_rad_per_s: 2 * Math.PI * point.frequency_hz,
        point_id: point.point_id,
        relative_residual_l2_norm: point.relative_residual_l2_norm,
        residual_l2_norm: point.residual_l2_norm,
        response_amplitude: [point.amplitude],
        response_phase: [point.phase_rad],
        susceptibility_tensor: point.susceptibility_tensor,
        tangent_leakage: { kind: "not_evaluated_dense_validation", l2_norm: null },
      },
      point_id: point.point_id,
      response_field_binary_layout: "complex_f64_pairs_little_endian",
      response_field_payload_path: point.response_field_payload_path,
      schema_version: "frequency_response_point.v1",
      source_sweep_artifact: "response/magnetic_response_sweep.v1.json",
      storage_format: fieldMetadata.storage_format,
      value_kind: fieldMetadata.value_kind,
      zarr_array_path: fieldMetadata.zarr_array_path,
      zarr_chunk_path: fieldMetadata.zarr_chunk_path,
      zarr_chunk_shape: fieldMetadata.zarr_chunk_shape,
      zarr_compressor: fieldMetadata.zarr_compressor,
      zarr_dtype: fieldMetadata.zarr_dtype,
      zarr_shape: fieldMetadata.zarr_shape,
      zarr_store_path: fieldMetadata.zarr_store_path,
    },
    resource_key: `/v2/sessions/current/analysis/frequency-domain/response/frequency-points/${frequencyIndex}`,
    revision: contentDigest,
    schema_version: "frequency_domain_response_frequency_point.v1",
    status: "ready",
  };
}

function inspectorFrequencyResponseProgress(
  fixture = { analysisProduct: "driven_response" },
) {
  const sweep = inspectorFrequencyResponseSweep(fixture);
  const sweepPayload = sweep.status === "ready" ? sweep.payload : null;
  const totalFrequencyPoints = sweepPayload?.points?.length ?? 0;
  const availableFrequencyPoints = inspectorAvailableResponseFrequencyPoints(fixture);
  const completedFrequencyPoints = availableFrequencyPoints.length;
  const writtenFrequencyPointArtifacts = availableFrequencyPoints.filter(
    (point) => Boolean(point.frequency_point_artifact_path),
  ).length;
  const complete = totalFrequencyPoints > 0 &&
    completedFrequencyPoints === totalFrequencyPoints;
  const partialArtifactsAvailable = writtenFrequencyPointArtifacts > 0 ||
    sweep.status === "ready";
  const frequencies = (sweepPayload?.points ?? [])
    .map((point) => point.frequency_hz)
    .filter((frequency) => Number.isFinite(frequency) && frequency > 0);
  const frequencyMinHz = frequencies.length > 0 ? Math.min(...frequencies) : null;
  const frequencyMaxHz = frequencies.length > 0 ? Math.max(...frequencies) : null;
  const currentFrequencyHz =
    availableFrequencyPoints.at(-1)?.frequency_hz ?? null;
  const state = complete
    ? "completed"
    : partialArtifactsAvailable
      ? "running"
      : "not_started";
  const status = partialArtifactsAvailable ? "ready" : "missing";
  const resource = {
    schema_version: "frequency_domain_sweep_progress.v1",
    status,
    state,
    complete,
    total_frequency_points: totalFrequencyPoints,
    completed_frequency_points: completedFrequencyPoints,
    written_frequency_point_artifacts: writtenFrequencyPointArtifacts,
    current_frequency_hz: currentFrequencyHz,
    frequency_min_hz: frequencyMinHz,
    frequency_max_hz: frequencyMaxHz,
    demag_mode: null,
    partial_artifacts_available: partialArtifactsAvailable,
    latest_artifact_manifest_path: "frequency_domain/manifest.v1.json",
    missing_reason: partialArtifactsAvailable
      ? null
      : "response sweep progress artifacts are not present",
  };
  return {
    ...resource,
    progress_json: JSON.stringify({
      schema_version: resource.schema_version,
      status,
      complete,
      state,
      total_frequency_points: totalFrequencyPoints,
      completed_frequency_points: completedFrequencyPoints,
      written_frequency_point_artifacts: writtenFrequencyPointArtifacts,
      current_frequency_hz: currentFrequencyHz,
      frequency_min_hz: frequencyMinHz,
      frequency_max_hz: frequencyMaxHz,
      partial_artifacts_available: partialArtifactsAvailable,
      latest_artifact_manifest_path: resource.latest_artifact_manifest_path,
    }),
  };
}

function inspectorFrequencyMode(fixture, sampleIndex, modeIndex) {
  const branches = inspectorFrequencyBranches(fixture);
  const branch = branches.payload.branches.find((candidate) =>
    candidate.points.some((point) =>
      point.sample_index === sampleIndex && point.raw_mode_index === modeIndex,
    ),
  );
  const mode = branch?.points.find((point) =>
    point.sample_index === sampleIndex && point.raw_mode_index === modeIndex,
  );
  return {
    ...branches,
    artifact_path: `eigen/modes/sample_${String(sampleIndex).padStart(4, "0")}/mode_${String(modeIndex).padStart(4, "0")}.json`,
    missing_reason: mode ? null : "fixture_mode_not_present",
    payload: mode ? {
      ...mode,
      branch_id: branch.branch_id,
      frequency_hz: mode.frequency_real_hz,
      schema_version: "eigen_mode.v2",
      solver_model: branches.payload.solver_model,
    } : null,
    resource_key: `/v2/sessions/current/analysis/frequency-domain/eigen/modes/${sampleIndex}/${modeIndex}`,
    schema_version: "frequency_domain_eigen_mode_resource.v1",
    status: mode ? "ready" : "missing",
  };
}

function inspectorFrequencyBranches(fixture = {}) {
  const owner = fixture.analysisProduct === "modal_eigen"
    ? INSPECTOR_MODAL_BRANCH_OWNER
    : null;
  const point = fixture.modalDispersionOwnershipRegression
    ? {
        frequency_imag_hz: -13e6,
        frequency_real_hz: 13e9,
        mode_field_id: "analysis:eigen:sample-0001:mode-0002",
        mode_id: "inspector-mode-1-2",
        sample_id: "sample-0001",
        mode_field_resource_key: "/v2/sessions/current/data/fields/analysis%3Aeigen%3Asample-0001%3Amode-0002/samples/vector?view=phase_rotated_real&phase_rad=0",
        overlap_prev: 0.98,
        raw_mode_index: 2,
        residual_norm: 1e-8,
        sample_index: 1,
        tracking_confidence: 0.994,
      }
    : {
        frequency_imag_hz: -12e6,
        frequency_real_hz: 12.5e9,
        mode_field_id: "analysis:eigen:sample-0000:mode-0002",
        mode_id: "inspector-mode-0-2",
        sample_id: "sample-0000",
        mode_field_resource_key: "/v2/sessions/current/data/fields/analysis%3Aeigen%3Asample-0000%3Amode-0002/samples/vector?view=phase_rotated_real&phase_rad=0",
        overlap_prev: 0.99,
        raw_mode_index: 2,
        residual_norm: 1e-8,
        sample_index: 0,
        tracking_confidence: 0.995,
      };
  return {
    ...(owner ?? {}),
    artifact_path: "eigen/branches.v2.json",
    missing_reason: null,
    payload: {
      branches: [{
        branch_id: "branch-0",
        label: "Acoustic branch",
        points: [point],
      }],
      schema_version: "eigen_branches.v2",
      solver_model: "linearized_llg_reference",
    },
    resource_key: "/v2/sessions/current/analysis/frequency-domain/eigen/branches.v2",
    schema_version: "frequency_domain_eigen_branches.v2",
    status: "ready",
  };
}

function inspectorFrequencyDispersion(
  fixture = { analysisProduct: "driven_response" },
  ownerOverride = null,
) {
  const modal = fixture.analysisProduct === "modal_eigen";
  const modalResonance = modal && fixture.modalResonanceQualification === true;
  const owner = modal
    ? ownerOverride ?? INSPECTOR_MODAL_DISPERSION_OWNER_B
    : null;
  const regression = fixture.modalDispersionOwnershipRegression === true;
  const isRunA = owner?.run_id === INSPECTOR_MODAL_DISPERSION_OWNER_A.run_id;
  return {
    ...(owner ?? {}),
    artifact_path: "eigen/dispersion.csv",
    content_type: "text/csv",
    missing_reason: null,
    path_metadata: modal && !modalResonance
      ? {
          sampling: {
            kind: "path",
            points: [
              { k_vector: [0, 0, 0], label: "Γ" },
              { k_vector: isRunA ? [-2e7, 0, 0] : [0, 0, 3e7], label: "X" },
            ],
            samples_per_segment: [1],
          },
        }
      : undefined,
    resource_key: "/v2/sessions/current/analysis/frequency-domain/eigen/dispersion",
    schema_version: "frequency_domain_eigen_dispersion.csv",
    status: "ready",
    text: modal && !modalResonance
      ? [
          "sample_index,raw_mode_index,branch_id,path_s_rad_per_m,frequency_hz,mode_field_id,mode_field_resource_key",
          "0,2,branch-0,0,12.5e9,analysis:eigen:sample-0000:mode-0002,/v2/sessions/current/data/fields/analysis%3Aeigen%3Asample-0000%3Amode-0002/samples/vector?view=phase_rotated_real&phase_rad=0",
          `1,2,branch-0,${regression && isRunA ? "2e7" : "3e7"},13e9,analysis:eigen:sample-0001:mode-0002,/v2/sessions/current/data/fields/analysis%3Aeigen%3Asample-0001%3Amode-0002/samples/vector?view=phase_rotated_real&phase_rad=0`,
        ].join("\n")
      : modal
        ? ""
        : "sample_index,raw_mode_index,branch_id,path_s_rad_per_m,frequency_hz\n0,2,branch-0,0,12.5e9",
  };
}

function inspectorFrequencyDiagnostics() {
  return {
    artifact_path: "eigen/diagnostics.v2.json",
    missing_reason: null,
    payload: { schema_version: "eigen_diagnostics.v2" },
    resource_key: "/v2/sessions/current/analysis/frequency-domain/eigen/diagnostics.v2",
    schema_version: "frequency_domain_eigen_diagnostics.v2",
    status: "ready",
  };
}

function inspectorFrequencyResponseSweep(
  fixture = { analysisProduct: "driven_response" },
) {
  const modal = fixture.analysisProduct === "modal_eigen";
  const frequencyIndex = INSPECTOR_DRIVEN_RESPONSE_POINT_INDEX;
  const pointArtifactPath = inspectorFrequencyResponsePointArtifactPath(frequencyIndex);
  const fieldPayloadPath = inspectorFrequencyResponseFieldPayloadPath(frequencyIndex);
  const fieldId = inspectorFrequencyResponseFieldId(frequencyIndex);
  const pointId = `frequency-point-${String(frequencyIndex).padStart(4, "0")}`;
  const sweepDigest = `sha256:${"b".repeat(64)}`;
  return {
    ...(!modal ? INSPECTOR_DRIVEN_RESPONSE_ARTIFACT_OWNER : {}),
    artifact_path: "response/magnetic_response_sweep.v2.json",
    content_digest: modal ? null : sweepDigest,
    missing_reason: modal ? "artifact is not present in the active workspace" : null,
    payload: modal
      ? null
      : {
          complete: true,
          completed_frequency_point_count: 1,
          frequency_point_artifact_paths: [pointArtifactPath],
          interrupted: false,
          points: [{
            absorbed_power_density: 4.5,
            amplitude: 0.75,
            angular_frequency_rad_per_s: 2 * Math.PI * 12.5e9,
            field_id: fieldId,
            frequency_hz: 12.5e9,
            frequency_index: frequencyIndex,
            frequency_point_artifact_path: pointArtifactPath,
            max_response_amplitude: 0.75,
            observable_id: "mx",
            phase_rad: 1.25,
            point_id: pointId,
            relative_residual_l2_norm: 1e-5,
            residual_l2_norm: 1e-5,
            residual_norm: 1e-5,
            response_field_binary_layout: "complex_f64_pairs_little_endian",
            response_field_payload_path: fieldPayloadPath,
            susceptibility_tensor: [[1, 2], [3, 4]],
          }],
          requested_frequency_point_count: 1,
          response_field_payload_paths: [fieldPayloadPath],
          schema_version: "magnetic_response_sweep.v2",
          status: "completed",
        },
    resource_key: "/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep",
    revision: modal ? null : sweepDigest,
    schema_version: "frequency_domain_response_sweep_resource.v1",
    status: modal ? "missing" : "ready",
  };
}


async function qualifyFirstRunGuideRouting(page, inspector, screenshotFiles, fixture) {
  const trigger = page.getByTestId("header-readiness-helper-trigger");
  await trigger.waitFor({ state: "visible", timeout: 30_000 });
  assert(
    !(await page.getByTestId("scratch-authoring-guide").count()),
    "Readiness helper must not be permanently mounted in the main window before the user opens it.",
  );
  await trigger.click();
  const guide = page.getByTestId("scratch-authoring-guide");
  await guide.waitFor({ state: "visible", timeout: 30_000 });
  const material = guide.locator('[data-check-id="material"]');
  await material.getByRole("button", { name: "Material", exact: true }).click();
  await page.waitForFunction(
    () =>
      document.querySelector(".fm-inspector")?.getAttribute("data-inspector-owner") ===
      "object-material-assignment",
  );
  assert(
    await inspector.locator('[data-slot="inspector-header"], .fm-inspector-panel').count(),
    "Guide material action must mount the existing Inspector.",
  );
  await guide.locator('[data-check-id="domain"]').getByRole("button", { name: "Configure domain", exact: true }).click();
  await page.waitForFunction(() => document.querySelector(".fm-inspector__title")?.textContent === "Universe");
  assert(!(await inspector.innerText()).includes("Session discretization is unresolved"), "Known FEM must not require engine resolution to edit Universe.");
  const webgl = await assertHealthyViewportCanvas(page, "First-run guide navigation");
  const screenshot = "first-run-guide-domain.png";
  await page.screenshot({ path: resolve(outputDir, screenshot) });
  screenshotFiles.push(screenshot);
  await writeFile(resolve(outputDir, "first-run-guide-proof.json"), JSON.stringify({
    schema: "fullmag_first_run_guide_browser_proof_v1", scene_revision: fixture.revision,
    guide_revision: await guide.getAttribute("data-readiness-revision"),
    actions: ["material -> existing Film Material Assignment", "complete domain -> existing Universe"],
    check_ids: await guide.locator("[data-check-id]").evaluateAll((nodes) => nodes.map((node) => node.getAttribute("data-check-id"))),
    webgl, screenshot, qualification: "production_workspace_with_mock_api", real_backend_verified: false,
  }, null, 2));
  await guide.getByRole("button", { name: "Hide steps", exact: true }).click();
  assert(!(await guide.getByRole("list", { name: "Model readiness checklist" }).count()), "Hide steps must release workspace space for expert navigation.");
  await assertHealthyViewportCanvas(page, "Collapsed first-run guide");
}

/** Opens the collapsible "Field layers" (or legacy "2D view") Inspector group that holds the field layer list (spec 23 §5). */
async function openPlanarViewGroup(scope) {
  const trigger = scope
    .locator('[data-slot="inspector-group-trigger"]')
    .filter({ hasText: /^(?:Field layers|2D view)/ })
    .first();
  await trigger.waitFor({ state: "visible", timeout: 30_000 });
  if ((await trigger.getAttribute("aria-expanded")) !== "true") await trigger.click();
}
