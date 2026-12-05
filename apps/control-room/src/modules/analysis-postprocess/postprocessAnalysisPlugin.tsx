"use client";

import { SlidersHorizontal } from "lucide-react";
import { useContext, useEffect, type JSX } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  analysisContextStore,
  useAnalysisContextSelector,
  type AnalyzeModulePlugin,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import type { CommandContribution } from "@/kernel/commands/commandTypes";

import { FolderBatchRunnerPanel } from "./components/FolderBatchRunnerPanel";
import { PipelineBuilderCard } from "./components/PipelineBuilderCard";
import { PostprocessLeftPanel } from "./components/PostprocessLeftPanel";
import { POSTPROCESS_RIGHT_TOOL_PANELS } from "./components/PostprocessRightToolPanels";
import { TrajectoryInspectorStrip } from "./components/TrajectoryInspectorStrip";
import {
  POSTPROCESS_ACCEPTS_DATASET_KINDS,
  POSTPROCESS_ACCEPTS_SOURCES,
  POSTPROCESS_MODULE_ID,
  POSTPROCESS_MODULE_LABEL,
  POSTPROCESS_MODULE_ORDER,
  POSTPROCESS_SPATIAL_CAPABILITIES,
} from "./postprocessMetadata";
import {
  postprocessWorkspaceController,
  type PostprocessWorkspaceController,
} from "./postprocessWorkspaceStore";

export interface PostprocessCenterWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly controller?: PostprocessWorkspaceController;
}

export function PostprocessCenterWorkspace({
  controller = postprocessWorkspaceController,
}: PostprocessCenterWorkspaceProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const focusRoiBox = useAnalysisContextSelector((s) => s.focus?.roiBox ?? null);

  useEffect(() => {
    controller.syncFromAnalysisContext();
  }, [activeSource, controller, focusRoiBox]);

  useEffect(() => {
    const boundApi = kernel?.api ?? null;
    controller.setRuntimeApi(boundApi);
    const abortController = new AbortController();
    if (activeSource?.kind === "standalone-file") {
      void controller.inspectTrajectoryPath(
        activeSource.path,
        activeSource.arrayName,
        abortController.signal,
      );
      void controller.loadSavedRecipes(activeSource, abortController.signal);
    } else if (activeSource?.kind === "folder-batch") {
      const firstMember = activeSource.memberPaths[0];
      if (firstMember) {
        void controller.inspectTrajectoryPath(
          firstMember,
          undefined,
          abortController.signal,
        );
      }
      void controller.loadSavedRecipes(activeSource, abortController.signal);
    } else {
      void controller.refreshTrajectoryList(abortController.signal);
      if (activeSource) {
        void controller.loadSavedRecipes(activeSource, abortController.signal);
      }
    }
    return () => {
      abortController.abort();
      if (boundApi !== null) {
        controller.clearRuntimeApiIf(boundApi);
      }
    };
  }, [activeSource, controller, kernel?.api]);

  const isFolderBatch = activeSource?.kind === "folder-batch";

  return (
    <div
      className="flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto overflow-x-clip bg-fm-app p-fm-3 [overscroll-behavior:contain] [scrollbar-gutter:stable]"
      data-slot="postprocess-center-workspace"
    >
      <TrajectoryInspectorStrip controller={controller} />
      {isFolderBatch ? (
        <>
          <FolderBatchRunnerPanel controller={controller} />
          <PipelineBuilderCard controller={controller} />
        </>
      ) : (
        <>
          <PipelineBuilderCard controller={controller} />
          <FolderBatchRunnerPanel controller={controller} />
        </>
      )}
    </div>
  );
}

export const POSTPROCESS_COMMANDS: readonly CommandContribution[] = [
  {
    id: "postprocess.run-pipeline",
    title: "Run Trajectory Postprocessing Pipeline",
    shortTitle: "Run Pipeline",
    group: "analysis",
    category: "Analysis",
    scope: "workspace",
    isEnabled: () => postprocessWorkspaceController.get().spec.path.trim().length > 0,
    disabledReason: () =>
      postprocessWorkspaceController.get().spec.path.trim().length > 0
        ? null
        : "Select a .zarr or .h5 trajectory first.",
    run: async (context) => {
      if (context.api) {
        postprocessWorkspaceController.setRuntimeApi(context.api);
      }
      const outcome = await postprocessWorkspaceController.runSinglePipeline();
      return outcome
        ? {
            status: "completed",
            commandId: "postprocess.run-pipeline",
            message: `Published ${outcome.derivedDataset.label}.`,
          }
        : {
            status: "failed",
            commandId: "postprocess.run-pipeline",
            message:
              postprocessWorkspaceController.get().runSingleError ??
              "Trajectory pipeline execution failed.",
          };
    },
  },
  {
    id: "postprocess.run-folder-batch",
    title: "Run Folder Batch Postprocessing Recipe",
    shortTitle: "Run Batch",
    group: "analysis",
    category: "Analysis",
    scope: "workspace",
    isEnabled: () => analysisContextStore.get().activeSource?.kind === "folder-batch",
    disabledReason: () =>
      analysisContextStore.get().activeSource?.kind === "folder-batch"
        ? null
        : "Open or scan a trajectory folder batch first.",
    run: async (context) => {
      if (context.api) {
        postprocessWorkspaceController.setRuntimeApi(context.api);
      }
      const outcome = await postprocessWorkspaceController.runBatchRecipe();
      return outcome
        ? {
            status: outcome.cancelled ? "cancelled" : "completed",
            commandId: "postprocess.run-folder-batch",
            message: `Completed ${outcome.completedRows.length}/${outcome.total} folder batch members.`,
          }
        : {
            status: "failed",
            commandId: "postprocess.run-folder-batch",
            message:
              postprocessWorkspaceController.get().batchError ??
              "Folder batch execution failed.",
          };
    },
  },
  {
    id: "postprocess.copy-python",
    title: "Copy Postprocessing Python (zarr/h5py) Script",
    shortTitle: "Copy Python",
    group: "analysis",
    category: "Analysis",
    scope: "workspace",
    isEnabled: () => true,
    run: async () => {
      const isBatch = analysisContextStore.get().activeSource?.kind === "folder-batch";
      const script = isBatch
        ? postprocessWorkspaceController.getFolderBatchPythonScript()
        : postprocessWorkspaceController.getSinglePythonScript();
      try {
        if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
          await navigator.clipboard.writeText(script);
        }
      } catch {
        // Non-browser execution
      }
      postprocessWorkspaceController.setCopyStatusMessage(
        "Copied Python (zarr/h5py) script.",
      );
      return {
        status: "completed",
        commandId: "postprocess.copy-python",
        message: "Copied Python script.",
      };
    },
  },
  {
    id: "postprocess.open-dispersion",
    title: "Open Derived Result in Dispersion",
    shortTitle: "To Dispersion",
    group: "analysis",
    category: "Analysis",
    scope: "workspace",
    isEnabled: () =>
      postprocessWorkspaceController.get().lastSingleDerivedDatasetId !== null ||
      postprocessWorkspaceController.get().lastBatchResult !== null,
    disabledReason: () =>
      postprocessWorkspaceController.get().lastSingleDerivedDatasetId !== null ||
      postprocessWorkspaceController.get().lastBatchResult !== null
        ? null
        : "Run a dispersion or folder batch pipeline first.",
    run: async (context) => {
      const outcome = await postprocessWorkspaceController.openInTargetModule(
        "analysis.dispersion",
        {
          openAnalyzeDeps:
            context.api || context.layout
              ? {
                  ...(context.api ? { api: context.api } : {}),
                  ...(context.layout ? { layout: context.layout } : {}),
                }
              : undefined,
        },
      );
      return outcome
        ? {
            status: "completed",
            commandId: "postprocess.open-dispersion",
            message: "Opened derived dataset in Dispersion.",
          }
        : {
            status: "failed",
            commandId: "postprocess.open-dispersion",
            message: "No active source available to open in Dispersion.",
          };
    },
  },
  {
    id: "postprocess.open-fmr",
    title: "Open Derived Result in FMR & Resonance",
    shortTitle: "To FMR",
    group: "analysis",
    category: "Analysis",
    scope: "workspace",
    isEnabled: () =>
      postprocessWorkspaceController.get().lastSingleDerivedDatasetId !== null ||
      postprocessWorkspaceController.get().lastBatchResult !== null,
    disabledReason: () =>
      postprocessWorkspaceController.get().lastSingleDerivedDatasetId !== null ||
      postprocessWorkspaceController.get().lastBatchResult !== null
        ? null
        : "Run a temporal FFT or folder batch pipeline first.",
    run: async (context) => {
      const outcome = await postprocessWorkspaceController.openInTargetModule(
        "analysis.resonance",
        {
          openAnalyzeDeps:
            context.api || context.layout
              ? {
                  ...(context.api ? { api: context.api } : {}),
                  ...(context.layout ? { layout: context.layout } : {}),
                }
              : undefined,
        },
      );
      return outcome
        ? {
            status: "completed",
            commandId: "postprocess.open-fmr",
            message: "Opened derived dataset in FMR & Resonance.",
          }
        : {
            status: "failed",
            commandId: "postprocess.open-fmr",
            message: "No active source available to open in FMR.",
          };
    },
  },
];

export const postprocessAnalysisPlugin: AnalyzeModulePlugin = {
  id: POSTPROCESS_MODULE_ID,
  label: POSTPROCESS_MODULE_LABEL,
  icon: SlidersHorizontal,
  order: POSTPROCESS_MODULE_ORDER,
  acceptsSources: POSTPROCESS_ACCEPTS_SOURCES,
  acceptsDatasetKinds: POSTPROCESS_ACCEPTS_DATASET_KINDS,
  supportsBatchFolder: true,
  LeftPanel: PostprocessLeftPanel,
  CenterWorkspace: PostprocessCenterWorkspace,
  RightToolPanels: POSTPROCESS_RIGHT_TOOL_PANELS,
  spatialCapabilities: POSTPROCESS_SPATIAL_CAPABILITIES,
  commands: POSTPROCESS_COMMANDS,
};

export default postprocessAnalysisPlugin;
