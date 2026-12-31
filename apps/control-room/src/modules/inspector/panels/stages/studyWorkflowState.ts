import {
  resolveAutoSincSampling,
  type AutoSincSamplingResult,
} from "@/shared/domain/physics/autoSampling";

import type { StudyStageDraft } from "../StudyStageAuthoringModel";

export interface EffectiveStudyTableAutosave {
  autoSampling: AutoSincSamplingResult | null;
  quantities: readonly string[];
  samplePeriodS: number | null;
  samplingMode: "explicit" | "auto_sinc_cutoff";
  sourceDriveIds: readonly string[];
  sourceStageId: string;
}

export interface EffectiveStudyAutosaveOutput {
  autoSampling: AutoSincSamplingResult | null;
  everySeconds: number | null;
  outputKind: "field" | "scalar";
  quantity: string;
  samplingMode: "explicit" | "auto_sinc_cutoff";
  sourceDriveIds: readonly string[];
  sourceStageId: string;
}

export interface EffectiveStudyFftResponse {
  readOnly: boolean;
  analysis: "gamma" | "finite_k" | "unsupported";
  detrend: "none" | "mean" | "linear";
  responseComponent: "mx" | "my" | "mz";
  sourceStageId: string;
  susceptibilityFloorFraction: number;
  "window": "hann";
}

export interface EffectiveStudyWorkflowState {
  fftResponse: EffectiveStudyFftResponse | null;
  outputs: EffectiveStudyAutosaveOutput[];
  tableAutosave: EffectiveStudyTableAutosave | null;
}

export interface StudyWorkflowValidationIssue {
  index: number;
  message: string;
  severity: "error" | "warning";
}

export function resolveStudyWorkflowStateBefore(
  drafts: readonly StudyStageDraft[],
  beforeIndex: number,
): EffectiveStudyWorkflowState {
  let tableAutosave: EffectiveStudyTableAutosave | null = null;
  let fftResponse: EffectiveStudyFftResponse | null = null;
  const outputs = new Map<string, EffectiveStudyAutosaveOutput>();
  const limit = Math.max(0, Math.min(beforeIndex, drafts.length));
  const autoContext = automaticSamplingContext(drafts, beforeIndex);

  for (let index = 0; index < limit; index += 1) {
    const draft = drafts[index];
    if (!draft || draft.stageEnabled === false) continue;
    if (draft.kind === "table_autosave") {
      const tableDraft = draft.tableAutosave;
      const usesAutomaticSampling = tableDraft.samplingMode === "auto_sinc_cutoff";
      tableAutosave = tableDraft.enabled
        ? {
            autoSampling: usesAutomaticSampling ? autoContext.result : null,
            quantities: commaSeparatedValues(tableDraft.tableQuantities),
            samplePeriodS:
              usesAutomaticSampling
                ? readySamplePeriod(autoContext.result)
                : positiveNumber(tableDraft.samplePeriodS),
            samplingMode: tableDraft.samplingMode,
            sourceDriveIds:
              usesAutomaticSampling
                ? autoContext.sourceDriveIds
                : [],
            sourceStageId: draft.stageId,
          }
        : null;
      continue;
    }
    if (draft.kind === "autosave") {
      const autosaveDraft = draft.autosave;
      if (!autosaveDraft.enabled) {
        if (autosaveDraft.clearAll || !autosaveDraft.quantity.trim()) {
          outputs.clear();
        } else {
          outputs.delete(autosaveDraft.quantity.trim());
        }
        continue;
      }
      const quantity = autosaveDraft.quantity.trim();
      const usesAutomaticSampling = autosaveDraft.samplingMode === "auto_sinc_cutoff";
      outputs.set(quantity, {
        autoSampling: usesAutomaticSampling ? autoContext.result : null,
        everySeconds:
          usesAutomaticSampling
            ? readySamplePeriod(autoContext.result)
            : positiveNumber(autosaveDraft.everySeconds),
        outputKind: autosaveDraft.outputKind,
        quantity,
        samplingMode: autosaveDraft.samplingMode,
        sourceDriveIds:
          usesAutomaticSampling
            ? autoContext.sourceDriveIds
            : [],
        sourceStageId: draft.stageId,
      });
      continue;
    }
    if (draft.kind === "fft_response") {
      fftResponse = draft.fftResponse.enabled
        ? {
            analysis: draft.fftResponse.analysis ?? "gamma",
            readOnly: Boolean(draft.fftResponse.readOnly),
            detrend: draft.fftResponse.detrend,
            responseComponent: draft.fftResponse.responseComponent,
            sourceStageId: draft.stageId,
            susceptibilityFloorFraction: finiteFraction(
              draft.fftResponse.susceptibilityFloorFraction,
            ),
            window: draft.fftResponse.window,
          }
        : null;
    }
  }

  return {
    fftResponse,
    outputs: [...outputs.values()],
    tableAutosave,
  };
}

export const DIRECT_P2_PREDECESSOR_ERROR =
  "Direct P2 requires Tangent Newton immediately before RF in the enabled stages.";

// The native Lagrange RF handoff uses the immediately preceding enabled
// step. A disabled node or a node in a disabled group cannot supply m0.
export function directP2PredecessorIssue(
  drafts: readonly StudyStageDraft[],
  rfIndex: number,
): StudyWorkflowValidationIssue | null {
  if (drafts[rfIndex]?.pipelineAncestorsEnabled === false) return null;
  let index = rfIndex;
  for (let i = rfIndex - 1; i >= 0; --i) {
    const candidate = drafts[i];
    if (!candidate || candidate.pipelineAncestorsEnabled === false) continue;
    // A pipeline transaction validates only the edited node. Attribute a
    // broken pair to the toggle that changed the active predecessor.
    if (candidate.pipelineNodeEnabled !== undefined && candidate.stageEnabled !== undefined &&
        candidate.stageEnabled !== candidate.pipelineNodeEnabled) index = i;
    if ((candidate.stageEnabled ?? candidate.pipelineNodeEnabled) === false) continue;
    if (candidate.kind === "relax" && candidate.algorithm === "tangent_newton") return null;
    break;
  }
  return {
    index, severity: "error",
    message: DIRECT_P2_PREDECESSOR_ERROR,
  };
}

export function validateStudyWorkflow(
  drafts: readonly StudyStageDraft[],
): StudyWorkflowValidationIssue[] {
  if (!Array.isArray(drafts)) return [];
  const issues: StudyWorkflowValidationIssue[] = [];
  for (let index = 0; index < drafts.length; index += 1) {
    const draft = drafts[index]!;
    if (draft.kind === "frequency_response" && draft.solverMethod === "lagrange_direct_fp32" &&
        draft.stageEnabled !== false && draft.pipelineAncestorsEnabled !== false) {
      const issue = directP2PredecessorIssue(drafts, index);
      if (issue) issues.push(issue);
    }
    if (draft.kind !== "run" || draft.stageEnabled === false) continue;
    const state = resolveStudyWorkflowStateBefore(drafts, index);
    const activeSincDrives = activeSincDrivesBefore(drafts, index, draft.stageId);
    const responseAnalysis = state.fftResponse?.analysis;
    if (responseAnalysis === "unsupported") {
      issues.push({ index, message: "The imported response analysis is unrecognized; its raw request is preserved and no Gamma sampling contract is inferred.", severity: "error" });
    }
    if (responseAnalysis === "finite_k") {
      const m = state.outputs.find((output) => output.quantity === "m" && output.outputKind === "field");
      const h = state.outputs.find((output) => output.quantity === "H_drive" && output.outputKind === "field");
      if (!m || !h) {
        issues.push({ index, message: "Finite-k response requires active field autosave for both m and H_drive.", severity: "error" });
      } else if (!Number.isFinite(m.everySeconds) || !Number.isFinite(h.everySeconds) || !(m.everySeconds! > 0) || !(h.everySeconds! > 0) || m.everySeconds !== h.everySeconds) {
        issues.push({ index, message: "Finite-k m and H_drive field clocks must resolve to the same positive sampling period.", severity: "error" });
      } else {
        const fieldNyquistHz = 1 / (2 * m.everySeconds!);
        for (const drive of activeSincDrives) {
          const cutoffHz = drive.fieldDrive.waveform.kind === "sinc_pulse"
            ? drive.fieldDrive.waveform.cutoff_hz
            : 0;
          if (Number.isFinite(fieldNyquistHz) && cutoffHz > 0) {
            if (fieldNyquistHz < cutoffHz) {
              issues.push({
                index,
                message: `Finite-k field sampling violates Nyquist for antenna ${drive.fieldDrive.id}: ${cutoffHz} Hz cutoff exceeds ${fieldNyquistHz} Hz Nyquist.`,
                severity: "error",
              });
            } else if (fieldNyquistHz < 1.3 * cutoffHz) {
              issues.push({
                index,
                message: `Finite-k field sampling has minimal Nyquist guard band for antenna ${drive.fieldDrive.id} (f_Nyq = ${fieldNyquistHz} Hz < 1.3 × ${cutoffHz} Hz); sinc sidelobes may alias near cutoff.`,
                severity: "warning",
              });
            }
          }
        }
      }
    }
    if (responseAnalysis === "gamma" && !state.tableAutosave) {
      issues.push({
        index,
        message:
          "FFT response is ON, but no preceding Table autosave ON stage defines t_sampling.",
        severity: "error",
      });
      continue;
    }
    if (responseAnalysis === "gamma" && state.tableAutosave) {
      const quantities = new Set(
        state.tableAutosave.quantities.map((quantity) => quantity.toLowerCase()),
      );
      if (!quantities.has(state.fftResponse?.responseComponent ?? "")) {
        issues.push({
          index,
          message: `FFT response component ${state.fftResponse?.responseComponent ?? "unknown"} is missing from the active table quantities.`,
          severity: "error",
        });
      }
    }
    for (const output of state.outputs) {
      if (
        output.samplingMode === "auto_sinc_cutoff" &&
        output.autoSampling?.status === "unresolved"
      ) {
        issues.push({
          index,
          message: `Automatic sampling for output ${output.quantity} is unresolved: no active sinc drive with a finite positive cutoff applies to this Run.`,
          severity: "error",
        });
      } else if (
        output.samplingMode === "explicit" &&
        (output.everySeconds === null ||
          !Number.isFinite(output.everySeconds) ||
          output.everySeconds <= 0)
      ) {
        issues.push({
          index,
          message: `Autosave output ${output.quantity} explicit period must be a finite positive duration.`,
          severity: "error",
        });
      }
    }
    if (!state.tableAutosave) continue;
    if (
      state.tableAutosave.samplingMode === "auto_sinc_cutoff" &&
      state.tableAutosave.autoSampling?.status === "unresolved"
    ) {
      issues.push({
        index,
        message:
          "Automatic sampling is unresolved: no active sinc drive with a finite positive cutoff applies to this Run.",
        severity: "error",
      });
      continue;
    }
    if (
      state.tableAutosave.samplingMode === "explicit" &&
      (state.tableAutosave.samplePeriodS === null ||
        !Number.isFinite(state.tableAutosave.samplePeriodS) ||
        state.tableAutosave.samplePeriodS <= 0)
    ) {
      issues.push({
        index,
        message:
          "Active table autosave explicit t_sampling must be a finite positive duration.",
        severity: "error",
      });
      continue;
    }
    if (
      state.tableAutosave.samplePeriodS === null ||
      !Number.isFinite(state.tableAutosave.samplePeriodS) ||
      state.tableAutosave.samplePeriodS <= 0
    ) {
      continue;
    }
    const nyquistHz = 1 / (2 * state.tableAutosave.samplePeriodS);
    for (const drive of activeSincDrives) {
      const cutoffHz = drive.fieldDrive.waveform.kind === "sinc_pulse"
        ? drive.fieldDrive.waveform.cutoff_hz
        : 0;
      if (Number.isFinite(nyquistHz) && cutoffHz > 0) {
        if (nyquistHz < cutoffHz) {
          issues.push({
            index,
            message: `Active t_sampling violates Nyquist for antenna ${drive.fieldDrive.id}: ${cutoffHz} Hz cutoff exceeds ${nyquistHz} Hz Nyquist.`,
            severity: "error",
          });
        } else if (nyquistHz < 1.3 * cutoffHz) {
          issues.push({
            index,
            message: `Active t_sampling has minimal Nyquist guard band for antenna ${drive.fieldDrive.id} (f_Nyq = ${nyquistHz} Hz < 1.3 × ${cutoffHz} Hz); sinc sidelobes may alias near cutoff.`,
            severity: "warning",
          });
        }
      }
    }
  }
  return issues;
}

function activeSincDrivesBefore(
  drafts: readonly StudyStageDraft[],
  runIndex: number,
  runStageId: string,
): StudyStageDraft[] {
  return drafts.slice(0, runIndex).filter((candidate) => {
    if (
      candidate.stageEnabled === false ||
      candidate.kind !== "add_field_drive" ||
      !candidate.fieldDrive.enabled ||
      candidate.fieldDrive.waveform.kind !== "sinc_pulse"
    ) {
      return false;
    }
    const activation = candidate.fieldDrive.activation;
    return (
      activation.kind === "all_time_evolution" ||
      activation.stage_ids.includes(runStageId)
    );
  });
}

function automaticSamplingContext(
  drafts: readonly StudyStageDraft[],
  runIndex: number,
): {
  result: AutoSincSamplingResult;
  sourceDriveIds: readonly string[];
} {
  const run = drafts[runIndex];
  const drives = run?.kind === "run"
    ? activeSincDrivesBefore(drafts, runIndex, run.stageId)
    : [];
  return {
    result: resolveAutoSincSampling({
      cutoffHz: drives.map((drive) =>
        drive.fieldDrive.waveform.kind === "sinc_pulse"
          ? drive.fieldDrive.waveform.cutoff_hz
          : Number.NaN,
      ),
    }),
    sourceDriveIds: drives.map((drive) => drive.fieldDrive.id),
  };
}

function readySamplePeriod(result: AutoSincSamplingResult): number | null {
  return result.status === "ready" ? result.samplePeriodS : null;
}

function commaSeparatedValues(value: string): string[] {
  return value
    .split(",")
    .map((entry) => entry.trim())
    .filter(Boolean);
}

function positiveNumber(value: string): number {
  const parsed = Number(value);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : Number.NaN;
}

function finiteFraction(value: string): number {
  const parsed = Number(value);
  return Number.isFinite(parsed) && parsed >= 0 && parsed < 1
    ? parsed
    : Number.NaN;
}
