import type { JsonValue } from "@/kernel/api/apiTypes";
import type { Selection } from "@/kernel/selection/selectionTypes";

import type { InspectorNotice } from "../../../template";
import {
  createDefaultStudyStageDraft,
  isFloquetSpinWaveBc,
  usesCoupledPoissonWorkspace,
  validateStudyStageDraft,
  type StudyStageDraft,
} from "../../../panels/StudyStageAuthoringModel";
import { directP2PredecessorIssue } from "../../../panels/stages/studyWorkflowState";
import { serializeStageEnabled } from "../../../panels/stages/StageSharedControls";
import {
  SUPPORTED_FREQUENCY_RESPONSE_SOLVER_METHODS,
  type FrequencyResponseSolverMethod,
  DEFAULT_CANONICAL_K_PATH,
  parseExplicitFrequencySweepHz,
  type SpectralStageTestSnapshot,
  type SpectralValidationContext,
  type EigenmodesStageSpecDraft,
  parseSpectralVec3,
  parseFirstBiasSampleTesla,
  formatBiasFieldApmLine,
  syncFirstBiasLineApm,
  parseKPathSamplesPerSegment,
  formatKPathWithSamples,
  parseKGridMetadata,
  buildKGridSamplingJson,
  buildSweepFrequenciesCsv,
  toEigenmodesStudyStageDraft,
} from "./spectralStageShared";
export function buildHydratedEigenmodesBaseline({
  requestedDevice,
  requestedPrecision,
  selectedStageDraft,
  selectedStageIndex,
  selection,
  stageDrafts,
}: {
  requestedDevice: string;
  requestedPrecision: string;
  selectedStageDraft: StudyStageDraft | null;
  selectedStageIndex: number;
  selection: Selection;
  stageDrafts: readonly StudyStageDraft[];
}): EigenmodesStageSpecDraft {
  const globalDraft = { requestedDevice, requestedPrecision };
    const d: Partial<StudyStageDraft> =
      selectedStageDraft?.kind === "eigenmodes" ? selectedStageDraft : {};
    const stageId =
      d.stageId ||
      (selection.ref?.type === "study-stage" && selection.ref.stageId
        ? selection.ref.stageId
        : `eigen_${selectedStageIndex + 1}`);
    const precision: "double" | "single" =
      globalDraft.requestedPrecision === "single" ? "single" : "double";
    const hasPrecedingRelax = stageDrafts
      .slice(0, Math.max(0, selectedStageIndex))
      .some((s) => s.kind === "relax");
    const knownBc =
      d.bc === "free" ||
      d.bc === "pinned" ||
      d.bc === "periodic_1d" ||
      d.bc === "periodic_2d" ||
      d.bc === "floquet" ||
      !d.bc?.trim();
    const calculationMode: EigenmodesStageSpecDraft["calculationMode"] =
      d.calculationMode === "free_modes"
        ? "free_modes"
        : d.calculationMode === "dispersion_modal"
          ? "dispersion_modal"
          : "fmr_modal";
    const kPathRaw = d.kPath?.trim() ?? "";
    const kSamplingMode: EigenmodesStageSpecDraft["kSamplingMode"] = kPathRaw
      ? "k_path"
      : d.kSampling?.trim()
        ? "k_grid"
        : d.kVector?.trim()
          ? "single_k"
          : calculationMode === "dispersion_modal"
            ? "k_path"
            : "none";
    const resolvedKPath = kPathRaw || DEFAULT_CANONICAL_K_PATH;

    return {
      stageId,
      stageEnabled: d.stageEnabled ?? true,
      preservedMechanics: d.preservedMechanics,
      calculationMode,
      equilibriumSource:
        d.equilibriumSource === "provided"
          ? "provided"
          : d.equilibriumSource === "artifact"
            ? "artifact"
            : "relax",
      equilibriumArtifact: d.equilibriumArtifact ?? "",
      enableBiasSweep: Boolean(d.biasFieldSamplesApm?.trim()),
      biasSampleFieldTesla: parseFirstBiasSampleTesla(
        d.biasFieldSamplesApm,
        [0, 0, 0.05],
      ),
      biasFieldSamplesApmText: d.biasFieldSamplesApm ?? "",
      biasEquilibriumPolicy:
        d.biasFieldEquilibriumPolicy === "continuation"
          ? "continuation"
          : "relax_each",
      biasContinuationSeed:
        d.biasFieldContinuationSeed === "previous_accepted_equilibrium"
          ? "previous_accepted_equilibrium"
          : "initial_state",
      operator: d.operator === "bdmm" ? "bdmm" : d.operator === "full_2x2" ? "full_2x2" : "linearized_llg",
      bdmmHarmonics: d.bdmmHarmonics ?? "",
      bdmmThicknessModes: d.bdmmThicknessModes ?? "",
      includeDemag: d.includeDemag ?? true,
      dampingPolicy: d.dampingPolicy === "include" ? "include" : "ignore",
      lateralBc: knownBc
        ? ((d.bc as EigenmodesStageSpecDraft["lateralBc"] | undefined) || "free")
        : "custom",
      customBcText: knownBc ? "" : d.bc ?? "",
      magnetostaticBc:
        d.magnetostaticBc === "periodic_airbox_k0" ||
        d.magnetostaticBc === "floquet_airbox"
          ? d.magnetostaticBc
          : "open",
      kSamplingMode,
      kVectorRadPerM: parseSpectralVec3(d.kVector ?? "", [0, 0, 0]),
      kPathHighSymmetry: resolvedKPath,
      kSamplingJson: d.kSampling ?? "",
      kSamplesPerSegment: parseKPathSamplesPerSegment(resolvedKPath, 31),
      modeCount: Number(d.count) || 10,
      spectralTarget:
        d.target === "nearest" || d.target === "near_frequency"
          ? "nearest"
          : d.target === "frequency_window"
            ? "frequency_window"
            : "lowest",
      targetFrequencyHz: Number(d.targetFrequency) || 8e9,
      windowMinHz: d.frequencyMin?.trim() && Number.isFinite(Number(d.frequencyMin))
        ? Number(d.frequencyMin) : 2e9,
      windowMaxHz: Number(d.frequencyMax) || 20e9,
      maxKrylovIterations: Number(d.maxSteps) || 500,
      normalization:
        d.normalization === "unit_l2" ? "unit_l2" : "unit_max_amplitude",
      stageMagnetizationAssignments: d.stageMagnetizationAssignments,
      resolvedDeviceLabel: `Requested ${globalDraft.requestedDevice || "auto"}`,
      precision,
      hasPrecedingRelax,
    };
}

export function createFallbackEigenmodesBaseline(
  stageId: string,
  testSnapshot?: SpectralStageTestSnapshot,
): EigenmodesStageSpecDraft {
  return {
      stageId,
      stageEnabled: true,
      calculationMode: "fmr_modal",
      equilibriumSource: "relax",
      equilibriumArtifact: "",
      enableBiasSweep: false,
      biasSampleFieldTesla: [0, 0, 0.05],
      biasFieldSamplesApmText: "",
      biasEquilibriumPolicy: "relax_each",
      biasContinuationSeed: "initial_state",
      operator: "linearized_llg",
      bdmmHarmonics: "",
      bdmmThicknessModes: "",
      includeDemag: true,
      dampingPolicy: "ignore",
      lateralBc: "free",
      customBcText: "",
      magnetostaticBc: "open",
      kSamplingMode: "k_path",
      kVectorRadPerM: [0, 0, 0],
      kPathHighSymmetry: DEFAULT_CANONICAL_K_PATH,
      kSamplingJson: "",
      kSamplesPerSegment: 31,
      modeCount: 10,
      spectralTarget: "lowest",
      targetFrequencyHz: 8e9,
      windowMinHz: 2e9,
      windowMaxHz: 20e9,
      maxKrylovIterations: 500,
      normalization: "unit_max_amplitude",
      stageMagnetizationAssignments: undefined,
      resolvedDeviceLabel: testSnapshot?.resolvedDeviceLabel ?? "Auto → GPU (CUDA)",
      precision: testSnapshot?.precision ?? "double",
      hasPrecedingRelax: testSnapshot?.hasPrecedingRelax ?? true,
  };
}

export function buildEigenmodesStageNotices({
  d,
  lastAuthoringError,
  onSwitchPrecisionToDouble,
  validationContext,
}: {
  d: EigenmodesStageSpecDraft;
  lastAuthoringError: string | null;
  onSwitchPrecisionToDouble?: () => Promise<boolean>;
  validationContext?: SpectralValidationContext;
}): readonly InspectorNotice<EigenmodesStageSpecDraft>[] {
        const list: InspectorNotice<EigenmodesStageSpecDraft>[] = [];
        if (lastAuthoringError) {
          list.push({
            id: "authoring-error",
            tone: "err",
            text: lastAuthoringError,
          });
        }
        if (d.precision !== "double") {
          list.push({
            id: "fp64-required",
            tone: "err",
            text: "Linearized modal eigensolvers require double precision (FP64).",
            quickFix: {
              label: "Switch Study Precision to FP64",
              onApply: async (ctx) => {
                ctx.setField("precision", "double");
                if (onSwitchPrecisionToDouble) {
                  await onSwitchPrecisionToDouble();
                }
              },
            },
          });
        }
        if (d.equilibriumSource === "relax" && !d.hasPrecedingRelax) {
          list.push({
            id: "missing-relax",
            tone: "warn",
            text: "Equilibrium source references a preceding Relax stage, which is not yet in the pipeline.",
            quickFix: {
              label: "Use current runtime state",
              onApply: (ctx) => ctx.setField("equilibriumSource", "provided"),
            },
          });
        }
        const stageDraft = toEigenmodesStudyStageDraft(d, undefined, validationContext?.backend);
        const issues = validateStudyStageDraft(stageDraft, validationContext);
        for (let i = 0; i < issues.length; i += 1) {
          const issue = issues[i]!;
          if (list.some((existing) => existing.text === issue.message)) continue;
          list.push({
            id: `stage-validation-${i}`,
            tone: issue.severity === "error" ? "err" : "warn",
            text: issue.message,
          });
        }
        return list;
}

export function deriveEigenmodesFieldPatch<K extends keyof EigenmodesStageSpecDraft>(
  key: K,
  value: EigenmodesStageSpecDraft[K],
  nextDraft: EigenmodesStageSpecDraft,
  backend?: string,
): Partial<EigenmodesStageSpecDraft> | null {
        if (key === "operator" && value === "bdmm") {
          if (backend === "fem") {
            return {
              dampingPolicy: "ignore",
              lateralBc: nextDraft.lateralBc === "custom" && isFloquetSpinWaveBc(nextDraft.customBcText) ? "custom" : "floquet",
              magnetostaticBc: nextDraft.includeDemag ? "floquet_airbox" : "open",
              normalization: "unit_l2",
              equilibriumSource: nextDraft.equilibriumSource === "artifact" ? "relax" : nextDraft.equilibriumSource,
              enableBiasSweep: false,
              calculationMode: "dispersion_modal",
              kSamplingMode: "k_path",
              spectralTarget: "frequency_window",
            };
          }
          return {
            includeDemag: true,
            dampingPolicy: "ignore",
            lateralBc: "floquet",
            magnetostaticBc: "open",
            normalization: "unit_l2",
            equilibriumSource: nextDraft.equilibriumSource === "artifact" ? "relax" : nextDraft.equilibriumSource,
            enableBiasSweep: false,
            calculationMode: "dispersion_modal",
            kSamplingMode: nextDraft.kSamplingMode === "none" ? "k_path" : nextDraft.kSamplingMode,
          };
        }
        if (key === "includeDemag" && backend === "fem" && nextDraft.operator === "bdmm") {
          return { magnetostaticBc: value ? "floquet_airbox" : "open" };
        }
        if (key === "lateralBc" && value === "custom" && backend === "fem" && nextDraft.operator === "bdmm") {
          return {
            customBcText: isFloquetSpinWaveBc(nextDraft.customBcText) ? nextDraft.customBcText :
              '{"kind":"floquet","pair_ids":[],"phase_convention":"exp_minus_i_k_dot_delta_r"}',
          };
        }
        if (key === "enableBiasSweep" && value === true) {
          if (!nextDraft.biasFieldSamplesApmText.trim()) {
            return {
              biasFieldSamplesApmText: formatBiasFieldApmLine(
                nextDraft.biasSampleFieldTesla,
              ),
            };
          }
          return null;
        }
        if (key === "biasSampleFieldTesla") {
          const vec = value as readonly [number, number, number];
          return {
            biasFieldSamplesApmText: syncFirstBiasLineApm(
              nextDraft.biasFieldSamplesApmText,
              vec,
            ),
          };
        }
        if (key === "biasFieldSamplesApmText") {
          return {
            biasSampleFieldTesla: parseFirstBiasSampleTesla(
              String(value ?? ""),
              nextDraft.biasSampleFieldTesla,
            ),
          };
        }
        if (key === "kSamplesPerSegment") {
          const samples = Number(value);
          if (Number.isFinite(samples) && samples >= 2) {
            return {
              kPathHighSymmetry: formatKPathWithSamples(
                nextDraft.kPathHighSymmetry,
                samples,
              ),
            };
          }
          return null;
        }
        if (key === "kPathHighSymmetry") {
          const parsedSamples = parseKPathSamplesPerSegment(
            String(value ?? ""),
            nextDraft.kSamplesPerSegment,
          );
          if (parsedSamples !== nextDraft.kSamplesPerSegment) {
            return { kSamplesPerSegment: parsedSamples };
          }
          return null;
        }
        if (
          key === "calculationMode" &&
          value === "dispersion_modal" &&
          nextDraft.kSamplingMode === "none"
        ) {
          return { kSamplingMode: "k_path" as const };
        }
        return null;
}

export interface FrequencyResponseStageSpecDraft {
  preservedMechanics?: StudyStageDraft["preservedMechanics"];
  preservedFrequencyFields?: StudyStageDraft["preservedFrequencyFields"];
  stageId: string;
  stageEnabled: boolean;
  calculationMode: "fmr_response" | "response_map";
  equilibriumSource: "relax" | "provided" | "artifact";
  equilibriumArtifact: string;
  includeDemag: boolean;
  dampingPolicy: "ignore" | "include";
  lateralBc: "free" | "pinned" | "periodic" | "floquet" | "custom";
  customBcText: string;
  magnetostaticBc: "open" | "periodic_airbox_k0" | "floquet_airbox";
  excitationFieldApm: readonly [number, number, number];
  excitationPhaseRad: number;
  sweepMode: "range_lin" | "range_log" | "explicit_list";
  sweepMinHz: number;
  sweepMaxHz: number;
  sweepCount: number;
  explicitFrequenciesText: string;
  kVectorRadPerM: readonly [number, number, number];
  kGridCountX: number;
  kGridMaxRadPerM: number;
  kSamplingJson: string;
  // Direct P2 is imported from Python and is not a generic solver choice.
  solverMethod: FrequencyResponseSolverMethod | "lagrange_direct_fp32";
  solverPreconditioner?: string;
  solverPreconditionerWorkspaceBytes?: string;
  normalization: "unit_l2" | "unit_max_amplitude";
  observable:
    | "susceptibility_tensor"
    | "m_complex"
    | "absorbed_power_density"
    | "response_amplitude"
    | "response_phase"
    | "custom";
  customObservableKey: string;
  stageMagnetizationAssignments: JsonValue | undefined;
  resolvedDeviceLabel: string;
  precision: "double" | "single";
  hasPrecedingRelax: boolean;
}

export function toFrequencyResponseStudyStageDraft(
  draft: FrequencyResponseStageSpecDraft,
  base?: StudyStageDraft,
): StudyStageDraft {
  const seed = base ?? createDefaultStudyStageDraft("frequency_response", 0);
  const preserveDirect = seed.solverMethod === "lagrange_direct_fp32";
  const isFloquetBc =
    draft.lateralBc === "floquet" ||
    (draft.lateralBc === "custom" && isFloquetSpinWaveBc(draft.customBcText));
  const resolvedKSampling = draft.kSamplingJson;
  const resolvedKVector =
    isFloquetBc || draft.kVectorRadPerM.some((c) => c !== 0)
      ? draft.kVectorRadPerM.join(", ")
      : "";
  const frequenciesHz =
    draft.sweepMode === "explicit_list"
      ? parseExplicitFrequencySweepHz(draft.explicitFrequenciesText).frequenciesHz.join(
          ", ",
        ) || draft.explicitFrequenciesText
      : buildSweepFrequenciesCsv(
          draft.sweepMode,
          draft.sweepMinHz,
          draft.sweepMaxHz,
          draft.sweepCount,
        );

  return {
    ...seed,
    preservedMechanics: draft.preservedMechanics ?? seed.preservedMechanics,
    preservedFrequencyFields:
      draft.preservedFrequencyFields ?? seed.preservedFrequencyFields,
    kind: "frequency_response",
    stageId: draft.stageId,
    stageEnabled: serializeStageEnabled(draft.stageEnabled, base),
    calculationMode: draft.calculationMode,
    equilibriumSource: draft.equilibriumSource,
    equilibriumArtifact:
      draft.equilibriumSource === "artifact" ? draft.equilibriumArtifact : "",
    includeDemag: draft.includeDemag,
    dampingPolicy: draft.dampingPolicy,
    bc: draft.lateralBc === "custom" ? draft.customBcText : draft.lateralBc,
    magnetostaticBc: draft.magnetostaticBc,
    kVector: resolvedKVector,
    kSampling: resolvedKSampling,
    excitationField: draft.excitationFieldApm.join(", "),
    excitationPhaseRad: String(draft.excitationPhaseRad),
    frequenciesHz,
    // Direct P2 has no editable preconditioner. Preserve the script's policy on save.
    solverMethod: preserveDirect ? seed.solverMethod : draft.solverMethod,
    solverPreconditioner: preserveDirect
      ? seed.solverPreconditioner
      : draft.solverPreconditioner ?? seed.solverPreconditioner,
    solverPreconditionerWorkspaceBytes: preserveDirect
      ? seed.solverPreconditionerWorkspaceBytes
      : draft.solverPreconditionerWorkspaceBytes ?? seed.solverPreconditionerWorkspaceBytes,
    normalization: draft.normalization,
    observable:
      draft.observable === "custom"
        ? draft.customObservableKey || "susceptibility_tensor"
        : draft.observable,
    stageMagnetizationAssignments: draft.stageMagnetizationAssignments,
  };
}


export function buildHydratedFrequencyResponseBaseline({
  requestedDevice,
  requestedPrecision,
  selectedStageDraft,
  selectedStageIndex,
  selection,
  stageDrafts,
}: {
  requestedDevice: string;
  requestedPrecision: string;
  selectedStageDraft: StudyStageDraft | null;
  selectedStageIndex: number;
  selection: Selection;
  stageDrafts: readonly StudyStageDraft[];
}): FrequencyResponseStageSpecDraft {
  const globalDraft = { requestedDevice, requestedPrecision };
    const d: Partial<StudyStageDraft> =
      selectedStageDraft?.kind === "frequency_response" ? selectedStageDraft : {};
    const stageId =
      d.stageId ||
      (selection.ref?.type === "study-stage" && selection.ref.stageId
        ? selection.ref.stageId
        : `freq_${selectedStageIndex + 1}`);
    const precision: "double" | "single" =
      globalDraft.requestedPrecision === "single" ? "single" : "double";
    const hasPrecedingRelax = d.solverMethod === "lagrange_direct_fp32"
      ? directP2PredecessorIssue(stageDrafts, selectedStageIndex) === null
      : stageDrafts.slice(0, Math.max(0, selectedStageIndex)).some((s) => s.kind === "relax");
    const hasAuthoredSweep = Boolean(d.frequenciesHz?.trim());
    const parsedExplicit = hasAuthoredSweep
      ? parseExplicitFrequencySweepHz(d.frequenciesHz ?? "")
      : { frequenciesHz: [], error: null };
    const freqs = parsedExplicit.frequenciesHz;
    const kGridMeta = parseKGridMetadata(d.kSampling);
    const solverMethod = d.solverMethod === "lagrange_direct_fp32"
      ? d.solverMethod
      : SUPPORTED_FREQUENCY_RESPONSE_SOLVER_METHODS.find((method) => method === d.solverMethod) ?? "auto";
    const rawBc = d.bc?.trim() ?? "";
    const migratedBc =
      rawBc === "periodic_1d" || rawBc === "periodic_2d" ? "periodic" : rawBc;
    const knownBc =
      migratedBc === "free" ||
      migratedBc === "pinned" ||
      migratedBc === "periodic" ||
      migratedBc === "floquet" ||
      !migratedBc;
    const rawObs = d.observable?.trim() ?? "";
    const migratedObs =
      rawObs === "spatial_average_m"
        ? "m_complex"
        : rawObs === "absorbed_power"
          ? "absorbed_power_density"
          : rawObs;
    const knownObs =
      migratedObs === "susceptibility_tensor" ||
      migratedObs === "m_complex" ||
      migratedObs === "absorbed_power_density" ||
      migratedObs === "response_amplitude" ||
      migratedObs === "response_phase" ||
      !migratedObs;
    return {
      stageId,
      stageEnabled: d.stageEnabled ?? true,
      preservedMechanics: d.preservedMechanics,
      preservedFrequencyFields: d.preservedFrequencyFields,
      calculationMode: "fmr_response",
      equilibriumSource:
        d.equilibriumSource === "relax"
          ? "relax"
          : d.equilibriumSource === "artifact"
            ? "artifact"
            : "provided",
      equilibriumArtifact: d.equilibriumArtifact ?? "",
      includeDemag: d.includeDemag ?? true,
      dampingPolicy: d.dampingPolicy === "ignore" ? "ignore" : "include",
      lateralBc: knownBc
        ? ((migratedBc as FrequencyResponseStageSpecDraft["lateralBc"] | undefined) || "free")
        : "custom",
      customBcText: knownBc ? "" : d.bc ?? "",
      magnetostaticBc:
        d.magnetostaticBc === "periodic_airbox_k0" ||
        d.magnetostaticBc === "floquet_airbox"
          ? d.magnetostaticBc
          : "open",
      excitationFieldApm: parseSpectralVec3(
        d.excitationField ?? "",
        [0, 795.77, 0],
      ),
      excitationPhaseRad: Number(d.excitationPhaseRad) || 0,
      sweepMode: hasAuthoredSweep ? "explicit_list" : "range_lin",
      sweepMinHz: freqs[0] ?? 1e9,
      sweepMaxHz: freqs.at(-1) ?? 25e9,
      sweepCount: freqs.length >= 2 ? freqs.length : 241,
      explicitFrequenciesText: d.frequenciesHz || "2.5GHz, 5GHz, 10GHz",
      kVectorRadPerM: parseSpectralVec3(d.kVector ?? "", [0, 0, 0]),
      kGridCountX: kGridMeta.countX,
      kGridMaxRadPerM: kGridMeta.maxRadPerM,
      kSamplingJson: d.kSampling ?? "",
      solverMethod,
      solverPreconditioner: d.solverPreconditioner ?? "",
      solverPreconditionerWorkspaceBytes: d.solverPreconditionerWorkspaceBytes ?? "",
      normalization:
        d.normalization === "unit_l2" ? "unit_l2" : "unit_max_amplitude",
      observable: knownObs
        ? ((migratedObs as FrequencyResponseStageSpecDraft["observable"] | undefined) ||
          "susceptibility_tensor")
        : "custom",
      customObservableKey: knownObs ? "" : d.observable ?? "",
      stageMagnetizationAssignments: d.stageMagnetizationAssignments,
      resolvedDeviceLabel: `Requested ${globalDraft.requestedDevice || "auto"}`,
      precision,
      hasPrecedingRelax,
    };
}

export function createFallbackFrequencyResponseBaseline(
  stageId: string,
  testSnapshot?: SpectralStageTestSnapshot,
): FrequencyResponseStageSpecDraft {
  return {
      stageId,
      stageEnabled: true,
      calculationMode: "fmr_response",
      equilibriumSource: "provided",
      equilibriumArtifact: "",
      includeDemag: true,
      dampingPolicy: "include",
      lateralBc: "free",
      customBcText: "",
      magnetostaticBc: "open",
      excitationFieldApm: [0, 795.77, 0],
      excitationPhaseRad: 0,
      sweepMode: "range_lin",
      sweepMinHz: 1e9,
      sweepMaxHz: 25e9,
      sweepCount: 241,
      explicitFrequenciesText: "2.5GHz, 5GHz, 10GHz",
      kVectorRadPerM: [0, 0, 0],
      kGridCountX: 64,
      kGridMaxRadPerM: 25e6,
      kSamplingJson: "",
      solverMethod: "auto",
      solverPreconditioner: "",
      solverPreconditionerWorkspaceBytes: "",
      normalization: "unit_max_amplitude",
      observable: "susceptibility_tensor",
      customObservableKey: "",
      stageMagnetizationAssignments: undefined,
      resolvedDeviceLabel: testSnapshot?.resolvedDeviceLabel ?? "Auto → GPU (CUDA)",
      precision: testSnapshot?.precision ?? "double",
      hasPrecedingRelax: testSnapshot?.hasPrecedingRelax ?? true,
  };
}

export function deriveFrequencyResponseFieldPatch<
  K extends keyof FrequencyResponseStageSpecDraft,
>(
  key: K,
  value: FrequencyResponseStageSpecDraft[K],
  nextDraft: FrequencyResponseStageSpecDraft,
): Partial<FrequencyResponseStageSpecDraft> | null {
        if (key === "solverPreconditioner" && !usesCoupledPoissonWorkspace(String(value ?? ""))) {
          return { solverPreconditionerWorkspaceBytes: "" };
        }
        if (key === "kGridCountX" || key === "kGridMaxRadPerM") {
          return {
            kSamplingJson: buildKGridSamplingJson(
              nextDraft.kSamplingJson,
              nextDraft.kGridCountX,
              nextDraft.kGridMaxRadPerM,
            ),
          };
        }
        if (key === "kSamplingJson") {
          const meta = parseKGridMetadata(String(value ?? ""));
          return {
            kGridCountX: meta.countX,
            kGridMaxRadPerM: meta.maxRadPerM,
          };
        }
        return null;
}
