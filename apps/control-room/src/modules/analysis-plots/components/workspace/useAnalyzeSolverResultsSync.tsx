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
import { useSceneResource } from "@/kernel/resources/geometryLifecycleResources";
import { useStageExecutionResource } from "@/kernel/resources/studyRuntimeResources";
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
  apiBaseUrl,
}: {
  readonly workspace: AnalyzeWorkspaceStore;
  readonly kernel: KernelApi;
  readonly apiBaseUrl: string | null;
}) {
  const contextStore = useAnalysisContextStore(kernel.analysisContext);
  const sources = useAnalyzeWorkspaceSelector((s) => s.sources, { store: workspace });
  const sourceInspections = useAnalyzeWorkspaceSelector((s) => s.sourceInspections, {
    store: workspace,
  });
  const inspectedRunSourceIdsRef = useRef<Set<string>>(new Set());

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
  const stageResults = useStudyStageResultsResource({
    limit: 25,
    sceneRevision: sceneResource.data?.scene_revision ?? null,
    enabled: sceneResource.data?.scene_revision != null,
  });

  const activeStudySourceId = useMemo(() => {
    if (!sessionMeta.sessionId) return null;
    const runId = sessionMeta.runId ?? "pending-study";
    return buildActiveStudySourceId({
      runId,
      sessionId: sessionMeta.sessionId,
      apiBaseUrl,
    });
  }, [apiBaseUrl, sessionMeta.runId, sessionMeta.sessionId]);

  const parsedStageCount = useMemo(() => {
    const study = sceneResource.data?.study;
    if (!study) return 0;
    const parsed = readStudyStageSource(study);
    return parsed.kind === "invalid" ? 0 : parsed.entries.length;
  }, [sceneResource.data?.study]);

  // Register the live Active Study source idempotently (select: false — never hijacks entry screen).
  useEffect(() => {
    if (!activeStudySourceId || !sessionMeta.sessionId) return;
    if (parsedStageCount === 0 && !sessionMeta.runId) return;
    const alreadyRegistered = workspace
      .get()
      .sources.some((src) => src.id === activeStudySourceId);
    if (alreadyRegistered) return;
    const discretization =
      sessionMeta.domainKind === "fem" || sessionMeta.domainKind === "fdm"
        ? sessionMeta.domainKind
        : undefined;
    const activeSource: ActiveStudyAnalysisSource = {
      kind: "active-study",
      id: activeStudySourceId,
      sessionId: sessionMeta.sessionId,
      runId: sessionMeta.runId ?? "pending-study",
      label: sessionMeta.sessionName
        ? `Active Study · ${sessionMeta.sessionName}`
        : "Active Study",
      ...(discretization ? { discretization } : {}),
      ...(apiBaseUrl ? { apiBaseUrl } : {}),
      status:
        sessionMeta.solverLifecycle === "running"
          ? "running"
          : "completed",
    };
    workspace.registerSource(activeSource, {
      revision:
        sceneResource.data?.scene_revision != null
          ? `scene:${sceneResource.data.scene_revision}`
          : null,
      select: false,
    });

    // When a real run_id exists, run read-only metadata inspection (0 Compute calls)
    // so Active Study automatically discovers its published datasets & results.zarr path.
    if (
      sessionMeta.runId &&
      !inspectedRunSourceIdsRef.current.has(activeStudySourceId)
    ) {
      inspectedRunSourceIdsRef.current.add(activeStudySourceId);
      void openAnalyzeSource(
        {
          source: activeSource,
          preserveDrawerView: true,
          skipSidecarHydrate: true,
        },
        {
          api: kernel.api,
          analysisContext: contextStore,
          analyzeWorkspace: workspace,
          derivedRegistry: kernel.derivedDatasets,
          layout: kernel.layout,
        },
      );
    }
  }, [
    activeStudySourceId,
    apiBaseUrl,
    contextStore,
    kernel,
    parsedStageCount,
    sceneResource.data?.scene_revision,
    sessionMeta.domainKind,
    sessionMeta.runId,
    sessionMeta.solverLifecycle,
    sessionMeta.sessionId,
    sessionMeta.sessionName,
    workspace,
  ]);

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
    workspace.setSolverResults(projected);
  }, [projected, workspace]);

  return null;
}

function ArchiveOnlySolverResultsBridge({
  workspace,
}: {
  readonly workspace: AnalyzeWorkspaceStore;
}) {
  const sources = useAnalyzeWorkspaceSelector((s) => s.sources, { store: workspace });
  const sourceInspections = useAnalyzeWorkspaceSelector((s) => s.sourceInspections, {
    store: workspace,
  });

  const projected = useMemo(
    () =>
      projectSolverResults({
        sources,
        sourceInspections,
      }),
    [sourceInspections, sources],
  );

  useEffect(() => {
    // Only replace when archive-backed sources exist; preserve any externally injected Study nodes in unit tests.
    if (projected.length > 0) {
      const existingStudyNodes = workspace
        .get()
        .solverResults.filter((node) => !node.isArchiveBacked);
      workspace.setSolverResults([...existingStudyNodes, ...projected]);
    }
  }, [projected, workspace]);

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

  if (sessionMode === "live-session" && kernel && hasLiveStudyResourcesApi(kernel)) {
    const rawApi = kernel.api as unknown as { readonly baseUrl?: unknown } | undefined;
    const apiBaseUrl = typeof rawApi?.baseUrl === "string" ? rawApi.baseUrl : null;
    return (
      <LiveStudySolverResultsBridge
        apiBaseUrl={apiBaseUrl}
        kernel={kernel}
        workspace={workspace}
      />
    );
  }

  return <ArchiveOnlySolverResultsBridge workspace={workspace} />;
}
