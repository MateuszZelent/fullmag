import { OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID } from "@/kernel/analysis";

import type {
  ExplorerNode,
  ExplorerNodeStatus,
  ModelTreeStudyStageSnapshot,
} from "../../explorerTypes";
import type { ModelTreeResources } from "../explorerNodeContract";
import {
  buildOpenAnalyzeInputForLink,
  buildStageResultLink,
} from "../modelResultsShortcuts";

export const STUDY_STAGES_NODE_ID = "model:study:stages";

interface StudyStageNodeOptions {
  badge: string;
  icon: ExplorerNode["icon"];
  kind: ExplorerNode["kind"];
  label: string;
  resources?: ModelTreeResources;
  stage: ModelTreeStudyStageSnapshot;
}

export function buildStudyStageBaseNode({
  badge,
  icon,
  kind,
  label,
  resources,
  stage,
}: StudyStageNodeOptions): ExplorerNode {
  const nodeStageId = stage.stageId ?? `${stage.index}`;
  const nodeId = `model:study:stages:stage:${nodeStageId}`;
  const canExecuteStage = kind === "study.stage.run" || kind === "study.stage.relax";
  const target = { stageId: stage.authoredStageId ?? null };
  const stageResultLink = buildStageResultLink(stage, resources);
  const analyzeInput = stageResultLink
    ? buildOpenAnalyzeInputForLink(stageResultLink, {
        runId: resources?.currentRun?.run_id ?? null,
        sessionId: resources?.currentRun?.session_id ?? resources?.activeSessionId ?? null,
        sessionScopeKey: resources?.sessionScopeKey ?? null,
        apiBaseUrl: resources?.apiBaseUrl ?? null,
      })
    : null;
  return {
    id: nodeId,
    kind,
    label: stage.pipelineLabel ?? label,
    parentId: STUDY_STAGES_NODE_ID,
    badge: stage.pipelineEnabled === false ? `${badge} · disabled` : badge,
    icon,
    stageId: nodeStageId,
    stageIndex: stage.index,
    status: stage.status ?? "ready",
    ...(stageResultLink ? { stageResultLink } : {}),
    contextCommands: [
      ...(stageResultLink ? [OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID] : []),
      ...(canExecuteStage ? ["study.execute-stage"] : []),
      "study.remove-selected-stage",
      "study.skip",
      "workspace.focus-selection",
    ],
    ...(stageResultLink
      ? {
          contextCommandLabels: {
            [OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID]: `Open in Analyze → ${stageResultLink.moduleLabel}`,
          },
        }
      : {}),
    contextCommandInputs: {
      ...(analyzeInput ? { [OPEN_ANALYZE_FOR_SOURCE_COMMAND_ID]: analyzeInput } : {}),
      ...(canExecuteStage ? { "study.execute-stage": target } : {}),
      "study.remove-selected-stage": target,
      "study.skip": target,
    },
    children: buildStudyStageTransitionNodes(stage, nodeId, nodeStageId),
  };
}

export function formatStudyStageKind(kind: string): string {
  const parts: string[] = [];
  for (const part of kind.split("_")) {
    if (part) {
      parts.push(part[0]?.toUpperCase() + part.slice(1));
    }
  }
  return parts.join(" ");
}

export function finiteNumberFromScalar(
  value: string | number | null | undefined,
): number | null {
  if (value == null) return null;
  const parsed = typeof value === "number" ? value : Number(value);
  return Number.isFinite(parsed) ? parsed : null;
}

function buildStudyStageTransitionNodes(
  stage: ModelTreeStudyStageSnapshot,
  nodeId: string,
  nodeStageId: string,
): ExplorerNode[] {
  if (
    !stage.stateTransition &&
    !stage.stateTransitionKind &&
    !stage.stateTransitionReason
  ) {
    return [];
  }

  return [
    {
      id: `${nodeId}:state-transition`,
      kind: "study.stage.action",
      label: "State Transition",
      parentId: nodeId,
      badge:
        stage.stateTransition ??
        stage.stateTransitionKind ??
        stage.stateTransitionReason ??
        "transition",
      icon:
        stage.stateTransitionUiPresentation === "smooth_arrow"
          ? "activity"
          : "shield",
      stageId: nodeStageId,
      stageIndex: stage.index,
      status: studyStageTransitionStatus(stage),
      contextCommands: ["workspace.focus-selection"],
    },
  ];
}

function studyStageTransitionStatus(
  stage: ModelTreeStudyStageSnapshot,
): ExplorerNodeStatus {
  if (stage.stateTransitionUiPresentation === "error_boundary") {
    return "failed";
  }
  if (stage.stateTransitionUiPresentation === "boundary_bar") {
    return "warning";
  }
  return "ready";
}
