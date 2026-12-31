"use client";

import { BookOpen } from "lucide-react";
import { useCallback, useContext, useMemo, useSyncExternalStore } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  useAnalyzeWorkspaceSelector,
  useAnalyzeWorkspaceStore,
  useDerivedDatasetRegistry,
} from "@/kernel/analysis";
import type {
  AnalyzeModulePlugin,
  AnalyzeModuleWorkspaceProps,
  AnalyzeRightToolPanelDescriptor,
} from "@/kernel/analysis/analysisContextTypes";
import type { CommandContribution } from "@/kernel/commands/commandTypes";
import {
  useAnalyticalModelExecution,
  useAnalyticalModelLibraryResource,
} from "@/kernel/resources/analyticalModelLibraryResources";
import {
  buildAnalyticalDerivedDatasetRecipe,
  toScientificModelProvenance,
  type AnalyticalStudyDraft,
  type EvaluateResultDto,
  type ProjectAnalyticalModelSnapshot,
} from "@/shared/domain/analysis/analyticalStudyModel";

import {
  ANALYTICAL_STUDY_ACCEPTS_SOURCES,
  ANALYTICAL_STUDY_MODULE_ID,
  ANALYTICAL_STUDY_MODULE_LABEL,
  ANALYTICAL_STUDY_MODULE_ORDER,
  ANALYTICAL_STUDY_SPATIAL_CAPABILITIES,
} from "./analyticalStudyMetadata";
import {
  AnalyticalStudyLeftPanel,
  AnalyticalStudyWorkspace,
} from "./analyticalStudyWorkspace";

function ConnectedAnalyticalStudyCenter({
  instanceId,
  modelInstanceId,
}: AnalyzeModuleWorkspaceProps) {
  const kernel = useContext(KernelContext);
  const library = useAnalyticalModelLibraryResource({ enabled: true });
  const execution = useAnalyticalModelExecution();
  const workspace = useAnalyzeWorkspaceStore(kernel?.analyzeWorkspace);
  const derivedRegistry = useDerivedDatasetRegistry(kernel?.derivedDatasets);
  const workspaceState = useAnalyzeWorkspaceSelector((s) => s, { store: workspace });

  const registrySignature = useSyncExternalStore(
    useCallback((cb) => derivedRegistry.subscribe(cb), [derivedRegistry]),
    useCallback(() => {
      const stats = derivedRegistry.cacheStats();
      const all = derivedRegistry.listAll();
      let sig = `${all.length}:${stats.entryCount}:${stats.usedBytes}`;
      for (let i = 0; i < all.length; i += 1) {
        const d = all[i]!;
        sig += `|${d.id}@${d.outputRevision ?? 1}:${d.cacheKey}`;
      }
      return sig;
    }, [derivedRegistry]),
    useCallback(() => "0:0:0", []),
  );

  const boundModel = useMemo(() => {
    if (modelInstanceId) {
      return (
        workspaceState.analyticalModels.find(
          (m) => m.modelInstanceId === modelInstanceId,
        ) ?? null
      );
    }
    if (workspaceState.selection.kind === "analytical-model") {
      const selModelId = workspaceState.selection.modelInstanceId;
      return (
        workspaceState.analyticalModels.find(
          (m) => m.modelInstanceId === selModelId,
        ) ?? null
      );
    }
    if (instanceId) {
      const inst = workspaceState.instances.find((i) => i.instanceId === instanceId);
      const linkedModelId =
        inst?.inputBindings.find((b) => b.kind === "analytical_model")?.modelInstanceId ??
        inst?.analyticalRefs.find((r) => r.bindingMode === "link")?.targetModelInstanceId;
      if (linkedModelId) {
        return (
          workspaceState.analyticalModels.find(
            (m) => m.modelInstanceId === linkedModelId,
          ) ?? null
        );
      }
    }
    return null;
  }, [
    instanceId,
    modelInstanceId,
    workspaceState.analyticalModels,
    workspaceState.instances,
    workspaceState.selection,
  ]);

  const boundResultDatasetId = boundModel?.resultDatasetId ?? null;
  const boundEvaluateResult = useMemo(() => {
    if (!boundResultDatasetId || registrySignature.length === 0) return null;
    return (
      derivedRegistry.getPayloadForDataset<EvaluateResultDto>(
        boundResultDatasetId,
      ) ?? null
    );
  }, [boundResultDatasetId, derivedRegistry, registrySignature]);

  const handleBoundDraftChange = useCallback(
    (nextDraft: AnalyticalStudyDraft) => {
      if (!boundModel) return;
      workspace.updateAnalyticalModelDraft(boundModel.modelInstanceId, {
        formulationId: nextDraft.formulationId,
        enabledEffects: nextDraft.enabledEffects,
        draftParams: nextDraft.parametersSi,
        samplingSpec: {
          ...(nextDraft.sampling as Readonly<Record<string, unknown>>),
          quantity: nextDraft.quantity,
        },
        fitParameterModes: nextDraft.fitParameterModes,
      });
    },
    [boundModel, workspace],
  );

  const handleBoundEvaluateBegin = useCallback(
    (attemptId: string) => {
      if (!boundModel) return;
      workspace.beginAnalyticalModelCompute(boundModel.modelInstanceId, {
        attemptId,
        operation: "evaluate",
      });
    },
    [boundModel, workspace],
  );

  const handleBoundEvaluateComplete = useCallback(
    (attemptId: string, result: EvaluateResultDto, draft: AnalyticalStudyDraft) => {
      if (!boundModel) return;
      const nextRev = boundModel.computeRevision + 1;
      const datasetId = `derived:model:${boundModel.modelInstanceId}:${result.quantity}:${result.provenance.input_sha256}`;
      derivedRegistry.register({
        id: datasetId,
        cacheKey: `${result.provenance.input_sha256}:${result.quantity}`,
        label: `${boundModel.label} · ${result.quantity}`,
        parentSourceId: boundModel.modelInstanceId,
        parentSourceKind: "standalone-file",
        producerInstanceId: boundModel.modelInstanceId,
        outputId: result.quantity,
        outputRevision: nextRev,
        datasetKind:
          result.quantity === "f_of_kx_ky"
            ? "dispersion_2d_ifc"
            : result.quantity === "f_of_k"
              ? "dispersion_1d"
              : "fmr_spectrum",
        compatibleModules: [
          "analysis.analytical-study",
          "analysis.comparison",
          "analysis.fft-spectrum",
          "analysis.dispersion",
          "analysis.resonance",
        ],
        recipe: buildAnalyticalDerivedDatasetRecipe(draft.modelId, result.quantity),
        payload: result,
      });
      workspace.markAnalyticalModelComputed(boundModel.modelInstanceId, {
        attemptId,
        resultDatasetId: datasetId,
        provenance: toScientificModelProvenance(result.provenance),
      });
    },
    [boundModel, derivedRegistry, workspace],
  );

  const handleBoundEvaluateFail = useCallback(
    (attemptId: string, error: string) => {
      if (!boundModel) return;
      workspace.markAnalyticalModelFailed(boundModel.modelInstanceId, {
        attemptId,
        error,
      });
    },
    [boundModel, workspace],
  );

  const handleSaveToProject = useCallback(
    (snapshot: ProjectAnalyticalModelSnapshot) => {
      if (boundModel) {
        workspace.updateAnalyticalModelDraft(boundModel.modelInstanceId, {
          formulationId: snapshot.draft.formulationId,
          enabledEffects: snapshot.draft.enabledEffects,
          draftParams: snapshot.draft.parametersSi,
          samplingSpec: {
            ...(snapshot.draft.sampling as Readonly<Record<string, unknown>>),
            quantity: snapshot.draft.quantity,
          },
        });
        return;
      }
      workspace.createAnalyticalModelInstance({
        modelId: snapshot.draft.modelId,
        modelVersion: snapshot.draft.modelVersion,
        label: snapshot.label,
        formulationId: snapshot.draft.formulationId,
        enabledEffects: snapshot.draft.enabledEffects,
        draftParams: snapshot.draft.parametersSi,
        samplingSpec: {
          ...(snapshot.draft.sampling as Readonly<Record<string, unknown>>),
          quantity: snapshot.draft.quantity,
        },
        presetId: snapshot.draft.presetId,
        select: false,
      });
    },
    [boundModel, workspace],
  );

  return (
    <AnalyticalStudyWorkspace
      boundEvaluateResult={boundEvaluateResult}
      boundModelInstance={boundModel}
      executionClient={execution}
      key={boundModel?.modelInstanceId ?? instanceId ?? "standalone"}
      manifests={library.data?.models ?? []}
      onBoundDraftChange={boundModel ? handleBoundDraftChange : undefined}
      onBoundEvaluateBegin={boundModel ? handleBoundEvaluateBegin : undefined}
      onBoundEvaluateComplete={boundModel ? handleBoundEvaluateComplete : undefined}
      onBoundEvaluateFail={boundModel ? handleBoundEvaluateFail : undefined}
      onSaveToProject={handleSaveToProject}
    />
  );
}

export const ANALYTICAL_STUDY_RIGHT_TOOL_PANELS: readonly AnalyzeRightToolPanelDescriptor[] = [];

export const ANALYTICAL_STUDY_COMMANDS: readonly CommandContribution[] = [
  {
    id: "analytical-study.evaluate",
    title: "Evaluate Analytical Model",
    shortTitle: "Evaluate",
    group: "analysis",
    category: "Analysis",
    scope: "workspace",
    isEnabled: () => true,
    run: async () => ({
      status: "completed",
      commandId: "analytical-study.evaluate",
      message: "Analytical Study evaluation ready.",
    }),
  },
];

export const analyticalStudyPlugin: AnalyzeModulePlugin = {
  id: ANALYTICAL_STUDY_MODULE_ID,
  label: ANALYTICAL_STUDY_MODULE_LABEL,
  icon: BookOpen,
  order: ANALYTICAL_STUDY_MODULE_ORDER,
  acceptsSources: ANALYTICAL_STUDY_ACCEPTS_SOURCES,
  acceptsDatasetKinds: [],
  supportsBatchFolder: false,
  LeftPanel: AnalyticalStudyLeftPanel,
  CenterWorkspace: ConnectedAnalyticalStudyCenter,
  RightToolPanels: ANALYTICAL_STUDY_RIGHT_TOOL_PANELS,
  spatialCapabilities: ANALYTICAL_STUDY_SPATIAL_CAPABILITIES,
  commands: ANALYTICAL_STUDY_COMMANDS,
};

export default analyticalStudyPlugin;
