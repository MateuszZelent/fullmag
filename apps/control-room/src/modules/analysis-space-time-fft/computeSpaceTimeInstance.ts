import {
  buildDerivedDatasetOwnerKey,
  type AnalysisInstance,
  type AnalyzeWorkspaceStore,
  type DerivedDatasetRegistry,
  type SourceInspectionRecord,
} from "@/kernel/analysis";
import { normalizeFftDraftParams } from "@/shared/domain/analysis/fftSpectrumModel";
import { defaultWavevectorAngleDeg, selectedGridShape } from "@/shared/domain/analysis/stage2SignalPipeline";
import { validateTargetScope } from "@/shared/domain/analysis/targetScopeModel";
import {
  createTrajectoryPostprocessingClient,
  type ControlRoomApiTargetLike,
  type TrajectoryPostprocessResult,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  buildSpaceTimeFftSpec,
  DEFAULT_SPACE_TIME_FFT_PARAMS,
  type SpaceTimeFftComputeRunner,
  type SpaceTimeFftMode,
  type SpaceTimeFftPublishedOutput,
} from "./spaceTimeFftModel";

type Built = Extract<ReturnType<typeof buildSpaceTimeFftSpec>, { ok: true }>;

function buildInstanceSpec(
  instance: AnalysisInstance,
  inspection: SourceInspectionRecord | undefined,
  mode: SpaceTimeFftMode,
): Built {
  const meta = inspection?.trajectoryInspect;
  if (!meta?.grid_shape || inspection?.status !== "ready" || !meta.uniform_sampling ||
      !meta.grid_shape.every((n) => Number.isSafeInteger(n) && n > 0) ||
      !meta.cell_size_m?.slice(0, 2).every((n) => Number.isFinite(n) && n > 0)) {
    throw new Error("Space-Time FFT requires an inspected grid, cell sizes and uniform time sampling.");
  }
  const catalog = inspection.targetCatalog ?? meta.target_catalog;
  if (meta.synthetic_fallback || inspection.isSynthetic || inspection.isFemNodalTrajectory ||
      meta.axis_order === "fem_nodal" || catalog?.discretization === "fem_nodal") {
    throw new Error("Space-Time FFT needs a recorded regular grid. FEM nodes require wavevector projection.");
  }
  const validation = validateTargetScope(instance.targetScope, catalog, mode, meta.axis_order);
  if (!validation.valid) throw new Error(validation.issues[0]?.message ?? "Invalid FFT target.");
  // A sample-only catalog carries no material mask. A verified grid still has
  // spatial coordinates, so it can be transformed over all recorded samples.
  if ((!catalog || catalog.discretization === "sample_only") &&
      instance.targetScope.kind !== "all_recorded_samples") {
    throw new Error("This grid has no verified mask. Select All recorded samples.");
  }
  const raw = instance.draftParams;
  const time = normalizeFftDraftParams({ baseline: "mean", ...raw });
  if (raw.window === "blackman") throw new Error("Select a supported time window before computing.");
  if (time.zeroPadFactor === 8) throw new Error("Space-Time FFT supports padding factors 1, 2 or 4.");
  const built = buildSpaceTimeFftSpec({
    ...DEFAULT_SPACE_TIME_FFT_PARAMS,
    mode,
    path: inspection.trajectoryPath || meta.path,
    arrayName: meta.selected_array,
    tStartS: time.tStartS,
    tEndS: time.tEndS,
    component: time.component,
    baseline: time.baseline,
    detrend: time.detrend,
    removeDcBin: time.removeDcBin,
    window: time.window,
    zeroPadFactor: time.zeroPadFactor,
    spaceWindow: normalizeFftDraftParams({ window: raw.spaceWindow }).window,
    axisAngleDeg: typeof raw.axisAngleDeg === "number" ? raw.axisAngleDeg : defaultWavevectorAngleDeg(selectedGridShape(meta.grid_shape, instance.targetScope)),
    kZeroPadFactor: raw.kZeroPadFactor === 1 || raw.kZeroPadFactor === 4 ? raw.kZeroPadFactor : 2,
    orthAvgMode: raw.orthAvgMode === "incoherent_power" ? "incoherent_power" : "coherent_magnetization",
    focusFrequencyHz: mode === "dispersion_3d" && typeof raw.focusFrequencyHz === "number"
      ? raw.focusFrequencyHz : null,
    fMinHz: time.fMinHz,
    fMaxHz: time.fMaxHz,
    targetScope: instance.targetScope,
    computeDevice: time.computeDevice,
  }, {
    discretization: catalog?.discretization === "fdm_multilayer" ? "fdm_multilayer" : "fdm",
    gridShape: meta.grid_shape,
    nyquistHz: meta.nyquist_hz,
    uniformSamplingHint: meta.uniform_sampling,
  });
  if (!built.ok) throw new Error(built.message);
  if (instance.targetScope.kind === "spatial_roi" && catalog && !catalog.has_verified_magnetic_domain) {
    // An index crop is valid on a recorded grid even without a magnetic mask.
    return { ...built, spec: { ...built.spec, target_scope: {
      ...built.spec.target_scope, kind: "all_recorded_samples", weight_rule: "uniform_all_recorded_samples",
    } } };
  }
  return built;
}

function checkSpectrum(result: TrajectoryPostprocessResult, mode: SpaceTimeFftMode) {
  const map = result.heatmap_2d;
  const nx = result.k_axis_rad_per_m.length;
  const rows = mode === "dispersion_1d" ? result.frequencies_hz.length : nx;
  const cols = mode === "dispersion_1d" ? nx : result.k2_axis_rad_per_m.length;
  if (result.synthetic_fallback || result.operation !== mode || !map || !rows || !cols ||
      !result.frequencies_hz.length || map.shape[0] !== rows || map.shape[1] !== cols ||
      map.values.length !== rows * cols) {
    throw new Error("The returned spectrum does not match the requested frequency and wavevector axes.");
  }
}

const active = new WeakMap<AnalyzeWorkspaceStore, Map<string, AbortController>>();

export function cancelSpaceTimeFft(workspace: AnalyzeWorkspaceStore, instanceId: string): void {
  const controller = active.get(workspace)?.get(instanceId);
  if (!controller) return;
  controller.abort();
  active.get(workspace)?.delete(instanceId);
  workspace.cancelInstanceCompute(instanceId);
}

export async function computeSpaceTimeFft(
  instanceId: string,
  workspace: AnalyzeWorkspaceStore,
  registry: DerivedDatasetRegistry,
  api: ControlRoomApiTargetLike,
  runner?: SpaceTimeFftComputeRunner,
): Promise<void> {
  const state = workspace.get();
  const instance = state.instances.find((row) => row.instanceId === instanceId);
  if (instance?.moduleId !== "analysis.space-time-fft" || instance.activeAttempt) return;
  const source = state.sources.find((row) => row.id === instance.sourceId);
  const sourceRevision = source ? state.sourceRevisions[source.id] : null;
  if (source && sourceRevision && sourceRevision !== instance.sourceRevision) {
    workspace.changeInstanceSource(instanceId, source.id, sourceRevision);
  }
  const params = instance.draftParams;
  const mode = (params.methodId ?? params.operation) === "dispersion_3d" ? "dispersion_3d" : "dispersion_1d";
  const attemptId = `space-time:${instanceId}:${crypto.randomUUID()}`;
  const generation = workspace.getResetGeneration();
  const controller = new AbortController();
  const controllers = active.get(workspace) ?? new Map<string, AbortController>();
  active.set(workspace, controllers);
  controllers.set(instanceId, controller);
  workspace.beginInstanceCompute(instanceId, { attemptId, operation: mode });
  const current = () => !controller.signal.aborted && workspace.getResetGeneration() === generation &&
    workspace.get().instances.find((row) => row.instanceId === instanceId)?.activeAttempt?.attemptId === attemptId;
  try {
    if (!source) throw new Error("Select a recorded spatial trajectory.");
    const { spec, outputKind } = buildInstanceSpec(instance, state.sourceInspections[source.id], mode);
    const ownerKey = buildDerivedDatasetOwnerKey({ api });
    const options = { signal: controller.signal };
    const result = await (runner
      ? runner.runPipeline(spec, options)
      : createTrajectoryPostprocessingClient({
          api, sessionless: source.kind !== "active-study", fallbackToLocal: false,
        }).runTrajectoryPipeline(spec, options));
    if (!current()) return;
    if (workspace.get().sourceRevisions[source.id] !== state.sourceRevisions[source.id]) {
      throw new Error("Trajectory changed during Compute. Inspect the new revision first.");
    }
    checkSpectrum(result, mode);
    const revision = instance.resultRevision + 1;
    const id = `derived:${instanceId}:dsf:${result.cache_key}:r${revision}`;
    registry.register({
      id, ownerKey, cacheKey: result.cache_key, payloadLeaseId: `lease:${id}`,
      label: instance.label, parentSourceId: source.id, parentSourceKind: source.kind,
      producerInstanceId: instanceId, outputId: "dsf", outputRevision: revision,
      datasetKind: outputKind, recipe: { kind: "single-trajectory", spec },
      persistedArtifactPath: result.persisted_artifact_path, payload: result,
    });
    workspace.markInstanceComputed(instanceId, {
      attemptId, operation: mode, resultDatasetId: id, activeViewId: "space-time-heatmap",
      views: [{
        viewId: "space-time-heatmap", kind: "space-time-heatmap", outputKey: "dsf",
        label: mode === "dispersion_1d" ? "Dispersion · S(k, f)" : "Dispersion · S(kx, ky, f)",
        requiresCompute: false, datasetId: id, outputRevision: String(revision),
      }],
    });
  } catch (error) {
    if (current()) workspace.markInstanceFailed(instanceId, {
      attemptId, error: error instanceof Error ? error.message : String(error),
    });
  } finally {
    if (controllers.get(instanceId) === controller) controllers.delete(instanceId);
  }
}

export function readSpaceTimeFft(
  instance: AnalysisInstance, registry: DerivedDatasetRegistry,
): SpaceTimeFftPublishedOutput | null {
  const id = instance.resultDatasetId;
  if (!id) return null;
  const dataset = registry.get(id);
  if (!dataset || dataset.producerInstanceId !== instance.instanceId ||
      dataset.parentSourceId !== instance.sourceId || dataset.outputRevision !== instance.resultRevision ||
      (dataset.datasetKind !== "dsf_1d" && dataset.datasetKind !== "dsf_3d") ||
      dataset.recipe.kind !== "single-trajectory") return null;
  const result = registry.getPayloadForDataset<TrajectoryPostprocessResult>(id);
  const target = (dataset.recipe.spec as Built["spec"]).target_scope;
  if (!result || !target || result.cache_key !== dataset.cacheKey) return null;
  return {
    result, outputKind: dataset.datasetKind, cacheKey: result.cache_key,
    frequenciesHz: result.frequencies_hz, k1AxisRadPerM: result.k_axis_rad_per_m,
    k2AxisRadPerM: result.k2_axis_rad_per_m, hasTwoWavevectorAxes: dataset.datasetKind === "dsf_3d",
    appliedTargetScope: target,
  };
}
