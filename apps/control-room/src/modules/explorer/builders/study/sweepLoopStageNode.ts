import type {
  StudyPipelineSweepNodeSnapshot,
  StudyPipelineTreeNode,
} from "@/shared/domain/study/studyStageSource";
import {
  computeSweepAxisCaseCount,
  formatSweepLoopDefaultLabel,
  formatSweepPolicyBadge,
} from "@/shared/domain/study/sweepLoopModel";

import type {
  ExplorerNode,
  ModelTreeStudyStageSnapshot,
} from "../../explorerTypes";
import type { ModelTreeResources } from "../explorerNodeContract";
import { buildStudyStageBaseNode, STUDY_STAGES_NODE_ID } from "./studyStageCommon";

export type SweepChildStageBuilder = (
  child: Extract<StudyPipelineTreeNode, { nodeKind: "stage" }>,
  resources?: ModelTreeResources,
) => ExplorerNode;

function enabledNestedSweeps(
  nodes: readonly StudyPipelineTreeNode[],
): StudyPipelineSweepNodeSnapshot[] {
  const out: StudyPipelineSweepNodeSnapshot[] = [];
  for (const child of nodes) {
    if (child.nodeKind === "sweep" && child.sweep.nodeEnabled !== false) {
      out.push(child.sweep);
    } else if (child.nodeKind === "group" && child.nodeEnabled !== false) {
      out.push(...enabledNestedSweeps(child.children));
    }
  }
  return out;
}

/**
 * Computes total expanded case count for a sweep loop including enabled nested
 * sweep children (matching `SweepLoopNode::total_case_count()` in Rust).
 */
export function computeSweepNodeTotalCases(
  node: StudyPipelineSweepNodeSnapshot,
): number {
  const local = computeSweepAxisCaseCount(node.axes, node.combinator).count;
  const nested = enabledNestedSweeps(node.children);
  const multiplier =
    nested.length === 1 ? computeSweepNodeTotalCases(nested[0]!) : 1;
  return local * multiplier;
}

function applyLoopRailToSubtree(
  node: ExplorerNode,
  loopRailDepth: number,
  parentId?: string,
): ExplorerNode {
  return {
    ...node,
    ...(parentId !== undefined ? { parentId } : {}),
    loopRailDepth,
    ...(node.children?.length
      ? {
          children: node.children.map((child) =>
            applyLoopRailToSubtree(child, loopRailDepth),
          ),
        }
      : {}),
  };
}

export function buildSetFieldStageNode(
  stage: ModelTreeStudyStageSnapshot,
  resources?: ModelTreeResources,
): ExplorerNode {
  return buildStudyStageBaseNode({
    badge: stage.artifactName ?? "field",
    icon: "compass",
    kind: "study.stage.set_field",
    label: stage.pipelineLabel ?? `Set Field ${stage.index + 1}`,
    resources,
    stage,
  });
}

export function buildSweepLoopStageNode(
  node: StudyPipelineSweepNodeSnapshot,
  buildChild: SweepChildStageBuilder,
  resources?: ModelTreeResources,
  parentId: string = STUDY_STAGES_NODE_ID,
  loopRailDepth = 1,
  stageIndex = 0,
): ExplorerNode {
  const sweepNodeId = `model:study:stages:sweep:${node.id}`;
  const totalCases = computeSweepNodeTotalCases(node);
  const badge = formatSweepPolicyBadge(
    node.state_policy,
    totalCases,
    node.enabled,
  );
  const label = node.label.trim()
    ? node.label.trim()
    : formatSweepLoopDefaultLabel(node.axes, totalCases);

  const buildTreeChildren = (
    items: readonly StudyPipelineTreeNode[],
  ): ExplorerNode[] => {
    const out: ExplorerNode[] = [];
    let nestedCounter = 0;
    for (const item of items) {
      if (item.nodeKind === "sweep") {
        out.push(
          buildSweepLoopStageNode(
            item.sweep,
            buildChild,
            resources,
            sweepNodeId,
            loopRailDepth + 1,
            nestedCounter,
          ),
        );
        nestedCounter += 1;
      } else if (item.nodeKind === "stage") {
        const built = buildChild(item, resources);
        out.push(applyLoopRailToSubtree(built, loopRailDepth, sweepNodeId));
      } else if (item.nodeKind === "group") {
        out.push(...buildTreeChildren(item.children));
      }
    }
    return out;
  };

  return {
    id: sweepNodeId,
    kind: "study.stage.sweep_loop",
    label,
    parentId,
    badge,
    icon: "layers",
    stageId: node.id,
    stageIndex,
    status: node.enabled ? "ready" : "skipped",
    loopRailDepth,
    sweepLoopId: node.id,
    sweepPolicyBadge: badge,
    sweepCaseCount: totalCases,
    contextCommands: ["study.remove-selected-stage", "workspace.focus-selection"],
    contextCommandInputs: {
      "study.remove-selected-stage": { stageId: node.id },
    },
    children: buildTreeChildren(node.children),
  };
}
