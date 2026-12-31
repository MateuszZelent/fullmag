import { describe, expect, it } from "vitest";

import {
  buildWaveguideTransportDataset,
  selectWaveguideProtocolById,
  validateWaveguideTransportInputs,
} from "./waveguideTransportInstanceModel";

describe("waveguideTransportInstanceModel", () => {
  it("suppresses power T_ba/R_ba when scattering decomposition is ill-conditioned and gates unqualified GLS Hall angle", () => {
    const illConditioned = buildWaveguideTransportDataset({
      sourceLabel: "wg-track-1",
      datasetRevision: "rev-2",
      activeProtocol: "W3",
      protocols: [
        { protocolId: "W0", title: "Baseline", summary: "Open loop", meanVelocityMS: 12, stationaryValid: true },
        { protocolId: "W3", title: "Feedback W3", summary: "Edge steer", meanVelocityMS: 18, stationaryValid: true },
      ],
      timeS: [0, 1e-10],
      sCurvilinearM: [0, 1.8e-9],
      uTransverseM: [0, 2e-9],
      edgeClearanceM: [15e-9, 3e-9],
      tangentialSpeedMS: [18, 18],
      frequenciesHz: [5e9, 10e9],
      transmissionPowerT: [0.7, 0.6],
      reflectionPowerR: [0.25, 0.35],
      amplitudeRatioTransmitted: [0.83, 0.77],
      phaseShiftRad: [0.4, 0.9],
      fluxNormalized: true,
      decompositionConditionNumber: 2e5,
      kinematicAngleDeg: 14.5,
      glsHallAngleDeg: 14.2,
      glsHallAngleStdDeg: 0.4,
      glsQualified: false,
      glsGateSummary: "Transient window too short for GLS stationarity.",
    });

    expect(illConditioned.scatteringDiagnostics.conditionCheckPassed).toBe(false);
    expect(illConditioned.transmissionPowerT).toBeNull();
    expect(illConditioned.reflectionPowerR).toBeNull();
    expect(illConditioned.edgeCollisionRisk).toBe(true);
    expect(illConditioned.hallAngle.glsQualified).toBe(false);
    expect(illConditioned.hallAngle.glsHallAngleDeg).toBeNull();
    expect(illConditioned.hallAngle.kinematicAngleDeg).toBe(14.5);
    expect(selectWaveguideProtocolById(illConditioned.protocols, "W3")?.title).toBe("Feedback W3");
  });

  it("computes power balance residual when flux-normalized and well-conditioned", () => {
    const ok = buildWaveguideTransportDataset({
      sourceLabel: "wg-track-2",
      datasetRevision: "rev-3",
      activeProtocol: "W5",
      protocols: [
        { protocolId: "W5", title: "Closed Loop W5", summary: "Locked", meanVelocityMS: 22, stationaryValid: true },
      ],
      timeS: [0],
      sCurvilinearM: [0],
      uTransverseM: [0],
      edgeClearanceM: [25e-9],
      tangentialSpeedMS: [22],
      frequenciesHz: [8e9],
      transmissionPowerT: [0.72],
      reflectionPowerR: [0.26],
      amplitudeRatioTransmitted: [0.85],
      phaseShiftRad: [0.2],
      fluxNormalized: true,
      decompositionConditionNumber: 45,
      kinematicAngleDeg: 18.0,
      glsHallAngleDeg: 17.8,
      glsHallAngleStdDeg: 0.2,
      glsQualified: true,
      glsGateSummary: "Passed stationary GLS gate.",
    });

    expect(ok.scatteringDiagnostics.conditionCheckPassed).toBe(true);
    expect(ok.balanceResidual?.[0]).toBeCloseTo(0.02, 8);
    expect(ok.hallAngle.glsHallAngleDeg).toBe(17.8);
  });

  it("rejects bare fullmag.skyrmion.v1 report without waveguide spatial monitors", () => {
    const check = validateWaveguideTransportInputs([
      {
        inputId: "in-sky",
        sourceId: "src-1",
        origin: "skyrmion_v1_report",
        datasetRevision: "rev-1",
        hasSpatialFieldFrames: false,
      },
    ]);
    expect(check.allowed).toBe(false);
    expect(check.code).toBe("skyrmion_report_cannot_substitute_spatial_fields");
  });
});
