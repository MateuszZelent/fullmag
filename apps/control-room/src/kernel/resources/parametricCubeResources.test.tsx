import { describe, expect, it, vi } from "vitest";

import {
  ControlRoomApi,
  ControlRoomApiError,
  isModeFieldOmittedByRetentionError,
  isStaleEigenModeMeshError,
} from "../api/ControlRoomApi";
import type { BinaryResourceResult, ParametricCubeModeFieldMetadata } from "../api/apiTypes";
import type { DecodedFieldVector } from "../api/codecs";
import { decodeParametricCubeFmpc01 } from "../../shared/codecs/parametricCubeCodec";
import {
  ParametricCubeTensorStore,
  ParametricModeFieldLruCache,
} from "./studyRuntimeResources";

// Cross-language Rust-emitted FMPC01 payload (ds_xlang_01, 2 cases x 2 k x 2 modes).
const RUST_FMPC01_BASE64 =
  "Rk1QQzAxAQAPAAEAEQAAAAIAAAACAAAAAgAAAKUGAACoBgAA6AYAAAgJAAAAAAAAEAsAAAAAAAAAAAAAAAAAAHsiZGF0YXNldF9pZCI6ImRzX3hsYW5nXzAxIiwicmV2aXNpb24iOjMsInN0YXR1cyI6ImNvbXBsZXRlIiwidG9wb2xvZ3lfZmluZ2VycHJpbnQiOiJzaGEyNTY6YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OSIsImludmFsaWRhdGlvbl9zY29wZSI6ImVxdWlsaWJyaXVtX2ZpeGVkX21lc2giLCJmaWVsZF9yZXRlbnRpb24iOnsicG9saWN5IjoidG9wX21vZGVzIiwidG9wX2siOjEsInN0b3JlX2VxdWlsaWJyaXVtX20iOnRydWV9LCJheGVzIjpbeyJuYW1lIjoiQl9leHRfeCIsInNpX3VuaXQiOiJBL20iLCJkaXNwbGF5X3VuaXQiOiJUIiwic2hhcGUiOlsyXX1dLCJjb2x1bW5zIjpbeyJpbmRleCI6MCwibmFtZSI6IkJfZXh0X3giLCJzZW1hbnRpY19pZCI6MSwic2lfdW5pdCI6IkEvbSJ9LHsiaW5kZXgiOjEsIm5hbWUiOiJrX3ZlYyIsInNlbWFudGljX2lkIjoyLCJzaV91bml0IjoicmFkL20ifSx7ImluZGV4IjoyLCJuYW1lIjoia19wYXRoX3MiLCJzZW1hbnRpY19pZCI6Mywic2lfdW5pdCI6InJhZC9tIn0seyJpbmRleCI6MywibmFtZSI6Im1fYXZnIiwic2VtYW50aWNfaWQiOjEwLCJzaV91bml0IjoiMSJ9LHsiaW5kZXgiOjQsIm5hbWUiOiJlX3RvdGFsX2oiLCJzZW1hbnRpY19pZCI6MTEsInNpX3VuaXQiOiJKIn0seyJpbmRleCI6NSwibmFtZSI6Im1heF90b3JxdWVfYV9wZXJfbSIsInNlbWFudGljX2lkIjoxMiwic2lfdW5pdCI6IkEvbSJ9LHsiaW5kZXgiOjYsIm5hbWUiOiJmcmVxX2h6Iiwic2VtYW50aWNfaWQiOjIwLCJzaV91bml0IjoiSHoifSx7ImluZGV4Ijo3LCJuYW1lIjoibGluZXdpZHRoX2h6Iiwic2VtYW50aWNfaWQiOjIxLCJzaV91bml0IjoiSHoifSx7ImluZGV4Ijo4LCJuYW1lIjoiZXRhX2ZtciIsInNlbWFudGljX2lkIjoyMiwic2lfdW5pdCI6IjEifSx7ImluZGV4Ijo5LCJuYW1lIjoiYmxzX2ludGVuc2l0eSIsInNlbWFudGljX2lkIjoyMywic2lfdW5pdCI6IjEifSx7ImluZGV4IjoxMCwibmFtZSI6ImlwciIsInNlbWFudGljX2lkIjoyNCwic2lfdW5pdCI6IjEifSx7ImluZGV4IjoxMSwibmFtZSI6InZfZ3JvdXBfbV9wZXJfcyIsInNlbWFudGljX2lkIjoyNSwic2lfdW5pdCI6Im0vcyJ9LHsiaW5kZXgiOjEyLCJuYW1lIjoiZWxsaXB0aWNpdHkiLCJzZW1hbnRpY19pZCI6MjYsInNpX3VuaXQiOiIxIn0seyJpbmRleCI6MTMsIm5hbWUiOiJicmFuY2hfaWQiLCJzZW1hbnRpY19pZCI6MzAsInNpX3VuaXQiOiIxIn0seyJpbmRleCI6MTQsIm5hbWUiOiJvdmVybGFwX3ByZXZfYXhpczAiLCJzZW1hbnRpY19pZCI6MzEsInNpX3VuaXQiOiIxIn0seyJpbmRleCI6MTUsIm5hbWUiOiJvdmVybGFwX3ByZXZfayIsInNlbWFudGljX2lkIjozMiwic2lfdW5pdCI6IjEifSx7ImluZGV4IjoxNiwibmFtZSI6ImZpZWxkX3JldGFpbmVkX21hc2siLCJzZW1hbnRpY19pZCI6MzMsInNpX3VuaXQiOiIxIn1dLCJzd2l0Y2hpbmdfYm91bmRhcmllcyI6W3siYXhpc19pbmRleCI6MCwiYmV0d2Vlbl9zYW1wbGVzIjpbMCwxXSwibWF4X2RlbHRhX20iOjAuNzUsImFudGlwYXJhbGxlbF90cmlnZ2VyZWQiOmZhbHNlfV0sInBsYXF1ZXR0ZV9ob2xvbm9teSI6W3siYXhpczBfaW5kZXgiOjAsImtfaW5kZXgiOjAsImtpbmQiOiJub250cml2aWFsX3Blcm11dGF0aW9uX2hvbG9ub215IiwiZGV0YWlsIjoic3dhcCgwLDEpIn1dfQAAAAEAAQABAAAAAAAAAAAAAAAQAAAAAAAAAAIAAAAAAAAAAgABBgMAAAAQAAAAAAAAADAAAAAAAAAAAgAAAAAAAAADAAEGAQAAAEAAAAAAAAAAEAAAAAAAAAACAAAAAAAAAAoAAQEDAAAAUAAAAAAAAAAwAAAAAAAAAAIAAAAAAAAACwABAQEAAACAAAAAAAAAABAAAAAAAAAAAgAAAAAAAAAMAAEBAQAAAJAAAAAAAAAAEAAAAAAAAAACAAAAAAAAABQAAQMBAAAAoAAAAAAAAABAAAAAAAAAAAgAAAAAAAAAFQABAwEAAADgAAAAAAAAAEAAAAAAAAAACAAAAAAAAAAWAAIDAQAAACABAAAAAAAAIAAAAAAAAAAIAAAAAAAAABcAAgMBAAAAQAEAAAAAAAAgAAAAAAAAAAgAAAAAAAAAGAACAwEAAABgAQAAAAAAACAAAAAAAAAACAAAAAAAAAAZAAIDAQAAAIABAAAAAAAAIAAAAAAAAAAIAAAAAAAAABoAAgMBAAAAoAEAAAAAAAAgAAAAAAAAAAgAAAAAAAAAHgADAwEAAADAAQAAAAAAACAAAAAAAAAACAAAAAAAAAAfAAIEAQAAAOABAAAAAAAAEAAAAAAAAAAEAAAAAAAAACAAAgUBAAAA8AEAAAAAAAAQAAAAAAAAAAQAAAAAAAAAIQAFAwEAAAAAAgAAAAAAAAgAAAAAAAAACAAAAAAAAAAAAAAAAECPQAAAAAAAQJ9AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADicbEEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAOJxsQWZmZmZmZu4/AAAAAAAAAAAAAAAAAAAAADMzMzMzM+s/mpmZmZmZqT8AAAAAAAAAAH/3r2fAyqG8f/evZ8DKsbwtQxzr4jbqPi1DHOviNvo+rvkBIF+g8kGu+QG0lBfzQa75Aeh2SPdBrvkBfKy/90FrfgA8U0wQQmt+AKEgahBCa34ALll2EUJrfgCTJpQRQjzdmh84nGxBPN2aHwzNbEE83ZofgIRuQTzdmh9UtW5Bnm7ND4TXd0Gebs0P7u93QZ5uzQ+oy3hBnm7NDxLkeEGamVk/zcxMP5qZWT/NzEw/mplZP83MTD+amVk/zcxMPz0K1z49Ctc+ZmbmPmZm5j49Ctc+PQrXPmZm5j5mZuY+AAAAPnE9Cj4AAAA+cT0KPgAAAD5xPQo+AAAAPnE9Cj4AEJZEABCWRAA4mUQAOJlEABCWRAAQlkQAOJlEADiZRDMzsz6kcL0+MzOzPqRwvT4zM7M+pHC9PjMzsz6kcL0+CgAAAAsAAAAKAAAACwAAAAoAAAALAAAACgAAAAsAAABI4Xo/w/VoP4/CdT8K12M/MzNzP2ZmZj/Xo3A/rkdhPwEAAQABAAEA";

function rustFmpc01ArrayBuffer(): ArrayBuffer {
  const buf = Buffer.from(RUST_FMPC01_BASE64, "base64");
  return buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength);
}

function makeFmvpV2F32(quantityId: string, values: number[]): ArrayBuffer {
  const nodeCount = values.length / 3;
  const buf = new ArrayBuffer(48 + values.length * 4);
  const bytes = new Uint8Array(buf);
  const view = new DataView(buf);
  bytes.set(new TextEncoder().encode("FMVP"), 0);
  view.setUint8(4, 2); // version 2
  view.setUint8(5, 2); // KIND_F32
  view.setUint8(6, 3); // n_comp
  view.setUint32(8, 0, true); // metadata_len
  view.setUint32(12, values.length, true);
  view.setUint32(16, nodeCount, true);
  view.setUint32(20, 1, true);
  view.setUint32(24, 1, true);
  bytes.set(new TextEncoder().encode(quantityId), 28);
  for (let i = 0; i < values.length; i += 1) {
    view.setFloat32(48 + i * 4, values[i]!, true);
  }
  return buf;
}

function makeSyntheticDecodedField(tag: number): DecodedFieldVector {
  return {
    dtype: "float32",
    formatVersion: 2,
    grid: [1, 1, 1],
    indexing: "legacy_count_only",
    nComp: 3,
    pointCount: 1,
    quantityId: "eigenmode_dm",
    valueCount: 3,
    values: new Float32Array([tag, tag + 0.1, tag + 0.2]),
  };
}

describe("ControlRoomApi.analysis.parametricCubes", () => {
  it("fetches tensor.bin FMPC01, mode-field FMVP, and maps exact §5.3 409 conflict errors", async () => {
    const fmpcBytes = rustFmpc01ArrayBuffer();
    const fmvpBytes = makeFmvpV2F32("eigenmode_dm", [1, 2, 3, 4, 5, 6]);
    const calls: string[] = [];

    const fetchMock: typeof fetch = async (input) => {
      const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
      calls.push(url);
      if (url.endsWith("/tensor.bin")) {
        return new Response(fmpcBytes, {
          status: 200,
          headers: {
            "content-type": "application/octet-stream",
            etag: '"parametric-cube:ds_xlang_01:r3:fmpc01"',
          },
        });
      }
      if (url.includes("mode_index=0")) {
        return new Response(fmvpBytes, {
          status: 200,
          headers: {
            "content-type": "application/octet-stream",
            etag: '"parametric-cube-field:ds_xlang_01:r3:eigenmode_dm:c0:k0:m0:real:p0"',
            "x-fullmag-mesh-topology-hash": "sha256:abc",
          },
        });
      }
      if (url.includes("mode_index=9")) {
        return new Response(
          JSON.stringify({
            error_code: "mode_field_omitted_by_retention",
            dataset_id: "ds_xlang_01",
            case_index: 0,
            k_index: 0,
            mode_index: 9,
            retention_policy: { policy: "top_modes", top_k: 1, store_equilibrium_m: true },
            message: "3D eigenmode field omitted by ModalFieldRetentionPolicy (top_modes, top_k=1).",
          }),
          {
            status: 409,
            headers: { "content-type": "application/json" },
          },
        );
      }
      if (url.includes("expected_topology_fingerprint=sha256%3Astale")) {
        return new Response(
          JSON.stringify({
            error_code: "stale_eigen_mode_mesh",
            dataset_id: "ds_xlang_01",
            expected_topology_fingerprint: "sha256:abc",
            active_viewport_topology_fingerprint: "sha256:stale",
            message: "stale_eigen_mode_mesh: persisted mesh differs from viewport.",
          }),
          {
            status: 409,
            headers: { "content-type": "application/json" },
          },
        );
      }
      return new Response(null, { status: 404 });
    };

    const api = new ControlRoomApi({
      baseUrl: "http://localhost:8765",
      fetchImpl: fetchMock,
      binaryDecodeScheduler: async ({ buffer, decodeInline }) => decodeInline(buffer),
    });

    const tensorRes = await api.analysis.parametricCubes.tensor("ds_xlang_01");
    expect(tensorRes.status).toBe("ready");
    if (tensorRes.status === "ready") {
      expect(tensorRes.data.datasetId).toBe("ds_xlang_01");
      expect(tensorRes.data.freqHz).toBeInstanceOf(Float64Array);
    }

    const fieldRes = await api.analysis.parametricCubes.modeField("ds_xlang_01", {
      case_index: 0,
      k_index: 0,
      mode_index: 0,
      view: "real",
      phase_rad: 0,
    });
    expect(fieldRes.status).toBe("ready");
    if (fieldRes.status === "ready") {
      expect(fieldRes.data.dtype).toBe("float32");
      expect(fieldRes.data.pointCount).toBe(2);
      expect(fieldRes.responseMetadata?.topologyHash).toBe("sha256:abc");
    }

    await expect(
      api.analysis.parametricCubes.modeField("ds_xlang_01", {
        case_index: 0,
        k_index: 0,
        mode_index: 9,
      }),
    ).rejects.toSatisfy((err: unknown) => {
      expect(isModeFieldOmittedByRetentionError(err)).toBe(true);
      if (isModeFieldOmittedByRetentionError(err)) {
        expect(err.details.mode_index).toBe(9);
        expect(err.details.retention_policy.policy).toBe("top_modes");
      }
      return true;
    });

    await expect(
      api.analysis.parametricCubes.modeField("ds_xlang_01", {
        case_index: 0,
        k_index: 0,
        mode_index: 1,
        expected_topology_fingerprint: "sha256:stale",
      }),
    ).rejects.toSatisfy((err: unknown) => {
      expect(isStaleEigenModeMeshError(err)).toBe(true);
      if (isStaleEigenModeMeshError(err)) {
        expect(err.details.expected_topology_fingerprint).toBe("sha256:abc");
        expect(err.details.active_viewport_topology_fingerprint).toBe("sha256:stale");
      }
      return true;
    });

    expect(calls).toHaveLength(4);
  });
});

describe("ParametricCubeTensorStore & ParametricModeFieldLruCache", () => {
  it("stores decoded FMPC01 TypedArrays externally and evicts superseded revisions and session scopes", async () => {
    const store = new ParametricCubeTensorStore(4);
    const decoded = decodeParametricCubeFmpc01(rustFmpc01ArrayBuffer());
    const load = vi.fn(async () => ({
      status: "ready" as const,
      data: decoded,
      etag: '"r1"',
      byteLength: 2832,
      contentRange: null,
    }));

    const keyR1 = store.ensureLoaded({
      clientScope: "client-a",
      sessionScopeKey: "session=s1&epoch=1&request_scope_epoch=1",
      datasetId: "ds_xlang_01",
      revision: 1,
      load,
    });
    await vi.waitFor(() => {
      expect(store.getSnapshot(keyR1).status).toBe("ready");
    });
    expect(store.getSnapshot(keyR1).data?.freqHz).toBeInstanceOf(Float64Array);
    expect(store.size).toBe(1);

    // Same revision hit does not re-fetch
    store.ensureLoaded({
      clientScope: "client-a",
      sessionScopeKey: "session=s1&epoch=1&request_scope_epoch=1",
      datasetId: "ds_xlang_01",
      revision: 1,
      load,
    });
    expect(load).toHaveBeenCalledTimes(1);

    // Revision bump automatically evicts r1
    const keyR2 = store.ensureLoaded({
      clientScope: "client-a",
      sessionScopeKey: "session=s1&epoch=1&request_scope_epoch=1",
      datasetId: "ds_xlang_01",
      revision: 2,
      load,
    });
    await vi.waitFor(() => {
      expect(store.getSnapshot(keyR2).status).toBe("ready");
    });
    expect(store.hasKey(keyR1)).toBe(false);
    expect(store.hasKey(keyR2)).toBe(true);
    expect(store.size).toBe(1);

    // SessionScopeKey change evicts prior session entries
    const keyS2 = store.ensureLoaded({
      clientScope: "client-a",
      sessionScopeKey: "session=s2&epoch=2&request_scope_epoch=2",
      datasetId: "ds_xlang_01",
      revision: 2,
      load,
    });
    await vi.waitFor(() => {
      expect(store.getSnapshot(keyS2).status).toBe("ready");
    });
    expect(store.hasKey(keyR2)).toBe(false);
    expect(store.size).toBe(1);
  });

  it("enforces bounded LRU eviction, revision/session invalidation, and structured 409 conflicts", async () => {
    const cache = new ParametricModeFieldLruCache(3);
    const makeLoader =
      (tag: number) =>
      async (): Promise<
        BinaryResourceResult<DecodedFieldVector, ParametricCubeModeFieldMetadata>
      > => ({
        status: "ready",
        data: makeSyntheticDecodedField(tag),
        etag: `"slice-${tag}"`,
        byteLength: 60,
        contentRange: null,
        responseMetadata: { topologyHash: "sha256:abc" },
      });

    const k0 = cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: "session=s1&epoch=1&request_scope_epoch=1",
      datasetId: "ds1",
      revision: 1,
      query: { case_index: 0, k_index: 0, mode_index: 0 },
      load: makeLoader(0),
    });
    const k1 = cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: "session=s1&epoch=1&request_scope_epoch=1",
      datasetId: "ds1",
      revision: 1,
      query: { case_index: 0, k_index: 0, mode_index: 1 },
      load: makeLoader(1),
    });
    const k2 = cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: "session=s1&epoch=1&request_scope_epoch=1",
      datasetId: "ds1",
      revision: 1,
      query: { case_index: 0, k_index: 0, mode_index: 2 },
      load: makeLoader(2),
    });
    await vi.waitFor(() => {
      expect(cache.getSnapshot(k2).status).toBe("ready");
    });
    expect(cache.size).toBe(3);

    // Touch k0 so k1 becomes LRU
    cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: "session=s1&epoch=1&request_scope_epoch=1",
      datasetId: "ds1",
      revision: 1,
      query: { case_index: 0, k_index: 0, mode_index: 0 },
      load: makeLoader(0),
    });

    // Inserting 4th slice evicts k1 (LRU), preserving k0 and k2!
    const k3 = cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: "session=s1&epoch=1&request_scope_epoch=1",
      datasetId: "ds1",
      revision: 1,
      query: { case_index: 0, k_index: 0, mode_index: 3 },
      load: makeLoader(3),
    });
    await vi.waitFor(() => {
      expect(cache.getSnapshot(k3).status).toBe("ready");
    });
    expect(cache.size).toBe(3);
    expect(cache.hasKey(k1)).toBe(false);
    expect(cache.hasKey(k0)).toBe(true);
    expect(cache.hasKey(k2)).toBe(true);
    expect(cache.hasKey(k3)).toBe(true);

    // Structured 409 retention conflict captured cleanly
    const kConflict = cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: "session=s1&epoch=1&request_scope_epoch=1",
      datasetId: "ds1",
      revision: 1,
      query: { case_index: 0, k_index: 0, mode_index: 9 },
      load: async () => {
        throw new ControlRoomApiError(
          "omitted by retention",
          409,
          "req-1",
          "mode_field_omitted_by_retention",
          {
            error_code: "mode_field_omitted_by_retention",
            dataset_id: "ds1",
            case_index: 0,
            k_index: 0,
            mode_index: 9,
            retention_policy: { policy: "top_modes", top_k: 2, store_equilibrium_m: true },
            message: "omitted by retention",
          },
        );
      },
    });
    await vi.waitFor(() => {
      expect(cache.getSnapshot(kConflict).status).toBe("conflict");
    });
    expect(cache.getSnapshot(kConflict).conflict?.kind).toBe(
      "mode_field_omitted_by_retention",
    );

    // Revision bump invalidates all prior-revision slices immediately
    const kRev2 = cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: "session=s1&epoch=1&request_scope_epoch=1",
      datasetId: "ds1",
      revision: 2,
      query: { case_index: 0, k_index: 0, mode_index: 0 },
      load: makeLoader(10),
    });
    await vi.waitFor(() => {
      expect(cache.getSnapshot(kRev2).status).toBe("ready");
    });
    expect(cache.size).toBe(1);
    expect(cache.hasKey(k0)).toBe(false);
    expect(cache.hasKey(kConflict)).toBe(false);
    expect(cache.hasKey(kRev2)).toBe(true);

    // SessionScopeKey change invalidates all prior-session slices immediately
    const kSession2 = cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: "session=s2&epoch=2&request_scope_epoch=2",
      datasetId: "ds1",
      revision: 2,
      query: { case_index: 0, k_index: 0, mode_index: 0 },
      load: makeLoader(20),
    });
    await vi.waitFor(() => {
      expect(cache.getSnapshot(kSession2).status).toBe("ready");
    });
    expect(cache.size).toBe(1);
    expect(cache.hasKey(kRev2)).toBe(false);
    expect(cache.hasKey(kSession2)).toBe(true);
  });

  it("does NOT permanently cache transient 409 stale_eigen_mode_mesh and recovers on revalidation while caching permanent retention omission", async () => {
    const cache = new ParametricModeFieldLruCache(4);
    const scope = "session=s1&epoch=1&request_scope_epoch=1";

    // 1. Transient 409 stale_eigen_mode_mesh -> subsequent ensureLoaded MUST re-fetch and recover to ready!
    let staleAttempts = 0;
    const staleLoader = vi.fn(
      async (): Promise<
        BinaryResourceResult<DecodedFieldVector, ParametricCubeModeFieldMetadata>
      > => {
        staleAttempts += 1;
        if (staleAttempts === 1) {
          throw new ControlRoomApiError(
            "stale mesh",
            409,
            "req-stale-1",
            "stale_eigen_mode_mesh",
            {
              error_code: "stale_eigen_mode_mesh",
              dataset_id: "ds1",
              expected_topology_fingerprint: "sha256:expected",
              active_viewport_topology_fingerprint: "sha256:old",
              message: "stale_eigen_mode_mesh: mesh mismatch",
            },
          );
        }
        return {
          status: "ready",
          data: makeSyntheticDecodedField(42),
          etag: '"recovered-slice"',
          byteLength: 60,
          contentRange: null,
          responseMetadata: { topologyHash: "sha256:expected" },
        };
      },
    );

    const kStale = cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: scope,
      datasetId: "ds1",
      revision: 1,
      query: { case_index: 0, k_index: 0, mode_index: 0 },
      load: staleLoader,
    });
    await vi.waitFor(() => {
      expect(cache.getSnapshot(kStale).status).toBe("conflict");
    });
    expect(cache.getSnapshot(kStale).conflict?.kind).toBe("stale_eigen_mode_mesh");
    expect(staleLoader).toHaveBeenCalledTimes(1);

    // Calling ensureLoaded again (force=false) MUST re-fetch and transition cleanly to ready!
    cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: scope,
      datasetId: "ds1",
      revision: 1,
      query: { case_index: 0, k_index: 0, mode_index: 0 },
      load: staleLoader,
    });
    await vi.waitFor(() => {
      expect(cache.getSnapshot(kStale).status).toBe("ready");
    });
    expect(staleLoader).toHaveBeenCalledTimes(2);
    expect(cache.getSnapshot(kStale).slice?.etag).toBe('"recovered-slice"');

    // 2. Permanent 409 mode_field_omitted_by_retention IS cached on subsequent ensureLoaded (force=false)
    const retentionLoader = vi.fn(async () => {
      throw new ControlRoomApiError(
        "omitted",
        409,
        "req-ret-1",
        "mode_field_omitted_by_retention",
        {
          error_code: "mode_field_omitted_by_retention",
          dataset_id: "ds1",
          case_index: 0,
          k_index: 0,
          mode_index: 9,
          retention_policy: { policy: "top_modes", top_k: 1, store_equilibrium_m: true },
          message: "omitted by retention",
        },
      );
    });
    const kOmitted = cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: scope,
      datasetId: "ds1",
      revision: 1,
      query: { case_index: 0, k_index: 0, mode_index: 9 },
      load: retentionLoader,
    });
    await vi.waitFor(() => {
      expect(cache.getSnapshot(kOmitted).status).toBe("conflict");
    });
    cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: scope,
      datasetId: "ds1",
      revision: 1,
      query: { case_index: 0, k_index: 0, mode_index: 9 },
      load: retentionLoader,
    });
    expect(retentionLoader).toHaveBeenCalledTimes(1);
  });

  it("enforces monotonic revision eviction, aborts superseded in-flight requests without evicting ready slices, and clears on session close", async () => {
    const store = new ParametricCubeTensorStore(4);
    const cache = new ParametricModeFieldLruCache(4);
    const decoded = decodeParametricCubeFmpc01(rustFmpc01ArrayBuffer());
    const scope = "session=s1&epoch=1&request_scope_epoch=1";

    // Load revision 3 into tensor store
    const keyR3 = store.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: scope,
      datasetId: "ds1",
      revision: 3,
      load: async () => ({
        status: "ready",
        data: decoded,
        etag: '"r3"',
        byteLength: 2832,
        contentRange: null,
      }),
    });
    await vi.waitFor(() => {
      expect(store.getSnapshot(keyR3).status).toBe("ready");
    });

    // Stale render requesting older revision 1 must NOT evict newer revision 3!
    store.syncScopeAndRevision("c1", scope, "ds1", 1);
    expect(store.hasKey(keyR3)).toBe(true);
    expect(store.getSnapshot(keyR3).status).toBe("ready");

    // In-flight mode-field request aborted via cancelInflight, while already-ready slice stays warm in LRU
    const kReady = cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: scope,
      datasetId: "ds1",
      revision: 3,
      query: { case_index: 0, k_index: 0, mode_index: 0 },
      load: async () => ({
        status: "ready",
        data: makeSyntheticDecodedField(1),
        etag: '"ready-0"',
        byteLength: 60,
        contentRange: null,
      }),
    });
    await vi.waitFor(() => {
      expect(cache.getSnapshot(kReady).status).toBe("ready");
    });

    let capturedSignal: AbortSignal | null = null;
    const kInflight = cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: scope,
      datasetId: "ds1",
      revision: 3,
      query: { case_index: 0, k_index: 0, mode_index: 1 },
      load: ({ signal }) => {
        capturedSignal = signal;
        return new Promise(() => {
          // Intentionally pending until aborted
        });
      },
    });
    expect(cache.hasKey(kInflight)).toBe(true);

    cache.cancelInflight(kInflight);
    expect(capturedSignal?.aborted).toBe(true);
    expect(cache.hasKey(kInflight)).toBe(false);

    // Calling cancelInflight on already-ready slice keeps it intact in LRU
    cache.cancelInflight(kReady);
    expect(cache.hasKey(kReady)).toBe(true);
    expect(cache.getSnapshot(kReady).status).toBe("ready");

    // Session close (invalidateClientSession with no staleSessionScopeKey) clears both stores
    store.invalidateClientSession("c1");
    cache.invalidateClientSession("c1");
    expect(store.size).toBe(0);
    expect(cache.size).toBe(0);
  });

  it("does not abort a shared in-flight request while another subscriber remains mounted, and aborts when the last subscriber unmounts", async () => {
    const cache = new ParametricModeFieldLruCache(4);
    const scope = "session=s1&epoch=1&request_scope_epoch=1";

    // 1. Two subscribers share the same in-flight key; unmounting the first keeps fetch alive for the second.
    let resolveShared!: (
      value: BinaryResourceResult<DecodedFieldVector, ParametricCubeModeFieldMetadata>,
    ) => void;
    let sharedSignal: AbortSignal | null = null;
    const sharedLoad = vi.fn(({ signal }: { signal: AbortSignal }) => {
      sharedSignal = signal;
      return new Promise<
        BinaryResourceResult<DecodedFieldVector, ParametricCubeModeFieldMetadata>
      >((resolve) => {
        resolveShared = resolve;
      });
    });

    const key = cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: scope,
      datasetId: "ds1",
      revision: 1,
      query: { case_index: 0, k_index: 0, mode_index: 0 },
      load: sharedLoad,
    });
    const unsub1 = cache.subscribe(key, vi.fn());
    const listener2 = vi.fn();
    const unsub2 = cache.subscribe(key, listener2);

    // Second subscriber triggers deduplicated ensureLoaded (no extra network call)
    cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: scope,
      datasetId: "ds1",
      revision: 1,
      query: { case_index: 0, k_index: 0, mode_index: 0 },
      load: sharedLoad,
    });
    expect(sharedLoad).toHaveBeenCalledTimes(1);

    // First subscriber unmounts -> cancelInflight MUST NOT abort while subscriber 2 is listening
    unsub1();
    cache.cancelInflight(key);
    expect(sharedSignal?.aborted).toBe(false);
    expect(cache.hasKey(key)).toBe(true);

    // Shared request resolves -> subscriber 2 transitions to ready
    resolveShared({
      status: "ready",
      data: makeSyntheticDecodedField(7),
      etag: '"shared-0"',
      byteLength: 60,
      contentRange: null,
      responseMetadata: { topologyHash: "sha256:abc" },
    });
    await vi.waitFor(() => {
      expect(cache.getSnapshot(key).status).toBe("ready");
    });
    expect(listener2).toHaveBeenCalled();
    unsub2();

    // 2. Sole/last subscriber unmounts while in-flight -> cancelInflight aborts and removes loading entry
    let soleSignal: AbortSignal | null = null;
    const soleKey = cache.ensureLoaded({
      clientScope: "c1",
      sessionScopeKey: scope,
      datasetId: "ds1",
      revision: 1,
      query: { case_index: 0, k_index: 0, mode_index: 1 },
      load: ({ signal }) => {
        soleSignal = signal;
        return new Promise(() => {
          // Pending until aborted
        });
      },
    });
    const unsubSole = cache.subscribe(soleKey, vi.fn());
    // Still mounted -> no abort
    cache.cancelInflight(soleKey);
    expect(soleSignal?.aborted).toBe(false);

    // Unmount sole subscriber -> aborts cleanly
    unsubSole();
    cache.cancelInflight(soleKey);
    expect(soleSignal?.aborted).toBe(true);
    expect(cache.hasKey(soleKey)).toBe(false);
  });

  it("fetches saved-run parametric cube manifest, tensor.bin, and mode-field via sessionless /v2/analysis/runs routes", async () => {
    const fmpcBytes = rustFmpc01ArrayBuffer();
    const fmvpBytes = makeFmvpV2F32("eigenmode_dm", [1, 2, 3, 4, 5, 6]);
    const calls: string[] = [];

    const fetchMock: typeof fetch = async (input) => {
      const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
      calls.push(url);
      if (url.includes("/v2/analysis/runs/run-saved-7/parametric-cubes/ds_xlang_01/tensor.bin")) {
        return new Response(fmpcBytes, {
          status: 200,
          headers: {
            "content-type": "application/octet-stream",
            "x-api-contract-version": "1.0.0",
            etag: '"parametric-cube:ds_xlang_01:r3:fmpc01"',
          },
        });
      }
      if (url.includes("/v2/analysis/runs/run-saved-7/parametric-cubes/ds_xlang_01/mode-field")) {
        return new Response(fmvpBytes, {
          status: 200,
          headers: {
            "content-type": "application/octet-stream",
            "x-api-contract-version": "1.0.0",
            etag: '"parametric-cube-field:ds_xlang_01:r3:eigenmode_dm:c0:k0:m0:real:p0"',
            "x-fullmag-mesh-topology-hash": "sha256:saved",
          },
        });
      }
      if (url.includes("/v2/analysis/runs/run-saved-7/parametric-cubes/ds_xlang_01")) {
        return new Response(
          JSON.stringify({
            schema: "fullmag.parametric_cube_manifest.v1",
            dataset_id: "ds_xlang_01",
            sweep_node_id: "sweep_1",
            revision: 3,
            etag: '"parametric-cube:ds_xlang_01:r3"',
            status: "complete",
            case_count: 2,
            k_count: 2,
            mode_count: 2,
            completed_cases: 2,
            failed_cases: 0,
            pending_cases: 0,
            failed_case_indices: [],
            retained_mode_field_chunks: 4,
            invalidation_scope: "equilibrium_fixed_mesh",
            state_policy: "independent",
            field_retention: { policy: "top_modes", top_k: 1, store_equilibrium_m: true },
            axes: [],
            has_tracking: true,
            switching_boundaries: [],
            plaquette_holonomy: [],
            cases: [],
            tensor_url: "/v2/analysis/runs/run-saved-7/parametric-cubes/ds_xlang_01/tensor.bin",
            mode_field_url: "/v2/analysis/runs/run-saved-7/parametric-cubes/ds_xlang_01/mode-field",
          }),
          {
            status: 200,
            headers: {
              "content-type": "application/json",
              "x-api-contract-version": "1.0.0",
            },
          },
        );
      }
      return new Response(null, { status: 404 });
    };

    const api = new ControlRoomApi({
      baseUrl: "http://localhost:8765",
      fetchImpl: fetchMock,
      binaryDecodeScheduler: async ({ buffer, decodeInline }) => decodeInline(buffer),
    });

    const scope = { runId: "run-saved-7", projectId: "proj-alpha" };
    const manifest = await api.analysis.parametricCubes.runManifest(scope, "ds_xlang_01");
    expect(manifest.dataset_id).toBe("ds_xlang_01");

    const tensor = await api.analysis.parametricCubes.runTensor(scope, "ds_xlang_01");
    expect(tensor.status).toBe("ready");

    const field = await api.analysis.parametricCubes.runModeField(scope, "ds_xlang_01", {
      case_index: 0,
      k_index: 0,
      mode_index: 0,
      view: "real",
    });
    expect(field.status).toBe("ready");
    expect(calls).toEqual([
      "http://localhost:8765/v2/analysis/runs/run-saved-7/parametric-cubes/ds_xlang_01?project_id=proj-alpha",
      "http://localhost:8765/v2/analysis/runs/run-saved-7/parametric-cubes/ds_xlang_01/tensor.bin?project_id=proj-alpha",
      "http://localhost:8765/v2/analysis/runs/run-saved-7/parametric-cubes/ds_xlang_01/mode-field?project_id=proj-alpha&case_index=0&k_index=0&mode_index=0&view=real",
    ]);
  });
});
