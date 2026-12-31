import type {
  AnalysisCommittedSnapshot,
  AnalysisComputeAttempt,
  AnalysisFolderNode,
  AnalysisInputBinding,
  AnalysisInstance,
  AnalysisInvocationSnapshot,
  AnalysisPresentationSettings,
  AnalysisTargetScope,
  AnalysisViewNode,
  AnalyticalModelCommittedSnapshot,
  AnalyticalModelComputeAttempt,
  AnalyticalModelInstance,
  AnalyticalModelInvocationSnapshot,
  AnalyticalReferenceBinding,
  AnalyticalReferencePresentation,
  AnalyzeWorkspaceState,
  ScientificModelProvenance,
  WorkspaceGraphValidationIssue,
} from "./analyzeWorkspaceTypes";

/**
 * Pure computational vs. presentational dependency DAG transitions
 * (ADR 0096 Decision 4C & Correction #5, spec 36 §5, Carbon Review #4).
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
 * 6. Carbon #4 (mid-run edits): `begin*Compute` freezes an invocation-time snapshot; edits
 *    during `"running"` keep `"running"` and never mutate the attempt snapshot; completion
 *    publishes `committedParams`/`committedSnapshot` strictly from invocation time and sets
 *    `"stale"` if the draft diverged mid-run; late/cancelled/superseded attempt responses are
 *    ignored cleanly.
 */

function nowIso(explicitNow?: string): string {
  return explicitNow ?? new Date().toISOString();
}

function deepClone<T>(value: T): T {
  if (value === null || value === undefined || typeof value !== "object") {
    return value;
  }
  if (Array.isArray(value)) {
    return value.map((item) => deepClone(item)) as unknown as T;
  }
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
    out[k] = deepClone(v);
  }
  return out as T;
}

function stableEquals(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (
    a === null ||
    b === null ||
    a === undefined ||
    b === undefined ||
    typeof a !== typeof b
  ) {
    return false;
  }
  if (typeof a !== "object") return false;
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) {
      return false;
    }
    for (let i = 0; i < a.length; i += 1) {
      if (!stableEquals(a[i], b[i])) return false;
    }
    return true;
  }
  const objA = a as Record<string, unknown>;
  const objB = b as Record<string, unknown>;
  const keysA = Object.keys(objA).filter((k) => objA[k] !== undefined);
  const keysB = Object.keys(objB).filter((k) => objB[k] !== undefined);
  if (keysA.length !== keysB.length) return false;
  for (const k of keysA) {
    if (!Object.prototype.hasOwnProperty.call(objB, k)) return false;
    if (!stableEquals(objA[k], objB[k])) return false;
  }
  return true;
}

function captureInstanceInvocationSnapshot(
  instance: AnalysisInstance,
  methodVersion?: string,
): AnalysisInvocationSnapshot {
  return {
    params: deepClone(instance.draftParams),
    targetScope: deepClone(instance.targetScope),
    sourceId: instance.sourceId,
    sourceRevision: instance.sourceRevision,
    inputBindings: deepClone(instance.inputBindings),
    ...(methodVersion !== undefined ? { methodVersion } : {}),
  };
}

function instanceDraftMatchesSnapshot(
  instance: AnalysisInstance,
  snapshot: AnalysisInvocationSnapshot,
): boolean {
  return (
    instance.sourceId === snapshot.sourceId &&
    instance.sourceRevision === snapshot.sourceRevision &&
    stableEquals(instance.draftParams, snapshot.params) &&
    stableEquals(instance.targetScope, snapshot.targetScope) &&
    stableEquals(instance.inputBindings, snapshot.inputBindings)
  );
}

function captureModelInvocationSnapshot(
  model: AnalyticalModelInstance,
): AnalyticalModelInvocationSnapshot {
  return {
    formulationId: model.formulationId,
    enabledEffects: [...model.enabledEffects],
    params: deepClone(model.draftParams),
    samplingSpec: deepClone(model.samplingSpec),
    executionMode: model.executionMode,
    fitParameterModes: deepClone(model.fitParameterModes),
  };
}

function modelDraftMatchesSnapshot(
  model: AnalyticalModelInstance,
  snapshot: AnalyticalModelInvocationSnapshot,
): boolean {
  return (
    model.formulationId === snapshot.formulationId &&
    model.executionMode === snapshot.executionMode &&
    stableEquals(model.enabledEffects, snapshot.enabledEffects) &&
    stableEquals(model.draftParams, snapshot.params) &&
    stableEquals(model.samplingSpec, snapshot.samplingSpec) &&
    stableEquals(model.fitParameterModes, snapshot.fitParameterModes)
  );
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

function hasAnyStaleUpstream(
  state: AnalyzeWorkspaceState,
  instance: AnalysisInstance,
): boolean {
  const instanceById = new Map(state.instances.map((i) => [i.instanceId, i]));
  const modelById = new Map(state.analyticalModels.map((m) => [m.modelInstanceId, m]));

  for (const binding of instance.inputBindings) {
    if (binding.kind === "instance_output") {
      const producer = instanceById.get(binding.instanceId);
      if (
        !producer ||
        producer.status === "stale" ||
        producer.status === "failed" ||
        String(producer.resultRevision) !== binding.outputRevision
      ) {
        return true;
      }
    } else if (binding.kind === "analytical_model") {
      const model = modelById.get(binding.modelInstanceId);
      if (
        !model ||
        model.status === "stale" ||
        model.status === "failed" ||
        String(model.computeRevision) !== binding.modelRevision
      ) {
        return true;
      }
    } else if (binding.kind === "source_dataset") {
      const srcKey = binding.sourceId ?? binding.runId;
      const currentRev = state.sourceRevisions[srcKey];
      if (currentRev !== undefined && currentRev !== binding.datasetRevision) {
        return true;
      }
    }
  }
  if (instance.sourceId) {
    const currentRev = state.sourceRevisions[instance.sourceId];
    if (
      currentRev !== undefined &&
      instance.committedSnapshot?.sourceRevision !== undefined &&
      instance.committedSnapshot.sourceRevision !== null &&
      currentRev !== instance.committedSnapshot.sourceRevision
    ) {
      return true;
    }
  }
  return false;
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
        ...(patch.draftParams !== undefined ? { draftParams: deepClone(patch.draftParams) } : {}),
        ...(patch.targetScope !== undefined ? { targetScope: deepClone(patch.targetScope) } : {}),
        ...(patch.sourceId !== undefined ? { sourceId: patch.sourceId } : {}),
        ...(patch.sourceRevision !== undefined ? { sourceRevision: patch.sourceRevision } : {}),
        ...(patch.inputBindings !== undefined
          ? { inputBindings: deepClone(patch.inputBindings) }
          : {}),
        updatedAtIso: ts,
      };
      // Carbon #4: editing while Running keeps `status: "running"` and preserves `activeAttempt`!
      if (item.status === "running") {
        return updated;
      }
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
 * - Marks the analytical model itself `stale` (if previously computed and not currently running).
 * - Preserves `status: "running"` and frozen `activeAttempt` if edited mid-run (Carbon #4).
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
      m.status === "running"
        ? "running"
        : m.status === "ready" || m.status === "stale"
          ? "stale"
          : m.status;
    return {
      ...m,
      ...(patch.formulationId !== undefined ? { formulationId: patch.formulationId } : {}),
      ...(patch.enabledEffects !== undefined ? { enabledEffects: [...patch.enabledEffects] } : {}),
      ...(patch.draftParams !== undefined ? { draftParams: deepClone(patch.draftParams) } : {}),
      ...(patch.samplingSpec !== undefined ? { samplingSpec: deepClone(patch.samplingSpec) } : {}),
      ...(patch.executionMode !== undefined ? { executionMode: patch.executionMode } : {}),
      ...(patch.fitParameterModes !== undefined
        ? { fitParameterModes: deepClone(patch.fitParameterModes) }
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
      return markInstanceStaleIfComputed(
        refsChanged ? { ...instance, analyticalRefs: nextRefs } : instance,
        `Linked analytical model "${model.label}" changed.`,
        ts,
      );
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
      const updated: AnalysisInstance = {
        ...instance,
        ...(instance.sourceId === sourceId ? { sourceRevision: nextRevision } : {}),
        updatedAtIso: ts,
      };
      if (instance.status === "running") {
        return updated;
      }
      return markInstanceStaleIfComputed(
        updated,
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

export interface BeginInstanceComputeInput {
  readonly attemptId: string;
  readonly operation?: string;
  readonly methodVersion?: string;
}

/**
 * Starts an explicit Compute attempt on an `AnalysisInstance`, freezing the
 * invocation-time draft snapshot (Carbon #4) while preserving the previous committed result.
 */
export function beginInstanceCompute(
  state: AnalyzeWorkspaceState,
  instanceId: string,
  input: BeginInstanceComputeInput,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  let found = false;
  const nextInstances = state.instances.map((item) => {
    if (item.instanceId !== instanceId) return item;
    found = true;
    const attempt: AnalysisComputeAttempt = {
      attemptId: input.attemptId,
      operation: input.operation ?? "compute",
      startedAtIso: ts,
      invocationSnapshot: captureInstanceInvocationSnapshot(item, input.methodVersion),
    };
    return {
      ...item,
      status: "running" as const,
      activeAttempt: attempt,
      lastError: null,
      updatedAtIso: ts,
    };
  });
  return found ? { ...state, instances: nextInstances } : state;
}

export interface MarkInstanceComputedInput {
  readonly attemptId?: string;
  readonly resultDatasetId: string | null;
  readonly views?: readonly AnalysisViewNode[];
  readonly activeViewId?: string | null;
  readonly invocationSnapshot?: AnalysisInvocationSnapshot;
  readonly operation?: string;
}

/**
 * Publishes a freshly computed analysis result and marks downstream `instance_output`
 * consumers `stale` so they wait for explicit user Compute.
 *
 * Carbon #4 guarantees:
 * - If `attemptId` is given and does not match `item.activeAttempt?.attemptId`
 *   (cancelled, superseded, or late response), returns `state` completely unchanged.
 * - `committedParams` and `committedSnapshot` ALWAYS record the invocation-time snapshot,
 *   never overwriting with draft edits made mid-run.
 * - If current draft (`draftParams`, `targetScope`, `sourceId`, `sourceRevision`,
 *   `inputBindings`) diverged while running, status transitions to `"stale"` with an
 *   explicit explanation while still publishing the invocation-time result.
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

  if (input.attemptId !== undefined) {
    if (!target.activeAttempt || target.activeAttempt.attemptId !== input.attemptId) {
      return state;
    }
  }

  const invocationSnapshot: AnalysisInvocationSnapshot = input.invocationSnapshot
    ? deepClone(input.invocationSnapshot)
    : target.activeAttempt
      ? deepClone(target.activeAttempt.invocationSnapshot)
      : captureInstanceInvocationSnapshot(target);

  const draftStillMatches = instanceDraftMatchesSnapshot(target, invocationSnapshot);
  const downstreamIds = collectDownstreamInstanceIds(
    state.instances,
    new Set([instanceId]),
  );

  const nextInstances = state.instances.map((item) => {
    if (item.instanceId === instanceId) {
      const nextViews = input.views ? [...input.views] : [...item.views];
      const nextActiveViewId =
        input.activeViewId !== undefined
          ? input.activeViewId
          : item.activeViewId && nextViews.some((v) => v.viewId === item.activeViewId)
            ? item.activeViewId
            : (nextViews[0]?.viewId ?? null);
      const nextComputeRev = item.computeRevision + 1;
      const nextResultRev = item.resultRevision + 1;
      const committedSnapshot: AnalysisCommittedSnapshot = {
        ...deepClone(invocationSnapshot),
        operation: input.operation ?? item.activeAttempt?.operation ?? "compute",
        computeRevision: nextComputeRev,
        resultDatasetId: input.resultDatasetId,
        resultRevision: nextResultRev,
        computedAtIso: ts,
      };
      return {
        ...item,
        committedParams: deepClone(invocationSnapshot.params),
        committedSnapshot,
        activeAttempt: null,
        computeRevision: nextComputeRev,
        status: draftStillMatches ? ("ready" as const) : ("stale" as const),
        staleReason: draftStillMatches
          ? null
          : "Parameters or inputs changed while Compute was running; displayed result reflects invocation-time settings.",
        resultDatasetId: input.resultDatasetId,
        resultRevision: nextResultRev,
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

export interface MarkComputeFailedInput {
  readonly attemptId?: string;
  readonly error: string;
}

/**
 * Records a compute failure for the active attempt while preserving the previous
 * committed result and its revision. Ignores late errors from stale/cancelled attempts.
 */
export function markInstanceFailed(
  state: AnalyzeWorkspaceState,
  instanceId: string,
  input: MarkComputeFailedInput,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  const target = state.instances.find((item) => item.instanceId === instanceId);
  if (!target) return state;
  if (
    input.attemptId !== undefined &&
    (!target.activeAttempt || target.activeAttempt.attemptId !== input.attemptId)
  ) {
    return state;
  }

  return {
    ...state,
    instances: state.instances.map((item) =>
      item.instanceId === instanceId
        ? {
            ...item,
            status: "failed" as const,
            activeAttempt: null,
            lastError: input.error,
            updatedAtIso: ts,
          }
        : item,
    ),
  };
}

/**
 * Cancels an in-flight Compute attempt and restores status to `"draft"`, `"ready"`,
 * or `"stale"` according to the current draft and any previously committed result.
 */
export function cancelInstanceCompute(
  state: AnalyzeWorkspaceState,
  instanceId: string,
  attemptId?: string,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  const target = state.instances.find((item) => item.instanceId === instanceId);
  if (!target) return state;
  if (
    attemptId !== undefined &&
    target.activeAttempt &&
    target.activeAttempt.attemptId !== attemptId
  ) {
    return state;
  }

  return {
    ...state,
    instances: state.instances.map((item) => {
      if (item.instanceId !== instanceId) return item;
      const hasCommitted = item.committedSnapshot != null || item.committedParams != null;
      if (!hasCommitted) {
        return {
          ...item,
          status: "draft" as const,
          activeAttempt: null,
          staleReason: null,
          updatedAtIso: ts,
        };
      }
      const matchesCommitted = item.committedSnapshot
        ? instanceDraftMatchesSnapshot(item, item.committedSnapshot)
        : stableEquals(item.draftParams, item.committedParams);
      return {
        ...item,
        status: matchesCommitted ? ("ready" as const) : ("stale" as const),
        activeAttempt: null,
        staleReason: matchesCommitted
          ? null
          : "Analysis parameters changed since last Compute.",
        updatedAtIso: ts,
      };
    }),
  };
}

/**
 * Reverts an `AnalysisInstance`'s draft to its last committed configuration (or keeps
 * draft clean when never computed) and clears downstream stale warnings when all
 * remaining dependencies still match (spec 36 §5).
 */
export function revertInstanceToCommitted(
  state: AnalyzeWorkspaceState,
  instanceId: string,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  const target = state.instances.find((item) => item.instanceId === instanceId);
  if (!target) return state;

  const hasCommitted = target.committedSnapshot != null || target.committedParams != null;
  const revertedTarget: AnalysisInstance = hasCommitted
    ? {
        ...target,
        draftParams: deepClone(
          target.committedSnapshot?.params ?? target.committedParams ?? target.draftParams,
        ),
        ...(target.committedSnapshot
          ? {
              targetScope: deepClone(target.committedSnapshot.targetScope),
              sourceId: target.committedSnapshot.sourceId,
              sourceRevision: target.committedSnapshot.sourceRevision,
              inputBindings: deepClone(target.committedSnapshot.inputBindings),
            }
          : {}),
        activeAttempt: null,
        lastError: null,
        status: "ready" as const,
        staleReason: null,
        updatedAtIso: ts,
      }
    : {
        ...target,
        activeAttempt: null,
        lastError: null,
        status: "draft" as const,
        staleReason: null,
        updatedAtIso: ts,
      };

  const intermediate: AnalyzeWorkspaceState = {
    ...state,
    instances: state.instances.map((item) =>
      item.instanceId === instanceId ? revertedTarget : item,
    ),
  };

  if (!hasCommitted) return intermediate;

  const downstreamIds = collectDownstreamInstanceIds(
    intermediate.instances,
    new Set([instanceId]),
  );
  const nextInstances = intermediate.instances.map((item) => {
    if (!downstreamIds.has(item.instanceId) || item.status !== "stale") {
      return item;
    }
    const ownDraftMatches = item.committedSnapshot
      ? instanceDraftMatchesSnapshot(item, item.committedSnapshot)
      : item.committedParams != null && stableEquals(item.draftParams, item.committedParams);
    if (ownDraftMatches && !hasAnyStaleUpstream(intermediate, item)) {
      return {
        ...item,
        status: "ready" as const,
        staleReason: null,
        updatedAtIso: ts,
      };
    }
    return item;
  });

  return {
    ...intermediate,
    instances: nextInstances,
  };
}

export interface BeginAnalyticalModelComputeInput {
  readonly attemptId: string;
  readonly operation?: string;
}

/**
 * Starts an explicit Evaluate/Fit/Validate attempt on an `AnalyticalModelInstance`,
 * freezing invocation-time model settings (Carbon #4).
 */
export function beginAnalyticalModelCompute(
  state: AnalyzeWorkspaceState,
  modelInstanceId: string,
  input: BeginAnalyticalModelComputeInput,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  let found = false;
  const nextModels = state.analyticalModels.map((m) => {
    if (m.modelInstanceId !== modelInstanceId) return m;
    found = true;
    const attempt: AnalyticalModelComputeAttempt = {
      attemptId: input.attemptId,
      operation: input.operation ?? m.executionMode,
      startedAtIso: ts,
      invocationSnapshot: captureModelInvocationSnapshot(m),
    };
    return {
      ...m,
      status: "running" as const,
      activeAttempt: attempt,
      lastError: null,
      updatedAtIso: ts,
    };
  });
  return found ? { ...state, analyticalModels: nextModels } : state;
}

export interface MarkAnalyticalModelComputedInput {
  readonly attemptId?: string;
  readonly resultDatasetId: string | null;
  readonly provenance: ScientificModelProvenance;
  readonly invocationSnapshot?: AnalyticalModelInvocationSnapshot;
}

/**
 * Publishes a freshly evaluated `AnalyticalModelInstance`. Marks linked reference
 * overlays and analytical-input comparisons stale so they can refresh on demand,
 * while keeping host simulation spectra `ready`.
 *
 * Carbon #4: publishes `committedParams` and `committedSnapshot` strictly from
 * invocation time and marks the model `"stale"` if its draft diverged mid-run.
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

  if (input.attemptId !== undefined) {
    if (!target.activeAttempt || target.activeAttempt.attemptId !== input.attemptId) {
      return state;
    }
  }

  const invocationSnapshot: AnalyticalModelInvocationSnapshot = input.invocationSnapshot
    ? deepClone(input.invocationSnapshot)
    : target.activeAttempt
      ? deepClone(target.activeAttempt.invocationSnapshot)
      : captureModelInvocationSnapshot(target);

  const draftStillMatches = modelDraftMatchesSnapshot(target, invocationSnapshot);

  const nextModels = state.analyticalModels.map((m) => {
    if (m.modelInstanceId !== modelInstanceId) return m;
    const nextComputeRev = m.computeRevision + 1;
    const committedSnapshot: AnalyticalModelCommittedSnapshot = {
      ...deepClone(invocationSnapshot),
      computeRevision: nextComputeRev,
      resultDatasetId: input.resultDatasetId,
      provenance: deepClone(input.provenance),
      computedAtIso: ts,
    };
    return {
      ...m,
      committedParams: deepClone(invocationSnapshot.params),
      committedSnapshot,
      activeAttempt: null,
      computeRevision: nextComputeRev,
      status: draftStillMatches ? ("ready" as const) : ("stale" as const),
      staleReason: draftStillMatches
        ? null
        : "Model parameters changed while Evaluate was running; displayed curve reflects invocation-time parameters.",
      resultDatasetId: input.resultDatasetId,
      provenance: deepClone(input.provenance),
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

export function markAnalyticalModelFailed(
  state: AnalyzeWorkspaceState,
  modelInstanceId: string,
  input: MarkComputeFailedInput,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  const target = state.analyticalModels.find((m) => m.modelInstanceId === modelInstanceId);
  if (!target) return state;
  if (
    input.attemptId !== undefined &&
    (!target.activeAttempt || target.activeAttempt.attemptId !== input.attemptId)
  ) {
    return state;
  }

  return {
    ...state,
    analyticalModels: state.analyticalModels.map((m) =>
      m.modelInstanceId === modelInstanceId
        ? {
            ...m,
            status: "failed" as const,
            activeAttempt: null,
            lastError: input.error,
            updatedAtIso: ts,
          }
        : m,
    ),
  };
}

export function cancelAnalyticalModelCompute(
  state: AnalyzeWorkspaceState,
  modelInstanceId: string,
  attemptId?: string,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  const target = state.analyticalModels.find((m) => m.modelInstanceId === modelInstanceId);
  if (!target) return state;
  if (
    attemptId !== undefined &&
    target.activeAttempt &&
    target.activeAttempt.attemptId !== attemptId
  ) {
    return state;
  }

  return {
    ...state,
    analyticalModels: state.analyticalModels.map((m) => {
      if (m.modelInstanceId !== modelInstanceId) return m;
      const hasCommitted = m.committedSnapshot != null || m.committedParams != null;
      if (!hasCommitted) {
        return {
          ...m,
          status: "draft" as const,
          activeAttempt: null,
          staleReason: null,
          updatedAtIso: ts,
        };
      }
      const matchesCommitted = m.committedSnapshot
        ? modelDraftMatchesSnapshot(m, m.committedSnapshot)
        : stableEquals(m.draftParams, m.committedParams);
      return {
        ...m,
        status: matchesCommitted ? ("ready" as const) : ("stale" as const),
        activeAttempt: null,
        staleReason: matchesCommitted
          ? null
          : "Analytical model parameters changed since last Compute.",
        updatedAtIso: ts,
      };
    }),
  };
}

export function revertAnalyticalModelToCommitted(
  state: AnalyzeWorkspaceState,
  modelInstanceId: string,
  timestampIso?: string,
): AnalyzeWorkspaceState {
  const ts = nowIso(timestampIso);
  const target = state.analyticalModels.find((m) => m.modelInstanceId === modelInstanceId);
  if (!target) return state;

  const hasCommitted = target.committedSnapshot != null || target.committedParams != null;
  const revertedModel: AnalyticalModelInstance = hasCommitted
    ? {
        ...target,
        draftParams: deepClone(
          target.committedSnapshot?.params ?? target.committedParams ?? target.draftParams,
        ),
        ...(target.committedSnapshot
          ? {
              formulationId: target.committedSnapshot.formulationId,
              enabledEffects: [...target.committedSnapshot.enabledEffects],
              samplingSpec: deepClone(target.committedSnapshot.samplingSpec),
              executionMode: target.committedSnapshot.executionMode,
              fitParameterModes: deepClone(target.committedSnapshot.fitParameterModes),
            }
          : {}),
        activeAttempt: null,
        lastError: null,
        status: "ready" as const,
        staleReason: null,
        updatedAtIso: ts,
      }
    : {
        ...target,
        activeAttempt: null,
        lastError: null,
        status: "draft" as const,
        staleReason: null,
        updatedAtIso: ts,
      };

  const intermediate: AnalyzeWorkspaceState = {
    ...state,
    analyticalModels: state.analyticalModels.map((m) =>
      m.modelInstanceId === modelInstanceId ? revertedModel : m,
    ),
  };

  if (!hasCommitted) return intermediate;

  const nextInstances = intermediate.instances.map((instance) => {
    let refsChanged = false;
    const nextRefs = instance.analyticalRefs.map((ref) => {
      if (
        ref.bindingMode === "link" &&
        ref.targetModelInstanceId === modelInstanceId &&
        ref.status === "stale" &&
        ref.evaluatedRevision === revertedModel.computeRevision
      ) {
        refsChanged = true;
        return {
          ...ref,
          status: "ready" as const,
          staleReason: null,
        };
      }
      return ref;
    });

    const base = refsChanged ? { ...instance, analyticalRefs: nextRefs } : instance;
    if (base.status === "stale") {
      const ownDraftMatches = base.committedSnapshot
        ? instanceDraftMatchesSnapshot(base, base.committedSnapshot)
        : base.committedParams != null && stableEquals(base.draftParams, base.committedParams);
      if (ownDraftMatches && !hasAnyStaleUpstream(intermediate, base)) {
        return {
          ...base,
          status: "ready" as const,
          staleReason: null,
          updatedAtIso: ts,
        };
      }
    }
    return refsChanged ? { ...base, updatedAtIso: ts } : instance;
  });

  return {
    ...intermediate,
    instances: nextInstances,
  };
}

// ============================================================================
// Acyclicity, Consumer Guards, and Graph Validation (spec 36 §5 & §8)
// ============================================================================

/**
 * Returns `true` if setting `candidateInputBindings` on `consumerInstanceId` would
 * create a self-reference or multi-hop cycle in the computational DAG.
 */
export function wouldCreateInstanceCycle(
  instances: readonly AnalysisInstance[],
  consumerInstanceId: string,
  candidateInputBindings: readonly AnalysisInputBinding[],
): boolean {
  const edges = new Map<string, readonly string[]>();
  for (const inst of instances) {
    const bindings =
      inst.instanceId === consumerInstanceId ? candidateInputBindings : inst.inputBindings;
    const deps: string[] = [];
    for (const b of bindings) {
      if (b.kind === "instance_output") {
        deps.push(b.instanceId);
      }
    }
    edges.set(inst.instanceId, deps);
  }
  if (!edges.has(consumerInstanceId)) {
    edges.set(
      consumerInstanceId,
      candidateInputBindings
        .filter((b): b is Extract<AnalysisInputBinding, { kind: "instance_output" }> => b.kind === "instance_output")
        .map((b) => b.instanceId),
    );
  }

  const visited = new Set<string>();
  const stack = [...(edges.get(consumerInstanceId) ?? [])];
  while (stack.length > 0) {
    const current = stack.pop()!;
    if (current === consumerInstanceId) return true;
    if (visited.has(current)) continue;
    visited.add(current);
    for (const next of edges.get(current) ?? []) {
      stack.push(next);
    }
  }
  return false;
}

/**
 * Returns `true` if reparenting `folderId` under `candidateParentFolderId` would create
 * a folder hierarchy cycle (checked independently from computational dependencies).
 */
export function wouldCreateFolderCycle(
  folders: readonly AnalysisFolderNode[],
  folderId: string,
  candidateParentFolderId: string | null,
): boolean {
  if (candidateParentFolderId === null) return false;
  if (candidateParentFolderId === folderId) return true;
  const byId = new Map(folders.map((f) => [f.folderId, f]));
  const visited = new Set<string>([folderId]);
  let cursor: string | null = candidateParentFolderId;
  while (cursor !== null) {
    if (visited.has(cursor)) return true;
    visited.add(cursor);
    cursor = byId.get(cursor)?.parentFolderId ?? null;
  }
  return false;
}

export interface ProducerConsumerDescriptor {
  readonly kind: "instance-input" | "reference-link";
  readonly instanceId: string;
  readonly label: string;
  readonly referenceId?: string;
}

export function listConsumersOfSource(
  state: AnalyzeWorkspaceState,
  sourceId: string,
): readonly ProducerConsumerDescriptor[] {
  const consumers: ProducerConsumerDescriptor[] = [];
  for (const inst of state.instances) {
    const bound =
      inst.sourceId === sourceId ||
      inst.inputBindings.some(
        (b) => b.kind === "source_dataset" && (b.sourceId === sourceId || b.runId === sourceId),
      );
    if (bound) {
      consumers.push({
        kind: "instance-input",
        instanceId: inst.instanceId,
        label: inst.label,
      });
    }
  }
  return consumers;
}

export function listConsumersOfInstance(
  state: AnalyzeWorkspaceState,
  producerInstanceId: string,
): readonly ProducerConsumerDescriptor[] {
  const consumers: ProducerConsumerDescriptor[] = [];
  for (const inst of state.instances) {
    if (inst.instanceId === producerInstanceId) continue;
    const depends = inst.inputBindings.some(
      (b) => b.kind === "instance_output" && b.instanceId === producerInstanceId,
    );
    if (depends) {
      consumers.push({
        kind: "instance-input",
        instanceId: inst.instanceId,
        label: inst.label,
      });
    }
  }
  return consumers;
}

export function listConsumersOfAnalyticalModel(
  state: AnalyzeWorkspaceState,
  modelInstanceId: string,
): readonly ProducerConsumerDescriptor[] {
  const consumers: ProducerConsumerDescriptor[] = [];
  for (const inst of state.instances) {
    if (
      inst.inputBindings.some(
        (b) => b.kind === "analytical_model" && b.modelInstanceId === modelInstanceId,
      )
    ) {
      consumers.push({
        kind: "instance-input",
        instanceId: inst.instanceId,
        label: inst.label,
      });
    }
    for (const ref of inst.analyticalRefs) {
      if (ref.bindingMode === "link" && ref.targetModelInstanceId === modelInstanceId) {
        consumers.push({
          kind: "reference-link",
          instanceId: inst.instanceId,
          label: inst.label,
          referenceId: ref.referenceId,
        });
      }
    }
  }
  return consumers;
}

/**
 * Validates workspace graph integrity before persistence (spec 36 §8):
 * unique IDs, separate compute DAG and folder hierarchy acyclicity, dangling references,
 * and analytical reference payload validity (`link` / `copy` / `pin`).
 */
export function validateAnalyzeWorkspaceGraph(
  state: AnalyzeWorkspaceState,
): readonly WorkspaceGraphValidationIssue[] {
  const issues: WorkspaceGraphValidationIssue[] = [];
  const folderById = new Map<string, AnalysisFolderNode>();
  const modelById = new Map<string, AnalyticalModelInstance>();
  const instanceById = new Map<string, AnalysisInstance>();

  for (const folder of state.folders) {
    if (!folder.folderId.trim() || folderById.has(folder.folderId)) {
      issues.push({
        code: "duplicate_id",
        nodeId: folder.folderId,
        message: `Folder ID "${folder.folderId}" must be non-empty and unique.`,
      });
    } else {
      folderById.set(folder.folderId, folder);
    }
  }

  for (const model of state.analyticalModels) {
    if (!model.modelInstanceId.trim() || modelById.has(model.modelInstanceId)) {
      issues.push({
        code: "duplicate_id",
        nodeId: model.modelInstanceId,
        message: `Analytical model ID "${model.modelInstanceId}" must be non-empty and unique.`,
      });
    } else {
      modelById.set(model.modelInstanceId, model);
    }
  }

  for (const inst of state.instances) {
    if (!inst.instanceId.trim() || instanceById.has(inst.instanceId)) {
      issues.push({
        code: "duplicate_id",
        nodeId: inst.instanceId,
        message: `Analysis instance ID "${inst.instanceId}" must be non-empty and unique.`,
      });
    } else {
      instanceById.set(inst.instanceId, inst);
    }
  }

  // Folder existence & cycles (independent of compute DAG)
  for (const folder of state.folders) {
    if (folder.parentFolderId !== null && !folderById.has(folder.parentFolderId)) {
      issues.push({
        code: "dangling_reference",
        nodeId: folder.folderId,
        message: `Folder "${folder.folderId}" references missing parent folder "${folder.parentFolderId}".`,
      });
    } else if (wouldCreateFolderCycle(state.folders, folder.folderId, folder.parentFolderId)) {
      issues.push({
        code: "folder_cycle",
        nodeId: folder.folderId,
        message: `Folder hierarchy cycle detected at "${folder.folderId}".`,
      });
    }
  }

  for (const model of state.analyticalModels) {
    if (model.folderId !== null && !folderById.has(model.folderId)) {
      issues.push({
        code: "dangling_reference",
        nodeId: model.modelInstanceId,
        message: `Analytical model "${model.modelInstanceId}" references missing folder "${model.folderId}".`,
      });
    }
  }

  for (const inst of state.instances) {
    if (inst.folderId !== null && !folderById.has(inst.folderId)) {
      issues.push({
        code: "dangling_reference",
        nodeId: inst.instanceId,
        message: `Instance "${inst.instanceId}" references missing folder "${inst.folderId}".`,
      });
    }
    if (wouldCreateInstanceCycle(state.instances, inst.instanceId, inst.inputBindings)) {
      issues.push({
        code: "compute_cycle",
        nodeId: inst.instanceId,
        message: `Computational dependency cycle detected involving "${inst.instanceId}".`,
      });
    }
    for (const binding of inst.inputBindings) {
      if (binding.kind === "instance_output" && !instanceById.has(binding.instanceId)) {
        issues.push({
          code: "dangling_reference",
          nodeId: inst.instanceId,
          message: `Instance "${inst.instanceId}" references missing producer "${binding.instanceId}".`,
        });
      }
      if (binding.kind === "analytical_model" && !modelById.has(binding.modelInstanceId)) {
        issues.push({
          code: "dangling_reference",
          nodeId: inst.instanceId,
          message: `Instance "${inst.instanceId}" references missing analytical model "${binding.modelInstanceId}".`,
        });
      }
    }
    const seenRefIds = new Set<string>();
    for (const ref of inst.analyticalRefs) {
      if (!ref.referenceId.trim() || seenRefIds.has(ref.referenceId)) {
        issues.push({
          code: "invalid_analytical_ref",
          nodeId: inst.instanceId,
          message: `Analytical reference "${ref.referenceId}" must be non-empty and unique within "${inst.instanceId}".`,
        });
      }
      seenRefIds.add(ref.referenceId);

      if (ref.bindingMode === "link") {
        if (!ref.targetModelInstanceId || !modelById.has(ref.targetModelInstanceId)) {
          issues.push({
            code: "dangling_reference",
            nodeId: inst.instanceId,
            message: `Link reference "${ref.referenceId}" targets missing analytical model "${ref.targetModelInstanceId ?? ""}".`,
          });
        }
        if (ref.copiedConfig !== undefined || ref.pinnedSnapshot !== undefined) {
          issues.push({
            code: "invalid_analytical_ref",
            nodeId: inst.instanceId,
            message: `Link reference "${ref.referenceId}" must not include copiedConfig or pinnedSnapshot.`,
          });
        }
      } else if (ref.bindingMode === "copy") {
        if (!ref.copiedConfig?.modelId?.trim()) {
          issues.push({
            code: "invalid_analytical_ref",
            nodeId: inst.instanceId,
            message: `Copy reference "${ref.referenceId}" requires a valid copiedConfig with modelId.`,
          });
        }
        if (ref.targetModelInstanceId !== undefined || ref.pinnedSnapshot !== undefined) {
          issues.push({
            code: "invalid_analytical_ref",
            nodeId: inst.instanceId,
            message: `Copy reference "${ref.referenceId}" must not include targetModelInstanceId or pinnedSnapshot.`,
          });
        }
      } else if (ref.bindingMode === "pin") {
        const snap = ref.pinnedSnapshot;
        const hasProvenance = Boolean(
          snap?.provenance?.modelId?.trim() && snap?.provenance?.modelVersion?.trim(),
        );
        const hasValues =
          Boolean(snap?.evaluatedData && Object.keys(snap.evaluatedData).length > 0) ||
          Boolean(snap?.artifactPath?.trim() && snap?.artifactSha256?.trim());
        if (!hasProvenance || !hasValues) {
          issues.push({
            code: "invalid_analytical_ref",
            nodeId: inst.instanceId,
            message: `Pin reference "${ref.referenceId}" requires provenance and evaluated values or an integrity-checked artifact.`,
          });
        }
        if (ref.targetModelInstanceId !== undefined || ref.copiedConfig !== undefined) {
          issues.push({
            code: "invalid_analytical_ref",
            nodeId: inst.instanceId,
            message: `Pin reference "${ref.referenceId}" must not include targetModelInstanceId or copiedConfig.`,
          });
        }
      }
    }
  }

  return issues;
}
