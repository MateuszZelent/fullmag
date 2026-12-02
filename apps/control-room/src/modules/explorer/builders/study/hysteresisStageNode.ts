import type {
  ExplorerNode,
  ModelTreeStudyStageSnapshot,
} from "../../explorerTypes";
import type { ModelTreeResources } from "../explorerNodeContract";
import { buildStudyStageBaseNode } from "./studyStageCommon";

export function buildHysteresisStageNode(
  stage: ModelTreeStudyStageSnapshot,
  resources?: ModelTreeResources,
): ExplorerNode {
  const node = buildStudyStageBaseNode({
    badge: stage.artifactName ?? "field sweep",
    icon: "activity",
    kind: "study.stage.hysteresis",
    label: `Hysteresis ${stage.index + 1}`,
    resources,
    stage,
  });
  return {
    ...node,
    children: [],
  };
}
