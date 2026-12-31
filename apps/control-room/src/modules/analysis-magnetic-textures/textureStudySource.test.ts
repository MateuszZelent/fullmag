import { describe, expect, it } from "vitest";
import type { SavedRunAnalysisSource } from "@/kernel/analysis/analysisContextTypes";
import { resolveStudyTextureSource } from "./textureStudySource";

const source = {
  kind:"saved-run", id:"display-key", runId:"run-a", projectId:"project-a",
  stageResultId:"drive:case-a:attempt-a",
  studyStageResult: {
    project_id:"project-a", artifact_id:"artifact-a", artifact_sha256:"a".repeat(64),
    source:{run_id:"run-a", task_id:"task-a", step_id:"drive", case_id:"case-a",
      attempt_id:"attempt-a", ownership_epoch:7},
  },
} as unknown as SavedRunAnalysisSource;

describe("Study texture source", () => {
  it("uses the immutable artifact and full producing identity", () => {
    expect(resolveStudyTextureSource(source)).toEqual({kind:"study_result", identity:{
      project_id:"project-a", run_id:"run-a", task_id:"task-a", step_id:"drive",
      case_id:"case-a", attempt_id:"attempt-a", ownership_epoch:7,
      artifact_id:"artifact-a", artifact_sha256:"a".repeat(64),
    }});
  });
  it("rejects a foreign run or project and an unqualified display key", () => {
    expect(() => resolveStudyTextureSource({...source, runId:"run-b"})).toThrow(/another project or run/);
    expect(() => resolveStudyTextureSource({...source, projectId:"project-b"})).toThrow(/another project or run/);
    expect(() => resolveStudyTextureSource({...source, studyStageResult:undefined})).toThrow(/immutable artifact/);
  });
  it("keeps ordinary unselected run folders separate", () => {
    expect(resolveStudyTextureSource({...source, stageResultId:undefined, studyStageResult:undefined})).toBeNull();
  });
});
