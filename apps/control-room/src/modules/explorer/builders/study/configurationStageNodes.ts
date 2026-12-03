import type { ExplorerNode, ModelTreeStudyStageSnapshot } from "../../explorerTypes";
import type { ModelTreeResources } from "../explorerNodeContract";
import { buildStudyStageBaseNode } from "./studyStageCommon";

export function buildTableAutosaveStageNode(
  stage: ModelTreeStudyStageSnapshot,
  resources?: ModelTreeResources,
): ExplorerNode {
  return buildStudyStageBaseNode({
    badge: "table clock",
    icon: "activity",
    kind: "study.stage.table_autosave",
    label: `Table Autosave ${stage.index + 1}`,
    resources,
    stage,
  });
}

export function buildAutosaveStageNode(
  stage: ModelTreeStudyStageSnapshot,
  resources?: ModelTreeResources,
): ExplorerNode {
  return buildStudyStageBaseNode({
    badge: "output state",
    icon: "database",
    kind: "study.stage.autosave",
    label: `Autosave ${stage.index + 1}`,
    resources,
    stage,
  });
}

export function buildFftResponseStageNode(
  stage: ModelTreeStudyStageSnapshot,
  resources?: ModelTreeResources,
): ExplorerNode {
  return buildStudyStageBaseNode({
    badge: "response FFT",
    icon: "activity",
    kind: "study.stage.fft_response",
    label: `FFT Response ${stage.index + 1}`,
    resources,
    stage,
  });
}
