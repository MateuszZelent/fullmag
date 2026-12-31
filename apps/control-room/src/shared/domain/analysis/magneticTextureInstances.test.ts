import { describe, expect, it } from "vitest";

import type {
  TextureExecutionProvenanceV2,
  ThieleTrajectoryFitResourceV2,
} from "@/kernel/api/apiTypes";

import {
  ALL_TEXTURE_REPORT_SECTIONS,
  applyTextureRevisionEvent,
  assessThieleFitIdentifiability,
  buildTextureReportProvenanceManifest,
  createTextureLiveSubscriptionState,
  markTextureSubscriptionDetached,
  validateTextureModuleInputs,
  validateTextureReportManifest,
  type TextureInputDescriptor,
} from "./magneticTextureInstances";

const BASE_PROVENANCE: TextureExecutionProvenanceV2 = {
  requested_execution: "auto",
  resolved_execution: "cpu",
  discretization: "fdm",
  analysis_device: "cpu",
};

function makeThieleFit(
  overrides: Partial<ThieleTrajectoryFitResourceV2> = {},
): ThieleTrajectoryFitResourceV2 {
  return {
    schema_version: "thiele_fit.v1",
    gyromagnetic_z: -1.2e-14,
    mass_kg: 1.4e-23,
    dissipation_tensor_2x2: [
      [1.1e-15, 0],
      [0, 1.1e-15],
    ],
    spring_tensor_2x2: [
      [2.0e-3, 0],
      [0, 2.0e-3],
    ],
    skyrmion_hall_angle_rad: 0.41,
    hall_angle_qualified: true,
    hall_angle_gate_reason: null,
    std_errors: { gyromagnetic_z: 1e-16 },
    r_squared: 0.994,
    residual_rms_n: 3e-16,
    fit_regime: "massive_gyrotropic",
    condition_number: 420,
    provenance: BASE_PROVENANCE,
    ...overrides,
  };
}

describe("magneticTextureInstances shared Stage 3 domain", () => {
  it("blocks fullmag.skyrmion.v1 report from substituting for spatial-field modules", () => {
    const skyrmionOnly: TextureInputDescriptor[] = [
      {
        inputId: "in-1",
        sourceId: "src-fege",
        origin: "skyrmion_v1_report",
        datasetRevision: "rev-1",
        hasSpatialFieldFrames: false,
      },
    ];

    expect(validateTextureModuleInputs("analysis.core-tracking", skyrmionOnly).allowed).toBe(true);
    expect(validateTextureModuleInputs("analysis.topological-charge", skyrmionOnly).allowed).toBe(
      true,
    );

    const lattice = validateTextureModuleInputs("analysis.texture-lattice", skyrmionOnly);
    expect(lattice.allowed).toBe(false);
    expect(lattice.code).toBe("skyrmion_report_cannot_substitute_spatial_fields");

    const waveguide = validateTextureModuleInputs("analysis.waveguide-transport", skyrmionOnly);
    expect(waveguide.allowed).toBe(false);
    expect(waveguide.code).toBe("skyrmion_report_cannot_substitute_spatial_fields");

    const modes = validateTextureModuleInputs("analysis.topological-modes", skyrmionOnly);
    expect(modes.allowed).toBe(false);
    expect(modes.code).toBe("skyrmion_report_cannot_substitute_spatial_fields");
  });

  it("rejects synthetic preview datasets for quantitative texture analysis", () => {
    const syntheticInput: TextureInputDescriptor[] = [
      {
        inputId: "in-syn",
        sourceId: "src-1",
        origin: "spatial_trajectory_fields",
        datasetRevision: "rev-1",
        hasSpatialFieldFrames: true,
        isSynthetic: true,
      },
    ];
    const result = validateTextureModuleInputs("analysis.core-tracking", syntheticInput);
    expect(result.allowed).toBe(false);
    expect(result.code).toBe("synthetic_input_blocked");
  });

  it("assesses Thiele identifiability across calibrated, uncalibrated, ill-conditioned, and jittered cases", () => {
    expect(assessThieleFitIdentifiability({ fit: makeThieleFit() }).status).toBe("calibrated_full");

    expect(
      assessThieleFitIdentifiability({
        fit: makeThieleFit({
          gyromagnetic_z: null,
          fit_regime: "ratio_only_uncalibrated",
        }),
        calibratedForceScaleN: null,
      }).status,
    ).toBe("ratio_only_uncalibrated");

    expect(
      assessThieleFitIdentifiability({
        fit: makeThieleFit({ condition_number: 5e7 }),
      }).status,
    ).toBe("ill_conditioned");

    expect(
      assessThieleFitIdentifiability({
        fit: makeThieleFit(),
        timeStepRelativeJitter: 1e-4,
      }).status,
    ).toBe("blocked");

    expect(
      assessThieleFitIdentifiability({
        fit: makeThieleFit(),
        assumedTimeAxis: true,
      }).status,
    ).toBe("blocked");
  });

  it("handles revision-driven WebSocket subscription events monotonically without polling", () => {
    let sub = createTextureLiveSubscriptionState("mon-skyrmion-1", "sub-42");
    sub = applyTextureRevisionEvent(sub, {
      monitorId: "mon-skyrmion-1",
      revision: 5,
      frameId: "frame-5",
      lagFrames: 1,
      droppedFrames: 0,
      gapCount: 0,
    });
    expect(sub.lastRevision).toBe(5);
    expect(sub.lastFrameId).toBe("frame-5");

    // Stale event is ignored
    const afterStale = applyTextureRevisionEvent(sub, {
      monitorId: "mon-skyrmion-1",
      revision: 3,
      frameId: "frame-3",
    });
    expect(afterStale.lastRevision).toBe(5);
    expect(afterStale.lastFrameId).toBe("frame-5");

    const detached = markTextureSubscriptionDetached(sub);
    expect(detached.connected).toBe(false);
    expect(detached.subscriptionId).toBeNull();
  });

  it("builds and validates report manifests binding every number, plot, and Python script to exact revisions", () => {
    const manifest = buildTextureReportProvenanceManifest({
      title: "FeGe Skyrmion Dynamics Report",
      outputFilename: "fege_skyrmion_report.pptx",
      theme: "publication_light",
      includeSections: ALL_TEXTURE_REPORT_SECTIONS.map((s) => s.id),
      inputBindings: [
        {
          instanceId: "inst-core-1",
          moduleId: "analysis.core-tracking",
          sourceId: "run-fege-1",
          runId: "run-fege-1",
          stageId: "stage-relax",
          outputId: "tracks",
          datasetRevision: "rev-12",
          sourceSha256: "abc123",
          label: "Core Tracking",
        },
      ],
      metrics: [
        {
          metricId: "q-mean",
          label: "Topological Charge Q",
          value: -0.996,
          unit: "1",
          sourceInstanceId: "inst-core-1",
          datasetRevision: "rev-12",
          qualification: "verified",
        },
      ],
      plots: [
        {
          plotId: "plot-orbit",
          sectionId: "nonlinear_lattice_waveguide",
          label: "Core Orbit",
          provenanceKind: "data_render",
          sourceInstanceId: "inst-core-1",
          outputRevision: "rev-12",
        },
        {
          plotId: "plot-ui",
          sectionId: "mode_deep_dive_cards",
          label: "Viewport Snapshot",
          provenanceKind: "ui_capture",
          sourceInstanceId: "inst-core-1",
          outputRevision: "rev-12",
          sha256: "deadbeef",
        },
      ],
      solverExecution: {
        requested: "auto",
        resolved: "fdm_gpu",
        discretization: "fdm",
        precision: "fp64",
      },
      analysisExecution: BASE_PROVENANCE,
    });

    expect(manifest.plots[0]?.captionPrefix).toBe("render z zapisanych danych");
    expect(manifest.plots[1]?.captionPrefix).toBe("zrzut widoku UI");
    expect(manifest.pythonScript).toContain("rev-12");
    expect(manifest.pythonScript).toContain('"requested":"auto"');

    const validation = validateTextureReportManifest(manifest);
    expect(validation.valid).toBe(true);
    expect(validation.errors).toEqual([]);

    // Reject path traversal & revision mismatch & missing UI capture sha256
    const broken = validateTextureReportManifest({
      ...manifest,
      outputFilename: "../escape.pptx",
      metrics: [
        {
          ...manifest.metrics[0]!,
          datasetRevision: "rev-stale",
        },
      ],
      plots: [
        {
          ...manifest.plots[1]!,
          sha256: "",
        },
      ],
    });
    expect(broken.valid).toBe(false);
    expect(broken.errors.length).toBeGreaterThanOrEqual(3);
  });
});
