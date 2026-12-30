import type {
  AnalysisInstance,
  AnalysisPresentationSettings,
  AnalysisTargetScope,
  AnalysisViewNode,
  AnalyticalModelInstance,
  AnalyticalReferenceBinding,
  AnalyticalReferencePresentation,
  AnalyzeWorkspaceState,
  ScientificModelProvenance,
} from "./analyzeWorkspaceTypes";

/**
 * Pure computational vs. presentational dependency DAG transitions (ADR 0096 Decision 4C & Correction #5).
 *
 * Guarantees:
 * 1. Editing an analysis instance's compute params marks ONLY that instance and downstream
 *    `instance_output` dependents stale — never linked analytical models.
 * 2. Editing a shared AnalyticalModelInstance marks the model, its `link` reference overlays,
 *    and `Comparison` / `Analytical Study` instances with `analytical_model` inputs stale —
 *    NEVER the host FFT / simulation analysis's own computed spectrum.
 * 3. Editing presentation settings (color, line style, visibility, axis ranges, display units)
 *    NEVER marks anything stale.
 * 4. Updating a DataSource revision marks ONLY instances bound to that source (and their
 *    transitive `instance_output` dependents) stale.
 * 5. `pin` and `copy` analytical references remain immune to edits on the original model.
 */

function nowIso(explicitNow?: string): string {
  return explicitNow ?? new Date().toISOString();
}

function collectDownstreamInstanceIds(
  instances: readonly AnalysisInstance[],
  seedInstanceIds: ReadonlySet<string>,
): Set<string> {
  const downstream = new Set<string>();
  const queue = Array.from(seedInstanceIds);

  while (queue.length > 0) {
    const currentId = queue.shift()!;
    for (const candidate of instances) {
      if (downstream.has(candidate.instanceId) || seedInstanceIds.has(candidate.instanceId)) {
        continue;
      }
      const dependsOnCurrent = candidate.inputBindings.some(
        (binding) =>
          binding.kind === "instance_output" && binding.instanceId === currentId,
      );
      if (dependsOnCurrent) {
        downstream.add(candidate.instanceId);
        queue.push(candidate.instanceId);
      }
    }
  }

  return downstream;
}

function markInstanceStaleIfComputed(
  instance: AnalysisInstance,
  reason: string,
  timestampIso: string,
): AnalysisInstance {
  if (instance.status === "ready" || instance.status === "stale") {
    return {
      ...instance,
      status: "stale",
      staleReason: reason,
      updatedAtIso: timestampIso,
    };
  }
  return {
    ...instance,
    updatedAtIso: timestampIso,
  };
}

export interface InstanceComputeEditPatch {
  readonly draftParams?: Readonly<Record<string, unknown>>;
  readonly targetScope?: AnalysisTargetScope;
  readonly sourceId?: string | null;
  readonly sourceRevision?: string | null;
  readonly inputBindings?: AnalysisInstance["inputBindings"];
  readonly staleReason?: string;
}

export function applyInstanceComputeEdit(
  state: AnalyzeWorkspaceState,
  instanceId: string,
  patch: InstanceComputeEditPatch,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  const target = state.instances.find((item) => item.instanceId === instanceId);
  if (!target) return state;

  const reason = patch.staleReason ?? "Analysis parameters changed since last Compute.";
  const downstreamIds = collectDownstreamInstanceIds(
    state.instances,
    new Set([instanceId]),
  );

  const nextInstances = state.instances.map((item) => {
    if (item.instanceId === instanceId) {
      const updated: AnalysisInstance = {
        ...item,
        ...(patch.draftParams !== undefined ? { draftParams: { ...patch.draftParams } } : {}),
        ...(patch.targetScope !== undefined ? { targetScope: patch.targetScope } : {}),
        ...(patch.sourceId !== undefined ? { sourceId: patch.sourceId } : {}),
        ...(patch.sourceRevision !== undefined ? { sourceRevision: patch.sourceRevision } : {}),
        ...(patch.inputBindings !== undefined ? { inputBindings: [...patch.inputBindings] } : {}),
        updatedAtIso: ts,
      };
      return markInstanceStaleIfComputed(updated, reason, ts);
    }
    if (downstreamIds.has(item.instanceId)) {
      return markInstanceStaleIfComputed(
        item,
        `Upstream analysis "${target.label}" parameters changed.`,
        ts,
      );
    }
    return item;
  });

  return {
    ...state,
    instances: nextInstances,
  };
}

/**
 * Presentation-only edit on an analysis instance (color, line style, axis bounds,
 * display units). Never transitions compute status to `stale`.
 */
export function applyInstancePresentationEdit(
  state: AnalyzeWorkspaceState,
  instanceId: string,
  presentationPatch: Partial<AnalysisPresentationSettings>,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  let changed = false;
  const nextInstances = state.instances.map((item) => {
    if (item.instanceId !== instanceId) return item;
    changed = true;
    return {
      ...item,
      presentation: {
        ...item.presentation,
        ...presentationPatch,
      },
      updatedAtIso: ts,
    };
  });
  return changed ? { ...state, instances: nextInstances } : state;
}

/**
 * Presentation-only edit on an attached analytical reference (`visible`, `colorToken`,
 * `lineStyle`). Never marks the host analysis or reference computation stale.
 */
export function applyReferencePresentationEdit(
  state: AnalyzeWorkspaceState,
  instanceId: string,
  referenceId: string,
  presentationPatch: Partial<AnalyticalReferencePresentation>,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  let changed = false;
  const nextInstances = state.instances.map((item) => {
    if (item.instanceId !== instanceId) return item;
    let refChanged = false;
    const nextRefs = item.analyticalRefs.map((ref) => {
      if (ref.referenceId !== referenceId) return ref;
      refChanged = true;
      return {
        ...ref,
        presentation: {
          ...ref.presentation,
          ...presentationPatch,
        },
      };
    });
    if (!refChanged) return item;
    changed = true;
    return {
      ...item,
      analyticalRefs: nextRefs,
      updatedAtIso: ts,
    };
  });
  return changed ? { ...state, instances: nextInstances } : state;
}

export interface AnalyticalModelComputeEditPatch {
  readonly formulationId?: string;
  readonly enabledEffects?: readonly string[];
  readonly draftParams?: Readonly<Record<string, number>>;
  readonly samplingSpec?: Readonly<Record<string, unknown>>;
  readonly executionMode?: AnalyticalModelInstance["executionMode"];
  readonly fitParameterModes?: AnalyticalModelInstance["fitParameterModes"];
  readonly staleReason?: string;
}

/**
 * Computational edit on a shared `AnalyticalModelInstance`.
 *
 * CRITICAL INVARIANT (Correction #5):
 * - Marks the analytical model itself `stale` (if previously computed).
 * - Marks `link` reference overlays pointing to this model `ref.status = "stale"`,
 *   leaving the host analysis (e.g. `FFT Spectrum`) strictly `ready`!
 * - Marks multi-input analyses (`Comparison` / `Analytical Study`) that declare an
 *   `analytical_model` computational input binding to this model `stale` (plus their
 *   downstream dependents).
 * - Leaves `copy` and `pin` references untouched.
 */
export function applyAnalyticalModelComputeEdit(
  state: AnalyzeWorkspaceState,
  modelInstanceId: string,
  patch: AnalyticalModelComputeEditPatch,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  const model = state.analyticalModels.find((m) => m.modelInstanceId === modelInstanceId);
  if (!model) return state;

  const reason = patch.staleReason ?? "Analytical model parameters changed since last Compute.";

  const nextModels: AnalyticalModelInstance[] = state.analyticalModels.map((m) => {
    if (m.modelInstanceId !== modelInstanceId) return m;
    const nextStatus: AnalyticalModelInstance["status"] =
      m.status === "ready" || m.status === "stale" ? "stale" : m.status;
    return {
      ...m,
      ...(patch.formulationId !== undefined ? { formulationId: patch.formulationId } : {}),
      ...(patch.enabledEffects !== undefined ? { enabledEffects: [...patch.enabledEffects] } : {}),
      ...(patch.draftParams !== undefined ? { draftParams: { ...patch.draftParams } } : {}),
      ...(patch.samplingSpec !== undefined ? { samplingSpec: { ...patch.samplingSpec } } : {}),
      ...(patch.executionMode !== undefined ? { executionMode: patch.executionMode } : {}),
      ...(patch.fitParameterModes !== undefined
        ? { fitParameterModes: { ...patch.fitParameterModes } }
        : {}),
      status: nextStatus,
      staleReason: nextStatus === "stale" ? reason : m.staleReason,
      updatedAtIso: ts,
    };
  });

  const directAnalyticalConsumerIds = new Set<string>();
  for (const instance of state.instances) {
    const hasAnalyticalInput = instance.inputBindings.some(
      (b) => b.kind === "analytical_model" && b.modelInstanceId === modelInstanceId,
    );
    if (hasAnalyticalInput) {
      directAnalyticalConsumerIds.add(instance.instanceId);
    }
  }
  const transitiveConsumers = collectDownstreamInstanceIds(
    state.instances,
    directAnalyticalConsumerIds,
  );

  const nextInstances = state.instances.map((instance) => {
    let refsChanged = false;
    const nextRefs: AnalyticalReferenceBinding[] = instance.analyticalRefs.map((ref) => {
      if (ref.bindingMode !== "link" || ref.targetModelInstanceId !== modelInstanceId) {
        return ref;
      }
      if (ref.status === "ready" || ref.status === "stale") {
        refsChanged = true;
        return {
          ...ref,
          status: "stale",
          staleReason: `Linked analytical model "${model.label}" parameters changed.`,
        };
      }
      return ref;
    });

    const isDirectConsumer = directAnalyticalConsumerIds.has(instance.instanceId);
    const isTransitiveConsumer = transitiveConsumers.has(instance.instanceId);

    if (isDirectConsumer || isTransitiveConsumer) {
      const staleInstance = markInstanceStaleIfComputed(
        refsChanged ? { ...instance, analyticalRefs: nextRefs } : instance,
        `Linked analytical model "${model.label}" changed.`,
        ts,
      );
      return staleInstance;
    }

    // Host analysis (e.g. FFT Spectrum) keeps its own `status` untouched!
    if (refsChanged) {
      return {
        ...instance,
        analyticalRefs: nextRefs,
        updatedAtIso: ts,
      };
    }

    return instance;
  });

  return {
    ...state,
    analyticalModels: nextModels,
    instances: nextInstances,
  };
}

/**
 * Presentation-only edit on a shared `AnalyticalModelInstance` (color/line style/visibility).
 * Never marks the model or any dependent analysis/reference stale.
 */
export function applyAnalyticalModelPresentationEdit(
  state: AnalyzeWorkspaceState,
  modelInstanceId: string,
  presentationPatch: Partial<AnalyticalReferencePresentation>,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  let changed = false;
  const nextModels = state.analyticalModels.map((m) => {
    if (m.modelInstanceId !== modelInstanceId) return m;
    changed = true;
    return {
      ...m,
      presentation: {
        ...m.presentation,
        ...presentationPatch,
      },
      updatedAtIso: ts,
    };
  });
  return changed ? { ...state, analyticalModels: nextModels } : state;
}

/**
 * Propagates a DataSource revision update strictly to analyses referencing that source
 * and their transitive `instance_output` dependents. Leaves analytical models and
 * unrelated analyses untouched.
 */
export function applySourceRevisionChange(
  state: AnalyzeWorkspaceState,
  sourceId: string,
  nextRevision: string,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  if (state.sourceRevisions[sourceId] === nextRevision) {
    return state;
  }

  const directDependentIds = new Set<string>();
  for (const instance of state.instances) {
    const matchesPrimary = instance.sourceId === sourceId;
    const matchesInput = instance.inputBindings.some(
      (b) => b.kind === "source_dataset" && (b.sourceId === sourceId || b.runId === sourceId),
    );
    if (matchesPrimary || matchesInput) {
      directDependentIds.add(instance.instanceId);
    }
  }
  const transitiveDependentIds = collectDownstreamInstanceIds(
    state.instances,
    directDependentIds,
  );

  const nextInstances = state.instances.map((instance) => {
    if (
      directDependentIds.has(instance.instanceId) ||
      transitiveDependentIds.has(instance.instanceId)
    ) {
      return markInstanceStaleIfComputed(
        {
          ...instance,
          ...(instance.sourceId === sourceId ? { sourceRevision: nextRevision } : {}),
        },
        `Source "${sourceId}" updated to revision ${nextRevision}.`,
        ts,
      );
    }
    return instance;
  });

  return {
    ...state,
    sourceRevisions: {
      ...state.sourceRevisions,
      [sourceId]: nextRevision,
    },
    instances: nextInstances,
  };
}

export interface MarkInstanceComputedInput {
  readonly resultDatasetId: string | null;
  readonly views: readonly AnalysisViewNode[];
  readonly activeViewId?: string | null;
}

/**
 * Publishes a freshly computed analysis result and marks downstream `instance_output`
 * consumers `stale` so they wait for explicit user Compute.
 */
export function markInstanceComputed(
  state: AnalyzeWorkspaceState,
  instanceId: string,
  input: MarkInstanceComputedInput,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  const target = state.instances.find((item) => item.instanceId === instanceId);
  if (!target) return state;

  const downstreamIds = collectDownstreamInstanceIds(
    state.instances,
    new Set([instanceId]),
  );

  const nextInstances = state.instances.map((item) => {
    if (item.instanceId === instanceId) {
      const nextViews = [...input.views];
      const nextActiveViewId =
        input.activeViewId !== undefined
          ? input.activeViewId
          : item.activeViewId && nextViews.some((v) => v.viewId === item.activeViewId)
            ? item.activeViewId
            : (nextViews[0]?.viewId ?? null);
      return {
        ...item,
        committedParams: { ...item.draftParams },
        computeRevision: item.computeRevision + 1,
        status: "ready" as const,
        staleReason: null,
        resultDatasetId: input.resultDatasetId,
        resultRevision: item.resultRevision + 1,
        views: nextViews,
        activeViewId: nextActiveViewId,
        lastError: null,
        updatedAtIso: ts,
      };
    }
    if (downstreamIds.has(item.instanceId)) {
      return markInstanceStaleIfComputed(
        item,
        `Upstream analysis "${target.label}" published a new result revision.`,
        ts,
      );
    }
    return item;
  });

  return {
    ...state,
    instances: nextInstances,
  };
}

export interface MarkAnalyticalModelComputedInput {
  readonly resultDatasetId: string | null;
  readonly provenance: ScientificModelProvenance;
}

/**
 * Publishes a freshly evaluated `AnalyticalModelInstance`. Marks linked reference
 * overlays and analytical-input comparisons stale so they can refresh on demand,
 * while keeping host simulation spectra `ready`.
 */
export function markAnalyticalModelComputed(
  state: AnalyzeWorkspaceState,
  modelInstanceId: string,
  input: MarkAnalyticalModelComputedInput,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  const target = state.analyticalModels.find((m) => m.modelInstanceId === modelInstanceId);
  if (!target) return state;

  const nextModels = state.analyticalModels.map((m) => {
    if (m.modelInstanceId !== modelInstanceId) return m;
    return {
      ...m,
      committedParams: { ...m.draftParams },
      computeRevision: m.computeRevision + 1,
      status: "ready" as const,
      staleReason: null,
      resultDatasetId: input.resultDatasetId,
      provenance: input.provenance,
      lastError: null,
      updatedAtIso: ts,
    };
  });

  const directAnalyticalConsumerIds = new Set<string>();
  for (const instance of state.instances) {
    if (
      instance.inputBindings.some(
        (b) => b.kind === "analytical_model" && b.modelInstanceId === modelInstanceId,
      )
    ) {
      directAnalyticalConsumerIds.add(instance.instanceId);
    }
  }
  const transitiveConsumers = collectDownstreamInstanceIds(
    state.instances,
    directAnalyticalConsumerIds,
  );

  const nextInstances = state.instances.map((instance) => {
    let refsChanged = false;
    const nextRefs = instance.analyticalRefs.map((ref) => {
      if (ref.bindingMode !== "link" || ref.targetModelInstanceId !== modelInstanceId) {
        return ref;
      }
      if (ref.status === "ready") {
        refsChanged = true;
        return {
          ...ref,
          status: "stale" as const,
          staleReason: `Linked analytical model "${target.label}" published a new evaluation.`,
        };
      }
      return ref;
    });

    if (
      directAnalyticalConsumerIds.has(instance.instanceId) ||
      transitiveConsumers.has(instance.instanceId)
    ) {
      return markInstanceStaleIfComputed(
        refsChanged ? { ...instance, analyticalRefs: nextRefs } : instance,
        `Analytical model "${target.label}" published a new evaluation.`,
        ts,
      );
    }
    return refsChanged ? { ...instance, analyticalRefs: nextRefs, updatedAtIso: ts } : instance;
  });

  return {
    ...state,
    analyticalModels: nextModels,
    instances: nextInstances,
  };
}
