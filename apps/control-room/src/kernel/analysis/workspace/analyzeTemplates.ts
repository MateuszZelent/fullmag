import type { AnalysisSource, AnalyzeModuleId } from "../analysisContextTypes";

import {
  ENTIRE_DOMAIN_TARGET_SCOPE,
  type AnalysisFolderNode,
  type AnalysisInputBinding,
  type AnalysisInstance,
  type AnalysisTargetScope,
  type AnalysisViewNode,
} from "./analyzeWorkspaceTypes";
import { wouldCreateInstanceCycle } from "./analyzeDependencyGraph";

export interface AnalyzeTemplateInstanceStep {
  /** Local key inside the template used to wire intra-template parent outputs. */
  readonly stepKey: string;
  readonly moduleId: AnalyzeModuleId;
  readonly label: string;
  readonly defaultViewKind: string;
  readonly defaultViewLabel: string;
  readonly defaultDraftParams?: Readonly<Record<string, unknown>>;
  /** Optional local `stepKey` of an earlier template step whose output feeds this step. */
  readonly parentStepKey?: string;
  readonly parentOutputId?: string;
  readonly inputRole?: string;
}

export interface AnalyzeStarterTemplate {
  readonly templateId: string;
  readonly title: string;
  readonly description: string;
  readonly category: string;
  readonly isCustom?: boolean;
  readonly steps: readonly AnalyzeTemplateInstanceStep[];
}

/**
 * Canonical starter templates defined in Spec 36 §3.
 *
 * Instantiating a template creates a folder and independent draft instances
 * in a single atomic transaction with ZERO automatic Compute scheduling.
 */
export const ANALYZE_STARTER_TEMPLATES: readonly AnalyzeStarterTemplate[] = [
  {
    templateId: "template.fmr-study",
    title: "FMR Study",
    description:
      "Time traces, FFT spectrum, and FMR resonance analysis. Calibration and field dependence require matching inputs.",
    category: "Spectroscopy",
    steps: [
      {
        stepKey: "traces",
        moduleId: "analysis.time-traces",
        label: "Time Traces",
        defaultViewKind: "time-traces",
        defaultViewLabel: "Traces & Table",
      },
      {
        stepKey: "fft",
        moduleId: "analysis.fft-spectrum",
        label: "FFT Spectrum",
        defaultViewKind: "spectrum",
        defaultViewLabel: "Spectrum",
      },
      {
        stepKey: "resonance",
        moduleId: "analysis.resonance",
        label: "FMR & Resonance",
        defaultViewKind: "fmr",
        defaultViewLabel: "FMR Spectrum",
        parentStepKey: "fft",
        parentOutputId: "spectrum",
        inputRole: "spectrum",
      },
    ],
  },
  {
    templateId: "template.spin-wave-study",
    title: "Spin Wave Study",
    description:
      "Space-time FFT transform and dispersion view wired from the transform output. IFC requires two wavevector axes.",
    category: "Spin Waves",
    steps: [
      {
        stepKey: "stfft",
        moduleId: "analysis.space-time-fft",
        label: "Space-Time FFT",
        defaultViewKind: "dsf",
        defaultViewLabel: "S(k, f)",
      },
      {
        stepKey: "dispersion",
        moduleId: "analysis.dispersion",
        label: "Dispersion & IFC",
        defaultViewKind: "dispersion",
        defaultViewLabel: "Dispersion",
        parentStepKey: "stfft",
        parentOutputId: "dsf",
        inputRole: "dispersion_input",
      },
    ],
  },
  {
    templateId: "template.skyrmion-dynamics",
    title: "Skyrmion Dynamics",
    description:
      "Core tracking and topological charge Q(t) bound to the same trajectory source.",
    category: "Magnetic Textures",
    steps: [
      {
        stepKey: "core",
        moduleId: "analysis.core-tracking",
        label: "Core Tracking",
        defaultViewKind: "core-tracking",
        defaultViewLabel: "Core Tracks & Events",
      },
      {
        stepKey: "charge",
        moduleId: "analysis.topological-charge",
        label: "Topological Charge",
        defaultViewKind: "topological-charge",
        defaultViewLabel: "Charge Q(t) & Q(z)",
      },
    ],
  },
  {
    templateId: "template.eigenmode-study",
    title: "Eigenmode Study",
    description:
      "Eigenmode spectrum analysis paired with a mode-overlap comparison draft.",
    category: "Eigenmodes",
    steps: [
      {
        stepKey: "eigen",
        moduleId: "analysis.eigensolve",
        label: "Eigenmode Analysis",
        defaultViewKind: "eigen-spectrum",
        defaultViewLabel: "Modes",
      },
      {
        stepKey: "overlap",
        moduleId: "analysis.mode-overlap",
        label: "Mode Overlap",
        defaultViewKind: "mode-overlap",
        defaultViewLabel: "Mode Overlap",
        parentStepKey: "eigen",
        parentOutputId: "eigen_spectrum",
        inputRole: "modes",
      },
    ],
  },
  {
    templateId: "template.hysteresis-study",
    title: "Hysteresis Study",
    description:
      "Ordered field-sweep branches, minor loops, coercivity, remanence, and point field inspection.",
    category: "Quasi-Static",
    steps: [
      {
        stepKey: "hysteresis",
        moduleId: "analysis.hysteresis",
        label: "Hysteresis Loop",
        defaultViewKind: "loop",
        defaultViewLabel: "M(H) Loop",
      },
    ],
  },
];

export interface PlanTemplateInstantiationInput {
  readonly template: AnalyzeStarterTemplate;
  readonly source?: AnalysisSource | null;
  readonly sourceRevision?: string | null;
  readonly folderLabel?: string;
  readonly parentFolderId?: string | null;
  readonly targetScope?: AnalysisTargetScope;
  readonly existingFolderCount?: number;
  readonly idFactory?: (prefix: string) => string;
  readonly timestampIso?: string;
  /** Optional predicate verifying all referenced module IDs are registered in the catalog. */
  readonly isModuleRegistered?: (moduleId: AnalyzeModuleId) => boolean;
}

export type PlanTemplateInstantiationResult =
  | {
      readonly ok: true;
      readonly folder: AnalysisFolderNode;
      readonly instances: readonly AnalysisInstance[];
      readonly warnings: readonly string[];
    }
  | {
      readonly ok: false;
      readonly error: string;
    };

let fallbackTemplateNonce = 0;

function defaultIdFactory(prefix: string): string {
  fallbackTemplateNonce += 1;
  return `${prefix}-${Date.now().toString(36)}-${fallbackTemplateNonce}`;
}

/**
 * Pure atomic planner for `analyze.instantiateTemplate` (Spec 36 §3 & §8).
 *
 * - Rejects empty templates, duplicate step keys, missing parent step keys,
 *   unregistered modules (when `isModuleRegistered` is given), and cycles
 *   BEFORE mutating any store state so failures roll back completely.
 * - Never fabricates fake revisions for uncomputed parent outputs: planned
 *   parent links are stored cleanly in `draftParams.plannedParentBinding` until
 *   the parent publishes a real output revision (Spec 36 §8).
 */
export function planTemplateInstantiation(
  input: PlanTemplateInstantiationInput,
): PlanTemplateInstantiationResult {
  const { template } = input;
  if (!template.steps || template.steps.length === 0) {
    return {
      ok: false,
      error: `Template "${template.title}" defines no analysis steps.`,
    };
  }

  const seenStepKeys = new Set<string>();
  for (const step of template.steps) {
    if (!step.stepKey.trim()) {
      return {
        ok: false,
        error: `Template "${template.title}" contains a step with an empty stepKey.`,
      };
    }
    if (seenStepKeys.has(step.stepKey)) {
      return {
        ok: false,
        error: `Template "${template.title}" contains duplicate stepKey "${step.stepKey}".`,
      };
    }
    seenStepKeys.add(step.stepKey);
    if (input.isModuleRegistered && !input.isModuleRegistered(step.moduleId)) {
      return {
        ok: false,
        error: `Template "${template.title}" requires unregistered module "${step.moduleId}".`,
      };
    }
  }

  for (const step of template.steps) {
    if (step.parentStepKey !== undefined) {
      if (step.parentStepKey === step.stepKey) {
        return {
          ok: false,
          error: `Template "${template.title}" step "${step.stepKey}" references itself.`,
        };
      }
      if (!seenStepKeys.has(step.parentStepKey)) {
        return {
          ok: false,
          error: `Template "${template.title}" step "${step.stepKey}" references unknown parent step "${step.parentStepKey}".`,
        };
      }
    }
  }

  const makeId = input.idFactory ?? defaultIdFactory;
  const ts = input.timestampIso ?? new Date().toISOString();
  const folderId = makeId("folder");
  const folder: AnalysisFolderNode = {
    folderId,
    label: input.folderLabel?.trim() || template.title,
    section: "analyses",
    parentFolderId: input.parentFolderId ?? null,
    sortOrder: input.existingFolderCount ?? 0,
    collapsed: false,
  };

  const stepInstanceIds = new Map<string, string>();
  for (const step of template.steps) {
    stepInstanceIds.set(step.stepKey, makeId("inst"));
  }

  const warnings: string[] = [];
  if (!input.source) {
    warnings.push("No data source bound yet — select a source on each draft before Compute.");
  }

  const source = input.source ?? null;
  const sourceRev = input.sourceRevision ?? null;
  const targetScope = input.targetScope ?? ENTIRE_DOMAIN_TARGET_SCOPE;

  const instances: AnalysisInstance[] = template.steps.map((step, index) => {
    const instanceId = stepInstanceIds.get(step.stepKey)!;
    const inputBindings: AnalysisInputBinding[] = [];
    const draftParams: Record<string, unknown> = {
      ...(step.defaultDraftParams ?? {}),
    };

    if (step.parentStepKey) {
      const parentInstanceId = stepInstanceIds.get(step.parentStepKey)!;
      // Spec 36 §8: do not fabricate a fake output revision before parent computes;
      // record the planned role/producer link in draft configuration for explicit binding once ready.
      draftParams.plannedParentBinding = {
        role: step.inputRole ?? "parent",
        producerInstanceId: parentInstanceId,
        outputId: step.parentOutputId ?? "primary",
      };
      // Also attach a topological link with empty revision only for cycle checking below.
    } else if (source && sourceRev) {
      inputBindings.push({
        kind: "source_dataset",
        runId:
          source.kind === "active-study" || source.kind === "saved-run"
            ? source.runId
            : source.id,
        datasetId: source.id,
        datasetRevision: sourceRev,
        sourceId: source.id,
        role: step.inputRole ?? "primary",
        label: source.label,
      });
    }

    const defaultView: AnalysisViewNode = {
      viewId: makeId("view"),
      kind: step.defaultViewKind,
      label: step.defaultViewLabel,
      outputKey: step.parentOutputId ?? step.defaultViewKind,
      requiresCompute: true,
    };

    return {
      instanceId,
      moduleId: step.moduleId,
      label: step.label,
      folderId,
      sortOrder: index,
      sourceId: step.parentStepKey ? null : (source?.id ?? null),
      sourceRevision: step.parentStepKey ? null : sourceRev,
      inputBindings,
      targetScope,
      draftParams,
      committedParams: null,
      committedSnapshot: null,
      activeAttempt: null,
      computeRevision: 0,
      status: "draft",
      staleReason: null,
      resultDatasetId: null,
      resultRevision: 0,
      views: [defaultView],
      activeViewId: defaultView.viewId,
      analyticalRefs: [],
      presentation: {},
      lastError: null,
      createdAtIso: ts,
      updatedAtIso: ts,
    };
  });

  // Verify planned parent edges are strictly acyclic (even for non-linear templates).
  const cycleCheckInstances: AnalysisInstance[] = instances.map((inst) => {
    const planned = inst.draftParams.plannedParentBinding as
      | { producerInstanceId?: string; outputId?: string }
      | undefined;
    if (!planned?.producerInstanceId) return inst;
    return {
      ...inst,
      inputBindings: [
        ...inst.inputBindings,
        {
          kind: "instance_output",
          instanceId: planned.producerInstanceId,
          outputId: planned.outputId ?? "primary",
          outputRevision: "0",
        },
      ],
    };
  });

  for (const inst of cycleCheckInstances) {
    if (wouldCreateInstanceCycle(cycleCheckInstances, inst.instanceId, inst.inputBindings)) {
      return {
        ok: false,
        error: `Template "${template.title}" contains a cyclic dependency involving "${inst.label}".`,
      };
    }
  }

  return {
    ok: true,
    folder,
    instances,
    warnings,
  };
}

export function findStarterTemplate(templateId: string): AnalyzeStarterTemplate | undefined {
  return ANALYZE_STARTER_TEMPLATES.find((t) => t.templateId === templateId);
}
