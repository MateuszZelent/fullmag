"use client";

import { useCallback, useMemo, useSyncExternalStore } from "react";

import {
  type AnalysisInstance,
  type AnalyzeWorkspaceRuntimeState,
  type DerivedDataset,
  type DerivedDatasetRegistry,
  useAnalysisContextSelector,
  useAnalyzeWorkspaceSelector,
  useAnalyzeWorkspaceStore,
  useDerivedDatasetRegistry,
} from "@/kernel/analysis";
import type { TrajectoryPostprocessResult } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import { readSpectrumGrid } from "./spaceTimeSpectrumMap";

const inputs = {
  "analysis.resonance": { moduleId: "analysis.fft-spectrum", outputId: "spectrum", role: "spectrum" },
  "analysis.dispersion": { moduleId: "analysis.space-time-fft", outputId: "dsf", role: "dispersion_input" },
} as const;
type ConsumerModule = keyof typeof inputs;

function validSpectrum(dataset: DerivedDataset, result: TrajectoryPostprocessResult): boolean {
  const { frequencies_hz: frequencies, operation, psd } = result;
  if (!result.cache_key || result.cache_key !== dataset.cacheKey || result.synthetic_fallback ||
      operation !== dataset.recipe.spec.operation || !frequencies?.length || !frequencies.every(Number.isFinite)) {
    return false;
  }
  if (dataset.datasetKind === "fmr_spectrum") {
    return operation === "temporal_fft" && psd?.length === frequencies.length && psd.every(Number.isFinite);
  }
  const outputKind = dataset.datasetKind;
  if (outputKind !== "dsf_1d" && outputKind !== "dsf_3d") return false;
  return readSpectrumGrid({ outputKind, result }, "power")?.values.every(Number.isFinite) ?? false;
}

/** The catalog and both consumers must agree on which committed output can be bound. */
export function getPublishedSpectrum(
  state: AnalyzeWorkspaceRuntimeState,
  registry: DerivedDatasetRegistry,
  producer: AnalysisInstance,
): DerivedDataset | null {
  const snapshot = producer.committedSnapshot;
  if (!state.instances.includes(producer) || producer.status !== "ready" || !producer.sourceId ||
      !producer.resultDatasetId || !snapshot || snapshot.sourceId !== producer.sourceId ||
      snapshot.sourceRevision !== producer.sourceRevision ||
      snapshot.sourceRevision !== (state.sourceRevisions[producer.sourceId] ?? producer.sourceRevision) ||
      snapshot.resultRevision !== producer.resultRevision || snapshot.resultDatasetId !== producer.resultDatasetId) {
    return null;
  }
  const source = state.sources.find((row) => row.id === producer.sourceId);
  const inspection = state.sourceInspections[producer.sourceId];
  const dataset = registry.get(producer.resultDatasetId);
  if (!source || inspection?.isSynthetic || inspection?.trajectoryInspect?.synthetic_fallback ||
      !dataset || dataset.isSynthetic || dataset.parentSourceId !== source.id ||
      dataset.parentSourceKind !== source.kind || dataset.producerInstanceId !== producer.instanceId ||
      dataset.outputRevision !== producer.resultRevision || dataset.recipe.kind !== "single-trajectory") {
    return null;
  }
  const input = producer.moduleId === "analysis.fft-spectrum" ? inputs["analysis.resonance"]
    : producer.moduleId === "analysis.space-time-fft" ? inputs["analysis.dispersion"] : null;
  if (!input || input.outputId !== dataset.outputId ||
      (input.outputId === "spectrum") !== (dataset.datasetKind === "fmr_spectrum")) return null;

  const path = inspection?.trajectoryPath || inspection?.trajectoryInspect?.path ||
    (source.kind === "standalone-file" ? source.path : null);
  if (path && path !== dataset.recipe.spec.path) return null;
  const result = registry.getPayloadForDataset<TrajectoryPostprocessResult>(dataset.id);
  return result && validSpectrum(dataset, result) ? dataset : null;
}

export interface ParentSpectrum {
  readonly instance: AnalysisInstance;
  readonly producer: AnalysisInstance;
  readonly dataset: DerivedDataset;
  readonly result: TrajectoryPostprocessResult;
}

type Resolution =
  | { kind: "source" }
  | { kind: "missing"; reason: string }
  | { kind: "bind"; reason: string; instance: AnalysisInstance; producer: AnalysisInstance; dataset: DerivedDataset }
  | ({ kind: "ready" } & ParentSpectrum);

function missing(reason: string): Resolution {
  return { kind: "missing", reason };
}

function resolveSpectrum(
  state: AnalyzeWorkspaceRuntimeState,
  registry: DerivedDatasetRegistry,
  instanceId: string,
  moduleId: ConsumerModule,
  activeSourceId: string | null,
): Resolution {
  const instance = state.instances.find((row) => row.instanceId === instanceId);
  if (!instance || instance.moduleId !== moduleId) return missing("This analysis is no longer available.");
  const input = inputs[moduleId];
  const binding = instance.inputBindings.at(0);
  const plan = instance.draftParams.plannedParentBinding;
  if (instance.inputBindings.length > 1) return missing("Choose a single input spectrum.");

  if (binding?.kind !== "instance_output" && plan === undefined) {
    if ((binding && binding.kind !== "source_dataset") || !instance.sourceId ||
        instance.sourceId !== activeSourceId || !state.sources.some((row) => row.id === instance.sourceId) ||
        (binding?.sourceId && binding.sourceId !== instance.sourceId)) {
      return missing("Select the source for this analysis or bind a computed spectrum.");
    }
    return { kind: "source" };
  }

  let producerId: string;
  if (binding) {
    if (binding.kind !== "instance_output" || binding.outputId !== input.outputId ||
        (binding.role !== undefined && binding.role !== input.role) || !/^[1-9]\d*$/.test(binding.outputRevision)) {
      return missing("The linked output does not match the required spectrum.");
    }
    producerId = binding.instanceId;
  } else {
    if (!plan || typeof plan !== "object" || !("producerInstanceId" in plan) ||
        typeof plan.producerInstanceId !== "string" || !("outputId" in plan) ||
        plan.outputId !== input.outputId || !("role" in plan) || plan.role !== input.role) {
      return missing("The planned input does not match the required spectrum.");
    }
    producerId = plan.producerInstanceId;
  }

  const producer = state.instances.find((row) => row.instanceId === producerId);
  if (!producer || producer.moduleId !== input.moduleId ||
      (instance.sourceId !== null && instance.sourceId !== producer.sourceId)) {
    return missing("The linked analysis is missing or belongs to a different source.");
  }
  const dataset = getPublishedSpectrum(state, registry, producer);
  if (!dataset) return missing(`No current spectrum is available. Compute ${producer.label} first.`);
  if (!binding || Number(binding.outputRevision) < producer.resultRevision) {
    return {
      kind: "bind", instance, producer, dataset,
      reason: binding ? `Revision ${binding.outputRevision} is out of date.` : "Choose the published spectrum to use.",
    };
  }
  if (binding.outputRevision !== String(producer.resultRevision) ||
      (instance.sourceRevision !== null && instance.sourceRevision !== producer.sourceRevision)) {
    return missing("The linked spectrum or source revision does not match.");
  }
  const result = registry.getPayloadForDataset<TrajectoryPostprocessResult>(dataset.id);
  if (!result) return missing("The spectrum is no longer cached. Compute the parent analysis again.");
  return { kind: "ready", instance, producer, dataset, result };
}

export function useParentSpectrum(instanceId: string | undefined, moduleId: ConsumerModule) {
  const workspace = useAnalyzeWorkspaceStore();
  const registry = useDerivedDatasetRegistry();
  const activeSourceId = useAnalysisContextSelector((s) => s.activeSource?.id ?? null);
  const state = useAnalyzeWorkspaceSelector((s) => instanceId ? s : null);
  const revision = useSyncExternalStore(
    useCallback((cb) => registry.subscribe(cb), [registry]),
    useCallback(() => registry.getRevision(), [registry]),
    useCallback(() => registry.getRevision(), [registry]),
  );
  return useMemo(() => {
    void revision;
    if (!state || !instanceId) return { kind: "missing", reason: "No analysis selected." } as const;
    const input = resolveSpectrum(state, registry, instanceId, moduleId, activeSourceId);
    if (input.kind !== "bind") return input;
    const bind = () => {
      // A recompute or source change between render and click must not silently bind a different result.
      const current = resolveSpectrum(workspace.get(), registry, instanceId, moduleId, activeSourceId);
      if (current.kind !== "bind" || current.instance !== input.instance ||
          current.dataset !== input.dataset || current.producer !== input.producer) return;
      const { producer, instance } = current;
      const draftParams = { ...instance.draftParams };
      delete draftParams.plannedParentBinding;
      const { outputId, role } = inputs[moduleId];
      workspace.updateInstanceDraft(instanceId, {
        draftParams,
        sourceId: producer.sourceId,
        sourceRevision: producer.sourceRevision,
        targetScope: producer.targetScope,
        inputBindings: [{
          kind: "instance_output", instanceId: producer.instanceId, outputId, role,
          outputRevision: String(producer.resultRevision),
        }],
      });
    };
    return { ...input, bind };
  }, [activeSourceId, instanceId, moduleId, registry, revision, state, workspace]);
}
