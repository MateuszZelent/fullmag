import {
  ACOUSTIC_DRIVE_KINDS,
  type AcousticDriveIR,
  type AcousticDriveKind,
  type TimeEnvelopeIR,
} from "@/shared/domain/physics/mechanicsAuthoring";

import { sampleDraft, sampledEnvelope, type MechanicalSamples } from "./mechanicalEnvelopeDraft";

export type AcousticEnvelopeOption =
  | "none"
  | "constant"
  | "sinusoidal"
  | "pulse"
  | "sinc"
  | "piecewise_linear"
  | "tabulated"
  | "preserved";

export interface AcousticDriveEditorDraft extends MechanicalSamples {
  readonly isNew: boolean;
  readonly previousDriveId: string | null;
  readonly kind: AcousticDriveKind;
  readonly driveId: string;
  readonly objectId: string;
  readonly surface: string;
  // IDT Surface Traction
  readonly centerM: readonly [number, number, number];
  readonly direction: readonly [number, number, number];
  readonly pitchM: number;
  readonly fingerPairs: number;
  readonly metallizationRatio: number;
  readonly apertureM: number;
  readonly tractionAmplitudePa: readonly [number, number, number];
  readonly frequencyHz: number;
  readonly phaseRad: number;
  readonly envelopeKind: AcousticEnvelopeOption;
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
  // Picosecond Laser Strain
  readonly sigmaPeakPa: number;
  readonly absorptionDepthM: number;
  readonly hasSpotRadius: boolean;
  readonly spotRadiusM: number;
  readonly t0S: number;
  readonly tauRiseS: number;
  readonly tauCoolS: number;
  // Harmonic Surface Traction (Re/Im split into two Vector3 fields)
  readonly phasorRePa: readonly [number, number, number];
  readonly phasorImPa: readonly [number, number, number];
}

export function normalizeAcousticDriveKind(raw: string | undefined): AcousticDriveKind {
  if (raw && (ACOUSTIC_DRIVE_KINDS as readonly string[]).includes(raw)) {
    return raw as AcousticDriveKind;
  }
  return "idt_surface_traction";
}

export function hydrateAcousticDriveDraft(
  drive: AcousticDriveIR,
  isNew: boolean,
): AcousticDriveEditorDraft {
  const env = drive.kind === "idt_surface_traction" ? drive.envelope : undefined;
  let envelopeKind: AcousticEnvelopeOption = "none";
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
  return {
    isNew,
    previousDriveId: isNew ? null : drive.drive_id,
    kind: drive.kind,
    driveId: drive.drive_id,
    objectId: drive.object_id,
    surface: drive.surface,
    centerM:
      drive.kind === "idt_surface_traction"
        ? [drive.center_m[0], drive.center_m[1], drive.center_m[2]]
        : [0, 0, 0],
    direction:
      drive.kind === "idt_surface_traction"
        ? [drive.direction[0], drive.direction[1], drive.direction[2]]
        : [1, 0, 0],
    pitchM: drive.kind === "idt_surface_traction" ? drive.pitch_m : 100e-9,
    fingerPairs: drive.kind === "idt_surface_traction" ? drive.finger_pairs : 4,
    metallizationRatio: drive.kind === "idt_surface_traction" ? drive.metallization_ratio : 0.5,
    apertureM: drive.kind === "idt_surface_traction" ? drive.aperture_m : 500e-9,
    tractionAmplitudePa:
      drive.kind === "idt_surface_traction"
        ? [
            drive.traction_amplitude_pa[0],
            drive.traction_amplitude_pa[1],
            drive.traction_amplitude_pa[2],
          ]
        : [0, 0, 1e6],
    frequencyHz: drive.kind === "idt_surface_traction" ? drive.frequency_hz : 5e9,
    phaseRad: drive.kind === "idt_surface_traction" ? drive.phase_rad : 0,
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
    sigmaPeakPa: drive.kind === "picosecond_laser_strain" ? drive.sigma_peak_pa : 1e8,
    absorptionDepthM:
      drive.kind === "picosecond_laser_strain" ? drive.absorption_depth_m : 20e-9,
    hasSpotRadius:
      drive.kind === "picosecond_laser_strain" && drive.spot_radius_m !== undefined,
    spotRadiusM:
      drive.kind === "picosecond_laser_strain" && drive.spot_radius_m !== undefined
        ? drive.spot_radius_m
        : 200e-9,
    t0S: drive.kind === "picosecond_laser_strain" ? drive.t0_s : 10e-12,
    tauRiseS: drive.kind === "picosecond_laser_strain" ? drive.tau_rise_s : 1e-12,
    tauCoolS: drive.kind === "picosecond_laser_strain" ? drive.tau_cool_s : 50e-12,
    phasorRePa:
      drive.kind === "harmonic_surface_traction"
        ? [
            drive.traction_phasor_pa[0][0],
            drive.traction_phasor_pa[1][0],
            drive.traction_phasor_pa[2][0],
          ]
        : [0, 0, 1e6],
    phasorImPa:
      drive.kind === "harmonic_surface_traction"
        ? [
            drive.traction_phasor_pa[0][1],
            drive.traction_phasor_pa[1][1],
            drive.traction_phasor_pa[2][1],
          ]
        : [0, 0, 0],
  };
}

function buildEnvelopeFromDraft(draft: AcousticDriveEditorDraft): TimeEnvelopeIR | undefined {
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

export function buildAcousticDriveFromDraft(
  draft: AcousticDriveEditorDraft,
): AcousticDriveIR {
  const drive_id = draft.driveId.trim();
  const object_id = draft.objectId.trim();
  const surface = draft.surface.trim();
  switch (draft.kind) {
    case "idt_surface_traction": {
      const envelope = buildEnvelopeFromDraft(draft);
      return {
        kind: "idt_surface_traction",
        drive_id,
        object_id,
        surface,
        center_m: [draft.centerM[0], draft.centerM[1], draft.centerM[2]],
        direction: [draft.direction[0], draft.direction[1], draft.direction[2]],
        pitch_m: draft.pitchM,
        finger_pairs: Math.trunc(draft.fingerPairs),
        metallization_ratio: draft.metallizationRatio,
        aperture_m: draft.apertureM,
        traction_amplitude_pa: [
          draft.tractionAmplitudePa[0],
          draft.tractionAmplitudePa[1],
          draft.tractionAmplitudePa[2],
        ],
        frequency_hz: draft.frequencyHz,
        phase_rad: draft.phaseRad,
        ...(envelope ? { envelope } : {}),
      };
    }
    case "picosecond_laser_strain":
      return {
        kind: "picosecond_laser_strain",
        drive_id,
        object_id,
        surface,
        sigma_peak_pa: draft.sigmaPeakPa,
        absorption_depth_m: draft.absorptionDepthM,
        ...(draft.hasSpotRadius ? { spot_radius_m: draft.spotRadiusM } : {}),
        t0_s: draft.t0S,
        tau_rise_s: draft.tauRiseS,
        tau_cool_s: draft.tauCoolS,
      };
    case "harmonic_surface_traction":
      return {
        kind: "harmonic_surface_traction",
        drive_id,
        object_id,
        surface,
        traction_phasor_pa: [
          [draft.phasorRePa[0], draft.phasorImPa[0]],
          [draft.phasorRePa[1], draft.phasorImPa[1]],
          [draft.phasorRePa[2], draft.phasorImPa[2]],
        ],
      };
  }
}
