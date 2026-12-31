import { describe, expect, it } from "vitest";

import type {
  TextureEventWireV2,
  ThieleTrajectoryFitResourceV2,
} from "@/kernel/api/apiTypes";

import {
  applyCoreEventLinkOverride,
  attachEvaluatedThieleFit,
  attachLiveCoreMonitor,
  importSkyrmionReportForCoreTracking,
  selectCoreTrackById,
  splitTrackAtPbcSeamsAndGaps,
  type CoreTrackSeriesRecord,
} from "./coreTrackingInstanceModel";

describe("coreTrackingInstanceModel", () => {
  it("imports fullmag.skyrmion.v1 losslessly preserving null gaps and hasSavedFieldFrames=false", () => {
    const raw = JSON.stringify({
      schema: "fullmag.skyrmion.v1",
      source: "fege_benchmark_layer15",
      layer: 15,
      samples: [
        {
          time_s: 0.0,
          q: -0.99,
          x_m: 12e-9,
          y_m: -4e-9,
          vx_m_s: 15.0,
          vy_m_s: 2.0,
          energy_J: 1.2e-20,
          status: "ok",
        },
        {
          time_s: 1e-11,
          q: null,
          x_m: null,
          y_m: null,
          vx_m_s: null,
          vy_m_s: null,
          energy_J: null,
          status: "topology_lost",
        },
        {
          time_s: 2e-11,
          q: -0.98,
          x_m: 14e-9,
          y_m: -3e-9,
          vx_m_s: 14.0,
          vy_m_s: 1.5,
          energy_J: 1.1e-20,
          status: "ok",
        },
      ],
    });

    const dataset = importSkyrmionReportForCoreTracking(raw);
    expect(dataset.hasSavedFieldFrames).toBe(false);
    expect(dataset.origin).toBe("skyrmion_v1_report");
    expect(dataset.tracks).toHaveLength(1);
    const pts = dataset.tracks[0]!.points;
    expect(pts[1]?.xM).toBeNull();
    expect(pts[1]?.qLocal).toBeNull();
    expect(pts[1]?.vxMS).toBeNull();

    const segments = splitTrackAtPbcSeamsAndGaps(dataset.tracks[0]!);
    expect(segments).toHaveLength(2);
    expect(segments[0]?.points).toHaveLength(1);
    expect(segments[1]?.points).toHaveLength(1);
  });

  it("splits wrapped core tracks cleanly across PBC seam crossings", () => {
    const track: CoreTrackSeriesRecord = {
      trackId: "core-a",
      label: "Core A",
      objectId: "fm-disk",
      textureClass: "Néel Skyrmion",
      points: [
        {
          sampleId: "s-0",
          frameId: "f-0",
          trackId: "core-a",
          segmentId: "seg-1",
          timeS: 0,
          xM: 95e-9,
          yM: 0,
          unwrappedXM: 95e-9,
          unwrappedYM: 0,
          imageShift: [0, 0],
          vxMS: 20,
          vyMS: 0,
          qLocal: -1,
          energyJ: 1e-20,
          qualityCode: "ok",
        },
        {
          sampleId: "s-1",
          frameId: "f-1",
          trackId: "core-a",
          segmentId: "seg-1",
          timeS: 1e-11,
          xM: -95e-9,
          yM: 0,
          unwrappedXM: 105e-9,
          unwrappedYM: 0,
          imageShift: [1, 0],
          vxMS: 20,
          vyMS: 0,
          qLocal: -1,
          energyJ: 1e-20,
          qualityCode: "ok",
        },
      ],
    };

    const segments = splitTrackAtPbcSeamsAndGaps(track);
    expect(segments).toHaveLength(2);
    expect(segments[0]?.imageShift).toEqual([0, 0]);
    expect(segments[1]?.imageShift).toEqual([1, 0]);
  });

  it("preserves Thiele identifiability, auditable event overrides, live monitor state, and sort-invariant selection", () => {
    const raw = JSON.stringify({
      schema: "fullmag.skyrmion.v1",
      source: "sim-core",
      layer: 0,
      samples: [
        {
          time_s: 0,
          q: -1,
          x_m: 0,
          y_m: 0,
          vx_m_s: 1,
          vy_m_s: 0,
          energy_J: 1e-20,
          status: "ok",
        },
      ],
    });
    const event: TextureEventWireV2 = {
      event_id: "ev-switch-1",
      kind: "polarity_switch",
      status: "confirmed",
      t_begin_s: 1e-10,
      t_end_s: 1.2e-10,
      before_ids: ["track-1"],
      after_ids: ["track-2"],
      reason_codes: ["mz_sign_flip"],
    };
    const fit: ThieleTrajectoryFitResourceV2 = {
      schema_version: "thiele_fit.v1",
      gyromagnetic_z: -1.3e-14,
      mass_kg: 1.0e-23,
      dissipation_tensor_2x2: [
        [1e-15, 0],
        [0, 1e-15],
      ],
      spring_tensor_2x2: [
        [1e-3, 0],
        [0, 1e-3],
      ],
      skyrmion_hall_angle_rad: 0.35,
      hall_angle_qualified: true,
      std_errors: {},
      r_squared: 0.99,
      residual_rms_n: 1e-16,
      fit_regime: "massive_gyrotropic",
      condition_number: 180,
      provenance: {
        requested_execution: "auto",
        resolved_execution: "cpu",
        discretization: "fdm",
        analysis_device: "cpu",
      },
    };

    const base = {
      ...importSkyrmionReportForCoreTracking(raw, { trackId: "track-1" }),
      events: [event],
    };
    const withThiele = attachEvaluatedThieleFit(base, fit);
    expect(withThiele.thieleAssessment?.status).toBe("calibrated_full");

    const withOverride = applyCoreEventLinkOverride(withThiele, "ev-switch-1", "track-2-verified");
    expect(withOverride.eventLinkOverrides["ev-switch-1"]).toBe("track-2-verified");

    const withLive = attachLiveCoreMonitor(withOverride, "mon-1", "sub-9");
    expect(withLive.liveSubscription?.connected).toBe(true);
    expect(withLive.liveSubscription?.monitorId).toBe("mon-1");

    expect(selectCoreTrackById(withLive.tracks, "track-1")?.trackId).toBe("track-1");
    expect(selectCoreTrackById(withLive.tracks, "missing")).toBeNull();
  });
});
