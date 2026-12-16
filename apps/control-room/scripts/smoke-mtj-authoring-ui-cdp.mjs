import { isMicroLabDeviceRead, NO_MICROLAB_ACCOUNT } from "./lib/microlab-device-fixture.mjs";
import { execFileSync, spawn } from "node:child_process";
import { accessSync, constants, mkdtempSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

import {
  connectCdpSocket,
  removeProfileDirectory,
  runTransportAuthoringSmoke,
  startChromium,
} from "./smoke-transport-authoring-ui-runtime.mjs";

const SESSION_ID = "mtj-smoke";
const SESSION_EPOCH = "mtj-smoke-epoch-1";
const REQUEST_SCOPE_EPOCH = "mtj-smoke-scope-1";
const API_INSTANCE_ID = "11111111-1111-4111-8111-111111111111";

const workspaceUrl =
  process.env.CONTROL_ROOM_URL ?? "http://localhost:3100/workspace";
const timeoutMs = Number(
  process.env.CONTROL_ROOM_MTJ_SMOKE_TIMEOUT_MS ?? 60_000,
);
const fixtureLane = process.env.CONTROL_ROOM_MTJ_FIXTURE_LANE === "fdm"
  ? "fdm"
  : "fem";

export function browserLogError(entry) {
  if (entry?.level !== "error") return null;
  const text = entry.text ?? "";
  return entry.url ? `${text} (${entry.url})` : text;
}

export function mtjAuthoringSmokeFailure(errors, unhandledRequests) {
  const uniqueBrowserErrors = [...new Set(errors)];
  const uniqueUnhandledRequests = [
    ...new Map(
      unhandledRequests.map((request) => [
        `${request.method} ${request.path}`,
        request,
      ]),
    ).values(),
  ];
  if (uniqueBrowserErrors.length === 0 && uniqueUnhandledRequests.length === 0) {
    return null;
  }
  return (
    `Browser errors (${errors.length}):\n${uniqueBrowserErrors.join("\n")}\n` +
    `unhandledRequests=${JSON.stringify(uniqueUnhandledRequests)}`
  );
}

export function keyboardSelectPlan(currentValue, optionValues, targetValue) {
  const targetIndex = optionValues.indexOf(targetValue);
  if (targetIndex < 0) {
    throw new Error(`Select has no option ${JSON.stringify(targetValue)}.`);
  }
  if (currentValue === targetValue) return [];
  return ["Home", ...Array.from({ length: targetIndex }, () => "ArrowDown")];
}

async function readJson(request) {
  const chunks = [];
  for await (const chunk of request) chunks.push(chunk);
  if (chunks.length === 0) return null;
  return JSON.parse(Buffer.concat(chunks).toString("utf8"));
}

function fixtureHeaders(extra = {}) {
  return {
    "access-control-allow-headers": "*",
    "access-control-allow-methods": "GET,POST,PATCH,PUT,DELETE,OPTIONS",
    "access-control-allow-origin": "*",
    "access-control-expose-headers":
      "x-api-contract-version,x-fullmag-api-instance,etag,x-request-id",
    "x-api-contract-version": "1.0.0",
    "x-fullmag-api-instance": API_INSTANCE_ID,
    ...extra,
  };
}

function writeJson(response, body, status = 200) {
  const payload = Buffer.from(JSON.stringify(body));
  response.writeHead(status, fixtureHeaders({
    "content-length": String(payload.byteLength),
    "content-type": "application/json",
  }));
  response.end(payload);
}

function writeEmpty(response, status) {
  response.writeHead(status, fixtureHeaders());
  response.end();
}

function normalizeFixturePath(pathname) {
  const prefix = `/v2/sessions/${SESSION_ID}`;
  if (pathname === prefix) return "/v2/sessions/current";
  if (pathname.startsWith(`${prefix}/`)) {
    return `/v2/sessions/current${pathname.slice(prefix.length)}`;
  }
  return pathname;
}

export async function startMtjFixtureServer(options = {}) {
  const lane = options.lane ?? fixtureLane;
  const tunnelBarriers = [
    {
      id: "known-tunnel",
      enabled: true,
      surface_selector: {
        kind: "multilayer_face_pair",
        axis: "z",
        lower_object_id: "pinned_layer",
        upper_object_id: "free_layer",
      },
      ra_p: 1.2e-11,
      tmr_0: 1.5,
      g_p: null,
      g_ap: null,
      v_half: 0.5,
      v_breakdown: 1.2,
      barrier_thickness_m: 1.1e-9,
      refresh_mode: "per_rk_stage",
      refresh_epsilon_m: 1e-4,
      barrier_formulation: "broken_h1_robin",
      breakdown_policy: "abort_stage",
      reaction_on_reference: true,
      bdr_c1_p: 0,
      bdr_c1_ap: 0,
      bdr_c2_p: 0,
      bdr_c2_ap: 0,
      torkance_dl_a1: 0,
      torkance_dl_a2: 0,
      torkance_fl_b0: 0,
      torkance_fl_b1: 0,
      torkance_fl_b2: 0,
      schema_version: "mtj_tunnel_barrier.v1",
      formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1",
    },
    {
      id: "future-tunnel",
      kind: "unsupported",
      variant: "FutureBarrierVariant",
      raw: { experimental: true },
    },
  ];
  const exchangeBiasInterfaces = [
    {
      id: "known-eb",
      enabled: true,
      surface_selector: { kind: "box_face", object_id: "pinned_layer", face: "bottom" },
      J_eb: 1.5e-4,
      K_rot: 0,
      direction: [1, 0, 0],
      af_model: "static_unidirectional",
      af_thickness_m: null,
      af_anisotropy_Jpm3: null,
      af_grain_size_m: null,
      af_seed: null,
      schema_version: "mtj_exchange_bias.v1",
      formula_version: "exchange_bias_unidirectional.fullmag.v1",
    },
  ];
  const interfacialAnisotropies = [
    {
      id: "known-pma",
      enabled: true,
      surface_selector: { kind: "box_face", object_id: "free_layer", face: "bottom" },
      K_s: 1.1e-3,
      vcma_xi: 3e-14,
      barrier_thickness: 1.1e-9,
      tunnel_barrier_id: "known-tunnel",
      normal: [0, 0, 1],
      schema_version: "mtj_interfacial_anisotropy.v1",
      formula_version: "interfacial_pma_vcma.fullmag.v1",
    },
  ];
  const externalCircuits = [
    {
      id: "known-circuit",
      enabled: true,
      topology: "four_terminal",
      tunnel_barrier_id: "known-tunnel",
      top_terminal_id: "top",
      bottom_terminal_id: "bottom",
      z0: 50,
      r_series: 10,
      r_shunt: null,
      c_pad: 1e-13,
      l_field_line: 0,
      bias_tee_c: null,
      bias_tee_l: null,
      r_load: null,
      dc_bias_current: 0,
      dc_bias_voltage: 0.25,
      rf_power_dbm: -10,
      rf_frequency_hz: 5e9,
      rf_phase_rad: 0,
      field_line_drive: null,
      dc_envelope: null,
      schema_version: "mtj_external_circuit.v1",
    },
  ];

  let sceneRevision = 1;
  let physicsGraphEnabled = Boolean(options.initialPhysicsGraphEnabled);
  let forceNextMutationConflict = false;
  const sessionErrorState = {
    clearGeneration: 0,
    entries: [],
    revision: 0,
    sessionId: SESSION_ID,
  };
  let visualizationState = {
    active_quantity_id: "m",
    auto_contrast: true,
    camera: { position: [3, 2, 2], projection: "perspective", target: [0, 0, 0], up: [0, 0, 1] },
    clip: { enabled: false, normal_axis: "z", offset: 0 },
    colormap: "viridis",
    contrast_max: null,
    contrast_min: null,
    diagnostics: { warnings: [] },
    domains: { active_scope_id: null, active_scope_kind: "domain" },
    fdm: { x_chosen_size: 1, y_chosen_size: 1 },
    fem: { topology_mode: "surface", volume_edges_budget: 0 },
    field_component: "magnitude",
    layers: {
      bounds: { visible: true },
      points: { visible: false },
      quantity_overlay: { visible: true },
      surface: { opacity: 0.94, visible: true },
      vectors: { density: 2, domain: "full_domain", visible: false },
      wireframe: { visible: true },
    },
    max_points: 120_000,
    overrides: [],
    quantity: {
      active_quantity_id: "m",
      auto_contrast: true,
      colormap: "viridis",
      contrast_max: null,
      contrast_min: null,
      field_component: "magnitude",
    },
    revision: 1,
    sampling: { max_glyphs: 192, max_points: 120_000 },
    schema_version: 1,
    slice: { layer: 0, mode: "xy" },
    slice_layer: 0,
    slice_mode: "xy",
    trim: { enabled: false, max: [1, 1, 1], min: [0, 0, 0] },
    vector_density: 2,
    vector_glyphs: false,
    view_mode: "3d",
    x_chosen_size: 1,
    y_chosen_size: 1,
  };
  const requests = [];
  const unhandledRequests = [];

  const sceneFixture = () => ({
    current_modules: { excitation_analysis: null, modules: [] },
    editor: {},
    magnetization_assets: [],
    materials: [],
    metadata: {
      authoring_schema: "scene-document.v1",
      id: "mtj-authoring-smoke",
      name: "MTJ authoring smoke",
      source_of_truth: "fixture",
    },
    objects: [
      {
        allocated_region_ids: [],
        geometry: { geometry_kind: "Box", geometry_params: { size: [100e-9, 100e-9, 2e-9] } },
        id: "pinned_layer",
        material_ref: null,
        name: "Pinned Layer",
        physics_stack: [],
        region_name: "pinned_layer",
        regions: [],
        role: "magnet",
        tags: [],
        transform: { pivot: [0, 0, 0], rotation_quat: [0, 0, 0, 1], scale: [1, 1, 1], translation: [0, 0, 0] },
      },
      {
        allocated_region_ids: [],
        geometry: { geometry_kind: "Box", geometry_params: { size: [100e-9, 100e-9, 2e-9] } },
        id: "free_layer",
        material_ref: null,
        name: "Free Layer",
        physics_stack: [],
        region_name: "free_layer",
        regions: [],
        role: "magnet",
        tags: [],
        transform: { pivot: [0, 0, 0], rotation_quat: [0, 0, 0, 1], scale: [1, 1, 1], translation: [0, 0, 3.1e-9] },
      },
    ],
    outputs: { items: [] },
    revision: sceneRevision,
    scene_revision: sceneRevision,
    study: {
      demag_enabled: true,
      demag_realization: "auto",
      exchange_enabled: true,
      external_field: [0, 0, 0],
      fem_demag_solver_policy: null,
      requested_backend: lane,
      requested_cpu_threads: 4,
      requested_device: "cpu",
      requested_mode: "strict",
      requested_precision: "double",
      solver: {},
      stages: [],
    },
    universe: {
      id: "universe",
      name: "Universe",
      size: [1e-6, 1e-6, 1e-6],
    },
  });

  const physicsGraphFixture = () => {
    const makeModule = (id, kind, family, label, appliesTo, activation = "active") => ({
      activation,
      applies_to: appliesTo,
      authored_state: "authored",
      capability: activation === "unsupported" ? "unsupported" : "semantic_only",
      depends_on: [],
      id,
      kind,
      presentation: { family, label },
      solve_domain: [],
      source_path: `/fixture/${kind}/${id}`,
    });
    return {
      edges: [],
      modules: physicsGraphEnabled
        ? [
            ...tunnelBarriers.map((item) =>
              makeModule(
                item.id,
                "tunnel_barrier",
                item.kind === "unsupported" ? "unsupported" : "broken_h1_robin",
                item.id,
                [{ kind: "cross_object", object_ids: ["pinned_layer", "free_layer"] }],
                item.kind === "unsupported" ? "unsupported" : "active",
              ),
            ),
            ...exchangeBiasInterfaces.map((item) =>
              makeModule(
                item.id,
                "exchange_bias",
                item.af_model,
                item.id,
                [{ kind: "cross_object", object_ids: ["pinned_layer", "free_layer"] }],
              ),
            ),
            ...interfacialAnisotropies.map((item) =>
              makeModule(
                item.id,
                "interfacial_anisotropy",
                "interfacial_pma",
                item.id,
                [{ kind: "object", object_id: "free_layer" }],
              ),
            ),
            ...externalCircuits.map((item) =>
              makeModule(
                item.id,
                "external_circuit",
                item.topology,
                item.id,
                [{ kind: "global" }],
              ),
            ),
          ]
        : [],
      provenance: { normalizer: "physics_graph.v1" },
      scene_revision: sceneRevision,
      schema_version: "physics_graph.v1",
    };
  };

  const server = createServer(async (request, response) => {
    const url = new URL(request.url ?? "/", "http://127.0.0.1");
    const path = normalizeFixturePath(url.pathname);
    if (request.method === "OPTIONS") {
      writeEmpty(response, 204);
      return;
    }
    const body = request.method === "GET" || request.method === "DELETE" ? null : await readJson(request);
    requests.push({ body, method: request.method, path });

    if (path === "/v2/sessions" && request.method === "GET") {
      writeJson(response, {
        schema_version: "2.0.0",
        sessions: [
          {
            current: true,
            name: "MTJ smoke",
            session_id: SESSION_ID,
            status: "active",
          },
        ],
      });
      return;
    }

    if (path === "/v2/platform/instances" && request.method === "GET") {
      writeJson(response, {
        first_port: 3197,
        instances: [],
        last_port: 3260,
        schema_version: "1.0.0",
        self_api_instance_id: API_INSTANCE_ID,
      });
      return;
    }
    if (path === "/v2/platform/health" && request.method === "GET") {
      writeJson(response, {
        active_session: true,
        api_contract_version: "1.0.0",
        status: "ok",
        uptime_seconds: 1,
      });
      return;
    }
    if (isMicroLabDeviceRead(path, request.method)) {
      writeJson(response, NO_MICROLAB_ACCOUNT);
      return;
    }
    if (path === "/v2/platform/public-context" && request.method === "GET") {
      writeJson(response, {
        schema_version: "1.0.0",
        server_mode: "local",
        auth_required: false,
        static_ui_enabled: true,
      });
      return;
    }
    if (path === "/v2/platform/runtime-context" && request.method === "GET") {
      writeJson(response, {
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
      return;
    }
    if (path === "/v2/platform/dsl-schema" && request.method === "GET") {
      writeJson(response, {
        attributes: {},
        commands: {},
        enums: {},
        param_groups: {},
        quantities: [],
        schema_sha256: "fixture-dsl-schema-sha256",
        schema_version: "dsl_schema.v1",
      });
      return;
    }
    if (path === "/v2/platform/capabilities" && request.method === "GET") {
      writeJson(response, { engines: [], profile_version: "fixture.v1" });
      return;
    }
    if (path === "/v2/platform/compute/nodes" && request.method === "GET") {
      writeJson(response, {
        nodes: [],
        schema_version: "compute_nodes.v1",
        stale_after_seconds: 30,
        state: "not_probed",
      });
      return;
    }

    if (path === "/v2/workspace/settings/telemetry.enabled" && request.method === "GET") {
      writeJson(response, { is_default: true, key: "telemetry.enabled", value: false, writable: true });
      return;
    }
    if (path === "/v2/workspace/settings/update.available" && request.method === "GET") {
      writeJson(response, { is_default: true, key: "update.available", value: null, writable: false });
      return;
    }
    if (path === "/v2/workspace/items" && request.method === "GET") {
      writeJson(response, { items: [], outcome: { state: "ready" } });
      return;
    }
    if (path === "/v2/analysis/runs" && request.method === "GET") {
      writeJson(response, { schema_version: "analysis_run_catalog.v1", total_runs: 0, runs: [] });
      return;
    }
    if (
      (path === "/v2/analysis/postprocessing/trajectories/list" ||
        path === "/v2/sessions/current/analysis/postprocessing/trajectories/list") &&
      request.method === "GET"
    ) {
      writeJson(response, { trajectories: [], scanned_roots: [] });
      return;
    }

    if (path === "/v2/sessions/current/diagnostics/session-errors") {
      if (request.method === "GET") {
        writeJson(response, sessionErrorState);
        return;
      }
      if (request.method === "POST") {
        if (body?.clearGeneration !== sessionErrorState.clearGeneration) {
          writeJson(response, { code: "session_error_history_cleared" }, 409);
          return;
        }
        for (const { eventId, ...event } of body?.events ?? []) {
          if (sessionErrorState.entries.some((entry) => entry.fingerprint === eventId)) continue;
          sessionErrorState.entries.push({ ...event, fingerprint: eventId, sessionId: SESSION_ID });
          sessionErrorState.revision += 1;
        }
        writeJson(response, sessionErrorState);
        return;
      }
      if (request.method === "DELETE") {
        sessionErrorState.entries = [];
        sessionErrorState.clearGeneration += 1;
        sessionErrorState.revision += 1;
        writeJson(response, sessionErrorState);
        return;
      }
    }
    if (path === "/v2/sessions/current/diagnostics/cpu" && request.method === "GET") {
      writeJson(response, {
        logical_cpus: 0,
        memory_total_mb: 0,
        memory_used_mb: 0,
        model_name: null,
        process_cpu_percent: 0,
        process_rss_mb: 0,
        process_threads: 0,
        reason: "MTJ fixture does not probe host telemetry.",
        sample_time_unix_ms: 1,
        status: "unavailable",
        utilization_cpu_percent: 0,
      });
      return;
    }
    if (path === "/v2/sessions/current/diagnostics/performance" && request.method === "GET") {
      writeJson(response, {
        elapsed_monotonic_ns: 0,
        gpu_scope: "unavailable",
        points: [],
        reason: "MTJ fixture does not run a native worker.",
        revision: `mtj-performance-${sceneRevision}`,
        rows_dropped: 0,
        sample_sequence: 0,
        state: "unavailable",
        unique_step_callback_records: 0,
      });
      return;
    }
    if (path === "/v2/sessions/current/diagnostics/gpu" && request.method === "GET") {
      writeJson(response, {
        devices: [],
        reason: "MTJ fixture does not probe host telemetry.",
        sample_time_unix_ms: 1,
        status: "unavailable",
      });
      return;
    }

    if (path === "/v2/sessions/current/model/mtj-validation" && request.method === "POST") {
      const candidate = body?.candidate ?? {};
      const vBreakdown = candidate.resource?.v_breakdown ?? candidate.resource?.v_breakdown_v;
      const valid = vBreakdown == null || vBreakdown > 0;
      writeJson(response, {
        validation_version: "mtj-authoring-validation.v1",
        scene_revision: sceneRevision,
        valid,
        capability_status: valid ? "semantic_only" : "unsupported",
        requested_lane: null,
        resolved_lane: null,
        issues: valid
          ? []
          : [
              {
                code: "invalid_v_breakdown",
                message: "v_breakdown must be > 0",
                path: "candidate.resource.v_breakdown",
                severity: "error",
              },
            ],
      });
      return;
    }

    const handleCollectionCrud = (prefix, collection) => {
      if (path === prefix && request.method === "GET") {
        writeJson(response, { items: collection, scene_revision: sceneRevision });
        return true;
      }
      if (path === prefix && request.method === "POST") {
        if (forceNextMutationConflict || (body?.base_revision != null && body.base_revision !== sceneRevision)) {
          forceNextMutationConflict = false;
          writeJson(response, {
            code: "scene_revision_conflict",
            message: `Stale base_revision ${body?.base_revision} != ${sceneRevision}`,
          }, 409);
          return true;
        }
        collection.push(structuredClone(body.resource));
        sceneRevision += 1;
        writeJson(response, {
          committed_scene: sceneFixture(),
          resource: body.resource,
          scene_revision: sceneRevision,
        });
        return true;
      }
      if (path.startsWith(`${prefix}/`)) {
        const id = decodeURIComponent(path.slice(prefix.length + 1));
        if (request.method === "GET") {
          const item = collection.find((entry) => entry.id === id);
          if (!item) {
            writeJson(response, { code: "not_found", message: `Missing ${id}` }, 404);
            return true;
          }
          writeJson(response, item);
          return true;
        }
        if (request.method === "PATCH") {
          if (forceNextMutationConflict || (body?.base_revision != null && body.base_revision !== sceneRevision)) {
            forceNextMutationConflict = false;
            writeJson(response, {
              code: "scene_revision_conflict",
              message: `Stale base_revision ${body?.base_revision} != ${sceneRevision}`,
            }, 409);
            return true;
          }
          const idx = collection.findIndex((item) => item.id === id);
          if (idx < 0) {
            writeJson(response, { code: "not_found", message: `Missing ${id}` }, 404);
            return true;
          }
          collection[idx] = structuredClone(body.resource);
          sceneRevision += 1;
          writeJson(response, {
            committed_scene: sceneFixture(),
            resource: body.resource,
            scene_revision: sceneRevision,
          });
          return true;
        }
        if (request.method === "DELETE") {
          const idx = collection.findIndex((item) => item.id === id);
          if (idx < 0) {
            writeJson(response, { code: "not_found", message: `Missing ${id}` }, 404);
            return true;
          }
          const [removed] = collection.splice(idx, 1);
          sceneRevision += 1;
          writeJson(response, {
            committed_scene: sceneFixture(),
            deleted: true,
            id,
            resource: removed,
            scene_revision: sceneRevision,
          });
          return true;
        }
      }
      return false;
    };

    if (
      handleCollectionCrud("/v2/sessions/current/model/tunnel-barriers", tunnelBarriers) ||
      handleCollectionCrud("/v2/sessions/current/model/exchange-bias-interfaces", exchangeBiasInterfaces) ||
      handleCollectionCrud("/v2/sessions/current/model/interfacial-anisotropies", interfacialAnisotropies) ||
      handleCollectionCrud("/v2/sessions/current/model/external-circuits", externalCircuits)
    ) {
      return;
    }

    if (path === "/v2/sessions/current/persistence/exports" && request.method === "POST") {
      writeJson(response, { fms_base64: "Zml4dHVyZQ==", profile: body?.profile ?? "resume", session_id: SESSION_ID, size_bytes: 7 });
      return;
    }
    if (path === "/v2/sessions/current/model/script" && request.method === "GET") {
      const source = "import fullmag as fm\n# Canonical MTJ export fixture\n";
      writeJson(response, {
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
        scene_revision: sceneRevision,
        script_binding_id: "mtj-smoke-binding",
        script_path: "/tmp/mtj-smoke.py",
        script_revision: 1,
        source,
        source_sha256: "fixture-script-source-sha256",
        unpatched_scene_drift: false,
        unsaved_to_disk: true,
      });
      return;
    }
    if (path === "/v2/sessions/current/model/script/analyze" && request.method === "POST") {
      const source = typeof body?.source === "string"
        ? body.source
        : "import fullmag as fm\n# Canonical MTJ export fixture\n";
      writeJson(response, {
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
        scene_revision: sceneRevision,
        script_revision: 1,
        source_sha256: "fixture-script-source-sha256",
      });
      return;
    }
    if (path === "/v2/sessions/current/model/script/patch" && request.method === "POST") {
      const source = typeof body?.source === "string"
        ? body.source
        : "import fullmag as fm\n# Canonical MTJ export fixture\n";
      writeJson(response, {
        base_scene_revision: body?.base_scene_revision ?? sceneRevision,
        committed: Boolean(body?.commit),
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
        script_revision: 1,
        source_sha256: "fixture-script-source-sha256",
        target_scene_revision: body?.target_scene_revision ?? sceneRevision,
        unpatched_scene_drift: false,
      });
      return;
    }
    if (path === "/v2/sessions/current/status") {
      writeJson(response, {
        api_contract_version: "1.0.0",
        capabilities: {
          algorithms_available: ["llg_overdamped"],
          binary_fields: true,
          cell_fields: lane === "fdm",
          eigen_modes: false,
          node_fields: lane === "fem",
          explicit_topology: lane === "fem",
          structured_grid: lane === "fdm",
          gpu_telemetry: false,
          preview_2d: true,
          preview_3d: true,
          scalar_history: true,
          mtj_authoring: {
            contract_version: "mtj-authoring-capabilities.v1",
            validation_state: "unvalidated",
            tunnel_barrier: { authoring_allowed: true, reason: "Semantic MTJ tunnel barrier.", status: "semantic_only" },
            exchange_bias: { authoring_allowed: true, reason: "Semantic exchange bias.", status: "semantic_only" },
            interfacial_anisotropy: { authoring_allowed: true, reason: "Semantic interfacial PMA/VCMA.", status: "semantic_only" },
            external_circuit: { authoring_allowed: true, reason: "Semantic lumped circuit DAE.", status: "semantic_only" },
            interlayer_exchange: { authoring_allowed: true, reason: "Semantic interlayer exchange.", status: "semantic_only" },
            voronoi_granular: { authoring_allowed: true, reason: "Semantic Voronoi granular field.", status: "semantic_only" },
            mtj_sweeps: { authoring_allowed: true, reason: "Semantic MTJ sweep protocols.", status: "semantic_only" },
          },
          active_lane: {
            schema_version: "active-lane-capabilities.v2",
            authored: { backend: lane, discretization: lane, device: "auto", precision: "double", mode: "strict" },
            requested: { backend: lane, discretization: lane, device: "auto", precision: "double", mode: "strict" },
            resolved: { backend: lane, discretization: lane, device: "cpu", precision: "double", mode: "strict" },
            source: { kind: "planner", capability_profile_version: "fixture", engine_id: lane === "fem" ? "fem_cpu_reference" : "fdm_cpu_reference", authored_intent: "fixture", effective_request: "fixture" },
            qualification: { status: "not_asserted", reason: "MTJ authoring smoke fixture." },
            operations: {},
          },
        },
        display: {
          active_quantity_id: "m",
          field_component: "magnitude",
          view_mode: "3d",
          vector_glyphs: false,
        },
        domain: { cell_count: lane === "fem" ? 24 : 64, discretization: lane, generation_id: 1 },
        energies: {},
        lifecycle: {
          commandability: "allowed",
          connectivity: "connected",
          session_resource: "active",
          solver: "idle",
        },
        metrics: { steps_per_second: null, total: { steps: 0, time_seconds: 0 }, total_steps: 0, uptime_seconds: 1 },
        resources: {
          artifact_revision: 0,
          artifacts_revision: 0,
          command_completion_revision: 1,
          commands_revision: 1,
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
          scene_revision: sceneRevision,
          simulation_preparation_revision: 0,
          solver_profile_revision: 0,
          stages_revision: 1,
          topology_revision: 0,
          visualization_state_revision: visualizationState.revision,
          workspace_revision: 0,
        },
        run: null,
        runtime_bundle_version: "mtj-authoring-smoke",
        session: {
          created_at: "2026-12-07T00:00:00.000Z",
          name: "MTJ smoke",
          request_scope_epoch: REQUEST_SCOPE_EPOCH,
          session_epoch: SESSION_EPOCH,
          session_id: SESSION_ID,
          workspace_root: "/tmp/fullmag-mtj-smoke",
        },
        solver: { state: "idle" },
      });
      return;
    }
    if (path === "/v2/sessions/current/simulation/preparation") {
      writeJson(response, {
        preparation_id: "mtj-smoke-prep",
        revision: 0,
        status: "ready",
        started_at_unix_ms: 0,
        completed_at_unix_ms: 1,
        active_stage_id: null,
        requested_execution: { backend: lane, device: "cpu", engine_id: lane === "fem" ? "fem_cpu_reference" : "fdm_cpu_reference", mode: "strict", precision: "double", runtime_family: "fixture", worker: "fixture" },
        resolved_execution: { backend: lane, device: "cpu", engine_id: lane === "fem" ? "fem_cpu_reference" : "fdm_cpu_reference", mode: "strict", precision: "double", runtime_family: "fixture", worker: "fixture" },
        stages: [],
        log_tail: [],
        failure: null,
      });
      return;
    }
    if (path === "/v2/sessions/current/model/scene") {
      writeJson(response, sceneFixture());
      return;
    }
    if (path === "/v2/sessions/current/model/physics-graph") {
      writeJson(response, physicsGraphFixture());
      return;
    }
    if (path === "/v2/sessions/current/model/readiness") {
      writeJson(response, {
        blockers: [],
        capabilities: {
          move: { available: true, reason: null },
          rotate: { available: true, reason: null },
          scale: { available: true, reason: null },
        },
        checks: [],
        ready_to_export: true,
        ready_to_run: false,
        scene_revision: sceneRevision,
      });
      return;
    }
    if (path === "/v2/sessions/current/model/frozen-spins") {
      writeJson(response, { count: 0, definitions: [], revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/regions") {
      writeJson(response, { geometry_realization_revision: sceneRevision, regions: [], scene_revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/couplings") {
      writeJson(response, { couplings: [], scene_revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/material-fields") {
      writeJson(response, { fields: [], scene_revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/region-diagnostics") {
      writeJson(response, { diagnostics: [], scene_revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/geometry/validation") {
      writeJson(response, { backend_target: lane, diagnostics: [], dirty: false, scene_revision: sceneRevision, status: "valid" });
      return;
    }
    if (path === "/v2/sessions/current/model/geometry/diagnostics") {
      writeJson(response, { backend_target: lane, diagnostics: [], scene_revision: sceneRevision, status: "valid" });
      return;
    }
    if (path === "/v2/sessions/current/model/geometry/capabilities") {
      writeJson(response, { csg_capabilities: [], primitive_capabilities: [], revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/geometry/realizations/current") {
      writeJson(response, { geometry_realization_revision: sceneRevision, objects: [], scene_revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/planar-monitors") {
      writeJson(response, { count: 0, monitors: [], scene_revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/universe") {
      writeJson(response, { mesh_dirty: false, object_bounds_max: [100e-9, 100e-9, 5.1e-9], object_bounds_min: [0, 0, 0], scene_revision: sceneRevision, study_universe_mesh: null, universe: null });
      return;
    }
    if (path === "/v2/sessions/current/meshing/capabilities") {
      writeJson(response, { mesh_adaptivity_state: null, mesh_capabilities: null, revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/meshing/semantics") {
      writeJson(response, { mesh_build_diagnostics: null, object_configs: [], render_only_controls_do_not_change_solver_domain: true, revision: sceneRevision, shared_domain_config: {}, solver_mesh: null, universe_config: null });
      return;
    }
    if (path === "/v2/sessions/current/meshing/policies/universe") {
      writeJson(response, { config: null, effective_config: null, revision: sceneRevision });
      return;
    }
    if (/^\/v2\/sessions\/current\/meshing\/policies\/objects\/[^/]+$/.test(path)) {
      writeJson(response, { config: null, inherited_config: { hmax: 1e-8 }, revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/meshing/builds/current") {
      writeJson(response, { active_build: null, effective_airbox_target: null, effective_per_object_targets: null, last_build_error: null, last_build_summary: null, mesh_pipeline_status: [], policy_diff: [], provenance: null, published_resources: null, resolved_policy: null, revision: sceneRevision, shared_domain_build_report: null });
      return;
    }
    if (path === "/v2/sessions/current/meshing/builds/latest-successful") {
      writeJson(response, {
        effective_airbox_target: null,
        effective_per_object_targets: null,
        geometry_realization_revision: sceneRevision,
        last_build_error: null,
        last_success: null,
        revision: sceneRevision,
        source_scene_revision: sceneRevision,
      });
      return;
    }
    if (path === "/v2/sessions/current/meshing/builds") {
      writeJson(response, { history: [], revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/meshing/summary") {
      writeJson(response, { effective_airbox_target: null, revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/meshing/quality-gates") {
      writeJson(response, { gates: { checks: [], status: "pass" }, revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/meshing/size-fields") {
      writeJson(response, { realized_size_fields: { fields: [] }, revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/meshing/mesh/periodic_pairs.v1") {
      writeJson(response, { pairs: [], revision: sceneRevision, schema_version: "periodic_pairs.v1", status: "unavailable", status_reasons: [] });
      return;
    }
    if (path === "/v2/sessions/current/meshing/meshes/shared-domain/quality-gates") {
      writeJson(response, { gates: null, mixed_certificate: { certificate_fingerprint: null, certificate_schema_version: null, certificate_status: null, family_gates: [], mesh_revision: sceneRevision, reason: "Fixture.", status: "unavailable", topology_fingerprint: null }, revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/meshing/meshes/shared-domain/realized-size-fields") {
      writeJson(response, { realized_size_fields: { fields: [] }, revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/current-transports") {
      writeJson(response, { items: [], scene_revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/spin-transports") {
      writeJson(response, { items: [], scene_revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/spin-interfaces") {
      writeJson(response, { items: [], scene_revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/spin-torques") {
      writeJson(response, { items: [], scene_revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/oersted-fields") {
      writeJson(response, { items: [], scene_revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/model/field-drives") {
      writeJson(response, { drives: [], scene_revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/visualization/state") {
      if (request.method === "PATCH" && body && typeof body === "object") {
        visualizationState = {
          ...visualizationState,
          ...body,
          camera: body.camera ? { ...visualizationState.camera, ...body.camera } : visualizationState.camera,
          layers: body.layers ? { ...visualizationState.layers, ...body.layers } : visualizationState.layers,
          revision: visualizationState.revision + 1,
        };
      }
      writeJson(response, visualizationState);
      return;
    }
    if (path === "/v2/sessions/current/visualization/mode-compositions/active") {
      const baseComposition = {
        artifact_revision: "",
        composition_id: "active",
        layers: [],
        lifecycle: { artifact_revision: 0, mesh_revision: 0, run_id: null, session_id: SESSION_ID },
        phase_clock: { master_rate_hz: 1, synchronized: true },
        revision: sceneRevision,
        run_id: "",
        schema_version: "mode-composition.v1",
        stage_id: "",
      };
      writeJson(response, request.method === "PATCH"
        ? { ...baseComposition, revision: sceneRevision + 1, ...(body?.phase_clock ? { phase_clock: body.phase_clock } : {}) }
        : baseComposition);
      return;
    }
    if (path === "/v2/sessions/current/visualization/client-acks" && request.method === "POST") {
      writeJson(response, { client_id: body.client_id, revision: body.revision, status: body.status });
      return;
    }
    if (path === "/v2/sessions/current/simulation/runs/current") {
      writeJson(response, {
        active_stage_index: null, active_stage_kind: null, artifact_dir: "/tmp/fullmag-mtj-smoke/artifacts",
        requested_backend: lane, requested_device: "cpu", requested_mode: "strict", requested_precision: "double",
        resolved_backend: lane, resolved_device: "cpu", resolved_engine_id: lane === "fem" ? "fem_cpu_reference" : "fdm_cpu_reference",
        resolved_fallback: null, resolved_mode: "strict", resolved_precision: "double", resolved_runtime_family: "fixture", resolved_worker: null,
        revision: sceneRevision, run_id: "mtj-smoke-run", session_id: SESSION_ID, solver_time_seconds: 0,
        started_at: "2026-12-07T00:00:00.000Z", status: "idle", status_reason: null, total_stages: 1, total_steps: 0,
      });
      return;
    }
    if (path === "/v2/sessions/current/simulation/commands") {
      writeJson(response, { commands: [], revision: 1, runtime_controls: [{ enabled: true, kind: "solve", reason: null }] });
      return;
    }
    if (path === "/v2/sessions/current/simulation/solver/status") {
      writeJson(response, { revision: 1, runtime_state: "idle" });
      return;
    }
    if (path === "/v2/sessions/current/simulation/stages/execution") {
      writeEmpty(response, 204);
      return;
    }
    if (/^\/v2\/sessions\/current\/simulation\/objects\/[^/]+\/metrics$/.test(path)) {
      const objectId = decodeURIComponent(path.split("/").at(-2) ?? "free_layer");
      writeJson(response, {
        energies: { anisotropy: null, demag: null, dmi: null, exchange: null, total: null, zeeman: null },
        has_solver_sample: false,
        magnetization_average: { mx: 1, my: 0, mz: 0 },
        object_id: objectId,
        revision: sceneRevision,
        source: "fixture",
        step: 0,
        time_seconds: 0,
      });
      return;
    }
    if (path === "/v2/sessions/current/persistence/checkpoints") {
      writeJson(response, { checkpoints: [], revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/data/quantities") {
      writeJson(response, {
        quantities: [{ component_mode: "vector", id: "m", label: "Magnetization", units: "A/m" }],
        revision: sceneRevision,
      });
      return;
    }
    if (path === "/v2/sessions/current/data/observation-frames") {
      writeJson(response, { frames: [], run_id: "mtj-smoke-run" });
      return;
    }
    if (path === "/v2/sessions/current/data/domain/fdm-multilayer-layout") {
      if (lane === "fem") {
        writeEmpty(response, 204);
        return;
      }
      writeJson(response, {
        airbox: null,
        available: false,
        backend: "fdm",
        common_transform_layout: null,
        domain_generation_id: "mtj-domain-1",
        execution_revision: sceneRevision,
        layers: [],
        layout_fingerprint: null,
        layout_revision: sceneRevision,
        observation_revision: sceneRevision,
        requested_mode: "single_grid",
        resolved_mode: "single_grid",
        schema_version: "fdm-multilayer-layout.v1",
        strategy: "single_grid",
        unavailable_reason: "single_grid_session",
      });
      return;
    }
    if (
      path === "/v2/sessions/current/meshing/meshes/shared-domain/manifest" ||
      path === "/v2/sessions/current/data/domain/topology" ||
      path === "/v2/sessions/current/data/fdm-region-membership" ||
      path === "/v2/sessions/current/data/fdm-region-memberships" ||
      path === "/v2/sessions/current/analysis/frequency-domain/manifest.v1" ||
      path === "/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v2" ||
      path === "/v2/sessions/current/analysis/frequency-domain/eigen/branches.v2" ||
      path === "/v2/sessions/current/analysis/frequency-domain/eigen/dispersion" ||
      path === "/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep" ||
      path === "/v2/sessions/current/analysis/frequency-domain/response/progress.v1"
    ) {
      writeEmpty(response, 204);
      return;
    }
    if (path === "/v2/sessions/current/data/domain/meta") {
      writeJson(response, {
        bounds: { max: [100e-9, 100e-9, 5.1e-9], min: [0, 0, 0] },
        coordinate_system: "cartesian",
        counts: lane === "fem" ? { boundary_faces: 12, elements: 24, nodes: 18 } : { cells: 64 },
        dimension: 3,
        discretization: lane,
        domain_id: "mtj-domain",
        ...(lane === "fem" ? { element_type: "tet4", grid: null } : { grid: { origin: [0, 0, 0], shape: [4, 4, 4], spacing: [25e-9, 25e-9, 1.2e-9] } }),
        generation_id: "mtj-domain-1",
        units: { length: "m" },
      });
      return;
    }
    if (path === "/v2/sessions/current/data/fields") {
      writeJson(response, { domain_generation_id: "mtj-domain-1", quantities: [], revision: sceneRevision });
      return;
    }
    if (path === "/v2/sessions/current/data/scalars") {
      const columns = (url.searchParams.get("columns") ?? "").split(",").filter(Boolean);
      writeJson(response, {
        columns,
        returned_rows: 0,
        revision: sceneRevision,
        rows: [],
        total_rows: 0,
      });
      return;
    }

    unhandledRequests.push({ method: request.method, path });
    writeJson(response, { code: "unsupported_fixture_request", message: `MTJ smoke fixture unhandled: ${request.method} ${path}` }, 404);
  });

  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  if (!address || typeof address === "string") {
    throw new Error("MTJ fixture server failed to bind a TCP port.");
  }

  return {
    activatePhysicsGraph: () => {
      physicsGraphEnabled = true;
      sceneRevision += 1;
    },
    forceNextConflict: () => {
      forceNextMutationConflict = true;
    },
    sceneRevision: () => sceneRevision,
    recentSessionErrors: () => sessionErrorState.entries.slice(-12).map(({ source, title, message }) => ({
      source, title, message,
    })),
    baseUrl: `http://127.0.0.1:${address.port}`,
    close: () => {
      server.closeAllConnections?.();
      return new Promise((resolve) => server.close(resolve));
    },
    requests,
    unhandledRequests,
  };
}

let cdp = null;
let sessionId = null;
let activeFixtureServer = null;
const browserErrors = [];

async function evaluate(expression) {
  const source = expression.trim();
  const wrapped = source.startsWith("() =>") || source.startsWith("async () =>")
    ? `(${source})()`
    : expression;
  const result = await cdp.send("Runtime.evaluate", {
    awaitPromise: true,
    expression: wrapped,
    returnByValue: true,
  }, sessionId);
  if (result.exceptionDetails) {
    throw new Error(result.exceptionDetails.text ?? "Runtime.evaluate failed");
  }
  return result.result?.value;
}

async function collectBrowserDiagnostics() {
  if (!cdp || !sessionId) return {};
  try {
    const domDiag = await evaluate(`() => ({
      url: location.href,
      title: document.title,
      bodyText: (document.body?.innerText || "").slice(0, 1500),
      explorerNodes: Array.from(document.querySelectorAll(".fm-explorer [data-node-id]")).map((n) => n.getAttribute("data-node-id")),
      inspectorText: (document.querySelector(".fm-inspector")?.innerText || "").slice(0, 1000),
      moduleErrors: Array.from(document.querySelectorAll(".fm-slot__error, .fm-inspector-contexts [role=alert]"))
        .map((node) => (node.innerText || "").slice(0, 600)),
    })`);
    return {
      ...domDiag,
      browserErrors: [...browserErrors],
      sessionErrors: activeFixtureServer?.recentSessionErrors() ?? [],
      recentRequests: activeFixtureServer?.requests.slice(-20).map((r) => `${r.method} ${r.path}`) ?? [],
      unhandledRequests: activeFixtureServer?.unhandledRequests ?? [],
    };
  } catch (diagErr) {
    return {
      diagnosticError: diagErr instanceof Error ? diagErr.message : String(diagErr),
      browserErrors: [...browserErrors],
      sessionErrors: activeFixtureServer?.recentSessionErrors() ?? [],
      recentRequests: activeFixtureServer?.requests.slice(-20).map((r) => `${r.method} ${r.path}`) ?? [],
      unhandledRequests: activeFixtureServer?.unhandledRequests ?? [],
    };
  }
}

async function waitForCondition(predicate, description = "condition") {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  while (Date.now() <= deadline) {
    try {
      const value = await predicate();
      if (value) return value;
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  const diagnostics = await collectBrowserDiagnostics();
  throw new Error(
    `Browser condition timed out (${description}).${lastError ? ` ${lastError.message}` : ""} diagnostics=${JSON.stringify(diagnostics)}`,
  );
}

async function waitForEvaluate(fnSource, description) {
  return waitForCondition(async () => evaluate(`(${fnSource})()`), description ?? fnSource.slice(0, 120));
}

async function waitForVisible(selector) {
  return waitForEvaluate(`() => {
    const node = document.querySelector(${JSON.stringify(selector)});
    if (!node) return false;
    const style = getComputedStyle(node);
    const rect = node.getBoundingClientRect();
    return style.visibility !== "hidden" && style.display !== "none" && rect.width > 0 && rect.height > 0;
  }`, `waitForVisible(${selector})`);
}

async function waitForText(selector, text) {
  await waitForEvaluate(
    `() => (document.querySelector(${JSON.stringify(selector)})?.textContent || "").includes(${JSON.stringify(text)})`,
    `waitForText(${selector}, ${JSON.stringify(text)})`,
  );
}

async function ensureModelExplorerOpen() {
  await waitForEvaluate(`() => {
    const tab = document.querySelector('.fm-side-rail[data-side="left"] [data-rail-item="model"]');
    return Boolean(tab || document.querySelector('.fm-explorer'));
  }`, "wait for model side rail or explorer");
  await evaluate(`() => {
    const tab = document.querySelector('.fm-side-rail[data-side="left"] [data-rail-item="model"]');
    if (tab && tab.getAttribute("data-active") !== "true") tab.click();
    return true;
  }`);
  await waitForVisible(".fm-explorer");
}

async function clickExplorerRow(selector) {
  const point = await waitForEvaluate(`() => {
    const row = document.querySelector(${JSON.stringify(selector)});
    const label = row?.querySelector(".fm-explorer-tree-row__label");
    if (!label) return null;
    label.scrollIntoView({ block: "nearest", inline: "nearest" });
    const rect = label.getBoundingClientRect();
    const x = rect.left + rect.width / 2;
    const y = rect.top + rect.height / 2;
    return row.contains(document.elementFromPoint(x, y)) ? { x, y } : null;
  }`, `pointer target ${selector}`);
  for (const type of ["mousePressed", "mouseReleased"]) {
    await cdp.send("Input.dispatchMouseEvent", { type, ...point, button: "left", clickCount: 1 }, sessionId);
  }
  await waitForEvaluate(
    `() => document.querySelector(${JSON.stringify(selector)})?.getAttribute("aria-selected") === "true"`,
    `selected Explorer row ${selector}`,
  );
}

async function clickTabByText(text) {
  await waitForEvaluate(
    `() => Array.from(document.querySelectorAll('[role="tab"]')).some((n) => (n.textContent || "").trim() === ${JSON.stringify(text)})`,
    `clickTabByText(${text})`,
  );
  await evaluate(`() => {
    const node = Array.from(document.querySelectorAll('[role="tab"]')).find((n) => (n.textContent || "").trim() === ${JSON.stringify(text)});
    node.click();
    return true;
  }`);
}

async function clickVisibleButton(text) {
  await waitForEvaluate(`() => Array.from(document.querySelectorAll('button')).some((b) => (
    (b.textContent || "").trim() === ${JSON.stringify(text)} ||
    b.getAttribute("title") === ${JSON.stringify(text)} ||
    b.getAttribute("aria-label") === ${JSON.stringify(text)}
  ) && !b.disabled && b.getBoundingClientRect().width > 0)`, `clickVisibleButton(${text})`);
  await evaluate(`() => {
    const b = Array.from(document.querySelectorAll('button')).find((entry) => (
      (entry.textContent || "").trim() === ${JSON.stringify(text)} ||
      entry.getAttribute("title") === ${JSON.stringify(text)} ||
      entry.getAttribute("aria-label") === ${JSON.stringify(text)}
    ) && !entry.disabled && entry.getBoundingClientRect().width > 0);
    b.click();
    return true;
  }`);
}

async function openVisibleMenuButton(text) {
  await waitForEvaluate(`() => Array.from(document.querySelectorAll('button')).some((b) => {
    const norm = (b.textContent || "").replace(/\\s+/g, " ").trim();
    return (norm === ${JSON.stringify(text)} || b.getAttribute("title") === ${JSON.stringify(text)} || b.getAttribute("aria-label") === ${JSON.stringify(text)}) && !b.disabled && b.getBoundingClientRect().width > 0;
  })`, `openVisibleMenuButton(${text})`);
  await evaluate(`() => {
    const button = Array.from(document.querySelectorAll('button')).find((entry) => {
      const norm = (entry.textContent || "").replace(/\\s+/g, " ").trim();
      return (norm === ${JSON.stringify(text)} || entry.getAttribute("title") === ${JSON.stringify(text)} || entry.getAttribute("aria-label") === ${JSON.stringify(text)}) && !entry.disabled && entry.getBoundingClientRect().width > 0;
    });
    button.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, pointerType: "mouse" }));
    button.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 }));
    button.click();
    return true;
  }`);
}

async function clickVisibleMenuItem(text) {
  await waitForEvaluate(
    `() => Array.from(document.querySelectorAll('[role="menuitem"]')).some((node) => (node.textContent || "").trim().includes(${JSON.stringify(text)}) && node.getAttribute("aria-disabled") !== "true")`,
    `clickVisibleMenuItem(${text})`,
  );
  await evaluate(`() => {
    const node = Array.from(document.querySelectorAll('[role="menuitem"]')).find((entry) => (entry.textContent || "").trim().includes(${JSON.stringify(text)}) && entry.getAttribute("aria-disabled") !== "true");
    node.click();
    return true;
  }`);
}

const FIND_INSPECTOR_CONTROL_FN = `function findInspectorControl(label) {
  const inspector = document.querySelector(".fm-inspector");
  if (!inspector) return null;
  const byAria = inspector.querySelector('[aria-label=' + JSON.stringify(label) + ']');
  if (byAria) return byAria;
  for (const labelEl of inspector.querySelectorAll("label")) {
    if ((labelEl.textContent || "").trim() === label) {
      if (labelEl.htmlFor) {
        const linked = document.getElementById(labelEl.htmlFor);
        if (linked) return linked;
      }
      const nested = labelEl.querySelector("input, textarea, select");
      if (nested) return nested;
    }
  }
  return null;
}`;

async function waitForControl(label) {
  await waitForEvaluate(`() => {
    ${FIND_INSPECTOR_CONTROL_FN}
    const node = findInspectorControl(${JSON.stringify(label)});
    if (!node) return false;
    const rect = node.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  }`, `waitForControl(${label})`);
}

async function setControl(label, value) {
  await waitForControl(label);
  await evaluate(`() => {
    ${FIND_INSPECTOR_CONTROL_FN}
    const control = findInspectorControl(${JSON.stringify(label)});
    const prototype = control instanceof HTMLTextAreaElement
      ? HTMLTextAreaElement.prototype
      : control instanceof HTMLSelectElement
        ? HTMLSelectElement.prototype
        : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(prototype, "value").set.call(control, ${JSON.stringify(value)});
    control.dispatchEvent(new Event("input", { bubbles: true }));
    control.dispatchEvent(new Event("change", { bubbles: true }));
    return true;
  }`);
}

const BUTTON_LABEL_WITHOUT_KBD_FN = `function buttonLabelWithoutKbd(button) {
  return Array.from(button.childNodes)
    .filter((node) => !(node instanceof HTMLElement && node.tagName === "KBD"))
    .map((node) => node.textContent || "")
    .join("")
    .replace(/\\s+/g, " ")
    .trim();
}`;

async function clickEnabledInspectorButton(text) {
  await waitForEvaluate(`() => {
    ${BUTTON_LABEL_WITHOUT_KBD_FN}
    return Array.from(document.querySelectorAll('.fm-inspector button')).some((b) => {
      const label = buttonLabelWithoutKbd(b);
      return (label === ${JSON.stringify(text)} || label.startsWith(${JSON.stringify(text)} + " ")) && !b.disabled && b.getBoundingClientRect().width > 0;
    });
  }`, `clickEnabledInspectorButton(${text})`);
  await evaluate(`() => {
    ${BUTTON_LABEL_WITHOUT_KBD_FN}
    const b = Array.from(document.querySelectorAll('.fm-inspector button')).find((entry) => {
      const label = buttonLabelWithoutKbd(entry);
      return (label === ${JSON.stringify(text)} || label.startsWith(${JSON.stringify(text)} + " ")) && !entry.disabled && entry.getBoundingClientRect().width > 0;
    });
    b.click();
    return true;
  }`);
}

function findChromiumExecutable() {
  const explicit = process.env.CHROME_BIN
    ?? process.env.CHROMIUM_BIN
    ?? process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
  if (explicit) return explicit;
  const candidates = [
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/usr/bin/google-chrome",
    "/usr/bin/google-chrome-stable",
    "/mnt/c/Program Files/Google/Chrome/Application/chrome.exe",
  ];
  return candidates.find((candidate) => {
    try {
      accessSync(candidate, constants.R_OK);
      return true;
    } catch {
      return false;
    }
  }) ?? candidates[0];
}

async function startChromiumForSmoke() {
  return startChromium({
    createProfile: () => mkdtempSync(join(tmpdir(), "fullmag-mtj-smoke-")),
    findExecutable: findChromiumExecutable,
    removeProfile: removeProfileDirectory,
    spawnBrowser: (executable, userDataDir) => {
      const isWindowsExe = executable.toLowerCase().endsWith(".exe");
      const profileDir = isWindowsExe
        ? execFileSync("wslpath", ["-w", userDataDir], { encoding: "utf8" }).trim()
        : userDataDir;
      const args = [
        "--headless=new",
        "--disable-dev-shm-usage",
        "--enable-unsafe-swiftshader",
        "--ignore-gpu-blocklist",
        ...(isWindowsExe ? [] : ["--no-sandbox"]),
        "--remote-debugging-port=0",
        "--remote-allow-origins=*",
        "--use-angle=swiftshader-webgl",
        "--use-gl=angle",
        `--user-data-dir=${profileDir}`,
        "about:blank",
      ];
      return spawn(executable, args, { stdio: ["ignore", "ignore", "pipe"] });
    },
    stopChromium: async (child) => {
      if (child.exitCode === null && child.signalCode === null) child.kill("SIGTERM");
    },
    waitForDevTools: async (child) => new Promise((resolve, reject) => {
      const timeout = setTimeout(() => reject(new Error("Timed out waiting for Chromium DevTools endpoint.")), timeoutMs);
      child.once("exit", (code, signal) => {
        clearTimeout(timeout);
        reject(new Error(`Chromium exited before DevTools ready: code=${code} signal=${signal}`));
      });
      child.stderr.on("data", (chunk) => {
        const match = String(chunk).match(/DevTools listening on (ws:\/\/\S+)/);
        if (match) {
          clearTimeout(timeout);
          resolve(match[1]);
        }
      });
    }),
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await runTransportAuthoringSmoke({
    connectCdp: (wsUrl) => connectCdpSocket({ createWebSocket: (u) => new WebSocket(u), timeoutMs: 10_000, url: wsUrl }),
    removeProfile: removeProfileDirectory,
    run: async ({ cdp: acquiredCdp, fixtureServer }) => {
      cdp = acquiredCdp;
      activeFixtureServer = fixtureServer;
      const target = await cdp.send("Target.createTarget", { url: "about:blank" });
      const attached = await cdp.send("Target.attachToTarget", { flatten: true, targetId: target.targetId });
      sessionId = attached.sessionId;
      cdp.on("Runtime.exceptionThrown", (event) => {
        browserErrors.push(event.exceptionDetails?.exception?.description ?? event.exceptionDetails?.text ?? "Runtime exception");
      });
      cdp.on("Log.entryAdded", (event) => {
        const err = browserLogError(event.entry);
        if (err !== null) browserErrors.push(err);
      });
      await cdp.send("Runtime.enable", {}, sessionId);
      await cdp.send("Log.enable", {}, sessionId);
      await cdp.send("Page.enable", {}, sessionId);
      await cdp.send("Emulation.setDeviceMetricsOverride", {
        deviceScaleFactor: 1,
        height: 900,
        mobile: false,
        width: 1440,
      }, sessionId);
      await cdp.send(
        "Page.addScriptToEvaluateOnNewDocument",
        {
          source: `window.__FULLMAG_CONFIG__ = { ...(window.__FULLMAG_CONFIG__ || {}), allowMissingSessionSmoke: true, controlRoomApiBase: ${JSON.stringify(fixtureServer.baseUrl)}, disableRealtime: true };`,
        },
        sessionId,
      );
      await cdp.send("Page.navigate", { url: workspaceUrl }, sessionId);
      await ensureModelExplorerOpen();
      await clickVisibleButton("Expand All");

      // Empty graph must expose zero ghost MTJ nodes.
      const emptyMtjLeaks = await evaluate(`() => Array.from(document.querySelectorAll('.fm-explorer [data-node-id]'))
        .map((n) => n.getAttribute("data-node-id"))
        .filter((id) => id && (id.includes("tunnel") || id.includes("exchange_bias") || id.includes("external_circuit")))`);
      if (emptyMtjLeaks.length > 0) {
        throw new Error(`Empty physics graph exposed ghost MTJ nodes: ${JSON.stringify(emptyMtjLeaks)}`);
      }

      // Activate MTJ physics graph and verify Explorer hierarchy & unsupported lock.
      fixtureServer.activatePhysicsGraph();
      await cdp.send("Page.reload", { ignoreCache: true }, sessionId);
      await ensureModelExplorerOpen();
      await waitForVisible('[data-node-id="model:physics:global"]');
      await waitForVisible('[data-node-id="model:physics:cross-object"]');
      await clickVisibleButton("Expand All");
      await waitForVisible('[data-node-id="model:physics:cross-object:module:known-tunnel"]');
      await waitForVisible('[data-node-id="model:physics:cross-object:module:future-tunnel"]');
      await waitForVisible('[data-node-id="model:object:free_layer:physics:module:known-pma"]');
      await waitForVisible('[data-node-id="model:physics:global:module:known-circuit"]');

      // unsupported variant must be read-only.
      await clickExplorerRow('[data-node-id="model:physics:cross-object:module:future-tunnel"]');
      await waitForVisible('.fm-inspector [data-slot="opaque-readonly-payload"]');
      const unsupportedButtons = await evaluate(`() => Array.from(document.querySelectorAll('.fm-inspector button'))
        .map((b) => (b.textContent || "").replace(/\\s+/g, " ").trim())
        .filter((t) => t.startsWith("Apply") || t.startsWith("Create"))`);
      if (unsupportedButtons.length > 0) {
        throw new Error(`Unsupported MTJ record exposed mutating buttons: ${JSON.stringify(unsupportedButtons)}`);
      }

      // Inspect known tunnel barrier and verify clone-only validation does not mutate sceneRevision.
      await clickExplorerRow('[data-node-id="model:physics:cross-object:module:known-tunnel"]');
      await waitForText(".fm-inspector", "known-tunnel");
      await waitForText(".fm-inspector", "Capability: semantic_only (unvalidated)");
      const revBeforeValidate = fixtureServer.sceneRevision();
      await setControl("RA_P (Ohm m^2)", "1.5e-11");
      await waitForCondition(
        async () =>
          fixtureServer.requests.some(
            (r) =>
              r.method === "POST" &&
              r.path === "/v2/sessions/current/model/mtj-validation" &&
              r.body?.candidate?.resource?.ra_p === 1.5e-11,
          ),
        "clone-only mtj-validation request after editing RA_P to 1.5e-11",
      );
      if (fixtureServer.sceneRevision() !== revBeforeValidate) {
        throw new Error("Clone-only MTJ validation incremented sceneRevision.");
      }

      await clickEnabledInspectorButton("Revert");

      // Open Ribbon -> Physics -> Add Physics -> verify all 4 MTJ items & create new barrier.
      await clickTabByText("Physics");
      await openVisibleMenuButton("Add Physics");
      const menuLabels = await evaluate(`() => Array.from(document.querySelectorAll('[role="menuitem"]')).map((n) => (n.textContent || "").trim())`);
      for (const expected of ["Tunnel Barrier", "Exchange Bias", "Interfacial Anisotropy", "External Circuit"]) {
        if (!menuLabels.some((label) => label.includes(expected))) {
          throw new Error(`Missing MTJ menu item ${expected} in Add Physics menu: ${JSON.stringify(menuLabels)}`);
        }
      }
      await clickVisibleMenuItem("Tunnel Barrier");
      await waitForControl("Tunnel barrier ID");
      await setControl("Tunnel barrier ID", "added-tb");
      await clickEnabledInspectorButton("Create");
      await waitForCondition(
        async () => fixtureServer.requests.some((r) => r.method === "POST"
          && r.path === "/v2/sessions/current/model/tunnel-barriers"
          && r.body?.resource?.id === "added-tb"
          && r.body.resource.formula_version === "tunnel_barrier_bdr_torkance.fullmag.v1"),
        "POST the new tunnel barrier with its solver formula version",
      );
      await waitForEvaluate(`() => {
        ${FIND_INSPECTOR_CONTROL_FN}
        const id = findInspectorControl("Tunnel barrier ID");
        const row = document.querySelector('[data-node-id="model:physics:cross-object:module:added-tb"]');
        return id?.value === "added-tb" && id.disabled && row?.getAttribute("aria-selected") === "true";
      }`, "saved barrier selected in the Explorer with an immutable Inspector ID");

      // Verify HTTP 409 conflict surfacing on stale replace.
      await clickExplorerRow('[data-node-id="model:physics:cross-object:module:known-tunnel"]');
      await waitForText(".fm-inspector", "known-tunnel");
      await waitForText(".fm-inspector", "Capability: semantic_only (unvalidated)");
      await waitForEvaluate(`() => {
        ${FIND_INSPECTOR_CONTROL_FN}
        return findInspectorControl("RA_P (Ohm m^2)")?.value === "1.2e-11";
      }`, "wait for known-tunnel RA_P baseline (1.2e-11)");
      fixtureServer.forceNextConflict();
      await setControl("RA_P (Ohm m^2)", "1.8e-11");
      await clickEnabledInspectorButton("Apply");
      await waitForText(".fm-inspector", "Revision conflict detected (HTTP 409)");
      for (let i = browserErrors.length - 1; i >= 0; i -= 1) {
        if (browserErrors[i].includes("409")) browserErrors.splice(i, 1);
      }

      // Verify WebGL 3D <canvas> is visible, not lost, and has non-zero drawing buffer.
      const readCanvas = `() => {
        const canvases = Array.from(document.querySelectorAll("canvas"));
        for (const c of canvases) {
          const rect = c.getBoundingClientRect();
          if (rect.width <= 0 || rect.height <= 0) continue;
          const gl = c.getContext("webgl2") || c.getContext("webgl");
          if (!gl) continue;
          return {
            clientWidth: rect.width,
            clientHeight: rect.height,
            drawingBufferWidth: gl.drawingBufferWidth,
            drawingBufferHeight: gl.drawingBufferHeight,
            isContextLost: gl.isContextLost(),
          };
        }
        return null;
      }`;
      const canvasMetrics = [];
      for (const [width, theme] of [[900, "light"], [1440, "dark"]]) {
        await cdp.send("Emulation.setDeviceMetricsOverride", {
          deviceScaleFactor: 1,
          height: 900,
          mobile: false,
          width,
        }, sessionId);
        await evaluate(`() => {
          if (document.documentElement.dataset.theme !== ${JSON.stringify(theme)}) {
            window.dispatchEvent(new Event("fullmag:theme-toggle"));
          }
        }`);
        await waitForEvaluate(`() => {
          const inspector = document.querySelector(".fm-inspector");
          return document.documentElement.dataset.theme === ${JSON.stringify(theme)}
            && inspector?.getBoundingClientRect().width > 0;
        }`, `${width}px Inspector in ${theme} theme`);
        const canvas = await waitForEvaluate(readCanvas, `WebGL canvas at ${width}px in ${theme} theme`);
        if (canvas.isContextLost || canvas.drawingBufferWidth <= 0 || canvas.drawingBufferHeight <= 0) {
          throw new Error(`Invalid WebGL canvas at ${width}px in ${theme} theme: ${JSON.stringify(canvas)}`);
        }
        canvasMetrics.push({ width, theme, ...canvas });
        const overflow = await evaluate(`() => {
          const inspector = document.querySelector(".fm-inspector");
          return inspector ? { cw: inspector.clientWidth, sw: inspector.scrollWidth } : { cw: 0, sw: 0 };
        }`);
        if (overflow.sw > overflow.cw + 2) {
          throw new Error(`Inspector horizontal overflow at ${width}px: ${JSON.stringify(overflow)}`);
        }
      }

      const failure = mtjAuthoringSmokeFailure(browserErrors, fixtureServer.unhandledRequests);
      if (failure !== null) throw new Error(failure);
      console.log(`MTJ authoring UI smoke passed at ${workspaceUrl}; lane=${fixtureLane}; canvas=${JSON.stringify(canvasMetrics)}.`);
    },
    startChromium: startChromiumForSmoke,
    startFixtureServer: startMtjFixtureServer,
    stopChromium: async (child) => {
      if (child.exitCode === null && child.signalCode === null) child.kill("SIGTERM");
    },
  });
}
