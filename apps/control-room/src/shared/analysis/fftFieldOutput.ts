import type { AnalysisInstance, AnalysisViewNode, AnalyzeWorkspaceStore, DerivedDataset, DerivedDatasetRegistry } from "@/kernel/analysis";
import {
  buildFftSpatialModeView,
  extractFftSpatialField,
  normalizeFftDraftParams,
} from "@/shared/domain/analysis/fftSpectrumModel";
import type { TrajectoryComponent, TrajectoryPostprocessingClient } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export function fftFieldViewId(sampleId: string, volume = false, channel?: TrajectoryComponent) {
  return `mode:${sampleId}${volume ? ":volume" : ""}${channel ? `:${channel}` : ""}`;
}

/** A field is reconstructed from the original recording, so apply the parent passband before lookup. */
export function canExtractFftFrequency(parent: DerivedDataset, hz: number): boolean {
  const { f_min_hz: lower, f_max_hz: upper } = parent.recipe.spec;
  return Number.isFinite(hz) && hz > 0 && (lower == null || hz >= lower) && (upper == null || hz <= upper);
}

export function readFftField(
  registry: DerivedDatasetRegistry,
  parent: DerivedDataset,
  instance: AnalysisInstance,
  view: AnalysisViewNode,
): DerivedDataset | null {
  if (view.kind !== "spatial-mode" || !view.sampleId || !view.datasetId ||
      view.outputRevision !== String(instance.resultRevision) ||
      parent.id !== instance.resultDatasetId || parent.parentSourceId !== instance.sourceId ||
      parent.producerInstanceId !== instance.instanceId || parent.outputRevision !== instance.resultRevision) return null;
  const child = registry.get(view.datasetId);
  return child?.datasetKind === "fft_spatial_mode" && child.producerInstanceId === instance.instanceId &&
    child.outputId === view.viewId && child.outputRevision === instance.resultRevision &&
    child.parentSourceId === parent.parentSourceId && !child.isSynthetic && child.hasSpatialModeSlice &&
    child.recipe.spec.focus_frequency_hz === view.frequencyHz &&
    child.parentInputs?.some((ref) => ref.kind === "instance_output" && ref.outputId === parent.outputId &&
      ref.id === parent.id && ref.revision === view.outputRevision) &&
    registry.hasPayload(child.payloadLeaseId) ? child : null;
}

export async function extractFftFieldView(
  workspace: AnalyzeWorkspaceStore,
  registry: DerivedDatasetRegistry,
  instance: AnalysisInstance,
  parent: DerivedDataset,
  client: TrajectoryPostprocessingClient,
  sample: { readonly sampleId: string; readonly frequencyHz: number },
  fem: boolean,
  volume?: boolean,
  component?: TrajectoryComponent,
): Promise<void> {
  const snapshot = instance.committedSnapshot;
  const { instanceId, resultRevision } = instance;
  const generation = workspace.getResetGeneration();
  const { selection, documentOwnerKey } = workspace.get();
  const isCurrent = () => {
    const current = workspace.get();
    const producer = current.instances.find((row) => row.instanceId === instanceId);
    return snapshot && generation === workspace.getResetGeneration() && current.documentOwnerKey === documentOwnerKey &&
      producer?.status === "ready" && producer.resultRevision === resultRevision &&
      producer.resultDatasetId === parent.id && producer.sourceId === snapshot.sourceId &&
      (!producer.sourceId || (current.sourceRevisions[producer.sourceId] ?? producer.sourceRevision) === snapshot.sourceRevision) &&
      registry.get(parent.id) === parent;
  };
  if (!snapshot || parent.producerInstanceId !== instanceId || parent.outputRevision !== resultRevision ||
      parent.parentSourceId !== snapshot.sourceId || parent.recipe.kind !== "single-trajectory" ||
      parent.isSynthetic || !isCurrent()) {
    throw new Error("Compute the current spectrum before extracting a spatial field.");
  }
  const spatial = parent.datasetKind === "dsf_1d" || parent.datasetKind === "dsf_3d";
  if (parent.outputId !== (spatial ? "dsf" : "spectrum")) {
    throw new Error("Choose a frequency from a computed spectrum.");
  }
  if (!canExtractFftFrequency(parent, sample.frequencyHz)) {
    throw new Error("Choose a positive frequency within the computed frequency band.");
  }
  // Recover the complex coefficient at each spatial sample from the original trajectory.
  // S(k, f) is power only. This profile retains all wavevectors at the selected frequency.
  const requestVolume = !fem && (volume ?? normalizeFftDraftParams(snapshot.params).extractMode3d);
  const channel = !fem && component !== parent.recipe.spec.component ? component : undefined;
  const viewId = fftFieldViewId(sample.sampleId, requestVolume, channel);
  const existing = instance.views.find(view => view.viewId === viewId && view.frequencyHz === sample.frequencyHz);
  if (existing && readFftField(registry, parent, instance, existing)) {
    workspace.selectInstanceView(instanceId, viewId);
    return;
  }
  const spec = {
    ...parent.recipe.spec,
    component: channel ?? parent.recipe.spec.component,
    operation: "temporal_fft" as const,
    focus_frequency_hz: sample.frequencyHz,
    focus_frequencies_hz: [],
    extract_mode_3d: requestVolume,
  };
  const id = `${parent.id}:${viewId}`;
  const mode = await extractFftSpatialField(client, spec, sample, resultRevision, fem);
  if (!isCurrent()) return;
  const base = buildFftSpatialModeView(mode, id);
  const label = spatial
    ? `Profile · ${Number((sample.frequencyHz / 1e9).toPrecision(6))} GHz · all k`
    : base.label;
  const view = {
    ...base, viewId, label: [label, requestVolume && "3D", channel].filter(Boolean).join(" · "),
  };
  const child = registry.register({
    id, ownerKey: parent.ownerKey, payloadLeaseId: `lease:${id}`,
    cacheKey: `${parent.cacheKey}:${viewId}`,
    label: `${instance.label} · ${view.label}`,
    parentSourceId: parent.parentSourceId,
    parentSourceKind: parent.parentSourceKind,
    parentInputs: [{
      kind: "instance_output", id: parent.id, outputId: parent.outputId, revision: String(resultRevision),
    }],
    producerInstanceId: instanceId, outputId: view.viewId, outputRevision: resultRevision,
    datasetKind: "fft_spatial_mode", compatibleModules: [instance.moduleId],
    recipe: { kind: "single-trajectory", spec }, hasSpatialModeSlice: true,
    payload: mode.femMode ?? mode.modeVolume3D ?? mode.modeSlice2D,
  });
  if (!registry.hasPayload(child.payloadLeaseId)) {
    registry.remove(id);
    throw new Error("The field exceeds the available cache. Reduce the region and retry.");
  }
  if (!workspace.publishInstanceResultView(instanceId, parent.id, view, workspace.get().selection === selection)) {
    registry.remove(id);
  }
}
