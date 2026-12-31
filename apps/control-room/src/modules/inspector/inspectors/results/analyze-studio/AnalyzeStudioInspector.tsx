"use client";

import { resolveSignalRecording } from "@/shared/domain/analysis/signalRecording";
import { isSignalAnalysis, signalSettingsProblem } from "@/shared/domain/analysis/signalSettings";
import { useCallback, useEffect, useMemo, useRef, useSyncExternalStore } from "react";

import {
  ANALYTICAL_MODEL_CONTRACT_VERSION_V2,
  buildDerivedDatasetOwnerKey,
  selectActiveAnalyticalModel,
  selectActiveFolder,
  selectActiveInstance,
  selectActiveReference,
  selectActiveSolverResult,
  selectActiveSource,
  describeSpectrumView,
  useAnalyzeWorkspaceSelector,
  useAnalyzeWorkspaceStore,
  useDerivedDatasetRegistry,
  type AnalysisInstance,
  type AnalyticalModelInstance,
  type AnalyzeWorkspaceStore,
  type DerivedDatasetRegistry,
} from "@/kernel/analysis";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";
import { useAnalyticalModelLibraryResource } from "@/kernel/resources/analyticalModelLibraryResources";
import {
  AnalysisTargetScopeSection,
  AnalyticalModelsReferenceSection,
} from "@/shared/analysis";
import {
  assessProjectAnalyticalModel,
  buildDefaultSamplingForQuantity,
  getAnalyticalManifestCompatibilityIssue,
  isCurrentAnalyticalResult,
  toScientificModelProvenance,
  type AnalyticalModelManifestDto,
  type EvaluateRequestDto,
  type EvaluateResultDto,
} from "@/shared/domain/analysis/analyticalStudyModel";
import {
  buildDefaultFftViews,
  buildFftSpectrumPipelineSpec,
  normalizeFftDraftParams,
} from "@/shared/domain/analysis/fftSpectrumModel";
import {
  formatTargetScopeSummary,
  validateTargetScope,
  resolveInspectedTargetCatalog,
  type TrajectoryInspectWithTarget,
  type TrajectoryPostprocessResultWithTarget,
} from "@/shared/domain/analysis/targetScopeModel";
import {
  createTrajectoryPostprocessingClient,
  type ControlRoomApiTargetLike,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  AnalyzeInstanceInspector,
  type AnalyzeInstanceInspectorExtensions,
} from "./AnalyzeInstanceInspectorSpec";
import { AnalyzeAnalyticalModelInspector } from "./AnalyzeModelAndMetaSpecs";
import {
  AnalyzeEmptyInspector,
  AnalyzeFolderInspector,
  AnalyzeSpectrumInspector,
  AnalyzeReferenceInspector,
  AnalyzeSolverResultInspector,
} from "./AnalyzeTreeInspectors";
import { AnalyzeSourceInspector } from "./AnalyzeSourceInspectorSpec";
import {
  buildAnalyticalModelRecipeFallbackSpec,
  buildEvaluateRequestForModel,
  buildTrajectoryPipelineSpecForInstance,
  createCopiedReferenceBinding,
  createLinkedReferenceBinding,
  createPinnedReferenceBinding,
  datasetKindForAnalyticalQuantity,
  resolveOperationForInstance,
  resolveTrajectoryPathForInstance,
} from "./analyzeStudioInspectorHelpers";

export type { AnalyzeInstanceInspectorExtensions };

export interface AnalyzeStudioInspectorProps {
  readonly workspaceStore?: AnalyzeWorkspaceStore;
  readonly derivedRegistry?: DerivedDatasetRegistry;
  readonly extensions?: AnalyzeInstanceInspectorExtensions;
  /** Optional pre-fetched analytical model manifests (for tests or standalone embeds). */
  readonly catalogManifests?: readonly AnalyticalModelManifestDto[];
  readonly onComputeInstance?: (instance: AnalysisInstance) => Promise<void> | void;
  readonly onEvaluateModel?: (model: AnalyticalModelInstance) => Promise<void> | void;
}

interface AnalyticalModelsEvaluateApiLike {
  evaluate(
    modelId: string,
    request: EvaluateRequestDto,
    options?: { readonly signal?: AbortSignal },
  ): Promise<EvaluateResultDto>;
}

function hasWorkspaceAnalyticalModelsApi(api: unknown): boolean {
  if (!api || typeof api !== "object") return false;
  const ws = (api as { workspace?: { analyticalModels?: { list?: unknown } } }).workspace;
  return typeof ws?.analyticalModels?.list === "function";
}

function getAnalyticalModelsEvaluateApi(
  api: unknown,
): AnalyticalModelsEvaluateApiLike | null {
  if (!api || typeof api !== "object") return null;
  const evalApi = (
    api as { analysis?: { analyticalModels?: AnalyticalModelsEvaluateApiLike } }
  ).analysis?.analyticalModels;
  return typeof evalApi?.evaluate === "function" ? evalApi : null;
}

function extractErrorMessage(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message.trim().length > 0) {
    return error.message;
  }
  if (typeof error === "string" && error.trim().length > 0) {
    return error;
  }
  return fallback;
}

function isAbortError(error: unknown): boolean {
  return (
    error instanceof DOMException
      ? error.name === "AbortError"
      : error instanceof Error &&
        (error.name === "AbortError" ||
          error.message.toLowerCase().includes("abort"))
  );
}

let inspectorAttemptNonce = 0;

function nextInspectorAttemptId(prefix: string, id: string): string {
  inspectorAttemptNonce += 1;
  return `${prefix}:${id}:${Date.now().toString(36)}:${inspectorAttemptNonce}`;
}

/**
 * Isolated hook wrapper rendered ONLY when `KernelContext` exposes
 * `api.workspace.analyticalModels`, keeping standalone unit tests crash-free.
 */
function ConnectedAnalyzeStudioInspectorContent({
  workspace,
  derivedRegistry,
  api,
  extensions,
  onComputeInstance,
  onEvaluateModel,
}: {
  readonly workspace: AnalyzeWorkspaceStore;
  readonly derivedRegistry: DerivedDatasetRegistry;
  readonly api: ControlRoomApiTargetLike | null;
  readonly extensions?: AnalyzeInstanceInspectorExtensions;
  readonly onComputeInstance?: (instance: AnalysisInstance) => Promise<void> | void;
  readonly onEvaluateModel?: (model: AnalyticalModelInstance) => Promise<void> | void;
}) {
  const library = useAnalyticalModelLibraryResource({ enabled: true });
  return (
    <AnalyzeStudioInspectorBody
      api={api}
      catalogManifests={library.data?.models ?? []}
      derivedRegistry={derivedRegistry}
      extensions={extensions}
      workspace={workspace}
      onComputeInstance={onComputeInstance}
      onEvaluateModel={onEvaluateModel}
    />
  );
}

function AnalyzeStudioInspectorBody({
  workspace,
  derivedRegistry,
  api,
  extensions,
  catalogManifests,
  onComputeInstance,
  onEvaluateModel,
}: {
  readonly workspace: AnalyzeWorkspaceStore;
  readonly derivedRegistry: DerivedDatasetRegistry;
  readonly api: ControlRoomApiTargetLike | null;
  readonly extensions?: AnalyzeInstanceInspectorExtensions;
  readonly catalogManifests: readonly AnalyticalModelManifestDto[];
  readonly onComputeInstance?: (instance: AnalysisInstance) => Promise<void> | void;
  readonly onEvaluateModel?: (model: AnalyticalModelInstance) => Promise<void> | void;
}) {
  const state = useAnalyzeWorkspaceSelector((s) => s, { store: workspace });
  const derivedVersion = useSyncExternalStore(
    useCallback((cb) => derivedRegistry.subscribe(cb), [derivedRegistry]),
    useCallback(() => derivedRegistry.getRevision(), [derivedRegistry]),
    useCallback(() => derivedRegistry.getRevision(), [derivedRegistry]),
  );

  const abortByInstanceRef = useRef<Map<string, AbortController>>(new Map());
  const abortByModelRef = useRef<Map<string, AbortController>>(new Map());
  const inspectedSourcePathsRef = useRef<Set<string>>(new Set());

  const activeSource = useMemo(
    () => (state.selection.kind === "source" ? selectActiveSource(state) : null),
    [state],
  );
  const activeInstance = useMemo(
    () =>
      state.selection.kind === "analysis-instance" ? selectActiveInstance(state) : null,
    [state],
  );
  const activeModel = useMemo(() => selectActiveAnalyticalModel(state), [state]);
  const activeFolder = useMemo(() => selectActiveFolder(state), [state]);
  const activeReference = useMemo(() => selectActiveReference(state), [state]);
  const activeSolverResult = useMemo(() => selectActiveSolverResult(state), [state]);

  // Read-only lazy `inspectTrajectory` backfill when an instance's source was restored
  // (e.g. from sidecar) without `targetCatalog` populated yet — ZERO compute requests.
  const activeInstanceSourceId = activeInstance?.sourceId ?? null;
  const inspectionRecord = activeInstanceSourceId ? state.sourceInspections[activeInstanceSourceId] : undefined;
  // The archive bridge owns standalone inspections, including dataset discovery.
  // An Inspector-only response must never replace a pending or newer record.
  const archiveOwnsRead = state.documentOwnerKey?.startsWith("analyze-tab:") &&
    state.sources.some((source) => source.id === activeInstanceSourceId && source.kind === "standalone-file");
  const activeInput = state.sources.find(s => s.id === activeInstanceSourceId);
  const sourceArray = activeInput?.kind === "standalone-file" ? activeInput.arrayName ?? null : null;
  const activeInstanceTrajPath = activeInstance
    ? resolveTrajectoryPathForInstance(activeInstance, state)
    : null;

  useEffect(() => {
    if (!api || !activeInstanceSourceId || !activeInstanceTrajPath || archiveOwnsRead ||
        inspectionRecord?.status === "inspecting" || inspectionRecord?.trajectoryInspect ||
        inspectionRecord?.targetCatalog) return;
    const generation = workspace.getResetGeneration();
    const inspectedPaths = inspectedSourcePathsRef.current;
    const dedupeKey = JSON.stringify([generation, activeInstanceSourceId, activeInstanceTrajPath, sourceArray]);
    if (inspectedPaths.has(dedupeKey)) return;
    inspectedPaths.add(dedupeKey);

    const controller = new AbortController();
    const client = createTrajectoryPostprocessingClient({
      api,
      sessionless: true,
      fallbackToLocal: false,
    });
    void client
      .inspectTrajectory({ path: activeInstanceTrajPath, array_name: sourceArray }, { signal: controller.signal })
      .then((inspectedRaw) => {
        if (controller.signal.aborted) {
          inspectedPaths.delete(dedupeKey);
          return;
        }
        const inspected = inspectedRaw as TrajectoryInspectWithTarget;
        const latest = workspace.get().sourceInspections[activeInstanceSourceId];
        if (latest !== inspectionRecord || generation !== workspace.getResetGeneration()) return;
        workspace.setSourceInspection(activeInstanceSourceId, {
          status: latest?.status ?? "ready",
          capabilities: latest?.capabilities ?? null,
          datasets: latest?.datasets ?? null,
          isFemNodalTrajectory:
            latest?.isFemNodalTrajectory ||
            inspected.target_catalog?.discretization === "fem_nodal" ||
            inspected.axis_order === "fem_nodal",
          spatialAxisCount: latest?.spatialAxisCount ?? null,
          isPartial: latest?.isPartial ?? false,
          isSynthetic: Boolean(inspected.synthetic_fallback),
          inspectedRevision: latest?.inspectedRevision ?? null,
          errorMessage: latest?.errorMessage ?? null,
          trajectoryPath: activeInstanceTrajPath,
          trajectoryInspect: inspected,
          targetCatalog: resolveInspectedTargetCatalog(inspected),
          simulationProvenance: inspected.simulation_provenance ?? null,
          metadata: {
            ...(latest?.metadata ?? {}),
            dtS: inspected.dt_s,
            nyquistHz: inspected.nyquist_hz,
            kMaxRadPerM: inspected.k_max_rad_per_m,
            uniformSampling: inspected.uniform_sampling,
            sampleCount: inspected.total_frames ?? null,
            domainCount: inspected.target_catalog?.objects?.length ?? null,
          },
        });
      })
      .catch(() => {
        inspectedPaths.delete(dedupeKey);
      });

    return () => {
      controller.abort();
      inspectedPaths.delete(dedupeKey);
    };
  }, [
    activeInstanceSourceId,
    sourceArray,
    activeInstanceTrajPath,
    archiveOwnsRead,
    inspectionRecord,
    api,
    workspace,
  ]);

  const usableManifests = useMemo(
    () => catalogManifests.filter((m) => !getAnalyticalManifestCompatibilityIssue(m)),
    [catalogManifests],
  );
  const usableProjectModels = useMemo(
    () => state.analyticalModels.filter(
      (model) => assessProjectAnalyticalModel(model, usableManifests).status === "compatible",
    ),
    [state.analyticalModels, usableManifests],
  );

  const evaluatedResultsByModelId = useMemo<
    Readonly<Record<string, EvaluateResultDto | undefined>>
  >(() => {
    void derivedVersion;
    const map: Record<string, EvaluateResultDto | undefined> = {};
    for (const model of usableProjectModels) {
      const ds = model.resultDatasetId
        ? derivedRegistry.get(model.resultDatasetId)
        : derivedRegistry.getLatestForProducer(model.modelInstanceId);
      if (ds) {
        const payload = derivedRegistry.getPayload<EvaluateResultDto>(ds.payloadLeaseId);
        if (payload?.payload && isCurrentAnalyticalResult(model, ds, payload)) {
          map[model.modelInstanceId] = payload;
        }
      }
    }
    return map;
  }, [derivedRegistry, derivedVersion, usableProjectModels]);

  const handleEvaluateModel = useCallback(
    async (model: AnalyticalModelInstance) => {
      // Standalone embeds can supply an evaluator without the API-backed catalog.
      const compatibility =
        onEvaluateModel && catalogManifests.length === 0 &&
        model.contractVersion === ANALYTICAL_MODEL_CONTRACT_VERSION_V2
          ? model.recordCompatibility
          : assessProjectAnalyticalModel(model, catalogManifests);
      if (compatibility?.status === "blocked_read_only") {
        workspace.markAnalyticalModelFailed(model.modelInstanceId, {
          error:
            compatibility.reason ??
            "Saved analytical model record is read-only and blocked from recomputation.",
        });
        return;
      }

      if (onEvaluateModel) {
        await onEvaluateModel(model);
        return;
      }

      const evalApi = getAnalyticalModelsEvaluateApi(api);
      if (!evalApi) {
        workspace.markAnalyticalModelFailed(model.modelInstanceId, {
          error: "Analytical Models evaluation API is unavailable in this environment.",
        });
        return;
      }

      const manifest =
        catalogManifests.find((m) => m.model_id === model.modelId) ?? null;
      const request = buildEvaluateRequestForModel(model, manifest);
      const attemptId = nextInspectorAttemptId("eval", model.modelInstanceId);

      const prevAbort = abortByModelRef.current.get(model.modelInstanceId);
      if (prevAbort && !prevAbort.signal.aborted) {
        prevAbort.abort("Superseded by new Evaluate");
      }
      const abortCtrl = new AbortController();
      abortByModelRef.current.set(model.modelInstanceId, abortCtrl);

      workspace.beginAnalyticalModelCompute(model.modelInstanceId, {
        attemptId,
        operation: model.executionMode,
      });

      try {
        const evalResult = await evalApi.evaluate(model.modelId, request, {
          signal: abortCtrl.signal,
        });

        if (abortCtrl.signal.aborted) {
          workspace.cancelAnalyticalModelCompute(model.modelInstanceId, attemptId);
          return;
        }

        const ownerKey = buildDerivedDatasetOwnerKey({ api });
        const nextRevision = model.computeRevision + 1;
        const cacheKey = `model:${model.modelInstanceId}:${evalResult.quantity}:${evalResult.provenance.input_sha256}`;
        const derivedId = `derived:${cacheKey}`;
        const registered = derivedRegistry.register({
          id: derivedId,
          ...(ownerKey ? { ownerKey } : {}),
          cacheKey,
          label: `${model.label} (${evalResult.quantity})`,
          parentSourceId: model.modelInstanceId,
          parentSourceKind: "standalone-file",
          producerInstanceId: model.modelInstanceId,
          outputId: evalResult.quantity,
          outputRevision: nextRevision,
          parentInputs: [
            {
              kind: "analytical_model",
              id: model.modelInstanceId,
              outputId: evalResult.quantity,
              revision: String(nextRevision),
              role: "model",
            },
          ],
          datasetKind: datasetKindForAnalyticalQuantity(evalResult.quantity),
          compatibleModules: [
            "analysis.analytical-study",
            "analysis.fft-spectrum",
            "analysis.comparison",
          ],
          recipe: {
            kind: "analytical-model",
            spec: buildAnalyticalModelRecipeFallbackSpec(model),
            analyticalModelId: model.modelId,
            analyticalQuantity: evalResult.quantity,
          },
          payload: evalResult,
        });

        workspace.markAnalyticalModelComputed(model.modelInstanceId, {
          attemptId,
          resultDatasetId: registered.id,
          provenance: toScientificModelProvenance(evalResult.provenance),
        });
      } catch (error) {
        if (abortCtrl.signal.aborted || isAbortError(error)) {
          workspace.cancelAnalyticalModelCompute(model.modelInstanceId, attemptId);
          return;
        }
        workspace.markAnalyticalModelFailed(model.modelInstanceId, {
          attemptId,
          error: extractErrorMessage(error, "Analytical model evaluation failed."),
        });
      } finally {
        if (abortByModelRef.current.get(model.modelInstanceId) === abortCtrl) {
          abortByModelRef.current.delete(model.modelInstanceId);
        }
      }
    },
    [api, catalogManifests, derivedRegistry, onEvaluateModel, workspace],
  );

  const handleComputeInstance = useCallback(
    async (instance: AnalysisInstance) => {
      if (onComputeInstance) {
        await onComputeInstance(instance);
        return;
      }

      const attemptId = nextInspectorAttemptId("compute", instance.instanceId);

      // Standalone Analytical Study evaluates its bound AnalyticalModelInstance directly — never requires a .zarr/.h5 trajectory!
      if (instance.moduleId === "analysis.analytical-study") {
        const modelBinding = instance.inputBindings.find(
          (binding) => binding.kind === "analytical_model",
        );
        const boundModel = modelBinding
          ? workspace
              .get()
              .analyticalModels.find(
                (m) => m.modelInstanceId === modelBinding.modelInstanceId,
              ) ?? null
          : null;
        if (!boundModel) {
          workspace.markInstanceFailed(instance.instanceId, {
            error:
              "Bind an Analytical Model from Analytical Model Library before running Compute.",
          });
          return;
        }
        workspace.beginInstanceCompute(instance.instanceId, {
          attemptId,
          operation: boundModel.executionMode,
        });
        await handleEvaluateModel(boundModel);
        const updatedModel = workspace
          .get()
          .analyticalModels.find(
            (m) => m.modelInstanceId === boundModel.modelInstanceId,
          );
        if (updatedModel?.status === "ready") {
          workspace.markInstanceComputed(instance.instanceId, {
            attemptId,
            resultDatasetId: updatedModel.resultDatasetId,
            views: instance.views.map((v) => ({
              ...v,
              requiresCompute: false,
              datasetId: updatedModel.resultDatasetId,
            })),
            operation: boundModel.executionMode,
          });
        } else {
          workspace.markInstanceFailed(instance.instanceId, {
            attemptId,
            error:
              updatedModel?.lastError ??
              "Analytical model evaluation did not complete.",
          });
        }
        return;
      }

      // Multi-input comparison updates its committed comparison revision directly from bound outputs.
      if (instance.moduleId === "analysis.comparison") {
        workspace.beginInstanceCompute(instance.instanceId, {
          attemptId,
          operation: "compare",
        });
        workspace.markInstanceComputed(instance.instanceId, {
          attemptId,
          resultDatasetId: instance.resultDatasetId,
          views: instance.views.map((v) => ({ ...v, requiresCompute: false })),
          operation: "compare",
        });
        return;
      }

      if (!api) {
        workspace.markInstanceFailed(instance.instanceId, {
          error: "Control Room API is unavailable for explicit Compute.",
        });
        return;
      }

      if (instance.moduleId === "analysis.space-time-fft") {
        const { computeSpaceTimeFft } = await import("@/modules/analysis-space-time-fft/public");
        await computeSpaceTimeFft(instance.instanceId, workspace, derivedRegistry, api);
        return;
      }

      const latestState = workspace.get();
      const base = instance.sourceId ? latestState.sourceInspections[instance.sourceId] : undefined;
      const recording = isSignalAnalysis(instance.moduleId)
        ? resolveSignalRecording(latestState.sources.find(s => s.id === instance.sourceId),
            base, instance.draftParams, instance.inputBindings) : null;
      const trajectoryPath = recording?.path ?? resolveTrajectoryPathForInstance(instance, latestState);
      if (!trajectoryPath) {
        workspace.markInstanceFailed(instance.instanceId, {
          error:
            "Select a trajectory data source (.zarr / .h5) in Input before running Compute.",
        });
        return;
      }

      const inspection = recording ? recording.inspection : base;
      const issue = recording?.problem ?? signalSettingsProblem(instance.moduleId, instance.draftParams, instance.targetScope, inspection);
      if (issue) {
        workspace.markInstanceFailed(instance.instanceId, { error: issue });
        return;
      }
      const isFft = instance.moduleId === "analysis.fft-spectrum";
      if (isFft) {
        const validation = validateTargetScope(
          instance.targetScope, inspection?.targetCatalog, "temporal_fft",
          inspection?.trajectoryInspect?.axis_order,
        );
        if (!validation.valid || instance.draftParams.window === "blackman") {
          workspace.markInstanceFailed(instance.instanceId, {
            error: validation.issues[0]?.message ?? "Choose a supported window before computing FFT.",
          });
          return;
        }
      }
      const spec = isFft
        ? buildFftSpectrumPipelineSpec({
            sourcePath: trajectoryPath,
            draftParams: normalizeFftDraftParams(instance.draftParams),
            targetScope: instance.targetScope,
            inspectMeta: inspection?.trajectoryInspect,
          })
        : buildTrajectoryPipelineSpecForInstance(
            instance, trajectoryPath, inspection?.targetCatalog, inspection?.trajectoryInspect?.axis_order,
            inspection?.trajectoryInspect?.selected_array,
          );

      const sourceRevision = instance.sourceId ? latestState.sourceRevisions[instance.sourceId] : null;
      if (instance.sourceId && sourceRevision && instance.sourceRevision !== sourceRevision) {
        workspace.changeInstanceSource(instance.instanceId, instance.sourceId, sourceRevision);
      }
      const prevAbort = abortByInstanceRef.current.get(instance.instanceId);
      if (prevAbort && !prevAbort.signal.aborted) {
        prevAbort.abort("Superseded by new Compute");
      }
      const abortCtrl = new AbortController();
      abortByInstanceRef.current.set(instance.instanceId, abortCtrl);

      workspace.beginInstanceCompute(instance.instanceId, {
        attemptId,
        operation: spec.operation,
      });

      try {
        const client = createTrajectoryPostprocessingClient({
          api,
          sessionless: true,
          fallbackToLocal: false,
        });
        const result = (await client.runTrajectoryPipeline(spec, {
          signal: abortCtrl.signal,
        })) as TrajectoryPostprocessResultWithTarget;

        if (abortCtrl.signal.aborted) {
          workspace.cancelInstanceCompute(instance.instanceId, attemptId);
          return;
        }

        if (workspace.get().instances.find((row) => row.instanceId === instance.instanceId)
            ?.activeAttempt?.attemptId !== attemptId) return;
        if (result.operation !== spec.operation || result.synthetic_fallback) {
          throw new Error("The returned data do not match the requested trajectory analysis.");
        }
        const ownerKey = buildDerivedDatasetOwnerKey({ api });
        const boundSource = instance.sourceId
          ? workspace.get().sources.find((s) => s.id === instance.sourceId) ?? null
          : null;
        const nextRevision = instance.resultRevision + 1;
        const derivedId = `derived:${instance.instanceId}:${result.cache_key}:r${nextRevision}`;
        const registered = derivedRegistry.register({
          id: derivedId,
          payloadLeaseId: `lease:${derivedId}`,
          ...(ownerKey ? { ownerKey } : {}),
          cacheKey: result.cache_key,
          label: `${instance.label} (${formatTargetScopeSummary(instance.targetScope, inspection?.targetCatalog)})`,
          parentSourceId: instance.sourceId ?? `standalone-file:${trajectoryPath}`,
          parentSourceKind: boundSource?.kind ?? "standalone-file",
          producerInstanceId: instance.instanceId,
          outputId: spec.operation === "stft" ? "stft" : spec.operation === "core_tracking" ? "core_tracks" : "spectrum",
          outputRevision: nextRevision,
          datasetKind: spec.operation === "stft" ? "stft_spectrogram"
            : spec.operation === "core_tracking" ? "core_trajectory" : "fmr_spectrum",
          recipe: {
            kind: "single-trajectory",
            spec,
          },
          hasSpatialModeSlice: Boolean(result.mode_slice_2d),
          persistedArtifactPath: result.persisted_artifact_path,
          isSynthetic: Boolean(result.synthetic_fallback),
          payload: result,
        });

        const updatedViews = isFft
          ? buildDefaultFftViews(nextRevision, derivedId, {})
          : instance.views.map((view) => ({
              ...view, requiresCompute: false, datasetId: registered.id, outputRevision: String(nextRevision),
            }));

        workspace.markInstanceComputed(instance.instanceId, {
          attemptId,
          resultDatasetId: registered.id,
          views: updatedViews,
          operation: spec.operation,
        });
      } catch (error) {
        if (abortCtrl.signal.aborted || isAbortError(error)) {
          workspace.cancelInstanceCompute(instance.instanceId, attemptId);
          return;
        }
        workspace.markInstanceFailed(instance.instanceId, {
          attemptId,
          error: extractErrorMessage(error, "Explicit Compute request failed."),
        });
      } finally {
        if (abortByInstanceRef.current.get(instance.instanceId) === abortCtrl) {
          abortByInstanceRef.current.delete(instance.instanceId);
        }
      }
    },
    [api, derivedRegistry, handleEvaluateModel, onComputeInstance, workspace],
  );

  const handleCancelInstance = useCallback(
    (instance: AnalysisInstance) => {
      if (instance.moduleId === "analysis.space-time-fft") {
        void import("@/modules/analysis-space-time-fft/public").then(({ cancelSpaceTimeFft }) =>
          cancelSpaceTimeFft(workspace, instance.instanceId),
        );
        return;
      }
      const activeAbort = abortByInstanceRef.current.get(instance.instanceId);
      if (activeAbort && !activeAbort.signal.aborted) {
        activeAbort.abort("Cancelled by user");
      }
      abortByInstanceRef.current.delete(instance.instanceId);
    },
    [workspace],
  );

  const resolvedExtensions = useMemo<AnalyzeInstanceInspectorExtensions>(
    () => ({
      renderTargetScopeSection:
        extensions?.renderTargetScopeSection ??
        (({ instance, workspace: ws }) => {
          void derivedVersion;
          const base = instance.sourceId ? state.sourceInspections[instance.sourceId] : undefined;
          const inspection = isSignalAnalysis(instance.moduleId)
            ? resolveSignalRecording(state.sources.find(s => s.id === instance.sourceId), base,
                instance.draftParams, instance.inputBindings).inspection : base;
          const axisOrder =
            inspection?.trajectoryInspect?.axis_order ??
            (inspection?.isFemNodalTrajectory ? "fem_nodal" : undefined);
          const resultDs = instance.resultDatasetId
            ? derivedRegistry.get(instance.resultDatasetId)
            : derivedRegistry.getLatestForProducer(instance.instanceId, "spectrum");
          const resultPayload = resultDs
            ? derivedRegistry.getPayload<TrajectoryPostprocessResultWithTarget>(
                resultDs.payloadLeaseId,
              )
            : undefined;
          return (
            <AnalysisTargetScopeSection
              analysisTelemetry={resultPayload?.compute_telemetry ?? null}
              axisOrder={axisOrder}
              gridShape={inspection?.trajectoryInspect?.grid_shape}
              catalog={inspection?.targetCatalog ?? null}
              operation={resolveOperationForInstance(instance)}
              resolvedTarget={resultPayload?.resolved_target ?? null}
              simulationProvenance={
                resultPayload?.simulation_provenance ??
                inspection?.simulationProvenance ??
                null
              }
              value={instance.targetScope}
              onChange={(nextScope) =>
                ws.updateInstanceDraft(instance.instanceId, { targetScope: nextScope })
              }
            />
          );
        }),
      renderAnalyticalModelsSection:
        extensions?.renderAnalyticalModelsSection ??
        (({ instance, definition, workspace: ws }) => (
          <AnalyticalModelsReferenceSection
            acceptedReferenceQuantities={definition?.acceptedReferenceQuantities ?? []}
            catalogManifests={usableManifests}
            evaluatedResultsByModelId={evaluatedResultsByModelId}
            projectModels={usableProjectModels}
            references={instance.analyticalRefs}
            onBrowseLibrary={() =>
              analyzeShellState.openAnalyticalLibraryDialog({
                intent: "attach-reference",
                initialSourceTab:
                  state.analyticalModels.length > 0 ? "builtin" : "builtin",
                hostInstanceId: instance.instanceId,
              })
            }
            onCopyModel={(model, quantityKind) =>
              ws.attachAnalyticalReference(
                instance.instanceId,
                createCopiedReferenceBinding(model, quantityKind),
              )
            }
            onCreateFromCatalog={(manifest, quantityKind) => {
              const defaultParams: Record<string, number> = {};
              for (const p of manifest.parameters ?? []) {
                defaultParams[p.id] = p.default_value_si;
              }
              const formulations = manifest.formulations ?? [];
              const created = ws.createAnalyticalModelInstance({
                modelId: manifest.model_id,
                modelVersion: manifest.model_version,
                contractVersion: manifest.contract_version ?? null,
                samplingSpec: {
                  quantity: quantityKind,
                  ...buildDefaultSamplingForQuantity(manifest, quantityKind),
                },
                formulationId:
                  formulations.find((f) => f.is_default)?.id ??
                  formulations[0]?.id ??
                  "default",
                enabledEffects: (manifest.extensions ?? [])
                  .filter((ext) => ext.default_enabled)
                  .map((ext) => ext.id),
                draftParams: defaultParams,
                label: manifest.title,
                select: false,
              });
              ws.attachAnalyticalReference(
                instance.instanceId,
                createLinkedReferenceBinding(created, quantityKind),
              );
            }}
            onLinkModel={(model, quantityKind) =>
              ws.attachAnalyticalReference(
                instance.instanceId,
                createLinkedReferenceBinding(model, quantityKind),
              )
            }
            onPinResult={(model, _quantityKind, result) => {
              if (!definition?.acceptedReferenceQuantities.includes(result.quantity)) return;
              ws.attachAnalyticalReference(
                instance.instanceId,
                createPinnedReferenceBinding(model, result.quantity, result),
              );
            }}
            onPresentationChange={(referenceId, patch) =>
              ws.updateReferencePresentation(instance.instanceId, referenceId, patch)
            }
            onRemoveReference={(referenceId) =>
              ws.detachAnalyticalReference(instance.instanceId, referenceId)
            }
          />
        )),
    }),
    [
      derivedRegistry,
      derivedVersion,
      evaluatedResultsByModelId,
      extensions,
      state.sources,
      state.analyticalModels.length,
      state.sourceInspections,
      usableManifests,
      usableProjectModels,
    ],
  );

  if (state.selection.kind === "solver-result" && activeSolverResult) {
    return (
      <AnalyzeSolverResultInspector
        activeProductId={activeSolverResult.productId}
        stage={activeSolverResult.stage}
        workspace={workspace}
      />
    );
  }

  if (state.selection.kind === "source" && activeSource) {
    return (
      <AnalyzeSourceInspector
        inspection={state.sourceInspections[activeSource.id] ?? null}
        revision={state.sourceRevisions[activeSource.id] ?? null}
        source={activeSource}
        workspace={workspace}
      />
    );
  }

  if (state.selection.kind === "analysis-reference" && activeReference) {
    return (
      <AnalyzeReferenceInspector
        instance={activeReference.instance}
        reference={activeReference.reference}
        workspace={workspace}
      />
    );
  }

  if (state.selection.kind === "analysis-instance" && activeInstance) {
    const spectrum = describeSpectrumView(activeInstance, state.instances);
    if (spectrum) return <AnalyzeSpectrumInspector instance={activeInstance} {...spectrum} />;
    return (
      <AnalyzeInstanceInspector
        extensions={resolvedExtensions}
        instance={activeInstance}
        state={state}
        workspace={workspace}
        onCancel={handleCancelInstance}
        onCompute={handleComputeInstance}
      />
    );
  }

  if (state.selection.kind === "analytical-model" && activeModel) {
    const matchedManifest =
      catalogManifests.find((m) => m.model_id === activeModel.modelId) ?? null;
    return (
      <AnalyzeAnalyticalModelInspector
        catalogManifests={catalogManifests}
        manifest={matchedManifest}
        model={activeModel}
        workspace={workspace}
        onEvaluate={handleEvaluateModel}
      />
    );
  }

  if (state.selection.kind === "folder" && activeFolder) {
    const childCount =
      state.instances.filter((i) => i.folderId === activeFolder.folderId).length +
      state.analyticalModels.filter((m) => m.folderId === activeFolder.folderId).length +
      state.folders.filter((f) => f.parentFolderId === activeFolder.folderId).length;
    return (
      <AnalyzeFolderInspector
        childCount={childCount}
        folder={activeFolder}
        workspace={workspace}
      />
    );
  }

  return <AnalyzeEmptyInspector />;
}

/**
 * Single unified Right Inspector dispatcher for Modular Analyze Studio (Spec 36 §2 & Spec 13 §1a).
 *
 * Every Analyze Tree selection kind (`source`, `analysis-instance`, `analytical-model`,
 * `folder`, `analysis-reference`, `none`) renders through the canonical 8-slot
 * `InspectorTemplate` with zero divergent headers or custom panel chrome, wiring
 * Stage 1D `AnalysisTargetScopeSection`, Stage 1E `AnalyticalModelsReferenceSection`,
 * and live Compute / Evaluate execution cleanly inside the shared template.
 */
export function AnalyzeStudioInspector({
  workspaceStore: explicitWorkspaceStore,
  derivedRegistry: explicitDerivedRegistry,
  extensions,
  catalogManifests,
  onComputeInstance,
  onEvaluateModel,
}: AnalyzeStudioInspectorProps = {}) {
  const kernel = useOptionalKernel();
  const workspace = useAnalyzeWorkspaceStore(
    explicitWorkspaceStore ?? kernel?.analyzeWorkspace,
  );
  const derivedRegistry = useDerivedDatasetRegistry(
    explicitDerivedRegistry ?? kernel?.derivedDatasets,
  );
  const api = (kernel?.api ?? null) as ControlRoomApiTargetLike | null;

  if (catalogManifests === undefined && kernel && hasWorkspaceAnalyticalModelsApi(kernel.api)) {
    return (
      <ConnectedAnalyzeStudioInspectorContent
        api={api}
        derivedRegistry={derivedRegistry}
        extensions={extensions}
        workspace={workspace}
        onComputeInstance={onComputeInstance}
        onEvaluateModel={onEvaluateModel}
      />
    );
  }

  return (
    <AnalyzeStudioInspectorBody
      api={api}
      catalogManifests={catalogManifests ?? []}
      derivedRegistry={derivedRegistry}
      extensions={extensions}
      workspace={workspace}
      onComputeInstance={onComputeInstance}
      onEvaluateModel={onEvaluateModel}
    />
  );
}
