import { describe, expect, it, vi } from "vitest";

import {
  ControlRoomApi,
  ControlRoomApiError,
  isGuardedModelMutationPath,
  isModelMutationCancelledError,
  isScriptDiskConflictError,
  isScriptPathReadOnlyError,
  isScriptRestoreHistoryExpiredError,
  isScriptSceneUnpatchedConflictError,
  ModelMutationCancelledError,
} from "./ControlRoomApi";
import { API_INSTANCE_HEADER } from "./apiInstancePin";
import { resetBridgedDesktopOriginForTests } from "./apiRuntimeTarget";
import {
  MESHING_OBJECT_POLICY_PATH,
  MODEL_FROZEN_SPINS_PREVIEW_ACTIVATE_PATH,
  MODEL_FROZEN_SPINS_PREVIEWS_PATH,
  MODEL_READY_ANTENNA_TERMS_PATH,
  MODEL_SCRIPT_ANALYZE_PATH,
  MODEL_SCRIPT_APPLY_PATH,
  MODEL_SCRIPT_BIND_PATH,
  MODEL_SCRIPT_PATCH_PATH,
  MODEL_SCRIPT_PATH,
  MODEL_SCRIPT_RESTORE_PATH,
  MODEL_SCRIPT_SAVE_PATH,
  MODEL_STUDY_PATH,
  MODEL_TRANSACTIONS_PATH,
  MODEL_TRANSPORT_VALIDATION_PATH,
  PLATFORM_DSL_SCHEMA_PATH,
  SCRIPT_AUTHORING_PIN_HEADER,
  SIMULATION_COMMANDS_PATH,
} from "./apiPaths";

const BASE_HEADERS: Record<string, string> = {
  "content-type": "application/json",
  "x-api-contract-version": "1.0.0",
};

function jsonResponse(
  body: unknown,
  status = 200,
  extraHeaders: Record<string, string> = {},
): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { ...BASE_HEADERS, ...extraHeaders },
  });
}

describe("ControlRoomApi script authoring endpoints & No-Divergence Fence", () => {
  it("allows script apply to return the Python helper diagnostic after 30 seconds", async () => {
    const fetchImpl = vi.fn(async () => jsonResponse({ script_revision: 4 }));
    const api = new ControlRoomApi({ baseUrl: "http://127.0.0.1:8081", fetchImpl });
    const request = {
      source: "import fullmag as fm",
      base_scene_revision: 5,
      expected_script_revision: 3,
      consent: {
        executed_by_user: true,
        script_sha256: "b".repeat(64),
        script_binding_id: "bind-1",
        binding_revision: 2,
      },
    } as const;
    const timeout = vi.spyOn(AbortSignal, "timeout");
    try {
      await api.model.applyScript(request);
      expect(timeout).toHaveBeenCalledWith(45_000);
      timeout.mockClear();
      await api.model.applyScript(request, { timeoutMs: 1_234 });
      expect(timeout).toHaveBeenCalledWith(1_234);
      expect(fetchImpl).toHaveBeenCalledTimes(2);
    } finally {
      timeout.mockRestore();
    }
  });

  it("caches platform.dslSchema() by ETag and handles 304 Not Modified cleanly", async () => {
    const schemaBody = {
      schema_version: "dsl_schema.v1",
      schema_sha256: "abc123",
      commands: {},
      attributes: {},
      enums: {},
      param_groups: {},
      quantities: [],
    };
    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(
        jsonResponse(schemaBody, 200, { etag: '"dsl-v1-etag"' }),
      )
      .mockResolvedValueOnce(
        new Response(null, {
          status: 304,
          headers: {
            "x-api-contract-version": "1.0.0",
            etag: '"dsl-v1-etag"',
          },
        }),
      );

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8081",
      fetchImpl: fetchMock,
    });

    const first = await api.platform.dslSchema();
    expect(first.schema_version).toBe("dsl_schema.v1");
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(String(fetchMock.mock.calls[0]?.[0])).toContain(PLATFORM_DSL_SCHEMA_PATH);

    const second = await api.platform.dslSchema();
    expect(second).toEqual(schemaBody);
    expect(fetchMock).toHaveBeenCalledTimes(2);
    const secondHeaders = new Headers(fetchMock.mock.calls[1]?.[1]?.headers);
    expect(secondHeaders.get("if-none-match")).toBe('"dsl-v1-etag"');
  });

  it("wires getScript, analyzeScript, patchScript, applyScript (with scope + authoring pin + api instance), saveScript, and restoreScript", async () => {
    const instanceId = "11111111-2222-3333-4444-555555555555";
    const instanceHeader = { [API_INSTANCE_HEADER]: instanceId };
    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(
        jsonResponse(
          {
            script_path: "/state/sessions/s1/sim.py",
            source: "import fullmag as fm\n",
            bytes: 21,
            origin: "user_file",
            canonical: false,
            script_revision: 3,
            scene_revision: 5,
            script_binding_id: "bind-1",
            binding_revision: 2,
            source_sha256: "a".repeat(64),
            disk_sha256: "a".repeat(64),
            disk_write_policy: "explicit_save_only",
            unsaved_to_disk: false,
            disk_drift: false,
            unpatched_scene_drift: false,
            bindings: [],
          },
          200,
          instanceHeader,
        ),
      )
      .mockResolvedValueOnce(
        jsonResponse(
          {
            analysis: {
              surface: "study_builder",
              style: {
                line_ending: "lf",
                quote_style: "double",
                indent_width: 4,
                uses_tabs: false,
                trailing_comma: false,
                fm_alias: "fm",
                study_var: "study",
                has_bom: false,
              },
              cells: [],
              constants: [],
              commands: [],
              diagnostics: [],
              bindings: [],
              cursor_context: {
                kind: "document",
                cursor_byte: 0,
                position: { line: 1, column: 1 },
                span: { start: 0, end: 21 },
              },
              has_syntax_errors: false,
              line_count: 1,
            },
            script_revision: 3,
            scene_revision: 5,
            source_sha256: "a".repeat(64),
            matches_applied: true,
          },
          200,
          instanceHeader,
        ),
      )
      .mockResolvedValueOnce(
        jsonResponse(
          {
            result: {
              applied_ops: 1,
              edits: [],
              rebase_safe: true,
              unpatchable: [],
            },
            derived_ops: [],
            source_sha256: "a".repeat(64),
            script_revision: 3,
          },
          200,
          instanceHeader,
        ),
      )
      .mockResolvedValueOnce(
        jsonResponse(
          {
            scene_revision: 6,
            script_revision: 4,
            script_binding_id: "bind-1",
            binding_revision: 2,
            source_sha256: "b".repeat(64),
            disk_sha256: "a".repeat(64),
            unsaved_to_disk: true,
            disk_drift: false,
            unpatched_scene_drift: false,
            bindings: [],
            dependency_fingerprints: {},
          },
          200,
          instanceHeader,
        ),
      )
      .mockResolvedValueOnce(
        jsonResponse(
          {
            saved_path: "/state/sessions/s1/sim.py",
            target: "session_script",
            bytes_written: 24,
            disk_sha256: "b".repeat(64),
            script_revision: 5,
            unsaved_to_disk: false,
            disk_drift: false,
            preserved_line_ending: "lf",
          },
          200,
          instanceHeader,
        ),
      )
      .mockResolvedValueOnce(
        jsonResponse(
          {
            scene_revision: 7,
            script_revision: 6,
            script_binding_id: "bind-1",
            binding_revision: 2,
            source_sha256: "a".repeat(64),
            disk_sha256: "b".repeat(64),
            unsaved_to_disk: true,
            disk_drift: false,
            bindings: [],
          },
          200,
          instanceHeader,
        ),
      )
      .mockResolvedValueOnce(
        jsonResponse(
          {
            script_binding_id: "bind-2",
            binding_revision: 3,
            script_revision: 7,
            disk_sha256: "c".repeat(64),
            disk_write_policy: "explicit_save_only",
          },
          200,
          instanceHeader,
        ),
      );

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8081",
      expectedApiInstance: instanceId,
      fetchImpl: fetchMock,
    });

    const script = await api.model.getScript({ sessionScopeKey: "scope-1" });
    expect(script.script_revision).toBe(3);
    expect(script.disk_write_policy).toBe("explicit_save_only");
    expect(String(fetchMock.mock.calls[0]?.[0])).toContain(MODEL_SCRIPT_PATH);

    const analyzed = await api.model.analyzeScript(
      { source: script.source, cursor_byte: 0 },
      { sessionScopeKey: "scope-1" },
    );
    expect(analyzed.matches_applied).toBe(true);
    expect(String(fetchMock.mock.calls[1]?.[0])).toContain(MODEL_SCRIPT_ANALYZE_PATH);

    const patched = await api.model.patchScript(
      { mode: "rebase_check", source: script.source, edited_ranges: [] },
      { sessionScopeKey: "scope-1" },
    );
    expect(patched.result.rebase_safe).toBe(true);
    expect(String(fetchMock.mock.calls[2]?.[0])).toContain(MODEL_SCRIPT_PATCH_PATH);

    const applied = await api.model.applyScript(
      {
        source: "import fullmag as fm\n# edit\n",
        base_scene_revision: 5,
        expected_script_revision: 3,
        consent: {
          executed_by_user: true,
          script_sha256: "b".repeat(64),
          script_binding_id: "bind-1",
          binding_revision: 2,
        },
      },
      { sessionScopeKey: "scope-1", authoringPin: "tauri-pin-token" },
    );
    expect(applied.script_revision).toBe(4);
    expect(String(fetchMock.mock.calls[3]?.[0])).toContain(MODEL_SCRIPT_APPLY_PATH);
    const applyHeaders = new Headers(fetchMock.mock.calls[3]?.[1]?.headers);
    expect(applyHeaders.get("x-fullmag-session-scope")).toBe("scope-1");
    expect(applyHeaders.get(SCRIPT_AUTHORING_PIN_HEADER)).toBe("tauri-pin-token");
    expect(applyHeaders.get(API_INSTANCE_HEADER)).toBe(instanceId);

    const saved = await api.model.saveScript(
      {
        source: "import fullmag as fm\n# edit\n",
        target: "session_script",
        expected_disk_sha256: "a".repeat(64),
      },
      { sessionScopeKey: "scope-1" },
    );
    expect(saved.disk_sha256).toBe("b".repeat(64));
    expect(String(fetchMock.mock.calls[4]?.[0])).toContain(MODEL_SCRIPT_SAVE_PATH);

    const restored = await api.model.restoreScript(
      {
        expected_scene_revision: 6,
        expected_script_revision: 5,
        applied_source: "import fullmag as fm\n",
        applied_source_sha256: "a".repeat(64),
      },
      { sessionScopeKey: "scope-1", authoringPin: "tauri-pin-token" },
    );
    expect(restored.scene_revision).toBe(7);
    expect(String(fetchMock.mock.calls[5]?.[0])).toContain(MODEL_SCRIPT_RESTORE_PATH);

    const bound = await api.model.bindScript(
      { workspace_item_id: "42" },
      {
        sessionScopeKey: "scope-1",
        authoringPin: "tauri-pin-token",
        operatorCapability: "op-cap-token",
      },
    );
    expect(bound.script_binding_id).toBe("bind-2");
    expect(bound.binding_revision).toBe(3);
    expect(bound.disk_write_policy).toBe("explicit_save_only");
    expect(String(fetchMock.mock.calls[6]?.[0])).toContain(MODEL_SCRIPT_BIND_PATH);
    const bindHeaders = new Headers(fetchMock.mock.calls[6]?.[1]?.headers);
    expect(bindHeaders.get("x-fullmag-session-scope")).toBe("scope-1");
    expect(bindHeaders.get(SCRIPT_AUTHORING_PIN_HEADER)).toBe("tauri-pin-token");
    expect(bindHeaders.get("authorization")).toBe("Bearer op-cap-token");
    expect(bindHeaders.get(API_INSTANCE_HEADER)).toBe(instanceId);
  });

  it("preserves structured 409 script_disk_conflict, 403 script_path_read_only_in_container, and 409 script_scene_unpatched_conflict payloads", async () => {
    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(
        jsonResponse(
          {
            code: "script_disk_conflict",
            error: "script_disk_conflict",
            message: "File modified on disk",
            actual_disk_sha256: "f".repeat(64),
            disk_source: "# external disk edit\n",
          },
          409,
        ),
      )
      .mockResolvedValueOnce(
        jsonResponse(
          {
            code: "script_path_read_only_in_container",
            message: "Target is mounted read-only",
          },
          403,
        ),
      )
      .mockResolvedValueOnce(
        jsonResponse(
          {
            code: "script_scene_unpatched_conflict",
            message: "Unpatched Option-A drift blocks compute",
          },
          409,
        ),
      )
      .mockResolvedValueOnce(
        jsonResponse(
          {
            code: "script_restore_history_expired",
            message: "Verified paired restore snapshot expired",
          },
          409,
        ),
      );

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8081",
      fetchImpl: fetchMock,
    });

    await expect(
      api.model.saveScript({
        source: "# buffer\n",
        target: "session_script",
        expected_disk_sha256: "a".repeat(64),
      }),
    ).rejects.toSatisfy((error: unknown) => {
      expect(isScriptDiskConflictError(error)).toBe(true);
      if (isScriptDiskConflictError(error)) {
        expect(error.details.actual_disk_sha256).toBe("f".repeat(64));
        expect(error.details.disk_source).toBe("# external disk edit\n");
      }
      return true;
    });

    await expect(
      api.model.saveScript({
        source: "# buffer\n",
        target: "session_script",
      }),
    ).rejects.toSatisfy((error: unknown) => {
      expect(error).toBeInstanceOf(ControlRoomApiError);
      expect(isScriptPathReadOnlyError(error)).toBe(true);
      return true;
    });

    await expect(
      api.commands.submit({
        kind: "relax",
        allow_canonical_scene_fallback: false,
      }),
    ).rejects.toSatisfy((error: unknown) => {
      expect(error).toBeInstanceOf(ControlRoomApiError);
      expect(isScriptSceneUnpatchedConflictError(error)).toBe(true);
      return true;
    });
    const cmdCall = fetchMock.mock.calls[2];
    expect(String(cmdCall?.[0])).toContain(SIMULATION_COMMANDS_PATH);

    await expect(
      api.model.restoreScript({
        expected_scene_revision: 6,
        expected_script_revision: 5,
        applied_source: "import fullmag as fm\n",
        applied_source_sha256: "a".repeat(64),
      }),
    ).rejects.toSatisfy((error: unknown) => {
      expect(error).toBeInstanceOf(ControlRoomApiError);
      expect(isScriptRestoreHistoryExpiredError(error)).toBe(true);
      return true;
    });
  });

  it("intercepts mutating /model/* and /meshing/* calls via registerBeforeModelMutationGuard while NEVER intercepting /model/script/*", async () => {
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValue(
      jsonResponse({
        result: { applied_ops: 0, edits: [], rebase_safe: true },
        derived_ops: [],
        source_sha256: "a".repeat(64),
        script_revision: 1,
      }),
    );

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8081",
      fetchImpl: fetchMock,
    });

    const intercepted: string[] = [];
    const unregister = api.registerBeforeModelMutationGuard((ctx) => {
      intercepted.push(`${ctx.method} ${ctx.path}`);
      return "abort";
    });

    // Guard path helper sanity (mutating routes guarded; /model/script/* & read-only validation/preview POSTs excluded)
    expect(isGuardedModelMutationPath(MODEL_STUDY_PATH)).toBe(true);
    expect(isGuardedModelMutationPath(MODEL_TRANSACTIONS_PATH)).toBe(true);
    expect(isGuardedModelMutationPath(MESHING_OBJECT_POLICY_PATH)).toBe(true);
    expect(isGuardedModelMutationPath(MODEL_FROZEN_SPINS_PREVIEW_ACTIVATE_PATH)).toBe(true);
    expect(isGuardedModelMutationPath(MODEL_SCRIPT_PATH)).toBe(false);
    expect(isGuardedModelMutationPath(MODEL_SCRIPT_ANALYZE_PATH)).toBe(false);
    expect(isGuardedModelMutationPath(MODEL_SCRIPT_BIND_PATH)).toBe(false);
    expect(isGuardedModelMutationPath(MODEL_SCRIPT_PATCH_PATH)).toBe(false);
    expect(isGuardedModelMutationPath(MODEL_SCRIPT_APPLY_PATH)).toBe(false);
    expect(isGuardedModelMutationPath(MODEL_SCRIPT_SAVE_PATH)).toBe(false);
    expect(isGuardedModelMutationPath(MODEL_SCRIPT_RESTORE_PATH)).toBe(false);
    expect(isGuardedModelMutationPath(MODEL_TRANSPORT_VALIDATION_PATH)).toBe(false);
    expect(isGuardedModelMutationPath(MODEL_READY_ANTENNA_TERMS_PATH)).toBe(false);
    expect(isGuardedModelMutationPath(MODEL_FROZEN_SPINS_PREVIEWS_PATH)).toBe(false);

    // 1. /model/* PATCH is aborted with ModelMutationCancelledError and zero fetch calls
    await expect(api.model.patchStudy({} as never)).rejects.toSatisfy((error: unknown) => {
      expect(error).toBeInstanceOf(ModelMutationCancelledError);
      expect(isModelMutationCancelledError(error)).toBe(true);
      return true;
    });

    // 2. /model/* POST (commitTransaction) is aborted
    await expect(
      api.model.commitTransaction({ kind: "delete_object", object_id: "m1" } as never),
    ).rejects.toBeInstanceOf(ModelMutationCancelledError);

    // 3. /meshing/* PUT is aborted
    await expect(
      api.meshing.replaceObjectPolicy("m1", {} as never),
    ).rejects.toBeInstanceOf(ModelMutationCancelledError);

    expect(fetchMock).not.toHaveBeenCalled();
    expect(intercepted).toEqual([
      `PATCH ${MODEL_STUDY_PATH}`,
      `POST ${MODEL_TRANSACTIONS_PATH}`,
      `PUT ${MESHING_OBJECT_POLICY_PATH}`,
    ]);

    // 4. /model/script/* (incl. /bind and /patch commit: true) AND non-mutating validation/preview POSTs bypass the fence cleanly!
    const commitPatchRes = await api.model.patchScript({
      mode: "preview",
      commit: true,
      source: "x = 1\n",
      base_scene_revision: 1,
      target_scene_revision: 2,
    });
    expect(commitPatchRes.result.rebase_safe).toBe(true);
    fetchMock.mockResolvedValueOnce(
      jsonResponse({
        script_binding_id: "bind-3",
        binding_revision: 2,
        script_revision: 2,
        disk_sha256: "e".repeat(64),
        disk_write_policy: "explicit_save_only",
      }),
    );
    await api.model.bindScript({ workspace_item_id: "7" });
    fetchMock.mockResolvedValueOnce(jsonResponse({ valid: true, issues: [] }));
    await api.model.validateTransport({} as never);
    fetchMock.mockResolvedValueOnce(jsonResponse({ terms: [] }));
    await api.model.readyAntennaTerms({} as never);
    fetchMock.mockResolvedValueOnce(jsonResponse({ preview_id: "prev-1" }));
    await api.model.frozenSpins.createPreview({} as never);
    expect(fetchMock).toHaveBeenCalledTimes(5);
    expect(intercepted).toHaveLength(3);

    unregister();

    // 5. After unregistering, /model/* mutation proceeds normally
    fetchMock.mockResolvedValueOnce(jsonResponse({ revision: 2 }));
    await api.model.patchStudy({} as never);
    expect(fetchMock).toHaveBeenCalledTimes(6);
  });

  it("attaches local sidecar x-fullmag-authoring-pin only on local client and never leaks it to a remote client", async () => {
    const localPin = "local-sidecar-secret-pin-0123456789abcdef";
    const remoteBearerToken = "remote-backend-bearer-token-999";
    const applyResponseBody = {
      scene_revision: 6,
      script_revision: 4,
      script_binding_id: "bind-1",
      binding_revision: 2,
      source_sha256: "b".repeat(64),
      disk_sha256: "a".repeat(64),
      unsaved_to_disk: true,
      disk_drift: false,
      unpatched_scene_drift: false,
      bindings: [],
      dependency_fingerprints: {},
    };
    const bindResponseBody = {
      script_binding_id: "bind-2",
      binding_revision: 3,
      script_revision: 5,
      disk_sha256: "c".repeat(64),
      disk_write_policy: "explicit_save_only",
    };
    const restoreResponseBody = {
      scene_revision: 7,
      script_revision: 6,
      script_binding_id: "bind-2",
      binding_revision: 3,
      source_sha256: "a".repeat(64),
      disk_sha256: "c".repeat(64),
      unsaved_to_disk: true,
      disk_drift: false,
      bindings: [],
    };
    const applyPayload = {
      source: "import fullmag as fm\n# edit\n",
      base_scene_revision: 5,
      expected_script_revision: 3,
      consent: {
        executed_by_user: true,
        script_sha256: "b".repeat(64),
        script_binding_id: "bind-1",
        binding_revision: 2,
      },
    };

    const localFetch = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(jsonResponse(applyResponseBody));
    const remoteFetch = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(jsonResponse(applyResponseBody))
      .mockResolvedValueOnce(jsonResponse(bindResponseBody))
      .mockResolvedValueOnce(jsonResponse(restoreResponseBody));

    const localApi = new ControlRoomApi({
      allowLocalAuthoringPin: true,
      baseUrl: "http://127.0.0.1:8081",
      fetchImpl: localFetch,
    });
    const remoteApi = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      authToken: remoteBearerToken,
      baseUrl: "https://remote-hpc.example.org/backend",
      expectedApiInstance: null,
      fetchImpl: remoteFetch,
    });
    const implicitRemoteApi = new ControlRoomApi({
      authToken: remoteBearerToken,
      baseUrl: "https://remote-hpc.example.org/backend",
      expectedApiInstance: null,
      fetchImpl: vi.fn<typeof fetch>(),
    });

    expect(localApi.isLocalAuthoringPinAllowed()).toBe(true);
    expect(remoteApi.isLocalAuthoringPinAllowed()).toBe(false);
    expect(implicitRemoteApi.isLocalAuthoringPinAllowed()).toBe(false);

    // Local sidecar client attaches x-fullmag-authoring-pin.
    await localApi.model.applyScript(applyPayload, {
      sessionScopeKey: "scope-local",
      authoringPin: localPin,
    });
    const localHeaders = new Headers(localFetch.mock.calls[0]?.[1]?.headers);
    expect(localHeaders.get(SCRIPT_AUTHORING_PIN_HEADER)).toBe(localPin);

    // Remote client drops x-fullmag-authoring-pin even if passed explicitly as an option,
    // and preserves ONLY its own remote Bearer token.
    await remoteApi.model.applyScript(applyPayload, {
      sessionScopeKey: "scope-remote",
      authoringPin: localPin,
      operatorCapability: localPin,
    });
    const remoteApplyHeaders = new Headers(remoteFetch.mock.calls[0]?.[1]?.headers);
    expect(remoteApplyHeaders.get(SCRIPT_AUTHORING_PIN_HEADER)).toBeNull();
    expect(remoteApplyHeaders.get("authorization")).toBe(`Bearer ${remoteBearerToken}`);

    await remoteApi.model.bindScript(
      { workspace_item_id: "42" },
      { sessionScopeKey: "scope-remote", authoringPin: localPin },
    );
    const remoteBindHeaders = new Headers(remoteFetch.mock.calls[1]?.[1]?.headers);
    expect(remoteBindHeaders.get(SCRIPT_AUTHORING_PIN_HEADER)).toBeNull();
    expect(remoteBindHeaders.get("authorization")).toBe(`Bearer ${remoteBearerToken}`);

    await remoteApi.model.restoreScript(
      {
        expected_scene_revision: 6,
        expected_script_revision: 5,
        applied_source: "import fullmag as fm\n",
        applied_source_sha256: "a".repeat(64),
      },
      { sessionScopeKey: "scope-remote", authoringPin: localPin },
    );
    const remoteRestoreHeaders = new Headers(remoteFetch.mock.calls[2]?.[1]?.headers);
    expect(remoteRestoreHeaders.get(SCRIPT_AUTHORING_PIN_HEADER)).toBeNull();
    expect(remoteRestoreHeaders.get("authorization")).toBe(`Bearer ${remoteBearerToken}`);
  });

  it("keeps the local bridge capability token on Authorization even when operatorCapability is passed, while preserving x-fullmag-authoring-pin", async () => {
    const previousWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
    const bridgeToken = "bridge-cap-script-authoring-secret";
    const bindResponseBody = {
      script_binding_id: "bind-9",
      binding_revision: 4,
      script_revision: 2,
      disk_sha256: "d".repeat(64),
      disk_write_policy: "explicit_save_only",
    };
    const applyResponseBody = {
      scene_revision: 9,
      script_revision: 5,
      script_binding_id: "bind-9",
      binding_revision: 4,
      source_sha256: "b".repeat(64),
      disk_sha256: "d".repeat(64),
      unsaved_to_disk: true,
      disk_drift: false,
      unpatched_scene_drift: false,
      bindings: [],
      dependency_fingerprints: {},
    };
    const applyPayload = {
      source: "import fullmag as fm\n",
      base_scene_revision: 8,
      expected_script_revision: 4,
      consent: {
        executed_by_user: true,
        script_sha256: "b".repeat(64),
        script_binding_id: "bind-9",
        binding_revision: 4,
      },
    };

    try {
      resetBridgedDesktopOriginForTests();
      const bridgedInvoke = vi.fn(async (command: string) =>
        command === "local_window_bridge_capability" ? bridgeToken : null,
      );
      Object.defineProperty(globalThis, "window", {
        configurable: true,
        writable: true,
        value: {
          location: { origin: "http://127.0.0.1:41234", hostname: "127.0.0.1", protocol: "http:" },
          __TAURI__: { core: { invoke: bridgedInvoke } },
        },
      });

      const bridgedFetch = vi
        .fn<typeof fetch>()
        .mockResolvedValueOnce(jsonResponse(bindResponseBody))
        .mockResolvedValueOnce(jsonResponse(applyResponseBody));

      const bridgedApi = new ControlRoomApi({
        allowLocalAuthoringPin: true,
        allowLocalBridgeCapability: true,
        baseUrl: "http://127.0.0.1:41234",
        expectedApiInstance: null,
        fetchImpl: bridgedFetch,
      });

      await bridgedApi.model.bindScript(
        { workspace_item_id: "9" },
        { authoringPin: "pin-explicit", operatorCapability: "op-cap-token" },
      );
      const bindHeaders = new Headers(bridgedFetch.mock.calls[0]?.[1]?.headers);
      expect(bindHeaders.get("authorization")).toBe(`Bearer ${bridgeToken}`);
      expect(bindHeaders.get(SCRIPT_AUTHORING_PIN_HEADER)).toBe("pin-explicit");

      await bridgedApi.model.applyScript(applyPayload, {
        operatorCapability: "op-cap-only",
      });
      const applyHeaders = new Headers(bridgedFetch.mock.calls[1]?.[1]?.headers);
      expect(applyHeaders.get("authorization")).toBe(`Bearer ${bridgeToken}`);
      expect(applyHeaders.get(SCRIPT_AUTHORING_PIN_HEADER)).toBe("op-cap-only");

      // Unbridged local client preserves operatorCapability on Authorization as before.
      resetBridgedDesktopOriginForTests();
      Object.defineProperty(globalThis, "window", {
        configurable: true,
        writable: true,
        value: {
          location: { origin: "http://127.0.0.1:8081", hostname: "127.0.0.1", protocol: "http:" },
          __TAURI__: { core: { invoke: vi.fn(async () => null) } },
        },
      });
      const unbridgedFetch = vi
        .fn<typeof fetch>()
        .mockResolvedValueOnce(jsonResponse(bindResponseBody));
      const unbridgedApi = new ControlRoomApi({
        allowLocalAuthoringPin: true,
        allowLocalBridgeCapability: true,
        baseUrl: "http://127.0.0.1:8081",
        expectedApiInstance: null,
        fetchImpl: unbridgedFetch,
      });
      await unbridgedApi.model.bindScript(
        { workspace_item_id: "9" },
        { operatorCapability: "op-cap-unbridged" },
      );
      const unbridgedHeaders = new Headers(unbridgedFetch.mock.calls[0]?.[1]?.headers);
      expect(unbridgedHeaders.get("authorization")).toBe("Bearer op-cap-unbridged");
      expect(unbridgedHeaders.get(SCRIPT_AUTHORING_PIN_HEADER)).toBe("op-cap-unbridged");
    } finally {
      resetBridgedDesktopOriginForTests();
      if (previousWindow) {
        Object.defineProperty(globalThis, "window", previousWindow);
      } else {
        Reflect.deleteProperty(globalThis, "window");
      }
    }
  });
});
