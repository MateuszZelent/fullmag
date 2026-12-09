import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

const capturedCalls: Array<{
  enabled?: boolean;
  load: (ctx: { sessionScopeKey?: string; signal: AbortSignal }) => Promise<unknown>;
  resolveRevision?: (data: unknown) => unknown;
  resourceKey: string;
  revisionKey?: string;
}> = [];

vi.mock("./useResource", () => ({
  useResource: (options: (typeof capturedCalls)[number]) => {
    capturedCalls.push(options);
    return {
      data: null,
      error: null,
      isLoading: false,
      refetch: vi.fn(),
      revision: null,
      status: "idle",
    };
  },
}));

vi.mock("./useSessionScopedResourceKey", () => ({
  useSessionScopedResourceKey: (path: string) => ({
    resourceKey: `session:test-session${path}`,
    sessionIdentity: { sessionId: "test-session" },
  }),
}));

const apiMock = {
  model: {
    tunnelBarriers: vi.fn(async () => ({ scene_revision: 3, items: [] })),
    exchangeBiasInterfaces: vi.fn(async () => ({ scene_revision: 4, items: [] })),
    interfacialAnisotropies: vi.fn(async () => ({ scene_revision: 5, items: [] })),
    externalCircuits: vi.fn(async () => ({ scene_revision: 6, items: [] })),
    validateMtj: vi.fn(async () => ({
      validation_version: "mtj-authoring-validation.v1",
      scene_revision: 6,
      valid: true,
      capability_status: "semantic_only",
      issues: [],
    })),
  },
  analysis: {
    mtj: {
      ivSweep: vi.fn(async () => ({
        stage_id: "stage_iv",
        manifest: { status: "completed", completed_points: 5, point_count: 5 },
        points: [],
      })),
      biasCurrentSweep: vi.fn(async () => ({
        stage_id: "stage_dc",
        manifest: { status: "completed", completed_points: 3, point_count: 3 },
        points: [],
      })),
      rfFrequencySweep: vi.fn(async () => ({
        stage_id: "stage_rf",
        manifest: { status: "completed", completed_points: 7, point_count: 7 },
        points: [],
      })),
      spatialFftMetadata: vi.fn(async () => ({
        stage_id: "stage_rf",
        point_index: 2,
        frequency_hz: 1.5e9,
        window_function: "hann",
        source_component: "mz",
        sample_count: 16,
      })),
      spatialFftField: vi.fn(async () => ({
        status: "ready",
        etag: '"fft-etag"',
        byteLength: 256,
      })),
    },
  },
};

vi.mock("../KernelContext", () => ({
  useKernel: () => ({ api: apiMock }),
}));

import {
  ANALYSIS_MTJ_BIAS_CURRENT_SWEEP_PATH,
  ANALYSIS_MTJ_IV_SWEEP_PATH,
  ANALYSIS_MTJ_RF_FREQUENCY_SWEEP_PATH,
  ANALYSIS_MTJ_SPATIAL_FFT_PATH,
  MODEL_EXCHANGE_BIAS_INTERFACES_PATH,
  MODEL_EXTERNAL_CIRCUITS_PATH,
  MODEL_INTERFACIAL_ANISOTROPIES_PATH,
  MODEL_SCENE_PATH,
  MODEL_TUNNEL_BARRIERS_PATH,
} from "../api/apiPaths";
import { RealtimeInvalidationBridge } from "../realtime/RealtimeInvalidationBridge";
import {
  useMtjBiasCurrentSweepResource,
  useMtjIvSweepResource,
  useMtjRfFrequencySweepResource,
  useMtjSpatialFftFieldResource,
  useMtjSpatialFftMetadataResource,
} from "./mtjAnalysisResources";
import {
  useExchangeBiasInterfacesResource,
  useExternalCircuitsResource,
  useInterfacialAnisotropiesResource,
  useTunnelBarriersResource,
  useValidateMtjCandidate,
} from "./mtjAuthoringResources";
import { ResourceInvalidationController } from "./ResourceInvalidationController";

describe("MTJ authoring and analysis resource hooks", () => {
  it("wires session-scoped keys, revision selectors, and API loaders for all MTJ resources", async () => {
    capturedCalls.length = 0;
    let validateFn: ReturnType<typeof useValidateMtjCandidate> | null = null;

    function Probe() {
      useTunnelBarriersResource();
      useExchangeBiasInterfacesResource();
      useInterfacialAnisotropiesResource();
      useExternalCircuitsResource();
      validateFn = useValidateMtjCandidate();
      useMtjIvSweepResource("stage_iv");
      useMtjBiasCurrentSweepResource("stage_dc");
      useMtjRfFrequencySweepResource("stage_rf");
      useMtjSpatialFftMetadataResource("stage_rf", {
        point_index: 2,
        window_function: "hann",
        source_component: "mz",
      });
      useMtjSpatialFftFieldResource("stage_rf", {
        point_index: 2,
        window_function: "hann",
        source_component: "mz",
      });
      useMtjIvSweepResource(null);
      return null;
    }

    renderToStaticMarkup(React.createElement(Probe));

    expect(capturedCalls).toHaveLength(10);
    expect(capturedCalls[0]?.resourceKey).toContain(MODEL_TUNNEL_BARRIERS_PATH);
    expect(capturedCalls[1]?.resourceKey).toContain(MODEL_EXCHANGE_BIAS_INTERFACES_PATH);
    expect(capturedCalls[2]?.resourceKey).toContain(MODEL_INTERFACIAL_ANISOTROPIES_PATH);
    expect(capturedCalls[3]?.resourceKey).toContain(MODEL_EXTERNAL_CIRCUITS_PATH);

    expect(capturedCalls[4]?.resourceKey).toContain("/analysis/iv-sweep/stage_iv");
    expect(capturedCalls[5]?.resourceKey).toContain("/analysis/bias-current-sweep/stage_dc");
    expect(capturedCalls[6]?.resourceKey).toContain("/analysis/rf-frequency-sweep/stage_rf");
    expect(capturedCalls[7]?.resourceKey).toContain("/analysis/spatial-fft/stage_rf?point_index=2");
    expect(capturedCalls[7]?.revisionKey).toContain("/analysis/spatial-fft/stage_rf");
    expect(capturedCalls[8]?.resourceKey).toContain("/analysis/spatial-fft/stage_rf/field.bin?point_index=2");
    expect(capturedCalls[8]?.revisionKey).toContain("/analysis/spatial-fft/stage_rf");
    expect(capturedCalls[9]?.enabled).toBe(false);

    const signal = new AbortController().signal;
    for (let i = 0; i < 9; i++) {
      const data = await capturedCalls[i]!.load({ sessionScopeKey: "scope-1", signal });
      expect(capturedCalls[i]!.resolveRevision?.(data)).toBeDefined();
    }

    expect(apiMock.model.tunnelBarriers).toHaveBeenCalledTimes(1);
    expect(apiMock.model.exchangeBiasInterfaces).toHaveBeenCalledTimes(1);
    expect(apiMock.model.interfacialAnisotropies).toHaveBeenCalledTimes(1);
    expect(apiMock.model.externalCircuits).toHaveBeenCalledTimes(1);
    expect(apiMock.analysis.mtj.ivSweep).toHaveBeenCalledWith("stage_iv", {
      sessionScopeKey: "scope-1",
      signal,
    });
    expect(apiMock.analysis.mtj.spatialFftField).toHaveBeenCalledWith(
      "stage_rf",
      { point_index: 2, window_function: "hann", source_component: "mz" },
      { sessionScopeKey: "scope-1", signal },
    );

    const validation = await validateFn!({
      validation_version: "mtj-authoring-validation.v1",
      base_revision: 6,
      candidate: { kind: "scene" },
    });
    expect(validation.capability_status).toBe("semantic_only");
  });

  it("invalidates MTJ model collections on scene updates and MTJ analysis on artifact updates", () => {
    const resources = new ResourceInvalidationController({
      emit: vi.fn(),
      on: vi.fn(),
    } as never);
    const invalidateSpy = vi.spyOn(resources, "invalidate");
    const invalidatePrefixSpy = vi.spyOn(resources, "invalidatePrefix");
    const bridge = new RealtimeInvalidationBridge(resources);

    bridge.handleEvent({
      type: "resource.batch_changed",
      session_id: "session-1",
      payload: {
        changes: [
          {
            resource: "scene",
            resource_id: "current",
            recommended_fetch: MODEL_SCENE_PATH,
            revision: 12,
          },
        ],
      },
    });

    expect(invalidateSpy).toHaveBeenCalledWith(MODEL_TUNNEL_BARRIERS_PATH, "dependent:/v2/sessions/current/model/scene:12");
    expect(invalidateSpy).toHaveBeenCalledWith(MODEL_EXCHANGE_BIAS_INTERFACES_PATH, "dependent:/v2/sessions/current/model/scene:12");
    expect(invalidateSpy).toHaveBeenCalledWith(MODEL_INTERFACIAL_ANISOTROPIES_PATH, "dependent:/v2/sessions/current/model/scene:12");
    expect(invalidateSpy).toHaveBeenCalledWith(MODEL_EXTERNAL_CIRCUITS_PATH, "dependent:/v2/sessions/current/model/scene:12");

    bridge.handleEvent({
      type: "resource.batch_changed",
      session_id: "session-1",
      payload: {
        changes: [
          {
            resource: "artifacts",
            resource_id: "catalog",
            revision: 13,
          },
        ],
      },
    });
    expect(invalidatePrefixSpy).toHaveBeenCalledWith("/v2/sessions/current/analysis/iv-sweep/", 13);
    expect(invalidatePrefixSpy).toHaveBeenCalledWith("/v2/sessions/current/analysis/bias-current-sweep/", 13);
    expect(invalidatePrefixSpy).toHaveBeenCalledWith("/v2/sessions/current/analysis/rf-frequency-sweep/", 13);
    expect(invalidatePrefixSpy).toHaveBeenCalledWith("/v2/sessions/current/analysis/spatial-fft/", 13);
    expect(ANALYSIS_MTJ_IV_SWEEP_PATH).toContain("/iv-sweep/");
    expect(ANALYSIS_MTJ_BIAS_CURRENT_SWEEP_PATH).toContain("/bias-current-sweep/");
    expect(ANALYSIS_MTJ_RF_FREQUENCY_SWEEP_PATH).toContain("/rf-frequency-sweep/");
    expect(ANALYSIS_MTJ_SPATIAL_FFT_PATH).toContain("/spatial-fft/");
  });
});
