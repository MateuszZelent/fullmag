import {
  estimatePayloadBytes, type AnalysisInstance, type AnalysisViewNode,
  type AnalyzeWorkspaceStore, type DerivedDataset, type DerivedDatasetRegistry,
} from "@/kernel/analysis";
import {
  buildFftSpatialModeView,
  extractFftSpatialField,
  normalizeFftDraftParams,
} from "@/shared/domain/analysis/fftSpectrumModel";
import type { TrajectoryComponent, TrajectoryPostprocessingClient, TrajectoryPostprocessResult } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import { modeLabel, resolveModeWavevector, type FieldSample } from "./dispersionMode";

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
  const channel = child?.recipe.spec.component !== parent.recipe.spec.component ? child?.recipe.spec.component : undefined;
  if (Boolean(child?.recipe.spec.mode_wavevector_rad_per_m) !== view.sampleId.includes(":k-bin:") ||
      (view.viewId !== fftFieldViewId(view.sampleId, false, channel) && view.viewId !== fftFieldViewId(view.sampleId, true, channel))) return null;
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
  sample: FieldSample,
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
  const wavevector = sample.kBins && !fem ? resolveModeWavevector(registry, parent, sample) : null;
  if (Boolean(wavevector) !== Boolean(sample.kBins) || Boolean(wavevector) !== sample.sampleId.includes(":k-bin:")) {
    throw new Error("Select a point on the current dispersion map.");
  }
  const requestVolume = !fem && (volume ?? normalizeFftDraftParams(snapshot.params).extractMode3d);
  const channel = !fem && component !== parent.recipe.spec.component ? component : undefined;
  const initialId = fftFieldViewId(sample.sampleId, requestVolume && !wavevector, channel);
  const existing = instance.views.find((view) => view.viewId === initialId && view.frequencyHz === sample.frequencyHz);
  if (existing && readFftField(registry, parent, instance, existing)) {
    if (selection.kind === "analysis-instance" && selection.instanceId === instanceId) {
      workspace.selectInstanceView(instanceId, initialId);
    }
    return;
  }
  const spec = {
    ...parent.recipe.spec,
    component: channel ?? parent.recipe.spec.component,
    operation: "temporal_fft" as const,
    focus_frequency_hz: sample.frequencyHz,
    focus_frequencies_hz: [],
    ...(wavevector ? { mode_wavevector_rad_per_m: wavevector } : {}),
    extract_mode_3d: requestVolume,
  };
  const mode = await extractFftSpatialField(client, spec, sample, resultRevision, fem);
  if (!isCurrent()) return;

  // A single temporal transform produces the thickness average and the full volume.
  // Reserve space for both and keep the current spectrum hot before inserting either.
  const paired = Boolean(wavevector && requestVolume);
  if (wavevector) {
    const source = registry.getPayloadForDataset<TrajectoryPostprocessResult>(parent.id);
    const grid = source?.effective_grid_shape;
    const slice = mode.modeSlice2D;
    const field = mode.modeVolume3D;
    if (grid && (grid[0] !== slice?.nx || grid[1] !== slice?.ny ||
        (field && (field.nx !== grid[0] || field.ny !== grid[1] || field.nz !== grid[2])))) {
      throw new Error("The returned mode does not match the dispersion grid.");
    }
    const bytes = estimatePayloadBytes(source) + estimatePayloadBytes(mode.modeSlice2D) +
      estimatePayloadBytes(mode.modeVolume3D);
    if (!source || bytes > registry.cacheStats().maxBytes) {
      throw new Error("The spectrum and mode exceed the available cache. Reduce the region and retry.");
    }
  }

  const publish = (asVolume: boolean, activate: boolean) => {
    const viewId = fftFieldViewId(sample.sampleId, asVolume, channel);
    const id = `${parent.id}:${viewId}`;
    const base = buildFftSpatialModeView(mode, id);
    const profileLabel = spatial
      ? `Profile · ${Number((sample.frequencyHz / 1e9).toPrecision(6))} GHz · all k`
      : base.label;
    const label = wavevector
      ? [modeLabel(wavevector, sample.frequencyHz), asVolume ? "3D" : "2D", channel].filter(Boolean).join(" · ")
      : [profileLabel, asVolume && "3D", channel].filter(Boolean).join(" · ");
    const view = { ...base, viewId, label };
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
      payload: mode.femMode ?? (asVolume ? mode.modeVolume3D : mode.modeSlice2D),
    });
    if (!registry.hasPayload(child.payloadLeaseId)) {
      registry.remove(id);
      throw new Error("The field exceeds the available cache. Reduce the region and retry.");
    }
    const select = activate && workspace.get().selection === selection;
    if (!workspace.publishInstanceResultView(instanceId, parent.id, view, select)) registry.remove(id);
  };
  if (paired) publish(true, false);
  publish(requestVolume && !paired, true);
}
