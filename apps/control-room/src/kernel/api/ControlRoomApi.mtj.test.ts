import { describe, expect, it, vi } from "vitest";

import { ControlRoomApi, decodeSpatialFftAmplitudePhase } from "./ControlRoomApi";
import {
  ANALYSIS_MTJ_BIAS_CURRENT_SWEEP_PATH,
  ANALYSIS_MTJ_IV_SWEEP_PATH,
  ANALYSIS_MTJ_RF_FREQUENCY_SWEEP_PATH,
  ANALYSIS_MTJ_SPATIAL_FFT_FIELD_PATH,
  ANALYSIS_MTJ_SPATIAL_FFT_PATH,
  MODEL_EXCHANGE_BIAS_INTERFACES_PATH,
  MODEL_EXTERNAL_CIRCUITS_PATH,
  MODEL_INTERFACIAL_ANISOTROPIES_PATH,
  MODEL_MTJ_VALIDATION_PATH,
  MODEL_TUNNEL_BARRIERS_PATH,
} from "./apiPaths";
import { decodeFieldVector } from "./codecs/fieldVectorCodec";

const JSON_HEADERS = {
  "content-type": "application/json",
  "x-api-contract-version": "1.0.0",
};

function makeFmvpV2Buffer({
  grid = [2, 2, 1] as [number, number, number],
  nComp = 2,
  quantityId = "mtj_spatial_fft",
  values,
}: {
  grid?: [number, number, number];
  nComp?: number;
  quantityId?: string;
  values: number[];
}): ArrayBuffer {
  const buffer = new ArrayBuffer(48 + values.length * Float64Array.BYTES_PER_ELEMENT);
  const view = new DataView(buffer);
  for (const [idx, ch] of [..."FMVP"].entries()) {
    view.setUint8(idx, ch.charCodeAt(0));
  }
  view.setUint8(4, 2);
  view.setUint8(5, 1); // float64
  view.setUint8(6, nComp);
  view.setUint32(12, values.length, true);
  view.setUint32(16, grid[0], true);
  view.setUint32(20, grid[1], true);
  view.setUint32(24, grid[2], true);
  new TextEncoder().encodeInto(quantityId, new Uint8Array(buffer, 28, 16));
  new Float64Array(buffer, 48).set(values);
  return buffer;
}

describe("ControlRoomApi MTJ authoring and analysis facade", () => {
  it("routes MTJ CRUD and clone-only validation through OpenAPI v2 endpoints and forwards 409 conflicts", async () => {
    const calls: { method: string; url: URL; body?: string }[] = [];
    const fetchImpl = vi.fn<typeof fetch>(async (input, init) => {
      const url = new URL(String(input));
      const method = init?.method ?? "GET";
      calls.push({
        method,
        url,
        body: typeof init?.body === "string" ? init.body : undefined,
      });
      if (url.pathname === MODEL_TUNNEL_BARRIERS_PATH && method === "POST" && calls.length === 2) {
        return new Response(JSON.stringify({ error: "scene revision conflict" }), {
          status: 409,
          headers: JSON_HEADERS,
        });
      }
      if (url.pathname === MODEL_MTJ_VALIDATION_PATH) {
        return new Response(
          JSON.stringify({
            validation_version: "mtj-authoring-validation.v1",
            scene_revision: 4,
            valid: true,
            capability_status: "semantic_only",
            requested_lane: null,
            resolved_lane: null,
            issues: [],
          }),
          { status: 200, headers: JSON_HEADERS },
        );
      }
      return new Response(JSON.stringify({ scene_revision: 4, items: [] }), {
        status: 200,
        headers: JSON_HEADERS,
      });
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:3214",
      fetchImpl,
    });

    await api.model.tunnelBarriers();
    await expect(
      api.model.createTunnelBarrier({
        base_revision: 1,
        resource: {
          id: "tb_1",
          surface_selector: { kind: "object_pair", object_a: "free", object_b: "ref" },
          ra_p: 1e-11,
          tmr_0: 1.5,
          v_breakdown: 1.2,
          refresh_mode: "per_rk_stage",
          barrier_formulation: "broken_h1_robin",
          reaction_on_reference: false,
          enabled: true,
        },
      }),
    ).rejects.toMatchObject({ status: 409 });

    await api.model.exchangeBiasInterfaces();
    await api.model.interfacialAnisotropies();
    await api.model.externalCircuits();
    const validation = await api.model.validateMtj({
      validation_version: "mtj-authoring-validation.v1",
      base_revision: 4,
      candidate: { kind: "scene" },
    });

    expect(validation.valid).toBe(true);
    expect(validation.capability_status).toBe("semantic_only");
    expect(calls.map((c) => [c.method, c.url.pathname])).toEqual([
      ["GET", MODEL_TUNNEL_BARRIERS_PATH],
      ["POST", MODEL_TUNNEL_BARRIERS_PATH],
      ["GET", MODEL_EXCHANGE_BIAS_INTERFACES_PATH],
      ["GET", MODEL_INTERFACIAL_ANISOTROPIES_PATH],
      ["GET", MODEL_EXTERNAL_CIRCUITS_PATH],
      ["POST", MODEL_MTJ_VALIDATION_PATH],
    ]);
  });

  it("reads MTJ sweeps and decodes nComp=2 FMVP v2 spatial-FFT [amplitude, phase_rad] buffers", async () => {
    const fmvpBuffer = makeFmvpV2Buffer({
      grid: [2, 2, 1],
      nComp: 2,
      values: [0.1, -0.5, 0.25, 0.75, 0.4, 1.2, 0.85, -1.1],
    });
    const calls: { url: URL }[] = [];
    const fetchImpl = vi.fn<typeof fetch>(async (input) => {
      const url = new URL(String(input));
      calls.push({ url });
      if (url.pathname.endsWith("/field.bin")) {
        return new Response(fmvpBuffer, {
          status: 200,
          headers: {
            "content-type": "application/octet-stream",
            "x-api-contract-version": "1.0.0",
          },
        });
      }
      return new Response(
        JSON.stringify({
          stage_id: "stage_rf",
          points: [],
          available_points: [],
          binary_url: url.pathname + "/field.bin",
          frequency_hz: 1.5e9,
          grid_xyz: [2, 2, 1],
          n_comp: 2,
          point_index: 0,
          quantity_id: "mtj_spatial_fft",
          sample_count: 4,
          source_component: "mz",
          time_sample_count: 32,
          window_function: "hann",
        }),
        { status: 200, headers: JSON_HEADERS },
      );
    });

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:3214",
      fetchImpl,
    });

    await api.analysis.mtj.ivSweep("stage_iv");
    await api.analysis.mtj.biasCurrentSweep("stage_dc");
    await api.analysis.mtj.rfFrequencySweep("stage_rf");
    await api.analysis.mtj.spatialFftMetadata("stage_rf", {
      point_index: 2,
      window_function: "hann",
      source_component: "mz",
    });
    const fieldResult = await api.analysis.mtj.spatialFftField("stage_rf", {
      point_index: 2,
      window_function: "hann",
      source_component: "mz",
    });

    expect(fieldResult.status).toBe("ready");
    if (fieldResult.status === "ready") {
      expect(fieldResult.data.nComp).toBe(2);
      expect(fieldResult.data.quantityId).toBe("mtj_spatial_fft");
      expect(fieldResult.data.grid).toEqual([2, 2, 1]);
      expect(Array.from(fieldResult.data.amplitudes)).toEqual([0.1, 0.25, 0.4, 0.85]);
      expect(Array.from(fieldResult.data.phasesRad)).toEqual([-0.5, 0.75, 1.2, -1.1]);
    }

    expect(calls.map((c) => c.url.pathname)).toEqual([
      ANALYSIS_MTJ_IV_SWEEP_PATH.replace("{stage_id}", "stage_iv"),
      ANALYSIS_MTJ_BIAS_CURRENT_SWEEP_PATH.replace("{stage_id}", "stage_dc"),
      ANALYSIS_MTJ_RF_FREQUENCY_SWEEP_PATH.replace("{stage_id}", "stage_rf"),
      ANALYSIS_MTJ_SPATIAL_FFT_PATH.replace("{stage_id}", "stage_rf"),
      ANALYSIS_MTJ_SPATIAL_FFT_FIELD_PATH.replace("{stage_id}", "stage_rf"),
    ]);
    expect(calls[4]?.url.searchParams.get("point_index")).toBe("2");
    expect(calls[4]?.url.searchParams.get("window_function")).toBe("hann");
  });

  it("rejects spatial-FFT FMVP payloads whose component count is not 2", () => {
    const badBuffer = makeFmvpV2Buffer({
      grid: [1, 1, 1],
      nComp: 3,
      values: [1, 0, 0],
    });
    const decoded = decodeFieldVector(badBuffer);
    expect(() => decodeSpatialFftAmplitudePhase(decoded)).toThrow(/nComp=2/);
  });
});
