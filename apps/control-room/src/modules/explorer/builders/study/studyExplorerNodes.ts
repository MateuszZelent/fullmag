import {
  studyPipelineTreeHasSweeps,
  type StudyPipelineTreeNode,
} from "@/shared/domain/study/studyStageSource";
import type {
  ExplorerNode,
  ModelTreeSnapshot,
  ModelTreeStudyStageSnapshot,
} from "../../explorerTypes";
import type { ModelTreeResources } from "../explorerNodeContract";
import { buildActionStageNode } from "./actionStageNode";
import { buildAddFieldDriveStageNode } from "./addFieldDriveStageNode";
import { buildChangeDeviceStageNode } from "./changeDeviceStageNode";
import {
  buildAutosaveStageNode,
  buildFftResponseStageNode,
  buildTableAutosaveStageNode,
} from "./configurationStageNodes";
import { buildEigenmodesStageNode } from "./eigenmodesStageNode";
import { buildFrequencyResponseStageNode } from "./frequencyResponseStageNode";
import { buildHysteresisStageNode } from "./hysteresisStageNode";
import { buildRelaxStageNode } from "./relaxStageNode";
import { buildRunStageNode } from "./runStageNode";
import { buildSaveStateStageNode } from "./saveStateStageNode";
import {
  buildSetFieldStageNode,
  buildSweepLoopStageNode,
} from "./sweepLoopStageNode";
import { buildStudyStageBaseNode, STUDY_STAGES_NODE_ID } from "./studyStageCommon";

const STUDY_ADD_STAGE_COMMANDS = [
  "study.add-relax-stage",
  "study.add-field-drive-stage",
  "study.add-table-autosave-stage",
  "study.add-autosave-stage",
  "study.add-fft-response-stage",
  "study.add-run-stage",
  "study.add-hysteresis-stage",
  "study.add-eigenmodes-stage",
  "study.add-frequency-response-stage",
  "study.add-save-state-stage",
  "study.add-sweep-loop-stage",
];

const STUDY_EXECUTION_COMMANDS = [
  "study.run",
  "study.build-and-run",
  "study.cancel-build-and-run",
  "study.pause",
  "study.resume",
  "study.stop",
  "study.skip",
  "study.compute-observables",
  "study.materialize-fields",
  "study.compute-fields",
  "study.compute-energies",
];

const STUDY_RECOVERY_COMMANDS = [
  "study.save-checkpoint",
  "study.restore-checkpoint",
  "study.import-state",
  "study.export-state",
  "study.discard-paused-state",
];

export function buildStudyNodes(
  study: ModelTreeSnapshot["study"],
  resources?: ModelTreeResources,
): ExplorerNode {
  const stages = study?.stages ?? [];
  return {
    id: "model:study",
    kind: "study.root",
    label: "Study",
    parentId: "model:session",
    badge: `${stages.length} ${stages.length === 1 ? "stage" : "stages"}`,
    icon: "play",
    status: "ready",
    contextCommands: [
      ...STUDY_EXECUTION_COMMANDS,
      "explorer.expand-all",
      "explorer.collapse-all",
      "workspace.focus-selection",
    ],
    children: [
      buildStudyStagesNode(stages, study?.pipelineTree, resources),
      buildStudyExecutionNode(),
      buildStudyRecoveryNode(),
    ],
  };
}

function buildStudyStagesNode(
  stages: readonly ModelTreeStudyStageSnapshot[],
  pipelineTree: readonly StudyPipelineTreeNode[] | undefined,
  resources?: ModelTreeResources,
): ExplorerNode {
  const hasSweeps = studyPipelineTreeHasSweeps(pipelineTree);
  const children = hasSweeps && pipelineTree
    ? buildStudyPipelineTreeChildren(pipelineTree, stages, resources)
    : stages.map((stage) => buildStudyStageNode(stage, resources));
  return {
    id: STUDY_STAGES_NODE_ID,
    kind: "study.stages",
    label: "Stages",
    parentId: "model:study",
    badge: `${stages.length}`,
    icon: "layers",
    status: stages.length > 0 || children.length > 0 ? "ready" : "stale",
    contextCommands: STUDY_ADD_STAGE_COMMANDS,
    children,
  };
}

function buildStudyPipelineTreeChildren(
  treeNodes: readonly StudyPipelineTreeNode[],
  stages: readonly ModelTreeStudyStageSnapshot[],
  resources?: ModelTreeResources,
): ExplorerNode[] {
  const buildChildStage = (
    child: Extract<StudyPipelineTreeNode, { nodeKind: "stage" }>,
    childResources?: ModelTreeResources,
  ): ExplorerNode => {
    const stageSnapshot = stages[child.entryIndex];
    if (stageSnapshot) {
      return buildStudyStageNode(stageSnapshot, childResources);
    }
    return buildStudyStageNode(
      {
        index: child.entryIndex,
        kind: child.entry.stageKind ?? "unsupported",
        stageId: child.entry.queueId,
        authoredStageId: child.entry.queueId,
        pipelineNodeId: child.entry.queueId ?? undefined,
        pipelineEnabled: child.entry.enabled,
        pipelineLabel: child.entry.label,
      },
      childResources,
    );
  };

  const out: ExplorerNode[] = [];
  let sweepIndex = 0;
  for (const item of treeNodes) {
    if (item.nodeKind === "sweep") {
      out.push(
        buildSweepLoopStageNode(
          item.sweep,
          buildChildStage,
          resources,
          STUDY_STAGES_NODE_ID,
          1,
          sweepIndex,
        ),
      );
      sweepIndex += 1;
    } else if (item.nodeKind === "stage") {
      out.push(buildChildStage(item, resources));
    } else if (item.nodeKind === "group") {
      out.push(...buildStudyPipelineTreeChildren(item.children, stages, resources));
    }
  }
  return out;
}

function buildStudyExecutionNode(): ExplorerNode {
  return {
    id: "model:study:execution",
    kind: "study.execution",
    label: "Execution",
    parentId: "model:study",
    badge: "runtime",
    icon: "play",
    status: "ready",
    contextCommands: STUDY_EXECUTION_COMMANDS,
  };
}

function buildStudyRecoveryNode(): ExplorerNode {
  return {
    id: "model:study:recovery",
    kind: "study.recovery",
    label: "Recovery",
    parentId: "model:study",
    badge: "state",
    icon: "database",
    status: "ready",
    contextCommands: STUDY_RECOVERY_COMMANDS,
  };
}

function buildStudyStageNode(
  stage: ModelTreeStudyStageSnapshot,
  resources?: ModelTreeResources,
): ExplorerNode {
  const normalized = stage.kind.toLowerCase();
  if (normalized === "relax") return buildRelaxStageNode(stage, resources);
  if (normalized === "add_field_drive") return buildAddFieldDriveStageNode(stage);
  if (normalized === "antenna_field_solve") {
    return buildStudyStageBaseNode({
      badge: "field solve",
      icon: "wave",
      kind: "study.stage.antenna_field_solve",
      label: `Antenna Field Solve ${stage.index + 1}`,
      resources,
      stage,
    });
  }
  if (normalized === "table_autosave") return buildTableAutosaveStageNode(stage, resources);
  if (normalized === "autosave") return buildAutosaveStageNode(stage, resources);
  if (normalized === "fft_response") return buildFftResponseStageNode(stage, resources);
  if (normalized === "run") return buildRunStageNode(stage, resources);
  if (normalized === "change_device") return buildChangeDeviceStageNode(stage);
  if (normalized === "hysteresis") return buildHysteresisStageNode(stage, resources);
  if (normalized === "eigenmodes") return buildEigenmodesStageNode(stage, resources);
  if (normalized === "frequency_response") {
    return buildFrequencyResponseStageNode(stage, resources);
  }
  if (normalized === "save_state") return buildSaveStateStageNode(stage);
  if (normalized === "set_field") return buildSetFieldStageNode(stage, resources);
  return buildActionStageNode(stage);
}
