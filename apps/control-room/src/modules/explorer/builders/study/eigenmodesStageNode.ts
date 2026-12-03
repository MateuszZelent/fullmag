import type { ExplorerNode, ModelTreeStudyStageSnapshot } from "../../explorerTypes";
import type { ModelTreeResources } from "../explorerNodeContract";
import { buildStudyStageBaseNode } from "./studyStageCommon";

/**
 * Builds the consolidated single-leaf Explorer node for `study.stage.eigenmodes`.
 * All setup, operator, wavevector, and solver sections live in the 3-tab
 * `EigenmodesStageSpec` inside `InspectorTemplate` (Volume V §3.5).
 */
export function buildEigenmodesStageNode(
  stage: ModelTreeStudyStageSnapshot,
  resources?: ModelTreeResources,
): ExplorerNode {
  return buildStudyStageBaseNode({
    badge: stage.artifactName ?? "modes",
    icon: "activity",
    kind: "study.stage.eigenmodes",
    label: `Eigenmodes ${stage.index + 1}`,
    resources,
    stage,
  });
}
