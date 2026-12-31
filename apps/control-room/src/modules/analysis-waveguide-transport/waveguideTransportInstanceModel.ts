import {
  validateTextureModuleInputs,
  type TextureInputDescriptor,
  type TextureInputValidationResult,
} from "@/shared/domain/analysis/magneticTextureInstances";

export type WaveguideProtocolId = "W0" | "W1" | "W2" | "W3" | "W4" | "W5";

export interface WaveguideProtocolStageRecord {
  readonly protocolId: WaveguideProtocolId;
  readonly title: string;
  readonly summary: string;
  readonly meanVelocityMS: number | null;
  readonly stationaryValid: boolean;
}

export interface WaveguideHallAngleQualification {
  readonly schemaVersion: "skyrmion_hall_angle.v1";
  readonly kinematicAngleDeg: number | null;
  readonly glsHallAngleDeg: number | null;
  readonly glsHallAngleStdDeg: number | null;
  readonly glsQualified: boolean;
  readonly glsGateSummary: string;
}

export interface WaveguideScatteringDiagnostics {
  readonly fluxNormalized: boolean;
  readonly decompositionConditionNumber: number | null;
  readonly maxConditionNumber: number;
  readonly conditionCheckPassed: boolean;
  readonly energyBalanceResidualMax: number | null;
  readonly warnings: readonly string[];
}

export interface WaveguideTransportDataset {
  readonly sourceLabel: string;
  readonly datasetRevision: string;
  readonly activeProtocol: WaveguideProtocolId;
  readonly protocols: readonly WaveguideProtocolStageRecord[];
  readonly timeS: readonly number[];
  readonly sCurvilinearM: readonly number[];
  readonly uTransverseM: readonly number[];
  readonly edgeClearanceM: readonly number[];
  readonly minEdgeClearanceM: number | null;
  readonly edgeCollisionRisk: boolean;
  readonly tangentialSpeedMS: readonly number[];
  readonly frequenciesHz: readonly number[];
  /** Null when energy-flux normalization is unavailable or ill-conditioned. */
  readonly transmissionPowerT: readonly number[] | null;
  readonly reflectionPowerR: readonly number[] | null;
  readonly balanceResidual: readonly number[] | null;
  readonly amplitudeRatioTransmitted: readonly number[];
  readonly phaseShiftRad: readonly number[];
  readonly hallAngle: WaveguideHallAngleQualification;
  readonly scatteringDiagnostics: WaveguideScatteringDiagnostics;
}

const DEFAULT_MAX_SCATTERING_CONDITION_NUMBER = 1e4;
const DEFAULT_MIN_CLEARANCE_WARNING_M = 5e-9;

export function validateWaveguideTransportInputs(
  inputs: readonly TextureInputDescriptor[],
): TextureInputValidationResult {
  return validateTextureModuleInputs("analysis.waveguide-transport", inputs);
}

/**
 * Evaluates waveguide transport, curvilinear (s, u) edge clearance, qualified GLS
 * skyrmion Hall angle (`skyrmion_hall_angle.v1`), multi-plane T_ba/R_ba condition
 * checking, and feedback protocol W0-W5 (physics note 1083, Spec 35 §2.1).
 */
export function buildWaveguideTransportDataset(params: {
  readonly sourceLabel: string;
  readonly datasetRevision: string;
  readonly activeProtocol: WaveguideProtocolId;
  readonly protocols: readonly WaveguideProtocolStageRecord[];
  readonly timeS: readonly number[];
  readonly sCurvilinearM: readonly number[];
  readonly uTransverseM: readonly number[];
  readonly edgeClearanceM: readonly number[];
  readonly tangentialSpeedMS: readonly number[];
  readonly frequenciesHz: readonly number[];
  readonly transmissionPowerT: readonly number[] | null;
  readonly reflectionPowerR: readonly number[] | null;
  readonly amplitudeRatioTransmitted: readonly number[];
  readonly phaseShiftRad: readonly number[];
  readonly fluxNormalized: boolean;
  readonly decompositionConditionNumber?: number | null;
  readonly maxConditionNumber?: number;
  readonly minClearanceWarningM?: number;
  readonly kinematicAngleDeg: number | null;
  readonly glsHallAngleDeg: number | null;
  readonly glsHallAngleStdDeg: number | null;
  readonly glsQualified: boolean;
  readonly glsGateSummary: string;
}): WaveguideTransportDataset {
  const maxCond = params.maxConditionNumber ?? DEFAULT_MAX_SCATTERING_CONDITION_NUMBER;
  const minClearWarn = params.minClearanceWarningM ?? DEFAULT_MIN_CLEARANCE_WARNING_M;

  let minClearance: number | null = null;
  for (const val of params.edgeClearanceM) {
    if (Number.isFinite(val) && (minClearance === null || val < minClearance)) {
      minClearance = val;
    }
  }
  const edgeCollisionRisk = minClearance !== null && minClearance <= minClearWarn;

  const cond = params.decompositionConditionNumber ?? null;
  const conditionCheckPassed =
    cond === null || (Number.isFinite(cond) && cond > 0 && cond <= maxCond);

  const warnings: string[] = [];
  if (!conditionCheckPassed) {
    warnings.push(
      `Multi-plane scattering decomposition ill-conditioned (kappa = ${String(cond)} > ${maxCond}); power T_ba/R_ba suppressed.`,
    );
  }
  if (!params.fluxNormalized) {
    warnings.push("Energy-flux normalization unavailable; amplitude-ratio transmission only.");
  }
  if (edgeCollisionRisk) {
    warnings.push(`Edge clearance fell to ${minClearance} m (<= ${minClearWarn} m threshold).`);
  }

  const allowPower = params.fluxNormalized && conditionCheckPassed;
  const transmissionPowerT = allowPower ? params.transmissionPowerT : null;
  const reflectionPowerR = allowPower ? params.reflectionPowerR : null;

  let balanceResidual: number[] | null = null;
  let energyBalanceResidualMax: number | null = null;
  if (
    transmissionPowerT !== null &&
    reflectionPowerR !== null &&
    transmissionPowerT.length === reflectionPowerR.length
  ) {
    balanceResidual = [];
    for (let i = 0; i < transmissionPowerT.length; i += 1) {
      const residual = 1 - ((transmissionPowerT[i] ?? 0) + (reflectionPowerR[i] ?? 0));
      balanceResidual.push(residual);
      const absRes = Math.abs(residual);
      if (energyBalanceResidualMax === null || absRes > energyBalanceResidualMax) {
        energyBalanceResidualMax = absRes;
      }
    }
  }

  return {
    sourceLabel: params.sourceLabel,
    datasetRevision: params.datasetRevision,
    activeProtocol: params.activeProtocol,
    protocols: params.protocols,
    timeS: params.timeS,
    sCurvilinearM: params.sCurvilinearM,
    uTransverseM: params.uTransverseM,
    edgeClearanceM: params.edgeClearanceM,
    minEdgeClearanceM: minClearance,
    edgeCollisionRisk,
    tangentialSpeedMS: params.tangentialSpeedMS,
    frequenciesHz: params.frequenciesHz,
    transmissionPowerT,
    reflectionPowerR,
    balanceResidual,
    amplitudeRatioTransmitted: params.amplitudeRatioTransmitted,
    phaseShiftRad: params.phaseShiftRad,
    hallAngle: {
      schemaVersion: "skyrmion_hall_angle.v1",
      kinematicAngleDeg: params.kinematicAngleDeg,
      glsHallAngleDeg: params.glsQualified ? params.glsHallAngleDeg : null,
      glsHallAngleStdDeg: params.glsQualified ? params.glsHallAngleStdDeg : null,
      glsQualified: params.glsQualified,
      glsGateSummary: params.glsGateSummary,
    },
    scatteringDiagnostics: {
      fluxNormalized: params.fluxNormalized,
      decompositionConditionNumber: cond,
      maxConditionNumber: maxCond,
      conditionCheckPassed,
      energyBalanceResidualMax,
      warnings,
    },
  };
}

export function selectWaveguideProtocolById(
  protocols: readonly WaveguideProtocolStageRecord[],
  protocolId: WaveguideProtocolId,
): WaveguideProtocolStageRecord | null {
  return protocols.find((protocol) => protocol.protocolId === protocolId) ?? null;
}
