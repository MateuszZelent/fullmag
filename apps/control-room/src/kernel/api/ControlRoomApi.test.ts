import { describe, expect, expectTypeOf, it, vi } from "vitest";
import { makeQuadraticBuffer } from "./codecs/topologyCodec.testFixtures";

import {
  getBridgedDesktopOrigin,
  resetBridgedDesktopOriginForTests,
} from "./apiRuntimeTarget";

import {
  collectFieldVectorIdentityIssues,
  ControlRoomApi,
  ControlRoomApiError,
  MAX_ANTENNA_INSPECTION_BYTES,
  MAX_TOPOLOGY_BYTES,
  parseTableSeriesIdentityHeader,
  parseFieldVectorResponseMetadata,
  transformFieldMetaForDisplay,
  transformFieldVectorForDisplay,
  withDerivedDriveFluxDensity,
} from "./ControlRoomApi";
import type {
  AuthoringTransactionRequest,
  BinaryResourceResult,
  CurrentTransportMutationRequest,
  FieldAvailabilityQuery,
  FdmSingleGridFieldVectorQuery,
  FdmScopedFieldVectorQuery,
  FieldVectorResponseMetadata,
  LiveStatusResource,
  LivePreparationMaterializationRequest,
  LivePreparationMaterializationResource,
  SimulationPreparationResource,
  StudyStageResult,
  AnalysisResultPageQuery,
  OutputStorageSettings,
  ProjectBatchCasesQuery,
  ProjectBatchCasesResource,
  ProjectBatchListQuery,
  ProjectBatchListResource,
  ProjectBatchCommandRequest,
  ProjectBatchCommandResource,
  ProjectBatchSubmitRequest,
  ProjectBatchSubmitResource,
  PublishExecutionProfileRequest,
} from "./apiTypes";
import {
  ANALYSIS_RESULT_BRANCH_POINTS_PATH,
  ANALYSIS_RESULT_ITEMS_PATH,
  DATA_ANTENNA_FIELD_SOLUTION_PAYLOAD_PATH,
  DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PATH,
  DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PAYLOAD_PATH,
  DATA_ANTENNA_SOURCE_SPECTRUM_PAYLOAD_PATH,
  DATA_ANTENNA_STAGE_OUTPUT_CATALOG_PATH,
  MESH_BUILD_CURRENT_CANCEL_PATH,
  SESSIONS_PATH,
  SIMULATION_PREPARATION_MATERIALIZATION_PATH,
  SIMULATION_PREPARATION_PATH,
  PROJECT_STUDY_RESULT_SCALARS_PATH,
} from "./apiPaths";
import type { DecodedFieldVector } from "./codecs";
import { isRequestDiagnosticFailure, RequestDiagnosticsController } from "./RequestDiagnosticsController";
import { activeLaneCapabilityFixture } from "../resources/activeLaneCapabilityFixture.testSupport";

const contractHeaders = { "x-api-contract-version": "1.0.0" };

describe("derived B_drive display quantity", () => {
  it("adds B_drive to a catalog only when H_drive exists", () => {
    const catalog = withDerivedDriveFluxDensity({
      domain_generation_id: "domain-1",
      revision: 7,
      quantities: [{ available: true, components: 3, domain: "magnetic_only", domain_generation_id: "domain-1", field_revision: 4, kind: "vector", label: "Drive field", location: "node", materialization_wall_time_ns: 0, materialized_at_unix_ms: 0, quantity_id: "H_drive", source_revision: 4, source_step: 0, spatial: true, stale_by_steps: 0, state: "complete", ui_exposed: true, unit: "A/m" }],
    });
    expect(catalog.quantities.at(-1)).toMatchObject({
      label: "Drive flux density",
      quantity_id: "B_drive",
      unit: "T",
    });
  });

  it("converts H_drive metadata and values by mu0 without changing stored data", () => {
    const meta = transformFieldMetaForDisplay("B_drive", {
      components: 3,
      domain_generation_id: "domain-1",
      field_revision: 4,
      kind: "vector",
      label: "Drive field",
      location: "node",
      observation_frame: { observation_frame_id: "frame-4", session_epoch: "epoch-1", domain_generation_id: "domain-1", topology_revision: "topology-1", source_step: 0, source_time_seconds: null },
      materialization_wall_time_ns: 0,
      materialized_at_unix_ms: 0,
      quantity_id: "H_drive",
      source_revision: 4,
      source_step: 0,
      stale_by_steps: 0,
      state: "complete",
      stats: { min: -2, mean: 0, max: 3 },
      unit: "A/m",
    });
    expect(meta.quantity_id).toBe("B_drive");
    expect(meta.unit).toBe("T");
    expect(meta.stats?.max).toBeCloseTo(3 * 4e-7 * Math.PI, 15);

    const sourceValues = new Float64Array([1, -2, 3]);
    const converted = transformFieldVectorForDisplay("B_drive", {
      byteLength: sourceValues.byteLength,
      data: { dtype: "float64", grid: [1, 1, 1], nComp: 3, pointCount: 1, quantityId: "H_drive", valueCount: 3, values: sourceValues },
      etag: "drive-4",
      responseMetadata: { component: "full", domainGenerationId: "domain-1", encoding: "FMVP;version=3", fieldIndexing: "full_domain", fieldRevision: "4", identityIssues: [], meshTopologyHash: "mesh", nComp: 3, nodeIndexCount: 0, pointCount: 1, quantityId: "H_drive", scopeId: null, scopeKind: "magnetic_only", snapshotId: null, valueCount: 3 },
      status: "ready",
    });
    expect(converted.status).toBe("ready");
    if (converted.status !== "ready") throw new Error("expected ready result");
    expect(converted.data.quantityId).toBe("B_drive");
    expect(converted.data.values[1]).toBeCloseTo(-2 * 4e-7 * Math.PI, 15);
    expect(sourceValues[1]).toBe(-2);
    expect(converted.responseMetadata.quantityId).toBe("B_drive");
  });

  it("preserves float32 storage when converting display values", () => {
    const sourceValues = new Float32Array([1, -2, 3]);
    const converted = transformFieldVectorForDisplay("B_drive", {
      byteLength: sourceValues.byteLength,
      data: {
        dtype: "float32",
        grid: [1, 1, 1],
        nComp: 3,
        pointCount: 1,
        quantityId: "H_drive",
        valueCount: 3,
        values: sourceValues,
      },
      etag: "drive-f32",
      responseMetadata: {
        component: "full",
        domainGenerationId: "domain-1",
        encoding: "FMVP;version=3",
        fieldIndexing: "full_domain",
        fieldRevision: "5",
        identityIssues: [],
        meshTopologyHash: "mesh",
        nComp: 3,
        nodeIndexCount: 0,
        pointCount: 1,
        quantityId: "H_drive",
        scopeId: null,
        scopeKind: "magnetic_only",
        snapshotId: null,
        valueCount: 3,
      },
      status: "ready",
    });

    expect(converted.status).toBe("ready");
    if (converted.status !== "ready") throw new Error("expected ready result");
    expect(converted.data.dtype).toBe("float32");
    expect(converted.data.values).toBeInstanceOf(Float32Array);
    expect(converted.data.values).not.toBe(sourceValues);
    expect(converted.data.values[1]).toBeCloseTo(-2 * 4e-7 * Math.PI, 10);
    expect(sourceValues[1]).toBe(-2);
  });

  it("rejects non-finite float32 results from display conversion", () => {
    const values = new Float32Array([Number.POSITIVE_INFINITY, 0, 0]);
    expect(() =>
      transformFieldVectorForDisplay("B_drive", {
        byteLength: values.byteLength,
        data: {
          dtype: "float32",
          grid: [1, 1, 1],
          nComp: 3,
          pointCount: 1,
          quantityId: "H_drive",
          valueCount: 3,
          values,
        },
        etag: "drive-f32-overflow",
        responseMetadata: {
          component: "full",
          domainGenerationId: "domain-1",
          encoding: "FMVP;version=3",
          fieldIndexing: "full_domain",
          fieldRevision: "6",
          identityIssues: [],
          meshTopologyHash: "mesh",
          nComp: 3,
          nodeIndexCount: 0,
          pointCount: 1,
          quantityId: "H_drive",
          scopeId: null,
          scopeKind: "magnetic_only",
          snapshotId: null,
          valueCount: 3,
        },
        status: "ready",
      }),
    ).toThrow("Display conversion produced non-finite float32 values");
  });
});

describe("antenna source-spectrum binary payloads", () => {
  it("loads a port-scoped field basis through the typed binary facade", async () => {
    let observedUrl = "";
    let observedHeaders = new Headers();
    const payload = new Float64Array([1, 2, 3]);
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        observedUrl = String(url);
        observedHeaders = new Headers(init?.headers);
        return binaryResponse(payload.buffer, { headers: { etag: '"field-basis"' } });
      },
    });

    const result = await api.data.antenna.fieldSolutionPayload(
      "solution-1",
      "magnetic_field_per_ampere",
      "port-1",
      { etag: '"previous"', range: "bytes=0-23" },
    );

    expect(result.status).toBe("ready");
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/antenna/field-solutions/solution-1/payloads/magnetic_field_per_ampere?port_mode_id=port-1",
    );
    expect(observedHeaders.get("if-none-match")).toBe('"previous"');
    expect(observedHeaders.get("range")).toBe("bytes=0-23");
    expect(DATA_ANTENNA_FIELD_SOLUTION_PAYLOAD_PATH).toContain("/payloads/{payload_kind}");
    if (result.status === "ready") {
      expect(Array.from(new Float64Array(result.data))).toEqual([1, 2, 3]);
    }
  });

  it("loads a stage output catalog through the typed JSON facade", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return jsonResponse({
          content_digest: "sha256:catalog",
          outputs: [],
          port_mode_id: "port-a",
          resource_id: "antenna/stage-output-catalog/solve-1",
          schema_version: "stage_output_catalog.v1",
          session_epoch: "epoch-1",
          request_scope_epoch: "instance-1:7",
          session_id: "session-1",
          stage_id: "solve-1",
          stage_kind: "antenna_field_solve",
          stage_revision: 4,
          status: "cancelled",
        });
      },
    });

    await api.data.antenna.stageOutputCatalog("solve-1");

    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/antenna/stages/solve-1/output-catalog",
    );
    expect(DATA_ANTENNA_STAGE_OUTPUT_CATALOG_PATH).toContain(
      "/stages/{stage_id}/output-catalog",
    );
  });

  it("loads a payload through the typed v2 binary facade", async () => {
    let observedUrl = "";
    let observedHeaders = new Headers();
    const payload = new Float64Array([1, 0, 2, -1]);
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        observedUrl = String(url);
        observedHeaders = new Headers(init?.headers);
        return binaryResponse(payload.buffer, {
          headers: { etag: '"spectrum-v2-amplitudes"' },
        });
      },
    });

    const result = await api.data.antenna.sourceSpectrumPayload(
      "spectrum-output",
      "amplitudes_re_im",
      { etag: '"previous"', range: "bytes=0-15" },
    );

    expect(result.status).toBe("ready");
    if (result.status !== "ready") {
      throw new Error(`Expected ready spectrum payload, received ${result.status}`);
    }
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/antenna/source-spectra/spectrum-output/payloads/amplitudes_re_im",
    );
    expect(observedHeaders.get("if-none-match")).toBe('"previous"');
    expect(observedHeaders.get("range")).toBe("bytes=0-15");
    expect(result.etag).toBe('"spectrum-v2-amplitudes"');
    expect(Array.from(new Float64Array(result.data))).toEqual([1, 0, 2, -1]);
    expect(DATA_ANTENNA_SOURCE_SPECTRUM_PAYLOAD_PATH).toContain(
      "/payloads/{payload_kind}",
    );
  });
});

describe("texture workspace request scope", () => {
  it("sends an explicit empty-workspace fence without changing normal session scope headers", async () => {
    const observed: Headers[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (_url, init) => {
        observed.push(new Headers(init?.headers));
        return jsonResponse({ schema_version:"2.0.0", sessions:[] });
      },
    });
    await api.sessions.list({sessionScopeKey:"empty-texture=api:7"});
    await api.sessions.list({sessionScopeKey:"session=a&epoch=b&request_scope_epoch=api%3A1"});
    expect(observed[0]?.get("x-fullmag-empty-texture-scope")).toBe("api:7");
    expect(observed[0]?.get("x-fullmag-session-scope")).toBeNull();
    expect(observed[1]?.get("x-fullmag-empty-texture-scope")).toBeNull();
    expect(observed[1]?.get("x-fullmag-session-scope")).toBe("session=a&epoch=b&request_scope_epoch=api%3A1");
  });
});

describe("antenna external-lead inspection facade", () => {
  const sessionScopeKey = "session=session-1&epoch=epoch-1&request_scope_epoch=instance-1%3A7";

  it("reads a cancelled inspection without inventing a field solution", async () => {
    let observedUrl = "";
    let observedHeaders = new Headers();
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        observedUrl = String(url);
        observedHeaders = new Headers(init?.headers);
        return jsonResponse({ status: "cancelled", qualification: "NOT VERIFIED", outputs: [], manifest: null });
      },
    });
    const result = await api.data.antenna.externalLeadInspection("stage/1", { sessionScopeKey });
    expect(observedUrl).toBe("http://127.0.0.1:8765/v2/sessions/current/data/antenna/stages/stage%2F1/external-lead-inspection");
    expect(observedHeaders.get("x-fullmag-session-scope")).toBe(sessionScopeKey);
    expect(result).toMatchObject({ status: "cancelled", outputs: [], manifest: null });
    expect(DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PATH).toContain("{stage_id}");
  });

  it("pins raw SI bytes to the selected inspection digest and request scope", async () => {
    let observedUrl = "";
    let observedHeaders = new Headers();
    const payload = new Float64Array([1, -2, 3]);
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        observedUrl = String(url);
        observedHeaders = new Headers(init?.headers);
        return binaryResponse(payload.buffer, { status: 206, headers: { etag: '"inspection"' } });
      },
    });
    const result = await api.data.antenna.externalLeadInspectionPayload(
      "stage-1", "magnetic_field", "sha256:selected",
      { sessionScopeKey, etag: '"old"', range: "bytes=0-23" },
    );
    expect(observedUrl).toBe("http://127.0.0.1:8765/v2/sessions/current/data/antenna/stages/stage-1/external-lead-inspection/payloads/magnetic_field?content_digest=sha256%3Aselected");
    expect(observedHeaders.get("x-fullmag-session-scope")).toBe(sessionScopeKey);
    expect(observedHeaders.get("if-none-match")).toBe('"old"');
    expect(observedHeaders.get("range")).toBe("bytes=0-23");
    expect(DATA_ANTENNA_EXTERNAL_LEAD_INSPECTION_PAYLOAD_PATH).toContain("{payload_kind}");
    expect(result.status).toBe("ready");
    if (result.status === "ready") expect(Array.from(new Float64Array(result.data))).toEqual([1, -2, 3]);
  });

  it("rejects an oversized inspection before reading the body even with a larger caller budget", async () => {
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async () => binaryResponse(new ArrayBuffer(8), {
        headers: { "content-length": String(MAX_ANTENNA_INSPECTION_BYTES + 1) },
      }),
    });
    await expect(api.data.antenna.externalLeadInspectionPayload(
      "stage-1", "bundle", "sha256:selected",
      { sessionScopeKey, maxResponseBytes: 2 * MAX_ANTENNA_INSPECTION_BYTES },
    )).rejects.toThrow(/byte budget/);
  });
});

describe("field vector response metadata", () => {
  it("requires response metadata for ready typed field-vector results", () => {
    type Ready = Extract<
      BinaryResourceResult<DecodedFieldVector, FieldVectorResponseMetadata>,
      { status: "ready" }
    >;
    expectTypeOf<Ready["responseMetadata"]>().toEqualTypeOf<
      FieldVectorResponseMetadata
    >();
    expectTypeOf<Ready["responseMetadata"]["identityIssues"]>().toEqualTypeOf<
      FieldVectorResponseMetadata["identityIssues"]
    >();
  });

  it("exposes pending only for field-vector binary results", () => {
    type Pending = Extract<
      BinaryResourceResult<DecodedFieldVector, FieldVectorResponseMetadata>,
      { status: "pending" }
    >;
    expectTypeOf<Pending["reason_code"]>().toEqualTypeOf<string>();
    expectTypeOf<Pending["retry_after_ms"]>().toEqualTypeOf<number>();
    expectTypeOf<
      Extract<BinaryResourceResult<DecodedFieldVector>, { status: "pending" }>
    >().toEqualTypeOf<never>();
  });

  it("parses every documented response header and reports invalid numbers", () => {
    const headers = new Headers({
      "x-fullmag-component": "full",
      "x-fullmag-artifact-generation-id": "artifact-generation-8",
      "x-fullmag-domain-generation-id": "12",
      "x-fullmag-encoding": "FMVP;version=3",
      "x-fullmag-field-indexing": "explicit_node_indices",
      "x-fullmag-field-revision": "7",
      "x-fullmag-mesh-topology-hash": "abc",
      "x-fullmag-n-comp": "3",
      "x-fullmag-node-index-count": "2",
      "x-fullmag-point-count": "2",
      "x-fullmag-quantity-id": "m",
      "x-fullmag-scope-id": "body",
      "x-fullmag-scope-kind": "object",
      "x-fullmag-snapshot-id": "point-1",
      "x-fullmag-value-count": "not-a-number",
    });
    expect(parseFieldVectorResponseMetadata(headers)).toMatchObject({
      component: "full",
      artifactGenerationId: "artifact-generation-8",
      domainGenerationId: "12",
      encoding: "FMVP;version=3",
      fieldIndexing: "explicit_node_indices",
      fieldRevision: "7",
      meshTopologyHash: "abc",
      nComp: 3,
      nodeIndexCount: 2,
      pointCount: 2,
      quantityId: "m",
      scopeId: "body",
      scopeKind: "object",
      snapshotId: "point-1",
      valueCount: null,
    });
    expect(parseFieldVectorResponseMetadata(new Headers())).toMatchObject({
      artifactGenerationId: null,
      pointCount: null,
      quantityId: null,
    });
  });

  it("returns null independently for every absent response header", () => {
    const mappings = [
      ["x-fullmag-component", "component"],
      ["x-fullmag-artifact-generation-id", "artifactGenerationId"],
      ["x-fullmag-domain-generation-id", "domainGenerationId"],
      ["x-fullmag-encoding", "encoding"],
      ["x-fullmag-field-indexing", "fieldIndexing"],
      ["x-fullmag-field-revision", "fieldRevision"],
      ["x-fullmag-mesh-topology-hash", "meshTopologyHash"],
      ["x-fullmag-n-comp", "nComp"],
      ["x-fullmag-node-index-count", "nodeIndexCount"],
      ["x-fullmag-point-count", "pointCount"],
      ["x-fullmag-quantity-id", "quantityId"],
      ["x-fullmag-scope-id", "scopeId"],
      ["x-fullmag-scope-kind", "scopeKind"],
      ["x-fullmag-snapshot-id", "snapshotId"],
      ["x-fullmag-value-count", "valueCount"],
    ] as const;
    for (const [header, property] of mappings) {
      const headers = new Headers(
        Object.fromEntries(mappings.map(([name]) => [name, "1"])),
      );
      headers.delete(header);
      expect(parseFieldVectorResponseMetadata(headers)[property], header).toBeNull();
    }
  });

  it("returns null independently for every invalid numeric response header", () => {
    const mappings = [
      ["x-fullmag-n-comp", "nComp"],
      ["x-fullmag-node-index-count", "nodeIndexCount"],
      ["x-fullmag-point-count", "pointCount"],
      ["x-fullmag-value-count", "valueCount"],
    ] as const;
    for (const invalid of ["NaN", "1.5", "-1", "", "9007199254740992"]) {
      for (const [header, property] of mappings) {
        expect(
          parseFieldVectorResponseMetadata(new Headers({ [header]: invalid }))[
            property
          ],
          `${header}=${invalid}`,
        ).toBeNull();
      }
    }
  });

  it("reports header versus FMVP identity mismatches without rejecting legacy v2", () => {
    const decoded = {
      dtype: "float64" as const,
      formatVersion: 3 as const,
      grid: [1, 1, 1] as [number, number, number],
      indexing: "full_domain" as const,
      meshTopologyHash: "payload-hash",
      nComp: 3,
      nodeIndices: null,
      pointCount: 1,
      quantityId: "m",
      scopeId: "body",
      scopeKind: "object" as const,
      valueCount: 3,
      values: new Float64Array(3),
    };
    const issues = collectFieldVectorIdentityIssues(decoded, {
      component: null,
      domainGenerationId: null,
      encoding: null,
      identityIssues: [],
      fieldIndexing: "explicit_node_indices",
      fieldRevision: null,
      meshTopologyHash: "header-hash",
      nComp: 1,
      nodeIndexCount: 2,
      pointCount: 2,
      quantityId: "H_demag",
      scopeId: "air",
      scopeKind: "airbox",
      snapshotId: null,
      valueCount: 2,
    });
    expect(issues.map((issue) => issue.field)).toEqual(
      expect.arrayContaining([
        "quantityId",
        "pointCount",
        "valueCount",
        "nComp",
        "scopeKind",
        "scopeId",
        "meshTopologyHash",
        "fieldIndexing",
        "nodeIndexCount",
      ]),
    );
    expect(
      collectFieldVectorIdentityIssues(
        { ...decoded, formatVersion: 2, indexing: "legacy_count_only" },
        parseFieldVectorResponseMetadata(new Headers()),
      ),
    ).toEqual([]);

    const trustedV2Metadata = parseFieldVectorResponseMetadata(
      new Headers({
        "x-fullmag-domain-generation-id": "fdm-7",
        "x-fullmag-encoding": "FMVP;version=2",
        "x-fullmag-field-revision": "12",
        "x-fullmag-n-comp": "3",
        "x-fullmag-point-count": "1",
        "x-fullmag-quantity-id": "m",
        "x-fullmag-scope-id": "airbox",
        "x-fullmag-scope-kind": "airbox",
        "x-fullmag-value-count": "3",
      }),
    );
    expect(
      collectFieldVectorIdentityIssues(
        { ...decoded, formatVersion: 2, indexing: "legacy_count_only" },
        trustedV2Metadata,
      ),
    ).toEqual([]);
  });

  it("recovers a legacy field ID only when its request, response header and binary prefix agree", async () => {
    const quantityId = "spin_current_tensor";
    const buffer = makeFieldVectorBuffer();
    new Uint8Array(buffer, 28, 16).set(new TextEncoder().encode(quantityId.slice(0, 16)));
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async () => binaryResponse(buffer.slice(0), {
        headers: { "x-fullmag-quantity-id": quantityId, ...contractHeaders },
      }),
    });
    const valid = await api.data.fields.vector(quantityId);
    expect(valid).toMatchObject({
      status: "ready", data: { quantityId }, responseMetadata: { identityIssues: [] },
    });

    const mismatched = await api.data.fields.vector("spin_current_tension");
    expect(mismatched).toMatchObject({
      status: "ready",
      data: { quantityId: "spin_current_ten" },
      responseMetadata: { identityIssues: [{ field: "quantityId" }] },
    });
  });

  it("treats sha256-prefixed topology headers as equal to FMVP raw hash bytes", () => {
    const topologyHash = "ab".repeat(32);
    const payload: DecodedFieldVector = {
      dtype: "float64",
      domainGenerationId: "generation-1",
      formatVersion: 3,
      grid: [1, 1, 1],
      indexing: "full_domain",
      meshTopologyHash: topologyHash,
      meshTopologyRevision: "1",
      nComp: 3,
      nodeIndices: null,
      pointCount: 1,
      quantityId: "H_demag",
      scopeId: "airbox",
      scopeKind: "airbox",
      valueCount: 3,
      values: new Float64Array(3),
    };

    expect(
      collectFieldVectorIdentityIssues(payload, {
        component: "full",
        domainGenerationId: "generation-1",
        encoding: "FMVP;version=3",
        fieldIndexing: "full_domain",
        fieldRevision: null,
        identityIssues: [],
        meshTopologyHash: `sha256:${topologyHash}`,
        nComp: 3,
        nodeIndexCount: 0,
        pointCount: 1,
        quantityId: "H_demag",
        scopeId: "airbox",
        scopeKind: "airbox",
        snapshotId: null,
        valueCount: 3,
      }),
    ).toEqual([]);
  });
});

describe("table row series response metadata", () => {
  const identity = {
    run_id: "run-1",
    task_id: "task-b1",
    step_id: "B1",
    case_id: "default",
    attempt_id: "attempt-b1",
    ownership_epoch: 4,
  };

  it("parses the identity attached to the exact binary rows response", () => {
    const encoded = btoa(JSON.stringify(identity)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
    expect(parseTableSeriesIdentityHeader(`v1.${encoded}`)).toEqual(identity);
    expect(parseTableSeriesIdentityHeader("none")).toBeNull();
    expect(parseTableSeriesIdentityHeader(null)).toBeUndefined();
    expect(() => parseTableSeriesIdentityHeader("v2.invalid")).toThrow(/invalid series identity/);
  });

  it("keeps a legacy rows.bin response without the optional identity header readable", async () => {
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async () => binaryResponse(
        makeTableRowsBuffer([1, 0.1], { columnCount: 2, rowCount: 1 }),
        { headers: { "content-type": "application/vnd.fullmag.table-rows.v1+octet-stream" } },
      ),
    });
    const rows = await api.data.tables.rowsBinary("default", { columns: ["step", "mx"], limit: 1 });
    expect(rows.status).toBe("ready");
    if (rows.status === "ready") expect(rows.responseMetadata).toBeUndefined();
  });
});

describe("bounded Study scalar history reads", () => {
  it("forwards a bounded final-page request through the existing Study result facade", async () => {
    const series = {
      run_id: "run-1",
      task_id: "task-b1",
      step_id: "B1",
      case_id: "default",
      attempt_id: "attempt-b1",
      ownership_epoch: 4,
    };
    const result: StudyStageResult = {
      project_id: "project-1",
      study_id: "study-1",
      source: series,
      authored_stage_id: "B1",
      artifact_id: "final-state-b1",
      artifact_sha256: "a".repeat(64),
      codec_id: "test-codec",
      codec_version: "1",
      accepted_at: "2026-11-19T00:00:00Z",
      authored_relation: "matching_authored_input",
      supports_magnetization_input: true,
    };
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return jsonResponse({
          series,
          artifact_id: "scalar-index-b1",
          content_sha256: "b".repeat(64),
          coverage: "solver_series",
          total_rows: 100_001,
          next_start: null,
          columns: ["step", "time", "mx"],
          rows: [[99_999, 9.9999e-8, 0.1], [100_000, 1e-7, 0.2]],
        });
      },
    });

    const window = await api.persistence.projects.studyResultScalars(result, 99_999, { limit: 2_048 });
    const url = new URL(observedUrl);
    expect(url.pathname).toBe(PROJECT_STUDY_RESULT_SCALARS_PATH
      .replace("{project_id}", "project-1")
      .replace("{run_id}", "run-1")
      .replace("{artifact_id}", "final-state-b1"));
    expect(url.searchParams.get("start")).toBe("99999");
    expect(url.searchParams.get("limit")).toBe("2048");
    expect(window.rows).toHaveLength(2);
  });
});

const resourceRevisions: LiveStatusResource["resources"] = {
  artifact_revision: 0,
  artifacts_revision: 0,
  command_completion_revision: 0,
  commands_revision: 0,
  display_revision: 0,
  domain_generation_id: "0",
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
  scene_revision: null,
  simulation_preparation_revision: 0,
  slice_revision: 0,
  solver_profile_revision: 0,
  stages_revision: 0,
  topology_revision: 0,
  visualization_state_revision: 0,
  workspace_revision: 0,
};

function liveStatusFixture(
  resources: Partial<LiveStatusResource["resources"]> = {},
): LiveStatusResource {
  return {
    api_contract_version: "1.0.0",
    capabilities: {
      active_lane: activeLaneCapabilityFixture(),
      algorithms_available: [],
      binary_fields: true,
      cell_fields: true,
      eigen_modes: false,
      explicit_topology: false,
      gpu_telemetry: true,
      node_fields: false,
      preview_2d: true,
      preview_3d: true,
      scalar_history: true,
      structured_grid: true,
    },
    display: {
      active_quantity_id: "m",
      auto_contrast: true,
      colormap: "viridis",
      contrast_max: null,
      contrast_min: null,
      field_component: "magnitude",
      max_points: 1000,
      slice_layer: 0,
      slice_mode: "xy",
      vector_density: 1,
      vector_glyphs: true,
      view_mode: "3d",
      x_chosen_size: 1,
      y_chosen_size: 1,
    },
    domain: {
      cell_count: 1,
      discretization: "fdm",
      generation_id: "0",
    },
    lifecycle: {
      solver: "awaiting_command",
      session_resource: "active",
      connectivity: "connected",
      commandability: "allowed",
    },
    energies: {},
    metrics: {
      steps_per_second: null,
      total_steps: 0,
      uptime_seconds: 0,
    },
    resources: {
      ...resourceRevisions,
      ...resources,
    },
    run: null,
    runtime_bundle_version: "dev",
    session: {
      created_at: "0",
      name: "test",
      session_epoch: "session-1@0",
      request_scope_epoch: "test-api:0",
      session_id: "session-1",
      workspace_root: "/tmp/fullmag",
    },
    solver: {
      state: "idle",
    },
  };
}

function jsonResponse(body: unknown, init: ResponseInit = {}): Response {
  const headers = new Headers(init.headers);
  if (!headers.has("x-api-contract-version")) {
    headers.set("x-api-contract-version", "1.0.0");
  }

  return new Response(JSON.stringify(body), {
    ...init,
    headers,
  });
}

function binaryResponse(body: ArrayBuffer, init: ResponseInit = {}): Response {
  const headers = new Headers(init.headers);
  if (!headers.has("x-api-contract-version")) {
    headers.set("x-api-contract-version", "1.0.0");
  }

  return new Response(body, {
    ...init,
    headers,
  });
}

function parseRequestJsonBody(body: unknown): unknown {
  if (body instanceof ArrayBuffer) {
    return JSON.parse(new TextDecoder().decode(body));
  }
  if (ArrayBuffer.isView(body)) {
    return JSON.parse(
      new TextDecoder().decode(
        new Uint8Array(body.buffer, body.byteOffset, body.byteLength),
      ),
    );
  }
  return JSON.parse(String(body));
}

function makeTableRowsBuffer(
  values: readonly number[],
  { rowCount = 2, columnCount = 3 }: { rowCount?: number; columnCount?: number } = {},
): ArrayBuffer {
  const buffer = new ArrayBuffer(60 + values.length * Float64Array.BYTES_PER_ELEMENT);
  const bytes = new Uint8Array(buffer);
  bytes.set([70, 77, 84, 66], 0);
  const view = new DataView(buffer);
  view.setUint16(4, 1, true);
  view.setUint16(6, 1, true);
  view.setBigUint64(8, BigInt(12), true);
  view.setBigUint64(16, BigInt(1), true);
  view.setBigUint64(24, BigInt(11), true);
  view.setBigUint64(32, BigInt(12), true);
  view.setBigUint64(40, BigInt(12), true);
  view.setBigUint64(48, BigInt(rowCount), true);
  view.setUint32(56, columnCount, true);
  for (let i = 0; i < values.length; i++) {
    view.setFloat64(60 + i * 8, values[i], true);
  }
  return buffer;
}

function parseByteRange(range: string): [number, number] {
  const match = /^bytes=(\d+)-(\d+)$/.exec(range);
  if (!match) {
    throw new Error(`Unexpected byte range ${range}`);
  }
  return [Number(match[1]), Number(match[2])];
}

function makeTopologyBuffer(): ArrayBuffer {
  const nodeCount = 4;
  const elementCount = 1;
  const boundaryFaceCount = 1;
  const markerCount = 1;
  const byteLength =
    32 +
    nodeCount * 3 * Float64Array.BYTES_PER_ELEMENT +
    elementCount * 4 * Uint32Array.BYTES_PER_ELEMENT +
    boundaryFaceCount * 3 * Uint32Array.BYTES_PER_ELEMENT +
    markerCount * Uint32Array.BYTES_PER_ELEMENT +
    markerCount * Uint32Array.BYTES_PER_ELEMENT;
  const buffer = new ArrayBuffer(byteLength);
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMMT"].entries()) {
    view.setUint8(index, code.charCodeAt(0));
  }
  view.setUint8(4, 1);
  view.setUint8(5, 1);
  view.setUint32(8, nodeCount, true);
  view.setUint32(12, elementCount, true);
  view.setUint32(16, boundaryFaceCount, true);
  view.setUint32(20, markerCount, true);
  view.setUint32(24, markerCount, true);

  let offset = 32;
  new Float64Array(buffer, offset, nodeCount * 3).set([
    0, 0, 0,
    1, 0, 0,
    0, 1, 0,
    0, 0, 1,
  ]);
  offset += nodeCount * 3 * Float64Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, 4).set([0, 1, 2, 3]);
  offset += 4 * Uint32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, 3).set([0, 1, 2]);
  offset += 3 * Uint32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, 1).set([10]);
  offset += Uint32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, 1).set([20]);
  return buffer;
}

function makePeriodicPairsBuffer(): ArrayBuffer {
  const pairId = new TextEncoder().encode("x-minus");
  const byteLength = 20 + 4 + pairId.byteLength + 9 * 4 + 2 * 8;
  const buffer = new ArrayBuffer(byteLength);
  const bytes = new Uint8Array(buffer);
  bytes.set([70, 77, 80, 80], 0);
  const view = new DataView(buffer);
  view.setUint8(4, 1);
  view.setUint8(5, 1);
  view.setBigUint64(8, BigInt(41), true);
  view.setUint32(16, 1, true);

  let offset = 20;
  view.setUint32(offset, pairId.byteLength, true);
  offset += 4;
  bytes.set(pairId, offset);
  offset += pairId.byteLength;
  view.setUint32(offset, 10, true);
  offset += 4;
  view.setUint32(offset, 20, true);
  offset += 4;
  view.setUint32(offset, 1, true);
  offset += 4;
  view.setUint32(offset, 1, true);
  offset += 4;
  view.setUint32(offset, 7, true);
  offset += 4;
  view.setUint32(offset, 17, true);
  offset += 4;
  view.setBigUint64(offset, BigInt(101), true);
  offset += 8;
  view.setBigUint64(offset, BigInt(202), true);
  offset += 8;
  view.setUint32(offset, 1, true);
  offset += 4;
  view.setUint32(offset, 7, true);
  offset += 4;
  view.setUint32(offset, 17, true);
  return buffer;
}

function makeLargeTopologyBuffer(): ArrayBuffer {
  const nodeCount = 700_000;
  const elementCount = 1;
  const boundaryFaceCount = 1;
  const markerCount = 1;
  const byteLength =
    32 +
    nodeCount * 3 * Float64Array.BYTES_PER_ELEMENT +
    elementCount * 4 * Uint32Array.BYTES_PER_ELEMENT +
    boundaryFaceCount * 3 * Uint32Array.BYTES_PER_ELEMENT +
    markerCount * Uint32Array.BYTES_PER_ELEMENT +
    markerCount * Uint32Array.BYTES_PER_ELEMENT;
  const buffer = new ArrayBuffer(byteLength);
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMMT"].entries()) {
    view.setUint8(index, code.charCodeAt(0));
  }
  view.setUint8(4, 1);
  view.setUint8(5, 1);
  view.setUint32(8, nodeCount, true);
  view.setUint32(12, elementCount, true);
  view.setUint32(16, boundaryFaceCount, true);
  view.setUint32(20, markerCount, true);
  view.setUint32(24, markerCount, true);

  let offset = 32 + nodeCount * 3 * Float64Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, 4).set([0, 1, 2, 3]);
  offset += 4 * Uint32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, 3).set([0, 1, 2]);
  offset += 3 * Uint32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, markerCount).set([10]);
  offset += markerCount * Uint32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, markerCount).set([20]);
  return buffer;
}

function makeLargeMixedTopologyBuffer(): ArrayBuffer {
  const align = (value: number) => Math.ceil(value / 8) * 8;
  const nodeCount = 700_000;
  const cellTypes = [1, 2, 3];
  const cellOffsets = [0, 4, 10, 15];
  const cellNodes = [0, 1, 2, 3, 0, 1, 2, 4, 5, 6, 0, 1, 2, 3, 7];
  const facetTypes = [1, 2];
  const facetRoles = [1, 2];
  const facetOffsets = [0, 3, 7];
  const facetNodes = [0, 1, 2, 0, 1, 4, 3];
  const cellMarkers = [10, 11, 12];
  const facetMarkers = [20, 21];
  const cellGlobalOrdinals = [
    BigInt(10),
    BigInt("9007199254740993"),
    BigInt("18446744073709551615"),
  ];
  const facetGlobalOrdinals = [BigInt(20), BigInt("9007199254740995")];

  let offset = 64;
  offset = align(offset + nodeCount * 3 * 8);
  const cellTypesOffset = offset;
  offset = align(offset + cellTypes.length * 4);
  const cellOffsetsOffset = offset;
  offset = align(offset + cellOffsets.length * 4);
  const cellNodesOffset = offset;
  offset = align(offset + cellNodes.length * 4);
  const facetTypesOffset = offset;
  offset = align(offset + facetTypes.length * 4);
  const facetRolesOffset = offset;
  offset = align(offset + facetRoles.length * 4);
  const facetOffsetsOffset = offset;
  offset = align(offset + facetOffsets.length * 4);
  const facetNodesOffset = offset;
  offset = align(offset + facetNodes.length * 4);
  const cellMarkersOffset = offset;
  offset = align(offset + cellMarkers.length * 4);
  const facetMarkersOffset = offset;
  offset = align(offset + facetMarkers.length * 4);
  const cellGlobalOrdinalsOffset = offset;
  offset = align(offset + cellGlobalOrdinals.length * 8);
  const facetGlobalOrdinalsOffset = offset;
  const buffer = new ArrayBuffer(
    facetGlobalOrdinalsOffset + facetGlobalOrdinals.length * 8,
  );
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMMT"].entries()) {
    view.setUint8(index, code.charCodeAt(0));
  }
  view.setUint8(4, 2);
  view.setUint8(5, 1);
  view.setUint32(8, nodeCount, true);
  view.setUint32(12, cellTypes.length, true);
  view.setUint32(16, facetTypes.length, true);
  view.setUint32(20, cellNodes.length, true);
  view.setUint32(24, facetNodes.length, true);
  view.setUint32(28, cellMarkers.length, true);
  view.setUint32(32, facetMarkers.length, true);
  view.setUint32(36, 64, true);
  view.setUint32(40, cellGlobalOrdinals.length, true);
  view.setUint32(44, facetGlobalOrdinals.length, true);
  new Uint32Array(buffer, cellTypesOffset, cellTypes.length).set(cellTypes);
  new Uint32Array(buffer, cellOffsetsOffset, cellOffsets.length).set(cellOffsets);
  new Uint32Array(buffer, cellNodesOffset, cellNodes.length).set(cellNodes);
  new Uint32Array(buffer, facetTypesOffset, facetTypes.length).set(facetTypes);
  new Uint32Array(buffer, facetRolesOffset, facetRoles.length).set(facetRoles);
  new Uint32Array(buffer, facetOffsetsOffset, facetOffsets.length).set(facetOffsets);
  new Uint32Array(buffer, facetNodesOffset, facetNodes.length).set(facetNodes);
  new Uint32Array(buffer, cellMarkersOffset, cellMarkers.length).set(cellMarkers);
  new Uint32Array(buffer, facetMarkersOffset, facetMarkers.length).set(facetMarkers);
  new BigUint64Array(
    buffer,
    cellGlobalOrdinalsOffset,
    cellGlobalOrdinals.length,
  ).set(cellGlobalOrdinals);
  new BigUint64Array(
    buffer,
    facetGlobalOrdinalsOffset,
    facetGlobalOrdinals.length,
  ).set(facetGlobalOrdinals);
  return buffer;
}

function makeFieldVectorBuffer(): ArrayBuffer {
  const buffer = new ArrayBuffer(48 + 3 * Float64Array.BYTES_PER_ELEMENT);
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMVP"].entries()) {
    view.setUint8(index, code.charCodeAt(0));
  }
  view.setUint8(4, 2);
  view.setUint8(5, 1);
  view.setUint8(6, 3);
  view.setUint32(12, 3, true);
  view.setUint32(16, 1, true);
  view.setUint32(20, 1, true);
  view.setUint32(24, 1, true);
  new TextEncoder().encodeInto("m", new Uint8Array(buffer, 28, 16));
  new Float64Array(buffer, 48).set([1, 0, -1]);
  return buffer;
}

function makeMeshQualityDataBuffer(): ArrayBuffer {
  const elementCount = 1;
  const buffer = new ArrayBuffer(32 + 3 * Float64Array.BYTES_PER_ELEMENT);
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMMQ"].entries()) {
    view.setUint8(index, code.charCodeAt(0));
  }
  view.setUint8(4, 1);
  view.setUint8(5, 1);
  view.setUint32(8, elementCount, true);
  view.setUint32(12, 0b111, true);
  new Float64Array(buffer, 32).set([0.5, 0.25, 1 / 6]);
  return buffer;
}

function makeCrossSectionBuffer(): ArrayBuffer {
  const polygonCount = 1;
  const vertexCount = 3;
  const segmentCount = 1;
  const buffer = new ArrayBuffer(
    64 +
      vertexCount * 2 * Float32Array.BYTES_PER_ELEMENT +
      (polygonCount + 1) * Uint32Array.BYTES_PER_ELEMENT +
      polygonCount * Uint32Array.BYTES_PER_ELEMENT +
      segmentCount * 4 * Float32Array.BYTES_PER_ELEMENT +
      vertexCount * 3 * Float32Array.BYTES_PER_ELEMENT +
      vertexCount * 2 * Uint32Array.BYTES_PER_ELEMENT +
      vertexCount * Float32Array.BYTES_PER_ELEMENT +
      vertexCount * Uint32Array.BYTES_PER_ELEMENT,
  );
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMCS"].entries()) {
    view.setUint8(index, code.charCodeAt(0));
  }
  view.setUint32(4, 2, true);
  view.setUint32(8, polygonCount, true);
  view.setUint32(12, vertexCount, true);
  view.setUint32(16, segmentCount, true);
  view.setUint32(20, polygonCount, true);
  view.setUint32(24, vertexCount, true);
  view.setUint32(28, 1, true);
  view.setFloat64(32, 0, true);
  view.setFloat64(40, 1, true);
  view.setFloat64(48, 0, true);
  view.setFloat64(56, 1, true);

  let offset = 64;
  new Float32Array(buffer, offset, vertexCount * 2).set([
    0, 0,
    0.5, 0,
    0, 0.5,
  ]);
  offset += vertexCount * 2 * Float32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, polygonCount + 1).set([0, 3]);
  offset += (polygonCount + 1) * Uint32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, polygonCount).set([7]);
  offset += polygonCount * Uint32Array.BYTES_PER_ELEMENT;
  new Float32Array(buffer, offset, segmentCount * 4).set([0, 0, 0.5, 0]);
  offset += segmentCount * 4 * Float32Array.BYTES_PER_ELEMENT;
  new Float32Array(buffer, offset, vertexCount * 3).set([
    0, 0, 0.5,
    0.5, 0, 0.5,
    0, 0.5, 0.5,
  ]);
  offset += vertexCount * 3 * Float32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, vertexCount * 2).set([0, 0, 0, 3, 1, 3]);
  offset += vertexCount * 2 * Uint32Array.BYTES_PER_ELEMENT;
  new Float32Array(buffer, offset, vertexCount).set([0, 0.5, 0.5]);
  offset += vertexCount * Float32Array.BYTES_PER_ELEMENT;
  new Uint32Array(buffer, offset, vertexCount).set([1, 0, 0]);

  return buffer;
}

function makeCrossSectionQualityBuffer(): ArrayBuffer {
  const buffer = new ArrayBuffer(20 + Float32Array.BYTES_PER_ELEMENT);
  const view = new DataView(buffer);
  for (const [index, code] of [..."FMQS"].entries()) {
    view.setUint8(index, code.charCodeAt(0));
  }
  view.setUint32(4, 1, true);
  view.setUint32(8, 1, true);
  view.setFloat32(12, 0.25, true);
  view.setFloat32(16, 0.25, true);
  new Float32Array(buffer, 20, 1).set([0.25]);
  return buffer;
}

function parseRequestBody(body: BodyInit | null | undefined): unknown {
  if (body instanceof ArrayBuffer) {
    return JSON.parse(new TextDecoder().decode(body));
  }

  return JSON.parse(String(body));
}

describe("ControlRoomApi", () => {
  it("preserves the session scope in JSON and binary headers without changing URLs", async () => {
    const scope = "session=project-a&epoch=project-a%40123";
    const requests: Array<{ url: string; scope: string | null }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          url: String(url),
          scope: new Headers(init?.headers).get("x-fullmag-session-scope"),
        });
        return String(url).includes("fdm-region-membership/")
          ? binaryResponse(new ArrayBuffer(8))
          : jsonResponse({});
      },
    });
    await api.model.scene({ sessionScopeKey: scope });
    await api.model.commitTransaction({
      kind: "create_object",
      base_revision: 1,
      object_id: "body",
      name: "Body",
      geometry: { kind: "box", size: [1, 1, 1] },
      transform: { rotation: [0, 0, 0], translation: [0, 0, 0] },
    }, { sessionScopeKey: scope });
    await api.data.fdmRegionMembershipRegionBytes("body", "core", {
      sessionScopeKey: scope,
    });
    await api.sessions.current.status();
    expect(requests.map((request) => request.scope)).toEqual([scope, scope, scope, null]);
    expect(requests.every((request) => !request.url.includes("epoch="))).toBe(true);
    expect(requests.every((request) => !request.url.includes("session="))).toBe(true);
  });

  it("returns null for an absent current energy sample with session and API instance pins", async () => {
    const pin = "12345678-1234-4234-8234-123456789abc";
    const sessionScopeKey = "session=project-a&epoch=project-a%40123";
    let observedUrl = "";
    let observedHeaders = new Headers();
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: pin,
      fetchImpl: async (url, init) => {
        observedUrl = String(url);
        observedHeaders = new Headers(init?.headers);
        return new Response(null, {
          headers: { ...contractHeaders, "x-fullmag-api-instance": pin },
          status: 204,
        });
      },
    });

    await expect(
      api.simulation.solver.energies.current({ sessionScopeKey }),
    ).resolves.toBeNull();

    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/simulation/solver/energies/current",
    );
    expect(observedHeaders.get("x-fullmag-session-scope")).toBe(sessionScopeKey);
    expect(observedHeaders.get("x-fullmag-api-instance")).toBe(pin);
  });

  it("keeps the API instance fence on a no-content current energy response", async () => {
    const api = new ControlRoomApi({
      expectedApiInstance: "12345678-1234-4234-8234-123456789abc",
      fetchImpl: async () =>
        new Response(null, {
          headers: {
            ...contractHeaders,
            "x-fullmag-api-instance": "87654321-1234-4234-8234-123456789abc",
          },
          status: 204,
        }),
    });

    await expect(api.simulation.solver.energies.current()).rejects.toMatchObject({
      code: "API_INSTANCE_MISMATCH",
      status: 409,
    });
  });

  it("hands a keepalive PATCH to fetch within the microtask queue", async () => {
    const scope = "session=project-a&epoch=project-a%40123";
    const requests: Array<{ init: RequestInit | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({ init, url: String(url) });
        return jsonResponse({ revision: 7 });
      },
    });

    const saved = api.visualization.patch({ camera: { fov_degrees: 40 } } as never, {
      keepalive: true,
      sessionScopeKey: scope,
    });
    // An unloading page runs microtasks but no further tasks.
    for (let turn = 0; turn < 20; turn += 1) await Promise.resolve();

    expect(requests).toHaveLength(1);
    const { init, url } = requests[0];
    expect(url).toBe("http://127.0.0.1:8765/v2/sessions/current/visualization/state");
    expect(init?.method).toBe("PATCH");
    expect(init?.keepalive).toBe(true);
    expect(init?.body).toBe(JSON.stringify({ camera: { fov_degrees: 40 } }));
    expect(new Headers(init?.headers).get("content-type")).toBe("application/json");
    expect(new Headers(init?.headers).get("x-fullmag-session-scope")).toBe(scope);
    await expect(saved).resolves.toEqual({ revision: 7 });
  });

  it("keeps parameterized model PATCHes on the generated transport", async () => {
    const requests: string[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        requests.push(String(url));
        return jsonResponse({ revision: 3 });
      },
    });
    await api.model.patchObject("free layer", { base_revision: 2, name: "Film" }, { keepalive: true });
    expect(requests).toEqual(["http://127.0.0.1:8765/v2/sessions/current/model/objects/free%20layer"]);
  });

  it("reports the API error of a rejected keepalive PATCH", async () => {
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async () => jsonResponse({ error: "scope changed" }, { status: 409 }),
    });

    await expect(
      api.visualization.patch({ camera: { fov_degrees: 40 } } as never, { keepalive: true }),
    ).rejects.toMatchObject({ status: 409 });
  });

  it("routes full visualization replacements through scoped typed PUT requests", async () => {
    const scope = "session=project-a&epoch=project-a%40123";
    const requests: Array<{ method: string | undefined; scope: string | null; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          method: init?.method,
          scope: new Headers(init?.headers).get("x-fullmag-session-scope"),
          url: String(url),
        });
        return jsonResponse({});
      },
    });

    await api.visualization.replaceDisplay({ revision: 1 } as never, {
      sessionScopeKey: scope,
    });
    await api.visualization.replaceState({ revision: 1 } as never, {
      sessionScopeKey: scope,
    });

    expect(requests).toEqual([
      {
        method: "PUT",
        scope,
        url: "http://127.0.0.1:8765/v2/sessions/current/visualization/display",
      },
      {
        method: "PUT",
        scope,
        url: "http://127.0.0.1:8765/v2/sessions/current/visualization/state",
      },
    ]);
  });

  it("loads preparation through the simulation facade", async () => {
    let observedInit: RequestInit | undefined;
    let observedUrl = "";
    const preparation = {
      active_stage_id: "planning",
      completed_at_unix_ms: null,
      failure: null,
      log_tail: [],
      preparation_id: "prep-1",
      requested_execution: {
        backend: "fdm",
        device: "gpu",
        engine_id: null,
        mode: "strict",
        precision: "double",
        runtime_family: null,
        worker: null,
      },
      resolved_execution: null,
      revision: 7,
      stages: [],
      started_at_unix_ms: 1_000,
      status: "running",
    } satisfies SimulationPreparationResource;
    const fetchImpl = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      observedUrl = String(url);
      observedInit = init;
      return jsonResponse(preparation);
    });
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-preparation",
    });
    const controller = new AbortController();

    await expect(
      api.simulation.preparation({ signal: controller.signal }),
    ).resolves.toMatchObject({ revision: 7 });

    expect(observedUrl).toBe(
      `http://127.0.0.1:8765${SIMULATION_PREPARATION_PATH}`,
    );
    expect(observedInit?.signal?.aborted).toBe(false);
    controller.abort();
    expect(observedInit?.signal?.aborted).toBe(true);
  });

  it("materializes Live preparation through the typed session-scoped facade", async () => {
    const scope = "session=project-a&epoch=project-a%40123";
    const request = {
      preparation_id: "prep-1",
      scene_revision: 17,
    } satisfies LivePreparationMaterializationRequest;
    const response = {
      disposition: "accepted",
      preparation_id: "prep-1",
      scene_revision: 17,
      run_id: "run-1",
      plan_fingerprint: `sha256:${"a".repeat(64)}`,
      receipt_sha256: "b".repeat(64),
    } satisfies LivePreparationMaterializationResource;
    let observedUrl = "";
    let observedInit: RequestInit | undefined;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        observedUrl = String(url);
        observedInit = init;
        return jsonResponse(response);
      },
    });

    await expect(
      api.simulation.materializePreparation(request, { sessionScopeKey: scope }),
    ).resolves.toEqual(response);

    expect(observedUrl).toBe(
      `http://127.0.0.1:8765${SIMULATION_PREPARATION_MATERIALIZATION_PATH}`,
    );
    expect(observedInit?.method).toBe("POST");
    expect(parseRequestBody(observedInit?.body)).toEqual(request);
    expect(new Headers(observedInit?.headers).get("x-fullmag-session-scope")).toBe(
      scope,
    );
  });

  it("sends a request when the browser exposes crypto without randomUUID", async () => {
    vi.stubGlobal("crypto", {
      getRandomValues(values: Uint8Array) {
        values.fill(0xab);
        return values;
      },
    });
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      return jsonResponse(liveStatusFixture({ fields_revision: 7 }), init);
    });
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
    });

    try {
      await expect(api.sessions.current.status()).resolves.toMatchObject({
        resources: { fields_revision: 7 },
      });
    } finally {
      vi.unstubAllGlobals();
    }

    const requestId = new Headers(fetchImpl.mock.calls[0]?.[1]?.headers).get(
      "x-request-id",
    );
    expect(requestId).toBe("abababab-abab-4bab-abab-abababababab");
  });

  it("loads current session status through the v2 resource path", async () => {
    let observedInit: RequestInit | undefined;
    let observedUrl = "";
    const fetchImpl = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      observedUrl = String(url);
      observedInit = init;
      return jsonResponse(liveStatusFixture({ fields_revision: 7 }));
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-1",
    });

    const status = await api.sessions.current.status();

    expect(status.resources.fields_revision).toBe(7);
    const headers = new Headers(observedInit?.headers);
    expect(observedUrl).toBe("http://127.0.0.1:8765/v2/sessions/current/status");
    expect(observedInit?.method).toBe("GET");
    expect(headers.get("x-request-id")).toBe("req-1");
    expect(headers.get("x-fullmag-contract-version")).toBeNull();
  });

  it("keeps result dataset requests on the typed resource facade", async () => {
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL) => jsonResponse({}));
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-results",
    });
    const query = {
      has_field: true,
      limit: 25,
      sample_id: "sample/1",
    } as AnalysisResultPageQuery;

    await api.analysis.results.items("run/1", "dataset/1", query);

    const observedUrl = new URL(String(fetchImpl.mock.calls[0]?.[0]));
    expect(observedUrl.pathname).toBe(
      ANALYSIS_RESULT_ITEMS_PATH.replace("{run_id}", "run%2F1")
        .replace("{dataset_id}", "dataset%2F1"),
    );
    expect(Object.fromEntries(observedUrl.searchParams)).toMatchObject({
      has_field: "true",
      limit: "25",
      sample_id: "sample/1",
    });
  });

  it("encodes branch path segments through the typed result facade", async () => {
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL) => jsonResponse({}));
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-branch",
    });

    await api.analysis.results.branchPoints(
      "run/1",
      "dataset/1",
      "branch/7",
      { limit: 10 },
    );

    const observedUrl = new URL(String(fetchImpl.mock.calls[0]?.[0]));
    expect(observedUrl.pathname).toBe(
      ANALYSIS_RESULT_BRANCH_POINTS_PATH.replace("{run_id}", "run%2F1")
        .replace("{dataset_id}", "dataset%2F1")
        .replace("{branch_id}", "branch%2F7"),
    );
    expect(observedUrl.searchParams.get("limit")).toBe("10");
  });

  it("creates a scratch session through the typed sessions facade", async () => {
    let observedInit: RequestInit | undefined;
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        observedUrl = String(url);
        observedInit = init;
        return jsonResponse(
          {
            session_id: "session-scratch",
            status: {
              requested_execution: {
                backend: "fem",
                device: "cpu",
                precision: "double",
              },
              effective_execution: {
                backend: "fem",
                device: "cpu",
                precision: "double",
              },
              fallback: null,
            },
            scene_document: {
              schema_version: "0.3",
              version: "scene.v2",
              revision: 0,
              scene: null,
              objects: [],
            },
            revisions: { scene_revision: 0, state_version: 1 },
          },
          { status: 201 },
        );
      },
    });

    const created = await api.sessions.create({
      name: "Scratch FEM",
      backend: "fem",
      device: "cpu",
      precision: "double",
    });

    type CreateScratchSessionInput = Parameters<typeof api.sessions.create>[0];
    expectTypeOf<CreateScratchSessionInput>().toEqualTypeOf<{
      backend: "fdm" | "fem";
      device: "cpu" | "gpu";
      name: string;
      output_storage?: OutputStorageSettings | null;
      precision: "double" | "single";
      replace_current?: boolean;
    }>();
    expectTypeOf<typeof created.scene_document.schema_version>().toEqualTypeOf<"0.3">();
    expectTypeOf<typeof created.status.fallback>().toEqualTypeOf<string | null>();

    // @ts-expect-error The typed facade rejects unsupported execution requests before transport.
    void ({ backend: "gpu", device: "cpu", name: "Invalid", precision: "double" } satisfies CreateScratchSessionInput);

    expect(created.session_id).toBe("session-scratch");
    expect(created.status.fallback).toBeNull();
    expect(created.scene_document.schema_version).toBe("0.3");
    expect(observedUrl).toBe(`http://127.0.0.1:8765${SESSIONS_PATH}`);
    expect(observedInit?.method).toBe("POST");
    expect(parseRequestJsonBody(observedInit?.body)).toMatchObject({
      backend: "fem",
      device: "cpu",
      name: "Scratch FEM",
      precision: "double",
    });
  });

  it("activates a one-time Frozen Spins preview candidate through the typed model facade", async () => {
    let observedInit: RequestInit | undefined;
    let observedUrl = "";
    const definition = {
      enabled: true,
      id: "pin-edge",
      name: "Pinned edge",
      reference: { kind: "capture_current_at_activation" as const },
      schema_version: "fullmag.frozen-spins.v1",
      selector: { kind: "in_object" as const, object_id: "film" },
    };
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        observedUrl = String(url);
        observedInit = init;
        return jsonResponse({
          activation_candidate_token_consumed: true,
          definition,
          mask_resource: "/v2/sessions/current/data/frozen-spins/resolved-masks/mask-1",
          mask_sha256: "sha256:mask",
          preview_id: "preview-1",
          revision: 8,
          schema_version: "frozen_spins_activation.v1",
          source_state_revision: 41,
          topology_fingerprint: "sha256:topology",
        });
      },
      requestIdFactory: () => "req-frozen-spins-activate",
    });

    await expect(api.model.frozenSpins.activatePreview("preview-1", {
      activation_candidate_token: "fsact-candidate-1",
      definition,
      expected_revision: 7,
    })).resolves.toMatchObject({
      activation_candidate_token_consumed: true,
      preview_id: "preview-1",
      revision: 8,
    });

    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/model/frozen-spins/previews/preview-1/activate",
    );
    expect(observedInit?.method).toBe("POST");
    expect(parseRequestJsonBody(observedInit?.body)).toEqual({
      activation_candidate_token: "fsact-candidate-1",
      definition,
      expected_revision: 7,
    });
  });

  it("loads magnetic response sweep artifacts through the analysis facade", async () => {
    let observedInit: RequestInit | undefined;
    let observedUrl = "";
    const fetchImpl = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      observedUrl = String(url);
      observedInit = init;
      return jsonResponse({
        frequencies: [{ frequency_hz: 1e9, response_amplitude: 2.5 }],
        schema_version: "magnetic_response_sweep.v1",
      });
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-response",
    });

    const artifact = await api.analysis.frequencyResponse.magneticSweepV1();

    expect(artifact.schema_version).toBe("magnetic_response_sweep.v1");
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-response/magnetic-sweep.v1",
    );
    expect(observedInit?.method).toBe("GET");
    expect(new Headers(observedInit?.headers).get("x-request-id")).toBe(
      "req-response",
    );
  });

  it("loads frequency-domain solver family manifest through the analysis facade", async () => {
    let observedInit: RequestInit | undefined;
    let observedUrl = "";
    const fetchImpl = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      observedUrl = String(url);
      observedInit = init;
      return jsonResponse({
        eigen_namespace: "eigen",
        eigenmodes: {
          diagnostics_json: "{}",
          driven_response_available: false,
          dynamic_demag_k_available: false,
          floquet_modal_available: false,
          floquet_response_available: false,
          gpu_available: false,
          modal_solver_available: false,
          static_periodic_response_available: false,
          reason: "native FEM modal dynamic-matrix solver is not implemented",
          status: "unavailable",
          study_kind: "eigenmodes",
        },
        existing_frequency_response_namespace_preserved: true,
        family_namespace: "frequencyDomain",
        floquet_nonzero_k_demag_supported: false,
        floquet_nonzero_k_response_supported: false,
        response: {
          diagnostics_json:
            '{"schema_version":"frequency_domain_availability.v1","execution_lane":"native_fem_mfem_frequency_domain_cpu","scope":"gamma_free_or_static_periodic_magnetic_response"}',
          driven_response_available: true,
          dynamic_demag_k_available: false,
          floquet_modal_available: false,
          floquet_response_available: false,
          gpu_available: false,
          modal_solver_available: false,
          static_periodic_response_available: true,
          reason: "",
          status: "ok",
          study_kind: "frequency_response",
        },
        response_progress: null,
        result_manifest: {
          artifact_path: "frequency_domain/manifest.v1.json",
          payload: {
            physics: {
              analysis_family: "magnetic_frequency_domain",
              field_units: "dimensionless_delta_m",
              frequency_units: "Hz",
              normalization: "unit_l2",
              phase_convention: "exp_minus_i_omega_t",
            },
            schema_version: "frequency_domain_manifest.v1",
            stage_kind: "eigenmodes",
          },
          resource_key:
            "/v2/sessions/current/analysis/frequency-domain/manifest.v1",
          schema_version: "frequency_domain_manifest.v1",
          status: "ready",
        },
        schema_version: "frequency_domain_manifest.v1",
      });
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-frequency-domain",
    });

    const manifest = await api.analysis.frequencyDomain.manifestV1();

    expect(manifest.schema_version).toBe("frequency_domain_manifest.v1");
    expect(manifest.existing_frequency_response_namespace_preserved).toBe(true);
    expect(manifest.response.study_kind).toBe("frequency_response");
    expect(manifest.response.status).toBe("ok");
    expect(manifest.response.driven_response_available).toBe(true);
    expect(manifest.response.floquet_response_available).toBe(false);
    expect(manifest.response.gpu_available).toBe(false);
    expect(manifest.eigenmodes.study_kind).toBe("eigenmodes");
    expect(manifest.result_manifest?.payload).toMatchObject({
      physics: {
        analysis_family: "magnetic_frequency_domain",
        field_units: "dimensionless_delta_m",
        frequency_units: "Hz",
        normalization: "unit_l2",
        phase_convention: "exp_minus_i_omega_t",
      },
    });
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/manifest.v1",
    );
    expect(observedInit?.method).toBe("GET");
    expect(new Headers(observedInit?.headers).get("x-request-id")).toBe(
      "req-frequency-domain",
    );
  });

  it("loads object topological charge through the analysis extensions facade", async () => {
    let observedInit: RequestInit | undefined;
    let observedUrl = "";
    const fetchImpl = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      observedUrl = String(url);
      observedInit = init;
      return jsonResponse({
        charge: null,
        computed_at_unix_ms: 0,
        domain_generation_id: null,
        field_revision: null,
        integer_error: null,
        mesh_generation_id: null,
        mesh_revision: null,
        method: "berg_luescher",
        nearest_integer: null,
        object_id: "permalloy_layer",
        plane: "auto",
        polarity: null,
        quantity_id: "m",
        revision: 1,
        sample_count: 0,
        sample_grid: null,
        sample_topology: null,
        layer_samples: [],
        status: "no_current_magnetization",
        valid_sample_count: 0,
        warnings: [],
      });
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-topological-charge",
    });

    const resource = await api.analysis.extensions.objects.topologicalCharge(
      "permalloy_layer",
      { plane: "xy", support: "layer_profile", profile_samples: 17 },
    );

    expect(resource.status).toBe("no_current_magnetization");
    expect(resource.object_id).toBe("permalloy_layer");
    const observed = new URL(observedUrl);
    expect(`${observed.origin}${observed.pathname}`).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/analysis/extensions/objects/permalloy_layer/topological-charge",
    );
    expect(Object.fromEntries(observed.searchParams.entries())).toEqual({
      plane: "xy",
      support: "layer_profile",
      profile_samples: "17",
    });
    expect(observedInit?.method).toBe("GET");
    expect(new Headers(observedInit?.headers).get("x-request-id")).toBe(
      "req-topological-charge",
    );
  });

  it("posts dual-pass MFM lift-scan requests through the analysis extensions facade", async () => {
    let observedUrl = "";
    let observedInit: RequestInit | undefined;
    const fetchImpl = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      observedUrl = String(url);
      observedInit = init;
      return jsonResponse({
        schema_version: "mfm_lift_scan.v1",
        status: "ready",
        object_id: "cgt_wrinkle",
        nx: 4,
        ny: 1,
        scan_points_m: [[0, 0, 50e-9]],
        Hz_Apm: [120],
        dHz_dz: [-3e9],
        d2Hz_dz2: [5e16],
        dFz_dz: [6.2e-6],
        phase_rad: [-0.0062],
        phase_deg: [-0.355],
        lift_m: 40e-9,
        top_surface_z_m: [10e-9],
        tip_spec: {
          tip_moment_Am2: [0, 0, 1e-16],
          tip_moment_vector_Am2: [0, 0, 1e-16],
          tip_monopole_Am: 0,
          cantilever_q_over_k: 1e3,
        },
        pbc_periods_m: [null, 200e-9],
        pbc_images: [0, 2],
        source_kind: "fem_element",
        source_count: 100,
        active_source_count: 80,
        phase_peak_to_peak_rad: 0.01,
        phase_peak_to_peak_deg: 0.573,
        min_clearance_m: 40e-9,
        airbox_cross_check: null,
        field_revision: 3,
        scene_revision: 5,
        computed_at_unix_ms: 1700000000000,
        warnings: [],
      });
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-mfm-lift-scan",
    });

    const res = await api.analysis.extensions.mfmLiftScan({
      object_id: "cgt_wrinkle",
      lift_m: 40e-9,
      tip_moment_Am2: [0, 0, 1e-16],
      tip_monopole_Am: 0,
      cantilever_q_over_k: 1e3,
      nx: 4,
      ny: 1,
      pbc_images: [0, 2],
    });

    expect(res.status).toBe("ready");
    expect(res.phase_peak_to_peak_deg).toBeCloseTo(0.573);
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/analysis/extensions/mfm-lift-scan",
    );
    expect(observedInit?.method).toBe("POST");
    const decodedBody =
      observedInit?.body instanceof ArrayBuffer
        ? new TextDecoder().decode(new Uint8Array(observedInit.body))
        : ArrayBuffer.isView(observedInit?.body)
          ? new TextDecoder().decode(observedInit.body)
          : String(observedInit?.body ?? "");
    expect(JSON.parse(decodedBody)).toMatchObject({
      object_id: "cgt_wrinkle",
      lift_m: 40e-9,
      tip_moment_Am2: [0, 0, 1e-16],
    });
    expect(new Headers(observedInit?.headers).get("x-request-id")).toBe(
      "req-mfm-lift-scan",
    );
  });

  it("loads frequency-domain artifact resources through the analysis facade", async () => {
    const observedUrls: string[] = [];
    const fetchImpl = vi.fn(async (url: RequestInfo | URL) => {
      const target = String(url);
      observedUrls.push(target);
      if (target.endsWith("/response/progress.v1")) {
        return jsonResponse({
          completed_frequency_points: 1,
          current_frequency_hz: 1e9,
          latest_artifact_manifest_path: null,
          missing_reason: null,
          partial_artifacts_available: true,
          schema_version: "frequency_domain_sweep_progress.v1",
          state: "completed",
          status: "ready",
          total_frequency_points: 2,
          written_frequency_point_artifacts: 1,
        });
      }
      if (target.endsWith("/response/cancel-requested.v1")) {
        return jsonResponse({
          completed_frequency_points: 1,
          current_frequency_hz: 1e9,
          latest_artifact_manifest_path: "response/artifact_manifest.json",
          missing_reason: null,
          partial_artifacts_available: true,
          progress_json:
            '{"schema_version":"frequency_domain_sweep_progress.v1","state":"cancel_requested"}',
          schema_version: "frequency_domain_sweep_progress.v1",
          state: "cancel_requested",
          status: "cancel_requested",
          total_frequency_points: 2,
          written_frequency_point_artifacts: 1,
        });
      }
      if (target.endsWith("/response/field/7/meta")) {
        return jsonResponse({
          artifact_path: "response/field_payloads/frequency_0007/vector_xyz.bin",
          available_views: [
            "complex",
            "real",
            "imag",
            "amplitude",
            "phase",
            "phase_rotated_real",
          ],
          binary_layout: "complex_f64_pairs_little_endian",
          complex_pair_count: 6,
          component_basis: "global_xyz",
          component_count: 3,
          components: ["x", "y", "z"],
          default_phase_rad: 0,
          default_view: "phase_rotated_real",
          field_id: "analysis:frequency-response:frequency-0007",
          missing_reason: null,
          payload_encoding: "f64_interleaved_real_imag_xyz",
          payload_value_count: 12,
          quantity: "delta_m",
          resource_key:
            "/v2/sessions/current/data/fields/analysis:frequency-response:frequency-0007/samples/vector?view=phase_rotated_real&phase_rad=0",
          schema_version: "frequency_domain_response_field.v1",
          source_family: "analysis/frequency-response",
          status: "ready",
          tangent_component_basis: "local_tangent_frame",
          tangent_component_count: 2,
          tangent_components: ["tangent_e1", "tangent_e2"],
          tangent_complex_pair_count: 4,
          tangent_field_payload_path:
            "response/field_payloads/frequency_0007/vector.bin",
          tangent_payload_encoding: "f64_interleaved_real_imag_tangent",
          tangent_payload_value_count: 8,
          tangent_value_kind: "complex_tangent_vector",
          value_kind: "complex_spatial_vector",
        });
      }
      return jsonResponse({
        artifact_path: "response/magnetic_response_sweep.v2.json",
        missing_reason: null,
        payload: { schema_version: "magnetic_response_sweep.v2" },
        resource_key:
          "/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep",
        schema_version: "frequency_domain_response_sweep_resource.v1",
        status: "ready",
      });
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-frequency-domain-artifact",
    });

    const sweep = await api.analysis.frequencyDomain.responseMagneticSweep();
    await api.analysis.frequencyDomain.responseFrequencyPoint(7);
    const fieldMeta = await api.analysis.frequencyDomain.responseFieldMeta(7);
    const cancelRequested =
      await api.analysis.frequencyDomain.responseCancelRequestedV1();
    const progress = await api.analysis.frequencyDomain.responseProgressV1();

    expect(sweep.status).toBe("ready");
    expect(fieldMeta.default_view).toBe("phase_rotated_real");
    expect(fieldMeta.default_phase_rad).toBe(0);
    expect(fieldMeta.value_kind).toBe("complex_spatial_vector");
    expect(fieldMeta.component_basis).toBe("global_xyz");
    expect(fieldMeta.component_count).toBe(3);
    expect(fieldMeta.components).toEqual(["x", "y", "z"]);
    expect(fieldMeta.payload_encoding).toBe("f64_interleaved_real_imag_xyz");
    expect(fieldMeta.binary_layout).toBe("complex_f64_pairs_little_endian");
    expect(fieldMeta.complex_pair_count).toBe(6);
    expect(fieldMeta.payload_value_count).toBe(12);
    expect(fieldMeta.tangent_field_payload_path).toBe(
      "response/field_payloads/frequency_0007/vector.bin",
    );
    expect(fieldMeta.tangent_payload_encoding).toBe(
      "f64_interleaved_real_imag_tangent",
    );
    expect(fieldMeta.tangent_value_kind).toBe("complex_tangent_vector");
    expect(fieldMeta.tangent_component_basis).toBe("local_tangent_frame");
    expect(fieldMeta.tangent_component_count).toBe(2);
    expect(fieldMeta.tangent_components).toEqual(["tangent_e1", "tangent_e2"]);
    expect(fieldMeta.tangent_complex_pair_count).toBe(4);
    expect(fieldMeta.tangent_payload_value_count).toBe(8);
    expect(fieldMeta.available_views).toContain("complex");
    expect(cancelRequested.status).toBe("cancel_requested");
    expect(progress.completed_frequency_points).toBe(1);
    expect(observedUrls).toEqual([
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/response/frequency-points/7",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/response/field/7/meta",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/response/cancel-requested.v1",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/response/progress.v1",
    ]);
  });

  it("preserves frequency-response namespace aliases for v2 response resources", async () => {
    const observedUrls: string[] = [];
    const fetchImpl = vi.fn(async (url: RequestInfo | URL) => {
      const target = String(url);
      observedUrls.push(target);
      if (target.endsWith("/response/field/4/meta")) {
        return jsonResponse({
          artifact_path: "response/field_payloads/frequency_0004/vector_xyz.bin",
          available_views: ["real", "imag", "phase_rotated_real"],
          binary_layout: "complex_f64_pairs_little_endian",
          complex_pair_count: 2,
          component_basis: "global_xyz",
          component_count: 3,
          components: ["x", "y", "z"],
          default_phase_rad: 0,
          default_view: "phase_rotated_real",
          field_id: "analysis:frequency-response:frequency-0004",
          missing_reason: null,
          payload_encoding: "f64_interleaved_real_imag_xyz",
          payload_value_count: 6,
          quantity: "delta_m",
          resource_key:
            "/v2/sessions/current/data/fields/analysis:frequency-response:frequency-0004/samples/vector?view=phase_rotated_real&phase_rad=0",
          schema_version: "frequency_domain_response_field.v1",
          source_family: "analysis/frequency-response",
          status: "ready",
          tangent_component_basis: "local_tangent_frame",
          tangent_component_count: 2,
          tangent_components: ["tangent_e1", "tangent_e2"],
          tangent_complex_pair_count: 2,
          tangent_field_payload_path:
            "response/field_payloads/frequency_0004/vector.bin",
          tangent_payload_encoding: "f64_interleaved_real_imag_tangent",
          tangent_payload_value_count: 4,
          tangent_value_kind: "complex_tangent_vector",
          value_kind: "complex_spatial_vector",
        });
      }
      return jsonResponse({
        artifact_path: "response/magnetic_response_sweep.v2.json",
        missing_reason: null,
        payload: { schema_version: "magnetic_response_sweep.v2" },
        resource_key:
          "/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep",
        schema_version: "frequency_domain_response_sweep_resource.v1",
        status: "ready",
      });
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-frequency-response-v2",
    });

    await api.analysis.frequencyResponse.magneticSweepV2();
    await api.analysis.frequencyResponse.frequencyPoint(4);
    const responseMeta = await api.analysis.frequencyResponse.fieldMeta(4);

    expect(responseMeta.component_basis).toBe("global_xyz");
    expect(responseMeta.components).toEqual(["x", "y", "z"]);
    expect(responseMeta.tangent_component_basis).toBe("local_tangent_frame");
    expect(responseMeta.tangent_components).toEqual(["tangent_e1", "tangent_e2"]);

    expect(observedUrls).toEqual([
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/response/frequency-points/4",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/response/field/4/meta",
    ]);
  });

  it("loads modal eigen artifacts through the canonical frequency-domain family", async () => {
    const observedUrls: string[] = [];
    const fetchImpl = vi.fn(async (url: RequestInfo | URL) => {
      const target = String(url);
      observedUrls.push(target);
      if (target.endsWith("/eigen/dispersion")) {
        return jsonResponse({
          artifact_path: "eigen/dispersion.csv",
          missing_reason: null,
          payload: "sample_index,path_s_rad_per_m,mode_index,frequency_hz\n",
          resource_key:
            "/v2/sessions/current/analysis/frequency-domain/eigen/dispersion",
          schema_version: "frequency_domain_text_artifact.v1",
          status: "ready",
        });
      }
      if (target.endsWith("/eigen/mode-field/1/2/meta")) {
        return jsonResponse({
          artifact_path: "eigen/mode_fields/sample_0001/mode_0002/vector.bin",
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
          complex_pair_count: 3,
          component_basis: "global_xyz",
          component_count: 3,
          components: ["x", "y", "z"],
          default_phase_rad: 0,
          default_view: "phase_rotated_real",
          field_id: "analysis:eigen:sample-0001:mode-0002",
          missing_reason: null,
          payload_encoding: "f64_interleaved_real_imag_xyz",
          payload_value_count: 6,
          quantity: "delta_m",
          resource_key:
            "/v2/sessions/current/data/fields/analysis:eigen:sample-0001:mode-0002/samples/vector?view=phase_rotated_real&phase_rad=0",
          schema_version: "frequency_domain_eigen_field.v1",
          source_family: "analysis/eigen",
          status: "ready",
          value_kind: "complex_spatial_vector",
        });
      }
      if (target.endsWith("/analysis/frequency-domain/eigen/modes/1/2")) {
        return jsonResponse({
          artifact_path: "eigen/modes/sample_0001/mode_0002.json",
          payload: {
            branch_id: "branch-0",
            field_id: "analysis:eigen:sample-0001:mode-0002",
            frequency_hz: 3.2e9,
            raw_mode_index: 2,
            sample_index: 1,
            schema_version: "eigen_mode.v2",
          },
          resource_key:
            "/v2/sessions/current/analysis/frequency-domain/eigen/modes/1/2",
          schema_version: "frequency_domain_eigen_artifact.v1",
          status: "ready",
        });
      }
      return jsonResponse({
        artifact_path: "eigen/spectrum.v2.json",
        missing_reason: null,
        payload: { schema_version: "eigen_spectrum.v2" },
        resource_key:
          "/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v2",
        schema_version: "frequency_domain_eigen_artifact.v1",
        status: "ready",
      });
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-eigen",
    });

    await api.analysis.eigen.eigenSpectrumV2();
    await api.analysis.eigen.eigenBranchesV2();
    await api.analysis.eigen.eigenDiagnosticsV2();
    await api.analysis.eigen.eigenDispersion();
    const mode = await api.analysis.frequencyDomain.eigenMode(1, 2);
    const modeMeta = await api.analysis.eigen.eigenModeFieldMeta(1, 2);
    await api.analysis.frequencyDomain.eigenSpectrumV2();

    expect(mode.payload).toMatchObject({
      field_id: "analysis:eigen:sample-0001:mode-0002",
      schema_version: "eigen_mode.v2",
    });
    expect(modeMeta.value_kind).toBe("complex_spatial_vector");
    expect(modeMeta.component_basis).toBe("global_xyz");
    expect(modeMeta.component_count).toBe(3);
    expect(modeMeta.payload_encoding).toBe("f64_interleaved_real_imag_xyz");
    expect(modeMeta.binary_layout).toBe("complex_f64_pairs_little_endian");
    expect(modeMeta.complex_pair_count).toBe(3);
    expect(modeMeta.payload_value_count).toBe(6);
    expect(modeMeta.available_views).toContain("complex");
    expect(modeMeta.available_views).toContain("abs");
    expect(observedUrls).toEqual([
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v2",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/eigen/branches.v2",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/eigen/diagnostics.v2",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/eigen/dispersion",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/eigen/modes/1/2",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/eigen/mode-field/1/2/meta",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v2",
    ]);
  });

  it("loads hysteresis analysis resources through the analysis facade", async () => {
    const observedUrls: string[] = [];
    const observedMethods: Array<string | undefined> = [];
    const observedBodies: Array<BodyInit | null | undefined> = [];
    const fetchImpl = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      observedUrls.push(String(url));
      observedMethods.push(init?.method);
      observedBodies.push(init?.body);
      const target = String(url);
      if (target.endsWith("/metrics")) {
        return jsonResponse({
          metrics: {
            H_c: null,
            H_c_minus: null,
            H_c_plus: null,
            H_eb: null,
            M_r_minus: null,
            M_r_plus: null,
            loop_area: 0,
            magnetization_average_weighting: "uniform_sample_average",
            saturation_preparation_field_mT: null,
            saturation_status: "not_available",
          },
          revision: 12,
          stage_id: "stage 1",
          stage_index: 1,
        });
      }
      if (target.endsWith("/saturation")) {
        return jsonResponse({
          revision: 12,
          saturation: {
            direction: 1,
            max_probe_field_mT: 300,
            points: [],
            preparation_field_mT: null,
            reason: "not run",
            status: "not_available",
            susceptibility_threshold: 0.001,
            transverse_threshold: 0.01,
          },
          stage_id: "stage 1",
          stage_index: 1,
        });
      }
      if (target.endsWith("/adaptive-refinement")) {
        return jsonResponse({
          adaptive_refinement: {
            candidates: [],
            enabled: true,
            kind: "adaptive_refinement",
            max_insertions_per_pass: 0,
            max_passes: 0,
            points: [],
            settle_trace: [],
            source_point_count: 0,
            status: "computed",
          },
          revision: 12,
          stage_id: "stage 1",
          stage_index: 1,
        });
      }
      if (target.endsWith("/branches")) {
        return jsonResponse({
          branches: [],
          revision: 12,
          stage_id: "stage 1",
          stage_index: 1,
        });
      }
      if (target.endsWith("/steps/7")) {
        return jsonResponse({
          field_value_mT: 10,
          m_avg: [1, 0, 0],
          m_ip: 1,
          m_oop: 0,
          m_parallel: 1,
          point_id: 7,
          snapshot_id: "hysteresis_point_007",
          status: "completed",
        });
      }
      if (target.endsWith("/bookmarks")) {
        return jsonResponse({
          bookmarks: [],
          revision: 12,
          stage_id: "stage 1",
          stage_index: 1,
        });
      }
      if (target.endsWith("/minor-loops")) {
        return jsonResponse({
          minor_loops: [],
          revision: 12,
          stage_id: "stage 1",
          stage_index: 1,
        });
      }
      if (target.endsWith("/reversal-fields")) {
        return jsonResponse({
          reversal_fields: [],
          revision: 12,
          stage_id: "stage 1",
          stage_index: 1,
        });
      }
      if (target.includes("/analysis/hysteresis/") && target.endsWith("/points")) {
        return jsonResponse({
          points: [],
          revision: 12,
          stage_id: "stage 1",
          stage_index: 1,
        });
      }
      if (
        target.includes("/analysis/hysteresis/") &&
        target.endsWith("/settle-trace") &&
        !target.includes("/steps/")
      ) {
        return jsonResponse({
          revision: 12,
          settle_trace: [],
          stage_id: "stage 1",
          stage_index: 1,
        });
      }
      return jsonResponse([]);
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-hyst",
    });

    await api.analysis.hysteresis.points("stage 1");
    await api.analysis.hysteresis.metrics("stage 1");
    await api.analysis.hysteresis.saturation("stage 1");
    await api.analysis.hysteresis.adaptiveRefinement("stage 1");
    await api.analysis.hysteresis.branches("stage 1");
    await api.analysis.hysteresis.bookmarks("stage 1");
    await api.analysis.hysteresis.bookmarkPoint("stage 1", { point_id: 7 });
    await api.analysis.hysteresis.family("stage 1");
    await api.analysis.hysteresis.familyVariantPoints("stage 1", "theta 90");
    await api.analysis.hysteresis.minorLoops("stage 1");
    await api.analysis.hysteresis.reversalFields("stage 1");
    await api.analysis.hysteresis.point("stage 1", 7);
    await api.analysis.hysteresis.stageSettleTrace("stage 1");
    await api.analysis.hysteresis.settleTrace("stage 1", 7);

    expect(observedMethods).toEqual([
      "GET",
      "GET",
      "GET",
      "GET",
      "GET",
      "GET",
      "POST",
      "GET",
      "GET",
      "GET",
      "GET",
      "GET",
      "GET",
      "GET",
    ]);
    expect(observedUrls).toEqual([
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis/stage%201/points",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis/stage%201/metrics",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis/stage%201/saturation",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis/stage%201/adaptive-refinement",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis/stage%201/branches",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis/stage%201/bookmarks",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis/stage%201/bookmarks",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis-family/stage%201",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis-family/stage%201/variants/theta%2090/points",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis/stage%201/minor-loops",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis/stage%201/reversal-fields",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis/stage%201/steps/7",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis/stage%201/settle-trace",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/hysteresis/stage%201/steps/7/settle-trace",
    ]);
    const postBody = observedBodies[6];
    expect(
      postBody instanceof ArrayBuffer
        ? new TextDecoder().decode(postBody)
        : postBody,
    ).toBe(JSON.stringify({ point_id: 7 }));
  });

  it("loads hysteresis stage resources through the simulation stage facade", async () => {
    const observedMethods: string[] = [];
    const observedUrls: string[] = [];
    const fetchImpl = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      observedMethods.push(init?.method ?? "GET");
      observedUrls.push(String(url));
      return jsonResponse({
        active: true,
        current_field_mT: 25,
        current_point_index: 4,
        current_settle_step_index: 1,
        current_settle_step_kind: "minimize",
        current_settle_step_method: "projected_gradient_bb",
        revision: 11,
        stage_id: "stage 1",
        stage_index: 1,
        stage_kind: "hysteresis",
        status: "running",
      });
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-hyst-progress",
    });

    await api.simulation.stages.hysteresis.plan("stage 1");
    await api.simulation.stages.hysteresis.protocol("stage 1");
    await api.simulation.stages.hysteresis.saturation("stage 1");
    await api.simulation.stages.hysteresis.orientation("stage 1");
    await api.simulation.stages.hysteresis.settlePipeline("stage 1");
    await api.simulation.stages.hysteresis.executionTree("stage 1", {
      after: 3,
      before: 2,
      include_bookmarks: true,
      include_snapshots: true,
      include_warnings: true,
      window: "active",
    });
    await api.simulation.stages.hysteresis.progress("stage 1");

    expect(observedMethods).toEqual(Array(7).fill("GET"));
    expect(observedUrls).toEqual([
      "http://127.0.0.1:8765/v2/sessions/current/simulation/stages/stage%201/hysteresis/plan",
      "http://127.0.0.1:8765/v2/sessions/current/simulation/stages/stage%201/hysteresis/protocol",
      "http://127.0.0.1:8765/v2/sessions/current/simulation/stages/stage%201/hysteresis/saturation",
      "http://127.0.0.1:8765/v2/sessions/current/simulation/stages/stage%201/hysteresis/orientation",
      "http://127.0.0.1:8765/v2/sessions/current/simulation/stages/stage%201/hysteresis/settle-pipeline",
      "http://127.0.0.1:8765/v2/sessions/current/simulation/stages/stage%201/hysteresis/execution-tree?after=3&before=2&include_bookmarks=true&include_snapshots=true&include_warnings=true&window=active",
      "http://127.0.0.1:8765/v2/sessions/current/simulation/stages/stage%201/hysteresis/progress",
    ]);
  });

  it("loads the field catalog through the v2 data facade", async () => {
    let observedInit: RequestInit | undefined;
    let observedUrl = "";
    const fetchImpl = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      observedUrl = String(url);
      observedInit = init;
      return jsonResponse({
        domain_generation_id: 3,
        quantities: [
          {
            available: true,
            components: 3,
            domain_generation_id: 3,
            field_revision: 8,
            kind: "vector",
            label: "Magnetization",
            location: "nodes",
            quantity_id: "m",
            unit: "A/m",
          },
        ],
        revision: 11,
      });
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-fields",
    });

    const catalog = await api.data.fields.catalog();

    expect(catalog.revision).toBe(11);
    expect(catalog.quantities[0]?.field_revision).toBe(8);
    const headers = new Headers(observedInit?.headers);
    expect(observedUrl).toBe("http://127.0.0.1:8765/v2/sessions/current/data/fields");
    expect(observedInit?.method).toBe("GET");
    expect(headers.get("x-request-id")).toBe("req-fields");
  });

  it("queries target-scoped field availability through the v2 data facade", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return jsonResponse({
          carrier_id: null,
          generation: "generation-4",
          materialized: false,
          pending: true,
          quantity_id: "H_demag",
          reason_code: "field_materialization_pending",
          revision: null,
          scope_id: "airbox",
          scope_kind: "airbox",
          state: "materializing",
          supported: true,
          target_id: "airbox",
        });
      },
    });

    const availability = await api.data.fields.availability("H_demag", {
      owner_object_id: "body-a",
      scope_id: "airbox",
      scope_kind: "airbox",
      target_id: "airbox",
    });

    expect(availability).toMatchObject({
      pending: true,
      reason_code: "field_materialization_pending",
      state: "materializing",
    });
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/fields/H_demag/availability?target_id=airbox&scope_kind=airbox&scope_id=airbox&owner_object_id=body-a",
    );
    expectTypeOf(api.data.fields.availability)
      .parameter(1)
      .toEqualTypeOf<FieldAvailabilityQuery | undefined>();
  });

  it("queries quantity capabilities separately from the field payload cache", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return jsonResponse({
          schema_version: "quantities.v2",
          quantities: [
            {
              capability_state: "supported",
              description: "Demagnetization field",
              domain: "full_domain",
              id: "H_demag",
              interactive_preview: true,
              label: "Demag field",
              location: "node",
              materializable: true,
              materialization_state: "unmaterialized",
              n_comp: 3,
              normalization_hint: "max_abs",
              shape: "vector_field",
              supports_export: true,
              supports_history: false,
              supports_preview_2d: true,
              supports_preview_3d: true,
              unit: "A/m",
            },
          ],
        });
      },
    });

    const catalog = await api.data.quantities.catalog();

    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/quantities",
    );
    expect(catalog.quantities[0]).toMatchObject({
      capability_state: "supported",
      id: "H_demag",
      materialization_state: "unmaterialized",
      materializable: true,
    });
  });

  it("queries scoped field metadata through the v2 data facade", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return jsonResponse({
          components: 3,
          domain_generation_id: 3,
          field_revision: 8,
          kind: "vector",
          label: "Magnetization",
          location: "nodes",
          quantity_id: "m",
          stats: { max: 0.4, mean: 0.1, min: -0.2 },
          unit: "",
        });
      },
    });

    const meta = await api.data.fields.meta("m", {
      component: "y",
      scope_id: "film",
      scope_kind: "object",
      snapshot_id: "hysteresis-stage-1-point-4",
      stage_id: "hysteresis-1",
    });

    expect(meta.stats?.min).toBe(-0.2);
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/fields/m/meta?component=y&scope_id=film&scope_kind=object&snapshot_id=hysteresis-stage-1-point-4&stage_id=hysteresis-1",
    );
  });

  it("preserves an owner-qualified FEM region field metadata query", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return jsonResponse({
          components: 3,
          domain_generation_id: 3,
          field_revision: 8,
          kind: "vector",
          label: "Magnetization",
          location: "nodes",
          quantity_id: "m",
          stats: { max: 0.4, mean: 0.1, min: -0.2 },
          unit: "",
        });
      },
    });

    await api.data.fields.meta("m", {
      component: "magnitude",
      owner_object_id: "body-b",
      scope_id: "shared",
      scope_kind: "region",
    });

    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/fields/m/meta?component=magnitude&owner_object_id=body-b&scope_id=shared&scope_kind=region",
    );
  });

  it("materializes missing field metadata on demand before retrying", async () => {
    const calls: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    let metaRequests = 0;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        calls.push({
          body: init?.body,
          method: init?.method,
          url: String(url),
        });
        const requestUrl = String(url);
        if (requestUrl.endsWith("/v2/sessions/current/model/geometry/validation")) {
          return jsonResponse({ dirty: false, scene_revision: 1 });
        }
        if (requestUrl.endsWith("/v2/sessions/current/status")) {
          return jsonResponse({
            resources: { mesh_revision: 1, mesh_build_revision: 1 },
          });
        }
        if (requestUrl.endsWith("/v2/sessions/current/simulation/commands")) {
          return jsonResponse({
            accepted: true,
            command_id: "cmd-fields",
            error: null,
          });
        }
        if (requestUrl.includes("/v2/sessions/current/data/fields/H_demag/meta")) {
          metaRequests += 1;
          if (metaRequests === 1) {
            return jsonResponse(
              { message: "field 'H_demag' not available in memory" },
              { status: 404 },
            );
          }
          return jsonResponse({
            components: 3,
            domain_generation_id: 4,
            field_revision: 12,
            kind: "vector",
            label: "Demagnetizing field",
            location: "cells",
            quantity_id: "H_demag",
            stats: { max: 0.2, mean: 0.01, min: -0.3 },
            unit: "A/m",
          });
        }
        throw new Error(`Unexpected request ${requestUrl}`);
      },
    });

    const meta = await api.data.fields.meta("H_demag", {
      component: "z",
      scope_id: "periodic_antidot_film",
      scope_kind: "object",
    });

    expect(meta.stats?.min).toBe(-0.3);
    expect(metaRequests).toBe(2);
    const commandCall = calls.find((call) =>
      call.url.endsWith("/v2/sessions/current/simulation/commands"),
    );
    expect(commandCall?.method).toBe("POST");
    expect(parseRequestJsonBody(commandCall?.body)).toMatchObject({
      kind: "compute_fields",
      reason: "field_on_demand",
      target: { kind: "study" },
    });
  });

  it("coalesces field materialization per session scope without changing resource URLs", async () => {
    let commandRequests = 0;
    let twoCommandsStartedResolve: (() => void) | null = null;
    const twoCommandsStarted = new Promise<void>((resolve) => {
      twoCommandsStartedResolve = resolve;
    });
    let releaseCommands!: () => void;
    let commandsReleased = false;
    const commandGate = new Promise<void>((resolve) => {
      releaseCommands = () => {
        commandsReleased = true;
        resolve();
      };
    });
    const observedUrls: string[] = [];
    const freshnessScopes: Array<string | null> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        const requestUrl = String(url);
        observedUrls.push(requestUrl);
        if (requestUrl.endsWith("/v2/sessions/current/model/geometry/validation")) {
          freshnessScopes.push(new Headers(init?.headers).get("x-fullmag-session-scope"));
          return jsonResponse({ dirty: false, scene_revision: 1 });
        }
        if (requestUrl.endsWith("/v2/sessions/current/simulation/commands")) {
          commandRequests += 1;
          if (commandRequests >= 2) twoCommandsStartedResolve?.();
          await commandGate;
          return jsonResponse({
            accepted: true,
            command_id: `cmd-fields-${commandRequests}`,
            error: null,
          });
        }
        if (
          requestUrl.includes("/v2/sessions/current/data/fields/") &&
          /\/meta(?:\?|$)/.test(requestUrl)
        ) {
          if (!commandsReleased) {
            return jsonResponse(
              { message: "field not available in memory" },
              { status: 404 },
            );
          }
          const quantityId = requestUrl.includes("/fields/m/") ? "m" : "H_demag";
          return jsonResponse({
            components: 3,
            domain_generation_id: 4,
            field_revision: 12,
            kind: "vector",
            label: quantityId,
            location: "cells",
            quantity_id: quantityId,
            stats: { max: 0.2, mean: 0.01, min: -0.3 },
            unit: "A/m",
          });
        }
        throw new Error(`Unexpected request ${requestUrl}`);
      },
    });

    const sharedScope = "session=alpha&epoch=one";
    const first = api.data.fields.meta(
      "H_demag",
      { component: "full" },
      { sessionScopeKey: sharedScope },
    );
    const second = api.data.fields.meta(
      "m",
      { component: "full" },
      { sessionScopeKey: sharedScope },
    );
    const otherSession = api.data.fields.meta(
      "H_demag",
      { component: "full" },
      { sessionScopeKey: "session=beta&epoch=two" },
    );

    await Promise.race([
      twoCommandsStarted,
      new Promise<void>((resolve) => setTimeout(resolve, 1000)),
    ]);
    expect(commandRequests).toBe(2);
    expect(observedUrls.every((url) => !url.includes("sessionScopeKey"))).toBe(true);
    expect(new Set(freshnessScopes)).toEqual(new Set([sharedScope, "session=beta&epoch=two"]));
    releaseCommands();
    await Promise.all([first, second, otherSession]);
    expect(commandRequests).toBe(2);
  });

  it("normalizes object-prefixed field metadata scope ids for object scopes", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return jsonResponse({
          components: 3,
          domain_generation_id: 3,
          field_revision: 8,
          kind: "vector",
          label: "Magnetization",
          location: "nodes",
          quantity_id: "m",
          stats: { max: 1, mean: 0.5, min: 0 },
          unit: "",
        });
      },
    });

    await api.data.fields.meta("m", {
      component: "x",
      scope_id: "object:permalloy_layer",
      scope_kind: "object",
    });

    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/fields/m/meta?component=x&scope_id=permalloy_layer&scope_kind=object",
    );
  });

  it("normalizes object-prefixed field vector scope ids for object scopes", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return binaryResponse(makeFieldVectorBuffer());
      },
    });

    await api.data.fields.vector("m", {
      component: "full",
      scope_id: "object:permalloy_layer",
      scope_kind: "object",
    });

    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/fields/m/samples/vector?component=full&scope_id=permalloy_layer&scope_kind=object",
    );
  });

  it("serves prepared magnetization only from the requested observation frame", async () => {
    const source = { observation_frame_id: "prepared-frame-1", domain_generation_id: "domain-1" };
    for (const [responseFrame, responseDomain] of [
      ["prepared-frame-1", "domain-1"], ["later-frame", "domain-1"],
      [null, "domain-1"], ["prepared-frame-1", "other-domain"],
    ]) {
      let observedFrame: string | null = null;
      let observedDomain: string | null = null;
      const api = new ControlRoomApi({
        baseUrl: "http://127.0.0.1:8765",
        fetchImpl: async (url, init) => {
          observedFrame = new Headers(init?.headers).get("x-fullmag-expected-observation-frame-id");
          observedDomain = new URL(String(url)).searchParams.get("expected_generation_id");
          return binaryResponse(makeFieldVectorBuffer(), {
            headers: {
              ...(responseFrame ? { "x-fullmag-observation-frame-id": responseFrame } : {}),
              ...(responseDomain ? { "x-fullmag-domain-generation-id": responseDomain } : {}),
            },
          });
        },
      });
      const result = api.data.fields.preparedMagnetization(source);
      if (responseFrame === source.observation_frame_id && responseDomain === source.domain_generation_id) {
        await expect(result).resolves.toMatchObject({ status: "ready" });
      } else {
        await expect(result).rejects.toMatchObject({ status: 409 });
      }
      expect(observedFrame).toBe(source.observation_frame_id);
      expect(observedDomain).toBe(source.domain_generation_id);
    }
  });

  it("sends the artifact generation precondition and rejects missing or mismatched response headers", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return binaryResponse(makeFieldVectorBuffer(), {
          headers: {
            ...contractHeaders,
            "x-fullmag-artifact-generation-id": "publication-14",
          },
        });
      },
    });

    const result = await api.data.fields.vector("m", {
      expected_artifact_generation_id: "publication-14",
    });
    expect(observedUrl).toContain("expected_artifact_generation_id=publication-14");
    expect(result).toMatchObject({
      responseMetadata: { artifactGenerationId: "publication-14" },
      status: "ready",
    });

    for (const responseGenerationId of [null, "publication-stale"]) {
      const headers: Record<string, string> = { ...contractHeaders };
      if (responseGenerationId !== null) {
        headers["x-fullmag-artifact-generation-id"] = responseGenerationId;
      }
      const rejectingApi = new ControlRoomApi({
        baseUrl: "http://127.0.0.1:8765",
        fetchImpl: async () =>
          binaryResponse(makeFieldVectorBuffer(), { headers }),
      });
      await expect(
        rejectingApi.data.fields.vector("m", {
          expected_artifact_generation_id: "publication-14",
        }),
      ).rejects.toMatchObject({
        message: "Field vector artifact generation did not match the requested generation.",
        status: 409,
      });
    }
  });

  it.each([
    ["object", "object:film", "film"],
    ["region", "edge", "edge"],
    ["layer", "free_layer", "free_layer"],
  ] as const)(
    "sends typed FDM %s field scopes through the central field client",
    async (scopeKind, scopeId, expectedScopeId) => {
      let observedUrl = "";
      const api = new ControlRoomApi({
        baseUrl: "http://127.0.0.1:8765",
        fetchImpl: async (url) => {
          observedUrl = String(url);
          return binaryResponse(makeFieldVectorBuffer());
        },
      });

      await api.data.fields.fdmVector("m", {
        scope_id: scopeId,
        scope_kind: scopeKind,
      });

      expect(observedUrl).toBe(
        `http://127.0.0.1:8765/v2/sessions/current/data/fields/m/samples/vector?scope_id=${expectedScopeId}&scope_kind=${scopeKind}`,
      );
    },
  );

  it("exposes a closed typed FDM field-scope query", () => {
    const api = new ControlRoomApi();
    expectTypeOf(api.data.fields.fdmVector)
      .parameter(1)
      .toEqualTypeOf<FdmScopedFieldVectorQuery>();
  });

  it("allows a single-grid FDM airbox query without a scope id", () => {
    const query = {
      scope_kind: "airbox",
    } satisfies FdmSingleGridFieldVectorQuery;

    expect(query).toEqual({ scope_kind: "airbox" });
  });

  it("materializes missing field vectors on demand before retrying", async () => {
    const calls: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    let vectorRequests = 0;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        calls.push({
          body: init?.body,
          method: init?.method,
          url: String(url),
        });
        const requestUrl = String(url);
        if (requestUrl.endsWith("/v2/sessions/current/model/geometry/validation")) {
          return jsonResponse({ dirty: false, scene_revision: 1 });
        }
        if (requestUrl.endsWith("/v2/sessions/current/status")) {
          return jsonResponse({
            resources: { mesh_revision: 1, mesh_build_revision: 1 },
          });
        }
        if (requestUrl.endsWith("/v2/sessions/current/simulation/commands")) {
          return jsonResponse({
            accepted: true,
            command_id: "cmd-fields",
            error: null,
          });
        }
        if (
          requestUrl.includes(
            "/v2/sessions/current/data/fields/H_demag/samples/vector",
          )
        ) {
          vectorRequests += 1;
          if (vectorRequests === 1) {
            return new Response(null, {
              headers: contractHeaders,
              status: 204,
            });
          }
          return binaryResponse(makeFieldVectorBuffer(), {
            headers: { etag: '"field-1"', ...contractHeaders },
          });
        }
        if (requestUrl.includes("/v2/sessions/current/data/fields/H_demag/meta")) {
          return jsonResponse(
            { message: "field 'H_demag' not available in memory" },
            { status: 404 },
          );
        }
        if (requestUrl.endsWith("/v2/sessions/current/simulation/solver/status")) {
          return jsonResponse({ is_busy: false, runtime_state: "waiting_for_compute" });
        }
        throw new Error(`Unexpected request ${requestUrl}`);
      },
    });

    const result = await api.data.fields.vector("H_demag", {
      component: "full",
      scope_id: "periodic_antidot_film",
      scope_kind: "object",
    });

    expect(result.status).toBe("ready");
    expect(vectorRequests).toBe(2);
    const commandCall = calls.find((call) =>
      call.url.endsWith("/v2/sessions/current/simulation/commands"),
    );
    expect(commandCall?.method).toBe("POST");
    expect(parseRequestJsonBody(commandCall?.body)).toMatchObject({
      kind: "compute_fields",
      reason: "field_on_demand",
      target: { kind: "study" },
    });
  });

  it("does not enqueue field materialization while the authored mesh is stale", async () => {
    const calls: Array<{ method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        const requestUrl = String(url);
        calls.push({ method: init?.method, url: requestUrl });
        if (requestUrl.includes("/data/fields/H_demag/samples/vector")) {
          return new Response(null, { headers: contractHeaders, status: 204 });
        }
        if (requestUrl.includes("/data/fields/H_demag/meta")) {
          return jsonResponse(
            { message: "field 'H_demag' not available in memory" },
            { status: 404 },
          );
        }
        if (requestUrl.endsWith("/v2/sessions/current/simulation/solver/status")) {
          return jsonResponse({ is_busy: false, runtime_state: "waiting_for_compute" });
        }
        if (requestUrl.endsWith("/v2/sessions/current/model/geometry/validation")) {
          return jsonResponse({ dirty: true });
        }
        if (requestUrl.endsWith("/v2/sessions/current/status")) {
          return jsonResponse({
            resources: { mesh_revision: 2, mesh_build_revision: 1 },
          });
        }
        throw new Error(`Unexpected request ${requestUrl}`);
      },
    });

    await expect(
      api.data.fields.vector("H_demag", {
        component: "full",
        scope_id: "body",
        scope_kind: "part",
      }),
    ).resolves.toMatchObject({ status: "not-applicable" });
    expect(
      calls.filter(
        (call) =>
          call.method === "POST" &&
          call.url.endsWith("/v2/sessions/current/simulation/commands"),
      ),
    ).toHaveLength(0);
  });

  it("fails closed when mesh freshness validation is unavailable", async () => {
    const calls: Array<{ method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        const requestUrl = String(url);
        calls.push({ method: init?.method, url: requestUrl });
        if (requestUrl.includes("/data/fields/H_demag/samples/vector")) {
          return new Response(null, { headers: contractHeaders, status: 204 });
        }
        if (requestUrl.includes("/data/fields/H_demag/meta")) {
          return jsonResponse(
            { message: "field 'H_demag' not available in memory" },
            { status: 404 },
          );
        }
        if (requestUrl.endsWith("/v2/sessions/current/model/geometry/validation")) {
          throw new Error("validation unavailable");
        }
        if (requestUrl.endsWith("/v2/sessions/current/simulation/solver/status")) {
          return jsonResponse({ is_busy: false, runtime_state: "waiting_for_compute" });
        }
        throw new Error(`Unexpected request ${requestUrl}`);
      },
    });

    await expect(
      api.data.fields.vector("H_demag", {
        component: "full",
        scope_id: "body",
        scope_kind: "part",
      }),
    ).resolves.toMatchObject({ status: "not-applicable" });
    expect(
      calls.filter(
        (call) =>
          call.method === "POST" &&
          call.url.endsWith("/v2/sessions/current/simulation/commands"),
      ),
    ).toHaveLength(0);
  });

  it("retries a pending field vector without enqueueing a duplicate compute command", async () => {
    const calls: Array<{ method: string | undefined; url: string }> = [];
    let vectorRequests = 0;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      retryDelayMs: 0,
      fetchImpl: async (url, init) => {
        const requestUrl = String(url);
        calls.push({ method: init?.method, url: requestUrl });
        if (
          requestUrl.includes(
            "/v2/sessions/current/data/fields/H_demag/samples/vector",
          )
        ) {
          vectorRequests += 1;
          if (vectorRequests === 1) {
            return jsonResponse(
              {
                command_id: "cmd-fields",
                generation_id: "generation-3",
                quantity_id: "H_demag",
                reason_code: "field_materialization_pending",
                retry_after_ms: 0,
                scope_kind: "airbox",
                state: "pending",
              },
              { status: 202 },
            );
          }
          return binaryResponse(makeFieldVectorBuffer(), {
            headers: {
              "etag": '"field-3"',
              "x-fullmag-domain-generation-id": "generation-3",
              ...contractHeaders,
            },
          });
        }
        if (requestUrl.endsWith("/v2/sessions/current/simulation/commands")) {
          throw new Error("pending field must not enqueue compute_fields");
        }
        throw new Error(`Unexpected request ${requestUrl}`);
      },
    });

    const result = await api.data.fields.vector("H_demag", {
      component: "full",
      expected_carrier_revision: "7",
      expected_generation_id: "generation-3",
      scope_kind: "airbox",
    });

    expect(result.status).toBe("ready");
    expect(vectorRequests).toBe(2);
    expect(calls.every((call) => call.url.includes("expected_carrier_revision=7"))).toBe(
      true,
    );
    expect(
      calls.every((call) => call.url.includes("expected_generation_id=generation-3")),
    ).toBe(true);
    expect(
      calls.filter(
        (call) =>
          call.method === "POST" &&
          call.url.endsWith("/v2/sessions/current/simulation/commands"),
      ),
    ).toHaveLength(0);
  });

  it.each([404, 409] as const)(
    "does not retry or materialize a field vector after HTTP %s",
    async (status) => {
      const fetchImpl = vi.fn(async () =>
        jsonResponse(
          {
            code: status === 409 ? "stale_generation_id" : "field_not_found",
            message: status === 409 ? "stale generation" : "unknown scope",
          },
          { status },
        ),
      );
      const api = new ControlRoomApi({
        baseUrl: "http://127.0.0.1:8765",
        fetchImpl,
        retryDelayMs: 0,
      });

      await expect(
        api.data.fields.vector("H_demag", {
          expected_generation_id: "generation-3",
          scope_id: "unknown-scope",
          scope_kind: "airbox",
        }),
      ).rejects.toMatchObject({ status });
      expect(fetchImpl).toHaveBeenCalledTimes(1);
    },
  );

  it.each(["pending", "stale_complete", "error", "complete"] as const)(
    "returns a %s live-publisher miss for resource invalidation without enqueueing compute_fields",
    async (state) => {
      const calls: Array<{ method: string | undefined; url: string }> = [];
      let vectorRequests = 0;
      const api = new ControlRoomApi({
        baseUrl: "http://127.0.0.1:8765",
        fetchImpl: async (url, init) => {
          calls.push({ method: init?.method, url: String(url) });
          const requestUrl = String(url);
          if (
            requestUrl.includes(
              "/v2/sessions/current/data/fields/H_demag/samples/vector",
            )
          ) {
            vectorRequests += 1;
            if (vectorRequests === 1) {
              return new Response(null, {
                headers: contractHeaders,
                status: 204,
              });
            }
            return binaryResponse(makeFieldVectorBuffer(), {
              headers: { etag: '"field-live"', ...contractHeaders },
            });
          }
          if (requestUrl.includes("/v2/sessions/current/data/fields/H_demag/meta")) {
            return jsonResponse({ state });
          }
          throw new Error(`Unexpected request ${requestUrl}`);
        },
      });

      const result = await api.data.fields.vector("H_demag", {
        component: "full",
        scope_id: "body",
        scope_kind: "part",
      });

      expect(result.status).toBe("not-applicable");
      expect(vectorRequests).toBe(1);
      expect(
        calls.filter((call) =>
          call.url.endsWith("/v2/sessions/current/simulation/commands"),
        ),
      ).toHaveLength(0);
    },
  );

  it.each([404, 200] as const)(
    "leaves a not-yet-published field to an active solver after metadata HTTP %s",
    async (metadataStatus) => {
      const calls: Array<{ method: string | undefined; url: string }> = [];
      const api = new ControlRoomApi({
        baseUrl: "http://127.0.0.1:8765",
        fetchImpl: async (url, init) => {
          const requestUrl = String(url);
          calls.push({ method: init?.method, url: requestUrl });
          if (requestUrl.includes("/data/fields/H_demag/samples/vector")) {
            return new Response(null, { headers: contractHeaders, status: 204 });
          }
          if (requestUrl.includes("/data/fields/H_demag/meta")) {
            return metadataStatus === 200
              ? jsonResponse({ state: "unmaterialized", materialization_reason_code: "field_unmaterialized" })
              : jsonResponse({ message: "field 'H_demag' not available in memory" }, { status: 404 });
          }
          if (requestUrl.endsWith("/v2/sessions/current/simulation/solver/status")) {
            return jsonResponse({ is_busy: true, runtime_state: "running" });
          }
          if (requestUrl.endsWith("/v2/sessions/current/model/geometry/validation")) {
            return jsonResponse({ dirty: false, scene_revision: 1 });
          }
          throw new Error(`Unexpected request ${requestUrl}`);
        },
      });

      await expect(
        api.data.fields.vector("H_demag", {
          component: "full",
          scope_id: "body",
          scope_kind: "part",
        }),
      ).resolves.toMatchObject({ status: "not-applicable" });
      expect(calls.some((call) => call.url.endsWith("/simulation/solver/status"))).toBe(true);
      expect(
        calls.filter(
          (call) =>
            call.method === "POST" &&
            call.url.endsWith("/v2/sessions/current/simulation/commands"),
        ),
      ).toHaveLength(0);
    },
  );

  it("loads scalar windows through the v2 data facade", async () => {
    let observedUrl = "";
    const fetchImpl = vi.fn(async (url: RequestInfo | URL) => {
      observedUrl = String(url);
      return jsonResponse({
        columns: ["step", "time", "e_total"],
        returned_rows: 1,
        revision: 12,
        rows: [[4, 2.5e-9, 15]],
        total_rows: 8,
      });
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-scalars",
    });

    const window = await api.data.scalars.window({
      columns: ["time", "e_total"],
      limit: 50,
      sinceRevision: 10,
      tail: true,
    });

    expect(window.revision).toBe(12);
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/scalars?columns=time%2Ce_total&limit=50&since_revision=10&tail=true",
    );
  });

  it("loads table row windows through the v2 data facade", async () => {
    let observedUrl = "";
    const fetchImpl = vi.fn(async (url: RequestInfo | URL) => {
      observedUrl = String(url);
      return jsonResponse({
        columns: [
          {
            column_id: "step",
            component: null,
            dimension: "count",
            label: "step",
            quantity_id: "step",
            reduction: null,
            unit: "1",
            value_type: "integer",
          },
          {
            column_id: "t",
            component: null,
            dimension: "time",
            label: "t",
            quantity_id: "t",
            reduction: null,
            unit: "s",
            value_type: "float",
          },
        ],
        cursor_end: 12,
        cursor_start: 11,
        decimation: {
          endpoints_preserved: true,
          extrema_preserved: true,
          mode: "minmax_lttb",
          returned_points: 2,
          source_rows: 10,
          target_points: 800,
        },
        resync_required: false,
        returned_rows: 2,
        revision: 12,
        rows: [
          [11, 1.1e-12],
          [12, 1.2e-12],
        ],
        schema_revision: 1,
        table_id: "default",
        total_rows: 12,
      });
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-table-rows",
    });

    const rows = await api.data.tables.rows("default", {
      columns: ["step", "t"],
      cursor: 10,
      decimation: "minmax_lttb",
      fromRow: 3,
      fromT: 1e-12,
      includeTail: true,
      limit: 100,
      targetPoints: 800,
      toRow: 12,
      toT: 2e-12,
    });

    expect(rows.cursor_end).toBe(12);
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/tables/default/rows?columns=step%2Ct&cursor=10&decimation=minmax_lttb&from_row=3&from_t=1e-12&include_tail=true&limit=100&target_points=800&to_row=12&to_t=2e-12",
    );
  });

  it("loads table metadata and binary rows through the v2 data facade", async () => {
    const observedUrls: string[] = [];
    const fetchImpl = vi.fn(async (url: RequestInfo | URL) => {
      const requestUrl = String(url);
      observedUrls.push(requestUrl);
      if (requestUrl.endsWith("/v2/sessions/current/data/tables")) {
        return jsonResponse({
          revision: 12,
          tables: [
            {
              binary_rows_href:
                "/v2/sessions/current/data/tables/default/rows.bin",
              columns: [],
              columns_href: "/v2/sessions/current/data/tables/default/columns",
              revision: 12,
              rows_href: "/v2/sessions/current/data/tables/default/rows",
              schema_revision: 1,
              table_id: "default",
              total_rows: 12,
            },
          ],
        });
      }
      if (requestUrl.endsWith("/v2/sessions/current/data/tables/default")) {
        return jsonResponse({
          binary_rows_href: "/v2/sessions/current/data/tables/default/rows.bin",
          columns: [],
          columns_href: "/v2/sessions/current/data/tables/default/columns",
          revision: 12,
          rows_href: "/v2/sessions/current/data/tables/default/rows",
          schema_revision: 1,
          table_id: "default",
          total_rows: 12,
        });
      }
      if (requestUrl.endsWith("/v2/sessions/current/data/tables/default/columns")) {
        return jsonResponse([
          {
            column_id: "step",
            component: null,
            dimension: "count",
            label: "step",
            quantity_id: "step",
            reduction: null,
            unit: "1",
            value_type: "integer",
          },
        ]);
      }
      if (requestUrl.includes("/rows.bin?")) {
        const series = btoa(JSON.stringify({
          run_id: "run-1",
          task_id: "task-b1",
          step_id: "B1",
          case_id: "default",
          attempt_id: "attempt-b1",
          ownership_epoch: 4,
        })).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
        return binaryResponse(makeTableRowsBuffer([11, 1.1e-12, 7.1, 12, 1.2e-12, 7.2]), {
          headers: {
            "content-type": "application/vnd.fullmag.table-rows.v1+octet-stream",
            "x-fullmag-table-series": `v1.${series}`,
          },
        });
      }
      throw new Error(`Unexpected URL ${requestUrl}`);
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      requestIdFactory: () => "req-table-family",
    });

    await expect(api.data.tables.list()).resolves.toMatchObject({
      revision: 12,
    });
    await expect(api.data.tables.detail("default")).resolves.toMatchObject({
      table_id: "default",
      total_rows: 12,
    });
    await expect(api.data.tables.columns("default")).resolves.toHaveLength(1);
    const binary = await api.data.tables.rowsBinary("default", {
      columns: ["step", "t", "e_total"],
      cursor: 10,
      limit: 2,
    });

    expect(binary.status).toBe("ready");
    if (binary.status !== "ready") {
      throw new Error("expected ready");
    }
    expect(binary.data.rowCount).toBe(2);
    expect(binary.data.columnCount).toBe(3);
    expect(binary.responseMetadata).toEqual({
      run_id: "run-1",
      task_id: "task-b1",
      step_id: "B1",
      case_id: "default",
      attempt_id: "attempt-b1",
      ownership_epoch: 4,
    });
    expect(Array.from(binary.data.values)).toEqual([
      11,
      1.1e-12,
      7.1,
      12,
      1.2e-12,
      7.2,
    ]);

    expect(observedUrls).toContain(
      "http://127.0.0.1:8765/v2/sessions/current/data/tables/default/rows.bin?columns=step%2Ct%2Ce_total&cursor=10&limit=2",
    );
  });

  it("binds the default browser fetch to globalThis", async () => {
    const originalFetch = globalThis.fetch;
    let observedThis: unknown = null;

    Object.defineProperty(globalThis, "fetch", {
      configurable: true,
      value: function receiverSensitiveFetch(
        this: typeof globalThis,
        url: RequestInfo | URL,
        init?: RequestInit,
      ) {
        void url;
        void init;
        if (this !== globalThis) {
          observedThis = null;
          throw new TypeError("Illegal invocation");
        }
        observedThis = globalThis;
        return Promise.resolve(jsonResponse(liveStatusFixture()));
      } satisfies typeof fetch,
      writable: true,
    });

    try {
      const api = new ControlRoomApi({
        baseUrl: "http://127.0.0.1:8765",
        requestIdFactory: () => "req-browser-fetch",
      });

      await expect(api.sessions.current.status()).resolves.toMatchObject({
        api_contract_version: "1.0.0",
      });
      expect(observedThis).toBe(globalThis);
    } finally {
      Object.defineProperty(globalThis, "fetch", {
        configurable: true,
        value: originalFetch,
        writable: true,
      });
    }
  });

  it("rejects mismatched API contract response versions", async () => {
    const api = new ControlRoomApi({
      fetchImpl: async () =>
        jsonResponse(liveStatusFixture(), {
          headers: { "x-api-contract-version": "0.9.0" },
        }),
    });

    await expect(api.sessions.current.status()).rejects.toMatchObject({
      status: 0,
      message: "API contract version mismatch: expected 1.0.0, got 0.9.0",
    });
  });

  it("rejects missing API contract response versions", async () => {
    const api = new ControlRoomApi({
      fetchImpl: async () =>
        new Response(JSON.stringify(liveStatusFixture()), { status: 200 }),
    });

    await expect(api.sessions.current.status()).rejects.toMatchObject({
      status: 0,
      message: "API contract version mismatch: expected 1.0.0, got missing",
    });
  });

  it("classifies proxy 5xx responses without a contract header as unavailable", async () => {
    for (const status of [500, 503]) {
      const requestId = `req-proxy-${status}`;
      const api = new ControlRoomApi({
        maxGetRetries: 0,
        requestIdFactory: () => requestId,
        fetchImpl: async () =>
          new Response("proxy unavailable", {
            headers: { "x-request-id": `response-${status}` },
            status,
          }),
      });

      await expect(api.sessions.current.status()).rejects.toMatchObject({
        code: "API_UNAVAILABLE",
        message: "Fullmag API unavailable",
        requestId: `response-${status}`,
        status,
      });
    }
  });

  it("does not poison a pinned client on an unpinned proxy 5xx", async () => {
    const pin = "12345678-1234-4234-8234-123456789abc";
    let calls = 0;
    const api = new ControlRoomApi({
      expectedApiInstance: pin,
      maxGetRetries: 0,
      fetchImpl: async () => {
        calls += 1;
        return calls === 1
          ? new Response("proxy unavailable", { status: 503 })
          : jsonResponse(liveStatusFixture(), {
              headers: { "x-fullmag-api-instance": pin },
            });
      },
    });

    await expect(api.sessions.current.status()).rejects.toMatchObject({
      code: "API_UNAVAILABLE",
      status: 503,
    });
    await expect(api.sessions.current.status()).resolves.toMatchObject({
      api_contract_version: "1.0.0",
    });
    expect(calls).toBe(2);
  });

  it("keeps an explicit replacement instance as a hard fence on a 5xx", async () => {
    const api = new ControlRoomApi({
      expectedApiInstance: "12345678-1234-4234-8234-123456789abc",
      maxGetRetries: 0,
      fetchImpl: async () =>
        new Response("replacement unavailable", {
          headers: { "x-fullmag-api-instance": "87654321-1234-4234-8234-123456789abc" },
          status: 503,
        }),
    });

    await expect(api.sessions.current.status()).rejects.toMatchObject({
      code: "API_INSTANCE_MISMATCH",
      status: 409,
    });
  });

  it("preserves contract mismatch for wrong-version 5xx responses", async () => {
    const api = new ControlRoomApi({
      maxGetRetries: 0,
      fetchImpl: async () =>
        new Response("backend failure", {
          headers: {
            "x-api-contract-version": "0.9.0",
            "x-request-id": "wrong-version-request",
          },
          status: 503,
        }),
    });

    await expect(api.sessions.current.status()).rejects.toMatchObject({
      status: 0,
      message: "API contract version mismatch: expected 1.0.0, got 0.9.0",
    });
  });

  it("preserves contract mismatch for missing-version 4xx responses", async () => {
    const api = new ControlRoomApi({
      fetchImpl: async () => new Response("client failure", { status: 404 }),
    });

    await expect(api.sessions.current.status()).rejects.toMatchObject({
      status: 0,
      message: "API contract version mismatch: expected 1.0.0, got missing",
    });
  });

  it("classifies exhausted network failures as unavailable with the request id", async () => {
    const api = new ControlRoomApi({
      maxGetRetries: 0,
      requestIdFactory: () => "req-network-unavailable",
      fetchImpl: async () => {
        throw new TypeError("fetch failed");
      },
    });

    await expect(api.sessions.current.status()).rejects.toMatchObject({
      code: "API_UNAVAILABLE",
      message: "Fullmag API unavailable",
      requestId: "req-network-unavailable",
      status: 0,
    });
  });

  it("preserves an Error-shaped AbortError without retry or reclassification", async () => {
    const abortError = new Error("aborted");
    abortError.name = "AbortError";
    const fetchImpl = vi.fn(async () => {
      throw abortError;
    });
    const api = new ControlRoomApi({
      fetchImpl,
      maxGetRetries: 2,
      requestIdFactory: () => "req-aborted",
    });

    await expect(api.sessions.current.status()).rejects.toBe(abortError);
    expect(fetchImpl).toHaveBeenCalledTimes(1);
  });

  it("reports non-ok status responses as API errors", async () => {
    const api = new ControlRoomApi({
      fetchImpl: async () =>
        new Response("No active workspace", {
          headers: contractHeaders,
          status: 404,
        }),
    });

    await expect(api.sessions.current.status()).rejects.toMatchObject({
      status: 404,
      message: "No active workspace",
    });
  });

  it.each([
    { kind: "solve" },
    { kind: "run", until_seconds: 1 },
    { kind: "relax", max_steps: 10 },
  ] as const)("binds the $kind request key to its client intent", async (command) => {
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      expect(new Headers(init?.headers).get("Idempotency-Key")).toBe("compute-intent");
      return jsonResponse({ accepted: true, command_id: "cmd-first" });
    });
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      diagnostics: new RequestDiagnosticsController(),
      fetchImpl,
      requestIdFactory: () => "req-compute",
    });

    await expect(api.commands.submit({ ...command, client_intent_id: "compute-intent" }))
      .resolves.toMatchObject({ command_id: "cmd-first" });
    expect(fetchImpl).toHaveBeenCalledOnce();
  });

  it("allows long Compute preparation without extending control commands", async () => {
    const fetchImpl = vi.fn(async () => jsonResponse({ accepted: true, command_id: "cmd" }));
    const api = new ControlRoomApi({ baseUrl: "http://127.0.0.1:8765", fetchImpl });
    const timer = vi.spyOn(AbortSignal, "timeout");
    try {
      await api.commands.submit({ kind: "solve" });
      expect(timer).toHaveBeenCalledWith(1_900_000);
      timer.mockClear();
      await api.commands.submit({ kind: "pause" });
      expect(timer).toHaveBeenCalledWith(180_000);
      timer.mockClear();
      await api.commands.submit({ kind: "solve" }, { timeoutMs: 1_234 });
      expect(timer).toHaveBeenCalledWith(1_234);
      timer.mockClear();
      const custom = new ControlRoomApi({
        baseUrl: "http://127.0.0.1:8765", fetchImpl, defaultTimeoutMs: 5_000,
      });
      await custom.commands.submit({ kind: "solve" });
      expect(timer).toHaveBeenCalledWith(5_000);
      expect(fetchImpl).toHaveBeenCalledTimes(4);
    } finally {
      timer.mockRestore();
    }
  });

  it.each(["disconnect", "gateway"] as const)("replays the same pinned mesh command once after %s", async (loss) => {
    const sends: Array<{ key: string | null; body: BodyInit | null | undefined }> = [];
    const command = {
      kind: "mesh_build" as const, client_intent_id: "mesh-intent-42",
      mesh_options: { quality_refinement: { generation_id: "g1", element_index: 42 } },
      mesh_target: { kind: "study_domain" as const },
    };
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765", retryDelayMs: 0,
      fetchImpl: async (_, init) => {
        sends.push({ key: new Headers(init?.headers).get("Idempotency-Key"), body: init?.body });
        if (sends.length === 1) {
          command.mesh_options.quality_refinement.generation_id = "g2";
          if (loss === "disconnect") throw new TypeError("fetch failed");
          return jsonResponse({ error: "lost reply" }, { status: 504 });
        }
        return jsonResponse({ accepted: true, command_id: "mesh-first" });
      },
    });
    await expect(api.commands.submit(command)).resolves.toMatchObject({ command_id: "mesh-first" });
    expect(sends).toHaveLength(2);
    expect(sends[0].key).toBe("mesh-intent-42");
    expect(sends[1]).toEqual(sends[0]);
    expect(parseRequestBody(sends[1].body)).toMatchObject({
      mesh_options: { quality_refinement: { generation_id: "g1" } },
    });
  });

  it("does not replay a mesh request cancelled by the caller", async () => {
    const controller = new AbortController();
    const fetchImpl = vi.fn(async () => {
      controller.abort();
      throw controller.signal.reason;
    });
    const api = new ControlRoomApi({ baseUrl: "http://127.0.0.1:8765", retryDelayMs: 0, fetchImpl });
    await expect(api.commands.submit(
      { kind: "mesh_build", client_intent_id: "mesh-cancelled" }, { signal: controller.signal },
    )).rejects.toMatchObject({ name: "AbortError" });
    expect(fetchImpl).toHaveBeenCalledOnce();
  });

  it.each([409, 422, 504])("bounds mesh retries on HTTP %s", async (status) => {
    const fetchImpl = vi.fn(async () => jsonResponse({ error: "mesh failed" }, { status }));
    const api = new ControlRoomApi({ baseUrl: "http://127.0.0.1:8765", retryDelayMs: 0, fetchImpl });
    await expect(api.commands.submit({ kind: "mesh_build", client_intent_id: "mesh-a" }))
      .rejects.toMatchObject({ status });
    expect(fetchImpl).toHaveBeenCalledTimes(status === 504 ? 2 : 1);
    fetchImpl.mockClear();
    await expect(api.commands.submit({ kind: "mesh_build" })).rejects.toMatchObject({ status });
    expect(fetchImpl).toHaveBeenCalledOnce();
  });

  it("submits structured commands through the v2 simulation command resource", async () => {
    const diagnostics = new RequestDiagnosticsController();
    let observedInit: RequestInit | undefined;
    let observedUrl = "";
    const fetchImpl = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      observedUrl = String(url);
      observedInit = init;
      return jsonResponse({
        accepted: true,
        command_id: "cmd-1",
        error: null,
      });
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      diagnostics,
      fetchImpl,
      requestIdFactory: () => "req-command",
    });

    const response = await api.commands.submit({ kind: "pause" });

    expect(response).toEqual({
      accepted: true,
      command_id: "cmd-1",
      error: null,
    });
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/simulation/commands",
    );
    expect(observedInit?.method).toBe("POST");
    expect(fetchImpl).toHaveBeenCalledTimes(1);
    const body =
      observedInit?.body instanceof ArrayBuffer
        ? new TextDecoder().decode(observedInit.body)
        : String(observedInit?.body);
    expect(JSON.parse(body)).toEqual({ kind: "pause" });
    expect(diagnostics.list()).toMatchObject([
      {
        detail: "attempt 1",
        direction: "tx",
        method: "POST",
        outcome: "sent",
        path: "/v2/sessions/current/simulation/commands",
        requestId: "req-command",
      },
      {
        detail: "attempt 1; command_id=cmd-1; accepted=true",
        direction: "rx",
        method: "POST",
        outcome: "ok",
        path: "/v2/sessions/current/simulation/commands",
        requestId: "req-command",
        status: 200,
      },
    ]);
  });

  it("loads command queue and command detail through v2 command resources", async () => {
    const seenUrls: string[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        seenUrls.push(String(url));
        if (String(url).endsWith("/commands/cmd-2")) {
          return jsonResponse({
            command_id: "cmd-2",
            created_at_unix_ms: 1,
            kind: "pause",
            seq: 2,
            status: "completed",
          });
        }
        return jsonResponse({
          accepted_count: 1,
          can_accept_commands: true,
          commands: [],
          completed_count: 0,
          dispatched_count: 0,
          failed_count: 0,
          pending_count: 1,
          rejected_count: 0,
          revision: 3,
          running_count: 0,
          runtime_controls: [],
        });
      },
    });

    const queue = await api.commands.list();
    const detail = await api.commands.detail("cmd-2");

    expect(queue.revision).toBe(3);
    expect(detail.command_id).toBe("cmd-2");
    expect(seenUrls).toEqual([
      "http://127.0.0.1:8765/v2/sessions/current/simulation/commands",
      "http://127.0.0.1:8765/v2/sessions/current/simulation/commands/cmd-2",
    ]);
  });

  it("loads, creates, and restores checkpoints through the v2 persistence facade", async () => {
    const seenUrls: string[] = [];
    const seenMethods: string[] = [];
    const seenBodies: unknown[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        seenUrls.push(String(url));
        seenMethods.push(init?.method ?? "GET");
        if (init?.body) {
          seenBodies.push(parseRequestBody(init.body));
        }
        if (init?.method === "POST") {
          if (String(url).endsWith("/exports")) {
            return jsonResponse({
              fms_base64: "Zm1z",
              profile: "resume",
              session_id: "session-1",
              size_bytes: 3,
            });
          }
          if (String(url).endsWith("/restore")) {
            return jsonResponse({
              checkpoint: {
                artifact_ref: "artifacts/checkpoints/cp-000042.fmstate",
                backend_family: "fdm_cpu",
                checkpoint_id: "cp-000042",
                checksum: "sha256:abc",
                coordinate_frame: "solver_domain",
                created_at: "2026-05-14T12:00:00Z",
                dt: 1e-13,
                field_revision: 8,
                format: "fmstate",
                mesh_revision: 5,
                resume_class: "logical_resume",
                run_id: "run-1",
                scene_revision: 3,
                source: "user_requested",
                step: 42,
                time_s: 2.5e-9,
                vector_count: 2,
              },
              field_revision: 8,
              restore_class: "logical_resume",
              restored_vector_count: 2,
              warnings: [],
            });
          }
          return jsonResponse({
            checkpoint: {
              artifact_ref: "artifacts/checkpoints/cp-000042.fmstate",
              backend_family: "fdm_cpu",
              checkpoint_id: "cp-000042",
              checksum: "sha256:abc",
              coordinate_frame: "solver_domain",
              created_at: "2026-05-14T12:00:00Z",
              dt: 1e-13,
              field_revision: 7,
              format: "fmstate",
              mesh_revision: 5,
              resume_class: "logical_resume",
              run_id: "run-1",
              scene_revision: 3,
              source: "user_requested",
              step: 42,
              time_s: 2.5e-9,
              vector_count: 2,
            },
          });
        }
        if (String(url).endsWith("/cp-000042")) {
          return jsonResponse({
            artifact_ref: "artifacts/checkpoints/cp-000042.fmstate",
            backend_family: "fdm_cpu",
            checkpoint_id: "cp-000042",
            checksum: "sha256:abc",
            coordinate_frame: "solver_domain",
            created_at: "2026-05-14T12:00:00Z",
            dt: 1e-13,
            field_revision: 7,
            format: "fmstate",
            mesh_revision: 5,
            resume_class: "logical_resume",
            run_id: "run-1",
            scene_revision: 3,
            source: "manual",
            step: 42,
            time_s: 2.5e-9,
            vector_count: 2,
          });
        }
        return jsonResponse({
          checkpoints: [],
        });
      },
    });

    const list = await api.persistence.checkpoints.list();
    const created = await api.persistence.checkpoints.create({
      profile: "resume",
      reason: "user_requested",
    });
    const detail = await api.persistence.checkpoints.detail("cp-000042");
    const restored = await api.persistence.checkpoints.restore("cp-000042", {
      reason: "user_requested",
    });
    const exported = await api.persistence.exports.create({
      profile: "resume",
    });

    expect(list.checkpoints).toEqual([]);
    expect(created.checkpoint.checkpoint_id).toBe("cp-000042");
    expect(detail.checkpoint_id).toBe("cp-000042");
    expect(restored.restore_class).toBe("logical_resume");
    expect(restored.field_revision).toBe(8);
    expect(exported.session_id).toBe("session-1");
    expect(seenUrls).toEqual([
      "http://127.0.0.1:8765/v2/sessions/current/persistence/checkpoints",
      "http://127.0.0.1:8765/v2/sessions/current/persistence/checkpoints",
      "http://127.0.0.1:8765/v2/sessions/current/persistence/checkpoints/cp-000042",
      "http://127.0.0.1:8765/v2/sessions/current/persistence/checkpoints/cp-000042/restore",
      "http://127.0.0.1:8765/v2/sessions/current/persistence/exports",
    ]);
    expect(seenMethods).toEqual(["GET", "POST", "GET", "POST", "POST"]);
    expect(seenBodies).toEqual([
      {
        profile: "resume",
        reason: "user_requested",
      },
      {
        reason: "user_requested",
      },
      {
        profile: "resume",
      },
    ]);
  });

  it("deletes a checkpoint with DELETE and surfaces a 409 refusal with its message", async () => {
    const calls: Array<{ method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        calls.push({ method: init?.method, url: String(url) });
        if (String(url).endsWith("/cp-busy")) {
          return jsonResponse(
            {
              code: "conflict",
              message: "checkpoint_delete_referenced: checkpoint cp-busy is the restore source",
            },
            { status: 409 },
          );
        }
        return new Response(null, {
          status: 204,
          headers: { "x-api-contract-version": "1.0.0" },
        });
      },
      retryDelayMs: 0,
    });

    await expect(api.persistence.checkpoints.delete("cp-000042")).resolves.toBeUndefined();
    await expect(api.persistence.checkpoints.delete("cp-busy")).rejects.toMatchObject({
      status: 409,
      message: expect.stringContaining("checkpoint_delete_referenced"),
    });
    expect(calls).toEqual([
      {
        method: "DELETE",
        url: "http://127.0.0.1:8765/v2/sessions/current/persistence/checkpoints/cp-000042",
      },
      {
        method: "DELETE",
        url: "http://127.0.0.1:8765/v2/sessions/current/persistence/checkpoints/cp-busy",
      },
    ]);
  });

  it("loads selected object metrics through the v2 simulation object resource", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return jsonResponse({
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
          object_id: "arch_Waveguide",
          revision: 12,
          source: "initial_state",
          step: 0,
          time_seconds: 0,
        });
      },
    });

    const result = await api.simulation.objects.metrics("arch_Waveguide");

    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/simulation/objects/arch_Waveguide/metrics",
    );
    expect(result).toMatchObject({
      has_solver_sample: false,
      object_id: "arch_Waveguide",
      energies: { anisotropy: null, demag: null, dmi: null, exchange: null, total: null, zeeman: null },
    });
  });

  it("uses the typed session scope for durable error history", async () => {
    const sessionScopeKey = "session=session-a&epoch=epoch-a&request_scope_epoch=req-a";
    const requestBody = {
      clearGeneration: 2,
      events: [{
        eventId: "event-1",
        category: "frontend",
        severity: "error",
        source: "window.error",
        title: "Application error",
        message: "Example report",
        firstSeenMs: 1,
        lastSeenMs: 1,
        count: 1,
      }],
    } as const;
    const requests: Array<{ method: string; path: string; scope: string | null; body: unknown }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          method: init?.method ?? "GET",
          path: new URL(String(url)).pathname,
          scope: new Headers(init?.headers).get("x-fullmag-session-scope"),
          body: init?.body ? await new Response(init.body).json() : null,
        });
        return jsonResponse({ sessionId: "session-a", revision: 3, clearGeneration: 2, entries: [] });
      },
    });
    const options = { sessionScopeKey };
    await expect(api.diagnostics.sessionErrors(options)).resolves.toMatchObject({ sessionId: "session-a" });
    await api.diagnostics.appendSessionErrors({ ...requestBody, events: [...requestBody.events] }, options);
    await api.diagnostics.clearSessionErrors(options);
    expect(requests).toEqual([
      { method: "GET", path: "/v2/sessions/current/diagnostics/session-errors", scope: sessionScopeKey, body: null },
      { method: "POST", path: "/v2/sessions/current/diagnostics/session-errors", scope: sessionScopeKey, body: requestBody },
      { method: "DELETE", path: "/v2/sessions/current/diagnostics/session-errors", scope: sessionScopeKey, body: null },
    ]);
  });

  it.each([
    ["performance_observation_busy", "deferred"],
    ["performance_attempt_changed", "error"],
    [null, "error"],
  ])("classifies a performance HTTP 409 with code %s as %s", async (code, outcome) => {
    const diagnostics = new RequestDiagnosticsController();
    const message = "Performance snapshot is temporarily unavailable";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      diagnostics,
      fetchImpl: async () => jsonResponse({ code, message }, {
        headers: { "content-type": "application/json" },
        status: 409,
      }),
    });

    await expect(api.diagnostics.runPerformance()).rejects.toMatchObject({ status: 409, code });
    const responses = diagnostics.list().filter((entry) => entry.direction === "rx");
    expect(responses).toMatchObject([{ outcome, status: 409 }]);
    expect(responses.map(isRequestDiagnosticFailure)).toEqual([outcome === "error"]);
    if (outcome === "deferred") {
      expect(responses[0].detail).toContain("performance_observation_busy");
    }
  });

  it("keeps the initiating session on a failure that arrives after switching sessions", async () => {
    const diagnostics = new RequestDiagnosticsController();
    let activeScope = "initial-session";
    const fetchStarted = Promise.withResolvers<void>();
    const response = Promise.withResolvers<Response>();
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      diagnostics,
      getDiagnosticSessionScope: () => activeScope,
      fetchImpl: () => {
        fetchStarted.resolve();
        return response.promise;
      },
    });

    const request = api.sessions.current.status();
    await fetchStarted.promise;
    activeScope = "next-session";
    response.resolve(jsonResponse({ message: "Late failure" }, { status: 409 }));
    await expect(request).rejects.toMatchObject({ status: 409 });
    expect(diagnostics.list().filter(isRequestDiagnosticFailure)).toMatchObject([
      { outcome: "error", sessionScopeKey: "initial-session" },
    ]);
  });

  it("stops requests using the replaced session scope before they reach HTTP", async () => {
    const diagnostics = new RequestDiagnosticsController();
    const previousScope = "session=session-a&epoch=epoch-a&request_scope_epoch=api%3A1";
    const nextScope = "session=session-b&epoch=epoch-b&request_scope_epoch=api%3A2";
    let activeScope = previousScope;
    const requests: Array<{ path: string; scope: string | null }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      diagnostics,
      getDiagnosticSessionScope: () => activeScope,
      fetchImpl: async (url, init) => {
        requests.push({
          path: new URL(String(url)).pathname,
          scope: new Headers(init?.headers).get("x-fullmag-session-scope"),
        });
        if (new URL(String(url)).pathname === SESSIONS_PATH) {
          return jsonResponse({ session_id: "session-b" }, { status: 201 });
        }
        return jsonResponse({});
      },
    });

    await api.sessions.create({
      backend: "fdm",
      device: "cpu",
      name: "replacement",
      precision: "double",
      replace_current: true,
    } as never);

    await expect(
      api.sessions.current.status({ sessionScopeKey: previousScope }),
    ).rejects.toMatchObject({ name: "AbortError" });
    expect(requests).toEqual([{ path: SESSIONS_PATH, scope: null }]);
    expect(diagnostics.list().filter(isRequestDiagnosticFailure)).toEqual([]);
    expect(diagnostics.list()).toContainEqual(
      expect.objectContaining({
        detail: "session scope retired after current-session replacement",
        outcome: "aborted",
        path: "/v2/sessions/current/status",
        sessionScopeKey: previousScope,
        status: null,
      }),
    );

    activeScope = nextScope;
    await api.sessions.current.status({ sessionScopeKey: nextScope });
    expect(requests.at(-1)).toEqual({
      path: "/v2/sessions/current/status",
      scope: nextScope,
    });
  });

  it("retires only the explicitly replaced session/epoch while keeping active session C and a recreated session-a at epoch 7 working on /sessions/session-a", async () => {
    const diagnostics = new RequestDiagnosticsController();
    const sessionCScope = "session=session-c&epoch=epoch-c&request_scope_epoch=inst-1%3A5";
    const replacedSessionAEpoch1Scope = "session=session-a&epoch=epoch-a&request_scope_epoch=inst-1%3A1";
    const recreatedSessionAEpoch7Scope = "session=session-a&epoch=epoch-a7&request_scope_epoch=inst-1%3A7";
    const requests: Array<{ path: string; scope: string | null }> = [];

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      diagnostics,
      sessionId: "session-c",
      getDiagnosticSessionScope: () => sessionCScope,
      fetchImpl: async (url, init) => {
        requests.push({
          path: new URL(String(url)).pathname,
          scope: new Headers(init?.headers).get("x-fullmag-session-scope"),
        });
        if (new URL(String(url)).pathname === SESSIONS_PATH) {
          return jsonResponse(
            { session_id: "session-a" },
            { status: 201, headers: { "x-fullmag-api-instance": "inst-1" } },
          );
        }
        return jsonResponse({}, { headers: { "x-fullmag-api-instance": "inst-1" } });
      },
    });

    await api.sessions.create({
      backend: "fdm",
      device: "cpu",
      name: "replacement-for-a",
      precision: "double",
      replace_current: true,
      replace_session_id: "session-a",
      replace_session_epoch: 1,
    } as never);

    // Requests carrying the replaced session-a@inst-1:1 scope are aborted before reaching HTTP.
    await expect(
      api.sessions.current.status({ sessionScopeKey: replacedSessionAEpoch1Scope }),
    ).rejects.toMatchObject({ name: "AbortError" });
    expect(requests).toEqual([{ path: SESSIONS_PATH, scope: null }]);
    expect(diagnostics.list().filter(isRequestDiagnosticFailure)).toEqual([]);

    // Active session C continues working cleanly on /v2/sessions/session-c/status.
    await api.sessions.current.status({ sessionScopeKey: sessionCScope });
    expect(requests.at(-1)).toEqual({
      path: "/v2/sessions/session-c/status",
      scope: sessionCScope,
    });

    // Activating recreated session-a at epoch 7 hits /v2/sessions/session-a/status with the new scope header.
    api.setActiveSessionId("session-a");
    await api.sessions.current.status({ sessionScopeKey: recreatedSessionAEpoch7Scope });
    expect(requests.at(-1)).toEqual({
      path: "/v2/sessions/session-a/status",
      scope: recreatedSessionAEpoch7Scope,
    });
  });

  it("does not block reopened session-a when replace_session_epoch was omitted or when an API restart reuses epoch 1 under a new api instance UUID", async () => {
    // 1. Omitted replace_session_epoch while session-c is active (response creates session-b)
    // MUST NOT insert a wildcard `null` retirement that would block a validly reopened session-a.
    const omittedEpochRequests: Array<{ path: string; scope: string | null }> = [];
    const omittedEpochApi = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      sessionId: "session-c",
      getDiagnosticSessionScope: () =>
        "session=session-c&epoch=epoch-c&request_scope_epoch=inst-1%3A5",
      fetchImpl: async (url, init) => {
        omittedEpochRequests.push({
          path: new URL(String(url)).pathname,
          scope: new Headers(init?.headers).get("x-fullmag-session-scope"),
        });
        if (new URL(String(url)).pathname === SESSIONS_PATH) {
          return jsonResponse(
            { session_id: "session-b" },
            { status: 201, headers: { "x-fullmag-api-instance": "inst-1" } },
          );
        }
        return jsonResponse({}, { headers: { "x-fullmag-api-instance": "inst-1" } });
      },
    });

    await omittedEpochApi.sessions.create({
      backend: "fdm",
      device: "cpu",
      name: "replacement-without-epoch",
      precision: "double",
      replace_current: true,
      replace_session_id: "session-a",
    } as never);

    omittedEpochApi.setActiveSessionId("session-a");
    const reopenedAScope = "session=session-a&epoch=epoch-a-reopened&request_scope_epoch=inst-1%3A7";
    await omittedEpochApi.sessions.current.status({ sessionScopeKey: reopenedAScope });
    expect(omittedEpochRequests.at(-1)).toEqual({
      path: "/v2/sessions/session-a/status",
      scope: reopenedAScope,
    });

    // 2. Retiring session-a at inst-1:1 MUST NOT block reopened session-a at inst-2:1 after an API restart.
    const restartRequests: Array<{ path: string; scope: string | null }> = [];
    let currentInstance = "inst-1";
    const restartApi = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      sessionId: "session-c",
      getDiagnosticSessionScope: () =>
        "session=session-c&epoch=epoch-c&request_scope_epoch=inst-1%3A5",
      fetchImpl: async (url, init) => {
        restartRequests.push({
          path: new URL(String(url)).pathname,
          scope: new Headers(init?.headers).get("x-fullmag-session-scope"),
        });
        if (new URL(String(url)).pathname === SESSIONS_PATH) {
          return jsonResponse(
            { session_id: "session-b" },
            { status: 201, headers: { "x-fullmag-api-instance": currentInstance } },
          );
        }
        return jsonResponse({}, { headers: { "x-fullmag-api-instance": currentInstance } });
      },
    });

    await restartApi.sessions.create({
      backend: "fdm",
      device: "cpu",
      name: "replace-inst1-epoch1",
      precision: "double",
      replace_current: true,
      replace_session_id: "session-a",
      replace_session_epoch: 1,
    } as never);

    // Stale inst-1:1 is locally aborted (0 extra HTTP calls).
    await expect(
      restartApi.sessions.current.status({
        sessionScopeKey: "session=session-a&epoch=epoch-old&request_scope_epoch=inst-1%3A1",
      }),
    ).rejects.toMatchObject({ name: "AbortError" });
    expect(restartRequests).toHaveLength(1);

    // API restarts as inst-2 and reopens session-a reusing numeric epoch 1 (inst-2:1).
    currentInstance = "inst-2";
    restartApi.setActiveSessionId("session-a");
    const restartedInst2Scope = "session=session-a&epoch=epoch-inst2&request_scope_epoch=inst-2%3A1";
    await restartApi.sessions.current.status({ sessionScopeKey: restartedInst2Scope });
    expect(restartRequests.at(-1)).toEqual({
      path: "/v2/sessions/session-a/status",
      scope: restartedInst2Scope,
    });
  });

  it("retires only server-confirmed or per-POST response scope even when a concurrent GET from another API instance interleaves during POST body reading", async () => {
    const inst1 = "11111111-1111-4111-8111-111111111111";
    const inst2 = "22222222-2222-4222-8222-222222222222";
    const scopeAInst1 = `session=session-a&epoch=ep-1&request_scope_epoch=${encodeURIComponent(`${inst1}:1`)}`;
    const scopeAInst2 = `session=session-a&epoch=ep-2&request_scope_epoch=${encodeURIComponent(`${inst2}:1`)}`;

    // Scenario 1: Server omits replaced_session_scope and request omits replace_session_scope,
    // exercising per-response x-fullmag-api-instance header under interleaved GET from inst2.
    {
      let releasePostBody!: () => void;
      let markPostBodyStarted!: () => void;
      const postBodyGate = new Promise<void>((resolve) => {
        releasePostBody = resolve;
      });
      const postBodyStarted = new Promise<void>((resolve) => {
        markPostBodyStarted = resolve;
      });
      const observedPostBodies: unknown[] = [];
      const observedStatusScopes: Array<string | null> = [];

      const api = new ControlRoomApi({
        allowLocalAuthoringPin: false,
        allowLocalBridgeCapability: false,
        baseUrl: "https://remote.example/api",
        expectedApiInstance: null,
        sessionId: "session-a",
        fetchImpl: async (url, init) => {
          const parsedUrl = new URL(String(url));
          if (parsedUrl.pathname.endsWith(SESSIONS_PATH) && init?.method === "POST") {
            if (typeof init.body === "string") {
              observedPostBodies.push(JSON.parse(init.body));
            }
            const bodyStream = new ReadableStream<Uint8Array>({
              async start(controller) {
                markPostBodyStarted();
                await postBodyGate;
                controller.enqueue(
                  new TextEncoder().encode(JSON.stringify({ session_id: "session-b" })),
                );
                controller.close();
              },
            });
            return new Response(bodyStream, {
              status: 201,
              headers: {
                ...contractHeaders,
                "content-type": "application/json",
                "x-fullmag-api-instance": inst1,
              },
            });
          }
          if (parsedUrl.pathname.endsWith(SESSIONS_PATH)) {
            return jsonResponse(
              { sessions: [] },
              { headers: { "x-fullmag-api-instance": inst2 } },
            );
          }
          observedStatusScopes.push(new Headers(init?.headers).get("x-fullmag-session-scope"));
          return jsonResponse({}, { headers: { "x-fullmag-api-instance": inst2 } });
        },
      });

      const createPromise = api.sessions.create({
        backend: "fdm",
        device: "cpu",
        name: "replace-race",
        precision: "double",
        replace_current: true,
        replace_session_id: "session-a",
        replace_session_epoch: 1,
      } as never);

      // Pause while POST from inst1 is streaming its body, and complete a concurrent GET from inst2!
      await postBodyStarted;
      await api.sessions.list();

      // Finish POST body from inst1.
      releasePostBody();
      await createPromise;

      // A@inst2:1 MUST SUCCEED (zero local AbortError!), while stale A@inst1:1 IS locally aborted!
      await api.sessions.current.status({ sessionScopeKey: scopeAInst2 });
      expect(observedStatusScopes).toEqual([scopeAInst2]);
      await expect(
        api.sessions.current.status({ sessionScopeKey: scopeAInst1 }),
      ).rejects.toMatchObject({ name: "AbortError" });
      expect(observedStatusScopes).toEqual([scopeAInst2]);
    }

    // Scenario 2: Request carries full replace_session_scope and server returns replaced_session_scope.
    {
      const sentBodies: Array<Record<string, unknown>> = [];
      const observedScopes: Array<string | null> = [];
      const api = new ControlRoomApi({
        allowLocalAuthoringPin: false,
        allowLocalBridgeCapability: false,
        baseUrl: "https://remote.example/api",
        expectedApiInstance: null,
        sessionId: "session-a",
        fetchImpl: async (url, init) => {
          const parsedUrl = new URL(String(url));
          if (parsedUrl.pathname.endsWith(SESSIONS_PATH) && init?.method === "POST") {
            sentBodies.push(
              (await new Response(init.body ?? null).json()) as Record<string, unknown>,
            );
            return jsonResponse(
              {
                session_id: "session-b",
                replaced_session_scope: scopeAInst1,
              },
              { status: 201, headers: { "x-fullmag-api-instance": inst1 } },
            );
          }
          observedScopes.push(new Headers(init?.headers).get("x-fullmag-session-scope"));
          return jsonResponse({}, { headers: { "x-fullmag-api-instance": inst2 } });
        },
      });

      await api.sessions.create({
        backend: "fdm",
        device: "cpu",
        name: "replace-with-scope",
        precision: "double",
        replace_current: true,
        replace_session_id: "session-a",
        replace_session_epoch: 1,
        replace_session_scope: scopeAInst1,
      } as never);

      expect(sentBodies).toHaveLength(1);
      expect(sentBodies[0]?.replace_session_scope).toBe(scopeAInst1);

      await api.sessions.current.status({ sessionScopeKey: scopeAInst2 });
      expect(observedScopes).toEqual([scopeAInst2]);
      await expect(
        api.sessions.current.status({ sessionScopeKey: scopeAInst1 }),
      ).rejects.toMatchObject({ name: "AbortError" });
    }
  });

  it("keeps the active scope available during ordinary same-session status refresh", async () => {
    const scope = "session=session-a&epoch=epoch-a&request_scope_epoch=api%3A1";
    const requests: Array<string | null> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      getDiagnosticSessionScope: () => scope,
      fetchImpl: async (_url, init) => {
        requests.push(new Headers(init?.headers).get("x-fullmag-session-scope"));
        return jsonResponse({});
      },
    });

    await api.sessions.current.status();
    await api.sessions.current.status({ sessionScopeKey: scope });

    expect(requests).toEqual([null, scope]);
  });

  it("keeps an unexpected HTTP 409 on another resource as an error", async () => {
    const diagnostics = new RequestDiagnosticsController();
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      diagnostics,
      fetchImpl: async () => jsonResponse({ code: "performance_observation_busy", message: "Conflict" }, {
        headers: { "content-type": "application/json" },
        status: 409,
      }),
    });

    await expect(api.sessions.current.status()).rejects.toMatchObject({ status: 409 });
    expect(diagnostics.list().filter((entry) => entry.direction === "rx")).toMatchObject([
      { outcome: "error", status: 409 },
    ]);
  });

  it("retries idempotent GET failures and records the final request diagnostic", async () => {
    const diagnostics = new RequestDiagnosticsController();
    const seenRequestIds: Array<string | null> = [];
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      seenRequestIds.push(new Headers(init?.headers).get("x-request-id"));
      if (seenRequestIds.length === 1) {
        return new Response("temporary", {
          headers: contractHeaders,
          status: 503,
        });
      }
      return jsonResponse(liveStatusFixture({ fields_revision: 9 }));
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      diagnostics,
      fetchImpl,
      requestIdFactory: () => "req-retry",
    });

    const status = await api.sessions.current.status();

    expect(status.resources.fields_revision).toBe(9);
    expect(fetchImpl).toHaveBeenCalledTimes(2);
    expect(seenRequestIds).toEqual(["req-retry", "req-retry"]);
    expect(diagnostics.list()).toMatchObject([
      {
        direction: "tx",
        method: "GET",
        outcome: "sent",
        path: "/v2/sessions/current/status",
        requestId: "req-retry",
      },
      {
        direction: "rx",
        method: "GET",
        outcome: "error",
        path: "/v2/sessions/current/status",
        requestId: "req-retry",
        status: 503,
      },
      {
        direction: "tx",
        method: "GET",
        outcome: "sent",
        path: "/v2/sessions/current/status",
        requestId: "req-retry",
      },
      {
        direction: "rx",
        method: "GET",
        outcome: "ok",
        path: "/v2/sessions/current/status",
        requestId: "req-retry",
        status: 200,
      },
    ]);
  });

  it("uses three total attempts for retryable GET failures", async () => {
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(new Response("temporary", { headers: contractHeaders, status: 503 }))
      .mockResolvedValueOnce(new Response("temporary", { headers: contractHeaders, status: 503 }))
      .mockResolvedValueOnce(jsonResponse(liveStatusFixture({ fields_revision: 11 })));
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      retryDelayMs: 0,
    });

    await expect(api.sessions.current.status()).resolves.toMatchObject({
      resources: { fields_revision: 11 },
    });
    expect(fetchImpl).toHaveBeenCalledTimes(3);
  });

  it("loads typed platform health, capabilities, and compute nodes through generated v2 paths", async () => {
    const fetchImpl = vi.fn(async (url: RequestInfo | URL) => {
      const path = new URL(String(url)).pathname;
      if (path === "/v2/platform/health") {
        return jsonResponse({
          active_session: true,
          api_contract_version: "1.0.0",
          status: "ok",
          uptime_seconds: 12,
        });
      }
      if (path === "/v2/platform/compute/nodes") {
        return jsonResponse({
          nodes: [],
          schema_version: "compute_nodes.v1",
          stale_after_seconds: 30,
          state: "not_probed",
        });
      }
      return jsonResponse({ engines: [], profile_version: "runtime-capabilities.v1" });
    });
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
    });

    await expect(api.platform.health()).resolves.toMatchObject({ status: "ok" });
    await expect(api.platform.capabilities()).resolves.toMatchObject({
      profile_version: "runtime-capabilities.v1",
    });
    await expect(api.platform.computeNodes()).resolves.toMatchObject({
      state: "not_probed",
      stale_after_seconds: 30,
    });
    expect(fetchImpl.mock.calls.map(([url]) => new URL(String(url)).pathname)).toEqual([
      "/v2/platform/health",
      "/v2/platform/capabilities",
      "/v2/platform/compute/nodes",
    ]);
  });

  it("never retries a GET 404", async () => {
    const fetchImpl = vi.fn(async () =>
      jsonResponse({ error: "missing" }, { status: 404 }),
    );
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl,
      retryDelayMs: 0,
    });

    await expect(api.sessions.current.status()).rejects.toMatchObject({ status: 404 });
    expect(fetchImpl).toHaveBeenCalledTimes(1);
  });

  it("does not retry mutating commands and records rejected command diagnostics", async () => {
    const diagnostics = new RequestDiagnosticsController();
    const fetchImpl = vi.fn(
      async () =>
        jsonResponse({ error: "No active workspace" }, {
          status: 404,
        }),
    );

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      diagnostics,
      fetchImpl,
      requestIdFactory: () => "req-post",
    });

    await expect(api.commands.submit({ kind: "pause" })).rejects.toMatchObject({
      status: 404,
      message: "No active workspace",
    });

    expect(fetchImpl).toHaveBeenCalledTimes(1);
    expect(diagnostics.list()).toMatchObject([
      {
        direction: "tx",
        method: "POST",
        outcome: "sent",
        path: "/v2/sessions/current/simulation/commands",
        requestId: "req-post",
      },
      {
        direction: "rx",
        method: "POST",
        outcome: "error",
        path: "/v2/sessions/current/simulation/commands",
        requestId: "req-post",
        status: 404,
      },
    ]);
  });

  it("loads and decodes domain topology through the v2 binary facade", async () => {
    const diagnostics = new RequestDiagnosticsController();
    let observedInit: RequestInit | undefined;
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      diagnostics,
      fetchImpl: async (url, init) => {
        observedUrl = String(url);
        observedInit = init;
        return binaryResponse(makeTopologyBuffer(), {
          headers: { etag: '"topology-2"', ...contractHeaders },
        });
      },
      requestIdFactory: () => "req-topology",
    });

    const result = await api.data.domain.topology({ etag: '"topology-1"' });

    expect(result.status).toBe("ready");
    if (result.status !== "ready") {
      throw new Error(`Expected ready topology, received ${result.status}`);
    }
    expect(result.etag).toBe('"topology-2"');
    expect(result.byteLength).toBe(makeTopologyBuffer().byteLength);
    expect(result.data.nodeCount).toBe(4);
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/domain/topology",
    );
    expect(observedInit?.method).toBe("GET");
    const headers = new Headers(observedInit?.headers);
    expect(headers.get("if-none-match")).toBe('"topology-1"');
    expect(headers.get("x-request-id")).toBe("req-topology");
    expect(diagnostics.list()).toMatchObject([
      {
        direction: "tx",
        method: "GET",
        outcome: "sent",
        path: "/v2/sessions/current/data/domain/topology",
        requestId: "req-topology",
      },
      {
        direction: "rx",
        method: "GET",
        outcome: "ok",
        path: "/v2/sessions/current/data/domain/topology",
        requestId: "req-topology",
        status: 200,
      },
      {
        byteLength: makeTopologyBuffer().byteLength,
        detail: "decoded binary payload",
        direction: "rx",
        durationMs: expect.any(Number),
        method: "GET",
        outcome: "ok",
        path: "/v2/sessions/current/data/domain/topology",
        status: 200,
      },
    ]);
  });

  it("loads raw topology byte ranges for chunked topology transport", async () => {
    let observedInit: RequestInit | undefined;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (_url, init) => {
        observedInit = init;
        return binaryResponse(makeTopologyBuffer().slice(0, 4), {
          headers: {
            "content-range": "bytes 0-3/164",
            etag: '"topology-2"',
            ...contractHeaders,
          },
          status: 206,
        });
      },
      requestIdFactory: () => "req-topology-range",
    });

    const result = await api.data.domain.topologyBytes({
      etag: '"topology-1"',
      range: "bytes=0-3",
    });

    expect(result.status).toBe("ready");
    if (result.status !== "ready") {
      throw new Error(`Expected ready topology bytes, received ${result.status}`);
    }
    expect(Array.from(new Uint8Array(result.data))).toEqual(
      Array.from(new TextEncoder().encode("FMMT")),
    );
    const headers = new Headers(observedInit?.headers);
    expect(headers.get("if-none-match")).toBe('"topology-1"');
    expect(headers.get("range")).toBe("bytes=0-3");
  });

  it("loads large domain topology through chunked byte ranges", async () => {
    const topologyBuffer = makeLargeTopologyBuffer();
    const observedRanges: string[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (_url, init) => {
        const range = new Headers(init?.headers).get("range");
        if (!range) {
          throw new Error("Expected chunked topology request to use Range");
        }
        observedRanges.push(range);
        const [start, end] = parseByteRange(range);
        return binaryResponse(topologyBuffer.slice(start, end + 1), {
          headers: {
            "content-range": `bytes ${start}-${end}/${topologyBuffer.byteLength}`,
            etag: '"topology-large"',
            "x-fullmag-mesh-topology-hash": "sha256:published-topology",
            ...contractHeaders,
          },
          status: 206,
        });
      },
      requestIdFactory: () => "req-topology-chunked",
    });

    const result = await api.data.domain.topologyChunked();

    expect(result.status).toBe("ready");
    if (result.status !== "ready") {
      throw new Error(`Expected ready topology, received ${result.status}`);
    }
    expect(result.byteLength).toBe(topologyBuffer.byteLength);
    expect(result.data.nodeCount).toBe(700_000);
    expect(result.data.topologyFingerprint).toBe("sha256:published-topology");
    expect(result.data.indices.length).toBe(4);
    expect(result.data.boundaryFaces.length).toBe(3);
    expect(observedRanges[0]).toBe("bytes=0-63");
    expect(observedRanges.length).toBeGreaterThan(2);
  });

  it.each([false, true])("pins a small domain after a concurrent rebuild (repeated=%s)", async repeated => {
    const body = makeQuadraticBuffer(4);
    const transfers: Array<string | null> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (_url, init) => {
        const range = new Headers(init?.headers).get("range");
        transfers.push(range);
        const generation = transfers.length === 1 ? "old" :
          repeated && transfers.length === 4 ? "moving" : "new";
        const headers = {
          ...contractHeaders, etag: '"' + generation + '"',
          "x-fullmag-domain-generation-id": generation,
          "x-fullmag-mesh-topology-hash": (generation === "old" ? "a" : "b").repeat(64),
        };
        return range
          ? binaryResponse(body.slice(0, 64), {
              headers: { ...headers, "content-range": "bytes 0-63/" + body.byteLength }, status: 206,
            })
          : binaryResponse(body.slice(0), { headers });
      },
    });
    const read = api.data.domain.topologyChunked();
    if (repeated) {
      await expect(read).rejects.toThrow(/ETag mismatch/);
    } else {
      const current = await read;
      if (current.status !== "ready") throw new Error("Missing topology");
      expect(current.data.domainGenerationId).toBe("new");
      expect(current.data.topologyFingerprint).toBe("b".repeat(64));
    }
    expect(transfers).toEqual(["bytes=0-63", null, "bytes=0-63", null]);
  });

  it("binds a direct FMMT v3 read to its mesh generation and fingerprint", async () => {
    const body = makeQuadraticBuffer(4);
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async () => binaryResponse(body, { headers: {
        ...contractHeaders, "x-fullmag-domain-generation-id": "gen-A",
        "x-fullmag-mesh-topology-hash": "a".repeat(64),
      } }),
      requestIdFactory: () => "req-curved-direct",
    });
    const result = await api.data.domain.topology();
    if (result.status !== "ready") throw new Error("Missing topology");
    expect(result.data.domainGenerationId).toBe("gen-A");
    expect(result.data.topologyFingerprint).toBe("a".repeat(64));
  });

  it("loads both FMMT v3 geometry ranges under the same ETag as the CSR body", async () => {
    const body = makeQuadraticBuffer(700_000);
    const ranges: string[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (_url, init) => {
        const range = new Headers(init?.headers).get("range");
        if (!range) throw new Error("Expected a bounded topology range");
        ranges.push(range);
        const [start, end] = parseByteRange(range);
        return binaryResponse(body.slice(start, end + 1), {
          headers: {
            "content-range": `bytes ${start}-${end}/${body.byteLength}`,
            etag: '"topology-curved"',
            ...contractHeaders,
          },
          status: 206,
        });
      },
      requestIdFactory: () => "req-topology-curved-chunked",
    });
    const result = await api.data.domain.topologyChunked();
    if (result.status !== "ready") throw new Error("Expected ready curved topology");
    expect(result.data.formatVersion).toBe(3);
    expect(result.data.nodeCount).toBe(700_000);
    expect(result.data.quadraticGeometry?.edges).toHaveLength(12);
    expect(result.data.quadraticGeometry?.pointsM[2]).toBe(-0.125);
    expect(ranges).toContain(`bytes=${body.byteLength - 192}-${body.byteLength - 145}`);
    expect(ranges).toContain(`bytes=${body.byteLength - 144}-${body.byteLength - 1}`);
  });

  it("loads every FMMT v2 CSR section through chunked byte ranges", async () => {
    const topologyBuffer = makeLargeMixedTopologyBuffer();
    const observedRanges: string[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (_url, init) => {
        const range = new Headers(init?.headers).get("range");
        if (!range) throw new Error("Expected chunked topology request to use Range");
        observedRanges.push(range);
        const [start, end] = parseByteRange(range);
        return binaryResponse(topologyBuffer.slice(start, end + 1), {
          headers: {
            "content-range": `bytes ${start}-${end}/${topologyBuffer.byteLength}`,
            etag: '"topology-mixed"',
            ...contractHeaders,
          },
          status: 206,
        });
      },
      requestIdFactory: () => "req-topology-mixed-chunked",
    });

    const result = await api.data.domain.topologyChunked();

    expect(result.status).toBe("ready");
    if (result.status !== "ready") throw new Error("Expected ready mixed topology");
    expect(result.data.formatVersion).toBe(2);
    expect(Array.from(result.data.cellTypes ?? [])).toEqual([1, 2, 3]);
    expect(Array.from(result.data.cellOffsets ?? [])).toEqual([0, 4, 10, 15]);
    expect(Array.from(result.data.cellNodes ?? [])).toEqual([
      0, 1, 2, 3, 0, 1, 2, 4, 5, 6, 0, 1, 2, 3, 7,
    ]);
    expect(Array.from(result.data.facetTypes ?? [])).toEqual([1, 2]);
    expect(Array.from(result.data.facetRoles ?? [])).toEqual([1, 2]);
    expect(Array.from(result.data.facetOffsets ?? [])).toEqual([0, 3, 7]);
    expect(Array.from(result.data.facetNodes ?? [])).toEqual([0, 1, 2, 0, 1, 4, 3]);
    expect(Array.from(result.data.cellMarkers ?? [])).toEqual([10, 11, 12]);
    expect(Array.from(result.data.facetMarkers ?? [])).toEqual([20, 21]);
    expect(result.data.cellGlobalOrdinals).toEqual(new BigUint64Array([
      BigInt(10),
      BigInt("9007199254740993"),
      BigInt("18446744073709551615"),
    ]));
    expect(result.data.facetGlobalOrdinals).toEqual(new BigUint64Array([
      BigInt(20),
      BigInt("9007199254740995"),
    ]));
    expect(result.data.elementCount).toBe(3);
    expect(result.data.indices).toHaveLength(0);
    expect(result.data.elementMarkers).toBe(result.data.cellMarkers);
    expect(result.data.boundaryFaceCount).toBe(2);
    expect(result.data.boundaryFaces).toHaveLength(0);
    expect(result.data.boundaryMarkers).toBe(result.data.facetMarkers);
    expect(observedRanges[0]).toBe("bytes=0-63");
    expect(observedRanges).toHaveLength(15);
  });

  it.each([
    ["missing", null],
    ["changed", '"topology-changed"'],
  ])("rejects a %s ETag on a topology section range", async (_label, sectionEtag) => {
    const topologyBuffer = makeLargeMixedTopologyBuffer();
    let requestCount = 0;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (_url, init) => {
        const range = new Headers(init?.headers).get("range");
        if (!range) throw new Error("Expected chunked topology request to use Range");
        const [start, end] = parseByteRange(range);
        const headers = new Headers({
          "content-range": `bytes ${start}-${end}/${topologyBuffer.byteLength}`,
          ...contractHeaders,
        });
        headers.set("etag", requestCount++ === 0 ? '"topology-stable"' : sectionEtag ?? "");
        if (sectionEtag === null && requestCount > 1) headers.delete("etag");
        return binaryResponse(topologyBuffer.slice(start, end + 1), {
          headers,
          status: 206,
        });
      },
      requestIdFactory: () => "req-topology-etag-mutation",
    });

    await expect(api.data.domain.topologyChunked()).rejects.toThrow(/ETag mismatch.*(missing|changed)/);
  });

  it.each([
    ["missing", null],
    ["weak", 'W/"topology-weak"'],
  ])("rejects a %s header ETag before loading topology sections", async (_label, etag) => {
    const topologyBuffer = makeLargeMixedTopologyBuffer();
    let requestCount = 0;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (_url, init) => {
        requestCount += 1;
        const range = new Headers(init?.headers).get("range");
        if (!range) throw new Error("Expected chunked topology request to use Range");
        const [start, end] = parseByteRange(range);
        const headers = new Headers({
          "content-range": `bytes ${start}-${end}/${topologyBuffer.byteLength}`,
          ...contractHeaders,
        });
        if (etag !== null) headers.set("etag", etag);
        return binaryResponse(topologyBuffer.slice(start, end + 1), {
          headers,
          status: 206,
        });
      },
      requestIdFactory: () => "req-topology-header-etag",
    });

    await expect(api.data.domain.topologyChunked()).rejects.toThrow(/strong ETag/);
    expect(requestCount).toBe(1);
  });

  it("loads topology section ranges with bounded sequential concurrency", async () => {
    const topologyBuffer = makeLargeMixedTopologyBuffer();
    let activeRequests = 0;
    let maximumActiveRequests = 0;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (_url, init) => {
        activeRequests += 1;
        maximumActiveRequests = Math.max(maximumActiveRequests, activeRequests);
        await new Promise((resolve) => setTimeout(resolve, 1));
        const range = new Headers(init?.headers).get("range");
        if (!range) throw new Error("Expected chunked topology request to use Range");
        const [start, end] = parseByteRange(range);
        activeRequests -= 1;
        return binaryResponse(topologyBuffer.slice(start, end + 1), {
          headers: {
            "content-range": `bytes ${start}-${end}/${topologyBuffer.byteLength}`,
            etag: '"topology-sequential"',
            ...contractHeaders,
          },
          status: 206,
        });
      },
      requestIdFactory: () => "req-topology-sequential",
    });

    const result = await api.data.domain.topologyChunked();

    expect(result.status).toBe("ready");
    expect(maximumActiveRequests).toBe(1);
  });

  it.each([
    ["missing", () => null],
    ["wrong start", (start: number, end: number, total: number) => `bytes ${start + 1}-${end}/${total}`],
    ["wrong end", (start: number, end: number, total: number) => `bytes ${start}-${end - 1}/${total}`],
    ["wrong total", (start: number, end: number, total: number) => `bytes ${start}-${end}/${total + 1}`],
  ])(
    "rejects %s Content-Range metadata on a topology section",
    async (_label, mutateContentRange) => {
      const topologyBuffer = makeLargeMixedTopologyBuffer();
      let requestCount = 0;
      const api = new ControlRoomApi({
        baseUrl: "http://127.0.0.1:8765",
        fetchImpl: async (_url, init) => {
          const range = new Headers(init?.headers).get("range");
          if (!range) throw new Error("Expected chunked topology request to use Range");
          const [start, end] = parseByteRange(range);
          const headers = new Headers({ etag: '"topology-stable"', ...contractHeaders });
          const contentRange =
            requestCount++ === 0
              ? `bytes ${start}-${end}/${topologyBuffer.byteLength}`
              : mutateContentRange(start, end, topologyBuffer.byteLength);
          if (contentRange !== null) headers.set("content-range", contentRange);
          return binaryResponse(topologyBuffer.slice(start, end + 1), {
            headers,
            status: 206,
          });
        },
        requestIdFactory: () => "req-topology-content-range-mutation",
      });

      await expect(api.data.domain.topologyChunked()).rejects.toThrow(/Content-Range/);
    },
  );

  it("rejects topology above the explicit byte limit before section allocation", async () => {
    const header = makeLargeMixedTopologyBuffer().slice(0, 64);
    new DataView(header).setUint32(8, Math.floor(MAX_TOPOLOGY_BYTES / 24) + 1, true);
    let requestCount = 0;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async () => {
        requestCount += 1;
        return binaryResponse(header, {
          headers: {
            "content-range": "bytes 0-63/999999999",
            etag: '"topology-oversized"',
            ...contractHeaders,
          },
          status: 206,
        });
      },
      requestIdFactory: () => "req-topology-oversized",
    });

    await expect(api.data.domain.topologyChunked()).rejects.toThrow(/exceeds.*byte limit/);
    expect(requestCount).toBe(1);
  });

  it("schedules binary decoders through the configured binary decode scheduler", async () => {
    const diagnostics = new RequestDiagnosticsController();
    const decodeKinds: string[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      binaryDecodeScheduler: async ({ buffer, decodeInline, kind }) => {
        decodeKinds.push(kind);
        await Promise.resolve();
        return decodeInline(buffer);
      },
      diagnostics,
      fetchImpl: async (url) => {
        const path = new URL(String(url)).pathname;
        if (path === "/v2/sessions/current/data/domain/topology") {
          return binaryResponse(makeTopologyBuffer(), {
            headers: { etag: '"topology-scheduled"', ...contractHeaders },
          });
        }
        if (path === "/v2/sessions/current/meshing/meshes/shared-domain/quality/per-element") {
          return binaryResponse(makeMeshQualityDataBuffer(), {
            headers: { etag: '"quality-scheduled"', ...contractHeaders },
          });
        }
        if (path === "/v2/sessions/current/meshing/meshes/shared-domain/cross-section") {
          return binaryResponse(makeCrossSectionBuffer(), {
            headers: { etag: '"cross-section-scheduled"', ...contractHeaders },
          });
        }
        if (path === "/v2/sessions/current/meshing/meshes/shared-domain/cross-section/quality") {
          return binaryResponse(makeCrossSectionQualityBuffer(), {
            headers: {
              etag: '"cross-section-quality-scheduled"',
              ...contractHeaders,
            },
          });
        }
        if (path === "/v2/sessions/current/data/fields/m/samples/vector") {
          return binaryResponse(makeFieldVectorBuffer(), {
            headers: { etag: '"field-vector-scheduled"', ...contractHeaders },
          });
        }
        throw new Error(`Unexpected binary URL ${url}`);
      },
      requestIdFactory: () => "req-scheduled-binary",
    });

    const topology = await api.data.domain.topology();
    const quality = await api.meshing.sharedDomain.qualityData();
    const crossSection = await api.meshing.sharedDomain.crossSection({
      plane: "xy",
      positionPercent: 50,
    });
    const crossSectionQuality =
      await api.meshing.sharedDomain.crossSectionQuality({
        metric: "gamma",
        plane: "xy",
        positionPercent: 50,
      });
    const fieldVector = await api.data.fields.vector("m");

    expect(topology.status).toBe("ready");
    expect(quality.status).toBe("ready");
    expect(crossSection.status).toBe("ready");
    expect(crossSectionQuality.status).toBe("ready");
    expect(fieldVector.status).toBe("ready");
    if (topology.status !== "ready") {
      throw new Error(`Expected ready topology, received ${topology.status}`);
    }
    if (quality.status !== "ready") {
      throw new Error(`Expected ready quality data, received ${quality.status}`);
    }
    if (crossSection.status !== "ready") {
      throw new Error(`Expected ready cross-section, received ${crossSection.status}`);
    }
    if (crossSectionQuality.status !== "ready") {
      throw new Error(
        `Expected ready cross-section quality, received ${crossSectionQuality.status}`,
      );
    }
    if (fieldVector.status !== "ready") {
      throw new Error(`Expected ready field vector, received ${fieldVector.status}`);
    }
    expect(topology.data.nodeCount).toBe(4);
    expect(quality.data.elementCount).toBe(1);
    expect(crossSection.data.polygonCount).toBe(1);
    expect(crossSectionQuality.data.perElementQuality.length).toBe(1);
    expect(fieldVector.data.quantityId).toBe("m");
    expect(decodeKinds).toEqual([
      "topology",
      "mesh-quality-data",
      "cross-section",
      "cross-section-quality",
      "field-vector",
    ]);
    for (const path of [
      "/v2/sessions/current/data/domain/topology",
      "/v2/sessions/current/meshing/meshes/shared-domain/quality/per-element",
      "/v2/sessions/current/meshing/meshes/shared-domain/cross-section?plane=xy&position_percent=50",
      "/v2/sessions/current/meshing/meshes/shared-domain/cross-section/quality?metric=gamma&plane=xy&position_percent=50",
      "/v2/sessions/current/data/fields/m/samples/vector",
    ]) {
      expect(diagnostics.list()).toContainEqual(
        expect.objectContaining({
          detail: "decoded binary payload",
          durationMs: expect.any(Number),
          outcome: "ok",
          path,
        }),
      );
    }
  });

  it("preserves binary byte length when the decode scheduler transfers the buffer", async () => {
    const diagnostics = new RequestDiagnosticsController();
    const topologyBuffer = makeTopologyBuffer();
    const originalByteLength = topologyBuffer.byteLength;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      binaryDecodeScheduler: async ({ buffer, decodeInline }) => {
        const data = decodeInline(buffer.slice(0));
        structuredClone(buffer, { transfer: [buffer] });
        expect(buffer.byteLength).toBe(0);
        return data;
      },
      diagnostics,
      fetchImpl: async () =>
        binaryResponse(topologyBuffer, {
          headers: { etag: '"topology-transferred"', ...contractHeaders },
        }),
      requestIdFactory: () => "req-transferred-topology",
    });

    const result = await api.data.domain.topology();

    expect(result.status).toBe("ready");
    if (result.status !== "ready") {
      throw new Error(`Expected ready topology, received ${result.status}`);
    }
    expect(result.byteLength).toBe(originalByteLength);
    expect(diagnostics.list()).toContainEqual(
      expect.objectContaining({
        byteLength: originalByteLength,
        detail: "decoded binary payload",
        outcome: "ok",
        path: "/v2/sessions/current/data/domain/topology",
      }),
    );
  });

  it("emits performance measures around binary resource requests", async () => {
    const markSpy = vi.spyOn(performance, "mark");
    const measureSpy = vi.spyOn(performance, "measure");
    const clearMarksSpy = vi.spyOn(performance, "clearMarks");
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async () =>
        binaryResponse(makeTopologyBuffer(), {
          headers: { etag: '"topology-measured"', ...contractHeaders },
        }),
    });

    try {
      await expect(api.data.domain.topology()).resolves.toMatchObject({
        status: "ready",
      });

      expect(markSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology:start",
      );
      expect(markSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology:end",
      );
      expect(markSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology.transport:start",
      );
      expect(markSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology.transport:end",
      );
      expect(markSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology.decode:start",
      );
      expect(markSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology.decode:end",
      );
      expect(measureSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology",
        "fullmag.api.requestBinaryResource.topology:start",
        "fullmag.api.requestBinaryResource.topology:end",
      );
      expect(measureSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology.transport",
        "fullmag.api.requestBinaryResource.topology.transport:start",
        "fullmag.api.requestBinaryResource.topology.transport:end",
      );
      expect(measureSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology.decode",
        "fullmag.api.requestBinaryResource.topology.decode:start",
        "fullmag.api.requestBinaryResource.topology.decode:end",
      );
      expect(clearMarksSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology:start",
      );
      expect(clearMarksSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology:end",
      );
      expect(clearMarksSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology.transport:start",
      );
      expect(clearMarksSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology.transport:end",
      );
      expect(clearMarksSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology.decode:start",
      );
      expect(clearMarksSpy).toHaveBeenCalledWith(
        "fullmag.api.requestBinaryResource.topology.decode:end",
      );
    } finally {
      markSpy.mockRestore();
      measureSpy.mockRestore();
      clearMarksSpy.mockRestore();
    }
  });

  it("loads shared-domain per-element quality data through the v2 binary facade", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return binaryResponse(makeMeshQualityDataBuffer(), {
          headers: { etag: '"quality-data-1"', ...contractHeaders },
        });
      },
    });

    const result = await api.meshing.sharedDomain.qualityData();

    expect(result.status).toBe("ready");
    if (result.status !== "ready") {
      throw new Error(`Expected ready quality data, received ${result.status}`);
    }
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/meshing/meshes/shared-domain/quality/per-element",
    );
    expect(result.etag).toBe('"quality-data-1"');
    expect(result.data.elementCount).toBe(1);
    expect(Array.from(result.data.sicn ?? [])).toEqual([0.5]);
    expect(Array.from(result.data.gamma ?? [])).toEqual([0.25]);
  });

  it("loads only the requested CAD scene revision through the binary facade", async () => {
    const header = new TextEncoder().encode(JSON.stringify({version: 1, revision: 3, entities: []}));
    const bytes = new Uint8Array(8 + header.length);
    bytes.set([70, 77, 67, 69]);
    new DataView(bytes.buffer).setUint32(4, header.length, true);
    bytes.set(header, 8);
    let observed = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observed = String(url);
        return binaryResponse(bytes.buffer.slice(0), { headers: contractHeaders });
      },
    });
    const timeout = vi.spyOn(AbortSignal, "timeout");
    try {
      await api.meshing.cadEntities(3);
      expect(timeout).toHaveBeenCalledWith(375_000);
      timeout.mockClear();
      await api.meshing.cadEntities(3, { timeoutMs: 1_234 });
      expect(timeout).toHaveBeenCalledWith(1_234);
    } finally {
      timeout.mockRestore();
    }
    const result = await api.meshing.cadEntities(3);
    expect(observed).toMatch(/\/meshing\/cad-entities\.bin\?revision=3$/);
    expect(result).toMatchObject({ status: "ready", data: { revision: 3, entities: [] } });
    await expect(api.meshing.cadEntities(4)).rejects.toThrow(/revision/);
  });

  it("loads periodic face and node pairs through the v2 binary facade", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return binaryResponse(makePeriodicPairsBuffer(), {
          headers: {
            etag: '"periodic-pairs-41"',
            "x-fullmag-periodic-pairs-format": "FMPP.v1",
            ...contractHeaders,
          },
        });
      },
    });

    const result = await api.meshing.periodicPairsBinary();

    expect(result.status).toBe("ready");
    if (result.status !== "ready") {
      throw new Error(`Expected ready periodic pairs, received ${result.status}`);
    }
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/meshing/mesh/periodic_pairs.v1.bin",
    );
    expect(result.etag).toBe('"periodic-pairs-41"');
    expect(result.data).toEqual({
      pairs: [
        {
          facePairs: [
            { faceA: 101, faceB: 202, vertexPairs: [[7, 17]] },
          ],
          markerA: 10,
          markerB: 20,
          nodePairs: [[7, 17]],
          pairId: "x-minus",
        },
      ],
      revision: 41,
      status: "valid",
    });
  });

  it("loads mesh histogram-bin element selections through the v2 facade", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return jsonResponse({
          bin_index: 12,
          element_indices: [44, 45],
          mesh_id: "study_domain",
          metric: "characteristic_size",
          node_indices: [1, 2, 3, 4, 5],
          part_id: "airbox",
        });
      },
    });

    const result = await api.meshing.histogramBinElements({
      binIndex: 12,
      meshId: "study_domain",
      metric: "characteristic_size",
      partId: "airbox",
    });

    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/meshing/meshes/study_domain/parts/airbox/histogram-bins/characteristic_size/12/elements",
    );
    expect(result.element_indices).toEqual([44, 45]);
    expect(result.node_indices).toEqual([1, 2, 3, 4, 5]);
  });

  it("loads shared-domain cross-section geometry through the v2 binary facade", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return binaryResponse(makeCrossSectionBuffer(), {
          headers: { etag: '"cross-section-1"', ...contractHeaders },
        });
      },
    });

    const result = await api.meshing.sharedDomain.crossSection({
      includePolygons: true,
      includeWireframe: false,
      plane: "xz",
      positionPercent: 25,
    });

    expect(result.status).toBe("ready");
    if (result.status !== "ready") {
      throw new Error(`Expected ready cross-section, received ${result.status}`);
    }
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/meshing/meshes/shared-domain/cross-section?include_polygons=true&include_wireframe=false&plane=xz&position_percent=25",
    );
    expect(result.etag).toBe('"cross-section-1"');
    expect(result.data.polygonCount).toBe(1);
    expect(Array.from(result.data.parentElementIds)).toEqual([7]);
  });

  it("loads shared-domain cross-section image through the v2 binary facade", async () => {
    let observedUrl = "";
    const pngBytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47]).buffer;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return binaryResponse(pngBytes, {
          headers: {
            "content-type": "image/png",
            etag: '"cross-section-image-1"',
            ...contractHeaders,
          },
        });
      },
    });

    const result = await api.meshing.sharedDomain.crossSectionImage({
      colorScale: "viridis",
      filterExpression: ">=0.1",
      legend: true,
      metric: "gamma",
      plane: "xy",
      positionPercent: 50,
      resolution: 1024,
      rotationDegrees: 17,
      shrinkFactor: 0.95,
      wireframe: true,
    });

    expect(result.status).toBe("ready");
    if (result.status !== "ready") {
      throw new Error(`Expected ready cross-section image, received ${result.status}`);
    }
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/meshing/meshes/shared-domain/cross-section/image?color_scale=viridis&filter_expression=%3E%3D0.1&legend=true&metric=gamma&plane=xy&position_percent=50&resolution=1024&rotation_degrees=17&shrink_factor=0.95&wireframe=true",
    );
    expect(result.etag).toBe('"cross-section-image-1"');
    expect(result.byteLength).toBe(4);
    expect(Array.from(new Uint8Array(result.data))).toEqual([0x89, 0x50, 0x4e, 0x47]);
  });

  it("loads shared-domain cross-section quality through the v2 binary facade", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return binaryResponse(makeCrossSectionQualityBuffer(), {
          headers: { etag: '"cross-section-quality-1"', ...contractHeaders },
        });
      },
    });

    const result = await api.meshing.sharedDomain.crossSectionQuality({
      metric: "gamma",
      plane: "xy",
      positionPercent: 50,
    });

    expect(result.status).toBe("ready");
    if (result.status !== "ready") {
      throw new Error(`Expected ready cross-section quality, received ${result.status}`);
    }
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/meshing/meshes/shared-domain/cross-section/quality?metric=gamma&plane=xy&position_percent=50",
    );
    expect(result.etag).toBe('"cross-section-quality-1"');
    expect([...result.data.perElementQuality]).toEqual([0.25]);
    expect(result.data.range).toEqual({ min: 0.25, max: 0.25 });
  });

  it("preserves the stable unsupported code from every mixed cross-section resource", async () => {
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async () =>
        new Response(
          JSON.stringify({
            code: "mixed_topology_not_supported",
            error:
              "mixed_topology_not_supported: cross-section slicing is tet4-only",
            message:
              "mixed_topology_not_supported: cross-section slicing is tet4-only",
          }),
          {
            headers: {
              "content-type": "application/json",
              ...contractHeaders,
            },
            status: 409,
          },
        ),
    });

    const requests = [
      () =>
        api.meshing.sharedDomain.crossSection({
          plane: "xy",
          positionPercent: 50,
        }),
      () =>
        api.meshing.sharedDomain.crossSectionImage({
          metric: "gamma",
          plane: "xy",
          positionPercent: 50,
        }),
      () =>
        api.meshing.sharedDomain.crossSectionQuality({
          metric: "gamma",
          plane: "xy",
          positionPercent: 50,
        }),
    ];

    for (const request of requests) {
      await expect(request()).rejects.toMatchObject({
        code: "mixed_topology_not_supported",
        status: 409,
      } satisfies Partial<ControlRoomApiError>);
    }
  });

  it("returns not-modified for fresh binary topology resources", async () => {
    const api = new ControlRoomApi({
      fetchImpl: async () =>
        new Response(null, {
          headers: { etag: '"topology-2"', ...contractHeaders },
          status: 304,
        }),
    });

    await expect(
      api.data.domain.topology({ etag: '"topology-2"' }),
    ).resolves.toEqual({
      etag: '"topology-2"',
      status: "not-modified",
    });
  });

  it("allows missing contract version only on binary data-plane responses", async () => {
    const api = new ControlRoomApi({
      fetchImpl: async () =>
        new Response(makeTopologyBuffer(), {
          headers: { etag: '"topology-2"' },
        }),
    });

    await expect(api.data.domain.topology()).resolves.toMatchObject({
      etag: '"topology-2"',
      status: "ready",
    });
  });

  it("rejects wrong contract version on binary data-plane responses", async () => {
    const api = new ControlRoomApi({
      fetchImpl: async () => binaryResponse(makeTopologyBuffer(), {
        headers: {
          "x-api-contract-version": "0.9.0",
          etag: '"topology-2"',
        },
      }),
    });

    await expect(api.data.domain.topology()).rejects.toMatchObject({
      status: 0,
      message: "API contract version mismatch: expected 1.0.0, got 0.9.0",
    });
  });

  it("returns not-applicable for absent binary topology resources", async () => {
    const api = new ControlRoomApi({
      fetchImpl: async () =>
        new Response(null, {
          headers: contractHeaders,
          status: 204,
        }),
    });

    await expect(api.data.domain.topology()).resolves.toEqual({
      etag: null,
      status: "not-applicable",
    });
  });

  it("treats 304 JSON resources as not modified instead of API errors", async () => {
    const api = new ControlRoomApi({
      fetchImpl: async () =>
        new Response(null, {
          headers: { etag: '"manifest-1"', ...contractHeaders },
          status: 304,
        }),
    });

    await expect(api.meshing.sharedDomainManifest()).resolves.toBeNull();
  });

  it("loads stage autosave metadata through the artifact resource facade", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return new Response(JSON.stringify([{
          kind: "stage_autosave",
          path: "main.autosave.json",
          stage_autosave: {
            download_path: null,
            format: "zarr",
            layout: "continuous",
            resource_path: "main.zarr",
            schema_version: "fullmag.stage_autosave.artifact.v1",
            stages: [{
              complete: false,
              download_path: null,
              field_quantities: ["m"],
              field_sample_count: 1,
              stage_id: "relax",
              stage_index: 0,
              resource_path: "main.zarr",
              status: "running",
              table_quantities: ["step", "mx"],
              table_sample_count: 2,
            }],
            target: "main",
          },
        }]), { headers: contractHeaders });
      },
    });

    const artifacts = await api.data.artifacts.list();
    expect(observedUrl).toBe("http://127.0.0.1:8765/v2/sessions/current/data/artifacts");
    expect(artifacts[0].stage_autosave?.stages[0]).toMatchObject({
      stage_id: "relax",
      status: "running",
      table_sample_count: 2,
    });
  });

  it("propagates aborted binary resource requests", async () => {
    const controller = new AbortController();
    const abortError = new DOMException("aborted", "AbortError");
    const api = new ControlRoomApi({
      fetchImpl: async () => {
        controller.abort();
        throw abortError;
      },
    });

    await expect(
      api.data.domain.topology({ signal: controller.signal }),
    ).rejects.toBe(abortError);
  });

  it("queries scoped field vectors without exposing endpoint strings to modules", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return binaryResponse(makeFieldVectorBuffer(), {
          headers: { etag: '"field-1"', ...contractHeaders },
        });
      },
    });

    const result = await api.data.fields.vector("m", {
      component: "full",
      scope_id: "part-1",
      scope_kind: "part",
    });

    expect(result.status).toBe("ready");
    if (result.status !== "ready") {
      throw new Error(`Expected ready field vector, received ${result.status}`);
    }
    expect(result.data.quantityId).toBe("m");
    expect(Array.from(result.data.values)).toEqual([1, 0, -1]);
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/fields/m/samples/vector?component=full&scope_id=part-1&scope_kind=part",
    );
  });

  it("queries an owner-qualified FDM region field without collapsing its identity", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return binaryResponse(makeFieldVectorBuffer(), {
          headers: { etag: '"field-owner-b"', ...contractHeaders },
        });
      },
    });

    await api.data.fields.fdmVector("m", {
      component: "full",
      owner_object_id: "body-b",
      scope_id: "shared",
      scope_kind: "region",
    });

    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/fields/m/samples/vector?component=full&owner_object_id=body-b&scope_id=shared&scope_kind=region",
    );
  });

  it("queries hysteresis snapshot field vectors through the data-plane facade", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return binaryResponse(makeFieldVectorBuffer(), {
          headers: { etag: '"field-1"', ...contractHeaders },
        });
      },
    });

    const result = await api.data.fields.vector("m", {
      component: "full",
      scope_kind: "full",
      snapshot_id: "hysteresis-stage-1-point-4",
      stage_id: "hysteresis-1",
    });

    expect(result.status).toBe("ready");
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/fields/m/samples/vector?component=full&scope_kind=full&snapshot_id=hysteresis-stage-1-point-4&stage_id=hysteresis-1",
    );
  });

  it("queries phase-rotated frequency-response field vectors through the data-plane facade", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return binaryResponse(makeFieldVectorBuffer(), {
          headers: { etag: '"field-1"', ...contractHeaders },
        });
      },
    });

    const result = await api.data.fields.vector(
      "analysis:frequency-response:frequency-0003",
      {
        component: "full",
        phase_rad: 1.25,
        view: "phase_rotated_real",
      },
    );

    expect(result.status).toBe("ready");
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/fields/analysis%3Afrequency-response%3Afrequency-0003/samples/vector?component=full&phase_rad=1.25&view=phase_rotated_real",
    );
  });

  it("canonicalizes field vector quantity aliases at the v2 data facade boundary", async () => {
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrl = String(url);
        return binaryResponse(makeFieldVectorBuffer(), {
          headers: { etag: '"field-1"', ...contractHeaders },
        });
      },
    });

    const result = await api.data.fields.vector("h_demag", {
      component: "full",
      scope_id: "part:__air__",
      scope_kind: "airbox",
    });

    expect(result.status).toBe("ready");
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/data/fields/H_demag/samples/vector?component=full&scope_id=part%3A__air__&scope_kind=airbox",
    );
  });

  it("handles binary resource request failures safely without throwing TypeError in error formatter", async () => {
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async () => {
        const resp = new Response("Resource not found", {
          headers: contractHeaders,
          status: 404,
        });
        // Simulate a response whose body has already been consumed (typical for parseAs: arrayBuffer clients)
        Object.defineProperty(resp, "text", {
          value: async () => {
            throw new TypeError("Failed to execute 'text' on 'Response': body stream already read");
          },
        });
        return resp;
      },
    });

    await expect(api.data.fields.vector("H_demag")).rejects.toThrow(
      "Request failed with status 404"
    );
  });

  it("records an exact terminal diagnostic when a successful binary response fails decoding", async () => {
    const diagnostics = new RequestDiagnosticsController();
    const invalid = makeFieldVectorBuffer();
    new Uint8Array(invalid)[0] = "X".charCodeAt(0);
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      diagnostics,
      fetchImpl: async () =>
        binaryResponse(invalid, {
          headers: { etag: '"bad-field"', ...contractHeaders },
        }),
      requestIdFactory: () => "req-decode-error",
    });

    await expect(api.data.fields.vector("m")).rejects.toThrow(
      /Invalid FMVP magic/,
    );

    expect(diagnostics.list()).toContainEqual(
      expect.objectContaining({
        byteLength: invalid.byteLength,
        detail: "binary decode failed",
        direction: "rx",
        outcome: "error",
        path: "/v2/sessions/current/data/fields/m/samples/vector",
        requestId: "binary-payload",
        resourceKey: "/v2/sessions/current/data/fields/m/samples/vector",
        status: 200,
      }),
    );
    expect(JSON.stringify(diagnostics.list())).not.toContain(
      "Invalid FMVP magic",
    );
  });

  it("does not log 'binary decode failed' when a binary decode is aborted (B3-10)", async () => {
    const diagnostics = new RequestDiagnosticsController();
    const valid = makeFieldVectorBuffer();
    const controller = new AbortController();
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      diagnostics,
      binaryDecodeScheduler: async () => {
        controller.abort();
        const err = new Error("The operation was aborted");
        err.name = "AbortError";
        throw err;
      },
      fetchImpl: async () =>
        binaryResponse(valid, {
          headers: { etag: '"ok-field"', ...contractHeaders },
        }),
      requestIdFactory: () => "req-decode-abort",
    });

    await expect(
      api.data.fields.vector("m", { signal: controller.signal }),
    ).rejects.toThrow(/aborted/i);

    expect(
      diagnostics.list().some((entry) => entry.detail === "binary decode failed"),
    ).toBe(false);
  });

  it("patches visualization state through the typed v2 facade", async () => {
    let observedInit: RequestInit | undefined;
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        observedUrl = String(url);
        observedInit = init;
        return jsonResponse({ active_quantity_id: "m" });
      },
    });

    const result = await api.visualization.patch({
      active_quantity_id: "m",
      vector_glyphs: true,
    });

    expect(result).toEqual({ active_quantity_id: "m" });
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/visualization/state",
    );
    expect(observedInit?.method).toBe("PATCH");
    expect(parseRequestBody(observedInit?.body)).toEqual({
      active_quantity_id: "m",
      vector_glyphs: true,
    });
  });

  it("returns the authoritative visualization PATCH response request id", async () => {
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async () =>
        jsonResponse(
          { active_quantity_id: "m", revision: 42 },
          { headers: { "x-request-id": "patch-response-42" } },
        ),
    });

    const result = await api.visualization.patchWithResponseIdentity({
      active_quantity_id: "m",
    });

    expect(result).toEqual({
      data: { active_quantity_id: "m", revision: 42 },
      requestId: "patch-response-42",
    });
  });

  it("posts visualization client acknowledgements through the typed v2 facade", async () => {
    let observedInit: RequestInit | undefined;
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        observedUrl = String(url);
        observedInit = init;
        return jsonResponse({
          client_id: "browser-1",
          revision: 41,
          status: "rendered",
        });
      },
    });

    const result = await api.visualization.ack({
      client_id: "browser-1",
      effective_render_mode: "surface",
      revision: 41,
      status: "rendered",
      viewport_id: "viewport-main",
    });

    expect(result).toEqual({
      client_id: "browser-1",
      revision: 41,
      status: "rendered",
    });
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/visualization/client-acks",
    );
    expect(observedInit?.method).toBe("POST");
    expect(parseRequestBody(observedInit?.body)).toEqual({
      client_id: "browser-1",
      effective_render_mode: "surface",
      revision: 41,
      status: "rendered",
      viewport_id: "viewport-main",
    });
  });

  it("exposes scene readiness, universe, and shared-domain manifest through facade methods", async () => {
    const seenUrls: string[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        seenUrls.push(String(url));
        return jsonResponse({ revision: seenUrls.length });
      },
    });

    await api.model.scene();
    await api.model.readiness();
    await api.model.physicsGraph();
    await api.model.universe();
    await api.meshing.sharedDomainManifest();

    expect(seenUrls).toEqual([
      "http://127.0.0.1:8765/v2/sessions/current/model/scene",
      "http://127.0.0.1:8765/v2/sessions/current/model/readiness",
      "http://127.0.0.1:8765/v2/sessions/current/model/physics-graph",
      "http://127.0.0.1:8765/v2/sessions/current/model/universe",
      "http://127.0.0.1:8765/v2/sessions/current/meshing/meshes/shared-domain/manifest",
    ]);
  });

  it("commits geometry authoring transactions through the v2 model transaction resource", async () => {
    let observedInit: RequestInit | undefined;
    let observedUrl = "";
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        observedUrl = String(url);
        observedInit = init;
        return jsonResponse({
          committed_scene: { objects: [{ id: "box-1" }], revision: 12 },
          scene_revision: 12,
          transaction_kind: "create_object",
        });
      },
    });

    const response = await api.model.commitTransaction({
      base_revision: 11,
      geometry: { kind: "box", size: [1, 2, 3] },
      kind: "create_object",
      name: "Box 1",
      object_id: "box-1",
      transform: { rotation: [0, 0, 0], translation: [0, 0, 0] },
    });

    expect(response.scene_revision).toBe(12);
    expect(response.committed_scene).toEqual({
      objects: [{ id: "box-1" }],
      revision: 12,
    });
    expect(observedUrl).toBe(
      "http://127.0.0.1:8765/v2/sessions/current/model/transactions",
    );
    expect(observedInit?.method).toBe("POST");
    expect(parseRequestBody(observedInit?.body)).toEqual({
      base_revision: 11,
      geometry: { kind: "box", size: [1, 2, 3] },
      kind: "create_object",
      name: "Box 1",
      object_id: "box-1",
      transform: { rotation: [0, 0, 0], translation: [0, 0, 0] },
    });
  });

  it("mutates geometry objects through v2 model object facade methods", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({ revision: requests.length });
      },
    });

    await api.model.createObject({
      base_revision: 1,
      geometry: { kind: "box" },
      name: "Box",
      object_id: "box",
    });
    await api.model.patchObject("box", {
      base_revision: 2,
      name: "Box updated",
      transform: { translation: [1, 0, 0] },
    });
    await api.model.patchObjectGeometry("box", {
      base_revision: 3,
      geometry: { kind: "box", size: [2, 2, 2] },
    });
    await api.model.deleteObject("box");

    expect(requests).toEqual([
      {
        body: {
          base_revision: 1,
          geometry: { kind: "box" },
          name: "Box",
          object_id: "box",
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/objects",
      },
      {
        body: {
          base_revision: 2,
          name: "Box updated",
          transform: { translation: [1, 0, 0] },
        },
        method: "PATCH",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/objects/box",
      },
      {
        body: {
          base_revision: 3,
          geometry: { kind: "box", size: [2, 2, 2] },
        },
        method: "PATCH",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/objects/box/geometry",
      },
      {
        body: null,
        method: "DELETE",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/objects/box",
      },
    ]);
  });

  it("loads geometry diagnostics and mesh build resources through facade methods", async () => {
    const seenUrls: string[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        seenUrls.push(String(url));
        return jsonResponse({ revision: seenUrls.length });
      },
    });

    await api.model.geometry.capabilities();
    await api.model.geometry.validation();
    await api.model.geometry.diagnostics();
    await api.model.geometry.realization();
    await api.meshing.builds.current();
    await api.meshing.builds.latestSuccessful();
    await api.meshing.periodicPairs();
    await api.meshing.objectReport("box");
    await api.meshing.objectQuality("box");
    await api.meshing.regionQuality("film:core");

    expect(seenUrls).toEqual([
      "http://127.0.0.1:8765/v2/sessions/current/model/geometry/capabilities",
      "http://127.0.0.1:8765/v2/sessions/current/model/geometry/validation",
      "http://127.0.0.1:8765/v2/sessions/current/model/geometry/diagnostics",
      "http://127.0.0.1:8765/v2/sessions/current/model/geometry/realizations/current",
      "http://127.0.0.1:8765/v2/sessions/current/meshing/builds/current",
      "http://127.0.0.1:8765/v2/sessions/current/meshing/builds/latest-successful",
      "http://127.0.0.1:8765/v2/sessions/current/meshing/mesh/periodic_pairs.v1",
      "http://127.0.0.1:8765/v2/sessions/current/meshing/meshes/objects/box/report",
      "http://127.0.0.1:8765/v2/sessions/current/meshing/meshes/objects/box/quality",
      "http://127.0.0.1:8765/v2/sessions/current/meshing/meshes/regions/film%3Acore/quality",
    ]);
  });

  it("loads runtime diagnostics through facade methods", async () => {
    const seenUrls: string[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        seenUrls.push(String(url));
        return jsonResponse({
          aggregates: { average_total_ns: 0, sample_count: 0 },
          artifact_refs: [],
          config: { enabled: false, emit_engine_log: false, max_samples: 128, persist_artifact: false, sample_every: 1 },
          devices: [],
          entries: [],
          latest_samples: [],
          revision: 1,
          state: "disabled",
          status: "ok",
          threading: null,
          total: 0,
        });
      },
    });

    await api.diagnostics.engineLog();
    await api.diagnostics.cpuTelemetry();
    await api.diagnostics.gpuTelemetry();
    await api.diagnostics.solverProfile();

    expect(seenUrls).toEqual([
      "http://127.0.0.1:8765/v2/sessions/current/diagnostics/engine-log",
      "http://127.0.0.1:8765/v2/sessions/current/diagnostics/cpu",
      "http://127.0.0.1:8765/v2/sessions/current/diagnostics/gpu",
      "http://127.0.0.1:8765/v2/sessions/current/diagnostics/solver-profile",
    ]);
  });

  it("posts session import requests through persistence facade methods", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({ inspection: {}, restore_class: "logical_resume", session_id: "s1", warnings: [] });
      },
    });

    await api.persistence.imports.inspect({ fms_base64: "abc" });
    await api.persistence.imports.commit({
      fms_base64: "abc",
      restore_mode: "resume",
    });

    expect(requests).toEqual([
      {
        body: { fms_base64: "abc" },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/persistence/imports/inspections",
      },
      {
        body: { fms_base64: "abc", restore_mode: "resume" },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/persistence/imports",
      },
    ]);
  });

  it("materializes a pinned project run without a current-session target", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({
          run_id: "run-1",
          catalog_revision: 1,
          task_ids: ["task-1"],
          execution_state: "pending_preparation",
        });
      },
    });

    const result = await api.persistence.projects.materializeRun("project-1", "run-1");
    expect(result.execution_state).toBe("pending_preparation");
    expect(requests).toEqual([{
      body: null,
      method: "POST",
      url: "http://127.0.0.1:8765/v2/persistence/projects/project-1/runs/run-1/materialization",
    }]);
  });

  it("posts the script to the from-script resource with explicit consent and surfaces a typed 422", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    let respondWithFailure = false;
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        if (respondWithFailure) {
          return jsonResponse(
            { code: "script_export_failed", message: "script_export_failed: boom" },
            { status: 422 },
          );
        }
        return jsonResponse({ project_id: "project-1", name: "demo" });
      },
    });
    const request = {
      source: { name: "demo.py", text: "import fullmag as fm\n" },
      project_name: "demo",
      consent: { executed_by_user: true },
    };

    await api.persistence.projects.fromScript(request);
    expect(requests).toEqual([{
      body: request,
      method: "POST",
      url: "http://127.0.0.1:8765/v2/persistence/projects/from-script",
    }]);

    respondWithFailure = true;
    await expect(api.persistence.projects.fromScript(request)).rejects.toMatchObject({
      status: 422,
      code: "script_export_failed",
    });
  });

  it("requests durable cancellation for the exact project run task", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({
          disposition: "accepted",
          run_id: "run-1",
          task_id: "task-1",
          command_id: "command-1",
          lifecycle: "stopping",
          catalog_revision: 4,
        });
      },
    });

    const result = await api.persistence.projects.cancelRunTask(
      "project-1",
      "run-1",
      "task-1",
      { reason: "Cancelled by operator from Control Room" },
    );

    expect(result.catalog_revision).toBe(4);
    expect(requests).toEqual([{
      body: { reason: "Cancelled by operator from Control Room" },
      method: "POST",
      url: "http://127.0.0.1:8765/v2/persistence/projects/project-1/runs/run-1/tasks/task-1/cancellation",
    }]);
  });

  it("requests a durable task retry with its stable retry identity", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({
          disposition: "accepted",
          run_id: "run-1",
          task_id: "task-1",
          retry_id: "retry-1",
          previous_attempt_id: "attempt-1",
          previous_ownership_epoch: 2,
          lifecycle: "queued",
          catalog_revision: 5,
        });
      },
    });
    const request = { retry_id: "retry-1", expected_catalog_revision: 4 };

    const result = await api.persistence.projects.retryRunTask(
      "project-1",
      "run-1",
      "task-1",
      request,
    );

    expect(result).toMatchObject({
      disposition: "accepted",
      lifecycle: "queued",
      catalog_revision: 5,
      retry_id: request.retry_id,
    });
    expect(requests).toEqual([{
      body: request,
      method: "POST",
      url: "http://127.0.0.1:8765/v2/persistence/projects/project-1/runs/run-1/tasks/task-1/retry",
    }]);
  });

  it("sends the local operator capability in x-fullmag-operator-token while preserving API Bearer auth", async () => {
    let observedHeaders = new Headers();
    const api = new ControlRoomApi({
      authToken: "api-bearer-secret",
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (_url, init) => {
        observedHeaders = new Headers(init?.headers);
        return jsonResponse({});
      },
    });
    const request: PublishExecutionProfileRequest = {
      expected_revision: 0,
      client_intent_id: "profile-intent-1",
      profile: {
        schema_version: "execution_profile.v1",
        profile_id: "exec:interactive",
        version: "1",
        defaults: {},
      },
    };

    await api.platform.publishComputeProfile(request, {
      operatorCapability: "a".repeat(32),
    });

    expect(observedHeaders.get("x-fullmag-operator-token")).toBe("a".repeat(32));
    expect(observedHeaders.get("authorization")).toBe("Bearer api-bearer-secret");
  });

  it("reads a durable project run without a current-session target", async () => {
    const requests: Array<{ method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({ method: init?.method, url: String(url) });
        return jsonResponse({
          project_id: "project-1",
          run_id: "run-1",
          payload_fingerprint: "a".repeat(64),
          requested_execution: { backend: "fdm", device: "cpu", precision: "double", mode: "strict" },
          catalog_state: "materialized",
          catalog_revision: 1,
          tasks: [{ task_id: "task-1", lifecycle: "accepted", readiness: { state: "blocked", reason: "preparation" } }],
        });
      },
    });

    const result = await api.persistence.projects.getRun("project-1", "run-1");
    expect(result.catalog_state).toBe("materialized");
    expect(result.tasks[0]?.task_id).toBe("task-1");
    expect(requests).toEqual([{
      method: "GET",
      url: "http://127.0.0.1:8765/v2/persistence/projects/project-1/runs/run-1",
    }]);
  });

  it("reads a pinned historical scalar without using the current session", async () => {
    const requests: Array<{ method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({ method: init?.method, url: String(url) });
        return jsonResponse({
          project_id: "project-1",
          run_id: "run-1",
          solution_set_id: "set-1",
          revision: "9007199254740993",
          member_id: "member-1",
          artifact_id: "artifact-1",
          value_si: -1,
          unit: "J",
        });
      },
    });

    const result = await api.persistence.projects.solutionScalar(
      "project-1",
      "run-1",
      "set-1",
      "9007199254740993",
      "member-1",
      "artifact-1",
    );
    expect(result.revision).toBe("9007199254740993");
    expect(result.value_si).toBe(-1);
    expect(requests).toEqual([{
      method: "GET",
      url: "http://127.0.0.1:8765/v2/persistence/projects/project-1/runs/run-1/solution-sets/set-1/revisions/9007199254740993/members/member-1/artifacts/artifact-1/scalar",
    }]);
  });

  it("lists durable project runs with an explicit cursor", async () => {
    const requests: Array<{ method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({ method: init?.method, url: String(url) });
        return jsonResponse({ project_id: "project-1", runs: [], next_cursor: null });
      },
    });

    const result = await api.persistence.projects.listRuns("project-1", {
      limit: 10,
      cursor: "run-prev",
    });
    expect(result.project_id).toBe("project-1");
    expect(requests).toHaveLength(1);
    expect(requests[0]?.method).toBe("GET");
    const url = new URL(requests[0]!.url);
    expect(url.pathname).toBe("/v2/persistence/projects/project-1/runs");
    expect(url.searchParams.get("limit")).toBe("10");
    expect(url.searchParams.get("cursor")).toBe("run-prev");
  });

  it("submits and pages project batches through the typed persistence facade", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const batchRequest: ProjectBatchSubmitRequest = {
      archive_base64: "Zg==",
      idempotency_key: "submit-batch-1",
      batch_request: { batch_id: "batch-1" },
      study_plan: { schema_version: "study_plan.v2" },
      study_problem_catalog: { schema_version: "study_problem_catalog.v3" },
      asset_paths: {},
    };
    const accepted: ProjectBatchSubmitResource = {
      disposition: "accepted",
      batch_id: "batch-1",
      manifest_sha256: "a".repeat(64),
      case_count: 2,
    };
    const batchPage: ProjectBatchListResource = {
      project_id: "project-1",
      batches: [{
        batch_id: "batch-1",
        accepted_at: "2026-10-07T00:00:00Z",
        manifest_sha256: accepted.manifest_sha256,
        case_count: 2,
        max_parallel_cases: 2,
        failure_policy: "continue_independent",
        published_case_count: 0,
        command_revision: 0,
        expansion_state: "pending",
      }],
      next_cursor: null,
    };
    const casesPage: ProjectBatchCasesResource = {
      batch_id: "batch-1",
      axes: [{ name: "field_z", canonical_unit: "T" }],
      cases: [{
        case_id: "case-" + "b".repeat(64),
        planned_run_id: "run-planned-1",
        parameter_tuple: { field_z: -0.01 },
        state: "pending_expansion",
      }],
      next_cursor: null,
    };
    const commandRequest: ProjectBatchCommandRequest = {
      action: "pause_admission",
      command_id: "command-1",
      expected_revision: 0,
      reason: "Pause from inspector",
    };
    const commandAccepted: ProjectBatchCommandResource = {
      action: "pause_admission",
      batch_id: "batch-1",
      command_id: "command-1",
      command_revision: 1,
      disposition: "accepted",
      expansion_state: "paused",
      revision: 0,
    };
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (input, init) => {
        const url = String(input);
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url,
        });
        if (init?.method === "POST") {
          return url.endsWith("/commands")
            ? jsonResponse(commandAccepted, { status: 202 })
            : jsonResponse(accepted, { status: 201 });
        }
        if (url.includes("/cases")) return jsonResponse(casesPage);
        return jsonResponse(batchPage);
      },
    });

    const submitted = await api.persistence.projects.submitBatch("project-1", batchRequest);
    const batchQuery: ProjectBatchListQuery = { limit: 25, cursor: "batch-prev" };
    const listed = await api.persistence.projects.listBatches("project-1", batchQuery);
    const casesQuery: ProjectBatchCasesQuery = { limit: 10 };
    const cases = await api.persistence.projects.listBatchCases(
      "project-1", "batch-1", casesQuery,
    );
    const commanded = await api.persistence.projects.commandBatch(
      "project-1", "batch-1", commandRequest,
    );

    expect(submitted).toEqual(accepted);
    expect(listed).toEqual(batchPage);
    expect(cases).toEqual(casesPage);
    expect(commanded).toEqual(commandAccepted);
    expect(requests.map(({ method, url }) => ({ method, url: new URL(url).pathname }))).toEqual([
      { method: "POST", url: "/v2/persistence/projects/project-1/batches" },
      { method: "GET", url: "/v2/persistence/projects/project-1/batches" },
      { method: "GET", url: "/v2/persistence/projects/project-1/batches/batch-1/cases" },
      { method: "POST", url: "/v2/persistence/projects/project-1/batches/batch-1/commands" },
    ]);
    expect(requests[0]?.body).toEqual(batchRequest);
    const batchListUrl = new URL(requests[1]!.url);
    expect(batchListUrl.searchParams.get("limit")).toBe("25");
    expect(batchListUrl.searchParams.get("cursor")).toBe("batch-prev");
    expect(new URL(requests[2]!.url).searchParams.get("limit")).toBe("10");
    expect(requests[3]?.body).toEqual(commandRequest);
  });

  it("loads and patches object interaction resources through v2 model facade methods", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({
          enabled: true,
          interaction_kind: "uniaxial_anisotropy",
          object_id: "free layer",
          params: { axis: [0, 0, 1], ku1: 1200 },
          present: true,
        });
      },
    });

    const loaded = await api.model.objectInteraction(
      "free layer",
      "uniaxial_anisotropy",
    );
    const patched = await api.model.patchObjectInteraction(
      "free layer",
      "uniaxial_anisotropy",
      {
        enabled: true,
        params: { axis: [0, 0, 1], ku1: 1200 },
        present: true,
      },
    );

    expect(loaded.interaction_kind).toBe("uniaxial_anisotropy");
    expect(patched.params).toEqual({ axis: [0, 0, 1], ku1: 1200 });
    expect(requests).toEqual([
      {
        body: null,
        method: "GET",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/objects/free%20layer/interactions/uniaxial_anisotropy",
      },
      {
        body: {
          enabled: true,
          params: { axis: [0, 0, 1], ku1: 1200 },
          present: true,
        },
        method: "PATCH",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/objects/free%20layer/interactions/uniaxial_anisotropy",
      },
    ]);
  });

  it("loads and patches material, authored region, and realized region resources through v2 model facade methods", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        if (String(url).includes("/model/region-diagnostics")) {
          return jsonResponse({
            diagnostics: [],
            scene_revision: 3,
          });
        }
        if (String(url).includes("/model/realized-regions")) {
          return jsonResponse({
            geometry_realization_revision: 5,
            regions: [
              {
                bounds_max: [1, 1, 1],
                bounds_min: [0, 0, 0],
                enabled: true,
                interaction_refs: [],
                material_ref: "mat:free layer",
                mesh_part_ids: [],
                name: "free layer",
                region_id: "region:free-layer",
                source: "realized_geometry_region",
                source_body_ids: ["body:1"],
                source_object_ids: ["free-layer"],
              },
            ],
            scene_revision: 4,
          });
        }
        if (String(url).includes("/model/regions")) {
          return jsonResponse({
            geometry_realization_revision: 2,
            regions: [],
            scene_revision: 1,
          });
        }
        return jsonResponse({
          id: "mat:free layer",
          name: "Free layer",
          properties: { Aex: 1e-11, Dind: null, Ms: 8e5, alpha: 0.02 },
          revision: requests.length,
        });
      },
    });

    const material = await api.model.material("mat:free layer");
    const patchedMaterial = await api.model.patchMaterial("mat:free layer", {
      name: "Free layer updated",
      properties: { Aex: 1.2e-11, Dind: null, Ms: 8e5, alpha: 0.03 },
    });
    const regions = await api.model.regions();
    const realizedRegions = await api.model.realizedRegions();
    const regionDiagnostics = await api.model.regionDiagnostics();
    await api.model.patchRegion("region:free layer", {
      enabled: false,
      name: "free",
    });

    expect(material.id).toBe("mat:free layer");
    expect(patchedMaterial.properties.alpha).toBe(0.02);
    expect(regions.scene_revision).toBe(1);
    expect(realizedRegions.scene_revision).toBe(4);
    expect(realizedRegions.regions[0]?.source).toBe("realized_geometry_region");
    expect(regionDiagnostics.scene_revision).toBe(3);
    expect(requests).toEqual([
      {
        body: null,
        method: "GET",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/materials/mat%3Afree%20layer",
      },
      {
        body: {
          name: "Free layer updated",
          properties: { Aex: 1.2e-11, Dind: null, Ms: 8e5, alpha: 0.03 },
        },
        method: "PATCH",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/materials/mat%3Afree%20layer",
      },
      {
        body: null,
        method: "GET",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/regions",
      },
      {
        body: null,
        method: "GET",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/realized-regions",
      },
      {
        body: null,
        method: "GET",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/region-diagnostics",
      },
      {
        body: {
          enabled: false,
          name: "free",
        },
        method: "PATCH",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/regions/region%3Afree%20layer",
      },
    ]);
  });

  it("loads mesh region membership through the v2 data facade", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({
          boundary_face_indices: [0],
          element_indices: [0, 2],
          mesh_id: "mesh:shared-domain",
          mesh_part_ids: [],
          mesh_revision: 41,
          node_indices: [0, 1, 2, 3],
          owner_object_id: "film",
          realization_method: "shape_centroid_geometry_projection_v1",
          realization_warnings: [
            "geometry_projection uses node and centroid membership; it is not a conformal mesh part",
          ],
          region_id: "film:core",
          source: "geometry_projection",
        });
      },
    });

    const membership = await api.data.meshRegionMembership("film", "film:core");

    expect(membership.source).toBe("geometry_projection");
    expect(membership.element_indices).toEqual([0, 2]);
    expect(requests).toEqual([
      {
        body: null,
        method: "GET",
        url: "http://127.0.0.1:8765/v2/sessions/current/data/mesh-region-membership/film%3Acore?owner_object_id=film",
      },
    ]);
  });

  it("loads mesh region membership list through the v2 data facade", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({
          memberships: [
            {
              boundary_face_indices: [0],
              element_indices: [0, 2],
              mesh_id: "mesh:shared-domain",
              mesh_part_ids: [],
              mesh_revision: 41,
              node_indices: [0, 1, 2, 3],
              region_id: "film:core",
              source: "geometry_projection",
            },
          ],
          mesh_id: "mesh:shared-domain",
          mesh_revision: 41,
          unresolved_regions: [
            { owner_object_id: "film", region_id: "film:csg" },
          ],
        });
      },
    });

    const list = await api.data.meshRegionMemberships();

    expect(list.memberships[0].region_id).toBe("film:core");
    expect(list.unresolved_regions).toEqual([
      { owner_object_id: "film", region_id: "film:csg" },
    ]);
    expect(requests).toEqual([
      {
        body: null,
        method: "GET",
        url: "http://127.0.0.1:8765/v2/sessions/current/data/mesh-region-memberships",
      },
    ]);
  });

  it("loads realized FDM membership descriptor and scoped binary bytes", async () => {
    const requests: string[] = [];
    const binary = new Uint8Array(68);
    binary.set([..."FMRM"].map((value) => value.charCodeAt(0)), 0);
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push(`${init?.method ?? "GET"} ${String(url)}`);
        if (String(url).endsWith("fdm-region-memberships")) {
          return jsonResponse({
            binary_path: "mesh/fdm_region_membership.v1.bin",
            cell_count: 1,
            cell_m: [1e-9, 1e-9, 1e-9],
            counts: [1, 1, 1],
            encoding: "FMRM:u32_le",
            freshness: "current",
            grid_fingerprint: "0".repeat(64),
            mesh_revision: 9,
            origin_m: [0, 0, 0],
            region_legend: [
              { numeric_id: 1, object_id: "body", region_id: "body:core", priority: 0 },
            ],
            region_membership_revision: 4,
            schema_version: "fdm_region_membership.v1",
          });
        }
        return binaryResponse(binary.buffer, { headers: { etag: '"fdm-membership"' } });
      },
    });

    const descriptor = await api.data.fdmRegionMemberships();
    const membership = await api.data.fdmRegionMembershipRegionBytes(
      "body",
      "body:core",
    );

    expect(descriptor.status).toBe("ready");
    if (descriptor.status !== "ready") throw new Error("expected FDM membership descriptor");
    expect(descriptor.data.region_legend[0]?.numeric_id).toBe(1);
    expect(membership.status).toBe("ready");
    expect(membership.status === "ready" ? membership.data.byteLength : 0).toBe(68);
    expect(requests).toEqual([
      "GET http://127.0.0.1:8765/v2/sessions/current/data/fdm-region-memberships",
      "GET http://127.0.0.1:8765/v2/sessions/current/data/fdm-region-membership/body%3Acore?owner_object_id=body",
    ]);
  });

  it("loads a native multilayer layer membership descriptor and companion binary", async () => {
    const requests: string[] = [];
    const binary = new Uint8Array(68);
    binary.set([..."FMRM"].map((value) => value.charCodeAt(0)), 0);
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push(`${init?.method ?? "GET"} ${String(url)}`);
        if (String(url).endsWith("region-memberships")) {
          return jsonResponse({
            binary_path:
              "/v2/sessions/current/data/domain/fdm-multilayer-layers/layer%3Abottom/region-membership",
            cell_count: 1,
            cell_m: [1, 1, 1],
            counts: [1, 1, 1],
            domain_generation_id: "generation-7",
            encoding: "FMRM:u32_membership_le",
            freshness: "current",
            grid_fingerprint: `sha256:${"0".repeat(64)}`,
            layer_id: "layer:bottom",
            magnet_name: "bottom",
            object_id: "body",
            object_ids: ["body"],
            origin_m: [0, 0, 0],
            region_legend: [],
            region_legend_fingerprint: `sha256:${"0".repeat(64)}`,
            region_membership_revision: 9,
            schema_version: "fdm_multilayer_region_membership.v1",
          });
        }
        return binaryResponse(binary.buffer, { headers: { etag: '"native-membership"' } });
      },
    });

    const descriptor = await api.data.domain.fdmMultilayerLayerRegionMemberships(
      "layer:bottom",
    );
    const membership = await api.data.domain.fdmMultilayerLayerRegionMembershipBytes(
      "layer:bottom",
    );

    expect(descriptor.layer_id).toBe("layer:bottom");
    expect(membership.status).toBe("ready");
    expect(requests).toEqual([
      "GET http://127.0.0.1:8765/v2/sessions/current/data/domain/fdm-multilayer-layers/layer%3Abottom/region-memberships",
      "GET http://127.0.0.1:8765/v2/sessions/current/data/domain/fdm-multilayer-layers/layer%3Abottom/region-membership",
    ]);
  });

  it("treats an unpublished FDM membership descriptor as not applicable", async () => {
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async () =>
        new Response(null, {
          headers: { "x-api-contract-version": "1.0.0" },
          status: 204,
        }),
    });

    await expect(api.data.fdmRegionMemberships()).resolves.toEqual({
      data: null,
      status: "pending",
    });
  });

  it.each(["lost response", "held Study retirement"] as const)(
    "replays only the same scoped magnetization Apply after %s",
    async (interruption) => {
      const writes: { operation: string; scope: string | null; body: unknown }[] = [];
      const api = new ControlRoomApi({
        baseUrl: "http://127.0.0.1:8765",
        retryDelayMs: 0,
        fetchImpl: async (_url, init) => {
          const headers = new Headers(init?.headers);
          const operation = headers.get("idempotency-key") ?? "";
          const body = parseRequestBody(init?.body);
          writes.push({ operation, scope: headers.get("x-fullmag-session-scope"), body });
          if (writes.length === 1) {
            if (interruption === "lost response") throw new TypeError("response lost");
            return jsonResponse({ code: "accepted_held_supersession_pending" }, { status: 503 });
          }
          return jsonResponse({
            committed_scene: { objects: [], revision: 11 },
            scene_revision: 11,
            magnetization_apply: {
              operation_id: operation, scene_revision: 11,
              scopes: [{ object_id: "body", region_id: "core" }],
              status: "initial_state_pending", reason: "Build the grid.",
            },
          });
        },
      });
      const target = {
        kind: "region", object_id: "body", region_id: "core",
        texture_override: { initial_magnetization: { kind: "uniform", value: [1, 0, 0] } },
      } as const;
      const sessionScopeKey = "session=A&epoch=1&request_scope_epoch=1";
      await expect(api.model.applyMagnetization({
        ...target, texture_override: { initial_magnetization: { kind: "uniform", value: [1, 0, 0] } },
      }, { baseRevision: 10, sessionScopeKey })).resolves.toMatchObject({
        magnetization_apply: { status: "initial_state_pending" },
      });
      expect(writes).toHaveLength(2);
      expect(writes[0].operation).toMatch(/^[a-f0-9]{32}$/);
      expect(writes[0].scope).toBe(sessionScopeKey);
      expect(writes[0].body).toEqual({
        kind: "apply_magnetization", base_revision: 10, operation_id: writes[0].operation, target,
      });
      expect(writes[1]).toEqual(writes[0]);
    },
  );

  it("replays a revision-pinned scene write when a held Study is still retiring", async () => {
    const writes: Array<{ scope: string | null; body: unknown }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      retryDelayMs: 0,
      fetchImpl: async (_url, init) => {
        writes.push({
          scope: new Headers(init?.headers).get("x-fullmag-session-scope"),
          body: parseRequestBody(init?.body),
        });
        return writes.length === 1
          ? jsonResponse({ code: "accepted_held_supersession_pending" }, { status: 503 })
          : jsonResponse({ scene_revision: 11, transaction_kind: "replace_scene" });
      },
    });
    const sessionScopeKey = "session=A&epoch=1&request_scope_epoch=1";
    const transaction = {
      kind: "replace_scene" as const,
      base_revision: 10,
      scene: { study: { fdm: { default_cell: [2.5e-9, 2.5e-9, 5e-9] } } },
    };
    await expect(api.model.commitTransaction(transaction, { sessionScopeKey }))
      .resolves.toMatchObject({ scene_revision: 11 });
    expect(writes).toEqual([
      { scope: sessionScopeKey, body: transaction },
      { scope: sessionScopeKey, body: transaction },
    ]);
  });

  it("commits object region and coupling writes through model transactions", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({
          committed_scene: { objects: [], revision: requests.length },
          scene_revision: requests.length,
          transaction_kind: "region_owned_write",
        });
      },
    });

    await api.model.createObjectRegion("film", {
      enabled: true,
      name: "core",
      shape: { kind: "cylinder", radius: 80e-9, axis: [0, 0, 1], center: [0, 0, 0], height: 100e-9 },
    }, { baseRevision: 4 });
    await api.model.patchObjectRegion("film", "film/core", {
      mesh_policy: { maximum_element_size: 1e-9 },
    }, { baseRevision: 5 });
    await api.model.deleteObjectRegion("film", "film/core", {
      baseRevision: 7,
    });
    await api.model.createCoupling({
      coupling_id: "exchange:film:ref",
      enabled: true,
      kind: "exchange",
      parameters: { kind: "exchange", mode: "harmonic_mean", scale: 1 },
      source: { kind: "object", object: "film" },
      target: { kind: "object", object: "reference" },
    }, { baseRevision: 8 });
    await api.model.patchCoupling("exchange:film:ref", {
      parameters: { kind: "exchange", mode: "harmonic_mean", scale: 0.5 },
    }, { baseRevision: 9 });
    await api.model.deleteCoupling("exchange:film:ref", { baseRevision: 10 });

    expect(requests).toEqual([
      {
        body: {
          base_revision: 4,
          kind: "create_object_region",
          object_id: "film",
          region: {
            enabled: true,
            name: "core",
            shape: { kind: "cylinder", radius: 80e-9, axis: [0, 0, 1], center: [0, 0, 0], height: 100e-9 },
          },
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/transactions",
      },
      {
        body: {
          base_revision: 5,
          kind: "patch_object_region",
          object_id: "film",
          patch: { mesh_policy: { maximum_element_size: 1e-9 } },
          region_id: "film/core",
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/transactions",
      },
      {
        body: {
          base_revision: 7,
          kind: "delete_object_region",
          object_id: "film",
          region_id: "film/core",
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/transactions",
      },
      {
        body: {
          base_revision: 8,
          coupling: {
            coupling_id: "exchange:film:ref",
            enabled: true,
            kind: "exchange",
            parameters: { kind: "exchange", mode: "harmonic_mean", scale: 1 },
            source: { kind: "object", object: "film" },
            target: { kind: "object", object: "reference" },
          },
          kind: "create_coupling",
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/transactions",
      },
      {
        body: {
          base_revision: 9,
          coupling_id: "exchange:film:ref",
          kind: "patch_coupling",
          patch: { parameters: { kind: "exchange", mode: "harmonic_mean", scale: 0.5 } },
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/transactions",
      },
      {
        body: {
          base_revision: 10,
          coupling_id: "exchange:film:ref",
          kind: "delete_coupling",
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/transactions",
      },
    ]);
  });

  it("keeps coupling transaction patches on the generated typed contract", () => {
    const patchTransaction = {
      coupling_id: "exchange:film:ref",
      kind: "patch_coupling",
      patch: {
        parameters: { kind: "exchange", mode: "harmonic_mean", scale: 0.5 },
      },
    } satisfies AuthoringTransactionRequest;

    expect(patchTransaction.patch.parameters.kind).toBe("exchange");

    const rawIdentityPatch = {
      coupling_id: "exchange:film:ref",
      kind: "patch_coupling",
      patch: {
        // @ts-expect-error coupling identity belongs to the transaction envelope.
        coupling_id: "other",
      },
    } satisfies AuthoringTransactionRequest;

    expect(rawIdentityPatch.kind).toBe("patch_coupling");
  });

  it("commits material library writes through model transactions", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({
          committed_scene: { materials: [{ id: "mat:permalloy" }], revision: 12 },
          scene_revision: 12,
          transaction_kind: "material",
        });
      },
    });

    await api.model.createMaterial(
      "mat:permalloy",
      "Permalloy",
      { Aex: 1.3e-11, Dbulk: null, Dind: null, Ms: 8e5, alpha: 0.01 },
      [{ label: "Reference", url: "https://doi.org/10.1063/1.3072096" }],
      { baseRevision: 9 },
    );
    await api.model.patchMaterialAsset(
      "mat:permalloy",
      {
        name: "Permalloy updated",
        properties: { alpha: 0.02 },
        references: [{ label: "Updated", url: "https://doi.org/10.1063/1.3072096" }],
      },
      { baseRevision: 10 },
    );
    await api.model.deleteMaterial("mat:permalloy", { baseRevision: 11 });

    expect(requests).toEqual([
      {
        body: {
          base_revision: 9,
          kind: "create_material",
          material_id: "mat:permalloy",
          name: "Permalloy",
          properties: { Aex: 1.3e-11, Dbulk: null, Dind: null, Ms: 8e5, alpha: 0.01 },
          references: [{ label: "Reference", url: "https://doi.org/10.1063/1.3072096" }],
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/transactions",
      },
      {
        body: {
          base_revision: 10,
          kind: "patch_material",
          material_id: "mat:permalloy",
          patch: {
            name: "Permalloy updated",
            properties: { alpha: 0.02 },
            references: [{ label: "Updated", url: "https://doi.org/10.1063/1.3072096" }],
          },
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/transactions",
      },
      {
        body: {
          base_revision: 11,
          kind: "delete_material",
          material_id: "mat:permalloy",
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/transactions",
      },
    ]);
  });

  it("commits object region writes through object region resources", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({
          objects: [],
          revision: requests.length,
          scene_revision: requests.length,
        });
      },
    });

    await api.model.createRegion("film", {
      enabled: true,
      name: "core",
      shape: { kind: "cylinder", radius: 80e-9, axis: [0, 0, 1], center: [0, 0, 0], height: 100e-9 },
    }, { baseRevision: 4 });
    await api.model.patchObjectRegionResource("film", "film:core", {
      mesh_policy: { maximum_element_size: 1e-9 },
    }, { baseRevision: 5 });
    await api.model.duplicateObjectRegion("film", "film:core", {
      name: "core copy",
    }, { baseRevision: 6 });
    await api.model.reorderObjectRegions("film", ["film:core_copy", "film:core"], {
      baseRevision: 7,
    });
    await api.model.deleteRegion("film", "film:core");

    expect(requests).toEqual([
      {
        body: {
          base_revision: 4,
          region: {
            enabled: true,
            name: "core",
            shape: { kind: "cylinder", radius: 80e-9, axis: [0, 0, 1], center: [0, 0, 0], height: 100e-9 },
          },
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/objects/film/regions",
      },
      {
        body: {
          base_revision: 5,
          patch: { mesh_policy: { maximum_element_size: 1e-9 } },
        },
        method: "PATCH",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/objects/film/regions/film%3Acore",
      },
      {
        body: {
          base_revision: 6,
          name: "core copy",
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/objects/film/regions/film%3Acore/duplicate",
      },
      {
        body: {
          base_revision: 7,
          region_ids: ["film:core_copy", "film:core"],
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/objects/film/regions/reorder",
      },
      {
        body: null,
        method: "DELETE",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/objects/film/regions/film%3Acore",
      },
    ]);
  });

  it("commits object material fields through model transactions", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({
          committed_scene: { objects: [{ id: "film" }], revision: 12 },
          scene_revision: 12,
          transaction_kind: "patch_object_material_fields",
        });
      },
    });

    await api.model.patchObjectMaterialFields(
      "film",
      [
        {
          assignment_id: "film:core:ms",
          conflict_policy: "higher_priority_wins",
          owner_object: "film",
          parameter: "ms",
          priority: 10,
          region_id: "film:core",
          value: {
            frame: "object",
            gradient: [1, 0, 0],
            kind: "linear",
            base: 8e5,
            unit: "A/m",
          },
        },
      ],
      { baseRevision: 11 },
    );

    expect(requests).toEqual([
      {
        body: {
          base_revision: 11,
          fields: [
            {
              assignment_id: "film:core:ms",
              conflict_policy: "higher_priority_wins",
              owner_object: "film",
              parameter: "ms",
              priority: 10,
              region_id: "film:core",
              value: {
                frame: "object",
                gradient: [1, 0, 0],
                kind: "linear",
                base: 8e5,
                unit: "A/m",
              },
            },
          ],
          kind: "patch_object_material_fields",
          object_id: "film",
        },
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/transactions",
      },
    ]);
  });

  it("loads and patches magnetization assets through v2 model facade methods", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({
          asset: {
            id: "mag:free layer",
            kind: "preset_texture",
            name: "Free layer texture",
            preset_kind: "uniform",
          },
          scene_revision: requests.length,
        });
      },
    });

    const loaded = await api.model.magnetizationAsset("mag:free layer");
    const patched = await api.model.patchMagnetizationAsset("mag:free layer", {
      asset: {
        id: "mag:free layer",
        kind: "preset_texture",
        mapping: {
          clamp_mode: "none",
          projection: "object_local",
          space: "object",
        },
        name: "Free layer texture",
        preset_kind: "uniform",
        preset_params: { direction: [0, 1, 0] },
        texture_transform: {
          pivot: [0, 0, 0],
          rotation_quat: [0, 0, 0, 1],
          scale: [1, 1, 1],
          translation: [1, 0, 0],
        },
      },
      base_revision: 7,
    });

    expect(loaded.asset.id).toBe("mag:free layer");
    expect(patched.scene_revision).toBe(2);
    expect(requests).toEqual([
      {
        body: null,
        method: "GET",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/magnetization-assets/mag%3Afree%20layer",
      },
      {
        body: {
          asset: {
            id: "mag:free layer",
            kind: "preset_texture",
            mapping: {
              clamp_mode: "none",
              projection: "object_local",
              space: "object",
            },
            name: "Free layer texture",
            preset_kind: "uniform",
            preset_params: { direction: [0, 1, 0] },
            texture_transform: {
              pivot: [0, 0, 0],
              rotation_quat: [0, 0, 0, 1],
              scale: [1, 1, 1],
              translation: [1, 0, 0],
            },
          },
          base_revision: 7,
        },
        method: "PATCH",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/magnetization-assets/mag%3Afree%20layer",
      },
    ]);
  });

  it("loads and replaces per-object mesh policy resources through v2 meshing facade methods", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({
          config: { maximum_element_size: 5e-9 },
          object_id: "free layer",
          revision: requests.length,
        });
      },
    });

    const loaded = await api.meshing.objectPolicy("free layer");
    const replaced = await api.meshing.replaceObjectPolicy("free layer", {
      config: { maximum_element_size: 5e-9 },
      expected_revision: loaded.revision,
    });

    expect(loaded.config).toEqual({ maximum_element_size: 5e-9 });
    expect(replaced.revision).toBe(2);
    expect(requests).toEqual([
      {
        body: null,
        method: "GET",
        url: "http://127.0.0.1:8765/v2/sessions/current/meshing/policies/objects/free%20layer",
      },
      {
        body: { config: { maximum_element_size: "5e-9" }, expected_revision: 1 },
        method: "PUT",
        url: "http://127.0.0.1:8765/v2/sessions/current/meshing/policies/objects/free%20layer",
      },
    ]);
  });

  it.each([
    ["accepted_held_supersession_pending", 503, true, 2],
    ["accepted_held_supersession_pending", 503, false, 1],
    ["accepted_held_supersession_conflict", 409, true, 1],
    ["service_unavailable", 503, true, 1],
  ] as const)("retries only scoped mesh edits during retirement (%s, %i, scoped=%s)", async (
    code, status, scoped, attempts,
  ) => {
    const writes: Array<{ scope: string | null; body: unknown }> = [];
    const request = { expected_revision: 10, config: { maximum_element_size: 5e-9 } };
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      retryDelayMs: 0,
      fetchImpl: async (_url, init) => {
        writes.push({
          scope: new Headers(init?.headers).get("x-fullmag-session-scope"),
          body: parseRequestBody(init?.body),
        });
        request.config.maximum_element_size = 8e-9;
        return writes.length === 1
          ? jsonResponse({ code }, { status })
          : jsonResponse({ revision: 11, object_id: "body" });
      },
    });
    const sessionScopeKey = "session=A&epoch=1&request_scope_epoch=1";
    const pending = api.meshing.replaceObjectPolicy("body", request, scoped ? { sessionScopeKey } : undefined);
    if (attempts === 2) {
      await expect(pending).resolves.toMatchObject({ revision: 11 });
      expect(writes[0]).toEqual({
        scope: sessionScopeKey,
        body: { expected_revision: 10, config: { maximum_element_size: "5e-9" } },
      });
      expect(writes[1]).toEqual(writes[0]);
    } else {
      await expect(pending).rejects.toMatchObject({ code, status });
    }
    expect(writes).toHaveLength(attempts);
  });

  it("requests only an airbox estimate for the selected scene revision", async () => {
    const requests: unknown[] = [];
    const estimate = {
      scene_revision: 12,
      bounds_min_m: [-2e-8, -1e-8, -3e-8],
      bounds_max_m: [2e-8, 3e-8, 3e-8],
      converged: true,
      maximum_ratio: 0.83,
    };
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push([String(url), init?.method, init?.body ? parseRequestBody(init.body) : null]);
        return jsonResponse(estimate);
      },
    });
    await expect(api.meshing.estimateAirbox({ expected_scene_revision: 12 })).resolves.toEqual(estimate);
    expect(requests).toEqual([[
      "http://127.0.0.1:8765/v2/sessions/current/meshing/estimates/airbox",
      "POST",
      { expected_scene_revision: 12 },
    ]]);
  });

  it("loads and replaces universe mesh policy resources through v2 meshing facade methods", async () => {
    const requests: Array<{ body: unknown; method: string | undefined; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestBody(init.body) : null,
          method: init?.method,
          url: String(url),
        });
        return jsonResponse({
          config: {
            airbox_grading: "linear",
            airbox_growth_rate: 1.4,
            airbox_hmax: 8e-9,
            airbox_hmin: 2e-9,
          },
          revision: requests.length,
        });
      },
    });

    const loaded = await api.meshing.universePolicy();
    const replaced = await api.meshing.replaceUniversePolicy({
      config: {
        airbox_grading: "linear",
        airbox_growth_rate: 1.4,
        airbox_hmax: 8e-9,
        airbox_hmin: 2e-9,
      },
    });

    expect(loaded.config?.airbox_hmax).toBe(8e-9);
    expect(replaced.revision).toBe(2);
    expect(requests).toEqual([
      {
        body: null,
        method: "GET",
        url: "http://127.0.0.1:8765/v2/sessions/current/meshing/policies/universe",
      },
      {
        body: {
          config: {
            airbox_grading: "linear",
            airbox_growth_rate: 1.4,
            airbox_hmax: 8e-9,
            airbox_hmin: 2e-9,
          },
        },
        method: "PUT",
        url: "http://127.0.0.1:8765/v2/sessions/current/meshing/policies/universe",
      },
    ]);
  });

  it("treats an absent shared-domain manifest as not applicable", async () => {
    const api = new ControlRoomApi({
      fetchImpl: async () =>
        new Response(null, {
          headers: contractHeaders,
          status: 204,
        }),
    });

    await expect(api.meshing.sharedDomainManifest()).resolves.toBeNull();
  });

  it("routes spin-transport list and mutations through the canonical model resource", async () => {
    const requests: Array<{ body: unknown; method: string; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestJsonBody(init.body) : null,
          method: init?.method ?? "GET",
          url: String(url),
        });
        return jsonResponse({ items: [], scene_revision: 7 });
      },
    });
    const request = {
      base_revision: 7,
      resource: {
        boundaries: [],
        constitutive_version: "transport_constitutive.one_way.fullmag.v1",
        current_source_id: " charge ",
        domain: [],
        id: "spin path/1",
        interfaces: [],
        materials: [],
        mode: "steady" as const,
        requested_execution: {
          device: "auto" as const,
          discretization: "auto" as const,
          execution_mode: "strict" as const,
          precision: "double" as const,
        },
        schema_version: "spin_transport.v1",
        solver: {
          default_external_boundary: "spin_insulating",
          engine: "gmres",
          linear: { absolute_tolerance: 1e-14, max_iterations: 1000, relative_tolerance: 1e-10 },
          operator_version: "fv_spin_upwind_v1",
          physical_residual_version: "transport_balance_integrated_l2.v1",
        },
      },
    };

    await api.model.spinTransports();
    await api.model.spinTransport("spin path/1");
    await api.model.createSpinTransport(request);
    await api.model.replaceSpinTransport("spin path/1", request);
    await api.model.deleteSpinTransport("spin path/1", { base_revision: 8 });

    const collection = "http://127.0.0.1:8765/v2/sessions/current/model/spin-transports";
    const member = `${collection}/spin%20path%2F1`;
    expect(requests).toEqual([
      { body: null, method: "GET", url: collection },
      { body: null, method: "GET", url: member },
      { body: request, method: "POST", url: collection },
      { body: request, method: "PATCH", url: member },
      { body: { base_revision: 8 }, method: "DELETE", url: member },
    ]);
  });

  it("preserves surrounding whitespace in an exact spin-transport member route", async () => {
    const requests: string[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        requests.push(String(url));
        return jsonResponse({ items: [], scene_revision: 7 });
      },
    });

    await api.model.spinTransport(" spin ");

    expect(requests).toEqual([
      "http://127.0.0.1:8765/v2/sessions/current/model/spin-transports/%20spin%20",
    ]);
  });

  it("preserves exact spaced transport identities in replace routes and payloads", async () => {
    const requests: Array<{ body: unknown; method: string; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestJsonBody(init.body) : null,
          method: init?.method ?? "GET",
          url: String(url),
        });
        return jsonResponse({ items: [], scene_revision: 7 });
      },
    });
    const currentRequest = {
      base_revision: 7,
      resource: {
        coupling: "one_way" as const,
        current_density: [1, 0, 0],
        kind: "current_transport" as const,
        model: "prescribed_density" as const,
        name: " charge ",
      },
    };
    const spinRequest = {
      base_revision: 7,
      resource: {
        boundaries: [],
        constitutive_version: "transport_constitutive.one_way.fullmag.v1",
        current_source_id: "charge",
        domain: [],
        id: " spin ",
        interfaces: [],
        materials: [],
        mode: "steady" as const,
        requested_execution: {
          device: "auto" as const,
          discretization: "auto" as const,
          execution_mode: "strict" as const,
          precision: "double" as const,
        },
        schema_version: "spin_transport.v1",
        solver: {
          default_external_boundary: "spin_insulating",
          engine: "gmres",
          linear: { absolute_tolerance: 1e-14, max_iterations: 1000, relative_tolerance: 1e-10 },
          operator_version: "fv_spin_upwind_v1",
          physical_residual_version: "transport_balance_integrated_l2.v1",
        },
      },
    };

    await api.model.replaceCurrentTransport(" charge ", currentRequest);
    await api.model.replaceSpinTransport(" spin ", spinRequest);

    expect(requests).toEqual([
      {
        body: currentRequest,
        method: "PATCH",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/current-transports/%20charge%20",
      },
      {
        body: spinRequest,
        method: "PATCH",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/spin-transports/%20spin%20",
      },
    ]);
  });

  it("preserves the typed structured-current closure through the current-transport facade", async () => {
    const requests: Array<{ body: unknown; method: string; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestJsonBody(init.body) : null,
          method: init?.method ?? "GET",
          url: String(url),
        });
        return jsonResponse({ items: [], scene_revision: 7 });
      },
    });
    const request: CurrentTransportMutationRequest = {
      base_revision: 7,
      resource: {
        boundaries: [],
        coupling: "one_way",
        domain: [{ object_id: "ring" }],
        gauge: "zero_mean",
        kind: "current_transport",
        materials: [],
        model: "ohmic_poisson",
        name: "closed-loop",
        solver: {
          engine: "cg",
          linear: { absolute_tolerance: 1e-14, max_iterations: 1000, relative_tolerance: 1e-10 },
          operator_version: "fv_charge_harmonic_source_cut_v1",
          physical_residual_version: "charge_balance_integrated_l2.v1",
        },
        structured_current_closure: {
          closure_id: "ring-closure",
          kind: "closed_geometry",
          schema_version: "structured_current_closure.v1",
          source_cuts: [{
            circuit_id: "ring-circuit",
            drive: {
              drive_id: "ring-drive",
              kind: "impressed_potential_jump",
              potential_jump_V: 0.125,
              schema_version: "impressed_potential_jump.v1",
            },
            plane: { axis: "y", normal: "positive_axis", offset_m: 2e-9 },
            region: { object_id: "ring", region_id: "source-arm" },
            source_cut_id: "ring-cut",
          }],
        },
      },
    };

    await api.model.replaceCurrentTransport("closed-loop", request);

    expect(requests).toEqual([{
      body: request,
      method: "PATCH",
      url: "http://127.0.0.1:8765/v2/sessions/current/model/current-transports/closed-loop",
    }]);
  });

  it("routes spin-interface projection and clone-only transport validation through model resources", async () => {
    const requests: Array<{ body: unknown; method: string; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        requests.push({
          body: init?.body ? parseRequestJsonBody(init.body) : null,
          method: init?.method ?? "GET",
          url: String(url),
        });
        return jsonResponse({ items: [], scene_revision: 7 });
      },
    });
    const validation = {
      base_revision: 7,
      candidate: {
        kind: "current_transport" as const,
        operation: "create" as const,
        resource: {
          coupling: "one_way" as const,
          current_density: [1, 0, 0],
          kind: "current_transport" as const,
          model: "prescribed_density" as const,
          name: "charge",
        },
      },
      validation_version: "transport-authoring-validation.v1",
    };

    await api.model.spinInterfaces();
    await api.model.validateTransport(validation);

    expect(requests).toEqual([
      {
        body: null,
        method: "GET",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/spin-interfaces",
      },
      {
        body: validation,
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/current/model/transport-validation",
      },
    ]);
  });

  it("loads dedicated frequency-domain field-sweep and FMR artifact resources", async () => {
    const observedUrls: string[] = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url) => {
        observedUrls.push(String(url));
        return jsonResponse({
          artifact_path: "frequency-domain/artifact.json",
          missing_reason: null,
          payload: { schema_version: "frequency_domain_artifact.v1" },
          resource_key: String(url).replace("http://127.0.0.1:8765", ""),
          schema_version: "frequency_domain_json_artifact.v1",
          status: "ready",
        });
      },
    });

    await api.analysis.frequencyDomain.eigenFieldSweep();
    await api.analysis.frequencyDomain.fmrPeaks();
    await api.analysis.frequencyDomain.fmrResonanceFits();
    await api.analysis.frequencyDomain.fmrKittelFit();

    expect(observedUrls).toEqual([
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/eigen/field-sweep",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/fmr/peaks",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/fmr/resonance-fits",
      "http://127.0.0.1:8765/v2/sessions/current/analysis/frequency-domain/fmr/kittel-fit",
    ]);
  });
});


describe("API instance fence", () => {
  it("discards binary output when replacement is observed during decoding", async () => {
    const pin = "12345678-1234-4234-8234-123456789abc";
    let releaseDecode: (() => void) | undefined;
    const gate = new Promise<void>((resolve) => { releaseDecode = resolve; });
    let decoding = false;
    const api = new ControlRoomApi({
      baseUrl: "http://localhost",
      expectedApiInstance: pin,
      binaryDecodeScheduler: async ({ buffer, decodeInline }) => {
        decoding = true;
        await gate;
        return decodeInline(buffer);
      },
      fetchImpl: async (url) => new URL(String(url)).pathname.endsWith("/topology")
        ? binaryResponse(makeTopologyBuffer(), { headers: { ...contractHeaders, "x-fullmag-api-instance": pin } })
        : new Response("{}", { headers: { "x-fullmag-api-instance": "replacement" } }),
    });
    const pending = api.data.domain.topology();
    await vi.waitFor(() => expect(decoding).toBe(true));
    await expect(api.platform.health()).rejects.toMatchObject({ code: "API_INSTANCE_MISMATCH" });
    const rejected = expect(pending).rejects.toMatchObject({ code: "API_INSTANCE_MISMATCH" });
    releaseDecode?.();
    await rejected;
  });

  it("discards an in-flight old response after another request observes replacement", async () => {
    const pin = "12345678-1234-4234-8234-123456789abc";
    let releaseOld: ((response: Response) => void) | undefined;
    const oldResponse = new Promise<Response>((resolve) => { releaseOld = resolve; });
    const fetchImpl = vi.fn()
      .mockImplementationOnce(() => oldResponse)
      .mockResolvedValueOnce(new Response("{}", { headers: { "x-fullmag-api-instance": "replacement" } }));
    const api = new ControlRoomApi({ expectedApiInstance: pin, fetchImpl });
    const pending = api.sessions.current.status();
    while (fetchImpl.mock.calls.length === 0) await Promise.resolve();
    await expect(api.sessions.current.status()).rejects.toMatchObject({ code: "API_INSTANCE_MISMATCH" });
    const rejected = expect(pending).rejects.toMatchObject({ code: "API_INSTANCE_MISMATCH" });
    releaseOld?.(new Response("{}", { headers: { "x-fullmag-api-instance": pin } }));
    await rejected;
    expect(fetchImpl).toHaveBeenCalledTimes(2);
  });

  it("pins requests and permanently refuses a replacement without retries", async () => {
    const pin = "12345678-1234-4234-8234-123456789abc";
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      expect(new Headers(init?.headers).get("x-fullmag-api-instance")).toBe(pin);
      return new Response("{}", { headers: {
        "x-api-contract-version": "1.0.0",
        "x-fullmag-api-instance": "87654321-1234-4234-8234-123456789abc",
      } });
    });
    const api = new ControlRoomApi({ expectedApiInstance: pin, fetchImpl });
    await expect(api.sessions.current.status()).rejects.toMatchObject({ code: "API_INSTANCE_MISMATCH" });
    await expect(api.sessions.current.status()).rejects.toMatchObject({ code: "API_INSTANCE_MISMATCH" });
    expect(fetchImpl).toHaveBeenCalledTimes(1);
  });
});


describe("imported STL source-surface facade", () => {
  it("pins object, scene and byte identity on the typed conditional binary read", async () => {
    let observedUrl = "";
    let observedHeaders = new Headers();
    const api = new ControlRoomApi({ baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (url, init) => {
        observedUrl = String(url); observedHeaders = new Headers(init?.headers);
        return new Response(null, { status: 304, headers: { ...contractHeaders, etag: '"source-a"' } });
      } });
    const result = await api.model.sourceSurfaceTopology("body-a", {
      scene_revision: 7, source_sha256: "a".repeat(64),
    }, { etag: '"source-a"', sessionScopeKey: "session=one&epoch=one%401" });
    const url = new URL(observedUrl);
    expect(url.pathname).toBe("/v2/sessions/current/model/objects/body-a/source-surface/topology");
    expect(url.searchParams.get("scene_revision")).toBe("7");
    expect(url.searchParams.get("source_sha256")).toBe("a".repeat(64));
    expect(observedHeaders.get("if-none-match")).toBe('"source-a"');
    expect(observedHeaders.get("x-fullmag-session-scope")).toBe("session=one&epoch=one%401");
    expect(result.status).toBe("not-modified");
  });
  it("surfaces stale source conflicts instead of silently reading another topology", async () => {
    const api = new ControlRoomApi({ baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async () => jsonResponse({ error: "source changed" }, { status: 409 }) });
    await expect(api.model.sourceSurfaceTopology("body-a", {
      scene_revision: 7, source_sha256: "a".repeat(64),
    })).rejects.toMatchObject({ status: 409 });
  });
});

describe("session deletion scope precondition and active session generation tracking", () => {
  it("forwards x-fullmag-session-scope on DELETE /v2/sessions/{id} when sessionScopeKey is provided", async () => {
    let observedUrl = "";
    let observedMethod = "";
    let observedHeaders = new Headers();
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      fetchImpl: async (input, init) => {
        observedUrl = input instanceof Request ? input.url : String(input);
        observedMethod = init?.method ?? (input instanceof Request ? input.method : "GET");
        observedHeaders = new Headers(
          init?.headers ?? (input instanceof Request ? input.headers : undefined),
        );
        return new Response(null, { status: 204, headers: contractHeaders });
      },
    });

    const scopeKey = "session=sess-1&epoch=sess-1%407&request_scope_epoch=api%3A7";
    await api.sessions.delete("sess-1", { sessionScopeKey: scopeKey });

    expect(observedMethod).toBe("DELETE");
    expect(new URL(observedUrl).pathname).toBe("/v2/sessions/sess-1");
    expect(observedHeaders.get("x-fullmag-session-scope")).toBe(scopeKey);
  });

  it("increments activeSessionGeneration on every active-session transition including lobby roundtrips", () => {
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      sessionId: "sess-a",
    });

    expect(api.getActiveSessionGeneration()).toBe(0);
    // Idempotent repeat of the current session does not bump generation.
    api.setActiveSessionId("sess-a");
    expect(api.getActiveSessionGeneration()).toBe(0);

    // Transition to another session, back to lobby (null), and back to the same session.
    api.setActiveSessionId("sess-b");
    expect(api.getActiveSessionGeneration()).toBe(1);
    api.setActiveSessionId(null);
    expect(api.getActiveSessionGeneration()).toBe(2);
    api.setActiveSessionId("sess-b");
    expect(api.getActiveSessionGeneration()).toBe(3);
  });

  it("lazily resolves Tauri local_window_bridge_capability once for local bridged clients and never leaks it to remote clients", async () => {
    const previousWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
    const bridgeToken = "bridge-cap-secret-0123456789abcdef";
    const tauriInvoke = vi.fn(async (command: string, args?: Record<string, unknown>) => {
      if (
        command === "local_window_bridge_capability" &&
        args?.targetApiBase === "http://127.0.0.1:41234"
      ) {
        return bridgeToken;
      }
      return null;
    });
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      writable: true,
      value: {
        __TAURI__: { core: { invoke: tauriInvoke } },
        location: {
          host: "127.0.0.1:41234",
          origin: "http://127.0.0.1:41234",
          protocol: "http:",
        },
      },
    });
    resetBridgedDesktopOriginForTests();

    const localHeaders: Headers[] = [];
    const remoteHeaders: Headers[] = [];
    const localFetch = vi.fn<typeof fetch>(async (_input, init) => {
      localHeaders.push(new Headers(init?.headers));
      return jsonResponse({ sessions: [] });
    });
    const remoteFetch = vi.fn<typeof fetch>(async (_input, init) => {
      remoteHeaders.push(new Headers(init?.headers));
      return jsonResponse({ sessions: [] });
    });

    try {
      const localApi = new ControlRoomApi({
        allowLocalBridgeCapability: true,
        baseUrl: "http://127.0.0.1:41234",
        expectedApiInstance: null,
        fetchImpl: localFetch,
      });
      const remoteApi = new ControlRoomApi({
        allowLocalBridgeCapability: false,
        baseUrl: "http://localhost:9999",
        credentialsMode: "include",
        expectedApiInstance: null,
        fetchImpl: remoteFetch,
      });

      expect(localApi.isLocalBridgeCapabilityAllowed()).toBe(true);
      expect(remoteApi.isLocalBridgeCapabilityAllowed()).toBe(false);

      // Two sequential local REST calls resolve IPC once and cache in memory.
      await localApi.sessions.list();
      await localApi.sessions.list();
      expect(tauriInvoke).toHaveBeenCalledTimes(1);
      expect(tauriInvoke).toHaveBeenCalledWith("local_window_bridge_capability", {
        targetApiBase: "http://127.0.0.1:41234",
      });
      expect(localHeaders).toHaveLength(2);
      expect(localHeaders[0]?.get("authorization")).toBe(`Bearer ${bridgeToken}`);
      expect(localHeaders[1]?.get("authorization")).toBe(`Bearer ${bridgeToken}`);
      expect(await localApi.resolveAuthToken()).toBe(bridgeToken);
      expect(getBridgedDesktopOrigin()).toBe("http://127.0.0.1:41234");

      // Remote backend client NEVER invokes Tauri IPC and sends ZERO local bridge token.
      await remoteApi.sessions.list();
      expect(tauriInvoke).toHaveBeenCalledTimes(1);
      expect(remoteHeaders).toHaveLength(1);
      expect(remoteHeaders[0]?.get("authorization")).toBeNull();
      expect(await remoteApi.resolveAuthToken()).toBeNull();
    } finally {
      resetBridgedDesktopOriginForTests();
      if (previousWindow) {
        Object.defineProperty(globalThis, "window", previousWindow);
      } else {
        Reflect.deleteProperty(globalThis, "window");
      }
    }
  });

  it("handles unbridged Tauri windows cleanly when local_window_bridge_capability returns null", async () => {
    const previousWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
    const tauriInvoke = vi.fn(async () => null);
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      writable: true,
      value: {
        __TAURI__: { core: { invoke: tauriInvoke } },
        location: {
          host: "127.0.0.1:8081",
          origin: "http://127.0.0.1:8081",
          protocol: "http:",
        },
      },
    });
    resetBridgedDesktopOriginForTests();

    let observedAuth: string | null = "unexpected";
    const fetchImpl = vi.fn<typeof fetch>(async (_input, init) => {
      observedAuth = new Headers(init?.headers).get("authorization");
      return jsonResponse({ sessions: [] });
    });

    try {
      const api = new ControlRoomApi({
        allowLocalBridgeCapability: true,
        baseUrl: "http://127.0.0.1:8081",
        expectedApiInstance: null,
        fetchImpl,
      });
      await api.sessions.list();
      expect(tauriInvoke).toHaveBeenCalledTimes(1);
      expect(observedAuth).toBeNull();
      expect(getBridgedDesktopOrigin()).toBeNull();
    } finally {
      resetBridgedDesktopOriginForTests();
      if (previousWindow) {
        Object.defineProperty(globalThis, "window", previousWindow);
      } else {
        Reflect.deleteProperty(globalThis, "window");
      }
    }
  });

  it("does not retire any session scope when sessions.create receives contradictory create_new_slot: true and replace_current: true", async () => {
    const scopeA1 = "session=session-a&epoch=ep-a1&request_scope_epoch=inst-1%3A1";
    const statusUrls: string[] = [];
    const fetchImpl = vi.fn<typeof fetch>(async (input, init) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      const method = (init?.method ?? (input instanceof Request ? input.method : "GET")).toUpperCase();
      if (url.endsWith("/v2/sessions") && method === "POST") {
        // Legacy/contradictory 200 response without replaced_session_scope.
        return jsonResponse({
          session_id: "session-new",
          name: "New Slot",
          backend: "fdm",
          device: "cpu",
          precision: "double",
          state_version: 1,
          status: "ready",
        });
      }
      if (url.includes("/status")) {
        statusUrls.push(url);
        return jsonResponse({
          state_version: 1,
          session: {
            session_id: "session-a",
            session_epoch: "ep-a1",
            request_scope_epoch: "inst-1:1",
          },
        });
      }
      return jsonResponse({});
    });

    const api = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "http://127.0.0.1:8765",
      expectedApiInstance: null,
      fetchImpl,
      sessionId: "session-a",
    });
    api.setSessionScopeKey(scopeA1);

    await api.sessions.create({
      backend: "fdm",
      create_new_slot: true,
      replace_current: true,
      replace_session_id: "session-a",
      replace_session_epoch: 1,
      replace_session_scope: scopeA1,
    });

    // Contradictory create_new_slot: true && replace_current: true MUST NOT retire scopeA1!
    const status = await api.sessions.current.status({ sessionScopeKey: scopeA1 });
    expect(status.session.session_id).toBe("session-a");
    expect(statusUrls).toHaveLength(1);

    // By contrast, a genuine replacement (create_new_slot: false, replace_current: true) DOES retire scopeA1.
    await api.sessions.create({
      backend: "fdm",
      create_new_slot: false,
      replace_current: true,
      replace_session_id: "session-a",
      replace_session_epoch: 1,
      replace_session_scope: scopeA1,
    });
    await expect(
      api.sessions.current.status({ sessionScopeKey: scopeA1 }),
    ).rejects.toThrow(/superseded|retired|aborted/i);
  });

  it("posts session-scoped mesh build cancellation and exposes source_scene_revision on DomainSummary", async () => {
    expect(MESH_BUILD_CURRENT_CANCEL_PATH).toBe(
      "/v2/sessions/current/meshing/builds/current/cancel",
    );
    expectTypeOf<LiveStatusResource["domain"]["source_scene_revision"]>().toEqualTypeOf<
      number | null | undefined
    >();

    const requests: Array<{ method: string; url: string }> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (input, init) => {
        const url = input instanceof Request ? input.url : String(input);
        const method = init?.method ?? (input instanceof Request ? input.method : "GET");
        requests.push({ method, url });
        return new Response(JSON.stringify({ cancelled: true }), {
          headers: { "content-type": "application/json", ...contractHeaders },
          status: 200,
        });
      },
      sessionId: "sess-tab-2",
    });

    const result = await api.meshing.builds.cancelCurrent({
      sessionScopeKey: "session=sess-tab-2&epoch=1",
    });
    expect(result).toMatchObject({ cancelled: true });
    expect(requests).toEqual([
      {
        method: "POST",
        url: "http://127.0.0.1:8765/v2/sessions/sess-tab-2/meshing/builds/current/cancel",
      },
    ]);
  });
});

describe("ControlRoomApi production resilience", () => {
  it("retries idempotent commands.submit on 503 accepted_held_supersession_pending", async () => {
    const seenKeys: Array<string | null> = [];
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      retryDelayMs: 0,
      fetchImpl: async (_url, init) => {
        seenKeys.push(new Headers(init?.headers).get("idempotency-key"));
        if (seenKeys.length <= 2) {
          return jsonResponse(
            { code: "accepted_held_supersession_pending", error: "retiring held Study" },
            { status: 503 },
          );
        }
        return jsonResponse({ accepted: true, command_id: "cmd-solve-ok" });
      },
    });

    await expect(
      api.commands.submit({
        kind: "solve",
        client_intent_id: "intent-resilient-1",
      }),
    ).resolves.toMatchObject({ accepted: true, command_id: "cmd-solve-ok" });
    expect(seenKeys).toEqual([
      "intent-resilient-1",
      "intent-resilient-1",
      "intent-resilient-1",
    ]);
  });

  it("forwards priority hint without leaking internal transport headers to fetch", async () => {
    let observedPriority: string | undefined;
    let observedHeaders = new Headers();
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: async (_url, init) => {
        observedPriority = (init as RequestInit & { priority?: string } | undefined)?.priority;
        observedHeaders = new Headers(init?.headers);
        return jsonResponse({ status: "ok" });
      },
    });

    await api.platform.health({ priority: "low", timeoutMs: 2500 });
    expect(observedPriority).toBe("low");
    expect(observedHeaders.has("x-fullmag-client-priority")).toBe(false);
    expect(observedHeaders.has("x-fullmag-client-timeout-ms")).toBe(false);
  });

  it("classifies per-request client timeout as REQUEST_TIMEOUT (408) instead of caller abort", async () => {
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      maxGetRetries: 0,
      requestIdFactory: () => "req-timeout-1",
      fetchImpl: async (_url, init) =>
        new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener(
            "abort",
            () => reject(init.signal?.reason ?? new DOMException("Timed out", "TimeoutError")),
            { once: true },
          );
        }),
    });

    await expect(
      api.platform.health({ timeoutMs: 25 }),
    ).rejects.toMatchObject({
      code: "REQUEST_TIMEOUT",
      status: 408,
      requestId: "req-timeout-1",
    });
  });
});
