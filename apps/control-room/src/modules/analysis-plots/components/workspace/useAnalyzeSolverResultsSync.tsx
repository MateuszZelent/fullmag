"use client";

import { useEffect, useMemo, useRef } from "react";

import {
  buildActiveStudySourceId,
  openAnalyzeSource,
  projectSolverResults,
  useAnalysisContextStore,
  useAnalyzeWorkspaceSelector,
  type ActiveStudyAnalysisSource,
  type AnalyzeWorkspaceStore,
} from "@/kernel/analysis";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { useWorkspaceSessionMode } from "@/kernel/layout/WorkspaceContentScope";
import { resolveSceneResourceRevision, useSceneResource } from "@/kernel/resources/geometryLifecycleResources";
import { useResultContextRunResource, useStageExecutionResource } from "@/kernel/resources/studyRuntimeResources";
import { useStudyStageResultsResource } from "@/kernel/resources/studyStageResultsResource";
import { useSessionStatusSelector } from "@/kernel/resources/useSessionStatus";
import type { KernelApi } from "@/kernel/types";
import { readStudyStageSource } from "@/shared/domain/study/studyStageSource";

export interface AnalyzeSolverResultsSyncProps {
  readonly workspace: AnalyzeWorkspaceStore;
  readonly kernel?: KernelApi | null;
}

function hasLiveStudyResourcesApi(kernel: KernelApi | null | undefined): boolean {
  if (!kernel || typeof kernel !== "object") return false;
  const api = (kernel as { api?: unknown }).api as
    | {
        model?: { scene?: unknown };
        simulation?: { stages?: { execution?: unknown; results?: unknown } };
      }
    | undefined;
  return (
    typeof api?.model?.scene === "function" &&
    typeof api?.simulation?.stages?.execution === "function" &&
    typeof api?.simulation?.stages?.results === "function" &&
    Boolean((kernel as { resources?: unknown }).resources)
  );
}

function LiveStudySolverResultsBridge({
  workspace,
  kernel,
}: {
  readonly workspace: AnalyzeWorkspaceStore;
  readonly kernel: KernelApi;
}) {
  const contextStore = useAnalysisContextStore(kernel.analysisContext);
  const sources = useAnalyzeWorkspaceSelector((s) => s.sources, { store: workspace });
  const sourceInspections = useAnalyzeWorkspaceSelector((s) => s.sourceInspections, {
    store: workspace,
  });
  const lastInspection = useRef<string | null>(null);
  const apiBaseUrl = kernel.api.getBaseUrl?.() ?? null;
  const sessionScopeKey = kernel.api.getSessionScopeKey?.() ?? null;

  const sessionMeta = useSessionStatusSelector(
    ({ data }) => ({
      sessionId: data?.session?.session_id ?? null,
      runId: data?.run?.run_id ?? null,
      solverLifecycle: data?.lifecycle?.solver ?? null,
      sessionName: data?.session?.name ?? null,
      domainKind: data?.domain?.discretization ?? null,
    }),
    {
      enabled: true,
      isEqual: (a, b) =>
        a.sessionId === b.sessionId &&
        a.runId === b.runId &&
        a.solverLifecycle === b.solverLifecycle &&
        a.sessionName === b.sessionName &&
        a.domainKind === b.domainKind,
    },
  );

  const sceneResource = useSceneResource({ enabled: true });
  const stageExecution = useStageExecutionResource({ enabled: true });
  const revision = resolveSceneResourceRevision(sceneResource.data);
  const sceneRevision = typeof revision === "number" ? revision : null;
  const stageResults = useStudyStageResultsResource({
    limit: 100,
    sceneRevision,
    enabled: sceneRevision !== null,
  });
  // A reopened session may have accepted results and no current solver process.
  const acceptedRunId = useMemo(() => {
    const accepted = stageResults.data?.results.filter((result) =>
      result.authored_relation === "matching_authored_input",
    );
    return accepted?.sort((a, b) => Date.parse(b.accepted_at) - Date.parse(a.accepted_at))[0]?.source.run_id;
  }, [stageResults.data]);
  const runId = sessionMeta.runId ?? acceptedRunId ?? null;
  const run = useResultContextRunResource(runId, { enabled: !!runId });
  const artifactDirectory = run.data && run.data.run_id === runId && run.data.session_id === sessionMeta.sessionId
    ? run.data.artifact_dir.trim() || undefined
    : undefined;
  const activeStudySourceId = sessionMeta.sessionId
    ? buildActiveStudySourceId({
        runId: runId ?? "pending-study",
        sessionId: sessionMeta.sessionId,
        apiBaseUrl,
        sessionScopeKey,
      })
    : null;

  const parsedStageCount = useMemo(() => {
    const study = sceneResource.data?.study;
    if (!study) return 0;
    const parsed = readStudyStageSource(study);
    return parsed.kind === "invalid" ? 0 : parsed.entries.length;
  }, [sceneResource.data?.study]);

  // The pending descriptor is replaced when the first real run is published.
  useEffect(() => {
    if (!activeStudySourceId || !sessionMeta.sessionId || (!parsedStageCount && !runId)) return;
    if (workspace.get().sources !== sources || workspace.get().documentOwnerKey?.startsWith("analyze-tab:")) return;
    if (kernel.api.getActiveSessionId?.() && kernel.api.getActiveSessionId() !== sessionMeta.sessionId) return;
    const discretization = sessionMeta.domainKind;
    const activeSource: ActiveStudyAnalysisSource = {
      kind: "active-study",
      id: activeStudySourceId,
      sessionId: sessionMeta.sessionId,
      runId: runId ?? "pending-study",
      artifactDirectory,
      label: sessionMeta.sessionName ? `Active Study · ${sessionMeta.sessionName}` : "Active Study",
      ...(discretization === "fem" || discretization === "fdm" ? { discretization } : {}),
      status: sessionMeta.solverLifecycle === "running" ? "running" : "completed",
    };
    const previous = sources.find((source) => source.id === activeStudySourceId);
    if (previous?.kind !== "active-study" || previous.label !== activeSource.label ||
        previous.status !== activeSource.status || previous.discretization !== activeSource.discretization ||
        previous.artifactDirectory !== artifactDirectory) {
      workspace.registerSource(activeSource, { select: false, replacePending: true });
    }
    if (!runId) return;
    const key = JSON.stringify([workspace.getResetGeneration(), activeStudySourceId,
      activeSource.status, artifactDirectory, stageResults.data?.revision]);
    if (lastInspection.current === key) return;
    lastInspection.current = key;
    void openAnalyzeSource(
      { source: activeSource, inspectionOnly: true },
      { api: kernel.api, analysisContext: contextStore, analyzeWorkspace: workspace,
        derivedRegistry: kernel.derivedDatasets },
    );
  }, [activeStudySourceId, artifactDirectory, contextStore, kernel, parsedStageCount, runId,
    sessionMeta, sources, stageResults.data?.revision, workspace]);

  const projected = useMemo(
    () =>
      projectSolverResults({
        study: sceneResource.data?.study ?? null,
        stageExecution: stageExecution.data ?? null,
        studyStageResults: stageResults.data ?? null,
        activeStudySourceId,
        sources,
        sourceInspections,
      }),
    [
      activeStudySourceId,
      sceneResource.data?.study,
      sourceInspections,
      sources,
      stageExecution.data,
      stageResults.data,
    ],
  );

  useEffect(() => {
    const currentSession = kernel.api.getActiveSessionId?.();
    if (currentSession && currentSession !== sessionMeta.sessionId) return;
    if (workspace.get().sources === sources && workspace.get().sourceInspections === sourceInspections) {
      workspace.setSolverResults(projected);
    }
  }, [kernel, projected, sessionMeta.sessionId, sourceInspections, sources, workspace]);

  return null;
}

function ArchiveOnlySolverResultsBridge({
  workspace,
  kernel,
}: AnalyzeSolverResultsSyncProps) {
  const sources = useAnalyzeWorkspaceSelector((s) => s.sources, { store: workspace });
  const sourceInspections = useAnalyzeWorkspaceSelector((s) => s.sourceInspections, {
    store: workspace,
  });

  // Inspections are deliberately absent from serialized tabs. Rebuild the tree
  // on reopen without forcing users through the catalog or reading a sidecar.
  useEffect(() => {
    if (!kernel?.api || workspace.get().sources !== sources) return;
    for (const source of sources) {
      if (source.kind === "active-study" || (source.kind === "saved-run" && source.studyStageResult)) continue;
      if (workspace.get().sourceInspections[source.id]) continue;
      void openAnalyzeSource(
        { source, inspectionOnly: true },
        { api: kernel.api, analysisContext: kernel.analysisContext, analyzeWorkspace: workspace,
          derivedRegistry: kernel.derivedDatasets },
      );
    }
  }, [kernel, sources, workspace]);

  const projected = useMemo(
    () =>
      projectSolverResults({
        sources,
        sourceInspections,
      }),
    [sourceInspections, sources],
  );

  useEffect(() => {
    if (workspace.get().sources === sources && workspace.get().sourceInspections === sourceInspections) {
      workspace.setSolverResults(projected);
    }
  }, [projected, sourceInspections, sources, workspace]);

  return null;
}

/**
 * Headless reactive bridge synchronizing `Solver Results` from active Study stages
 * (`readStudyStageSource` + `useStageExecutionResource` + `useStudyStageResultsResource`)
 * and inspected sessionless archives. Strictly read-only: ZERO Compute / Solve calls.
 */
export function AnalyzeSolverResultsSync({
  workspace,
  kernel: explicitKernel,
}: AnalyzeSolverResultsSyncProps) {
  const contextKernel = useOptionalKernel();
  const kernel = explicitKernel ?? contextKernel;
  const sessionMode = useWorkspaceSessionMode();

  const owner = useAnalyzeWorkspaceSelector((s) => s.documentOwnerKey, { store: workspace });
  if (sessionMode === "live-session" && !owner?.startsWith("analyze-tab:")) {
    if (!kernel || !hasLiveStudyResourcesApi(kernel)) return null;
    return <LiveStudySolverResultsBridge kernel={kernel} workspace={workspace} />;
  }

  return <ArchiveOnlySolverResultsBridge workspace={workspace} kernel={kernel} />;
}
