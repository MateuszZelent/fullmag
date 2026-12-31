import { describe, expect, it, vi } from "vitest";

import type {
  TextureLiveFrameResourceV2,
  TextureLiveStatusResourceV2,
} from "../api/apiTypes";
import {
  decodeTextureBinaryBlock,
  normalizeLiveTextureFrameWire,
  normalizeLiveTextureStatusWire,
  normalizePptxExportRequestWire,
  normalizeTextureEventsPageWire,
  normalizeTextureJobRequestWire,
  normalizeTextureResultManifestWire,
  normalizeTextureTracksPageWire,
} from "../api/ControlRoomApi";
import { CommandRegistry } from "../commands/CommandRegistry";

import {
  buildLiveFrameOverlayModel,
  createToggleLiveTextureTracksCommand,
  LiveTextureTracksStore,
  selectLiveTextureMonitor,
  textureStatusMatchesSession,
  TextureLiveStreamCoordinator,
  textureLiveFrameResourceKey,
  textureResultResourceKey,
  textureTracksResourceKey,
  TOGGLE_LIVE_TEXTURE_TRACKS_COMMAND_ID,
} from "./textureResources";

function makeStatus(revision: number, latestFrameId: string, epoch = "ep-1"): TextureLiveStatusResourceV2 {
  return {
    revision,
    session_id: "sess-A",
    ownership_epoch: epoch,
    run_id: "run-1",
    monitors: [
      {
        monitor_id: "mon-1",
        name: "Skyrmion monitor",
        plane: "xy",
        every_s: 1e-10,
        storage_policy: "tracks",
        latest_frame_id: latestFrameId,
        latest_sequence: revision,
        latest_time_s: revision * 1e-10,
        lag_frames: 0,
        dropped_frames: 0,
        gap_count: 0,
        active_track_count: 2,
      },
    ],
    capabilities: {
      live_tracking: true,
      replayable_storage: true,
      analysis_devices: ["cpu"],
    },
  };
}

function makeFrame(revision: number, frameId: string, x1Nm: number, x2Nm: number): TextureLiveFrameResourceV2 {
  return {
    monitor_id: "mon-1",
    frame_id: frameId,
    revision,
    sequence: revision,
    source_step: revision * 100,
    source_time_s: revision * 1e-9,
    support: {
      plane: "xy",
      origin_m: [0, 0, 0],
      cell_size_m: [2e-9, 2e-9],
    },
    detections: [
      {
        detection_id: `det-${revision}-1`,
        texture_class: "Néel Skyrmion",
        center_m: [x1Nm * 1e-9, 50e-9],
        center_method: "signed_moment",
        q_local: -1,
        winding: 1,
        polarity: -1,
        circulation: 0,
        helicity_rad: 0,
        radius_m: 12e-9,
        quality_code: "ok",
      },
      {
        detection_id: `det-${revision}-2`,
        texture_class: "Néel Skyrmion",
        center_m: [x2Nm * 1e-9, 50e-9],
        center_method: "signed_moment",
        q_local: -1,
        winding: 1,
        polarity: -1,
        circulation: 0,
        helicity_rad: 0,
        radius_m: 12e-9,
        quality_code: "ok",
      },
    ],
    track_samples: [
      {
        track_id: "track-1",
        segment_id: "track-1:seg-1",
        frame_id: frameId,
        detection_id: `det-${revision}-1`,
        time_s: revision * 1e-9,
        wrapped_m: [x1Nm * 1e-9, 50e-9],
        velocity_m_s: [10, 0],
        polarity: -1,
        q_local: -1,
        radius_m: 12e-9,
        quality_code: "ok",
      },
      {
        track_id: "track-2",
        segment_id: "track-2:seg-1",
        frame_id: frameId,
        detection_id: `det-${revision}-2`,
        time_s: revision * 1e-9,
        wrapped_m: [x2Nm * 1e-9, 50e-9],
        velocity_m_s: [-10, 0],
        polarity: -1,
        q_local: -1,
        radius_m: 12e-9,
        quality_code: "ok",
      },
    ],
    events: [],
  };
}

describe("textureResources monotonic revision, session isolation, and reconnect HTTP recovery", () => {
  it("rejects out-of-order HTTP responses and deduplicates repeated revisions", () => {
    const coord = new TextureLiveStreamCoordinator();
    coord.onSessionSwitch("scope:session-A@1");

    expect(coord.acceptStatus(makeStatus(5, "f-5"), "scope:session-A@1")).toBe("accepted");
    expect(coord.acceptFrame(makeFrame(5, "f-5", 60, 140), "scope:session-A@1")).toBe("accepted");

    // Out-of-order delayed response from earlier revision 3 must be rejected
    expect(coord.acceptStatus(makeStatus(3, "f-3"), "scope:session-A@1")).toBe("rejected_stale");
    expect(coord.acceptFrame(makeFrame(3, "f-3", 50, 150), "scope:session-A@1")).toBe(
      "rejected_stale",
    );

    const snapAfterStale = coord.getSnapshot();
    expect(snapAfterStale.highestStatusRevision).toBe(5);
    expect(snapAfterStale.framesByMonitor["mon-1"]?.frame_id).toBe("f-5");
    expect(snapAfterStale.rejectedStaleCount).toBe(2);

    // Duplicate revision 5 is ignored cleanly
    expect(coord.acceptStatus(makeStatus(5, "f-5"), "scope:session-A@1")).toBe("duplicate");
    expect(coord.acceptFrame(makeFrame(5, "f-5", 60, 140), "scope:session-A@1")).toBe("duplicate");
    expect(coord.getSnapshot().duplicateIgnoredCount).toBe(2);
  });

  it("clears all live overlay history on session switch and rejects stale in-flight responses from prior sessions", () => {
    const coord = new TextureLiveStreamCoordinator();
    coord.onSessionSwitch("scope:session-A@1");
    coord.acceptStatus(makeStatus(2, "f-2"), "scope:session-A@1");
    coord.acceptFrame(makeFrame(2, "f-2", 55, 145), "scope:session-A@1");
    expect(Object.keys(coord.getSnapshot().framesByMonitor)).toEqual(["mon-1"]);

    // Switch to session B@1 -> zero foreign tracks remain
    coord.onSessionSwitch("scope:session-B@1");
    expect(coord.getSnapshot().status).toBeNull();
    expect(coord.getSnapshot().framesByMonitor).toEqual({});
    expect(coord.getSnapshot().historyByMonitor).toEqual({});

    // Late response arriving from session A@1 must be rejected as wrong owner
    expect(coord.acceptFrame(makeFrame(9, "f-9", 90, 110), "scope:session-A@1")).toBe(
      "rejected_owner",
    );
    expect(coord.getSnapshot().framesByMonitor).toEqual({});
  });

  it("recovers authoritative snapshot via HTTP after a WebSocket disconnect", async () => {
    const coord = new TextureLiveStreamCoordinator();
    coord.onSessionSwitch("scope:session-A@1");
    coord.acceptStatus(makeStatus(1, "f-1"), "scope:session-A@1");
    coord.acceptFrame(makeFrame(1, "f-1", 50, 150), "scope:session-A@1");

    coord.onDisconnected();
    expect(coord.getSnapshot().connectionState).toBe("disconnected");

    const fetchStatus = vi.fn(async () => makeStatus(4, "f-4"));
    const fetchFrame = vi.fn(async () => makeFrame(4, "f-4", 70, 130));

    const recovered = await coord.recoverSnapshotViaHttp({ fetchStatus, fetchFrame });
    expect(recovered).toBe(true);
    expect(fetchStatus).toHaveBeenCalledTimes(1);
    expect(fetchFrame).toHaveBeenCalledWith(
      "mon-1",
      "f-4",
      expect.objectContaining({ sessionScopeKey: "scope:session-A@1" }),
    );
    expect(coord.getSnapshot().connectionState).toBe("connected");
    expect(coord.getSnapshot().highestStatusRevision).toBe(4);
    expect(coord.getSnapshot().historyByMonitor["mon-1"]?.["track-1"]).toHaveLength(2);
  });

  it("selects only a monitor with a published frame on the requested plane", () => {
    const monitor = makeStatus(2, "f-2").monitors[0]!;
    const monitors = [
      { ...monitor, monitor_id: "empty", latest_frame_id: null },
      { ...monitor, monitor_id: "xz", plane: "xz" as const },
      { ...monitor, monitor_id: "xy" },
    ];
    expect(selectLiveTextureMonitor(monitors)?.monitor_id).toBe("xz");
    expect(selectLiveTextureMonitor(monitors, "xy")?.monitor_id).toBe("xy");
    expect(selectLiveTextureMonitor(monitors, "yz")).toBeNull();
    expect(selectLiveTextureMonitor([monitors[0]!])).toBeNull();
  });

  it("requires the current session owner and numeric request-scope epoch", () => {
    const identity = { sessionId: "sess-A", sessionEpoch: "sess-A@123", requestScopeEpoch: "api:7" };
    const status = makeStatus(1, "f-1", "7");
    expect(textureStatusMatchesSession(status, identity)).toBe(true);
    expect(textureStatusMatchesSession({ ...status, session_id: "sess-B" }, identity)).toBe(false);
    expect(textureStatusMatchesSession({ ...status, ownership_epoch: 6 }, identity)).toBe(false);
    expect(textureStatusMatchesSession(status, null)).toBe(false);
  });

  it("clears history on resubscription to the same monitor and accepts sequence zero", () => {
    const coord = new TextureLiveStreamCoordinator();
    const scope = "session=sess-A&epoch=epoch&request_scope_epoch=api%3A7";
    coord.onSessionSwitch(scope);
    const status = makeStatus(10, "f-3", "7");
    const monitor = status.monitors[0]!;
    coord.acceptStatus({ ...status, monitors: [{ ...monitor, subscription_id: "sub-1" }] }, scope);
    expect(coord.acceptFrame(makeFrame(3, "f-3", 60, 140), scope, "sub-1")).toBe("accepted");
    coord.acceptStatus({
      ...status, revision: 11,
      monitors: [{ ...monitor, subscription_id: "sub-2", latest_frame_id: "f-0", latest_sequence: 0 }],
    }, scope);
    expect(coord.getSnapshot().historyByMonitor).toEqual({});
    expect(coord.acceptFrame(makeFrame(3, "f-3", 60, 140), scope, "sub-1")).toBe("rejected_stale");
    expect(coord.acceptFrame(makeFrame(0, "f-0", 50, 150), scope, "sub-2")).toBe("accepted");
    expect(coord.getSnapshot().historyByMonitor["mon-1"]?.["track-1"]).toHaveLength(1);
    expect(coord.getSnapshot().framesByMonitor["mon-1"]?.sequence).toBe(0);
  });

  it("keeps the overlay disconnected during in-flight responses and handles recovery errors", async () => {
    const coord = new TextureLiveStreamCoordinator();
    coord.onSessionSwitch("scope:A");
    coord.acceptStatus(makeStatus(1, "f-1"), "scope:A");
    coord.onDisconnected();
    coord.acceptFrame(makeFrame(1, "f-1", 50, 150), "scope:A", null);
    expect(coord.getSnapshot().connectionState).toBe("disconnected");
    const recovered = await coord.recoverSnapshotViaHttp({
      fetchStatus: vi.fn(async () => { throw new Error("offline"); }),
      fetchFrame: vi.fn(async () => null),
    });
    expect(recovered).toBe(false);
    expect(coord.getSnapshot().connectionState).toBe("disconnected");
  });

  it("builds live 2-core opposing-motion overlay gated by Show texture tracks command", async () => {
    const store = new LiveTextureTracksStore();
    const commands = new CommandRegistry();
    commands.register(createToggleLiveTextureTracksCommand(store));

    const coord = new TextureLiveStreamCoordinator();
    coord.onSessionSwitch("scope:live");
    coord.acceptFrame(makeFrame(1, "f-1", 50, 150), "scope:live");
    coord.acceptFrame(makeFrame(2, "f-2", 60, 140), "scope:live");
    coord.acceptFrame(makeFrame(3, "f-3", 70, 130), "scope:live");

    const latest = coord.getSnapshot().framesByMonitor["mon-1"]!;
    const history = coord.getSnapshot().historyByMonitor["mon-1"]!;

    // Hidden before command toggles `Show texture tracks`
    expect(buildLiveFrameOverlayModel(latest, history, store.getSnapshot())).toBeNull();

    await commands.execute(TOGGLE_LIVE_TEXTURE_TRACKS_COMMAND_ID, {} as never);
    expect(store.getSnapshot().visible).toBe(true);

    const model = buildLiveFrameOverlayModel(latest, history, store.getSnapshot());
    expect(model).not.toBeNull();
    expect(model!.markers).toHaveLength(2);
    expect(model!.trackSegments).toHaveLength(2);
    expect(model!.markers[0]!.velocityUvMS).toEqual([10, 0]);
    expect(model!.markers[1]!.velocityUvMS).toEqual([-10, 0]);
    const shifted = buildLiveFrameOverlayModel({
      ...latest,
      support:{...latest.support, origin_m:[-80e-9, -40e-9, -1e-9], slice_offset_m:0.5e-9},
    }, history, store.getSnapshot());
    expect(shifted?.markers).toHaveLength(2);
    for (const point of shifted!.markers) {
      expect(point.worldM).toEqual([point.uvM[0], point.uvM[1], 0.5e-9]);
    }
  });

  it("pins a measured report to the result cache key and dataset, independent of the resource revision", () => {
    const manifest = normalizeTextureResultManifestWire({
      result_id: "r", revision: 9, cache_key: "k:1",
      source: { source_id: "s", dataset_revision: "rev-A" },
    });
    const report = {
      result_id: manifest.result_id, output_filename: "measured.pptx",
      theme: "publication_light", overwrite: false, include_sections: ["title_provenance"],
    } as const;
    expect(manifest.revision).toBe("9");
    expect(normalizePptxExportRequestWire({
      ...report, expected_result_cache_key: manifest.cache_key, expected_dataset_revision: manifest.dataset_revision,
    })).toMatchObject({ result_id: "r", expected_result_cache_key: "k:1", expected_dataset_revision: "rev-A" });

    const legacy = normalizeTextureResultManifestWire({ result_id: "legacy", revision: 27 });
    const wire = normalizePptxExportRequestWire({
      ...report, result_id: legacy.result_id, expected_result_cache_key: legacy.cache_key,
      expected_dataset_revision: legacy.dataset_revision,
    });
    expect(wire).not.toHaveProperty("expected_result_cache_key");
    expect(wire).not.toHaveProperty("expected_dataset_revision");
  });

  it("encodes canonical resource keys cleanly", () => {
    expect(textureLiveFrameResourceKey("mon/a", "frame#1")).toContain("mon%2Fa");
    expect(textureResultResourceKey("res:1")).toContain("res%3A1");
    expect(textureTracksResourceKey("res-1", { limit: 50, track_id: "t-1" })).toContain(
      "limit=50&track_id=t-1",
    );
  });

  it("decodes Rust FMTB.v1\\0 binary float64 blocks and normalizes fullmag-api v2 request/response wire contracts", () => {
    // Build exact Rust `encode_fmtb_f64_block` buffer:
    // [0..8] = "FMTB.v1\0", [8..12] = dtype 1u32 LE, [12..16] = ndim 2u32 LE,
    // [16..32] = shape [2u64, 3u64] LE, [32..64] = 32-byte SHA-256, [64..112] = 6 f64_le values
    const shape = [2, 3];
    const headerLen = 8 + 4 + 4 + shape.length * 8 + 32;
    const expectedValues = [1.25, -2.5, 3.75, 4.0, -5.125, 6.5];
    const buf = new ArrayBuffer(headerLen + expectedValues.length * 8);
    const bytes = new Uint8Array(buf);
    const view = new DataView(buf);
    const magicBytes = [0x46, 0x4d, 0x54, 0x42, 0x2e, 0x76, 0x31, 0x00];
    magicBytes.forEach((b, idx) => {
      bytes[idx] = b;
    });
    view.setUint32(8, 1, true); // float64_le
    view.setUint32(12, 2, true); // ndim = 2
    view.setBigUint64(16, 2n, true);
    view.setBigUint64(24, 3n, true);
    for (let i = 0; i < 32; i += 1) {
      bytes[32 + i] = 0xab;
    }
    expectedValues.forEach((val, idx) => {
      view.setFloat64(headerLen + idx * 8, val, true);
    });

    const decoded = decodeTextureBinaryBlock(buf);
    expect(decoded.magic).toBe("FMTB.v1");
    expect(decoded.dtype).toBe("f64");
    expect(decoded.shape).toEqual([2, 3]);
    expect(decoded.payloadSha256).toBe("ab".repeat(32));
    expect(Array.from(decoded.values as Float64Array)).toEqual(expectedValues);

    // Job & PPTX request wire normalization
    expect(
      normalizeTextureJobRequestWire({
        operation: "classify_modes",
        run_id: "run-99",
        stage_id: "relax",
        parameters: { m_max: 8 },
      }),
    ).toMatchObject({
      operation: "classify_modes",
      source: { kind: "saved_run", run_id: "run-99", stage_id: "relax" },
    });
    expect(
      normalizeTextureJobRequestWire({
        operation: "track",
        trajectory_path: "/tmp/sim.zarr",
      }),
    ).toMatchObject({
      source: { kind: "artifact_path", path: "/tmp/sim.zarr" },
    });
    expect(
      normalizeTextureJobRequestWire({
        operation: "detect",
        run_id: "current",
      }),
    ).toMatchObject({
      source: { kind: "active_session" },
    });

    const pptxWire = normalizePptxExportRequestWire({
      run_id: "run-99",
      output_filename: "deck.pptx",
      theme: "publication_light",
      overwrite: true,
      include_sections: ["title_provenance"],
      ui_capture_attachments: [
        {
          slot_id: "s1",
          png_base64: "iVBORw0KGgo=",
          sha256: "a".repeat(64),
          label: "Cap",
          provenance_kind: "ui_capture",
        },
      ],
    });
    expect(pptxWire.source).toEqual({ kind: "saved_run", run_id: "run-99" });
    expect((pptxWire.ui_capture_attachments as Record<string, unknown>[])[0]).toEqual({
      slot_id: "s1",
      png_base64: "iVBORw0KGgo=",
      sha256: "a".repeat(64),
      label: "Cap",
    });

    // Live status / frame / result / page wire normalization from Rust `fullmag-api` shapes
    const normStatus = normalizeLiveTextureStatusWire({
      schema_version: "fullmag.live_textures.v1",
      session_id: "sess-1",
      session_epoch: 7,
      resource_revision: 12,
      monitors: [
        {
          monitor_id: "m1",
          name: "tex",
          support: { plane: "xz", slice_coordinate_m: 5e-9 },
          every_s: 1e-11,
          storage_policy: "replayable",
          latest_frame_id: "fr-12",
          latest_source_time_s: 1.2e-9,
          lag_frames: 0,
          dropped_frame_count: 3,
          gap_count: 1,
          active_track_count: 2,
        },
      ],
      capabilities: {
        live_tracking_supported: true,
        supported_analysis_devices: ["cpu", "auto"],
      },
    });
    expect(normStatus.revision).toBe(12);
    expect(normStatus.ownership_epoch).toBe(7);
    expect(normStatus.monitors[0]).toMatchObject({
      plane: "xz",
      slice_coordinate_m: 5e-9,
      latest_time_s: 1.2e-9,
      dropped_frames: 3,
    });
    expect(normStatus.capabilities.analysis_devices).toEqual(["cpu"]);

    const normFrame = normalizeLiveTextureFrameWire({
      monitor_id: "m1",
      frame_id: "fr-12",
      sequence: 12,
      source_step: 120,
      source_time_s: 1.2e-9,
      support: {
        plane: "xz",
        slice_coordinate_m: 5e-9,
        periodic_axes: [true, false, true],
        roi_bounds_m: { u_min_m: 0, u_max_m: 100e-9, v_min_m: 0, v_max_m: 50e-9 },
      },
      detections: [],
      track_samples: [
        {
          track_id: "t1",
          segment_id: "s1",
          frame_id: "fr-12",
          detection_id: "d1",
          source_time_s: 1.2e-9,
          wrapped_m: [10e-9, 20e-9],
          quality_code: "ok",
        },
      ],
      events: [],
    });
    expect(normFrame.revision).toBe(12);
    expect(normFrame.support.origin_m).toEqual([0, 0, 0]);
    expect(normFrame.support.slice_offset_m).toBe(5e-9);
    expect(normFrame.support.periodic_axes).toEqual(["u", "v"]);
    expect(normFrame.track_samples[0]?.time_s).toBe(1.2e-9);

    expect(normFrame.support.periodic_bounds_uv_m).toBeNull();
    const flipped = normalizeLiveTextureFrameWire({
      support: {
        plane: "xz", u_axis: [0, 0, 1], v_axis: [1, 0, 0],
        periodic_axes: [true, false, false],
        periodic_bounds_uv_m: [-3e-9, 3e-9, -80e-9, 80e-9],
        roi_bounds_m: { u_min_m: 0, u_max_m: 2e-9, v_min_m: 0, v_max_m: 50e-9 },
      },
    });
    expect(flipped.support.periodic_axes).toEqual(["v"]);
    expect(flipped.support.periodic_bounds_uv_m).toEqual([-3e-9, 3e-9, -80e-9, 80e-9]);

    const normManifest = normalizeTextureResultManifestWire({
      result_id: "res-1",
      cache_key: "ck-99",
      source: { source_id: "run:42" },
      completeness: { recorded_sample_count: 151, gap_count: 2 },
      track_count: 1,
      event_count: 1,
      provenance: {
        requested_execution: { backend: "fdm", device: "auto" },
        resolved_execution: { backend: "fdm", device: "cpu" },
        resolved_analysis_device: "cpu",
        discretization: "fdm",
      },
      mode_classification: {
        schema_version: "topological_modes.v1",
        cache_key: "mc-1",
        phasor_convention: "exp_plus_i_omega_t",
        texture_invariants: {
          q: -1,
          trust: "qualified",
          polarity: -1,
          circulation: 1,
          winding: 1,
          helicity_rad: 0,
          texture_class: "Néel Skyrmion",
          center_xy_m: [0, 0],
          multi_core_detected: false,
        },
        modes: [],
        doublets: [],
        provenance: {},
        warnings: [],
      },
      bicoherence_3ms: {
        segment_count: 16,
        significance_threshold_95: 0.18,
        detected_channels: [],
        provenance: {},
      },
      blocks: [],
    });
    expect(normManifest.revision).toBe("ck-99");
    expect(normManifest.source_id).toBe("run:42");
    expect(normManifest.frame_count).toBe(151);
    expect(normManifest.gap_count).toBe(2);
    expect(normManifest.provenance.resolved_execution).toBe("fdm:cpu");
    expect(normManifest.mode_classification?.texture_invariants).toMatchObject({
      p: -1,
      c: 1,
      w: 1,
    });
    expect(normManifest.bicoherence?.segment_count).toBe(16);

    const normTracks = normalizeTextureTracksPageWire({
      result_id: "res-1",
      samples: [{ track_id: "t1", source_time_s: 2.5e-9 }],
    });
    expect(normTracks.items[0]?.time_s).toBe(2.5e-9);
    const normEvents = normalizeTextureEventsPageWire({
      result_id: "res-1",
      events: [{ event_id: "e1", kind: "birth", status: "confirmed", t_begin_s: 0, t_end_s: 0, before_ids: [], after_ids: ["t1"], reason_codes: [] }],
    });
    expect(normEvents.items).toHaveLength(1);
  });
});
