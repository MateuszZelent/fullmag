import {
  ELECTRIC_BC_KINDS,
  type ElectricBoundaryConditionIR,
  type ElectricBoundaryConditionKind,
} from "@/shared/domain/physics/electricBcAuthoring";
import type { TimeEnvelopeIR } from "@/shared/domain/physics/mechanicsAuthoring";

import { sampleDraft, sampledEnvelope, type MechanicalSamples } from "./mechanicalEnvelopeDraft";

export type ElectricEnvelopeOption =
  | "none"
  | "constant"
  | "sinusoidal"
  | "pulse"
  | "sinc"
  | "piecewise_linear"
  | "tabulated"
  | "preserved";

export interface ElectricBcEditorDraft extends MechanicalSamples {
  readonly isNew: boolean;
  readonly index: number | null;
  readonly kind: ElectricBoundaryConditionKind;
  readonly surface: string;
  // DirichletPotential
  readonly voltageV: number;
  readonly usePhasor: boolean;
  readonly phasorReV: number;
  readonly phasorImV: number;
  // FloatingElectrode
  readonly electrodeId: string;
  readonly totalChargeC: number;
  // IdtVoltageDrive
  readonly driveId: string;
  readonly objectId: string;
  readonly centerM: readonly [number, number, number];
  readonly direction: readonly [number, number, number];
  readonly pitchM: number;
  readonly fingerPairs: number;
  readonly metallizationRatio: number;
  readonly apertureM: number;
  readonly voltageAmplitudeV: number;
  readonly frequencyHz: number;
  readonly phaseRad: number;
  readonly bipolar: boolean;
  // Optional time envelope (DirichletPotential & IdtVoltageDrive)
  readonly envelopeKind: ElectricEnvelopeOption;
  readonly envelopeValue: number;
  readonly envelopeAmplitude: number;
  readonly envelopeFrequencyHz: number;
  readonly envelopePhaseRad: number;
  readonly envelopeOffset: number;
  readonly envelopeTOnS: number;
  readonly envelopeTOffS: number;
  readonly envelopeCenterS: number;
  readonly envelopeBandwidthHz: number;
  readonly preservedEnvelope: TimeEnvelopeIR | null;
}

export function normalizeElectricBcKind(
  raw: string | undefined,
): ElectricBoundaryConditionKind {
  if (raw && (ELECTRIC_BC_KINDS as readonly string[]).includes(raw)) {
    return raw as ElectricBoundaryConditionKind;
  }
  return "grounded";
}

export function hydrateElectricBcDraft(
  bc: ElectricBoundaryConditionIR,
  index: number | null,
  isNew: boolean,
): ElectricBcEditorDraft {
  const env =
    bc.kind === "dirichlet_potential" || bc.kind === "idt_voltage_drive"
      ? bc.envelope
      : undefined;
  let envelopeKind: ElectricEnvelopeOption = "none";
  let preservedEnvelope: TimeEnvelopeIR | null = null;
  if (env) {
    if (
      env.kind === "constant" ||
      env.kind === "sinusoidal" ||
      env.kind === "pulse" ||
      env.kind === "sinc" ||
      env.kind === "piecewise_linear" ||
      env.kind === "tabulated"
    ) {
      envelopeKind = env.kind;
    } else {
      envelopeKind = "preserved";
      preservedEnvelope = env;
    }
  }
  const phasor =
    bc.kind === "dirichlet_potential" || bc.kind === "idt_voltage_drive"
      ? bc.voltage_phasor_v
      : undefined;
  return {
    isNew,
    index,
    kind: bc.kind,
    surface: bc.surface,
    voltageV: bc.kind === "dirichlet_potential" ? bc.voltage_v : 1.0,
    usePhasor: phasor !== undefined,
    phasorReV: phasor ? phasor[0] : 1.0,
    phasorImV: phasor ? phasor[1] : 0,
    electrodeId: bc.kind === "floating_electrode" ? bc.electrode_id : "electrode_1",
    totalChargeC: bc.kind === "floating_electrode" ? bc.total_charge_c : 0,
    driveId: bc.kind === "idt_voltage_drive" ? bc.drive_id : "idt_v_1",
    objectId: bc.kind === "idt_voltage_drive" ? bc.object_id : "",
    centerM:
      bc.kind === "idt_voltage_drive"
        ? [bc.center_m[0], bc.center_m[1], bc.center_m[2]]
        : [0, 0, 0],
    direction:
      bc.kind === "idt_voltage_drive"
        ? [bc.direction[0], bc.direction[1], bc.direction[2]]
        : [1, 0, 0],
    pitchM: bc.kind === "idt_voltage_drive" ? bc.pitch_m : 200e-9,
    fingerPairs: bc.kind === "idt_voltage_drive" ? bc.finger_pairs : 4,
    metallizationRatio: bc.kind === "idt_voltage_drive" ? bc.metallization_ratio : 0.5,
    apertureM: bc.kind === "idt_voltage_drive" ? bc.aperture_m : 500e-9,
    voltageAmplitudeV: bc.kind === "idt_voltage_drive" ? bc.voltage_amplitude_v : 1.0,
    frequencyHz: bc.kind === "idt_voltage_drive" ? bc.frequency_hz : 5e9,
    phaseRad: bc.kind === "idt_voltage_drive" ? bc.phase_rad : 0,
    bipolar: bc.kind === "idt_voltage_drive" ? bc.bipolar : true,
    envelopeKind,
    envelopeValue: env?.kind === "constant" ? env.value : 1,
    envelopeAmplitude:
      env && "amplitude" in env && typeof env.amplitude === "number" ? env.amplitude : 1,
    envelopeFrequencyHz: env?.kind === "sinusoidal" ? env.frequency_hz : 1e9,
    envelopePhaseRad: env?.kind === "sinusoidal" ? env.phase_rad : 0,
    envelopeOffset:
      env && "offset" in env && typeof env.offset === "number" ? env.offset : 0,
    envelopeTOnS: env?.kind === "pulse" ? env.t_on_s : 0,
    envelopeTOffS: env?.kind === "pulse" ? env.t_off_s : 1e-9,
    envelopeCenterS: env?.kind === "sinc" ? env.center_s : 0.5e-9,
    envelopeBandwidthHz: env?.kind === "sinc" ? env.bandwidth_hz : 10e9,
    ...sampleDraft(env),
    preservedEnvelope,
  };
}

function buildElectricEnvelopeFromDraft(
  draft: ElectricBcEditorDraft,
): TimeEnvelopeIR | undefined {
  switch (draft.envelopeKind) {
    case "none":
      return undefined;
    case "constant":
      return { kind: "constant", value: draft.envelopeValue };
    case "sinusoidal":
      return {
        kind: "sinusoidal",
        amplitude: draft.envelopeAmplitude,
        frequency_hz: draft.envelopeFrequencyHz,
        phase_rad: draft.envelopePhaseRad,
        offset: draft.envelopeOffset,
      };
    case "pulse":
      return {
        kind: "pulse",
        amplitude: draft.envelopeAmplitude,
        t_on_s: draft.envelopeTOnS,
        t_off_s: draft.envelopeTOffS,
      };
    case "sinc":
      return {
        kind: "sinc",
        amplitude: draft.envelopeAmplitude,
        center_s: draft.envelopeCenterS,
        bandwidth_hz: draft.envelopeBandwidthHz,
        offset: draft.envelopeOffset,
      };
    case "piecewise_linear":
    case "tabulated":
      return sampledEnvelope(draft, draft.envelopeKind);
    case "preserved":
      return draft.preservedEnvelope ?? undefined;
  }
}

export function buildElectricBcFromDraft(
  draft: ElectricBcEditorDraft,
): ElectricBoundaryConditionIR {
  const surface = draft.surface.trim();
  const phasor: [number, number] | undefined = draft.usePhasor
    ? [draft.phasorReV, draft.phasorImV]
    : undefined;
  const envelope = buildElectricEnvelopeFromDraft(draft);
  switch (draft.kind) {
    case "open_circuit":
      return { kind: "open_circuit", surface };
    case "grounded":
      return { kind: "grounded", surface };
    case "dirichlet_potential":
      return {
        kind: "dirichlet_potential",
        surface,
        voltage_v: draft.voltageV,
        ...(phasor ? { voltage_phasor_v: phasor } : {}),
        ...(envelope ? { envelope } : {}),
      };
    case "floating_electrode":
      return {
        kind: "floating_electrode",
        electrode_id: draft.electrodeId.trim(),
        surface,
        total_charge_c: draft.totalChargeC,
      };
    case "idt_voltage_drive":
      return {
        kind: "idt_voltage_drive",
        drive_id: draft.driveId.trim(),
        object_id: draft.objectId.trim(),
        surface,
        center_m: [draft.centerM[0], draft.centerM[1], draft.centerM[2]],
        direction: [draft.direction[0], draft.direction[1], draft.direction[2]],
        pitch_m: draft.pitchM,
        finger_pairs: Math.trunc(draft.fingerPairs),
        metallization_ratio: draft.metallizationRatio,
        aperture_m: draft.apertureM,
        voltage_amplitude_v: draft.voltageAmplitudeV,
        ...(phasor ? { voltage_phasor_v: phasor } : {}),
        frequency_hz: draft.frequencyHz,
        phase_rad: draft.phaseRad,
        bipolar: draft.bipolar,
        ...(envelope ? { envelope } : {}),
      };
  }
}
