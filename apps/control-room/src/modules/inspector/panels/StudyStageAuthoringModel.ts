import { preservedStageMechanicsMetadata, stageMechanicsValues } from "./stageMechanics";
import type {
  AuthoringTransactionRequest,
  JsonObject,
  JsonValue,
  RegionalFieldDriveResource,
} from "@/kernel/api/apiTypes";
import {
  resolveActiveLaneOperation,
  type ActiveLaneCapabilitySnapshot,
  type ActiveLaneOperationId,
} from "@/kernel/resources/useActiveLaneCapabilities";
import {
  parseQuantityInput,
  type QuantityDimension,
} from "@/kernel/authoring/object-edit/quantityInput";
import {
  DEFAULT_HYSTERESIS_TORQUE_APM,
  DEFAULT_RELAX_TORQUE_APM,
} from "@/shared/domain/physics/torqueUnits";
import {
  normalizeWireDisplayUnit,
} from "@/shared/domain/study/sweepLoopModel";
export {
  buildAddStudyPipelineSweepMergePatch,
  buildRemoveStudyPipelineNodeMergePatch,
  hasStudyPipelineNode,
  type AddStudyPipelineSweepPatchResult,
  type StudyPipelineMergePatchTransaction,
} from "@/shared/domain/study/sweepLoopPipelinePatch";
import {
  readStudyStageSource,
  type StudyPipelineAdaptiveBisectionPolicy,
  type StudyPipelineModalFieldRetentionPolicy,
  type StudyPipelineSweepAxisSnapshot,
  type StudyPipelineSweepCombinator,
  type StudyPipelineSweepComputeRouting,
  type StudyPipelineSweepInvalidationScope,
  type StudyPipelineSweepStatePolicy,
} from "@/shared/domain/study/studyStageSource";
import { validateFieldDriveDraft } from "@/shared/domain/physics/fieldDrive";
import {
  DEFAULT_HYSTERESIS_BRANCH_MODE,
  DEFAULT_HYSTERESIS_FIELD_MAX_MT,
  DEFAULT_HYSTERESIS_FIELD_MIN_MT,
  DEFAULT_HYSTERESIS_FIELD_STEP_MT,
  DEFAULT_HYSTERESIS_INITIAL_PROTOCOL,
  DEFAULT_HYSTERESIS_MEASUREMENT_AXIS,
  DEFAULT_HYSTERESIS_ORIENTATION_PRESET,
  DEFAULT_HYSTERESIS_SETTLE_STEP,
  DEFAULT_HYSTERESIS_STORAGE,
} from "@/shared/domain/study/hysteresisDefaults";
import {
  DEFAULT_STAGE_AUTOSAVE_DRAFT,
  stageAutosaveDraftFromValue,
  stageAutosaveDraftToValue,
  validateStageAutosaveDraft,
  type StageAutosaveDraft,
} from "./StageAutosaveDraft";

type JsonRecord = Record<string, unknown>;

/**
 * Parses one authored numeric draft value. Dimensionless values keep the
 * historic `Number()` semantics; time and frequency fields additionally accept
 * an explicit unit suffix ("2 ps", "10GHz") and are converted to SI.
 */
function draftNumber(value: string, dimension: QuantityDimension = "dimensionless"): number {
  const trimmed = value.trim();
  if (dimension === "dimensionless") return trimmed ? Number(trimmed) : Number.NaN;
  const parsed = parseQuantityInput(trimmed, dimension);
  return parsed.parseStatus === "valid" && parsed.parsedSI !== null
    ? parsed.parsedSI
    : Number.NaN;
}

function finiteKRequestFromDraft(draft: StudyFftResponseStageDraft): JsonObject {
  const text = draft.probeCount ?? "128";
  const count = Number(text);
  if (!text.trim() || !Number.isInteger(count) || count < 4 || count > 2048) {
    throw new Error("Finite-k probe count must be an integer in 4..2048.");
  }
  const request: JsonObject = {
    schema_version: "spin_wave_response.request.v1",
    analysis: "finite_k",
    response_component: draft.responseComponent,
    probe_count: count,
  };
  for (const [key, value] of [
    ["analysis_x_min_m", draft.analysisXMinM],
    ["analysis_x_max_m", draft.analysisXMaxM],
  ] as const) {
    if (value?.trim()) {
      const bound = Number(value);
      if (!Number.isFinite(bound)) throw new Error("Finite-k bounds must be finite metres.");
      request[key] = bound;
    }
  }
  if (typeof request.analysis_x_min_m === "number" && typeof request.analysis_x_max_m === "number" && request.analysis_x_max_m <= request.analysis_x_min_m) {
    throw new Error("Finite-k upper x bound must exceed the lower bound.");
  }
  return request;
}

const SUPPORTED_FIELD_SEGMENT_ENDPOINT_POLICIES = new Set([
  "include_stop",
  "skip_start",
  "include_both",
]);
const SUPPORTED_SETTLE_STEP_KINDS = new Set([
  "relax",
  "minimize",
  "dynamics_settle",
]);
const SUPPORTED_SETTLE_METHODS_BY_KIND: Record<string, Set<string>> = {
  dynamics_settle: new Set(["heun_dynamics_settle"]),
  minimize: new Set([
    "projected_gradient_bb",
    "nonlinear_cg",
    "tangent_plane_implicit",
  ]),
  relax: new Set([
    "llg_overdamped",
    "projected_gradient_bb",
    "nonlinear_cg",
    "tangent_plane_implicit",
  ]),
};
const SUPPORTED_SETTLE_NON_CONVERGENCE_POLICIES = new Set([
  "continue_with_warning",
  "stop_stage",
  "run_next_algorithm",
  "retry_with_smaller_dt",
]);
const SUPPORTED_HYSTERESIS_STORAGE_MAGNETIZATION = new Set([
  "none",
  "selected",
  "every_n",
  "every_step",
  "key_events",
]);
const SUPPORTED_HYSTERESIS_ORIENTATION_PRESETS = new Set([
  "oop_positive",
  "oop_negative",
  "in_plane_x",
  "in_plane_y",
]);
const SUPPORTED_HYSTERESIS_MEASUREMENT_AXES = new Set([
  "field_axis",
  "sample_normal",
  "easy_axis",
  "custom",
]);
const SUPPORTED_SPECTRAL_NORMALIZATIONS = [
  "unit_l2",
  "unit_max_amplitude",
] as const;
const SUPPORTED_SPECTRAL_DAMPING_POLICIES = ["ignore", "include"] as const;
const SUPPORTED_SPECTRAL_EQUILIBRIUM_SOURCES = [
  "provided",
  "relax",
  "artifact",
] as const;
const SUPPORTED_EIGEN_CALCULATION_MODES = [
  "fmr_modal",
  "free_modes",
  "dispersion_modal",
] as const;
const SUPPORTED_RESPONSE_CALCULATION_MODES = [
  "fmr_response",
  "response_map",
] as const;
const SUPPORTED_FREQUENCY_MAGNETOSTATIC_BCS = [
  "open",
  "periodic_airbox_k0",
  "floquet_airbox",
] as const;
export const FREQUENCY_PRECONDITIONERS = [
  { value: "auto", label: "Auto" },
  { value: "bernstein_two_level", label: "Bernstein P2/P1 (FEM CPU)" },
  { value: "bernstein_poisson", label: "Bernstein P2/P1 + Poisson (FEM CPU)" },
  { value: "bernstein_poisson_ras", label: "Bernstein + Poisson RAS (FEM CPU, oneMKL)" },
  { value: "bernstein_poisson_fp32", label: "Bernstein + Poisson FP32 factorization (FEM CPU, oneMKL)" },
  { value: "block_jacobi", label: "Block Jacobi" },
  { value: "graph_demag_coarse", label: "Graph demag coarse grid" },
  { value: "demag_coarse", label: "Demag coarse grid" },
  { value: "none", label: "None" },
] as const;

export function usesCoupledPoissonWorkspace(choice?: string): boolean {
  return choice === "bernstein_poisson" || choice === "bernstein_poisson_ras" || choice === "bernstein_poisson_fp32";
}

export function frequencyWorkspaceError(choice?: string, value?: string, method?: string): string | null {
  const raw = value?.trim();
  if (!raw) return null;
  const direct = method === "lagrange_direct_fp32" && !choice;
  if (!direct && !usesCoupledPoissonWorkspace(choice)) {
    return "A workspace limit requires a coupled Bernstein + Poisson preconditioner.";
  }
  if (!/^\d+$/.test(raw) || Number(raw) < 1 || Number(raw) > 68_719_476_736) {
    return "Enter the workspace limit as an integer from 1 to 68719476736 bytes (64 GiB).";
  }
  return null;
}

const SUPPORTED_FREQUENCY_SOLVER_METHODS = [
  "auto",
  "lagrange_direct_fp32",
  "dense_reference",
  "cpu_sparse_direct",
  "gpu_sparse_direct",
  "full_coupled_field_split",
  "schur_reduced",
  "modal_reduced",
  "gpu_operator_host_krylov",
  "gpu_device_krylov",
] as const;
const SPECTRAL_NORMALIZATION_ALIASES: Record<string, string> = {
  max_component: "unit_max_amplitude",
};
const SPECTRAL_DAMPING_POLICY_ALIASES: Record<string, string> = {
  full: "include",
  linearized: "include",
};
const SPECTRAL_EQUILIBRIUM_SOURCE_ALIASES: Record<string, string> = {
  current_state: "provided",
};
const MAX_HYSTERESIS_AUTHORING_FIELD_POINTS = 10_000;

export type StudyStageDraftKind =
  | "add_field_drive"
  | "antenna_field_solve"
  | "autosave"
  | "change_device"
  | "eigenmodes"
  | "fft_response"
  | "frequency_response"
  | "hysteresis"
  | "mask_field_drive"
  | "relax"
  | "run"
  | "save_state"
  | "table_autosave"
  | "unsupported";

export interface StudyAutosaveStageDraft {
  clearAll: boolean;
  enabled: boolean;
  everySeconds: string;
  outputKind: "field" | "scalar";
  quantity: string;
  samplingMode: "explicit" | "auto_sinc_cutoff";
  rawOutput?: JsonObject;
  readOnly?: boolean;
}

export interface StudyFftResponseStageDraft {
  analysis?: "gamma" | "finite_k" | "unsupported";
  probeCount?: string;
  analysisXMinM?: string;
  analysisXMaxM?: string;
  detrend: "none" | "mean" | "linear";
  enabled: boolean;
  responseComponent: "mx" | "my" | "mz";
  susceptibilityFloorFraction: string;
  "window": "hann";
  rawRequest?: JsonObject;
  readOnly?: boolean;
}

export interface StudyTableAutosaveStageDraft {
  enabled: boolean;
  readOnly: boolean;
  samplePeriodS: string;
  samplingMode: "explicit" | "auto_sinc_cutoff";
  tableQuantities: string;
  raw?: JsonObject;
}

export interface StudyStageDraft {
  algorithm: string;
  artifactName: string;
  autosave: StudyAutosaveStageDraft;
  biasFieldContinuationSeed: string;
  biasFieldEquilibriumPolicy: string;
  biasFieldSamplesApm: string;
  bc: string;
  calculationMode: string;
  count: string;
  dampingPolicy: string;
  dataset: string;
  demagInterval: string;
  deviceTarget: string;
  dt: string;
  dtMax: string;
  dtMin: string;
  energyTolerance: string;
  equilibriumArtifact: string;
  equilibriumSource: string;
  excitationField: string;
  excitationPhaseRad: string;
  fieldEvery: string;
  fieldMaxMt: string;
  fieldMinMt: string;
  fieldStepMt: string;
  fieldSteps: string;
  fieldDrive: RegionalFieldDriveResource;
  fftResponse: StudyFftResponseStageDraft;
  format: string;
  frequenciesHz: string;
  includeDemag: boolean;
  kind: StudyStageDraftKind;
  kPath: string;
  kSampling: string;
  kVector: string;
  legacyRunFixedTimestep: string;
  magnetostaticBc: string;
  maxError: string;
  atol: string;
  rtol: string;
  safety: string;
  growthLimit: string;
  shrinkLimit: string;
  maxSpinRotation: string;
  normTolerance: string;
  toleranceMode: "advanced" | "max_error";
  maxPhysicalTime: string;
  maxPseudotime: string;
  maxRelaxationTime: string;
  maxSteps: string;
  normalization: string;
  observable: string;
  operator: string;
  bdmmHarmonics?: string;
  bdmmThicknessModes?: string;
  relaxAlpha: string;
  solver: string;
  solverMethod: string;
  solverPreconditioner?: string;
  solverPreconditionerWorkspaceBytes?: string;
  stageId: string;
  stageAutosave: StageAutosaveDraft;
  startField: string;
  stopField: string;
  target: string;
  targetFrequency: string;
  tableAutosave: StudyTableAutosaveStageDraft;
  timestepConflict: boolean;
  timestepMode: "adaptive" | "auto" | "fixed";
  frequencyMin: string;
  frequencyMax: string;
  torqueTolerance: string;
  untilSeconds: string;
  // Hysteresis expansion fields
  protocolKind: string;
  rawStage?: JsonObject;
  preservedMechanics?: JsonObject;
  preservedFrequencyFields?: JsonObject;
  stageMagnetizationAssignments?: JsonValue;
  scriptMagnetizationAssignments?: JsonValue;
  stageEnabled?: boolean;
  pipelineNodeId?: string;
  pipelineEnabled?: boolean;
  pipelineNodeEnabled?: boolean;
  pipelineAncestorsEnabled?: boolean;
  pipelineGroupIds?: readonly string[];
  initialStatePolicy: string;
  initialStateRef: string;
  orientationMode: string;
  thetaDeg: string;
  phiDeg: string;
  customDirection: string;
  biasFieldMt?: string;
  measurementAxis: string;
  measurementAxisCustomVector: string;
  fieldScheduleMode: string;
  fieldSegments: string;
  autoFieldMode?: string;
  autoFieldMarginFactor?: string;
  autoFieldTargetPoints?: string;
  autoFieldAdaptiveRefinement?: boolean;
  autoFieldAdaptiveMinStepRatio?: string;
  autoFieldMaxProbeMt?: string;
  autoFieldAngularPolicy?: string;
  denseWindows: string;
  saturationMode: string;
  maxProbeField: string;
  saturationThresholds: string;
  settlePipelineMode: string;
  settleSteps: string;
  settleBranches: string;
  minorLoops: string;
  storagePolicy: string;
  storageEstimateAcknowledged: boolean;
  supervisorMode?: "off" | "conservative" | "auto" | "pbc_realistic" | "custom";
  supervisorAdaptiveShrink?: boolean;
  supervisorAdaptiveGrow?: boolean;
  supervisorMinStepMt?: string;
  supervisorMaxStepMt?: string;
  supervisorMaxDm?: string;
  supervisorRollbackDepth?: string;
  supervisorSolverEscalation?: "off" | "advise" | "auto";
  supervisorPerturbationPolicy?: "off" | "advise" | "auto";
  supervisorThermalKickPolicy?: "off" | "advise" | "auto";
  supervisorThermalKickTempK?: string;
  supervisorThermalKickDurationPs?: string;
  supervisorGrainsPolicy?: "off" | "advise" | "preflight_auto" | "restart_auto";
  supervisorNucleationSpotPolicy?: "off" | "advise" | "preflight_auto" | "restart_auto";
  supervisorPreservedRaw?: JsonObject;
}

export interface StudyStageDraftValidation {
  message: string;
  severity: "error" | "warning";
}

/** Revisioned runtime prerequisites for the production K0 periodic-airbox lane. */
export interface K0ModalExecutionReadiness {
  acceptedEquilibriumReady?: boolean;
  periodicCertificateReady?: boolean;
  sharedDomainMeshReady?: boolean;
  strictGpuReady?: boolean;
}

const DEFAULT_FIELD_DRIVE: RegionalFieldDriveResource = {
  activation: { kind: "all_time_evolution" },
  amplitude_B_T: 1e-3,
  direction: [0, 1, 0],
  enabled: true,
  id: "k0-sinc-antenna",
  kind: "regional",
  name: "Uniform transverse k0 sinc antenna",
  spatial_profile: { kind: "uniform" },
  target: { kind: "global" },
  time_origin: "stage_local",
  waveform: {
    amplitude: 1,
    cutoff_hz: 40e9,
    kind: "sinc_pulse",
    t0: 50e-12,
  },
};

const DEFAULT_AUTOSAVE: StudyAutosaveStageDraft = {
  clearAll: false,
  enabled: true,
  everySeconds: "2e-12",
  outputKind: "field",
  quantity: "m",
  samplingMode: "explicit",
};

const DEFAULT_FFT_RESPONSE: StudyFftResponseStageDraft = {
  analysis: "gamma",
  probeCount: "128",
  analysisXMinM: "",
  analysisXMaxM: "",
  detrend: "linear",
  enabled: true,
  responseComponent: "my",
  susceptibilityFloorFraction: "1e-6",
  window: "hann",
};

const DEFAULT_TABLE_AUTOSAVE: StudyTableAutosaveStageDraft = {
  enabled: true,
  readOnly: false,
  samplePeriodS: "5e-13",
  samplingMode: "explicit",
  tableQuantities: "t, step, mx, my, mz, e_drive",
};

export function relaxationAlgorithmAvailability(
  algorithm: string,
  execution: {
    algorithmsAvailable?: readonly string[];
    backend: string;
    demagEnabled?: boolean;
    device: string;
    mode: string;
    sharedDomainMeshReady?: boolean;
    periodicCertificateReady?: boolean;
    acceptedEquilibriumReady?: boolean;
    strictGpuReady?: boolean;
  },
): { reason: string | null; supported: boolean } {
  if (
    execution.algorithmsAvailable !== undefined &&
    !execution.algorithmsAvailable.includes(algorithm)
  ) {
    return {
      reason: `${algorithm} is not advertised by the active session capabilities.`,
      supported: false,
    };
  }
  if (
    algorithm === "tangent_plane_implicit" &&
    !(
      execution.mode === "extended" &&
      execution.backend === "fem" &&
      execution.device === "cpu"
    )
  ) {
    return {
      reason:
        "Tangent-plane implicit is development-only and requires FEM CPU in extended mode.",
      supported: false,
    };
  }
  return { reason: null, supported: true };
}

const DEFAULT_RELAX_STAGE_DRAFT: StudyStageDraft = {
  algorithm: "llg_overdamped",
  artifactName: "state_snapshot",
  autosave: DEFAULT_AUTOSAVE,
  biasFieldContinuationSeed: "initial_state",
  biasFieldEquilibriumPolicy: "relax_each",
  biasFieldSamplesApm: "",
  bc: "free",
  calculationMode: "",
  count: "10",
  dampingPolicy: "ignore",
  dataset: "",
  demagInterval: "",
  deviceTarget: "cpu",
  dt: "auto",
  dtMax: "",
  dtMin: "",
  energyTolerance: "",
  equilibriumArtifact: "",
  equilibriumSource: "relax",
  excitationField: "0, 0, 1",
  excitationPhaseRad: "0",
  fieldEvery: "",
  fieldMaxMt: "",
  fieldMinMt: "",
  fieldStepMt: "",
  fieldSteps: "",
  fieldDrive: DEFAULT_FIELD_DRIVE,
  fftResponse: DEFAULT_FFT_RESPONSE,
  format: "",
  frequenciesHz: "1e9",
  includeDemag: true,
  kind: "relax",
  kPath: "",
  kSampling: "",
  kVector: "",
  legacyRunFixedTimestep: "",
  magnetostaticBc: "open",
  maxError: "",
  atol: "",
  rtol: "",
  safety: "0.9",
  growthLimit: "2",
  shrinkLimit: "0.2",
  maxSpinRotation: "",
  normTolerance: "",
  toleranceMode: "max_error",
  maxPhysicalTime: "",
  maxPseudotime: "",
  maxRelaxationTime: "",
  maxSteps: "50000",
  normalization: "unit_l2",
  observable: "susceptibility_tensor",
  operator: "linearized_llg",
  relaxAlpha: "1",
  solver: "rk23",
  solverMethod: "auto",
  stageId: "",
  stageAutosave: DEFAULT_STAGE_AUTOSAVE_DRAFT,
  startField: "0, 0, -0.1",
  stopField: "0, 0, 0.1",
  target: "lowest",
  targetFrequency: "",
  tableAutosave: DEFAULT_TABLE_AUTOSAVE,
  timestepConflict: false,
  timestepMode: "auto",
  frequencyMin: "",
  frequencyMax: "",
  torqueTolerance: String(DEFAULT_RELAX_TORQUE_APM),
  untilSeconds: "",
  protocolKind: "",
  initialStatePolicy: "",
  initialStateRef: "",
  orientationMode: "",
  thetaDeg: "",
  phiDeg: "",
  customDirection: "",
  measurementAxis: "",
  measurementAxisCustomVector: "",
  fieldScheduleMode: "",
  fieldSegments: "",
  denseWindows: "",
  saturationMode: "",
  maxProbeField: "",
  saturationThresholds: "",
  settlePipelineMode: "",
  settleSteps: "",
  settleBranches: "",
  minorLoops: "",
  storagePolicy: "",
  storageEstimateAcknowledged: false,
};

const DEFAULT_RUN_STAGE_DRAFT: StudyStageDraft = {
  algorithm: "llg_overdamped",
  artifactName: "state_snapshot",
  autosave: DEFAULT_AUTOSAVE,
  biasFieldContinuationSeed: "initial_state",
  biasFieldEquilibriumPolicy: "relax_each",
  biasFieldSamplesApm: "",
  bc: "free",
  calculationMode: "",
  count: "10",
  dampingPolicy: "ignore",
  dataset: "",
  demagInterval: "",
  deviceTarget: "cpu",
  dt: "auto",
  dtMax: "",
  dtMin: "",
  energyTolerance: "",
  equilibriumArtifact: "",
  equilibriumSource: "relax",
  excitationField: "0, 0, 1",
  excitationPhaseRad: "0",
  fieldEvery: "",
  fieldMaxMt: "",
  fieldMinMt: "",
  fieldStepMt: "",
  fieldSteps: "",
  fieldDrive: DEFAULT_FIELD_DRIVE,
  fftResponse: DEFAULT_FFT_RESPONSE,
  format: "",
  frequenciesHz: "1e9",
  includeDemag: true,
  kind: "run",
  kPath: "",
  kSampling: "",
  kVector: "",
  legacyRunFixedTimestep: "",
  magnetostaticBc: "open",
  maxError: "",
  atol: "",
  rtol: "",
  safety: "0.9",
  growthLimit: "2",
  shrinkLimit: "0.2",
  maxSpinRotation: "",
  normTolerance: "",
  toleranceMode: "max_error",
  maxPhysicalTime: "",
  maxPseudotime: "",
  maxRelaxationTime: "",
  maxSteps: "",
  normalization: "unit_l2",
  observable: "susceptibility_tensor",
  operator: "linearized_llg",
  relaxAlpha: "",
  solver: "",
  solverMethod: "auto",
  stageId: "",
  stageAutosave: DEFAULT_STAGE_AUTOSAVE_DRAFT,
  startField: "0, 0, -0.1",
  stopField: "0, 0, 0.1",
  target: "lowest",
  targetFrequency: "",
  tableAutosave: DEFAULT_TABLE_AUTOSAVE,
  timestepConflict: false,
  timestepMode: "auto",
  frequencyMin: "",
  frequencyMax: "",
  torqueTolerance: "",
  untilSeconds: "1e-9",
  protocolKind: "",
  initialStatePolicy: "",
  initialStateRef: "",
  orientationMode: "",
  thetaDeg: "",
  phiDeg: "",
  customDirection: "",
  measurementAxis: "",
  measurementAxisCustomVector: "",
  fieldScheduleMode: "",
  fieldSegments: "",
  denseWindows: "",
  saturationMode: "",
  maxProbeField: "",
  saturationThresholds: "",
  settlePipelineMode: "",
  settleSteps: "",
  settleBranches: "",
  minorLoops: "",
  storagePolicy: "",
  storageEstimateAcknowledged: false,
};

const DEFAULT_ADD_FIELD_DRIVE_STAGE_DRAFT: StudyStageDraft = {
  ...DEFAULT_RUN_STAGE_DRAFT,
  kind: "add_field_drive",
  untilSeconds: "",
};

const DEFAULT_TABLE_AUTOSAVE_STAGE_DRAFT: StudyStageDraft = {
  ...DEFAULT_RUN_STAGE_DRAFT,
  kind: "table_autosave",
  untilSeconds: "",
};

const DEFAULT_AUTOSAVE_STAGE_DRAFT: StudyStageDraft = {
  ...DEFAULT_RUN_STAGE_DRAFT,
  kind: "autosave",
  untilSeconds: "",
};

const DEFAULT_FFT_RESPONSE_STAGE_DRAFT: StudyStageDraft = {
  ...DEFAULT_RUN_STAGE_DRAFT,
  kind: "fft_response",
  untilSeconds: "",
};

const DEFAULT_EIGENMODES_STAGE_DRAFT: StudyStageDraft = {
  ...DEFAULT_RELAX_STAGE_DRAFT,
  algorithm: "",
  calculationMode: "fmr_modal",
  deviceTarget: "auto",
  dt: "",
  kind: "eigenmodes",
  maxSteps: "",
  relaxAlpha: "",
  solver: "",
  torqueTolerance: "",
};

const DEFAULT_FREQUENCY_RESPONSE_STAGE_DRAFT: StudyStageDraft = {
  ...DEFAULT_EIGENMODES_STAGE_DRAFT,
  calculationMode: "fmr_response",
  dampingPolicy: "include",
  equilibriumSource: "provided",
  excitationField: "0, 795.77, 0",
  kind: "frequency_response",
};

const DEFAULT_SAVE_STATE_STAGE_DRAFT: StudyStageDraft = {
  ...DEFAULT_RUN_STAGE_DRAFT,
  kind: "save_state",
  untilSeconds: "",
};

const DEFAULT_CHANGE_DEVICE_STAGE_DRAFT: StudyStageDraft = {
  ...DEFAULT_RUN_STAGE_DRAFT,
  deviceTarget: "cpu",
  kind: "change_device",
  untilSeconds: "",
};

const DEFAULT_HYSTERESIS_STAGE_DRAFT: StudyStageDraft = {
  ...DEFAULT_RELAX_STAGE_DRAFT,
  algorithm: "",
  dt: "",
  fieldMaxMt: String(DEFAULT_HYSTERESIS_FIELD_MAX_MT),
  fieldMinMt: String(DEFAULT_HYSTERESIS_FIELD_MIN_MT),
  fieldStepMt: String(DEFAULT_HYSTERESIS_FIELD_STEP_MT),
  fieldSteps: "21",
  kind: "hysteresis",
  maxSteps: "",
  relaxAlpha: "",
  solver: "",
  startField: "0, 0, -0.1",
  stopField: "0, 0, 0.1",
  torqueTolerance: String(DEFAULT_HYSTERESIS_TORQUE_APM),
  protocolKind: DEFAULT_HYSTERESIS_BRANCH_MODE,
  initialStatePolicy: DEFAULT_HYSTERESIS_INITIAL_PROTOCOL,
  initialStateRef: "",
  orientationMode: "preset",
  thetaDeg: "0",
  phiDeg: "0",
  customDirection: DEFAULT_HYSTERESIS_ORIENTATION_PRESET,
  biasFieldMt: "",
  measurementAxis: DEFAULT_HYSTERESIS_MEASUREMENT_AXIS,
  measurementAxisCustomVector: "",
  fieldScheduleMode: "simple",
  fieldSegments: "[]",
  autoFieldMode: "physics_and_probe",
  autoFieldMarginFactor: "1.25",
  autoFieldTargetPoints: "21",
  autoFieldAdaptiveRefinement: true,
  autoFieldAdaptiveMinStepRatio: "0.1",
  autoFieldMaxProbeMt: "",
  autoFieldAngularPolicy: "per_variant",
  denseWindows: "[]",
  saturationMode: "none",
  maxProbeField: "300.0",
  saturationThresholds: "1e-3, 1e-2",
  settlePipelineMode: "sequence",
  settleSteps: JSON.stringify([DEFAULT_HYSTERESIS_SETTLE_STEP]),
  settleBranches: "[]",
  minorLoops: "[]",
  storagePolicy: JSON.stringify(DEFAULT_HYSTERESIS_STORAGE),
  storageEstimateAcknowledged: false,
  supervisorMode: "off",
  supervisorAdaptiveShrink: true,
  supervisorAdaptiveGrow: true,
  supervisorMinStepMt: "",
  supervisorMaxStepMt: "",
  supervisorMaxDm: "0.06",
  supervisorRollbackDepth: "2",
  supervisorSolverEscalation: "auto",
  supervisorPerturbationPolicy: "auto",
  supervisorThermalKickPolicy: "auto",
  supervisorThermalKickTempK: "150",
  supervisorThermalKickDurationPs: "50",
  supervisorGrainsPolicy: "advise",
  supervisorNucleationSpotPolicy: "advise",
};

function normalizeStudyStageItems(stages: unknown): readonly unknown[] {
  if (Array.isArray(stages)) return stages;
  if (stages && typeof stages === "object") {
    const rec = stages as Record<string, unknown>;
    if (Array.isArray(rec.stages)) return rec.stages;
    if (Array.isArray(rec.items)) return rec.items;
  }
  return [];
}

export function createStudyStageDrafts(
  stages: unknown,
): StudyStageDraft[] {
  const normalizedStages = normalizeStudyStageItems(stages);
  if (normalizedStages.length === 0) return [];
  const drafts: StudyStageDraft[] = [];
  for (let sourceIndex = 0; sourceIndex < normalizedStages.length; sourceIndex += 1) {
    const stage = normalizedStages[sourceIndex];
    const record = asRecord(stage);
    if (stageKind(record) !== "run") {
      drafts.push(createStudyStageDraft(stage, drafts.length));
      continue;
    }
    const sampling = asRecord(record?.sampling);
    const response = asRecord(record?.spin_wave_response);
    if (sampling || response) {
      const runId = stringValue(
        record?.stage_id ?? record?.id,
        `run-${sourceIndex + 1}`,
      );
      if (sampling) {
        drafts.push(
          createStudyStageDraft(
            {
              enabled: false,
              entrypoint_kind: "flat_autosave",
              kind: "autosave",
              output: null,
              quantity: null,
              stage_id: `${runId}-autosave-reset`,
            },
            drafts.length,
          ),
        );
        const table = asRecord(
          sampling.table_autosave ?? sampling.tableautosave,
        );
        drafts.push(
          createStudyStageDraft(
            {
              enabled: table !== null,
              entrypoint_kind: "flat_table_autosave",
              kind: "table_autosave",
              stage_id: `${runId}-table-autosave`,
              table_autosave: table,
            },
            drafts.length,
          ),
        );
        const outputs = Array.isArray(sampling.outputs) ? sampling.outputs : [];
        for (let outputIndex = 0; outputIndex < outputs.length; outputIndex += 1) {
          const outputValue = outputs[outputIndex];
          const output = asRecord(outputValue);
          const quantity = scalarText(
            output?.name ?? output?.field ?? output?.scalar,
            `output-${outputIndex + 1}`,
          );
          drafts.push(
            createStudyStageDraft(
              {
                enabled: true,
                entrypoint_kind: "flat_autosave",
                kind: "autosave",
                output,
                quantity,
                stage_id: `${runId}-autosave-${stageIdSegment(quantity, outputIndex)}`,
              },
              drafts.length,
            ),
          );
        }
      }
      drafts.push(
        createStudyStageDraft(
          {
            enabled: response !== null,
            entrypoint_kind: "flat_fft_response",
            kind: "fft_response",
            request: response,
            stage_id: `${runId}-fft-response`,
          },
          drafts.length,
        ),
      );
    }
    drafts.push(createStudyStageDraft(stage, drafts.length));
  }
  return drafts;
}

export function createStudyStageDraft(
  stage: unknown,
  index: number,
): StudyStageDraft {
  const record = asRecord(stage);
  const kind = stageKind(record);
  const action = asRecord(record?.action);
  const payload = asRecord(record?.payload);
  const preservedMechanics = preservedStageMechanicsMetadata(record ?? undefined);
  const physicalMetadata = {
    ...(Object.keys(preservedMechanics).length > 0 ? { preservedMechanics } : {}),
    stageMagnetizationAssignments: record?.stage_magnetization_assignments as JsonValue | undefined,
    scriptMagnetizationAssignments: record?.magnetization_assignments as JsonValue | undefined,
    stageEnabled: typeof record?.enabled === "boolean" ? record.enabled : undefined,
  };
  if (
    kind === "unsupported" ||
    kind === "antenna_field_solve" ||
    kind === "mask_field_drive"
  ) {
    return cloneStudyStageDraft({
      ...DEFAULT_RELAX_STAGE_DRAFT,
      kind,
      ...(record ? { rawStage: structuredClone(record) as JsonObject } : {}),
      stageId: stringValue(record?.stage_id ?? record?.id, `stage-${index + 1}`),
    });
  }
  if (kind === "table_autosave") {
    const table = asRecord(
      record?.table_autosave ??
        action?.table_autosave ??
        payload?.table_autosave,
    );
    const policy = asRecord(table?.sample_period_policy);
    const knownAutoPolicy =
      policy?.kind === "auto_sinc_cutoff" &&
      (policy.nyquist_guard_factor === undefined ||
        policy.nyquist_guard_factor === 1.3) &&
      Object.keys(policy).every((key) =>
        ["kind", "nyquist_guard_factor"].includes(key),
      );
    const unsupportedPolicy = policy !== null && !knownAutoPolicy;
    return cloneStudyStageDraft({
      ...DEFAULT_TABLE_AUTOSAVE_STAGE_DRAFT,
      stageId: stringValue(record?.stage_id ?? record?.id, `stage-${index + 1}`),
      tableAutosave: {
        enabled: booleanValue(
          record?.enabled ?? action?.enabled ?? payload?.enabled,
          true,
        ),
        readOnly: unsupportedPolicy,
        samplePeriodS: scalarText(
          table?.sample_period_s ??
            table?.resolved_sample_period_s ??
            table?.every_seconds,
          DEFAULT_TABLE_AUTOSAVE.samplePeriodS,
        ),
        samplingMode: knownAutoPolicy ? "auto_sinc_cutoff" : "explicit",
        tableQuantities: Array.isArray(table?.quantities)
          ? table.quantities.map(String).join(", ")
          : DEFAULT_TABLE_AUTOSAVE.tableQuantities,
        ...(table ? { raw: structuredClone(table) as JsonObject } : {}),
      },
    });
  }
  if (kind === "autosave") {
    const output = asRecord(record?.output ?? action?.output ?? payload?.output);
    const outputKind = output?.kind;
    const policy = asRecord(output?.sample_period_policy);
    const knownAutoPolicy =
      policy?.kind === "auto_sinc_cutoff" &&
      (policy.nyquist_guard_factor === undefined ||
        policy.nyquist_guard_factor === 1.3) &&
      Object.keys(policy).every((key) =>
        ["kind", "nyquist_guard_factor"].includes(key),
      );
    const explicitOutput = outputKind === "field" || outputKind === "scalar";
    const automaticOutput =
      (outputKind === "field_auto" || outputKind === "scalar_auto") &&
      knownAutoPolicy;
    const supportedOutput = explicitOutput || automaticOutput;
    const quantity = scalarText(
      record?.quantity ?? action?.quantity ?? payload?.quantity ?? output?.name,
      "",
    );
    const enabled = booleanValue(
      record?.enabled ?? action?.enabled ?? payload?.enabled,
      true,
    );
    return cloneStudyStageDraft({
      ...DEFAULT_AUTOSAVE_STAGE_DRAFT,
      autosave: {
        clearAll: !enabled && !quantity.trim(),
        enabled,
        everySeconds: scalarText(
          output?.every_seconds,
          DEFAULT_AUTOSAVE.everySeconds,
        ),
        outputKind:
          outputKind === "scalar" || outputKind === "scalar_auto"
            ? "scalar"
            : "field",
        quantity:
          !enabled && !quantity.trim()
            ? ""
            : quantity || DEFAULT_AUTOSAVE.quantity,
        samplingMode: automaticOutput ? "auto_sinc_cutoff" : "explicit",
        readOnly: Boolean(output && !supportedOutput),
        ...(output && !supportedOutput
          ? {
              rawOutput: structuredClone(output) as JsonObject,
            }
          : {}),
      },
      stageId: stringValue(record?.stage_id ?? record?.id, `stage-${index + 1}`),
    });
  }
  if (kind === "fft_response") {
    const request = asRecord(record?.request ?? action?.request ?? payload?.request);
    const supportedFiniteK = request?.analysis === "finite_k" &&
      (request.schema_version === undefined || request.schema_version === "spin_wave_response.request.v1") &&
      (request.response_component === undefined || (typeof request.response_component === "string" && ["mx", "my", "mz"].includes(request.response_component))) &&
      (request.probe_count === undefined || (typeof request.probe_count === "number" && Number.isInteger(request.probe_count) && request.probe_count >= 4 && request.probe_count <= 2048)) &&
      ["analysis_x_min_m", "analysis_x_max_m"].every((key) => request[key] === undefined || (typeof request[key] === "number" && Number.isFinite(request[key]))) &&
      !(typeof request.analysis_x_min_m === "number" && typeof request.analysis_x_max_m === "number" && request.analysis_x_max_m <= request.analysis_x_min_m) &&
      Object.keys(request).every((key) => ["schema_version", "analysis", "response_component", "probe_count", "analysis_x_min_m", "analysis_x_max_m"].includes(key));
    const supportedRequest =
      supportedFiniteK ||
      request === null ||
      (request.analysis === "gamma" &&
        (request.response_component === undefined ||
          request.response_component === "my" ||
          request.response_component === "mz") &&
        (request.detrend === undefined ||
          request.detrend === "none" ||
          request.detrend === "mean" ||
          request.detrend === "linear") &&
        (request.window === undefined || request.window === "hann") &&
        (request.weighting === undefined ||
          request.weighting === "Ms_times_lumped_volume") &&
        (request.schema_version === undefined ||
          request.schema_version === "spin_wave_response.request.v1") &&
        Object.keys(request).every((key) =>
          [
            "analysis",
            "detrend",
            "response_component",
            "schema_version",
            "susceptibility_floor_fraction",
            "weighting",
            "window",
          ].includes(key),
        ));
    return cloneStudyStageDraft({
      ...DEFAULT_FFT_RESPONSE_STAGE_DRAFT,
      fftResponse: {
        analysis: request?.analysis === "finite_k" ? "finite_k" : request === null || request.analysis === "gamma" ? "gamma" : "unsupported",
        probeCount: scalarText(request?.probe_count, "128"),
        analysisXMinM: scalarText(request?.analysis_x_min_m, ""),
        analysisXMaxM: scalarText(request?.analysis_x_max_m, ""),
        detrend:
          request?.detrend === "none" ||
          request?.detrend === "mean" ||
          request?.detrend === "linear"
            ? request.detrend
            : DEFAULT_FFT_RESPONSE.detrend,
        enabled: booleanValue(
          record?.enabled ?? action?.enabled ?? payload?.enabled,
          true,
        ),
        responseComponent: request?.analysis === "finite_k" && request.response_component === "mx" ? "mx" : request?.response_component === "mz" ? "mz" : "my",
        susceptibilityFloorFraction: scalarText(
          request?.susceptibility_floor_fraction,
          DEFAULT_FFT_RESPONSE.susceptibilityFloorFraction,
        ),
        window: "hann",
        ...(request && !supportedRequest
          ? {
              rawRequest: structuredClone(request) as JsonObject,
              readOnly: true,
            }
          : {}),
      },
      stageId: stringValue(record?.stage_id ?? record?.id, `stage-${index + 1}`),
    });
  }
  if (kind === "add_field_drive") {
    return cloneStudyStageDraft({
      ...DEFAULT_ADD_FIELD_DRIVE_STAGE_DRAFT,
      fieldDrive: regionalFieldDriveValue(
        record?.drive ?? action?.drive ?? payload?.drive,
        DEFAULT_FIELD_DRIVE,
      ),
      stageId: stringValue(record?.stage_id ?? record?.id, `stage-${index + 1}`),
    });
  }
  if (kind === "run") {
    return {
      ...DEFAULT_RUN_STAGE_DRAFT,
      ...physicalMetadata,
      legacyRunFixedTimestep: scalarText(record?.fixed_timestep, ""),
      stageAutosave: stageAutosaveDraftFromValue(record?.autosave, "run"),
      stageId: stringValue(record?.stage_id ?? record?.id, `stage-${index + 1}`),
      untilSeconds: scalarText(
        record?.until_seconds ??
          record?.until ??
          record?.max_physical_time_s,
        DEFAULT_RUN_STAGE_DRAFT.untilSeconds,
      ),
    };
  }
  if (kind === "eigenmodes") {
    return spectralDraft(DEFAULT_EIGENMODES_STAGE_DRAFT, record, index, kind);
  }
  if (kind === "frequency_response") {
    return {
      ...spectralDraft(
        DEFAULT_FREQUENCY_RESPONSE_STAGE_DRAFT,
        record,
        index,
        kind,
      ),
      excitationField: vectorText(
        record?.excitation_field_au_per_m ?? record?.frequency_excitation_field_au_per_m,
        "0, 0, 1",
      ),
      excitationPhaseRad: scalarText(
        record?.excitation_phase_rad ?? record?.frequency_excitation_phase_rad,
        "0",
      ),
      frequenciesHz: listText(
        record?.frequencies_hz ?? record?.frequency_values_hz,
        DEFAULT_FREQUENCY_RESPONSE_STAGE_DRAFT.frequenciesHz,
      ),
      observable: scalarText(
        record?.observable ?? record?.frequency_observable,
        DEFAULT_FREQUENCY_RESPONSE_STAGE_DRAFT.observable,
      ),
    };
  }
  if (kind === "change_device") {
    return {
      ...DEFAULT_CHANGE_DEVICE_STAGE_DRAFT,
      deviceTarget: scalarText(
        record?.device,
        DEFAULT_CHANGE_DEVICE_STAGE_DRAFT.deviceTarget,
      ),
      stageId: stringValue(record?.stage_id ?? record?.id, `stage-${index + 1}`),
    };
  }
  if (kind === "save_state") {
    return {
      ...DEFAULT_SAVE_STATE_STAGE_DRAFT,
      artifactName: scalarText(
        record?.artifact_name,
        DEFAULT_SAVE_STATE_STAGE_DRAFT.artifactName,
      ),
      dataset: scalarText(record?.dataset, ""),
      format: scalarText(record?.format, ""),
      stageId: stringValue(record?.stage_id ?? record?.id, `stage-${index + 1}`),
    };
  }
  if (kind === "hysteresis") {
    const orientation = asRecord(record?.orientation);
    let orientationMode = "global";
    let thetaDeg = "0";
    let phiDeg = "0";
    let customDirection = "0, 0, 1";
    if (orientation) {
      if (orientation.kind === "preset") {
        orientationMode = "preset";
        customDirection = scalarText(orientation.preset_name, "");
      } else if (orientation.kind === "sample") {
        orientationMode = "sample";
        thetaDeg = scalarText(orientation.theta, "0");
        phiDeg = scalarText(orientation.phi, "0");
      } else if (orientation.kind === "global") {
        orientationMode = "global";
        customDirection = Array.isArray(orientation.vector) ? orientation.vector.join(", ") : "";
      }
    } else if (record?.direction) {
      customDirection = Array.isArray(record.direction) ? record.direction.join(", ") : String(record.direction);
    }
    const measurementAxisDraft = measurementAxisDraftFields(
      record?.measurement_axis,
      "field_axis",
    );

    const saturation = asRecord(record?.saturation);
    let saturationMode = "none";
    let maxProbeField = "300.0";
    let saturationThresholds = "1e-3, 1e-2";
    if (saturation) {
      saturationMode = scalarText(saturation.mode, "auto");
      maxProbeField = String(saturation.max_field_mT ?? 300.0);
      saturationThresholds = `${saturation.susceptibility_threshold ?? 1e-3}, ${saturation.transverse_threshold ?? 1e-2}`;
    }

    const settlePipeline = asRecord(record?.settle_pipeline);
    let settlePipelineMode = "sequence";
    let settleSteps = "[]";
    let settleBranches = "[]";
    if (settlePipeline) {
      settlePipelineMode = scalarText(settlePipeline.kind, "sequence");
      if (settlePipeline.steps) {
        settleSteps = JSON.stringify(settlePipeline.steps);
      } else if (settlePipeline.default) {
        settleSteps = JSON.stringify([settlePipeline.default]);
      }
      if (settlePipeline.branches) {
        settleBranches = JSON.stringify(settlePipeline.branches);
      }
    }

    const fieldSchedule = asRecord(record?.field_schedule);
    const autoFieldSchedule = asRecord(record?.auto_field_schedule);
    let fieldScheduleMode = "simple";
    let fieldSegments = "[]";
    if (fieldSchedule && Array.isArray(fieldSchedule.segments)) {
      fieldScheduleMode = "piecewise";
      fieldSegments = JSON.stringify(fieldSchedule.segments);
    } else if (
      autoFieldSchedule ||
      String(record?.field_min_mT ?? "").trim().toLowerCase() === "auto" ||
      String(record?.field_max_mT ?? "").trim().toLowerCase() === "auto" ||
      String(record?.field_step_mT ?? "").trim().toLowerCase() === "auto"
    ) {
      fieldScheduleMode = "auto";
    }

    const legacyStartField = record?.start_field ?? record?.hysteresis_start_field;
    const legacyStopField = record?.stop_field ?? record?.hysteresis_stop_field;
    const legacyFieldSteps = record?.field_steps ?? record?.steps ?? record?.hysteresis_steps;
    const legacyFieldRange = legacyVectorSweepToMilliteslaRange(
      legacyStartField,
      legacyStopField,
      legacyFieldSteps,
    );

    return {
      ...DEFAULT_HYSTERESIS_STAGE_DRAFT,
      fieldMaxMt: scalarText(
        record?.field_max_mT,
        legacyFieldRange.max ?? DEFAULT_HYSTERESIS_STAGE_DRAFT.fieldMaxMt,
      ),
      fieldMinMt: scalarText(
        record?.field_min_mT,
        legacyFieldRange.min ?? DEFAULT_HYSTERESIS_STAGE_DRAFT.fieldMinMt,
      ),
      fieldStepMt: scalarText(
        record?.field_step_mT,
        legacyFieldRange.step ?? DEFAULT_HYSTERESIS_STAGE_DRAFT.fieldStepMt,
      ),
      fieldSteps: scalarText(
        legacyFieldSteps,
        DEFAULT_HYSTERESIS_STAGE_DRAFT.fieldSteps,
      ),
      stageId: stringValue(record?.stage_id ?? record?.id, `stage-${index + 1}`),
      startField: vectorText(
        legacyStartField,
        DEFAULT_HYSTERESIS_STAGE_DRAFT.startField,
      ),
      stopField: vectorText(
        legacyStopField,
        DEFAULT_HYSTERESIS_STAGE_DRAFT.stopField,
      ),
      torqueTolerance: scalarText(
        record?.torque_tolerance ??
          record?.hysteresis_torque_tolerance ??
          record?.torque_tolerance_apm,
        DEFAULT_HYSTERESIS_STAGE_DRAFT.torqueTolerance,
      ),
      protocolKind: scalarText(
        record?.branch_mode ?? record?.protocol_kind,
        "major_loop",
      ),
      initialStatePolicy: scalarText(
        record?.initial_protocol ?? record?.initial_state_policy,
        "positive_saturation",
      ),
      initialStateRef: scalarText(
        record?.initial_state_ref ?? record?.initialStateRef,
        "",
      ),
      orientationMode,
      thetaDeg,
      phiDeg,
      customDirection,
      biasFieldMt: Array.isArray(record?.bias_field_mT)
        ? record.bias_field_mT.join(", ")
        : "",
      ...measurementAxisDraft,
      fieldScheduleMode,
      fieldSegments,
      autoFieldMode: scalarText(
        autoFieldSchedule?.mode,
        DEFAULT_HYSTERESIS_STAGE_DRAFT.autoFieldMode ?? "physics_and_probe",
      ),
      autoFieldMarginFactor: scalarText(
        autoFieldSchedule?.margin_factor,
        DEFAULT_HYSTERESIS_STAGE_DRAFT.autoFieldMarginFactor ?? "1.25",
      ),
      autoFieldTargetPoints: scalarText(
        autoFieldSchedule?.target_points_per_branch,
        DEFAULT_HYSTERESIS_STAGE_DRAFT.autoFieldTargetPoints ?? "21",
      ),
      autoFieldAdaptiveRefinement:
        typeof autoFieldSchedule?.enable_adaptive_refinement === "boolean"
          ? autoFieldSchedule.enable_adaptive_refinement
          : (DEFAULT_HYSTERESIS_STAGE_DRAFT.autoFieldAdaptiveRefinement ?? true),
      autoFieldAdaptiveMinStepRatio: scalarText(
        autoFieldSchedule?.adaptive_min_step_ratio,
        DEFAULT_HYSTERESIS_STAGE_DRAFT.autoFieldAdaptiveMinStepRatio ?? "0.1",
      ),
      autoFieldMaxProbeMt: scalarText(
        autoFieldSchedule?.max_probe_field_mT,
        "",
      ),
      autoFieldAngularPolicy: scalarText(
        autoFieldSchedule?.angular_policy,
        DEFAULT_HYSTERESIS_STAGE_DRAFT.autoFieldAngularPolicy ?? "per_variant",
      ),
      denseWindows: objectText(
        record?.schedule_refinements ?? record?.dense_windows,
      ),
      saturationMode,
      maxProbeField,
      saturationThresholds,
      settlePipelineMode,
      settleSteps,
      settleBranches,
      minorLoops: objectText(record?.minor_loops),
      storagePolicy: record?.storage
        ? JSON.stringify(record.storage)
        : DEFAULT_HYSTERESIS_STAGE_DRAFT.storagePolicy,
      storageEstimateAcknowledged:
        asRecord(record?.storage)?.magnetization === "every_step"
          ? true
          : DEFAULT_HYSTERESIS_STAGE_DRAFT.storageEstimateAcknowledged,
      ...hydrateHysteresisSupervisorDraft(record?.supervisor),
      ...physicalMetadata,
    };
  }

  const hasFixedTimestep =
    record?.fixed_timestep !== undefined &&
    record?.fixed_timestep !== null &&
    record?.fixed_timestep !== "";
  const hasAdaptiveTimestep = record?.adaptive_timestep != null;
  const adaptiveTimestep = asRecord(record?.adaptive_timestep);
  const toleranceMode =
    adaptiveTimestep?.tolerance_mode === "max_error" ? "max_error" : "advanced";
  return {
    ...DEFAULT_RELAX_STAGE_DRAFT,
    algorithm: scalarText(
      record?.algorithm ?? record?.relax_algorithm,
      DEFAULT_RELAX_STAGE_DRAFT.algorithm,
    ),
    demagInterval: scalarText(
      record?.demag_interval_s ?? asRecord(record?.field_refresh)?.demag_interval_s,
      "",
    ),
    dt: hasAdaptiveTimestep
      ? scalarText(asRecord(record?.adaptive_timestep)?.dt_initial, "")
      : scalarText(
          record?.fixed_timestep ?? record?.dt,
          DEFAULT_RELAX_STAGE_DRAFT.dt,
        ),
    dtMin: scalarText(
      adaptiveTimestep?.dt_min ?? record?.dt_min,
      "",
    ),
    dtMax: scalarText(adaptiveTimestep?.dt_max ?? record?.dt_max, ""),
    energyTolerance: scalarText(record?.energy_tolerance_j ?? record?.energy_tolerance, ""),
    fieldEvery: scalarText(
      asRecord(record?.field_refresh)?.every_n ??
        record?.field_every_n,
      "",
    ),
    kind: "relax",
    ...physicalMetadata,
    stageAutosave: stageAutosaveDraftFromValue(record?.autosave, "relax"),
    maxError: scalarText(
      toleranceMode === "max_error"
        ? adaptiveTimestep?.atol ?? record?.max_error
        : record?.max_error,
      "",
    ),
    atol: scalarText(adaptiveTimestep?.atol, ""),
    rtol: scalarText(adaptiveTimestep?.rtol, ""),
    safety: scalarText(adaptiveTimestep?.safety, "0.9"),
    growthLimit: scalarText(adaptiveTimestep?.growth_limit, "2"),
    shrinkLimit: scalarText(adaptiveTimestep?.shrink_limit, "0.2"),
    maxSpinRotation: scalarText(adaptiveTimestep?.max_spin_rotation, ""),
    normTolerance: scalarText(adaptiveTimestep?.norm_tolerance, ""),
    toleranceMode,
    maxPhysicalTime: scalarText(record?.max_physical_time_s, ""),
    maxPseudotime: scalarText(record?.max_pseudotime_s, ""),
    maxRelaxationTime: scalarText(
      record?.max_relaxation_time_s ??
        record?.max_physical_time_s ??
        record?.max_pseudotime_s,
      "",
    ),
    maxSteps: scalarText(record?.max_steps, DEFAULT_RELAX_STAGE_DRAFT.maxSteps),
    relaxAlpha: scalarText(record?.relax_alpha, DEFAULT_RELAX_STAGE_DRAFT.relaxAlpha),
    solver: scalarText(record?.integrator ?? record?.solver, DEFAULT_RELAX_STAGE_DRAFT.solver),
    stageId: stringValue(record?.stage_id ?? record?.id, `stage-${index + 1}`),
    torqueTolerance: scalarText(
      record?.torque_tolerance_apm ??
        record?.torque_tolerance ??
        record?.tol,
      DEFAULT_RELAX_STAGE_DRAFT.torqueTolerance,
    ),
    untilSeconds: scalarText(
      record?.until_seconds ??
        record?.max_physical_time_s ??
        record?.max_pseudotime_s,
      "",
    ),
    timestepConflict: hasFixedTimestep && hasAdaptiveTimestep,
    timestepMode:
      hasAdaptiveTimestep
        ? "adaptive"
        : hasFixedTimestep
          ? "fixed"
          : "auto",
  };
}

export function createDefaultStudyStageDraft(
  kind: StudyStageDraftKind,
  stageCount: number,
): StudyStageDraft {
  if (kind === "antenna_field_solve") {
    throw new Error("Add an existing antenna field-solve definition to Study instead of creating an unbound stage.");
  }
  const base =
    kind === "add_field_drive"
      ? DEFAULT_ADD_FIELD_DRIVE_STAGE_DRAFT
      : kind === "table_autosave"
        ? DEFAULT_TABLE_AUTOSAVE_STAGE_DRAFT
        : kind === "autosave"
          ? DEFAULT_AUTOSAVE_STAGE_DRAFT
          : kind === "fft_response"
            ? DEFAULT_FFT_RESPONSE_STAGE_DRAFT
      : kind === "run"
      ? DEFAULT_RUN_STAGE_DRAFT
      : kind === "eigenmodes"
        ? DEFAULT_EIGENMODES_STAGE_DRAFT
        : kind === "frequency_response"
          ? DEFAULT_FREQUENCY_RESPONSE_STAGE_DRAFT
          : kind === "hysteresis"
            ? DEFAULT_HYSTERESIS_STAGE_DRAFT
            : kind === "save_state"
              ? DEFAULT_SAVE_STATE_STAGE_DRAFT
              : kind === "change_device"
                ? DEFAULT_CHANGE_DEVICE_STAGE_DRAFT
                : DEFAULT_RELAX_STAGE_DRAFT;
  return cloneStudyStageDraft({
    ...base,
    kind,
    stageId: `${kind}-${stageCount + 1}`,
  });
}

/**
 * Equips a newly authored `relax` stage draft with a valid explicit timestep
 * policy so `+ Add Stage -> Relaxation -> Apply` and 1-click `Add Relax Stage`
 * succeed out of the box without violating backend validation rules:
 * - Adaptive RK23 (`dt_initial = 5e-14`, `dt_min = 1e-16`, `dt_max = 1e-11`,
 *   `atol = 1e-5`, `rtol = 0`, `tolerance_mode = "max_error"`) when double
 *   precision is active and adaptive execution is permitted (`backend === "fem"`
 *   or `device === "cpu"` or no execution constraint provided).
 * - Explicit fixed timestep (`fixed_timestep = "5e-14"`, `integrator = "rk23"`)
 *   on FDM `auto` / `gpu` or single-precision sessions where adaptive FDM is
 *   gated to explicit CPU double precision.
 */
export function withDefaultRelaxTimestepPolicy(
  draft: StudyStageDraft,
  execution?: {
    backend?: string | null;
    device?: string | null;
    precision?: string | null;
  },
): StudyStageDraft {
  if (
    draft.kind !== "relax" ||
    draft.algorithm !== "llg_overdamped" ||
    draft.timestepMode !== "auto"
  ) {
    return draft;
  }
  const hasExecutionConstraint = execution !== undefined;
  const backend = execution?.backend?.trim().toLowerCase() ?? "";
  const device = execution?.device?.trim().toLowerCase() ?? "";
  const precision = execution?.precision?.trim().toLowerCase() || "double";
  const canUseAdaptive =
    !hasExecutionConstraint ||
    (precision === "double" && (backend === "fem" || device === "cpu"));
  if (canUseAdaptive) {
    return {
      ...draft,
      dt: "5e-14",
      dtMax: "1e-11",
      dtMin: "1e-16",
      maxError: "1e-5",
      solver: draft.solver === "rk45" ? "rk45" : "rk23",
      timestepConflict: false,
      timestepMode: "adaptive",
      toleranceMode: "max_error",
    };
  }
  return {
    ...draft,
    dt: "5e-14",
    solver:
      draft.solver === "rk45" || draft.solver === "heun"
        ? draft.solver
        : "rk23",
    timestepConflict: false,
    timestepMode: "fixed",
  };
}

const STAGE_TEXTURE_ASSIGNMENTS_SCHEMA = "fullmag.magnetization-assignments.v1";

export type StageTextureAssignment = JsonObject & {
  object_id: string;
  region_id: string | null;
  initializer: JsonObject | null;
};

export function readStageTextureAssignments(value: JsonValue | undefined): StageTextureAssignment[] | null {
  if (value === undefined) return [];
  const batch = asRecord(value);
  if (batch?.schema_version !== STAGE_TEXTURE_ASSIGNMENTS_SCHEMA || !Array.isArray(batch.assignments)
      || batch.assignments.length === 0 || batch.assignments.length > 4096) return null;
  return batch.assignments.every((item: unknown) => {
    const assignment = asRecord(item);
    return assignment && typeof assignment.object_id === "string" && assignment.object_id.trim()
      && (assignment.region_id === null ||
        (typeof assignment.region_id === "string" && assignment.region_id.trim()))
      && (assignment.initializer === null || typeof asRecord(assignment.initializer)?.kind === "string");
  }) ? batch.assignments as StageTextureAssignment[] : null;
}

export function stageTextureAssignmentsValue(assignments: StageTextureAssignment[]): JsonObject | undefined {
  return assignments.length > 0 ? {
    schema_version: STAGE_TEXTURE_ASSIGNMENTS_SCHEMA,
    assignments,
  } : undefined;
}

function physicalStageMetadata(draft: StudyStageDraft): JsonObject {
  const result = stageMechanicsValues(draft);
  if (draft.stageMagnetizationAssignments !== undefined) {
    result.stage_magnetization_assignments = structuredClone(draft.stageMagnetizationAssignments);
  }
  if (draft.scriptMagnetizationAssignments !== undefined) {
    result.magnetization_assignments = structuredClone(draft.scriptMagnetizationAssignments);
  }
  if (draft.stageEnabled !== undefined) result.enabled = draft.stageEnabled;
  return result;
}

export function studyStageDraftToSceneStage(
  draft: StudyStageDraft,
): JsonObject {
  if (
    draft.kind === "unsupported" ||
    draft.kind === "antenna_field_solve" ||
    draft.kind === "mask_field_drive"
  ) {
    if (!draft.rawStage) {
      throw new Error("reference-only study stage requires its preserved raw payload");
    }
    return structuredClone(draft.rawStage);
  }
  if (draft.kind === "add_field_drive") {
    return {
      drive: structuredClone(draft.fieldDrive) as unknown as JsonObject,
      entrypoint_kind: "flat_add_field_drive",
      kind: "add_field_drive",
      stage_id: requiredText(draft.stageId, "add-field-drive"),
    };
  }
  if (draft.kind === "table_autosave") {
    const rawTable = draft.tableAutosave.raw ?? {};
    const preservedTable = { ...rawTable };
    delete preservedTable.resolved_sample_period_s;
    delete preservedTable.sample_period_policy;
    delete preservedTable.sample_period_s;
    return {
      enabled: draft.tableAutosave.enabled,
      entrypoint_kind: "flat_table_autosave",
      kind: "table_autosave",
      stage_id: requiredText(draft.stageId, "table-autosave"),
      table_autosave:
        draft.tableAutosave.readOnly && draft.tableAutosave.raw
          ? structuredClone(draft.tableAutosave.raw)
          : draft.tableAutosave.enabled
            ? {
            ...preservedTable,
            kind: "table_autosave",
            quantities: commaSeparatedValues(draft.tableAutosave.tableQuantities),
            ...(draft.tableAutosave.samplingMode === "auto_sinc_cutoff"
              ? {
                  sample_period_policy: {
                    kind: "auto_sinc_cutoff",
                    nyquist_guard_factor: 1.3,
                  },
                }
              : {
                  sample_period_s: requiredNumber(
                    draft.tableAutosave.samplePeriodS,
                    "sample_period_s",
                    "time",
                  ),
                }),
            table_id: "default",
          }
            : null,
    };
  }
  if (draft.kind === "autosave") {
    const quantity = draft.autosave.clearAll
      ? null
      : requiredText(draft.autosave.quantity, "autosave quantity");
    const output = draft.autosave.enabled
      ? draft.autosave.readOnly && draft.autosave.rawOutput
        ? structuredClone(draft.autosave.rawOutput)
        : draft.autosave.samplingMode === "auto_sinc_cutoff"
          ? {
            kind: `${draft.autosave.outputKind}_auto`,
            name: requiredText(draft.autosave.quantity, "autosave quantity"),
            sample_period_policy: {
              kind: "auto_sinc_cutoff",
              nyquist_guard_factor: 1.3,
            },
          }
          : {
            every_seconds: requiredNumber(
              draft.autosave.everySeconds,
              "autosave cadence",
              "time",
            ),
            kind: draft.autosave.outputKind,
            name: requiredText(draft.autosave.quantity, "autosave quantity"),
          }
      : null;
    return {
      enabled: draft.autosave.enabled,
      entrypoint_kind: "flat_autosave",
      kind: "autosave",
      output,
      quantity,
      stage_id: requiredText(draft.stageId, "autosave"),
    };
  }
  if (draft.kind === "fft_response") {
    const request = draft.fftResponse.enabled
      ? draft.fftResponse.readOnly && draft.fftResponse.rawRequest
        ? structuredClone(draft.fftResponse.rawRequest)
        : draft.fftResponse.analysis === "finite_k"
          ? finiteKRequestFromDraft(draft.fftResponse)
          : {
            analysis: "gamma",
            detrend: draft.fftResponse.detrend,
            response_component: draft.fftResponse.responseComponent,
            schema_version: "spin_wave_response.request.v1",
            susceptibility_floor_fraction: requiredFraction(
              draft.fftResponse.susceptibilityFloorFraction,
              "susceptibility_floor_fraction",
            ),
            weighting: "Ms_times_lumped_volume",
            window: draft.fftResponse.window,
          }
      : null;
    return {
      enabled: draft.fftResponse.enabled,
      entrypoint_kind: "flat_fft_response",
      kind: "fft_response",
      request,
      stage_id: requiredText(draft.stageId, "fft-response"),
    };
  }
  if (draft.kind === "run") {
    const stage: JsonObject = {
      ...physicalStageMetadata(draft),
      entrypoint_kind: "flat_run",
      kind: "run",
      stage_id: requiredText(draft.stageId, "run"),
      until_seconds: String(requiredNumber(draft.untilSeconds, "until_seconds", "time")),
    };
    const autosave = stageAutosaveDraftToValue(draft.stageAutosave, "run");
    if (autosave) stage.autosave = autosave;
    return stage;
  }
  if (draft.kind === "eigenmodes") {
    const stage = spectralSceneStage(draft, "eigenmodes");
    stage.count = requiredInteger(draft.count, "count");
    stage.eigen_count = stage.count;
    stage.target = requiredText(draft.target, "lowest");
    stage.eigen_target = stage.target;
    stage.operator = requiredText(draft.operator, "linearized_llg");
    stage.eigen_operator = stage.operator;
    if (stage.operator === "bdmm" && (draft.bdmmHarmonics !== undefined || draft.bdmmThicknessModes !== undefined)) {
      stage.bdmm_harmonics = parseBdmmBasisCount(draft.bdmmHarmonics ?? "", "BDMM harmonics", 0);
      stage.bdmm_thickness_modes = parseBdmmBasisCount(draft.bdmmThicknessModes ?? "", "BDMM thickness modes", 1);
      stage.eigen_spin_wave_bc_config = null;
    }
    const setLowerBound = stage.operator === "bdmm" ? setOptionalNonnegativeNumber : setOptionalNumber;
    setLowerBound(stage, "target_frequency", draft.targetFrequency, "frequency");
    setLowerBound(stage, "eigen_target_frequency", draft.targetFrequency, "frequency");
    setLowerBound(stage, "frequency_min", draft.frequencyMin, "frequency");
    setOptionalNumber(stage, "frequency_max", draft.frequencyMax, "frequency");
    setLowerBound(stage, "eigen_frequency_min", draft.frequencyMin, "frequency");
    setOptionalNumber(stage, "eigen_frequency_max", draft.frequencyMax, "frequency");
    setOptionalText(stage, "eigen_k_path", draft.kPath);
    stage.magnetostatic_bc = requiredText(draft.magnetostaticBc, "open");
    stage.eigen_magnetostatic_bc = stage.magnetostatic_bc;
    return stage;
  }
  if (draft.kind === "frequency_response") {
    const stage: JsonObject = {
      ...(draft.preservedFrequencyFields ?? {}),
      ...spectralSceneStage(draft, "frequency_response"),
    };
    stage.frequencies_hz = requiredNumberList(draft.frequenciesHz, "Frequencies", "frequency");
    stage.frequency_values_hz = stage.frequencies_hz;
    stage.excitation_field_au_per_m = requiredVector3(
      draft.excitationField,
      "excitation_field_au_per_m",
    );
    stage.frequency_excitation_field_au_per_m =
      stage.excitation_field_au_per_m;
    stage.excitation_phase_rad = requiredSignedNumber(
      draft.excitationPhaseRad,
      "excitation_phase_rad",
    );
    stage.frequency_excitation_phase_rad = stage.excitation_phase_rad;
    stage.observable = requiredText(draft.observable, "susceptibility_tensor");
    stage.frequency_observable = stage.observable;
    return stage;
  }
  if (draft.kind === "save_state") {
    const stage: JsonObject = {
      artifact_name: requiredText(draft.artifactName, "state_snapshot"),
      entrypoint_kind: "flat_save_state",
      kind: "save_state",
      stage_id: requiredText(draft.stageId, "save-state"),
    };
    setOptionalText(stage, "format", draft.format);
    setOptionalText(stage, "dataset", draft.dataset);
    return stage;
  }
  if (draft.kind === "change_device") {
    return {
      device: requiredDeviceTarget(draft.deviceTarget),
      entrypoint_kind: "flat_change_device",
      kind: "change_device",
      stage_id: requiredText(draft.stageId, "change-device"),
    };
  }
  if (draft.kind === "hysteresis") {
    const torqueTolerance = requiredNumber(
      draft.torqueTolerance,
      "torque_tolerance",
    );

    // Build orientation object
    let orientation: JsonObject | null = null;
    if (draft.orientationMode === "preset") {
      orientation = {
        kind: "preset",
        preset_name: requiredHysteresisOrientationPreset(draft.customDirection),
      };
    } else if (draft.orientationMode === "sample") {
      orientation = {
        kind: "sample",
        theta: requiredSignedNumber(draft.thetaDeg, "theta"),
        phi: requiredSignedNumber(draft.phiDeg, "phi"),
      };
    } else if (draft.orientationMode === "global") {
      orientation = {
        kind: "global",
        vector: requiredNonZeroVector3(draft.customDirection, "custom_direction"),
      };
    }

    // Build saturation object
    let saturation: JsonObject | null = null;
    if (draft.saturationMode && draft.saturationMode !== "none") {
      const thresholds = finiteNumberList(draft.saturationThresholds);
      saturation = {
        mode: draft.saturationMode,
        max_field_mT: requiredNumber(draft.maxProbeField, "max_probe_field"),
        susceptibility_threshold: thresholds[0] ?? 1e-3,
        transverse_threshold: thresholds[1] ?? 1e-2,
      };
    }

    // Build settle pipeline
    let settle_pipeline: JsonObject | null = null;
    if (draft.settleSteps.trim() && draft.settleSteps.trim() !== "[]") {
      const steps = parseJsonArrayValue(draft.settleSteps.trim()).map(
        stripHysteresisEditorMetadata,
      );
      if (draft.settlePipelineMode === "sequence") {
        settle_pipeline = {
          kind: "sequence",
          steps,
        };
      } else if (draft.settlePipelineMode === "tree") {
        const branches = draft.settleBranches.trim() && draft.settleBranches.trim() !== "[]"
          ? parseJsonArrayValue(draft.settleBranches.trim()).map(
            stripHysteresisEditorMetadata,
          )
          : [];
        const alwaysBranches = steps.slice(1).map((step) => ({
          when: "always",
          run: step,
        }));
        settle_pipeline = {
          kind: "tree",
          default: steps[0] || {
            kind: "relax",
            method: "llg_overdamped",
            alpha: 1.0,
            torque_tolerance: 1e-5,
            max_steps: 10000,
            on_non_convergence: "continue_with_warning",
          },
          branches: [...alwaysBranches, ...branches],
        };
      }
    }

    // Build field schedule or default simple min/max
    let field_schedule: JsonObject | null = null;
    if (draft.fieldScheduleMode === "piecewise" && draft.fieldSegments.trim() && draft.fieldSegments.trim() !== "[]") {
      field_schedule = {
        segments: parseJsonArrayValue(draft.fieldSegments.trim()).map(
          normalizeHysteresisFieldSegment,
        ),
      };
    }

    // Parse other JSON fields
    const schedule_refinements = draft.denseWindows.trim() && draft.denseWindows.trim() !== "[]"
      ? parseJsonArrayValue(draft.denseWindows.trim()).map(
        normalizeHysteresisDenseWindow,
      )
      : null;
    const minor_loops = draft.minorLoops.trim() && draft.minorLoops.trim() !== "[]"
      ? parseJsonArrayValue(draft.minorLoops.trim()).map(
        normalizeHysteresisMinorLoop,
      )
      : null;
    const storage = draft.storagePolicy.trim()
      ? parseJsonObjectValue(draft.storagePolicy.trim())
      : null;

    const isAutoFieldSchedule = draft.fieldScheduleMode === "auto";
    const result: JsonObject = {
      ...physicalStageMetadata(draft),
      entrypoint_kind: "flat_hysteresis",
      kind: "hysteresis",
      stage_id: requiredText(draft.stageId, "hysteresis"),
      measurement_axis: parseMeasurementAxisDraft(draft),
      branch_mode: draft.protocolKind || "major_loop",
      initial_protocol: draft.initialStatePolicy || "positive_saturation",
    };

    if (isAutoFieldSchedule) {
      const marginVal = Number((draft.autoFieldMarginFactor ?? "1.25").trim());
      const targetPts = Number((draft.autoFieldTargetPoints ?? "21").trim());
      const ratioVal = Number((draft.autoFieldAdaptiveMinStepRatio ?? "0.1").trim());
      const maxProbeRaw = (draft.autoFieldMaxProbeMt ?? "").trim();
      const maxProbeVal = maxProbeRaw ? Number(maxProbeRaw) : null;
      const autoSchedule: JsonObject = {
        kind: "auto_field_schedule",
        mode: draft.autoFieldMode === "physics_only" ? "physics_only" : "physics_and_probe",
        auto_min: true,
        auto_max: true,
        auto_step: true,
        margin_factor: Number.isFinite(marginVal) && marginVal >= 1 ? marginVal : 1.25,
        target_points_per_branch:
          Number.isFinite(targetPts) && targetPts >= 3 ? Math.round(targetPts) : 21,
        enable_adaptive_refinement: draft.autoFieldAdaptiveRefinement ?? true,
        adaptive_min_step_ratio:
          Number.isFinite(ratioVal) && ratioVal > 0 && ratioVal < 1 ? ratioVal : 0.1,
        angular_policy:
          draft.autoFieldAngularPolicy === "shared_envelope"
            ? "shared_envelope"
            : "per_variant",
      };
      if (maxProbeVal !== null && Number.isFinite(maxProbeVal) && maxProbeVal > 0) {
        autoSchedule.max_probe_field_mT = maxProbeVal;
      }
      result.auto_field_schedule = autoSchedule;
    } else {
      result.field_max_mT = requiredNumber(draft.fieldMaxMt, "field_max_mT");
      result.field_min_mT = requiredSignedNumber(draft.fieldMinMt, "field_min_mT");
      result.field_step_mT = requiredNumber(draft.fieldStepMt, "field_step_mT");
    }

    if (draft.initialStateRef.trim()) {
      result.initial_state_ref = draft.initialStateRef.trim();
    }
    if (draft.biasFieldMt?.trim()) {
      result.bias_field_mT = requiredVector3(draft.biasFieldMt, "bias_field_mT");
    }
    if (orientation) result.orientation = orientation;
    if (saturation) result.saturation = saturation;
    if (settle_pipeline) result.settle_pipeline = settle_pipeline;
    if (field_schedule) result.field_schedule = field_schedule;
    if (schedule_refinements) result.schedule_refinements = schedule_refinements;
    if (minor_loops) result.minor_loops = minor_loops;
    if (storage) result.storage = storage;
    const supervisor = buildHysteresisSupervisorScenePayload(draft);
    if (supervisor) result.supervisor = supervisor;

    result.hysteresis_torque_tolerance = torqueTolerance;
    result.torque_tolerance = torqueTolerance;

    return result;
  }

  const stage: JsonObject = {
    ...physicalStageMetadata(draft),
    algorithm: requiredText(draft.algorithm, "llg_overdamped"),
    entrypoint_kind: "flat_relax",
    kind: "relax",
    stage_id: requiredText(draft.stageId, "relax"),
  };
  if (!draft.pipelineNodeId || draft.maxSteps.trim()) {
    stage.max_steps = String(requiredInteger(draft.maxSteps, "max_steps"));
  }
  if (!draft.pipelineNodeId || draft.torqueTolerance.trim()) {
    stage.torque_tolerance_apm = requiredNumber(draft.torqueTolerance, "torque_tolerance_apm");
  }

  setOptionalNumber(stage, "energy_tolerance_j", draft.energyTolerance);
  if (draft.algorithm === "llg_overdamped") {
    setOptionalNumber(
      stage,
      "max_relaxation_time_s",
      draft.maxRelaxationTime,
      "time",
    );
    if (draft.pipelineNodeId) {
      setOptionalNonnegativeNumber(stage, "relax_alpha", draft.relaxAlpha);
    } else {
      setOptionalNumber(stage, "relax_alpha", draft.relaxAlpha);
    }
    setOptionalText(stage, "integrator", draft.solver);
    if (draft.timestepMode === "fixed" && draft.dt.trim()) {
      stage.fixed_timestep = String(requiredNumber(draft.dt, "Fixed dt", "time"));
    } else if (draft.timestepMode === "adaptive") {
      const adaptive: JsonObject = { tolerance_mode: draft.toleranceMode };
      if (draft.toleranceMode === "advanced") {
        setOptionalNonnegativeNumber(adaptive, "atol", draft.atol);
        setOptionalNonnegativeNumber(adaptive, "rtol", draft.rtol);
      } else {
        setOptionalNumber(adaptive, "atol", draft.maxError);
        adaptive.rtol = 0;
      }
      if (draft.dt.trim() !== "auto") {
        setOptionalNumber(adaptive, "dt_initial", draft.dt, "time");
      }
      setOptionalNumber(adaptive, "dt_min", draft.dtMin, "time");
      setOptionalNumber(adaptive, "dt_max", draft.dtMax, "time");
      if (draft.toleranceMode === "advanced") {
        adaptive.safety = requiredNumber(draft.safety, "safety");
        adaptive.growth_limit = requiredNumber(
          draft.growthLimit,
          "growth_limit",
        );
        adaptive.shrink_limit = requiredNumber(
          draft.shrinkLimit,
          "shrink_limit",
        );
        setOptionalNumber(
          adaptive,
          "max_spin_rotation",
          draft.maxSpinRotation,
        );
        setOptionalNumber(adaptive, "norm_tolerance", draft.normTolerance);
      }
      stage.adaptive_timestep = adaptive;
    }
    const fieldRefresh: JsonObject = {};
    const fieldEvery = optionalInteger(draft.fieldEvery);
    if (fieldEvery !== null) fieldRefresh.every_n = fieldEvery;
    if (!draft.pipelineNodeId && Object.keys(fieldRefresh).length > 0) {
      stage.field_refresh = fieldRefresh;
    }
    setOptionalNumber(stage, "demag_interval_s", draft.demagInterval, "time");
  }

  const autosave = stageAutosaveDraftToValue(draft.stageAutosave, "relax");
  if (autosave) stage.autosave = autosave;

  return stage;
}

export function antennaFieldSolvePortReferences(raw: JsonObject | undefined): string[] {
  if (raw && "port_mode_id" in raw) {
    if ("port_mode_ids" in raw && (!Array.isArray(raw.port_mode_ids) || raw.port_mode_ids.length !== 0)) return [];
    return typeof raw.port_mode_id === "string" && raw.port_mode_id.trim() ? [raw.port_mode_id] : [];
  }
  return Array.isArray(raw?.port_mode_ids) && raw.port_mode_ids.every((id) => typeof id === "string" && id.trim())
    ? raw.port_mode_ids as string[] : [];
}

export function validateStudyStageDraft(
  draft: StudyStageDraft,
  execution?: K0ModalExecutionReadiness & {
    activeLane?: ActiveLaneCapabilitySnapshot | null;
    algorithmsAvailable?: readonly string[];
    backend: string;
    demagEnabled?: boolean;
    device: string;
    mode: string;
    precision?: string;
  },
): StudyStageDraftValidation[] {
  const issues: StudyStageDraftValidation[] = [];
  try {
    stageMechanicsValues(draft, execution?.backend);
  } catch (error) {
    issues.push({ message: error instanceof Error ? error.message : "Invalid stage mechanics.", severity: "error" });
  }
  if (readStageTextureAssignments(draft.stageMagnetizationAssignments) === null) {
    issues.push({ message: "This stage has an unreadable texture assignment list.", severity: "error" });
  }
  if (!draft.stageId.trim()) {
    issues.push({ message: "Stage ID is required.", severity: "error" });
  }
  if (draft.kind === "antenna_field_solve") {
    const raw = draft.rawStage;
    if (!raw || typeof raw.stage_id !== "string" || !raw.stage_id.trim()
      || antennaFieldSolvePortReferences(raw).length !== 1) {
      issues.push({ message: "Antenna field solve requires an explicit definition ID and exactly one executable port reference.", severity: "error" });
    }
    return issues;
  }
  if (draft.kind === "mask_field_drive") {
    return issues;
  }
  if (draft.kind === "unsupported") {
    issues.push({
      message: "Unsupported study stage is preserved losslessly and remains read-only.",
      severity: "warning",
    });
    return issues;
  }
  const operationId = stageOperationId(draft.kind);
  if (operationId && execution?.activeLane !== undefined) {
    const operation = resolveActiveLaneOperation(execution.activeLane, operationId);
    if (!operation.enabled) {
      issues.push({
        message: operation.reason,
        severity:
          operation.state === "semantic_only" || operation.state === "deferred"
            ? "warning"
            : "error",
      });
    }
  }
  if (draft.kind === "add_field_drive") {
    for (const message of validateFieldDriveDraft(draft.fieldDrive)) {
      issues.push({ message, severity: "error" });
    }
    return issues;
  }
  if (draft.kind === "table_autosave") {
    if (draft.tableAutosave.enabled) {
      if (
        !draft.tableAutosave.readOnly &&
        draft.tableAutosave.samplingMode === "explicit"
      ) {
        validatePositiveNumber(
          issues,
          draft.tableAutosave.samplePeriodS,
          "Table autosave t_sampling",
          true,
          "time",
        );
      }
      if (commaSeparatedValues(draft.tableAutosave.tableQuantities).length === 0) {
        issues.push({
          message: "Table autosave requires at least one quantity.",
          severity: "error",
        });
      }
    }
    if (draft.tableAutosave.readOnly) {
      issues.push({
        message: "Unsupported table sampling policy is preserved read-only.",
        severity: "warning",
      });
    }
    return issues;
  }
  if (draft.kind === "autosave") {
    if (!draft.autosave.clearAll && !draft.autosave.quantity.trim()) {
      issues.push({
        message: "Autosave quantity is required unless all outputs are cleared.",
        severity: "error",
      });
    }
    if (
      draft.autosave.enabled &&
      !draft.autosave.readOnly &&
      draft.autosave.samplingMode === "explicit"
    ) {
      validatePositiveNumber(
        issues,
        draft.autosave.everySeconds,
        "Autosave cadence",
        true,
        "time",
      );
    }
    if (draft.autosave.readOnly) {
      issues.push({
        message: "Unsupported autosave output is preserved read-only.",
        severity: "warning",
      });
    }
    return issues;
  }
  if (draft.kind === "fft_response") {
    if (draft.fftResponse.enabled && !draft.fftResponse.readOnly && draft.fftResponse.analysis === "finite_k") {
      try {
        finiteKRequestFromDraft(draft.fftResponse);
      } catch (error) {
        issues.push({ message: error instanceof Error ? error.message : "Invalid finite-k request.", severity: "error" });
      }
    }
    if (draft.fftResponse.enabled && !draft.fftResponse.readOnly && draft.fftResponse.analysis !== "finite_k") {
      const floor = Number(draft.fftResponse.susceptibilityFloorFraction);
      if (!Number.isFinite(floor) || floor < 0 || floor >= 1) {
        issues.push({
          message: "Susceptibility floor fraction must be in [0, 1).",
          severity: "error",
        });
      }
    }
    if (draft.fftResponse.readOnly) {
      issues.push({
        message: "Unsupported FFT response request is preserved read-only.",
        severity: "warning",
      });
    }
    return issues;
  }
  if (draft.kind === "run") {
    validatePositiveNumber(issues, draft.untilSeconds, "Until seconds", true, "time");
    if (!draft.pipelineNodeId && draft.legacyRunFixedTimestep.trim()) {
      issues.push({
        message:
          "Legacy Run-local fixed_timestep must be moved to the global Solver definition before this workflow can be saved.",
        severity: "error",
      });
    }
    for (const message of validateStageAutosaveDraft(draft.stageAutosave, "run")) {
      issues.push({ message, severity: "error" });
    }
    return issues;
  }
  if (draft.kind === "eigenmodes") {
    validateSpectralOptions(issues, draft, SUPPORTED_EIGEN_CALCULATION_MODES);
    if (draft.operator === "bdmm") {
      const fem = execution?.backend === "fem";
      if (!fem) {
        for (const [value, label, min] of [
          [draft.bdmmHarmonics ?? "", "BDMM harmonics", 0],
          [draft.bdmmThicknessModes ?? "", "BDMM thickness modes", 1],
        ] as const) {
          try {
            parseBdmmBasisCount(value, label, min);
          } catch (error) {
            issues.push({ severity: "error", message: (error as Error).message });
          }
        }
      }
      const floquet = isFloquetSpinWaveBc(draft.bc);
      const expectedMagnetostatics = fem && draft.includeDemag ? "floquet_airbox" : "open";
      if (draft.dampingPolicy !== "ignore" || draft.magnetostaticBc !== expectedMagnetostatics || !floquet || (!fem && draft.bc.trim() !== "floquet") || draft.normalization !== "unit_l2" || !["provided", "relax"].includes(draft.equilibriumSource)) {
        issues.push({ severity: "error", message: `BDMM requires conservative dynamics, Floquet boundaries, ${expectedMagnetostatics} magnetostatics, unit L2 normalization and a provided or relaxed equilibrium.` });
      }
      if (execution?.demagEnabled !== undefined && execution.demagEnabled !== draft.includeDemag) {
        issues.push({ severity: "error", message: "BDMM demagnetization must match the study settings." });
      }
      if (draft.biasFieldSamplesApm.trim()) {
        issues.push({ severity: "error", message: "BDMM does not support bias-field sweeps." });
      }
      if (fem && (draft.target !== "frequency_window" || !draft.kPath.trim() || draft.kVector.trim() || draft.kSampling.trim())) {
        issues.push({ severity: "error", message: "FEM BDMM requires a frequency window and a three-dimensional k-path." });
      }
      if (execution && (execution.device !== "cpu" || execution.precision !== "double" || execution.mode !== "strict")) {
        issues.push({ severity: "error", message: `BDMM requires ${fem ? "strict FEM CPU" : "FDM CPU"} execution with double precision and strict mode.` });
      }
    }
    validatePositiveInteger(issues, draft.count, "Mode count", true);
    validatePositiveNumber(
      issues,
      draft.targetFrequency,
      "Target frequency",
      draft.target === "nearest",
      "frequency",
      draft.operator === "bdmm",
    );
    validatePositiveNumber(
      issues,
      draft.frequencyMin,
      "Frequency min",
      draft.target === "frequency_window",
      "frequency",
      draft.operator === "bdmm",
    );
    validatePositiveNumber(
      issues,
      draft.frequencyMax,
      "Frequency max",
      draft.target === "frequency_window",
      "frequency",
    );
    if (draft.target === "frequency_window") {
      const min = draftNumber(draft.frequencyMin, "frequency");
      const max = draftNumber(draft.frequencyMax, "frequency");
      if (Number.isFinite(min) && Number.isFinite(max) && min >= max) {
        issues.push({
          message: "Frequency min must be less than frequency max.",
          severity: "error",
        });
      }
    }
    validateOptionalVector3(issues, draft.kVector, "k vector");
    validateOptionalJson(issues, draft.kSampling, "k sampling");
    validateBiasFieldSweepDraft(issues, draft);
    validateJsonOrString(issues, draft.bc, "BC");
    validateSupportedText(
      issues,
      draft.magnetostaticBc,
      SUPPORTED_FREQUENCY_MAGNETOSTATIC_BCS,
      "Magnetostatic BC",
    );
    if (draft.magnetostaticBc === "periodic_airbox_k0") {
      if (!draft.includeDemag) issues.push({ severity: "error", message: "periodic_airbox_k0 requires demag." });
      if (!isPeriodicSpinWaveBc(draft.bc)) issues.push({ severity: "error", message: "periodic_airbox_k0 requires periodic spin-wave BC." });
      const kVector = optionalVector3(draft.kVector);
      if (!kVector || !isZeroVector3(kVector)) issues.push({ severity: "error", message: "periodic_airbox_k0 requires k=(0,0,0)." });
      if (draft.dampingPolicy !== "ignore") issues.push({ severity: "error", message: "periodic_airbox_k0 requires zero damping." });
      if (execution?.sharedDomainMeshReady === false) issues.push({ severity: "error", message: "periodic_airbox_k0 requires a shared-domain mesh." });
      if (execution?.periodicCertificateReady === false) issues.push({ severity: "error", message: "periodic_airbox_k0 requires a periodic certificate." });
      if (execution?.acceptedEquilibriumReady === false) issues.push({ severity: "error", message: "periodic_airbox_k0 requires an accepted equilibrium." });
      if (
        (execution?.device === "gpu" || draft.deviceTarget === "gpu") &&
        execution?.strictGpuReady === false
      ) {
        issues.push({ severity: "error", message: "Strict GPU K0 modal demag prerequisites are unavailable." });
      }
    }
    return issues;
  }
  if (draft.kind === "frequency_response") {
    validateSpectralOptions(issues, draft, SUPPORTED_RESPONSE_CALCULATION_MODES);
    validatePositiveNumberList(issues, draft.frequenciesHz, "Frequencies", "frequency");
    validateRequiredVector3(issues, draft.excitationField, "Excitation field");
    validateFiniteNumber(issues, draft.excitationPhaseRad, "Excitation phase", true);
    validateOptionalVector3(issues, draft.kVector, "k vector");
    validateOptionalJson(issues, draft.kSampling, "k sampling");
    validateJsonOrString(issues, draft.bc, "BC");
    validateSupportedText(
      issues,
      draft.solverMethod,
      SUPPORTED_FREQUENCY_SOLVER_METHODS,
      "Solver method",
    );
    if (draft.solverPreconditioner) {
      validateSupportedText(
        issues, draft.solverPreconditioner,
        FREQUENCY_PRECONDITIONERS.map(({ value }) => value), "Preconditioner",
      );
    }
    const workspaceError = frequencyWorkspaceError(
      draft.solverPreconditioner, draft.solverPreconditionerWorkspaceBytes, draft.solverMethod,
    );
    if (workspaceError) issues.push({ severity: "error", message: workspaceError });
    if (draft.solverMethod === "lagrange_direct_fp32") {
      const field = optionalVector3(draft.excitationField);
      if (!draft.includeDemag || execution?.demagEnabled === false) {
        issues.push({ severity: "error", message: "Direct P2 requires demagnetization in both Study and the RF operator." });
      }
      if (positiveDraftNumberList(draft.frequenciesHz, "frequency").values.length !== 1) {
        issues.push({ severity: "error", message: "Enter one frequency for direct P2." });
      }
      if (draft.equilibriumSource !== "relax" || draft.dampingPolicy !== "include") {
        issues.push({ severity: "error", message: "Direct P2 requires a preceding relaxation and Gilbert damping." });
      }
      if (Number(draft.excitationPhaseRad) !== 0 || (field && isZeroVector3(field))) {
        issues.push({ severity: "error", message: "Direct P2 requires a nonzero RF field at zero phase." });
      }
      if (!isFreeResponseBoundary(draft.bc) || draft.magnetostaticBc !== "open") {
        issues.push({ severity: "error", message: "Direct P2 requires free spins and open magnetostatic boundaries." });
      }
    }
    const isBernstein =
      draft.solverPreconditioner === "bernstein_two_level" ||
      usesCoupledPoissonWorkspace(draft.solverPreconditioner);
    if (isBernstein && (
      (execution && (execution.backend !== "fem" || execution.device !== "cpu" || execution.precision === "single")) ||
      draft.solverMethod !== "auto" || !draft.includeDemag || draft.magnetostaticBc !== "open" ||
      positiveDraftNumberList(draft.frequenciesHz, "frequency").values.length !== 1 ||
      !isFreeResponseBoundary(draft.bc)
    )) {
      issues.push({
        severity: "error",
        message: draft.solverPreconditioner === "bernstein_poisson_ras" || draft.solverPreconditioner === "bernstein_poisson_fp32"
          ? "Bernstein + Poisson factorization requires oneMKL, FEM CPU double, solver Auto, one frequency, free spins and open demagnetization."
          : "Bernstein P2/P1 requires FEM CPU double, solver Auto, one frequency, free spins and open demagnetization.",
      });
    }
    validateSupportedText(
      issues,
      draft.magnetostaticBc,
      SUPPORTED_FREQUENCY_MAGNETOSTATIC_BCS,
      "Magnetostatic BC",
    );
    const trimmedBc = draft.bc.trim();
    const bcSyntaxValid =
      !trimmedBc.startsWith("{") ||
      (() => {
        try {
          const parsed = JSON.parse(trimmedBc) as unknown;
          return Boolean(parsed && typeof parsed === "object" && !Array.isArray(parsed));
        } catch {
          return false;
        }
      })();
    if (bcSyntaxValid) {
      if (draft.magnetostaticBc === "periodic_airbox_k0") {
        if (!draft.includeDemag) {
          issues.push({ severity: "error", message: "periodic_airbox_k0 requires demag." });
        }
        if (!isPeriodicSpinWaveBc(draft.bc)) {
          issues.push({
            severity: "error",
            message: "periodic_airbox_k0 requires periodic spin-wave BC.",
          });
        }
      } else if (draft.magnetostaticBc === "floquet_airbox") {
        if (!draft.includeDemag) {
          issues.push({ severity: "error", message: "floquet_airbox requires demag." });
        }
        if (!isFloquetSpinWaveBc(draft.bc)) {
          issues.push({
            severity: "error",
            message: "floquet_airbox requires Floquet spin-wave BC.",
          });
        }
      }
      const kVector = optionalVector3(draft.kVector);
      if (kVector && !isZeroVector3(kVector) && !isFloquetSpinWaveBc(draft.bc)) {
        issues.push({
          severity: "error",
          message: "Non-zero k vector requires Floquet spin-wave BC.",
        });
      }
    }
    return issues;
  }
  if (draft.kind === "save_state") {
    if (!draft.artifactName.trim()) {
      issues.push({ message: "Artifact name is required.", severity: "error" });
    }
    return issues;
  }
  if (draft.kind === "change_device") {
    validateDeviceTarget(issues, draft.deviceTarget);
    return issues;
  }
  if (draft.kind === "hysteresis") {
    validatePositiveNumber(issues, draft.torqueTolerance, "Torque tolerance", true);
    if (draft.fieldScheduleMode === "auto") {
      const margin = finiteObjectNumber(draft.autoFieldMarginFactor ?? "1.25");
      if (margin === null || margin < 1.0 || margin > 20.0) {
        issues.push({
          message: "Auto schedule safety margin must be between 1.0 and 20.0.",
          severity: "error",
        });
      }
      const pts = finiteObjectNumber(draft.autoFieldTargetPoints ?? "21");
      if (pts === null || !Number.isInteger(pts) || pts < 3 || pts > 500) {
        issues.push({
          message: "Target points per branch must be an integer between 3 and 500.",
          severity: "error",
        });
      }
      const ratio = finiteObjectNumber(draft.autoFieldAdaptiveMinStepRatio ?? "0.1");
      if (ratio === null || ratio <= 0 || ratio >= 1) {
        issues.push({
          message: "Adaptive min step ratio must be between 0 and 1.",
          severity: "error",
        });
      }
      if ((draft.autoFieldMaxProbeMt ?? "").trim()) {
        validatePositiveNumber(issues, draft.autoFieldMaxProbeMt ?? "", "Max probe cap", true);
      }
    } else {
      validateSignedNumber(issues, draft.fieldMinMt, "Minimum field", true);
      validateSignedNumber(issues, draft.fieldMaxMt, "Maximum field", true);
      validatePositiveNumber(issues, draft.fieldStepMt, "Field step", true);
      validateSimpleHysteresisFieldSchedule(issues, draft);
    }
    validateHysteresisInitialState(issues, draft);
    validateHysteresisOrientation(issues, draft);
    if (draft.biasFieldMt?.trim()) {
      validateOptionalVector3(issues, draft.biasFieldMt, "Constant bias field (mT)");
    }
    validateHysteresisMeasurementAxis(issues, draft);
    if (draft.saturationMode && draft.saturationMode !== "none") {
      validatePositiveNumber(issues, draft.maxProbeField, "Max probe field", true);
      validateHysteresisSaturationProbe(issues, draft);
    }
    if (draft.settleSteps.trim() && draft.settleSteps.trim() !== "[]") {
      validateJsonArray(issues, draft.settleSteps, "Settle steps", validateSettleStep);
      validateSettlePipelineSemantics(issues, draft);
      validateSettleAppliesToSemantics(issues, draft);
    } else {
      issues.push({
        message: "Settle pipeline requires at least one step.",
        severity: "error",
      });
    }
    if (draft.settleBranches.trim() && draft.settleBranches.trim() !== "[]") {
      validateJsonArray(issues, draft.settleBranches, "Settle branches", validateSettleBranch);
    }
    if (draft.fieldSegments.trim() && draft.fieldSegments.trim() !== "[]") {
      validateJsonArray(issues, draft.fieldSegments, "Field segments", validateFieldSegment);
      validateFieldSegmentSchedule(issues, draft.fieldSegments);
    }
    if (draft.denseWindows.trim() && draft.denseWindows.trim() !== "[]") {
      validateJsonArray(issues, draft.denseWindows, "Dense windows", validateDenseWindow);
      validateDenseWindowOverlaps(issues, draft.denseWindows);
    }
    if (draft.minorLoops.trim() && draft.minorLoops.trim() !== "[]") {
      validateJsonArray(issues, draft.minorLoops, "Minor loops", validateMinorLoop);
      validateMinorLoopEnvelope(issues, draft);
    }
    if (draft.storagePolicy.trim()) {
      validateJsonObject(issues, draft.storagePolicy, "Storage policy");
      validateHysteresisStoragePolicy(issues, draft.storagePolicy);
      validateHysteresisStorageAcknowledgement(issues, draft);
    }
    validateHysteresisSupervisorDraft(issues, draft);

    return issues;
  }

  validatePositiveNumber(issues, draft.torqueTolerance, "Torque tolerance", !draft.pipelineNodeId);
  validatePositiveInteger(issues, draft.maxSteps, "Max steps", !draft.pipelineNodeId);
  validatePositiveNumber(issues, draft.energyTolerance, "Energy tolerance", false);
  if (draft.algorithm === "tangent_newton" && (
    !draft.torqueTolerance.trim() || Number(draft.torqueTolerance) > 0.003 ||
    draft.energyTolerance.trim() || draft.maxRelaxationTime.trim() || draft.maxPseudotime.trim()
  )) {
    issues.push({ severity: "error", message: "Tangent Newton requires a torque limit of at most 0.003 A/m without energy or time limits." });
  }
  const availability = execution
    ? relaxationAlgorithmAvailability(draft.algorithm, execution)
    : null;
  if (availability && !availability.supported) {
    issues.push({
      message: availability.reason ?? "Relaxation algorithm is unavailable.",
      severity: "error",
    });
  }
  if (draft.algorithm === "llg_overdamped") {
    if (draft.timestepConflict) {
      issues.push({
        message: "Fixed and adaptive timestep controls are mutually exclusive.",
        severity: "error",
      });
    }
    validatePositiveNumber(issues, draft.maxRelaxationTime, "Max relaxation time", false, "time");
    if (draft.pipelineNodeId && draft.relaxAlpha.trim()) {
      validateNonnegativeNumber(issues, draft.relaxAlpha, "Relax alpha");
    } else {
      validatePositiveNumber(issues, draft.relaxAlpha, "Relax alpha", false);
    }
    if (draft.timestepMode === "auto" && !draft.pipelineNodeId) {
      issues.push({
        message: "LLG relaxation requires an explicit fixed or adaptive timestep policy.",
        severity: "error",
      });
    } else if (draft.timestepMode === "adaptive") {
      validatePositiveNumber(issues, draft.dtMin, "Adaptive dt min", true, "time");
      if (!draft.dtMax.trim()) {
        issues.push({
          message: "Adaptive dt max is required and must be a positive time.",
          severity: "error",
        });
      } else {
        validatePositiveNumber(issues, draft.dtMax, "Adaptive dt max", true, "time");
      }
      if (draft.solver !== "rk23" && draft.solver !== "rk45") {
        issues.push({ message: "Adaptive policy requires RK23 or RK45.", severity: "error" });
      }
      if (execution && execution.backend !== "fem" && execution.device !== "cpu") {
        issues.push({
          message: "Adaptive FDM execution requires an explicit CPU device.",
          severity: "error",
        });
      }
      if (execution?.precision && execution.precision !== "double") {
        issues.push({
          message: "Adaptive execution is qualified only for double precision.",
          severity: "error",
        });
      }
      validateStageAdaptiveBounds(issues, draft);
      if (draft.toleranceMode === "max_error") {
        validatePositiveNumber(issues, draft.maxError, "Maximum embedded vector error", true);
      } else {
        validateNonnegativeNumber(issues, draft.atol, "Absolute tolerance");
        validateNonnegativeNumber(issues, draft.rtol, "Relative tolerance");
        if (Number(draft.atol) === 0 && Number(draft.rtol) === 0) {
          issues.push({
            message: "At least one advanced tolerance must be positive.",
            severity: "error",
          });
        }
        validateStageAdaptiveController(issues, draft);
      }
    }
    validatePositiveNumber(issues, draft.demagInterval, "Demag interval", false, "time");
    if (!draft.pipelineNodeId) validatePositiveInteger(issues, draft.fieldEvery, "Field refresh", false);
    if (draft.timestepMode !== "auto" && draft.dt.trim()) {
      validatePositiveNumber(
        issues,
        draft.dt,
        draft.timestepMode === "fixed" ? "Fixed dt" : "Initial dt",
        true,
        "time",
      );
    }
  }
  for (const message of validateStageAutosaveDraft(draft.stageAutosave, "relax")) {
    issues.push({ message, severity: "error" });
  }
  return issues;
}

function stageOperationId(
  kind: StudyStageDraft["kind"],
): ActiveLaneOperationId | null {
  if (kind === "relax") return "study.relaxation";
  if (kind === "run") return "study.time_integration";
  if (kind === "eigenmodes") return "study.eigenmodes";
  if (kind === "frequency_response") return "study.frequency_response";
  if (kind === "fft_response") return "study.fft";
  return null;
}

function validateStageAdaptiveController(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
): void {
  const safety = Number(draft.safety);
  if (!draft.safety.trim() || !Number.isFinite(safety) || safety <= 0 || safety > 1) {
    issues.push({ message: "Safety must be finite and in (0, 1].", severity: "error" });
  }
  const growth = Number(draft.growthLimit);
  if (!draft.growthLimit.trim() || !Number.isFinite(growth) || growth <= 1) {
    issues.push({ message: "Growth limit must be finite and greater than one.", severity: "error" });
  }
  const shrink = Number(draft.shrinkLimit);
  if (!draft.shrinkLimit.trim() || !Number.isFinite(shrink) || shrink <= 0 || shrink >= 1) {
    issues.push({ message: "Shrink limit must be finite and in (0, 1).", severity: "error" });
  }
  validatePositiveNumber(issues, draft.maxSpinRotation, "Max spin rotation", false);
  validatePositiveNumber(issues, draft.normTolerance, "Norm tolerance", false);
}

function validateStageAdaptiveBounds(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
): void {
  const minimum = draftNumber(draft.dtMin, "time");
  const maximum = draftNumber(draft.dtMax, "time");
  if (
    draft.dtMin.trim() &&
    draft.dtMax.trim() &&
    Number.isFinite(minimum) &&
    Number.isFinite(maximum) &&
    maximum < minimum
  ) {
    issues.push({
      message: "Adaptive dt max must be greater than or equal to Adaptive dt min.",
      severity: "error",
    });
  }
  if (draft.dt.trim()) {
    const initial = draftNumber(draft.dt, "time");
    if (
      Number.isFinite(initial) &&
      Number.isFinite(minimum) &&
      Number.isFinite(maximum) &&
      (initial < minimum || initial > maximum)
    ) {
      issues.push({
        message: "Initial dt must lie between Adaptive dt min and Adaptive dt max.",
        severity: "error",
      });
    }
  }
}

function validateNonnegativeNumber(
  issues: StudyStageDraftValidation[],
  value: string,
  label: string,
): void {
  const parsed = Number(value);
  if (!value.trim() || !Number.isFinite(parsed) || parsed < 0) {
    issues.push({ message: `${label} must be finite and nonnegative.`, severity: "error" });
  }
}

function validateSpectralOptions(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
  calculationModes: readonly string[],
): void {
  validateSupportedText(
    issues,
    draft.calculationMode,
    calculationModes,
    "Calculation mode",
  );
  validateSupportedText(
    issues,
    draft.normalization,
    SUPPORTED_SPECTRAL_NORMALIZATIONS,
    "Normalization",
  );
  validateSupportedText(
    issues,
    draft.dampingPolicy,
    SUPPORTED_SPECTRAL_DAMPING_POLICIES,
    "Damping policy",
  );
  validateSupportedText(
    issues,
    draft.equilibriumSource,
    SUPPORTED_SPECTRAL_EQUILIBRIUM_SOURCES,
    "Equilibrium source",
  );
}

function validateSupportedText(
  issues: StudyStageDraftValidation[],
  value: string,
  supported: readonly string[],
  label: string,
): void {
  if (supported.includes(value)) return;
  issues.push({
    message: `${label} must be ${joinOptions(supported)}.`,
    severity: "error",
  });
}

function joinOptions(options: readonly string[]): string {
  if (options.length <= 1) return options[0] ?? "";
  if (options.length === 2) return `${options[0]} or ${options[1]}`;
  return `${options.slice(0, -1).join(", ")}, or ${
    options[options.length - 1]
  }`;
}

const RELAX_STOP_ALIASES = {
  max_steps: [],
  torque_tolerance_apm: ["torque_tolerance", "tol"],
  energy_tolerance_j: ["energy_tolerance"],
  max_relaxation_time_s: ["max_pseudotime_s", "max_physical_time_s"],
} as const;

const LEGACY_RELAX_TIMESTEP_FIELDS = ["dt", "max_error", "max_err", "dt_initial", "dt_min", "dt_max"] as const;
const PIPELINE_RELAX_INTEGRATOR_ALIASES = new Map([
  ["auto", "rk23"],
  ["bs23", "rk23"],
  ["dp54", "rk45"],
  ["rk32", "rk23"],
]);

export function isEditablePipelineStage(
  draft: StudyStageDraft | null | undefined,
): boolean {
  return Boolean(draft?.pipelineNodeId && draft.rawStage && (
    draft.kind === "run" || draft.kind === "relax" ||
    draft.kind === "eigenmodes" || draft.kind === "frequency_response"
  ));
}

function hasExplicitRelaxStop(payload: JsonRecord): boolean {
  // Physical and pseudotime limits are independent stop criteria too.
  const physicalTime = payload.max_physical_time_s;
  if ((typeof physicalTime === "number" || typeof physicalTime === "string") && Number(physicalTime) > 0) return true;
  return Object.entries(RELAX_STOP_ALIASES).some(([key, aliases]) =>
    [key, ...aliases].some((field) => {
      const value = payload[field];
      return (typeof value === "number" || typeof value === "string") && Number(value) > 0;
    }),
  );
}

export function createPipelinePhysicalStageDraft(
  payload: JsonRecord,
  kind: "run" | "relax",
  index: number,
): StudyStageDraft {
  if (kind === "run") return createStudyStageDraft({ ...payload, kind }, index);
  const explicitStop = hasExplicitRelaxStop(payload);
  const legacyMaxError = scalarText(payload.max_err, "").trim() ||
    scalarText(payload.max_error, "").trim();
  const fixedTimestep = scalarText(payload.fixed_timestep, "").trim() ||
    scalarText(payload.dt, "").trim();
  const integrator = (
    scalarText(payload.integrator, "").trim() || scalarText(payload.solver, "").trim()
  ).toLowerCase();
  const adaptive = payload.adaptive_timestep ?? (
    Number(legacyMaxError) > 0 ? {
      tolerance_mode: "max_error",
      atol: legacyMaxError,
      rtol: 0,
      dt_initial: payload.dt_initial,
      dt_min: payload.dt_min,
      dt_max: payload.dt_max,
    } : null
  );
  return createStudyStageDraft({
    ...payload,
    kind,
    fixed_timestep: adaptive && fixedTimestep.toLowerCase() === "auto"
      ? undefined
      : fixedTimestep || undefined,
    adaptive_timestep: adaptive,
    ...(integrator ? { integrator: PIPELINE_RELAX_INTEGRATOR_ALIASES.get(integrator) ?? integrator } : {}),
    ...(explicitStop ? {
      max_steps: Number(payload.max_steps) > 0 ? payload.max_steps : "",
      torque_tolerance_apm: payload.torque_tolerance_apm ?? payload.torque_tolerance ?? payload.tol ?? "",
    } : {}),
  }, index);
}

/** Apply the editor's delta to the canonical payload, retaining fields it cannot edit. */
function patchPipelineValue(raw: JsonValue | undefined, before: JsonValue | undefined, after: JsonValue): JsonValue {
  if (Array.isArray(raw) && Array.isArray(before) && Array.isArray(after) &&
      after.every((value) => typeof asRecord(value)?.quantity === "string")) {
    return after.map((value) => {
      const quantity = asRecord(value)?.quantity;
      const original = raw.find((item) => asRecord(item)?.quantity === quantity);
      const previous = before.find((item) => asRecord(item)?.quantity === quantity);
      return patchPipelineValue(original, previous, value);
    });
  }

  const previous = asRecord(before) as JsonObject | null;
  const updated = asRecord(after) as JsonObject | null;
  const original = asRecord(raw);
  if (!original || !previous || !updated) return structuredClone(after);
  const result = { ...original } as JsonObject;
  for (const key of new Set([...Object.keys(previous), ...Object.keys(updated)])) {
    if (JSON.stringify(previous[key]) === JSON.stringify(updated[key])) continue;
    if (updated[key] === undefined) delete result[key];
    else result[key] = patchPipelineValue(result[key], previous[key], updated[key]);
  }
  return result;
}

export function buildStudyPipelineStageMergePatch(
  draft: StudyStageDraft,
  baseRevision: number,
  scene: unknown,
): AuthoringTransactionRequest {
  if (!isEditablePipelineStage(draft) || draft.stageId !== draft.pipelineNodeId) {
    throw new Error("The canonical pipeline stage identity or kind cannot be edited here.");
  }
  const study = asRecord(asRecord(scene)?.study);
  const source = readStudyStageSource(study);
  if (source.kind !== "pipeline") {
    throw new Error(source.error ?? "The canonical Study pipeline is unavailable.");
  }
  const selected = source.entries.find((entry) => entry.queueId === draft.pipelineNodeId);
  if (!selected || selected.stageKind !== draft.kind ||
      selected.nodeEnabled !== draft.pipelineNodeEnabled ||
      selected.ancestorsEnabled !== draft.pipelineAncestorsEnabled ||
      JSON.stringify(selected.payload) !== JSON.stringify(draft.rawStage)) {
    throw new Error("The canonical stage changed while editing. Review the current stage before saving.");
  }

  const original = selected.payload as JsonObject;
  const baseline = draft.kind === "run" || draft.kind === "relax"
    ? createPipelinePhysicalStageDraft(original, draft.kind, 0)
    : createStudyStageDraft({ ...original, kind: draft.kind }, 0);
  const before = studyStageDraftToSceneStage({
    ...baseline,
    pipelineNodeId: draft.pipelineNodeId,
    stageId: draft.stageId,
  });
  const after = studyStageDraftToSceneStage(draft);
  for (const key of ["enabled", "entrypoint_kind", "kind", "stage_id"]) {
    delete before[key];
    delete after[key];
  }

  const payload = patchPipelineValue(original, before, after) as JsonObject;
  const changed = (key: string) => JSON.stringify(before[key]) !== JSON.stringify(after[key]);
  if (draft.kind === "relax") {
    const aliases = {
      ...RELAX_STOP_ALIASES,
      algorithm: ["relax_algorithm"],
      integrator: ["solver"],
    };
    for (const [key, legacy] of Object.entries(aliases)) {
      if (changed(key)) for (const alias of legacy) delete payload[alias];
    }
    if (changed("fixed_timestep") || changed("adaptive_timestep")) {
      for (const alias of LEGACY_RELAX_TIMESTEP_FIELDS) delete payload[alias];
      if (after.fixed_timestep === undefined) delete payload.fixed_timestep;
    }
    if (changed("demag_interval_s")) {
      const nested = asRecord(payload.field_refresh) as JsonObject | null;
      if (nested) {
        const { demag_interval_s: _interval, ...retained } = nested;
        if (Object.keys(retained).length > 0) payload.field_refresh = retained;
        else delete payload.field_refresh;
      }
    }
    if (baseline.algorithm === "llg_overdamped" && draft.algorithm !== "llg_overdamped") {
      for (const key of ["integrator", "solver", "fixed_timestep", "adaptive_timestep", "field_refresh", "demag_interval_s", "relax_alpha", ...LEGACY_RELAX_TIMESTEP_FIELDS]) {
        delete payload[key];
      }
    }
    if (!hasExplicitRelaxStop(original) && Object.keys(RELAX_STOP_ALIASES).some(changed)) {
      // The runtime applies its legacy pair of defaults only when every stop
      // criterion is absent. Preserve the remaining default on the first edit.
      for (const key of ["max_steps", "torque_tolerance_apm"]) {
        if (after[key] !== undefined) payload[key] = after[key];
      }
    }
  }

  const pipeline = study?.study_pipeline as JsonObject;
  const replacePayload = (values: JsonValue[]): JsonValue[] => values.map((value) => {
    const node = value as JsonObject;
    if (node.id === draft.pipelineNodeId) return {
      ...node,
      ...(draft.stageEnabled !== undefined && draft.stageEnabled !== selected.nodeEnabled
        ? { enabled: draft.stageEnabled } : {}),
      payload,
    };
    if ((node.node_kind === "group" || node.node_kind === "sweep") && Array.isArray(node.children)) {
      return { ...node, children: replacePayload(node.children) };
    }
    return node;
  });
  const currentVersion = typeof pipeline.version === "string" ? pipeline.version : undefined;
  const shouldUpgradeToV2 =
    payload.stage_magnetization_assignments !== undefined &&
    currentVersion !== "study_pipeline.v3";
  return {
    kind: "merge_patch",
    base_revision: baseRevision,
    merge_patch: { study: { study_pipeline: {
      ...pipeline,
      ...(shouldUpgradeToV2 ? { version: "study_pipeline.v2" } : {}),
      nodes: replacePayload(pipeline.nodes as JsonValue[]),
    } } },
  };
}

export interface StudyPipelineSweepPatchInput {
  id: string;
  label?: string;
  enabled?: boolean;
  axes?: readonly StudyPipelineSweepAxisSnapshot[];
  combinator?: StudyPipelineSweepCombinator;
  state_policy?: StudyPipelineSweepStatePolicy;
  invalidation_scope?: StudyPipelineSweepInvalidationScope | null;
  field_retention?: StudyPipelineModalFieldRetentionPolicy;
  adaptive_bisection?: StudyPipelineAdaptiveBisectionPolicy | null;
  compute_routing?: StudyPipelineSweepComputeRouting | null;
}

function serializeSweepAxisForPipeline(axis: StudyPipelineSweepAxisSnapshot): JsonObject {
  const generator: JsonObject =
    axis.generator.kind === "linspace"
      ? {
          kind: "linspace",
          start_si: axis.generator.start_si,
          stop_si: axis.generator.stop_si,
          count: axis.generator.count,
        }
      : axis.generator.kind === "logspace"
        ? {
            kind: "logspace",
            start_si: axis.generator.start_si,
            stop_si: axis.generator.stop_si,
            count: axis.generator.count,
          }
        : axis.generator.kind === "symmetric_loop"
          ? {
              kind: "symmetric_loop",
              peak_si: axis.generator.peak_si,
              points_per_branch: axis.generator.points_per_branch,
            }
          : {
              kind: "explicit_list",
              values_si: [...axis.generator.values_si],
            };
  return {
    name: axis.name,
    target_path: axis.target_path,
    ...(axis.expression ? { expression: axis.expression } : {}),
    generator,
    si_unit: axis.si_unit,
    ...(axis.display_unit
      ? { display_unit: normalizeWireDisplayUnit(axis.display_unit) }
      : {}),
    values_si: [...axis.values_si],
  };
}

function serializeSweepStatePolicyForPipeline(
  policy: StudyPipelineSweepStatePolicy,
): JsonObject {
  if (policy.kind === "independent") {
    return {
      kind: "independent",
      seed: policy.seed ?? { kind: "authored_initial_state" },
    };
  }
  if (policy.kind === "continuation") {
    return {
      kind: "continuation",
      carry_ports: (policy.carry_ports ?? []).map((p) => ({ ...p })),
      ...(policy.rollback_supervisor
        ? { rollback_supervisor: policy.rollback_supervisor as JsonObject }
        : {}),
    };
  }
  return {
    kind: "pipelined_continuation",
    carry_ports: (policy.carry_ports ?? []).map((p) => ({ ...p })),
    ...(policy.rollback_supervisor
      ? { rollback_supervisor: policy.rollback_supervisor as JsonObject }
      : {}),
    sequential_prefix_until_stage_id: policy.sequential_prefix_until_stage_id,
  };
}

function serializeFieldRetentionForPipeline(
  retention: StudyPipelineModalFieldRetentionPolicy,
): JsonObject {
  const out: JsonObject = {
    policy: retention.policy,
    store_equilibrium_m: retention.store_equilibrium_m,
  };
  if (retention.policy === "top_modes" && retention.top_k != null) {
    out.top_k = retention.top_k;
  }
  if (retention.policy === "stride" && retention.stride != null) {
    out.stride = retention.stride;
  }
  return out;
}

function serializeAdaptiveBisectionForPipeline(
  bisection: StudyPipelineAdaptiveBisectionPolicy,
): JsonObject {
  return {
    enabled: bisection.enabled,
    max_depth: bisection.max_depth,
    max_additional_cases: bisection.max_additional_cases,
    ...(bisection.min_step_si != null ? { min_step_si: bisection.min_step_si } : {}),
    overlap_trigger_threshold: bisection.overlap_trigger_threshold,
    equilibrium_jump_trigger: bisection.equilibrium_jump_trigger,
    ...(bisection.soft_mode_frequency_hz != null
      ? { soft_mode_frequency_hz: bisection.soft_mode_frequency_hz }
      : {}),
    holonomy_trigger: bisection.holonomy_trigger,
  };
}

function serializeComputeRoutingForPipeline(
  routing: StudyPipelineSweepComputeRouting,
): JsonObject {
  const routes = routing.stage_kind_routes ?? {};
  return {
    default: routing.default,
    ...(Object.keys(routes).length > 0 ? { stage_kind_routes: { ...routes } } : {}),
    ...(routing.max_workers != null ? { max_workers: routing.max_workers } : {}),
  };
}

/**
 * Patches a `SweepLoopNode` inside canonical `study.study_pipeline` via
 * `AuthoringTransactionRequest` (`merge_patch`), always retaining/upgrading
 * `version: "study_pipeline.v3"`.
 */
export function buildStudyPipelineSweepMergePatch(
  update: StudyPipelineSweepPatchInput,
  baseRevision: number,
  scene: unknown,
): AuthoringTransactionRequest {
  const study = asRecord(asRecord(scene)?.study);
  const source = readStudyStageSource(study);
  if (source.kind !== "pipeline") {
    throw new Error(source.error ?? "The canonical Study pipeline is unavailable.");
  }
  const pipeline = study?.study_pipeline as JsonObject;
  if (!Array.isArray(pipeline?.nodes)) {
    throw new Error("The canonical Study pipeline nodes list is unavailable.");
  }

  let matched = false;
  const patchNodes = (values: JsonValue[]): JsonValue[] =>
    values.map((value) => {
      const node = value as JsonObject;
      if (node.node_kind === "sweep" && node.id === update.id) {
        matched = true;
        const next: JsonObject = {
          ...node,
          ...(update.label !== undefined ? { label: update.label } : {}),
          ...(update.enabled !== undefined ? { enabled: update.enabled } : {}),
          ...(update.axes !== undefined
            ? { axes: update.axes.map(serializeSweepAxisForPipeline) }
            : {}),
          ...(update.combinator !== undefined ? { combinator: update.combinator } : {}),
          ...(update.state_policy !== undefined
            ? { state_policy: serializeSweepStatePolicyForPipeline(update.state_policy) }
            : {}),
          ...(update.field_retention !== undefined
            ? { field_retention: serializeFieldRetentionForPipeline(update.field_retention) }
            : {}),
        };
        if (update.invalidation_scope !== undefined) {
          if (update.invalidation_scope === null) delete next.invalidation_scope;
          else next.invalidation_scope = update.invalidation_scope;
        }
        if (update.adaptive_bisection !== undefined) {
          if (update.adaptive_bisection === null) delete next.adaptive_bisection;
          else next.adaptive_bisection = serializeAdaptiveBisectionForPipeline(update.adaptive_bisection);
        }
        if (update.compute_routing !== undefined) {
          if (update.compute_routing === null) delete next.compute_routing;
          else next.compute_routing = serializeComputeRoutingForPipeline(update.compute_routing);
        }
        return next;
      }
      if ((node.node_kind === "group" || node.node_kind === "sweep") && Array.isArray(node.children)) {
        return { ...node, children: patchNodes(node.children) };
      }
      return node;
    });

  const nextNodes = patchNodes(pipeline.nodes as JsonValue[]);
  if (!matched) {
    throw new Error(`Sweep loop node '${update.id}' was not found in study_pipeline.`);
  }

  return {
    kind: "merge_patch",
    base_revision: baseRevision,
    merge_patch: {
      study: {
        study_pipeline: {
          ...pipeline,
          version: "study_pipeline.v3",
          nodes: nextNodes,
        },
      },
    },
  };
}

export function buildStudyStagesMergePatch(
  stages: readonly StudyStageDraft[],
  baseRevision?: number | null,
  scene?: unknown,
): AuthoringTransactionRequest {
  const study = asRecord(asRecord(scene)?.study);
  const source = readStudyStageSource(study);
  if (source.kind !== "flat" || stages.some((stage) => stage.pipelineNodeId)) {
    throw new Error("Editing a canonical pipeline through the flat-stage editor is not supported; no dormant stages were written.");
  }
  const persisted = new Map(source.entries.map(({ payload }, index) => {
    const draft = createStudyStageDraft(payload, index);
    return [draft.stageId, { draft, payload: payload as JsonObject }];
  }));
  const hasLocalEdits = stages.some((draft) => {
    if (
      draft.kind !== "run" &&
      draft.kind !== "relax" &&
      draft.kind !== "hysteresis"
    ) {
      return false;
    }
    const original = persisted.get(draft.stageId)?.draft;
    return JSON.stringify(original?.stageMagnetizationAssignments) !== JSON.stringify(draft.stageMagnetizationAssignments)
      || original?.stageEnabled !== draft.stageEnabled;
  });
  return {
    kind: "merge_patch",
    ...(baseRevision === undefined || baseRevision === null
      ? {}
      : { base_revision: baseRevision }),
    merge_patch: {
      study: {
        stages: stages.map((draft) => {
          const after = studyStageDraftToSceneStage(draft);
          const original = hasLocalEdits ? persisted.get(draft.stageId) : undefined;
          if (!original || original.draft.kind !== draft.kind ||
              (draft.kind !== "run" && draft.kind !== "relax")) return after;
          const before = studyStageDraftToSceneStage(original.draft);
          const {
            stage_magnetization_assignments: _previousTexture, enabled: _previousEnabled, ...previous
          } = before;
          const { stage_magnetization_assignments: texture, enabled, ...next } = after;
          if (JSON.stringify(previous) !== JSON.stringify(next)) return after;
          const payload: JsonObject = { ...original.payload, stage_id: after.stage_id };
          if (texture === undefined) delete payload.stage_magnetization_assignments;
          else payload.stage_magnetization_assignments = texture;
          if (enabled === undefined) delete payload.enabled;
          else payload.enabled = enabled;
          return payload;
        }),
      },
    },
  };
}

function validatePositiveNumber(
  issues: StudyStageDraftValidation[],
  value: string,
  label: string,
  required: boolean,
  dimension: QuantityDimension = "dimensionless",
  allowZero = false,
): void {
  const trimmed = value.trim();
  if (!trimmed) {
    if (required) {
      issues.push({ message: `${label} is required.`, severity: "error" });
    }
    return;
  }
  const parsed = draftNumber(trimmed, dimension);
  if (!Number.isFinite(parsed) || parsed < 0 || (!allowZero && parsed === 0)) {
    issues.push({
      message: `${label} must be a ${allowZero ? "nonnegative" : "positive"} finite number.`,
      severity: "error",
    });
  }
}

function validateSignedNumber(
  issues: StudyStageDraftValidation[],
  value: string,
  label: string,
  required: boolean,
): void {
  const trimmed = value.trim();
  if (!trimmed) {
    if (required) {
      issues.push({ message: `${label} is required.`, severity: "error" });
    }
    return;
  }
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed)) {
    issues.push({
      message: `${label} must be a finite number.`,
      severity: "error",
    });
  }
}

function validateFiniteNumber(
  issues: StudyStageDraftValidation[],
  value: string,
  label: string,
  required: boolean,
): void {
  const trimmed = value.trim();
  if (!trimmed) {
    if (required) {
      issues.push({ message: `${label} is required.`, severity: "error" });
    }
    return;
  }
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed)) {
    issues.push({
      message: `${label} must be a finite number.`,
      severity: "error",
    });
  }
}

function validateDeviceTarget(
  issues: StudyStageDraftValidation[],
  value: string,
): void {
  if (!isSupportedDeviceTarget(value.trim().toLowerCase())) {
    issues.push({
      message: "Device must be cpu, gpu, cuda, cuda:<index>, or auto.",
      severity: "error",
    });
  }
}

function isSupportedDeviceTarget(value: string): boolean {
  if (value === "cpu" || value === "gpu" || value === "cuda" || value === "auto") {
    return true;
  }
  const index = value.startsWith("cuda:") ? value.slice("cuda:".length) : "";
  return index.length > 0 && /^[0-9]+$/.test(index);
}

function validateJsonArray(
  issues: StudyStageDraftValidation[],
  value: string,
  label: string,
  validateItem?: (
    issues: StudyStageDraftValidation[],
    item: unknown,
    index: number,
  ) => void,
): void {
  try {
    const parsed = JSON.parse(value) as unknown;
    if (!Array.isArray(parsed)) {
      issues.push({ message: `${label} must be a valid JSON array.`, severity: "error" });
      return;
    }
    parsed.forEach((item, index) => validateItem?.(issues, item, index));
  } catch {
    issues.push({ message: `${label} must be a valid JSON array.`, severity: "error" });
  }
}

function validateJsonObject(
  issues: StudyStageDraftValidation[],
  value: string,
  label: string,
): void {
  try {
    const parsed = JSON.parse(value) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      issues.push({
        message: `${label} must be a valid JSON object.`,
        severity: "error",
      });
    }
  } catch {
    issues.push({
      message: `${label} must be a valid JSON object.`,
      severity: "error",
    });
  }
}

function validateHysteresisStorageAcknowledgement(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
): void {
  const storage = parseJsonObjectForValidation(draft.storagePolicy);
  const magnetization =
    typeof storage?.magnetization === "string" ? storage.magnetization : null;
  if (
    magnetization === "every_step" &&
    !draft.storageEstimateAcknowledged
  ) {
    issues.push({
      message: "Every-step magnetization storage requires storage estimate acknowledgement.",
      severity: "error",
    });
  }
}

function validateHysteresisStoragePolicy(
  issues: StudyStageDraftValidation[],
  value: string,
): void {
  const storage = parseJsonObjectForValidation(value);
  if (!storage) return;

  const magnetization = stringObjectValue(storage.magnetization).trim();
  if (!magnetization) {
    issues.push({
      message: "Storage policy magnetization is required.",
      severity: "error",
    });
  } else if (!SUPPORTED_HYSTERESIS_STORAGE_MAGNETIZATION.has(magnetization)) {
    issues.push({
      message: "Storage policy magnetization must be none, selected, every_n, every_step, or key_events.",
      severity: "error",
    });
  }

  const everyN = finiteObjectNumber(storage.every_n ?? storage.everyN);
  if (everyN !== null && (!Number.isInteger(everyN) || everyN < 0)) {
    issues.push({
      message: "Storage policy every_n must be a non-negative integer.",
      severity: "error",
    });
  }
  if (
    (magnetization === "selected" || magnetization === "every_n") &&
    (everyN === null || everyN <= 0)
  ) {
    issues.push({
      message: "Storage policy every_n must be positive when magnetization is selected or every_n.",
      severity: "error",
    });
  }

  const threshold = finiteObjectNumber(
    storage.key_event_threshold_dm ?? storage.keyEventThresholdDm,
  );
  if (threshold !== null && threshold <= 0) {
    issues.push({
      message: "Storage policy key_event_threshold_dm must be a positive finite number.",
      severity: "error",
    });
  }
}

function validateHysteresisSaturationProbe(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
): void {
  if (!draft.saturationMode.trim()) {
    issues.push({
      message: "Saturation mode is required.",
      severity: "error",
    });
  }
  const thresholds = strictFiniteNumberList(draft.saturationThresholds);
  if (thresholds === null || thresholds.length !== 2) {
    issues.push({
      message: "Saturation thresholds must contain susceptibility and transverse thresholds.",
      severity: "error",
    });
    return;
  }
  const [susceptibility, transverse] = thresholds;
  if (susceptibility === undefined || susceptibility <= 0) {
    issues.push({
      message: "Saturation susceptibility threshold must be a positive finite number.",
      severity: "error",
    });
  }
  if (transverse === undefined || transverse <= 0) {
    issues.push({
      message: "Saturation transverse threshold must be a positive finite number.",
      severity: "error",
    });
  }
}

function validateHysteresisOrientation(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
): void {
  if (draft.orientationMode === "preset") {
    const preset = draft.customDirection.trim();
    if (!preset) {
      issues.push({
        message: "Orientation preset is required.",
        severity: "error",
      });
      return;
    }
    if (!SUPPORTED_HYSTERESIS_ORIENTATION_PRESETS.has(preset)) {
      issues.push({
        message: `Orientation preset must be ${supportedSetMessage(SUPPORTED_HYSTERESIS_ORIENTATION_PRESETS)}.`,
        severity: "error",
      });
    }
    return;
  }
  if (draft.orientationMode === "sample") {
    validateFiniteNumber(issues, draft.thetaDeg, "Theta", true);
    validateFiniteNumber(issues, draft.phiDeg, "Phi", true);
    return;
  }
  if (draft.orientationMode === "global") {
    validateRequiredVector3(issues, draft.customDirection, "Orientation vector");
    const vector = optionalVector3(draft.customDirection);
    if (vector && isZeroVector3(vector)) {
      issues.push({
        message: "Orientation vector must not be the zero vector.",
        severity: "error",
      });
    }
    return;
  }
  issues.push({
    message: "Orientation mode is required.",
    severity: "error",
  });
}

function validateHysteresisInitialState(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
): void {
  if (draft.initialStatePolicy !== "checkpoint") return;
  if (!draft.initialStateRef.trim()) {
    issues.push({
      message: "Initial state ref is required for checkpoint starts.",
      severity: "error",
    });
  }
}

function validateHysteresisMeasurementAxis(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
): void {
  const axis = draft.measurementAxis.trim();
  if (!axis) {
    issues.push({
      message: "Measurement axis is required.",
      severity: "error",
    });
    return;
  }
  if (!SUPPORTED_HYSTERESIS_MEASUREMENT_AXES.has(axis)) {
    issues.push({
      message: `Measurement axis must be ${supportedSetMessage(SUPPORTED_HYSTERESIS_MEASUREMENT_AXES)}.`,
      severity: "error",
    });
    return;
  }
  if (axis !== "custom") return;

  if (!draft.measurementAxisCustomVector.trim()) {
    issues.push({
      message: "Custom measurement axis vector is required.",
      severity: "error",
    });
    return;
  }
  validateRequiredVector3(
    issues,
    draft.measurementAxisCustomVector,
    "Custom measurement axis vector",
  );
  const vector = optionalVector3(draft.measurementAxisCustomVector);
  if (vector && isZeroVector3(vector)) {
    issues.push({
      message: "Custom measurement axis vector must not be the zero vector.",
      severity: "error",
    });
  }
}

function validateSimpleHysteresisFieldSchedule(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
): void {
  if (draft.fieldScheduleMode === "piecewise" || draft.fieldScheduleMode === "auto") return;
  if (draft.fieldScheduleMode === "auto") return;
  const fieldMin = finiteObjectNumber(draft.fieldMinMt);
  const fieldMax = finiteObjectNumber(draft.fieldMaxMt);
  const fieldStep = finiteObjectNumber(draft.fieldStepMt);
  if (fieldMin === null || fieldMax === null || fieldStep === null || fieldStep <= 0) {
    return;
  }
  if (sameFieldValue(fieldMin, fieldMax)) {
    issues.push({
      message: "Minimum field and maximum field must differ.",
      severity: "error",
    });
    return;
  }
  if (fieldMax < fieldMin) {
    issues.push({
      message: "Maximum field must be greater than minimum field.",
      severity: "error",
    });
    return;
  }

  const pointCount = estimateSimpleHysteresisFieldPointCount(
    fieldMin,
    fieldMax,
    fieldStep,
    draft.protocolKind,
  );
  if (pointCount > MAX_HYSTERESIS_AUTHORING_FIELD_POINTS) {
    issues.push({
      message: `Simple field schedule has ${pointCount} points; reduce the range, increase the step, or use explicit piecewise segments.`,
      severity: "error",
    });
  }
}

function estimateSimpleHysteresisFieldPointCount(
  fieldMin: number,
  fieldMax: number,
  fieldStep: number,
  protocolKind: string,
): number {
  const descending = estimateFieldSegmentPointCount(fieldMax, fieldMin, fieldStep);
  const ascending = estimateFieldSegmentPointCount(fieldMin, fieldMax, fieldStep);
  if (protocolKind === "virgin_curve") {
    return estimateFieldSegmentPointCount(0, fieldMax, fieldStep);
  }
  if (protocolKind === "virgin_then_major_loop") {
    return (
      estimateFieldSegmentPointCount(0, fieldMax, fieldStep) +
      Math.max(0, descending - 1) +
      Math.max(0, ascending - 1)
    );
  }
  if (protocolKind === "major_loop" || protocolKind === "major_with_minor_loops") {
    return descending + Math.max(0, ascending - 1);
  }
  return ascending;
}

function estimateFieldSegmentPointCount(
  start: number,
  stop: number,
  step: number,
): number {
  if (sameFieldValue(start, stop)) return 1;
  const span = Math.abs(stop - start);
  return Math.floor(Math.max(0, (span - 1e-9) / step)) + 2;
}

function parseJsonObjectForValidation(value: string): JsonRecord | null {
  try {
    const parsed = JSON.parse(value) as unknown;
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as JsonRecord)
      : null;
  } catch {
    return null;
  }
}

function validateSettleStep(
  issues: StudyStageDraftValidation[],
  item: unknown,
  index: number,
): void {
  const step = asRecord(item);
  const label = `Settle step ${index + 1}`;
  if (!step) {
    issues.push({ message: `${label} must be a JSON object.`, severity: "error" });
    return;
  }

  const kind = stringObjectValue(step.kind).trim();
  const method = stringObjectValue(step.method).trim();
  if (!kind) {
    issues.push({ message: `${label} requires kind.`, severity: "error" });
  } else if (!SUPPORTED_SETTLE_STEP_KINDS.has(kind)) {
    issues.push({
      message: `${label} kind must be relax, minimize, or dynamics_settle.`,
      severity: "error",
    });
  }
  if (!method) {
    issues.push({ message: `${label} requires method.`, severity: "error" });
  } else if (!SUPPORTED_SETTLE_METHODS_BY_KIND[kind]?.has(method)) {
    issues.push({
      message: `${label} method is not supported for ${kind || "this kind"}.`,
      severity: "error",
    });
  }

  const maxSteps = finiteObjectNumber(step.max_steps ?? step.maxSteps);
  if (maxSteps === null || !Number.isInteger(maxSteps) || maxSteps <= 0) {
    issues.push({
      message: `${label} max_steps must be a positive integer.`,
      severity: "error",
    });
  }

  if (kind === "relax") {
    validatePositiveObjectNumber(issues, step.alpha, `${label} alpha`);
    validatePositiveObjectNumber(
      issues,
      step.torque_tolerance ?? step.torqueTolerance,
      `${label} torque_tolerance`,
    );
  } else if (kind === "minimize") {
    const torqueRaw = step.torque_tolerance ?? step.torqueTolerance;
    const energyRaw = step.energy_tolerance ?? step.energyTolerance;
    const hasTorque =
      torqueRaw !== undefined &&
      torqueRaw !== null &&
      String(torqueRaw).trim() !== "";
    const hasEnergy =
      energyRaw !== undefined &&
      energyRaw !== null &&
      String(energyRaw).trim() !== "";
    if (!hasTorque && !hasEnergy) {
      issues.push({
        message: `${label} requires torque_tolerance or energy_tolerance.`,
        severity: "error",
      });
    }
    if (hasTorque) {
      validatePositiveObjectNumber(
        issues,
        torqueRaw,
        `${label} torque_tolerance`,
      );
    }
    if (hasEnergy) {
      validatePositiveObjectNumber(
        issues,
        energyRaw,
        `${label} energy_tolerance`,
      );
    }
  } else if (kind === "dynamics_settle") {
    validatePositiveObjectNumber(issues, step.damping, `${label} damping`);
  }

  const policy = stringObjectValue(
    step.on_non_convergence ?? step.onNonConvergence,
  ).trim();
  if (!policy) {
    issues.push({
      message: `${label} requires on_non_convergence.`,
      severity: "error",
    });
  } else if (!SUPPORTED_SETTLE_NON_CONVERGENCE_POLICIES.has(policy)) {
    issues.push({
      message: `${label} on_non_convergence must be continue_with_warning, stop_stage, run_next_algorithm, or retry_with_smaller_dt.`,
      severity: "error",
    });
  }
  validateSettleRetryPolicy(issues, step, label, policy);
  validateSettleTimesteps(issues, step, label);
}

function validateSettleBranch(
  issues: StudyStageDraftValidation[],
  item: unknown,
  index: number,
): void {
  const branch = asRecord(item);
  const label = `Settle branch ${index + 1}`;
  if (!branch) {
    issues.push({ message: `${label} must be a JSON object.`, severity: "error" });
    return;
  }
  if (!stringObjectValue(branch.when).trim()) {
    issues.push({ message: `${label} requires when.`, severity: "error" });
  }
  validateSettleStep(issues, branch.run, index);
}

function validateSettlePipelineSemantics(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
): void {
  const steps = parseSettleStepDrafts(draft.settleSteps);
  if (steps.length === 0) return;
  if (draft.settlePipelineMode === "sequence") {
    steps.forEach((step, index) => {
      if (
        step.onNonConvergence === "run_next_algorithm" &&
        index === steps.length - 1
      ) {
        issues.push({
          message: `Settle step ${index + 1} run_next_algorithm requires a following step.`,
          severity: "error",
        });
      }
    });
    return;
  }

  const defaultStep = steps[0];
  if (
    defaultStep?.onNonConvergence === "run_next_algorithm" &&
    !settleBranchesContainFallback(draft.settleBranches)
  ) {
    issues.push({
      message: "Settle tree run_next_algorithm requires a non_converged fallback branch.",
      severity: "error",
    });
  }
}

function validateSettleAppliesToSemantics(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
): void {
  const availableRoles = availableHysteresisAppliesToRoles(draft);
  const availableBranchIds = availableHysteresisBranchIds(draft);
  validateStepAppliesToList(
    issues,
    parseSettleStepRecords(draft.settleSteps),
    "Settle step",
    availableRoles,
    availableBranchIds,
  );
  validateBranchAppliesToList(
    issues,
    draft.settleBranches,
    availableRoles,
    availableBranchIds,
  );
}

function validateStepAppliesToList(
  issues: StudyStageDraftValidation[],
  steps: JsonRecord[],
  labelPrefix: string,
  availableRoles: Set<string>,
  availableBranchIds: Set<string>,
): void {
  steps.forEach((step, index) => {
    validateAppliesToValue(
      issues,
      step.applies_to ?? step.appliesTo,
      `${labelPrefix} ${index + 1}`,
      availableRoles,
      availableBranchIds,
    );
  });
}

function validateBranchAppliesToList(
  issues: StudyStageDraftValidation[],
  value: string,
  availableRoles: Set<string>,
  availableBranchIds: Set<string>,
): void {
  try {
    const parsed = JSON.parse(value || "[]") as unknown;
    if (!Array.isArray(parsed)) return;
    parsed.forEach((item, index) => {
      const branch = asRecord(item);
      const run = asRecord(branch?.run);
      if (!run) return;
      validateAppliesToValue(
        issues,
        run.applies_to ?? run.appliesTo,
        `Settle branch ${index + 1} run`,
        availableRoles,
        availableBranchIds,
      );
    });
  } catch {
    // validateJsonArray owns malformed JSON errors.
  }
}

function validateAppliesToValue(
  issues: StudyStageDraftValidation[],
  value: unknown,
  label: string,
  availableRoles: Set<string>,
  availableBranchIds: Set<string>,
): void {
  if (value === null || value === undefined || value === "") return;
  if (Array.isArray(value)) {
    if (value.length === 0) {
      issues.push({
        message: `${label} applies_to must not be empty.`,
        severity: "error",
      });
      return;
    }
    value.forEach((item) =>
      validateAppliesToValue(issues, item, label, availableRoles, availableBranchIds),
    );
    return;
  }
  if (typeof value === "string") {
    validateAppliesToRole(issues, value, label, availableRoles);
    return;
  }
  const selector = asRecord(value);
  if (!selector) {
    issues.push({
      message: `${label} applies_to must be a role, selector object, or array.`,
      severity: "error",
    });
    return;
  }
  const kind = stringObjectValue(selector.kind ?? selector.type).trim();
  if (kind === "branch_id") {
    const branchId = stringObjectValue(
      selector.branch_id ?? selector.branchId,
    ).trim();
    if (!branchId) {
      issues.push({
        message: `${label} applies_to branch_id selector requires branch_id.`,
        severity: "error",
      });
    } else if (!availableBranchIds.has(branchId)) {
      issues.push({
        message: `${label} applies_to branch_id '${branchId}' does not exist for this hysteresis protocol.`,
        severity: "error",
      });
    }
    return;
  }
  if (kind === "point_selector") {
    if (!asRecord(selector.selector)) {
      issues.push({
        message: `${label} applies_to point_selector requires selector object.`,
        severity: "error",
      });
    }
    return;
  }
  if (kind === "role") {
    validateAppliesToRole(
      issues,
      stringObjectValue(selector.role).trim(),
      label,
      availableRoles,
    );
    return;
  }
  issues.push({
    message: `${label} applies_to selector kind must be branch_id, point_selector, or role.`,
    severity: "error",
  });
}

function validateAppliesToRole(
  issues: StudyStageDraftValidation[],
  role: string,
  label: string,
  availableRoles: Set<string>,
): void {
  const normalized = role.trim();
  if (!normalized) {
    issues.push({ message: `${label} applies_to role is required.`, severity: "error" });
  } else if (normalized === "branch_id" || normalized === "point_selector") {
    issues.push({
      message: `${label} applies_to '${normalized}' requires a selector object.`,
      severity: "error",
    });
  } else if (!availableRoles.has(normalized)) {
    issues.push({
      message: `${label} applies_to role '${normalized}' does not exist for this hysteresis protocol.`,
      severity: "error",
    });
  }
}

function availableHysteresisAppliesToRoles(draft: StudyStageDraft): Set<string> {
  const roles = new Set(["all_points", "key_events", "key_events_only"]);
  if (draft.initialStatePolicy && draft.initialStatePolicy !== "as_authored") {
    roles.add("preparation");
  }
  if (draft.saturationMode && draft.saturationMode !== "none") {
    roles.add("saturation_probe");
  }
  if (
    draft.protocolKind === "major_loop" ||
    draft.protocolKind === "major_with_minor_loops" ||
    draft.protocolKind === "virgin_then_major_loop"
  ) {
    roles.add("major");
  }
  if (
    draft.protocolKind === "virgin_curve" ||
    draft.protocolKind === "virgin_then_major_loop"
  ) {
    roles.add("virgin");
  }
  if (
    draft.protocolKind === "major_with_minor_loops" &&
    draft.minorLoops.trim() &&
    draft.minorLoops.trim() !== "[]"
  ) {
    roles.add("minor");
  }
  return roles;
}

function availableHysteresisBranchIds(draft: StudyStageDraft): Set<string> {
  const branchIds = new Set<string>();
  if (
    draft.protocolKind === "major_loop" ||
    draft.protocolKind === "major_with_minor_loops" ||
    draft.protocolKind === "virgin_then_major_loop"
  ) {
    branchIds.add("descending");
    branchIds.add("ascending");
  }
  if (
    draft.protocolKind === "virgin_curve" ||
    draft.protocolKind === "virgin_then_major_loop"
  ) {
    branchIds.add("virgin");
  }
  return branchIds;
}

function validateSettleRetryPolicy(
  issues: StudyStageDraftValidation[],
  step: JsonRecord,
  label: string,
  policy: string,
): void {
  const retryScale = finiteObjectNumber(
    step.retry_timestep_scale ?? step.retryTimestepScale,
  );
  const retryAttempts = finiteObjectNumber(
    step.retry_max_attempts ?? step.retryMaxAttempts,
  );
  if (retryScale !== null && (retryScale <= 0 || retryScale >= 1)) {
    issues.push({
      message: `${label} Retry scale must be positive and smaller than 1.`,
      severity: "error",
    });
  }
  if (
    retryAttempts !== null &&
    (!Number.isInteger(retryAttempts) || retryAttempts <= 0)
  ) {
    issues.push({
      message: `${label} retry_max_attempts must be a positive integer.`,
      severity: "error",
    });
  }
  if (policy === "retry_with_smaller_dt" && retryScale === null) {
    issues.push({
      message: `${label} retry with smaller timestep requires a Retry scale.`,
      severity: "error",
    });
  }
}

function validateSettleTimesteps(
  issues: StudyStageDraftValidation[],
  step: JsonRecord,
  label: string,
): void {
  const timestep = finiteObjectNumber(
    step.timestep_s ?? step.timestep ?? step.dt,
  );
  const minTimestep = finiteObjectNumber(
    step.timestep_min_s ?? step.dt_min ?? step.dtMin,
  );
  if (timestep !== null && timestep <= 0) {
    issues.push({
      message: `${label} Timestep must be a positive finite number.`,
      severity: "error",
    });
  }
  if (minTimestep !== null && minTimestep <= 0) {
    issues.push({
      message: `${label} Minimum timestep must be a positive finite number.`,
      severity: "error",
    });
  }
  if (timestep !== null && minTimestep !== null && minTimestep > timestep) {
    issues.push({
      message: `${label} Minimum timestep must be smaller than or equal to Timestep.`,
      severity: "error",
    });
  }
  validatePositiveObjectNumber(
    issues,
    step.max_pseudotime_s ?? step.maxPseudotimeS,
    `${label} max_pseudotime_s`,
    false,
  );
  validatePositiveObjectNumber(
    issues,
    step.max_physical_time_s ?? step.maxPhysicalTimeS,
    `${label} max_physical_time_s`,
    false,
  );
}

function validatePositiveObjectNumber(
  issues: StudyStageDraftValidation[],
  value: unknown,
  label: string,
  required = true,
): void {
  const parsed = finiteObjectNumber(value);
  if (parsed === null) {
    if (required) {
      issues.push({ message: `${label} must be a positive finite number.`, severity: "error" });
    }
    return;
  }
  if (parsed <= 0) {
    issues.push({ message: `${label} must be a positive finite number.`, severity: "error" });
  }
}

interface SettleStepDraft {
  onNonConvergence: string;
}

function parseSettleStepDrafts(value: string): SettleStepDraft[] {
  try {
    const parsed = JSON.parse(value) as unknown;
    if (!Array.isArray(parsed)) return [];
    const steps: SettleStepDraft[] = [];
    for (const item of parsed) {
      const step = asRecord(item);
      if (!step) continue;
      steps.push({
        onNonConvergence: stringObjectValue(
          step.on_non_convergence ?? step.onNonConvergence,
        ).trim(),
      });
    }
    return steps;
  } catch {
    return [];
  }
}

function parseSettleStepRecords(value: string): JsonRecord[] {
  try {
    const parsed = JSON.parse(value) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed.flatMap((item) => {
      const step = asRecord(item);
      return step ? [step] : [];
    });
  } catch {
    return [];
  }
}

function settleBranchesContainFallback(value: string): boolean {
  try {
    const parsed = JSON.parse(value) as unknown;
    if (!Array.isArray(parsed)) return false;
    return parsed.some((item) => {
      const branch = asRecord(item);
      const when = stringObjectValue(branch?.when).trim();
      return (
        when === "non_converged" ||
        when === "fallback" ||
        when === "run_next_algorithm"
      );
    });
  } catch {
    return false;
  }
}

function stringObjectValue(value: unknown): string {
  return typeof value === "string" || typeof value === "number"
    ? String(value)
    : "";
}

function validateMinorLoop(
  issues: StudyStageDraftValidation[],
  item: unknown,
  index: number,
): void {
  const loop = asRecord(item);
  const label = `Minor loop ${index + 1}`;
  if (!loop) {
    issues.push({ message: `${label} must be a JSON object.`, severity: "error" });
    return;
  }

  const reversal = finiteObjectNumber(loop.reversal_mT ?? loop.reversalMt ?? loop.reversalField);
  const returnField = finiteObjectNumber(loop.return_mT ?? loop.returnMt ?? loop.returnField);
  if (reversal === null) {
    issues.push({
      message: `${label} reversal_mT must be a finite number.`,
      severity: "error",
    });
  }
  if (returnField === null) {
    issues.push({
      message: `${label} return_mT must be a finite number.`,
      severity: "error",
    });
  }
  if (
    reversal !== null &&
    returnField !== null &&
    sameFieldValue(reversal, returnField)
  ) {
    issues.push({
      message: `${label} reversal_mT and return_mT must differ.`,
      severity: "error",
    });
  }
}

function validateMinorLoopEnvelope(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
): void {
  const loops = parseMinorLoopDrafts(draft.minorLoops);
  if (loops.length === 0) return;
  if (draft.protocolKind !== "major_with_minor_loops") {
    issues.push({
      message: "Minor loops require branch mode major_with_minor_loops.",
      severity: "error",
    });
  }
  if (draft.fieldScheduleMode === "auto") return;
  const fieldMin = finiteObjectNumber(draft.fieldMinMt);
  const fieldMax = finiteObjectNumber(draft.fieldMaxMt);
  if (fieldMin === null || fieldMax === null) return;
  const lower = Math.min(fieldMin, fieldMax);
  const upper = Math.max(fieldMin, fieldMax);
  for (const loop of loops) {
    if (loop.reversal < lower || loop.reversal > upper) {
      issues.push({
        message: `Minor loop ${loop.index + 1} reversal_mT must be within the field range.`,
        severity: "error",
      });
    }
    if (loop.returnField < lower || loop.returnField > upper) {
      issues.push({
        message: `Minor loop ${loop.index + 1} return_mT must be within the field range.`,
        severity: "error",
      });
    }
  }
}

interface MinorLoopDraft {
  index: number;
  returnField: number;
  reversal: number;
}

function parseMinorLoopDrafts(value: string): MinorLoopDraft[] {
  try {
    const parsed = JSON.parse(value) as unknown;
    if (!Array.isArray(parsed)) return [];
    const loops: MinorLoopDraft[] = [];
    parsed.forEach((item, index) => {
      const loop = asRecord(item);
      if (!loop) return;
      const reversal = finiteObjectNumber(loop.reversal_mT ?? loop.reversalMt ?? loop.reversalField);
      const returnField = finiteObjectNumber(loop.return_mT ?? loop.returnMt ?? loop.returnField);
      if (reversal === null || returnField === null) return;
      loops.push({ index, returnField, reversal });
    });
    return loops;
  } catch {
    return [];
  }
}

function validateFieldSegment(
  issues: StudyStageDraftValidation[],
  item: unknown,
  index: number,
): void {
  const segment = asRecord(item);
  const label = `Field segment ${index + 1}`;
  if (!segment) {
    issues.push({ message: `${label} must be a JSON object.`, severity: "error" });
    return;
  }

  const segmentId = stringValue(segment.segmentId ?? segment.segment_id, "").trim();
  const endpointPolicy = stringValue(segment.endpointPolicy ?? segment.endpoint_policy, "").trim();
  const start = segment.startField ?? segment.start_field ?? segment.start;
  const stop = segment.stopField ?? segment.stop_field ?? segment.stop;
  const step = segment.step ?? segment.step_mT ?? segment.field_step_mT;
  const startValue = typeof start === "number" ? start : Number(String(start ?? "").trim());
  const stopValue = typeof stop === "number" ? stop : Number(String(stop ?? "").trim());
  const stepValue = typeof step === "number" ? step : Number(String(step ?? "").trim());

  if (!segmentId) {
    issues.push({ message: `${label} requires a Segment ID.`, severity: "error" });
  }
  if (!endpointPolicy) {
    issues.push({ message: `${label} requires an Endpoint policy.`, severity: "error" });
  } else if (!SUPPORTED_FIELD_SEGMENT_ENDPOINT_POLICIES.has(endpointPolicy)) {
    issues.push({
      message: `${label} Endpoint policy must be one of: include stop, skip start, include both.`,
      severity: "error",
    });
  }
  if (!Number.isFinite(startValue)) {
    issues.push({ message: `${label} Start field must be a finite number.`, severity: "error" });
  }
  if (!Number.isFinite(stopValue)) {
    issues.push({ message: `${label} Stop field must be a finite number.`, severity: "error" });
  }
  if (!Number.isFinite(stepValue) || stepValue <= 0) {
    issues.push({ message: `${label} step must be a positive finite number.`, severity: "error" });
  }
  if (Number.isFinite(startValue) && Number.isFinite(stopValue) && startValue === stopValue) {
    issues.push({ message: `${label} Start field and Stop field must differ.`, severity: "error" });
  }
}

function validateFieldSegmentSchedule(
  issues: StudyStageDraftValidation[],
  value: string,
): void {
  const segments = parseFieldSegmentDrafts(value);
  if (segments.length < 2) return;

  for (let index = 1; index < segments.length; index += 1) {
    const previous = segments[index - 1];
    const current = segments[index];
    if (!previous || !current) continue;
    if (!Number.isFinite(previous.stop) || !Number.isFinite(current.start)) {
      continue;
    }
    if (sameFieldValue(previous.stop, current.start)) {
      if (
        current.endpointPolicy !== "skip_start" &&
        current.endpointPolicy !== "include_both"
      ) {
        issues.push({
          message: `Field segment ${index + 1} shares a boundary with segment ${index}; choose skip_start or include_both explicitly.`,
          severity: "warning",
        });
      }
    } else {
      issues.push({
        message: `Field segment ${index + 1} starts at ${current.start} mT, leaving a discontinuity after segment ${index} stops at ${previous.stop} mT.`,
        severity: "warning",
      });
    }
  }
}

function validateDenseWindow(
  issues: StudyStageDraftValidation[],
  item: unknown,
  index: number,
): void {
  const window = asRecord(item);
  const label = `Dense window ${index + 1}`;
  if (!window) {
    issues.push({ message: `${label} must be a JSON object.`, severity: "error" });
    return;
  }

  const center = finiteObjectNumber(window.center_mT ?? window.centerMt ?? window.centerField);
  const halfWidth = finiteObjectNumber(window.half_width_mT ?? window.halfWidthMt ?? window.halfWidth);
  const step = finiteObjectNumber(window.step_mT ?? window.stepMt ?? window.step);
  const priority = window.priority;

  if (center === null) {
    issues.push({ message: `${label} center_mT must be a finite number.`, severity: "error" });
  }
  if (halfWidth === null || halfWidth <= 0) {
    issues.push({ message: `${label} half_width_mT must be a positive finite number.`, severity: "error" });
  }
  if (step === null || step <= 0) {
    issues.push({ message: `${label} step_mT must be a positive finite number.`, severity: "error" });
  }
  if (
    priority !== null &&
    priority !== undefined &&
    (!Number.isInteger(Number(priority)) || Number(priority) < 0)
  ) {
    issues.push({ message: `${label} priority must be a non-negative integer.`, severity: "error" });
  }
}

function validateDenseWindowOverlaps(
  issues: StudyStageDraftValidation[],
  value: string,
): void {
  const windows = parseDenseWindowDrafts(value);
  windows.sort((left, right) => left.start - right.start || left.end - right.end);

  let previous: DenseWindowDraft | null = null;
  for (const window of windows) {
    if (previous && window.start < previous.end) {
      if (window.priority === null || previous.priority === null) {
        issues.push({
          message: `Dense window ${window.index + 1} overlaps dense window ${previous.index + 1}; overlapping windows require explicit priority.`,
          severity: "error",
        });
      } else if (window.priority === previous.priority) {
        issues.push({
          message: `Dense window ${window.index + 1} overlaps dense window ${previous.index + 1}; overlapping windows require distinct priority values.`,
          severity: "error",
        });
      }
    }
    if (!previous || window.end > previous.end) {
      previous = window;
    }
  }
}

interface FieldSegmentDraft {
  endpointPolicy: string;
  start: number;
  stop: number;
}

function parseFieldSegmentDrafts(value: string): FieldSegmentDraft[] {
  try {
    const parsed = JSON.parse(value) as unknown;
    if (!Array.isArray(parsed)) return [];
    const segments: FieldSegmentDraft[] = [];
    for (const item of parsed) {
      const segment = asRecord(item);
      if (!segment) continue;
      const startRaw = finiteObjectNumber(segment.startField ?? segment.start_field ?? segment.start);
      const stopRaw = finiteObjectNumber(segment.stopField ?? segment.stop_field ?? segment.stop);
      const unitRaw = typeof segment.unit === "string" ? segment.unit.trim() : "";
      const scale = unitRaw ? hysteresisFieldUnitScaleToMillitesla(unitRaw) : 1;
      const endpointPolicy = stringValue(
        segment.endpointPolicy ?? segment.endpoint_policy,
        "",
      ).trim();
      if (startRaw === null || stopRaw === null) continue;
      segments.push({
        endpointPolicy,
        start: startRaw * scale,
        stop: stopRaw * scale,
      });
    }
    return segments;
  } catch {
    return [];
  }
}

interface DenseWindowDraft {
  end: number;
  index: number;
  priority: number | null;
  start: number;
}

function parseDenseWindowDrafts(value: string): DenseWindowDraft[] {
  try {
    const parsed = JSON.parse(value) as unknown;
    if (!Array.isArray(parsed)) return [];
    const windows: DenseWindowDraft[] = [];
    parsed.forEach((item, index) => {
      const window = asRecord(item);
      if (!window) return;
      const center = finiteObjectNumber(window.center_mT ?? window.centerMt ?? window.centerField);
      const halfWidth = finiteObjectNumber(window.half_width_mT ?? window.halfWidthMt ?? window.halfWidth);
      if (center === null || halfWidth === null || halfWidth <= 0) return;
      const rawPriority = window.priority;
      const priority =
        rawPriority === null || rawPriority === undefined
          ? null
          : Number(rawPriority);
      const validPriority =
        priority !== null && Number.isInteger(priority) && priority >= 0
          ? priority
          : null;
      windows.push({
        end: center + halfWidth,
        index,
        priority: validPriority,
        start: center - halfWidth,
      });
    });
    return windows;
  } catch {
    return [];
  }
}

function finiteObjectNumber(value: unknown): number | null {
  if (value === null || value === undefined) return null;
  if (typeof value === "string" && !value.trim()) return null;
  const parsed = typeof value === "number" ? value : Number(String(value).trim());
  return Number.isFinite(parsed) ? parsed : null;
}

function sameFieldValue(left: number, right: number): boolean {
  return Math.abs(left - right) <= 1e-9;
}

function validatePositiveInteger(
  issues: StudyStageDraftValidation[],
  value: string,
  label: string,
  required: boolean,
): void {
  const trimmed = value.trim();
  if (!trimmed) {
    if (required) {
      issues.push({ message: `${label} is required.`, severity: "error" });
    }
    return;
  }
  const parsed = Number(trimmed);
  if (!Number.isInteger(parsed) || parsed <= 0) {
    issues.push({
      message: `${label} must be a positive integer.`,
      severity: "error",
    });
  }
}

function stageKind(record: JsonRecord | null): StudyStageDraftKind {
  const authoredKind = record?.kind ?? record?.entrypoint_kind;
  if (authoredKind === undefined || authoredKind === null) {
    return record && (
      "algorithm" in record ||
      "relax_algorithm" in record ||
      "torque_tolerance" in record
    )
      ? "relax"
      : "unsupported";
  }
  const kind = String(authoredKind);
  const normalized = kind.toLowerCase();
  if (normalized === "antenna_field_solve" || normalized === "flat_antenna_field_solve") return "antenna_field_solve";
  if (
    normalized === "add_mask_field_drive" ||
    normalized === "update_mask_field_drive" ||
    normalized === "flat_mask_field_drive" ||
    normalized === "mask_field_drive"
  ) {
    return "mask_field_drive";
  }
  if (normalized.includes("add_field_drive")) return "add_field_drive";
  if (normalized.includes("table_autosave")) return "table_autosave";
  if (normalized.includes("fft_response")) return "fft_response";
  if (normalized.includes("autosave")) return "autosave";
  if (normalized.includes("change_device")) return "change_device";
  if (normalized.includes("frequency")) return "frequency_response";
  if (normalized.includes("eigen")) return "eigenmodes";
  if (normalized.includes("hysteresis")) return "hysteresis";
  if (normalized.includes("save")) return "save_state";
  if (normalized.includes("run")) return "run";
  if (normalized.includes("relax") || normalized.includes("minimize")) {
    return "relax";
  }
  return "unsupported";
}

function stageIdSegment(value: string, fallbackIndex: number): string {
  const normalized = value
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return normalized || `output-${fallbackIndex + 1}`;
}

function cloneStudyStageDraft(draft: StudyStageDraft): StudyStageDraft {
  return {
    ...draft,
    ...(draft.rawStage
      ? { rawStage: structuredClone(draft.rawStage) }
      : {}),
    ...(draft.preservedMechanics
      ? { preservedMechanics: structuredClone(draft.preservedMechanics) }
      : {}),
    autosave: {
      ...draft.autosave,
      ...(draft.autosave.rawOutput
        ? { rawOutput: structuredClone(draft.autosave.rawOutput) }
        : {}),
    },
    fieldDrive: structuredClone(draft.fieldDrive),
    stageAutosave: structuredClone(draft.stageAutosave),
    fftResponse: {
      ...draft.fftResponse,
      ...(draft.fftResponse.rawRequest
        ? { rawRequest: structuredClone(draft.fftResponse.rawRequest) }
        : {}),
    },
    tableAutosave: {
      ...draft.tableAutosave,
      ...(draft.tableAutosave.raw
        ? { raw: structuredClone(draft.tableAutosave.raw) }
        : {}),
    },
  };
}

function regionalFieldDriveValue(
  value: unknown,
  fallback: RegionalFieldDriveResource,
): RegionalFieldDriveResource {
  const record = asRecord(value);
  if (!record) return structuredClone(fallback);
  const direction = Array.isArray(record.direction)
    ? record.direction.filter((component): component is number => typeof component === "number")
    : fallback.direction;
  const activation = asRecord(record.activation);
  const spatialProfile = asRecord(record.spatial_profile);
  const target = asRecord(record.target);
  const waveform = asRecord(record.waveform);
  return {
    ...structuredClone(fallback),
    ...record,
    activation: (activation ?? fallback.activation) as RegionalFieldDriveResource["activation"],
    amplitude_B_T:
      typeof record.amplitude_B_T === "number"
        ? record.amplitude_B_T
        : fallback.amplitude_B_T,
    direction,
    enabled:
      typeof record.enabled === "boolean" ? record.enabled : fallback.enabled,
    id: stringValue(record.id, fallback.id),
    kind: "regional",
    name: stringValue(record.name, fallback.name),
    spatial_profile: (spatialProfile ?? fallback.spatial_profile) as RegionalFieldDriveResource["spatial_profile"],
    target: (target ?? fallback.target) as RegionalFieldDriveResource["target"],
    time_origin:
      record.time_origin === "absolute" ? "absolute" : "stage_local",
    waveform: (waveform ?? fallback.waveform) as RegionalFieldDriveResource["waveform"],
  } as RegionalFieldDriveResource;
}

function spectralDraft(
  base: StudyStageDraft,
  record: JsonRecord | null,
  index: number,
  kind: "eigenmodes" | "frequency_response",
): StudyStageDraft {
  const calculationMode = spectralRecordValue(record, kind, "calculation_mode");
  const kPath =
    kind === "eigenmodes"
      ? spectralRecordValue(record, kind, "k_path")
      : undefined;
  const inferredCalculationMode =
    kind === "eigenmodes" &&
    calculationMode === undefined &&
    typeof kPath === "string" &&
    kPath.trim().length > 0
      ? "dispersion_modal"
      : base.calculationMode;
  const spinWaveBc =
    spectralRecordValue(record, kind, "spin_wave_bc_config") ??
    spectralRecordValue(record, kind, "spin_wave_bc") ??
    record?.bc;
  const biasFieldSweep = asRecord(
    kind === "eigenmodes"
      ? spectralRecordValue(record, kind, "bias_field_sweep")
      : undefined,
  );
  const spectralMechanics = preservedStageMechanicsMetadata(record ?? undefined);
  const preservedFrequencyFields: JsonObject = {};
  if (kind === "frequency_response" && record) {
    for (const key of [
      "frequency_excitation_spatial_profile",
      "excitation_spatial_profile",
      "frequency_solver_rtol",
      "solver_rtol",
      "frequency_solver_max_iterations",
      "solver_max_iterations",
      "frequency_solver_restart_iterations",
      "solver_restart_iterations",
    ] as const) {
      const val = record[key];
      if (val !== undefined && val !== null && val !== "") {
        preservedFrequencyFields[key] = val as JsonValue;
      }
    }
  }
  return {
    ...base,
    ...(Object.keys(spectralMechanics).length > 0
      ? { preservedMechanics: spectralMechanics }
      : {}),
    ...(Object.keys(preservedFrequencyFields).length > 0
      ? { preservedFrequencyFields }
      : {}),
    biasFieldContinuationSeed: scalarText(
      biasFieldSweep?.continuation_seed,
      base.biasFieldContinuationSeed,
    ),
    biasFieldEquilibriumPolicy: scalarText(
      biasFieldSweep?.equilibrium_policy,
      base.biasFieldEquilibriumPolicy,
    ),
    biasFieldSamplesApm: biasFieldSweepSamplesText(
      biasFieldSweep?.samples_a_per_m,
    ),
    bc: scalarOrObjectText(
      spinWaveBc,
      base.bc,
    ),
    calculationMode: scalarText(
      calculationMode,
      inferredCalculationMode,
    ),
    count: scalarText(spectralRecordValue(record, kind, "count"), base.count),
    dampingPolicy: canonicalSpectralOption(
      scalarText(
        spectralRecordValue(record, kind, "damping_policy"),
        base.dampingPolicy,
      ),
      SPECTRAL_DAMPING_POLICY_ALIASES,
    ),
    deviceTarget: scalarText(
      spectralRecordValue(record, kind, "device") ?? record?.requested_device,
      base.deviceTarget,
    ),
    equilibriumArtifact: scalarText(
      spectralRecordValue(record, kind, "equilibrium_artifact"),
      "",
    ),
    equilibriumSource: canonicalSpectralOption(
      scalarText(
        spectralRecordValue(record, kind, "equilibrium_source"),
        base.equilibriumSource,
      ),
      SPECTRAL_EQUILIBRIUM_SOURCE_ALIASES,
    ),
    includeDemag: booleanValue(
      spectralRecordValue(record, kind, "include_demag"),
      base.includeDemag,
    ),
    kPath: scalarText(
      kPath,
      base.kPath,
    ),
    kSampling: objectText(spectralRecordValue(record, kind, "k_sampling")),
    kVector: vectorText(spectralRecordValue(record, kind, "k_vector"), ""),
    magnetostaticBc: scalarText(
      spectralRecordValue(record, kind, "magnetostatic_bc"),
      base.magnetostaticBc,
    ),
    normalization: canonicalSpectralOption(
      scalarText(
        spectralRecordValue(record, kind, "normalization"),
        base.normalization,
      ),
      SPECTRAL_NORMALIZATION_ALIASES,
    ),
    operator:
      kind === "eigenmodes"
        ? scalarText(spectralRecordValue(record, kind, "operator"), base.operator)
        : base.operator,
    ...(record && ("bdmm_harmonics" in record || "bdmm_thickness_modes" in record) ? {
      bdmmHarmonics: scalarText(record.bdmm_harmonics, ""),
      bdmmThicknessModes: scalarText(record.bdmm_thickness_modes, ""),
    } : {}),
    solverPreconditioner: kind === "frequency_response"
      ? scalarText(spectralRecordValue(record, kind, "solver_preconditioner"), "")
      : "",
    solverPreconditionerWorkspaceBytes: kind === "frequency_response"
      ? String(spectralRecordValue(record, kind, "solver_preconditioner_workspace_bytes") ?? "")
      : "",
    solverMethod:
      kind === "frequency_response"
        ? scalarText(
            spectralRecordValue(record, kind, "solver_method"),
            base.solverMethod,
          )
        : base.solverMethod,
    stageId: stringValue(record?.stage_id ?? record?.id, `stage-${index + 1}`),
    target: scalarText(spectralRecordValue(record, kind, "target"), base.target),
    targetFrequency: scalarText(record?.target_frequency ?? record?.eigen_target_frequency, ""),
    frequencyMin: scalarText(record?.frequency_min ?? record?.eigen_frequency_min, ""),
    frequencyMax: scalarText(record?.frequency_max ?? record?.eigen_frequency_max, ""),
  };
}

function spectralRecordValue(
  record: JsonRecord | null,
  kind: "eigenmodes" | "frequency_response",
  field: string,
): unknown {
  if (!record) return undefined;
  const prefix = kind === "eigenmodes" ? "eigen" : "frequency";
  return record[`${prefix}_${field}`] ?? record[field];
}

function spectralSceneStage(
  draft: StudyStageDraft,
  kind: "eigenmodes" | "frequency_response",
): JsonObject {
  const stage: JsonObject = {
    ...stageMechanicsValues(draft),
    bc: parseJsonOrString(draft.bc, "free"),
    calculation_mode: requiredText(
      draft.calculationMode,
      kind === "eigenmodes" ? "fmr_modal" : "fmr_response",
    ),
    damping_policy: requiredText(
      draft.dampingPolicy,
      kind === "eigenmodes" ? "ignore" : "include",
    ),
    equilibrium_source: requiredText(
      draft.equilibriumSource,
      kind === "eigenmodes" ? "relax" : "provided",
    ),
    include_demag: draft.includeDemag,
    kind,
    normalization: requiredText(draft.normalization, "unit_l2"),
    stage_id: requiredText(draft.stageId, kind),
  };
  stage.entrypoint_kind =
    kind === "eigenmodes" ? "flat_eigenmodes" : "flat_frequency_response";
  setOptionalText(stage, "equilibrium_artifact", draft.equilibriumArtifact);
  setOptionalText(
    stage,
    kind === "eigenmodes"
      ? "eigen_equilibrium_artifact"
      : "frequency_equilibrium_artifact",
    draft.equilibriumArtifact,
  );
  const kVector = optionalVector3(draft.kVector);
  if (kVector) stage.k_vector = kVector;
  const kSampling = optionalJsonObject(draft.kSampling);
  if (kSampling) stage.k_sampling = kSampling;
  if (kind === "eigenmodes") {
    stage.eigen_calculation_mode = stage.calculation_mode;
    stage.eigen_include_demag = draft.includeDemag;
    stage.eigen_equilibrium_source = stage.equilibrium_source;
    stage.eigen_normalization = stage.normalization;
    stage.eigen_damping_policy = stage.damping_policy;
    if (kVector) stage.eigen_k_vector = kVector;
    if (kSampling) stage.eigen_k_sampling = kSampling;
    const biasFieldSweep = optionalBiasFieldSweep(draft);
    if (biasFieldSweep) {
      stage.bias_field_sweep = biasFieldSweep;
      stage.eigen_bias_field_sweep = biasFieldSweep;
    }
    if (typeof stage.bc === "object" && stage.bc !== null && !Array.isArray(stage.bc)) {
      stage.eigen_spin_wave_bc = stage.bc.kind ?? "floquet";
      stage.eigen_spin_wave_bc_config = stage.bc;
    } else {
      stage.eigen_spin_wave_bc = stage.bc;
    }
  } else {
    stage.magnetostatic_bc = requiredText(draft.magnetostaticBc, "open");
    stage.solver_method = requiredText(draft.solverMethod, "auto");
    stage.frequency_calculation_mode = stage.calculation_mode;
    stage.frequency_include_demag = draft.includeDemag;
    stage.frequency_equilibrium_source = stage.equilibrium_source;
    stage.frequency_magnetostatic_bc = stage.magnetostatic_bc;
    stage.frequency_solver_method = stage.solver_method;
    if (draft.solverPreconditioner) {
      stage.frequency_solver_preconditioner = draft.solverPreconditioner;
      stage.solver_preconditioner = draft.solverPreconditioner;
    }
    const workspace = draft.solverPreconditionerWorkspaceBytes?.trim();
    if (workspace) {
      const error = frequencyWorkspaceError(draft.solverPreconditioner, workspace, draft.solverMethod);
      if (error) throw new Error(error);
      stage.frequency_solver_preconditioner_workspace_bytes = Number(workspace);
      stage.solver_preconditioner_workspace_bytes = Number(workspace);
    }
    stage.frequency_normalization = stage.normalization;
    stage.frequency_damping_policy = stage.damping_policy;
    if (kVector) stage.frequency_k_vector = kVector;
    if (kSampling) stage.frequency_k_sampling = kSampling;
    if (typeof stage.bc === "object" && stage.bc !== null && !Array.isArray(stage.bc)) {
      stage.frequency_spin_wave_bc = stage.bc;
      stage.frequency_spin_wave_bc_config = stage.bc;
    } else {
      stage.frequency_spin_wave_bc = stage.bc;
      delete stage.frequency_spin_wave_bc_config;
    }
  }
  return stage;
}

function scalarText(value: unknown, fallback: string): string {
  if (typeof value === "number" || typeof value === "string") {
    return String(value);
  }
  return fallback;
}

function canonicalSpectralOption(
  value: string,
  aliases: Record<string, string>,
): string {
  return aliases[value] ?? value;
}

function measurementAxisDraftFields(
  value: unknown,
  fallback: string,
): Pick<StudyStageDraft, "measurementAxis" | "measurementAxisCustomVector"> {
  const axis = asRecord(value);
  if (axis?.kind === "custom") {
    return {
      measurementAxis: "custom",
      measurementAxisCustomVector: Array.isArray(axis.vector)
        ? axis.vector.join(", ")
        : "",
    };
  }
  if (typeof value === "number" || typeof value === "string") {
    return {
      measurementAxis: String(value),
      measurementAxisCustomVector: "",
    };
  }
  return {
    measurementAxis: value === null || value === undefined ? fallback : JSON.stringify(value),
    measurementAxisCustomVector: "",
  };
}

function parseMeasurementAxisDraft(draft: StudyStageDraft): JsonValue {
  const axis = draft.measurementAxis.trim();
  if (axis === "custom") {
    return {
      kind: "custom",
      vector: requiredNonZeroVector3(
        draft.measurementAxisCustomVector,
        "measurement_axis.vector",
      ),
    };
  }
  if (SUPPORTED_HYSTERESIS_MEASUREMENT_AXES.has(axis)) {
    return axis || "field_axis";
  }
  throw new Error(
    `measurement_axis must be ${supportedSetMessage(SUPPORTED_HYSTERESIS_MEASUREMENT_AXES)}.`,
  );
}

function listText(value: unknown, fallback: string): string {
  return Array.isArray(value) ? value.join(", ") : scalarText(value, fallback);
}

function vectorText(value: unknown, fallback: string): string {
  return Array.isArray(value) && value.length === 3
    ? value.join(", ")
    : scalarText(value, fallback);
}

function biasFieldSweepSamplesText(value: unknown): string {
  if (!Array.isArray(value)) return "";
  return value
    .filter((sample): sample is unknown[] => Array.isArray(sample))
    .map((sample) => sample.join(", "))
    .join("\n");
}

function optionalBiasFieldSweep(draft: StudyStageDraft): JsonObject | null {
  if (!draft.biasFieldSamplesApm.trim()) return null;
  return {
    samples_a_per_m: parseBiasFieldSweepSamples(draft.biasFieldSamplesApm),
    equilibrium_policy: requiredText(
      draft.biasFieldEquilibriumPolicy,
      "relax_each",
    ),
    ordering: "declared",
    continuation_seed: requiredText(
      draft.biasFieldContinuationSeed,
      "initial_state",
    ),
  };
}

function parseBiasFieldSweepSamples(value: string): JsonValue[] {
  const rows = value.split(/\n|;/).map((row) => row.trim()).filter(Boolean);
  if (rows.length === 0) {
    throw new Error("bias_field_sweep requires at least one [Hx, Hy, Hz] sample.");
  }
  return rows.map((row) => requiredVector3(row, "bias_field_sweep sample"));
}

function validateBiasFieldSweepDraft(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
): void {
  if (!draft.biasFieldSamplesApm.trim()) return;
  try {
    parseBiasFieldSweepSamples(draft.biasFieldSamplesApm);
  } catch (error) {
    issues.push({
      message: error instanceof Error ? error.message : "Bias field scan is invalid.",
      severity: "error",
    });
  }
  if (draft.kVector.trim() !== "0,0,0" && draft.kVector.trim() !== "0, 0, 0") {
    issues.push({
      message: "Bias field scan requires a single Gamma point k=(0,0,0).",
      severity: "error",
    });
  }
  if (draft.kSampling.trim() || draft.kPath.trim()) {
    issues.push({
      message: "Bias field scan cannot be combined with k-path sampling.",
      severity: "error",
    });
  }
  if (!new Set(["relax_each", "continuation"]).has(draft.biasFieldEquilibriumPolicy)) {
    issues.push({ message: "Bias field scan equilibrium policy is invalid.", severity: "error" });
  }
  if (!new Set(["initial_state", "previous_accepted_equilibrium"]).has(draft.biasFieldContinuationSeed)) {
    issues.push({ message: "Bias field scan continuation seed is invalid.", severity: "error" });
  }
}

function legacyVectorSweepToMilliteslaRange(
  startField: unknown,
  stopField: unknown,
  fieldSteps: unknown,
): { max: string | null; min: string | null; step: string | null } {
  const start = Array.isArray(startField) && typeof startField[2] === "number"
    ? startField[2] * 1000
    : null;
  const stop = Array.isArray(stopField) && typeof stopField[2] === "number"
    ? stopField[2] * 1000
    : null;
  if (start === null || stop === null) {
    return { max: null, min: null, step: null };
  }
  const min = Math.min(start, stop);
  const max = Math.max(start, stop);
  const steps = typeof fieldSteps === "number"
    ? fieldSteps
    : typeof fieldSteps === "string"
      ? Number(fieldSteps)
      : null;
  const step = steps && Number.isFinite(steps) && steps > 1
    ? Math.abs(max - min) / (steps - 1)
    : null;
  return {
    max: String(max),
    min: String(min),
    step: step === null ? null : String(step),
  };
}

function objectText(value: unknown): string {
  return value === null || value === undefined ? "" : JSON.stringify(value);
}

const VACUUM_PERMEABILITY_T_M_PER_A = 4 * Math.PI * 1e-7;

export function hysteresisFieldUnitScaleToTesla(unit: string): number {
  const normalized = unit.trim();
  if (normalized === "T") return 1;
  if (normalized === "mT") return 1e-3;
  if (normalized === "uT" || normalized === "µT") return 1e-6;
  if (normalized === "Oe") return 1e-4;
  if (normalized === "kA/m") return VACUUM_PERMEABILITY_T_M_PER_A * 1e3;
  if (normalized === "A/m") return VACUUM_PERMEABILITY_T_M_PER_A;
  return 1;
}

export function hysteresisFieldUnitScaleToMillitesla(unit: string): number {
  const normalized = unit.trim();
  if (normalized === "mT") return 1;
  if (normalized === "T") return 1_000;
  if (normalized === "uT" || normalized === "µT") return 1e-3;
  if (normalized === "Oe") return 0.1;
  if (normalized === "kA/m") return VACUUM_PERMEABILITY_T_M_PER_A * 1e6;
  if (normalized === "A/m") return VACUUM_PERMEABILITY_T_M_PER_A * 1e3;
  return 1;
}

function stripHysteresisEditorMetadata(value: JsonValue): JsonValue {
  if (Array.isArray(value)) {
    return value.map(stripHysteresisEditorMetadata);
  }
  if (value && typeof value === "object") {
    const out: JsonObject = {};
    for (const [k, v] of Object.entries(value)) {
      if (k === "_rowId") continue;
      out[k] = stripHysteresisEditorMetadata(v as JsonValue);
    }
    return out;
  }
  return value;
}

function normalizeHysteresisFieldSegment(value: unknown): JsonObject {
  const segment = asRecord(value);
  if (!segment) {
    return {};
  }
  const normalized: JsonObject = {};
  const start = finiteObjectNumber(
    segment.start ?? segment.startField ?? segment.start_field,
  );
  const stop = finiteObjectNumber(
    segment.stop ?? segment.stopField ?? segment.stop_field,
  );
  const step = finiteObjectNumber(
    segment.step ?? segment.step_mT ?? segment.field_step_mT,
  );
  const segmentId = segment.segment_id ?? segment.segmentId;
  const endpointPolicy = segment.endpoint_policy ?? segment.endpointPolicy;
  const rawUnit = typeof segment.unit === "string" ? segment.unit.trim() : "";
  const scale = rawUnit ? hysteresisFieldUnitScaleToMillitesla(rawUnit) : 1;

  if (start !== null) normalized.start = start * scale;
  if (stop !== null) normalized.stop = stop * scale;
  if (step !== null) normalized.step = step * scale;
  if (typeof segmentId === "string") normalized.segment_id = segmentId;
  if (typeof segment.label === "string") normalized.label = segment.label;
  if (typeof endpointPolicy === "string") {
    normalized.endpoint_policy = endpointPolicy;
  }
  if (typeof segment.reason === "string" && segment.reason.length > 0) {
    normalized.reason = segment.reason;
  }
  return normalized;
}

function normalizeHysteresisDenseWindow(value: unknown): JsonObject {
  const window = asRecord(value);
  if (!window) {
    return {};
  }
  const normalized: JsonObject = {};
  const center = window.center_mT ?? window.centerMt ?? window.centerField;
  const halfWidth = window.half_width_mT ?? window.halfWidthMt ?? window.halfWidth;
  const step = window.step_mT ?? window.stepMt ?? window.step;

  // The structured editor stores text drafts; the request carries SI-mT numbers.
  const centerValue = finiteObjectNumber(center);
  const halfWidthValue = finiteObjectNumber(halfWidth);
  const stepValue = finiteObjectNumber(step);
  const priorityValue = finiteObjectNumber(window.priority);
  if (centerValue !== null) normalized.center_mT = centerValue;
  if (halfWidthValue !== null) normalized.half_width_mT = halfWidthValue;
  if (stepValue !== null) normalized.step_mT = stepValue;
  if (typeof window.reason === "string" && window.reason.trim()) normalized.reason = window.reason;
  if (priorityValue !== null && Number.isInteger(priorityValue)) normalized.priority = priorityValue;
  return normalized;
}

function normalizeHysteresisMinorLoop(value: unknown): JsonObject {
  const loop = asRecord(value);
  if (!loop) {
    return {};
  }
  const normalized: JsonObject = {};
  const reversal = loop.reversal_mT ?? loop.reversalMt ?? loop.reversalField;
  const returnField = loop.return_mT ?? loop.returnMt ?? loop.returnField;

  const reversalValue = finiteObjectNumber(reversal);
  const returnValue = finiteObjectNumber(returnField);
  if (reversalValue !== null) normalized.reversal_mT = reversalValue;
  if (returnValue !== null) normalized.return_mT = returnValue;
  // The editor's closure choice is the IR continuation policy; the parent
  // branch is an editor-only hint with no IR field.
  const continuation = loop.continuation_policy ?? loop.closurePolicy;
  if (typeof continuation === "string" && continuation.trim()) {
    normalized.continuation_policy = continuation;
  }
  return normalized;
}

function scalarOrObjectText(value: unknown, fallback: string): string {
  if (typeof value === "number" || typeof value === "string") {
    return String(value);
  }
  if (Boolean(value) && typeof value === "object" && !Array.isArray(value)) {
    return JSON.stringify(value);
  }
  return fallback;
}

function booleanValue(value: unknown, fallback: boolean): boolean {
  return typeof value === "boolean" ? value : fallback;
}

function stringValue(value: unknown, fallback: string): string {
  return typeof value === "string" && value.trim() ? value : fallback;
}

function requiredText(value: string, fallback: string): string {
  return value.trim() || fallback;
}

function requiredDeviceTarget(value: string): string {
  const normalized = value.trim().toLowerCase();
  if (isSupportedDeviceTarget(normalized)) return normalized;
  throw new Error("device must be cpu, gpu, cuda, cuda:<index>, or auto.");
}

function requiredNumber(
  value: string,
  field: string,
  dimension: QuantityDimension = "dimensionless",
): number {
  const parsed = draftNumber(value, dimension);
  if (!Number.isFinite(parsed) || parsed <= 0) {
    throw new Error(`${field} must be a positive finite number.`);
  }
  return parsed;
}

function requiredFraction(value: string, field: string): number {
  const parsed = Number(value.trim());
  if (!Number.isFinite(parsed) || parsed < 0 || parsed >= 1) {
    throw new Error(`${field} must be in [0, 1).`);
  }
  return parsed;
}

function commaSeparatedValues(value: string): string[] {
  return value
    .split(",")
    .map((item) => item.trim())
    .filter(Boolean);
}

function requiredSignedNumber(value: string, field: string): number {
  const parsed = Number(value.trim());
  if (!Number.isFinite(parsed)) {
    throw new Error(`${field} must be a finite number.`);
  }
  return parsed;
}

function requiredInteger(value: string, field: string): number {
  const parsed = Number(value.trim());
  if (!Number.isInteger(parsed) || parsed <= 0) {
    throw new Error(`${field} must be a positive integer.`);
  }
  return parsed;
}

function parseBdmmBasisCount(value: string, field: string, min: number): number | null {
  const text = value.trim();
  if (!text) return null;
  const parsed = Number(text);
  if (!/^\d+$/.test(text) || !Number.isSafeInteger(parsed) || parsed < min || parsed > 0xffffffff) {
    throw new Error(`${field} must be an integer from ${min} to 4294967295, or empty for the full basis.`);
  }
  return parsed;
}

function requiredNumberList(
  value: string,
  field: string,
  dimension: QuantityDimension = "dimensionless",
): number[] {
  const message = positiveDraftNumberListError(value, field, dimension);
  if (message) throw new Error(message);
  return positiveDraftNumberList(value, dimension).values;
}

function requiredVector3(value: string, field: string): number[] {
  const vector = optionalVector3(value);
  if (!vector) {
    throw new Error(`${field} must contain three finite numbers.`);
  }
  return vector;
}

function requiredNonZeroVector3(value: string, field: string): number[] {
  const vector = requiredVector3(value, field);
  if (isZeroVector3(vector)) {
    throw new Error(`${field} must not be the zero vector.`);
  }
  return vector;
}

function requiredHysteresisOrientationPreset(value: string): string {
  const preset = value.trim();
  if (!preset) {
    throw new Error("orientation.preset_name is required.");
  }
  if (!SUPPORTED_HYSTERESIS_ORIENTATION_PRESETS.has(preset)) {
    throw new Error(
      `orientation.preset_name must be ${supportedSetMessage(SUPPORTED_HYSTERESIS_ORIENTATION_PRESETS)}.`,
    );
  }
  return preset;
}

function optionalVector3(value: string): number[] | null {
  const values = finiteNumberList(value);
  return values.length === 3 ? values : null;
}

function isZeroVector3(vector: readonly number[]): boolean {
  return vector.every((component) => component === 0);
}

function finiteNumberList(value: string): number[] {
  const values: number[] = [];
  for (const token of value.split(/[,\s]+/)) {
    const entry = token.trim();
    if (!entry) continue;
    const parsed = Number(entry);
    if (Number.isFinite(parsed)) {
      values.push(parsed);
    }
  }
  return values;
}

function supportedSetMessage(values: ReadonlySet<string>): string {
  return Array.from(values).join(", ");
}

function strictFiniteNumberList(value: string): number[] | null {
  const values: number[] = [];
  const tokens = value.split(/[,\s]+/).flatMap((token) => {
    const trimmed = token.trim();
    return trimmed ? [trimmed] : [];
  });
  if (tokens.length === 0) return null;
  for (const token of tokens) {
    const parsed = Number(token);
    if (!Number.isFinite(parsed)) return null;
    values.push(parsed);
  }
  return values;
}

/**
 * Positive list values with the tokens that could not be used, so a typo is
 * reported instead of silently dropped. Tokens are separated by commas or
 * whitespace; a unit must be attached to its number ("10GHz").
 */
function positiveDraftNumberList(
  value: string,
  dimension: QuantityDimension,
): { invalid: string[]; nonPositive: string[]; values: number[] } {
  const invalid: string[] = [];
  const nonPositive: string[] = [];
  const values: number[] = [];
  for (const token of value.split(/[,;\s]+/)) {
    const entry = token.trim();
    if (!entry) continue;
    const parsed = draftNumber(entry, dimension);
    if (!Number.isFinite(parsed)) invalid.push(entry);
    else if (parsed > 0) values.push(parsed);
    else nonPositive.push(entry);
  }
  return { invalid, nonPositive, values };
}

/** First user-facing problem of a positive list, or null; no token is dropped silently. */
function positiveDraftNumberListError(
  value: string,
  label: string,
  dimension: QuantityDimension,
): string | null {
  const { invalid, nonPositive, values } = positiveDraftNumberList(value, dimension);
  if (invalid.length > 0) {
    return `${label} contains values that are not numbers: ${invalid.join(", ")}.`;
  }
  if (values.length === 0) {
    return `${label} requires at least one positive finite number.`;
  }
  if (nonPositive.length > 0) {
    return `${label} values must be positive: ${nonPositive.join(", ")}.`;
  }
  return null;
}

const PERIODIC_SPIN_WAVE_BC_KINDS = new Set([
  "periodic",
  "periodic_1d",
  "periodic_2d",
]);

function isFreeResponseBoundary(value: string): boolean {
  try {
    const bc = parseJsonOrString(value, "free");
    return bc === "free" || asRecord(bc)?.kind === "free";
  } catch {
    return false;
  }
}

export function isFloquetSpinWaveBc(value: string): boolean {
  const trimmed = value.trim();
  if (trimmed === "floquet") return true;
  if (!trimmed.startsWith("{")) return false;
  try {
    return asRecord(JSON.parse(trimmed) as unknown)?.kind === "floquet";
  } catch {
    return false;
  }
}

/**
 * Returns true when a spin-wave boundary condition string or canonical JSON/object
 * represents a periodic spin-wave BC (e.g. `"periodic"`, `"periodic_1d"`,
 * `"periodic_2d"`, or `{"kind":"periodic","pair_ids":["x_faces","y_faces"]}`).
 */
export function isPeriodicSpinWaveBc(value: unknown): boolean {
  if (typeof value === "string") {
    const trimmed = value.trim();
    if (!trimmed) return false;
    if (PERIODIC_SPIN_WAVE_BC_KINDS.has(trimmed.toLowerCase())) {
      return true;
    }
    if (!trimmed.startsWith("{")) return false;
    try {
      return isPeriodicSpinWaveBc(JSON.parse(trimmed) as unknown);
    } catch {
      return false;
    }
  }
  if (value && typeof value === "object" && !Array.isArray(value)) {
    const kind = (value as Record<string, unknown>).kind;
    return (
      typeof kind === "string" &&
      PERIODIC_SPIN_WAVE_BC_KINDS.has(kind.trim().toLowerCase())
    );
  }
  return false;
}

function parseJsonOrString(value: string, fallback: string): JsonObject | string {
  const trimmed = value.trim();
  if (!trimmed) return fallback;
  if (!trimmed.startsWith("{")) return trimmed;
  const parsed = JSON.parse(trimmed) as unknown;
  return Boolean(parsed) && typeof parsed === "object" && !Array.isArray(parsed)
    ? (parsed as JsonObject)
    : fallback;
}

function parseJsonArrayValue(value: string): JsonValue[] {
  const parsed = JSON.parse(value) as unknown;
  if (!Array.isArray(parsed)) {
    throw new Error("JSON value must be an array.");
  }
  return parsed as JsonValue[];
}

function parseJsonObjectValue(value: string): JsonObject {
  const parsed = JSON.parse(value) as unknown;
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("JSON value must be an object.");
  }
  return parsed as JsonObject;
}

function optionalJsonObject(value: string): JsonObject | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  return parseJsonObjectValue(trimmed);
}

function optionalInteger(value: string): number | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  const parsed = Number(trimmed);
  return Number.isInteger(parsed) && parsed > 0 ? parsed : null;
}

function setOptionalNumber(
  target: JsonObject,
  key: string,
  value: string,
  dimension: QuantityDimension = "dimensionless",
): void {
  const trimmed = value.trim();
  if (!trimmed) return;
  const parsed = draftNumber(trimmed, dimension);
  if (Number.isFinite(parsed) && parsed > 0) {
    target[key] = parsed;
  }
}

function setOptionalNonnegativeNumber(
  target: JsonObject,
  key: string,
  value: string,
  dimension: QuantityDimension = "dimensionless",
): void {
  const parsed = draftNumber(value, dimension);
  if (Number.isFinite(parsed) && parsed >= 0) target[key] = parsed;
}

function setOptionalText(target: JsonObject, key: string, value: string): void {
  const trimmed = value.trim();
  if (trimmed) target[key] = trimmed;
}

function validatePositiveNumberList(
  issues: StudyStageDraftValidation[],
  value: string,
  label: string,
  dimension: QuantityDimension = "dimensionless",
): void {
  const message = positiveDraftNumberListError(value, label, dimension);
  if (message) issues.push({ message, severity: "error" });
}

function validateRequiredVector3(
  issues: StudyStageDraftValidation[],
  value: string,
  label: string,
): void {
  if (!optionalVector3(value)) {
    issues.push({
      message: `${label} must contain three finite numbers.`,
      severity: "error",
    });
  }
}

function validateOptionalVector3(
  issues: StudyStageDraftValidation[],
  value: string,
  label: string,
): void {
  if (value.trim() && !optionalVector3(value)) {
    issues.push({
      message: `${label} must contain three finite numbers.`,
      severity: "error",
    });
  }
}

function validateOptionalJson(
  issues: StudyStageDraftValidation[],
  value: string,
  label: string,
): void {
  if (!value.trim()) return;
  try {
    optionalJsonObject(value);
  } catch {
    issues.push({
      message: `${label} must be a JSON object.`,
      severity: "error",
    });
  }
}

function validateJsonOrString(
  issues: StudyStageDraftValidation[],
  value: string,
  label: string,
): void {
  const trimmed = value.trim();
  if (!trimmed || !trimmed.startsWith("{")) return;
  try {
    parseJsonOrString(value, "free");
  } catch {
    issues.push({
      message: `${label} must be a boundary condition name or JSON object.`,
      severity: "error",
    });
  }
}

function asRecord(value: unknown): JsonRecord | null {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value)
    ? (value as JsonRecord)
    : null;
}

type SupervisorModeValue = NonNullable<StudyStageDraft["supervisorMode"]>;
type SupervisorToolPolicyValue = NonNullable<StudyStageDraft["supervisorSolverEscalation"]>;
type SupervisorRealismPolicyValue = NonNullable<StudyStageDraft["supervisorGrainsPolicy"]>;

const SUPERVISOR_MODES: readonly SupervisorModeValue[] = [
  "off",
  "conservative",
  "auto",
  "pbc_realistic",
  "custom",
];
const SUPERVISOR_TOOL_POLICIES: readonly SupervisorToolPolicyValue[] = [
  "off",
  "advise",
  "auto",
];
const SUPERVISOR_REALISM_POLICIES: readonly SupervisorRealismPolicyValue[] = [
  "off",
  "advise",
  "preflight_auto",
  "restart_auto",
];

function parseSupervisorMode(value: unknown): SupervisorModeValue {
  if (typeof value === "string") {
    const normalized = value.trim().toLowerCase() as SupervisorModeValue;
    if (SUPERVISOR_MODES.includes(normalized)) return normalized;
  }
  return "off";
}

function parseSupervisorToolPolicy(
  value: unknown,
  fallback: SupervisorToolPolicyValue,
): SupervisorToolPolicyValue {
  if (typeof value === "string") {
    const normalized = value.trim().toLowerCase() as SupervisorToolPolicyValue;
    if (SUPERVISOR_TOOL_POLICIES.includes(normalized)) return normalized;
  }
  return fallback;
}

function parseSupervisorRealismPolicy(
  value: unknown,
  fallback: SupervisorRealismPolicyValue,
): SupervisorRealismPolicyValue {
  if (typeof value === "string") {
    const normalized = value.trim().toLowerCase() as SupervisorRealismPolicyValue;
    if (SUPERVISOR_REALISM_POLICIES.includes(normalized)) return normalized;
  }
  return fallback;
}

export interface HysteresisSupervisorEffectiveDefaults {
  readonly supervisorAdaptiveShrink: boolean;
  readonly supervisorAdaptiveGrow: boolean;
  readonly supervisorSolverEscalation: SupervisorToolPolicyValue;
  readonly supervisorPerturbationPolicy: SupervisorToolPolicyValue;
  readonly supervisorThermalKickPolicy: SupervisorToolPolicyValue;
  readonly supervisorGrainsPolicy: SupervisorRealismPolicyValue;
  readonly supervisorNucleationSpotPolicy: SupervisorRealismPolicyValue;
}

/**
 * Effective tool defaults for each Hysteresis Supervisor mode, matching
 * `crates/fullmag-plan/src/hysteresis_supervisor.rs` 1:1.
 *
 * In particular, `custom` defaults every omitted tool to `Off` / `false`
 * so sparse authored custom scripts are never inflated into active tools.
 */
export function supervisorPresetEffectiveDefaults(
  mode: NonNullable<StudyStageDraft["supervisorMode"]>,
): HysteresisSupervisorEffectiveDefaults {
  switch (mode) {
    case "conservative":
      return {
        supervisorAdaptiveShrink: true,
        supervisorAdaptiveGrow: false,
        supervisorSolverEscalation: "auto",
        supervisorPerturbationPolicy: "advise",
        supervisorThermalKickPolicy: "off",
        supervisorGrainsPolicy: "advise",
        supervisorNucleationSpotPolicy: "advise",
      };
    case "auto":
      return {
        supervisorAdaptiveShrink: true,
        supervisorAdaptiveGrow: true,
        supervisorSolverEscalation: "auto",
        supervisorPerturbationPolicy: "auto",
        supervisorThermalKickPolicy: "auto",
        supervisorGrainsPolicy: "advise",
        supervisorNucleationSpotPolicy: "advise",
      };
    case "pbc_realistic":
      return {
        supervisorAdaptiveShrink: true,
        supervisorAdaptiveGrow: true,
        supervisorSolverEscalation: "auto",
        supervisorPerturbationPolicy: "auto",
        supervisorThermalKickPolicy: "auto",
        supervisorGrainsPolicy: "preflight_auto",
        supervisorNucleationSpotPolicy: "advise",
      };
    case "off":
    case "custom":
    default:
      return {
        supervisorAdaptiveShrink: false,
        supervisorAdaptiveGrow: false,
        supervisorSolverEscalation: "off",
        supervisorPerturbationPolicy: "off",
        supervisorThermalKickPolicy: "off",
        supervisorGrainsPolicy: "off",
        supervisorNucleationSpotPolicy: "off",
      };
  }
}

/**
 * Builds the draft patch when the user interactively transitions from a preset
 * mode (`off` / `conservative` / `auto` / `pbc_realistic`) to `custom` in the
 * Inspector UI, seeding controls from the prior preset's effective defaults
 * (plus any preserved preset overrides already attached to the draft).
 */
export function seedCustomSupervisorDraftFromPriorMode(
  draft: StudyStageDraft,
  priorMode: NonNullable<StudyStageDraft["supervisorMode"]>,
): Partial<StudyStageDraft> {
  const preserved = asRecord(draft.supervisorPreservedRaw);
  const seeded = hydrateHysteresisSupervisorDraft({
    ...(preserved && preserved.mode === priorMode ? preserved : {}),
    mode: priorMode,
  });
  return {
    ...seeded,
    supervisorMode: "custom",
    supervisorPreservedRaw: draft.supervisorPreservedRaw,
  };
}

function hydrateHysteresisSupervisorDraft(raw: unknown): Partial<StudyStageDraft> {
  if (typeof raw === "string") {
    const mode = parseSupervisorMode(raw);
    return {
      supervisorMode: mode,
      ...supervisorPresetEffectiveDefaults(mode),
      supervisorMinStepMt: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorMinStepMt,
      supervisorMaxStepMt: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorMaxStepMt,
      supervisorMaxDm: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorMaxDm,
      supervisorRollbackDepth: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorRollbackDepth,
      supervisorThermalKickTempK: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorThermalKickTempK,
      supervisorThermalKickDurationPs: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorThermalKickDurationPs,
      supervisorPreservedRaw: { mode },
    };
  }
  const sup = asRecord(raw);
  if (!sup) {
    return {
      supervisorMode: "off",
      supervisorAdaptiveShrink: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorAdaptiveShrink,
      supervisorAdaptiveGrow: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorAdaptiveGrow,
      supervisorMinStepMt: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorMinStepMt,
      supervisorMaxStepMt: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorMaxStepMt,
      supervisorMaxDm: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorMaxDm,
      supervisorRollbackDepth: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorRollbackDepth,
      supervisorSolverEscalation: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorSolverEscalation,
      supervisorPerturbationPolicy: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorPerturbationPolicy,
      supervisorThermalKickPolicy: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorThermalKickPolicy,
      supervisorThermalKickTempK: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorThermalKickTempK,
      supervisorThermalKickDurationPs: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorThermalKickDurationPs,
      supervisorGrainsPolicy: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorGrainsPolicy,
      supervisorNucleationSpotPolicy: DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorNucleationSpotPolicy,
      supervisorPreservedRaw: undefined,
    };
  }
  const mode = parseSupervisorMode(sup.mode);
  const defaults = supervisorPresetEffectiveDefaults(mode);
  const adaptive = asRecord(sup.adaptive_step);
  const probe = asRecord(sup.perturbation_probe);
  const thermal = asRecord(sup.thermal_kick);
  const durationSeconds =
    typeof thermal?.duration_s === "number" && Number.isFinite(thermal.duration_s)
      ? thermal.duration_s
      : null;
  const durationPs =
    durationSeconds !== null
      ? Number((durationSeconds * 1e12).toPrecision(6)).toString()
      : (DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorThermalKickDurationPs ?? "50");

  return {
    supervisorMode: mode,
    supervisorAdaptiveShrink:
      typeof adaptive?.enable_shrink === "boolean"
        ? adaptive.enable_shrink
        : defaults.supervisorAdaptiveShrink,
    supervisorAdaptiveGrow:
      typeof adaptive?.enable_grow === "boolean"
        ? adaptive.enable_grow
        : defaults.supervisorAdaptiveGrow,
    supervisorMinStepMt: scalarText(adaptive?.min_step_mT, ""),
    supervisorMaxStepMt: scalarText(adaptive?.max_step_mT, ""),
    supervisorMaxDm: scalarText(
      adaptive?.max_dm,
      DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorMaxDm ?? "0.06",
    ),
    supervisorRollbackDepth: scalarText(
      adaptive?.rollback_depth,
      DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorRollbackDepth ?? "2",
    ),
    supervisorSolverEscalation: parseSupervisorToolPolicy(
      sup.solver_escalation,
      defaults.supervisorSolverEscalation,
    ),
    supervisorPerturbationPolicy: parseSupervisorToolPolicy(
      probe?.policy,
      defaults.supervisorPerturbationPolicy,
    ),
    supervisorThermalKickPolicy: parseSupervisorToolPolicy(
      thermal?.policy,
      defaults.supervisorThermalKickPolicy,
    ),
    supervisorThermalKickTempK: scalarText(
      thermal?.temperature_K,
      DEFAULT_HYSTERESIS_STAGE_DRAFT.supervisorThermalKickTempK ?? "150",
    ),
    supervisorThermalKickDurationPs: durationPs,
    supervisorGrainsPolicy: parseSupervisorRealismPolicy(
      sup.grains_policy,
      defaults.supervisorGrainsPolicy,
    ),
    supervisorNucleationSpotPolicy: parseSupervisorRealismPolicy(
      sup.nucleation_spot_policy,
      defaults.supervisorNucleationSpotPolicy,
    ),
    supervisorPreservedRaw: sup as JsonObject,
  };
}

function isNonEmptySupervisorOverrideValue(value: unknown): value is JsonValue {
  if (value === undefined || value === null) return false;
  if (typeof value === "string") return value.trim().length > 0;
  if (Array.isArray(value)) return value.length > 0;
  if (typeof value === "object") {
    return Object.keys(value as Record<string, unknown>).length > 0;
  }
  return true;
}

const SUPERVISOR_SHARED_PRESERVED_KEYS = [
  "isothermal",
  "grains_preset",
  "nucleation_spot",
  "budget",
] as const;

const SUPERVISOR_PRESET_OVERRIDE_KEYS = [
  "adaptive_step",
  "solver_escalation",
  "perturbation_probe",
  "thermal_kick",
  "isothermal",
  "grains_policy",
  "grains_preset",
  "nucleation_spot_policy",
  "nucleation_spot",
  "budget",
] as const;

function buildHysteresisSupervisorScenePayload(
  draft: StudyStageDraft,
): JsonObject | null {
  const mode = draft.supervisorMode ?? "off";
  const preserved = asRecord(draft.supervisorPreservedRaw);
  if (mode === "off") {
    return preserved && preserved.mode === "off" ? { mode: "off" } : null;
  }
  if (mode !== "custom") {
    const payload: JsonObject = { mode };
    if (preserved) {
      // Preserve ALL non-empty user-authored preset overrides (`adaptive_step`,
      // `solver_escalation`, `perturbation_probe`, `thermal_kick`, `isothermal`,
      // `grains_policy`, `grains_preset`, `nucleation_spot_policy`,
      // `nucleation_spot`, `budget`) unless the user explicitly switched AWAY
      // from a serialized `custom` payload into a preset (where carrying over
      // `custom`'s explicit tool policies would suppress the chosen preset).
      const keysToPreserve =
        preserved.mode === "custom"
          ? SUPERVISOR_SHARED_PRESERVED_KEYS
          : SUPERVISOR_PRESET_OVERRIDE_KEYS;
      for (const key of keysToPreserve) {
        const value = preserved[key];
        if (isNonEmptySupervisorOverrideValue(value)) {
          payload[key] = value;
        }
      }
    }
    return payload;
  }

  const prevAdaptive = asRecord(preserved?.adaptive_step);
  const prevProbe = asRecord(preserved?.perturbation_probe);
  const prevThermal = asRecord(preserved?.thermal_kick);

  const maxDm = Number((draft.supervisorMaxDm ?? "0.06").trim());
  const rollbackDepth = Number((draft.supervisorRollbackDepth ?? "2").trim());
  const minStepRaw = (draft.supervisorMinStepMt ?? "").trim();
  const maxStepRaw = (draft.supervisorMaxStepMt ?? "").trim();
  const minStep = minStepRaw ? Number(minStepRaw) : null;
  const maxStep = maxStepRaw ? Number(maxStepRaw) : null;

  const adaptiveStep: JsonObject = {
    ...(prevAdaptive ? (prevAdaptive as JsonObject) : {}),
    enable_shrink: draft.supervisorAdaptiveShrink ?? false,
    enable_grow: draft.supervisorAdaptiveGrow ?? false,
    max_dm: Number.isFinite(maxDm) && maxDm > 0 ? maxDm : 0.06,
    rollback_depth:
      Number.isInteger(rollbackDepth) && rollbackDepth >= 1 && rollbackDepth <= 4
        ? rollbackDepth
        : 2,
  };
  if (minStep !== null && Number.isFinite(minStep) && minStep > 0) {
    adaptiveStep.min_step_mT = minStep;
  } else {
    delete adaptiveStep.min_step_mT;
  }
  if (maxStep !== null && Number.isFinite(maxStep) && maxStep > 0) {
    adaptiveStep.max_step_mT = maxStep;
  } else {
    delete adaptiveStep.max_step_mT;
  }

  const perturbationProbe: JsonObject = {
    ...(prevProbe ? (prevProbe as JsonObject) : {}),
    policy: draft.supervisorPerturbationPolicy ?? "off",
  };

  const tempK = Number((draft.supervisorThermalKickTempK ?? "150").trim());
  const durationPs = Number((draft.supervisorThermalKickDurationPs ?? "50").trim());
  const thermalKick: JsonObject = {
    ...(prevThermal ? (prevThermal as JsonObject) : {}),
    policy: draft.supervisorThermalKickPolicy ?? "off",
    temperature_K: Number.isFinite(tempK) && tempK > 0 ? tempK : 150.0,
    duration_s:
      Number.isFinite(durationPs) && durationPs > 0
        ? durationPs * 1e-12
        : 50e-12,
    quench_to_zero_K:
      typeof prevThermal?.quench_to_zero_K === "boolean"
        ? prevThermal.quench_to_zero_K
        : true,
  };

  const payload: JsonObject = {
    mode: "custom",
    adaptive_step: adaptiveStep,
    solver_escalation: draft.supervisorSolverEscalation ?? "off",
    perturbation_probe: perturbationProbe,
    thermal_kick: thermalKick,
    grains_policy: draft.supervisorGrainsPolicy ?? "off",
    nucleation_spot_policy: draft.supervisorNucleationSpotPolicy ?? "off",
  };
  if (preserved?.grains_preset) {
    payload.grains_preset = preserved.grains_preset as JsonValue;
  }
  if (preserved?.nucleation_spot) {
    payload.nucleation_spot = preserved.nucleation_spot as JsonValue;
  }
  if (preserved?.isothermal) {
    payload.isothermal = preserved.isothermal as JsonValue;
  }
  if (preserved?.budget) {
    payload.budget = preserved.budget as JsonValue;
  }
  return payload;
}

function validateHysteresisSupervisorDraft(
  issues: StudyStageDraftValidation[],
  draft: StudyStageDraft,
): void {
  if (draft.supervisorMode !== "custom") return;

  const maxDm = Number((draft.supervisorMaxDm ?? "").trim());
  if (!Number.isFinite(maxDm) || maxDm <= 0 || maxDm > 2) {
    issues.push({
      message: "Supervisor max |Δm| must be finite and in (0, 2].",
      severity: "error",
    });
  }
  const depth = Number((draft.supervisorRollbackDepth ?? "").trim());
  if (!Number.isInteger(depth) || depth < 1 || depth > 4) {
    issues.push({
      message: "Supervisor rollback depth must be an integer from 1 to 4.",
      severity: "error",
    });
  }
  const minRaw = (draft.supervisorMinStepMt ?? "").trim();
  const maxRaw = (draft.supervisorMaxStepMt ?? "").trim();
  const minVal = minRaw ? Number(minRaw) : null;
  const maxVal = maxRaw ? Number(maxRaw) : null;
  if (minRaw && (minVal === null || !Number.isFinite(minVal) || minVal <= 0)) {
    issues.push({
      message: "Supervisor ΔH min (mT) must be a positive finite number.",
      severity: "error",
    });
  }
  if (maxRaw && (maxVal === null || !Number.isFinite(maxVal) || maxVal <= 0)) {
    issues.push({
      message: "Supervisor ΔH max (mT) must be a positive finite number.",
      severity: "error",
    });
  }
  if (
    minVal !== null &&
    maxVal !== null &&
    Number.isFinite(minVal) &&
    Number.isFinite(maxVal) &&
    minVal > maxVal
  ) {
    issues.push({
      message: "Supervisor ΔH min (mT) must not exceed ΔH max (mT).",
      severity: "error",
    });
  }
  if (draft.supervisorThermalKickPolicy === "auto") {
    const tempK = Number((draft.supervisorThermalKickTempK ?? "").trim());
    if (!Number.isFinite(tempK) || tempK <= 0) {
      issues.push({
        message: "Thermal kick T_kick (K) must be a positive finite number.",
        severity: "error",
      });
    }
    const durPs = Number((draft.supervisorThermalKickDurationPs ?? "").trim());
    if (!Number.isFinite(durPs) || durPs <= 0) {
      issues.push({
        message: "Thermal kick duration (ps) must be a positive finite number.",
        severity: "error",
      });
    }
  }
}

export type FrequencyDomainAuthoringView =
  | "calculation_mode"
  | "overview"
  | "setup"
  | "equilibrium"
  | "operator"
  | "boundary"
  | "periodic_pairs"
  | "k_sampling"
  | "k_path"
  | "k_grid"
  | "excitation"
  | "sweep"
  | "solver"
  | "outputs"
  | "diagnostics";
