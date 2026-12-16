import { isMicroLabDeviceRead, NO_MICROLAB_ACCOUNT } from "./lib/microlab-device-fixture.mjs";
import { createSessionErrorHistoryFixture } from "./lib/session-error-history-fixture.mjs";
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { isAbsolute, resolve } from "node:path";

const API_INSTANCE = "11111111-1111-4111-8111-111111111111";
const SESSION_ID = "adaptive-study-browser-fixture";
const SESSION_EPOCH = "adaptive-study-epoch";
const REQUEST_SCOPE_EPOCH = "adaptive-study-request-scope";
const SCENE_PATH = "/v2/sessions/current/model/scene";
const TRANSACTIONS_PATH = "/v2/sessions/current/model/transactions";
const VISUALIZATION_PATH = "/v2/sessions/current/visualization/state";
const PREPARATION_PATH = "/v2/sessions/current/simulation/preparation";
const EVENTS_PATH = "/v2/sessions/current/events/ws";
const API_INSTANCE_HEADER = "x-fullmag-api-instance";
const API_CONTRACT_VERSION_HEADER = "x-api-contract-version";
const workspaceUrl = process.env.CONTROL_ROOM_URL ?? "http://127.0.0.1:3100/workspace";
const reportDirectory = process.env.CONTROL_ROOM_INSPECTOR_REPORT_DIR;

if (!reportDirectory || !isAbsolute(reportDirectory)) {
  throw new Error("An absolute Inspector report directory is required.");
}

const reportRoot = resolve(reportDirectory);
const reportPath = resolve(reportRoot, "study-adaptive-authoring.json");

async function loadPlaywright() {
  try {
    return await import("playwright");
  } catch {
    return await import("@playwright/test");
  }
}

function clone(value) {
  return structuredClone(value);
}

function makeScene(stage, revision) {
  return {
    revision,
    scene_revision: revision,
    objects: [
      {
        geometry: {
          geometry_kind: "Box",
          geometry_params: { size: [200e-9, 80e-9, 5e-9] },
        },
        id: "adaptive-film",
        magnetization_ref: null,
        material_ref: null,
        name: "Adaptive fixture film",
        region_name: "adaptive-film",
        regions: [],
        role: "magnet",
        physics_stack: [],
        tags: ["mesh:ready"],
        transform: {
          pivot: [0, 0, 0],
          rotation_quat: [0, 0, 0, 1],
          scale: [1, 1, 1],
          translation: [0, 0, 0],
        },
      },
    ],
    materials: [],
    outputs: { items: [] },
    study: {
      demag_enabled: true,
      demag_realization: "auto",
      exchange_enabled: true,
      external_field: [0, 0, 0],
      fem_demag_solver_policy: null,
      parallel_execution: {
        mode: "serial",
        max_cpu_percent: 80,
        max_memory_percent: 80,
        memory_reserve_bytes: 0,
        max_workers: null,
        threads_per_worker: 1,
      },
      requested_backend: "fem",
      requested_cpu_threads: 4,
      requested_device: "cpu",
      requested_mode: "strict",
      requested_precision: "double",
      solver: {},
      stages: stage === null ? [] : [clone(stage)],
    },
    universe: {
      id: "universe",
      name: "Universe",
      size: [1e-6, 1e-6, 1e-6],
    },
  };
}

function makeActiveLaneCapabilities() {
  const supportedOperation = (reason) => ({
    reason,
    reason_code: "capability_supported",
    requires: ["discretization:fem", "device:cpu"],
    state: "supported",
  });
  const identity = {
    backend: "fem",
    discretization: "fem",
    device: "cpu",
    mode: "strict",
    precision: "double",
  };
  return {
    authored: { ...identity },
    operations: {
      "study.eigenmodes": supportedOperation(
        "The browser fixture admits the explicit FEM CPU Eigen authoring path.",
      ),
      "study.relaxation": supportedOperation(
        "The browser fixture admits the explicit FEM CPU Relax authoring path.",
      ),
      "study.time_integration": supportedOperation(
        "The browser fixture admits explicit FEM CPU time integration authoring.",
      ),
    },
    qualification: {
      reason: "This fixture checks UI authoring admission only; scientific qualification is not asserted.",
      status: "not_asserted",
    },
    requested: { ...identity },
    resolved: { ...identity },
    schema_version: "active-lane-capabilities.v2",
    source: {
      authored_intent: "problem_ir.runtime_selection",
      capability_profile_version: "adaptive-study-authoring-browser",
      effective_request: "session.runtime_resolution",
      engine_id: "fem_cpu_reference",
      kind: "fixture",
    },
  };
}

function makeStatus(revision) {
  return {
    api_contract_version: "1.0.0",
    capabilities: {
      active_lane: makeActiveLaneCapabilities(),
      algorithms_available: ["llg_overdamped"],
      binary_fields: false,
      cell_fields: false,
      eigen_modes: false,
      explicit_topology: false,
      gpu_telemetry: false,
      node_fields: false,
      preview_2d: false,
      preview_3d: false,
      scalar_history: false,
      structured_grid: false,
    },
    display: {
      active_quantity_id: "m",
      field_component: "magnitude",
      view_mode: "3d",
      vector_glyphs: false,
    },
    domain: {
      cell_count: 1,
      discretization: "fem",
      generation_id: 1,
    },
    energies: {},
    lifecycle: {
      commandability: "allowed",
      connectivity: "connected",
      session_resource: "active",
      solver: "idle",
    },
    metrics: {
      steps_per_second: null,
      total: { steps: 0, time_seconds: 0 },
      total_steps: 0,
      uptime_seconds: 1,
    },
    resources: {
      artifact_revision: 0,
      artifacts_revision: 0,
      command_completion_revision: 0,
      commands_revision: revision,
      display_revision: 0,
      domain_generation_id: 1,
      engine_log_revision: 0,
      field_catalog_revision: 0,
      field_revision: 0,
      fields_revision: 0,
      mesh_build_revision: 0,
      mesh_revision: 0,
      mode_composition_revision: 0,
      region_coefficients_revision: 0,
      region_initial_state_revision: 0,
      region_membership_revision: 0,
      region_topology_revision: 0,
      scalars_revision: 0,
      scene_revision: revision,
      // The idle fixture publishes no preparation document; revision zero
      // makes the optional preparation resource unavailable by contract.
      simulation_preparation_revision: 0,
      solver_profile_revision: 0,
      stages_revision: revision,
      topology_revision: 0,
      visualization_state_revision: 0,
      workspace_revision: 0,
    },
    run: null,
    runtime_bundle_version: "study-adaptive-authoring-browser-fixture",
    session: {
      created_at: "2026-10-09T00:00:00.000Z",
      name: "Adaptive Study browser fixture",
      request_scope_epoch: REQUEST_SCOPE_EPOCH,
      session_epoch: SESSION_EPOCH,
      session_id: SESSION_ID,
      workspace_root: "fixture://adaptive-study-authoring",
    },
    solver: { state: "idle" },
  };
}

async function fulfillJson(route, body, status = 200) {
  return route.fulfill({
    status,
    headers: {
      "content-type": "application/json",
      [API_INSTANCE_HEADER]: API_INSTANCE,
      [API_CONTRACT_VERSION_HEADER]: "1.0.0",
    },
    body: JSON.stringify(body),
  });
}

function makeFixture(stage) {
  return {
    scene: makeScene(stage, 1),
    requests: [],
    mutations: [],
    sceneReadRevisions: [],
    statusSnapshots: [],
    visualization: { schema_version: 1, revision: 0, overrides: [] },
    unknownGets: [],
    unknownMutations: [],
  };
}

async function openStudyInspector(browser, { id, stage, realtime = false }) {
  const sessionErrors = createSessionErrorHistoryFixture(SESSION_ID);
  const fixture = makeFixture(stage);
  const context = await browser.newContext({
    viewport: { width: 1600, height: 1000 },
  });
  const page = await context.newPage();
  const pageErrors = [];
  let resolveRealtimeSocket;
  const realtimeSocketReady = new Promise((resolveReady) => {
    resolveRealtimeSocket = resolveReady;
  });

  page.on("pageerror", (error) => {
    pageErrors.push(error.stack ?? error.message);
  });

  let targetUrl;
  try {
    targetUrl = new URL(workspaceUrl);
  } catch {
    throw new Error("CONTROL_ROOM_URL must be a valid workspace URL.");
  }
  targetUrl.searchParams.set("fullmag_api_instance", API_INSTANCE);
  if (realtime) targetUrl.searchParams.set("inspectorRealtimeFixture", "1");

  await page.addInitScript(
    (config) => {
      window.__FULLMAG_CONFIG__ = {
        ...(window.__FULLMAG_CONFIG__ ?? {}),
        controlRoomApiBase: config.controlRoomApiBase,
        disableRealtime: config.disableRealtime,
        enableDiagnosticRecorder: true,
      };
    },
    {
      controlRoomApiBase: targetUrl.origin,
      disableRealtime: !realtime,
    },
  );

  const normalizeAdaptivePath = (pathname) => {
    const prefix = `/v2/sessions/${encodeURIComponent(SESSION_ID)}`;
    if (pathname === prefix || pathname.startsWith(`${prefix}/`)) {
      return `/v2/sessions/current${pathname.slice(prefix.length)}`;
    }
    return pathname;
  };

  if (realtime) {
    await page.routeWebSocket(
      (url) => normalizeAdaptivePath(new URL(url).pathname) === EVENTS_PATH,
      (websocket) => {
        assert(
          websocket.protocols().includes("fullmag.live.v1"),
          "The realtime fixture did not negotiate fullmag.live.v1.",
        );
        resolveRealtimeSocket(websocket);
      },
    );
  }

  await page.route("**/v2/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const method = request.method();
    const path = normalizeAdaptivePath(url.pathname);
    let body = null;
    if (method === "POST" || method === "PATCH" || method === "PUT") {
      try {
        body = request.postDataJSON();
      } catch {
        body = null;
      }
    }
    fixture.requests.push({
      body: clone(body),
      method,
      path,
      sessionScope: request.headers()["x-fullmag-session-scope"] ?? null,
    });

    if (method === "OPTIONS") {
      return route.fulfill({ status: 204 });
    }
    if (method === "GET" && path === "/v2/sessions") {
      return fulfillJson(route, {
        schema_version: "2.0.0",
        sessions: [
          {
            current: true,
            name: "Adaptive Study browser fixture",
            session_id: SESSION_ID,
            status: "active",
          },
        ],
      });
    }
    if (method === "GET" && path === "/v2/platform/instances") {
      return fulfillJson(route, {
        first_port: 3197,
        instances: [],
        last_port: 3260,
        schema_version: "1.0.0",
        self_api_instance_id: "fixture-instance",
      });
    }
    if (method === "GET" && path === "/v2/platform/health") {
      return fulfillJson(route, {
        active_session: true,
        api_contract_version: "1.0.0",
        status: "ok",
        uptime_seconds: 1,
      });
    }
    if (isMicroLabDeviceRead(path, method)) {
      return fulfillJson(route, NO_MICROLAB_ACCOUNT);
    }
    if (method === "GET" && path === "/v2/platform/public-context") {
      return fulfillJson(route, {
        schema_version: "1.0.0",
        server_mode: "local",
        auth_required: false,
        static_ui_enabled: true,
      });
    }
    if (method === "GET" && path === "/v2/platform/runtime-context") {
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
    if (method === "GET" && path === "/v2/platform/dsl-schema") {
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
    const sessionErrorResponse = sessionErrors(request, path);
    if (sessionErrorResponse) {
      return fulfillJson(route, sessionErrorResponse.body, sessionErrorResponse.status);
    }
    if (method === "GET" && path === "/v2/sessions/current/status") {
      const status = makeStatus(fixture.scene.revision);
      fixture.statusSnapshots.push({
        request_scope_epoch: status.session.request_scope_epoch,
        session_epoch: status.session.session_epoch,
        session_id: status.session.session_id,
        simulation_preparation_revision:
          status.resources.simulation_preparation_revision,
        solver_state: status.solver.state,
      });
      return fulfillJson(route, status);
    }
    if (path === VISUALIZATION_PATH) {
      if (method === "GET") return fulfillJson(route, fixture.visualization);
      if (method === "PATCH" && body?.camera && Object.keys(body).length === 1) {
        fixture.visualization = {
          ...fixture.visualization,
          camera: clone(body.camera),
          revision: fixture.visualization.revision + 1,
        };
        return fulfillJson(route, fixture.visualization);
      }
    }
    if (method === "GET" && path === SCENE_PATH) {
      fixture.sceneReadRevisions.push(fixture.scene.revision);
      return fulfillJson(route, clone(fixture.scene));
    }
    if (method === "GET" && path === "/v2/sessions/current/model/script") {
      const source = "import fullmag as fm\nstudy = fm.study(\"adaptive-study-fixture\")\n";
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
        scene_revision: fixture.scene.revision,
        script_binding_id: "adaptive-study-fixture-binding",
        script_path: "/tmp/adaptive-study-fixture.py",
        script_revision: fixture.scriptRevision ?? 1,
        source,
        source_sha256: "fixture-script-source-sha256",
        unpatched_scene_drift: false,
        unsaved_to_disk: true,
      });
    }
    if (method === "POST" && path === TRANSACTIONS_PATH) {
      fixture.mutations.push(clone(body));
      if (
        !body ||
        body.kind !== "merge_patch" ||
        body.base_revision !== fixture.scene.revision ||
        !body.merge_patch ||
        typeof body.merge_patch !== "object"
      ) {
        return fulfillJson(
          route,
          { code: "fixture_scene_revision_conflict", message: "The scene changed." },
          409,
        );
      }
      const studyPatch = body.merge_patch.study ?? {};
      fixture.scene = {
        ...fixture.scene,
        revision: fixture.scene.revision + 1,
        scene_revision: fixture.scene.revision + 1,
        study: { ...fixture.scene.study, ...clone(studyPatch) },
      };
      return fulfillJson(route, {
        committed_scene: clone(fixture.scene),
        scene_revision: fixture.scene.revision,
        transaction_kind: body.kind,
      });
    }
    if (method === "POST" && path === "/v2/sessions/current/model/script/analyze") {
      const source = typeof body?.source === "string"
        ? body.source
        : "import fullmag as fm\nstudy = fm.study(\"adaptive-study-fixture\")\n";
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
          line_count: source.split("\n").length,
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
        scene_revision: fixture.scene.revision,
        script_revision: fixture.scriptRevision ?? 1,
        source_sha256: "fixture-script-source-sha256",
      });
    }
    if (method === "POST" && path === "/v2/sessions/current/model/script/patch") {
      const source = typeof body?.source === "string"
        ? body.source
        : "import fullmag as fm\nstudy = fm.study(\"adaptive-study-fixture\")\n";
      const commit = Boolean(body?.commit);
      if (commit) {
        fixture.scriptRevision = (fixture.scriptRevision ?? 1) + 1;
      }
      return fulfillJson(route, {
        base_scene_revision: body?.base_scene_revision ?? fixture.scene.revision,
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
        target_scene_revision: body?.target_scene_revision ?? fixture.scene.revision,
        unpatched_scene_drift: false,
      });
    }
    if (method !== "GET") {
      fixture.unknownMutations.push({ method, path, body });
      return fulfillJson(
        route,
        { code: "fixture_mutation_not_available", message: "Unexpected fixture mutation." },
        405,
      );
    }
    fixture.unknownGets.push(path);
    return fulfillJson(
      route,
      { code: "fixture_resource_not_available", message: "Resource omitted by this bounded fixture." },
      404,
    );
  });

  await page.goto(targetUrl.href, {
    waitUntil: "domcontentloaded",
    timeout: 90_000,
  });
  const modelTab = page
    .locator('.fm-side-rail[data-side="left"] [data-rail-item="model"]');
  if (
    (await modelTab.count()) > 0 &&
    (await modelTab.getAttribute("data-active")) !== "true"
  ) {
    if ((await modelTab.getAttribute("data-active")) !== "true") await modelTab.click();
  }
  const studyNode = page.locator('[data-node-id="model:study"]');
  await studyNode.waitFor({ state: "visible", timeout: 60_000 }).catch(async (error) => {
    const state = (await page.locator("body").innerText()).slice(0, 1200);
    throw new Error(id + " did not open the study model: " + state, { cause: error });
  });
  if ((await studyNode.getAttribute("aria-expanded")) === "false") {
    await studyNode.locator(".fm-explorer-tree-row__branch").click();
  }
  await page.locator('[data-node-id="model:study:execution"]').click();

  const inspector = page.locator('[data-slot="inspector-root"]').filter({
    has: page.getByRole("heading", { name: "Execution", exact: true }),
  });
  await inspector
    .waitFor({ state: "visible", timeout: 60_000 });
  await page.locator(".fm-simulation-startup").waitFor({
    state: "detached",
    timeout: 30_000,
  });
  assert.equal(
    await page.locator(".fm-simulation-startup").count(),
    0,
    "The real session-status and startup-readiness resources did not clear the startup overlay.",
  );
  assert(
    fixture.requests.some(
      (request) => request.method === "GET" && request.path === "/v2/sessions",
    ),
    "The production session-collection readiness resource was not read.",
  );
  assert(
    fixture.requests.some(
      (request) => request.method === "GET" && request.path === "/v2/sessions/current/status",
    ),
    "The production status readiness resource was not read.",
  );
  assert(
    fixture.requests.some(
      (request) => request.method === "GET" && request.path === SCENE_PATH,
    ),
    "The production canonical scene resource was not read.",
  );
  assert.equal(fixture.statusSnapshots.at(-1)?.session_id, SESSION_ID);
  assert.equal(fixture.statusSnapshots.at(-1)?.session_epoch, SESSION_EPOCH);
  assert.equal(
    fixture.statusSnapshots.at(-1)?.request_scope_epoch,
    REQUEST_SCOPE_EPOCH,
  );
  assert.equal(
    fixture.statusSnapshots.at(-1)?.simulation_preparation_revision,
    0,
  );
  assert.equal(fixture.statusSnapshots.at(-1)?.solver_state, "idle");
  assert.equal(
    fixture.requests.some(
      (request) => request.method === "GET" && request.path === PREPARATION_PATH,
    ),
    false,
    "An idle session with preparation revision 0 must not request an unadvertised preparation resource.",
  );

  return {
    context,
    fixture,
    id,
    inspector,
    page,
    pageErrors,
    realtimeSocketReady,
  };
}

async function prepareAdaptiveDraft(scenario) {
  const mode = scenario.inspector.getByRole("radio", {
    name: "Adaptive pool",
    exact: true,
  });
  await mode.click();
  const maxCpu = scenario.inspector.getByRole("slider", {
    name: "Max CPU share",
    exact: true,
  });
  await maxCpu.press("End");
  for (let step = 0; step < 5; step += 1) await maxCpu.press("ArrowLeft");
  return { mode, maxCpu };
}

function applyButton(inspector) {
  return inspector.locator('[data-slot="inspector-commit-bar"]').getByRole("button", {
    name: /^Apply\b/,
  });
}

function validationText(inspector) {
  return inspector.locator('[data-slot="inspector-commit-bar"] .fm-inspector__commit-text');
}

async function waitForRealtimeSocket(scenario) {
  let timeoutId = null;
  try {
    return await Promise.race([
      scenario.realtimeSocketReady,
      new Promise((_, reject) => {
        timeoutId = setTimeout(
          () => reject(new Error("Study Inspector realtime fixture did not connect.")),
          30_000,
        );
      }),
    ]);
  } finally {
    if (timeoutId !== null) clearTimeout(timeoutId);
  }
}

async function runRejectedCase(browser, testCase) {
  const scenario = await openStudyInspector(browser, {
    id: testCase.id,
    stage: testCase.stage,
  });
  try {
    const panelHandle = await scenario.inspector.elementHandle();
    const { mode } = await prepareAdaptiveDraft(scenario);
    const validation = validationText(scenario.inspector).filter({ hasText: testCase.expected });
    await validation.first().waitFor({ state: "visible", timeout: 15_000 });
    const messages = await validation.allTextContents();
    assert(
      messages.some((message) => message.includes(testCase.expected)),
      testCase.id + " did not show the expected adaptive workflow rejection: " + messages.join(" | "),
    );
    assert.equal(await mode.getAttribute("aria-checked"), "true");
    assert.equal(
      await applyButton(scenario.inspector).isDisabled(),
      true,
      testCase.id + " left Apply enabled for an unsupported workflow.",
    );
    assert.equal(
      await scenario.page.evaluate(
        (panel) => panel.isConnected && document.querySelector('[data-slot="inspector-root"]') === panel,
        panelHandle,
      ),
      true,
      testCase.id + " replaced the mounted Inspector while showing its rejection.",
    );
    assert.equal(scenario.fixture.mutations.length, 0);
    assert.deepEqual(scenario.fixture.unknownMutations, []);
    assert.deepEqual(scenario.pageErrors, []);
    return {
      id: testCase.id,
      messages,
      mutation_count: scenario.fixture.mutations.length,
      save_disabled: true,
      visible_rejection: true,
    };
  } finally {
    await scenario.context.close();
  }
}

async function runLegalSaveCase(browser, testCase) {
  const scenario = await openStudyInspector(browser, {
    id: testCase.id,
    stage: testCase.stage,
  });
  try {
    const { mode } = await prepareAdaptiveDraft(scenario);
    assert.equal(await mode.getAttribute("aria-checked"), "true");
    const save = applyButton(scenario.inspector);
    assert.equal(await save.isEnabled(), true);

    const responsePromise = scenario.page.waitForResponse(
      (response) =>
        response.request().method() === "POST" &&
        new URL(response.url()).pathname === TRANSACTIONS_PATH,
      { timeout: 30_000 },
    );
    await save.click();
    const response = await responsePromise;
    assert.equal(response.status(), 200);
    assert.equal(scenario.fixture.mutations.length, 1);

    const transaction = scenario.fixture.mutations[0];
    assert.equal(transaction.kind, "merge_patch");
    assert.equal(transaction.base_revision, 1);
    assert.equal(
      scenario.fixture.requests.filter(
        (request) => request.method === "POST" && request.path === TRANSACTIONS_PATH,
      ).length,
      1,
    );
    assert.equal(
      transaction.merge_patch.study.parallel_execution.mode,
      "adaptive",
    );
    assert.equal(transaction.merge_patch.study.parallel_execution.max_cpu_percent, 75);
    assert.equal(scenario.fixture.scene.study.requested_device, "cpu");
    assert.equal("stages" in transaction.merge_patch.study, false);
    assert.equal(scenario.fixture.scene.revision, 2);
    assert.deepEqual(scenario.fixture.unknownMutations, []);
    assert.deepEqual(scenario.pageErrors, []);

    return {
      id: testCase.id,
      base_revision: transaction.base_revision,
      mutation_count: scenario.fixture.mutations.length,
      parallel_mode: transaction.merge_patch.study.parallel_execution.mode,
      requested_device: scenario.fixture.scene.study.requested_device,
      response_status: response.status(),
    };
  } finally {
    await scenario.context.close();
  }
}

async function runStaleSceneCase(browser) {
  const scenario = await openStudyInspector(browser, {
    id: "fresh-scene-stage-revalidation",
    stage: { kind: "relax", stage_id: "stage-relax" },
    realtime: true,
  });
  try {
    const panelHandle = await scenario.inspector.elementHandle();
    const { mode, maxCpu } = await prepareAdaptiveDraft(scenario);
    const save = applyButton(scenario.inspector);
    assert.equal(await save.isEnabled(), true);

    const maxCpuHandle = await maxCpu.elementHandle();
    await maxCpu.focus();
    const priorOpacity = await maxCpu.evaluate(
      (input) => getComputedStyle(input).opacity,
    );

    await new Promise((resolveReady) => setTimeout(resolveReady, 150));
    const freshSceneResponsePromise = scenario.page.waitForResponse(
      (response) =>
        response.request().method() === "GET" &&
        new URL(response.url()).pathname === SCENE_PATH &&
        scenario.fixture.sceneReadRevisions.includes(2),
      { timeout: 30_000 },
    );

    scenario.fixture.scene = makeScene(
      { kind: "run", stage_id: "stage-run" },
      2,
    );
    const socket = await waitForRealtimeSocket(scenario);
    socket.send(JSON.stringify({
      contract_version: "1.0.0",
      payload: { request_scope_epoch: REQUEST_SCOPE_EPOCH },
      run_id: null,
      seq: 1,
      session_id: SESSION_ID,
      type: "hello",
    }));
    socket.send(JSON.stringify({
      contract_version: "1.0.0",
      payload: {
        changes: [
          {
            recommended_fetch: SCENE_PATH,
            resource: "model",
            resource_id: "scene",
            revision: 2,
          },
        ],
      },
      run_id: null,
      seq: 2,
      session_id: SESSION_ID,
      type: "resource.batch_changed",
    }));

    const freshSceneResponse = await freshSceneResponsePromise;
    assert.equal(freshSceneResponse.status(), 200);
    const freshScene = await freshSceneResponse.json();
    assert.equal(freshScene.revision, 2);
    assert.equal(freshScene.study.stages[0].kind, "run");

    const validation = validationText(scenario.inspector).filter({ hasText: "unavailable for run stages" });
    await validation.waitFor({ state: "visible", timeout: 15_000 });
    const validationMessages = await validation.allTextContents();
    assert(
      validationMessages.some((message) => message.includes("unavailable for run stages")),
      "Fresh run stage was not used to revalidate the existing adaptive draft.",
    );
    assert.equal(await mode.getAttribute("aria-checked"), "true");
    assert.equal(await maxCpu.getAttribute("aria-valuenow"), "75");
    assert.equal(await maxCpu.isEnabled(), true);
    assert.equal(
      await maxCpu.evaluate((input) => getComputedStyle(input).opacity),
      priorOpacity,
    );
    assert.equal(await maxCpu.evaluate((input) => document.activeElement === input), true);
    assert.equal(
      await scenario.page.evaluate(
        (panel) => panel.isConnected && document.querySelector('[data-slot="inspector-root"]') === panel,
        panelHandle,
      ),
      true,
      "Fresh validation replaced the mounted Study Inspector.",
    );
    assert.equal(
      await scenario.page.evaluate(
        (input) => input.isConnected && document.querySelector('[role="slider"][aria-label="Max CPU share"]') === input,
        maxCpuHandle,
      ),
      true,
      "Fresh validation replaced the edited CPU target input.",
    );
    assert.equal(await save.isDisabled(), true);
    assert.equal(scenario.fixture.mutations.length, 0);
    assert.deepEqual(scenario.fixture.unknownMutations, []);
    assert.deepEqual(scenario.pageErrors, []);

    return {
      fresh_revision: freshScene.revision,
      preserved_cpu_target: Number(await maxCpu.getAttribute("aria-valuenow")),
      preserved_parallel_mode: "adaptive",
      rejection_visible: true,
      save_disabled_after_fresh_read: true,
      mutation_count: scenario.fixture.mutations.length,
      inspector_root_preserved: true,
      focused_draft_input_preserved: true,
    };
  } finally {
    await scenario.context.close();
  }
}

async function main() {
  const playwright = await loadPlaywright();
  if (!playwright?.chromium) {
    throw new Error("Adaptive Study browser smoke requires Playwright or @playwright/test.");
  }

  await mkdir(reportRoot, { recursive: true });
  const browser = await playwright.chromium.launch({ headless: true });
  const rejectedCases = [
    {
      id: "frequency-response",
      stage: { kind: "frequency_response", stage_id: "stage-frequency-response" },
      expected: "unavailable for frequency_response stages",
    },
    {
      id: "run",
      stage: { kind: "run", stage_id: "stage-run" },
      expected: "unavailable for run stages",
    },
    {
      id: "unknown-stage",
      stage: { kind: "future_solver_stage", stage_id: "stage-unknown" },
      expected: "canonical, known stage types",
    },
    {
      id: "malformed-eigen-bias",
      stage: {
        kind: "eigenmodes",
        stage_id: "stage-eigen-malformed-bias",
        eigen_bias_field_sweep: { samples_a_per_m: [] },
      },
      expected: "malformed bias-field continuation samples",
    },
    {
      id: "malformed-raw-device",
      stage: { kind: "change_device", stage_id: "stage-device-invalid", device: 7 },
      expected: "explicit, valid device transition",
    },
  ];
  const legalCases = [
    {
      id: "relax-cpu",
      stage: { kind: "relax", stage_id: "stage-relax" },
    },
    {
      id: "eigen-k-path-cpu",
      stage: {
        eigen_count: 3,
        eigen_frequency_max: 2.5e9,
        eigen_frequency_min: 1.5e9,
        eigen_k_path: "G:0,0,0; X:1e7,0,0; G:0,0,0 | samples=2,2",
        eigen_operator: "full_2x2",
        eigen_target: "frequency_window",
        kind: "eigenmodes",
        stage_id: "stage-eigen-path",
      },
    },
  ];

  try {
    const rejected = [];
    for (const testCase of rejectedCases) {
      rejected.push(await runRejectedCase(browser, testCase));
    }
    const legal = [];
    for (const testCase of legalCases) {
      legal.push(await runLegalSaveCase(browser, testCase));
    }
    const stale = await runStaleSceneCase(browser);
    const report = {
      schema: "fullmag_study_adaptive_authoring_browser_v1",
      fixture_only: true,
      route: "/workspace",
      rejected,
      legal,
      stale_scene: stale,
      execution: "hosted-browser-required",
    };
    await writeFile(
      reportPath,
      JSON.stringify(report, null, 2) + "\n",
      { encoding: "utf8", flag: "wx" },
    );
    console.log(
      "Study adaptive authoring browser regression passed; report: " + reportPath,
    );
  } finally {
    await browser.close();
  }
}

await main();
