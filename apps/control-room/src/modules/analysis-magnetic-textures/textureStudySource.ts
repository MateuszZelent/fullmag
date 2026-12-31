import type { SavedRunAnalysisSource } from "@/kernel/analysis/analysisContextTypes";
import type { TextureJobSourceSpecV2 } from "@/kernel/api/apiTypes";

/** Bind a catalog entry to the immutable Study artifact, not its display key. */
export function resolveStudyTextureSource(source: SavedRunAnalysisSource): TextureJobSourceSpecV2 | null {
  const result = source.studyStageResult;
  if (!result) {
    if (source.stageResultId) throw new Error("The selected Study result has no immutable artifact identity. Reopen it from the result catalog.");
    return null;
  }
  const owner = result.source;
  if (owner.run_id !== source.runId || (source.projectId && source.projectId !== result.project_id)) {
    throw new Error("The selected Study result belongs to another project or run.");
  }
  return {kind:"study_result", identity:{
    project_id:result.project_id, run_id:owner.run_id, task_id:owner.task_id,
    step_id:owner.step_id, case_id:owner.case_id, attempt_id:owner.attempt_id,
    ownership_epoch:owner.ownership_epoch, artifact_id:result.artifact_id,
    artifact_sha256:result.artifact_sha256,
  }};
}
