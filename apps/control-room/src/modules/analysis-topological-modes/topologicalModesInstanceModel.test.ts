import { describe, expect, it } from "vitest";

import type { ThreeMagnonBicoherenceResourceV2 } from "@/kernel/api/apiTypes";
import type { ClassifiedTopologicalMode } from "@/shared/domain/analysis/topologicalModes";

import {
  auditBicoherenceChannels,
  buildMultipletSummary,
  computeCircularDichroism,
  evaluateFloquetStability,
  selectTopologicalModeById,
  validateTopologicalModesInputs,
} from "./topologicalModesInstanceModel";

function makeMode(
  modeId: string,
  nR: number,
  m: number,
  frequencyHz: number,
  purity: number,
): ClassifiedTopologicalMode {
  return {
    modeId,
    frequencyHz,
    nR,
    m,
    mRaw: m,
    mLabPlus: m + 1,
    mLabMinus: m - 1,
    nZ: null,
    rotarySense: m < 0 ? "ccw" : m > 0 ? "cw" : "radial",
    purity,
    rotaryAsymmetry: m < 0 ? 1 : m > 0 ? -1 : 0,
    classificationConfidence: purity,
    classificationStatus: purity >= 0.7 ? "classified" : "hybrid_unclassified",
    coreLocalizationEta: 0.65,
    harmonics: [{ m, weight: purity, energy: 1 }],
    topHarmonics: [{ m, weight: purity, energy: 1 }],
    radialNodesM: [],
    dominantProfile: {
      m,
      radiiM: new Float64Array([0]),
      re: new Float64Array([1]),
      im: new Float64Array([0]),
      abs: new Float64Array([1]),
    },
    profilesByM: [],
    capturedEnergyFraction: 0.95,
    phasorConvention: "exp_plus_i_omega_t",
    rfCoupling: { etaX: 0.5, etaY: 0.5, etaZ: 0, etaPlus: 0.8, etaMinus: 0.2 },
  };
}

describe("topologicalModesInstanceModel", () => {
  it("isolates hybrid_unclassified modes (< 0.70 purity) and pairs gyroscopic doublets by stable modeId", () => {
    const modes = [
      makeMode("m-cw-1", 0, 1, 1.86e9, 0.92),
      makeMode("m-ccw-1", 0, -1, 1.38e9, 0.94),
      makeMode("m-hybrid", 0, 1, 4.2e9, 0.52),
    ];

    const summary = buildMultipletSummary(modes, 0.7);
    expect(summary.classifiedBranches).toHaveLength(1);
    expect(summary.classifiedBranches[0]?.modes.map((m) => m.modeId)).toEqual([
      "m-ccw-1",
      "m-cw-1",
    ]);
    expect(summary.hybridUnclassifiedModes.map((m) => m.modeId)).toEqual(["m-hybrid"]);
    expect(summary.doublets).toHaveLength(1);
    expect(summary.doublets[0]?.splittingHz).toBeCloseTo(0.48e9, 3);
    expect(selectTopologicalModeById(modes, "m-ccw-1")?.m).toBe(-1);
  });

  it("computes guarded circular dichroism, RF-drive 3MS audit, and Floquet stability", () => {
    const cd = computeCircularDichroism([0.8, 0], [0.2, 0]);
    expect(cd[0]).toBeCloseTo(0.6, 8);
    expect(cd[1]).toBeNull();

    const bicoherence: ThreeMagnonBicoherenceResourceV2 = {
      schema_version: "bicoherence_3ms.v1",
      f_axis_hz: [1e9, 2e9],
      bicoherence_sq: [0.85],
      segment_count: 32,
      significance_threshold_95: 0.2,
      detected_channels: [
        {
          f_pump_hz: 4e9,
          f_1_hz: 1.5e9,
          f_2_hz: 2.5e9,
          b2_peak: 0.85,
          m_pump: 0,
          m_1: -1,
          m_2: 1,
          selection_rule_residual_hz: 1e6,
          channel_kind: "spontaneous_3ms_candidate",
          confirmed_3ms: true,
          angular_momentum_conserved: true,
        },
        {
          f_pump_hz: 4e9,
          f_1_hz: 2e9,
          f_2_hz: 2e9,
          b2_peak: 0.91,
          m_pump: 0,
          m_1: 0,
          m_2: 0,
          selection_rule_residual_hz: 0,
          channel_kind: "driven_harmonic_artifact",
          confirmed_3ms: false,
          angular_momentum_conserved: true,
        },
      ],
      provenance: {
        requested_execution: "auto",
        resolved_execution: "cpu",
        discretization: "fdm",
        analysis_device: "cpu",
      },
    };
    const first = bicoherence.detected_channels[0]!;
    const rejected = bicoherence.detected_channels[1]!;
    const periodic = { ...first, angular_momentum_conserved: null };
    const inconsistent = { ...first, angular_momentum_conserved: false };
    const partial = { ...first, confirmed_3ms: false };
    const phase = { ...partial, channel_kind: "phase_coupled_candidate" };
    const unknown = { ...first, channel_kind: "unknown" };
    const audit = auditBicoherenceChannels({
      ...bicoherence, detected_channels: [first, rejected, phase, periodic, inconsistent, unknown, partial],
    });
    expect(audit.selectionRuleCandidates).toEqual([first, periodic]);
    expect(audit.phaseCoupledCandidates).toEqual([phase]);
    expect(audit.commonDriveRejectedChannels).toEqual([rejected]);
    expect(audit.unverifiedCandidates).toEqual([inconsistent, unknown, partial]);

    const floquet = evaluateFloquetStability([-1e7, 4.5e7], 1e7);
    expect(floquet.unstableModeDetected).toBe(true);
    expect(floquet.maxRealExponentPerS).toBe(4.5e7);
  });

  it("blocks bare fullmag.skyrmion.v1 report without spatial mode fields", () => {
    const check = validateTopologicalModesInputs([
      {
        inputId: "in-sky",
        sourceId: "src-fege",
        origin: "skyrmion_v1_report",
        datasetRevision: "rev-1",
        hasSpatialFieldFrames: false,
      },
    ]);
    expect(check.allowed).toBe(false);
    expect(check.code).toBe("skyrmion_report_cannot_substitute_spatial_fields");
  });
});
