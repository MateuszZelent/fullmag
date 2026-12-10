"use client";

import { useCallback, useContext, useEffect, useSyncExternalStore } from "react";

import {
  findCatalogRunForSource,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useAnalysisRunCatalogSelector,
} from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import { loadNativeBlochDispersionForSource } from "@/shared/domain/analysis/blochDispersionLoader";
import { fetchModalWindowCompletenessForSource } from "@/modules/inspector/public";
import { extractScenePhysicsMaterialPatch } from "@/shared/domain/analysis/sceneMaterialSync";
import {
  fetchRunScopedFourierSpectrumV1,
  fetchRunScopedFourierSpectrumV2,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import {
  extractDispersionMaterialFromScene,
  parseNativeFourierSpectrumPayload,
  type DispersionMaterialConfig,
} from "./dispersionModel";
import {
  dispersionModuleStore,
  INITIAL_DISPERSION_WINDOW_DIAGNOSTICS_STATE,
} from "./dispersionStore";

let activeSyncedMaterialKey: string | null = null;

/**
 * Keeps `dispersionModuleStore` synchronized with the active session's native
 * FEM Fourier dispersion spectrum `I(k, f)` and scene material/field parameters
 * regardless of whether Charts, 2D, or 3D is currently mounted, scoped to the
 * active multi-session backend target.
 */
export function useDispersionSessionSync(): void {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const analysisContext = useAnalysisContextStore();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeSourceId = activeSource?.id ?? null;
  const activeSourceKind = activeSource?.kind ?? null;
  const activeSourceRunId =
    activeSource && (activeSource.kind === "saved-run" || activeSource.kind === "active-study")
      ? activeSource.runId
      : null;
  const catalogSessionRun = useAnalysisRunCatalogSelector((s) => s.activeSessionRunId);
  const requestedRun = activeSourceKind === "active-study" &&
    (activeSourceRunId === "current" || activeSourceRunId === "run:current")
    ? catalogSessionRun
    : activeSourceRunId;
  const activeSourceFolderPath =
    activeSource?.kind === "saved-run" ? activeSource.folderPath : undefined;
  const activeSourceProjectId =
    activeSource?.kind === "saved-run" ? activeSource.projectId : undefined;
  const catalogRevision = useAnalysisRunCatalogSelector((s) => s.revision);
  const activeCatalogRun = useAnalysisRunCatalogSelector((s) =>
    findCatalogRunForSource(s.runs, activeSource, s),
  );
  const activeCatalogRunLifecycle = activeCatalogRun?.lifecycle ?? "";
  const activeCatalogRunRecoveryStatus = activeCatalogRun?.recovery_status ?? "";
  const activeCatalogRunRecoveredGenId = activeCatalogRun?.recovered_generation_id ?? "";
  const activeSessionId = useSyncExternalStore(
    useCallback(
      (cb) =>
        kernelApi?.subscribeActiveSessionId
          ? kernelApi.subscribeActiveSessionId(() => cb())
          : () => {},
      [kernelApi],
    ),
    useCallback(() => kernelApi?.getActiveSessionId?.() ?? null, [kernelApi]),
    useCallback(() => null, []),
  );
  const activeSessionScopeKey = useSyncExternalStore(
    useCallback(
      (cb) =>
        kernelApi?.subscribeSessionScope
          ? kernelApi.subscribeSessionScope(() => cb())
          : () => {},
      [kernelApi],
    ),
    useCallback(() => kernelApi?.getSessionScopeKey?.() ?? null, [kernelApi]),
    useCallback(() => null, []),
  );

  // Sync live scene material parameters with a dedicated AbortController so
  // switching to a saved run or another session always aborts/ignores delayed
  // `/model/scene` responses independently of Fourier spectrum completion.
  useEffect(() => {
    if (!kernelApi) {
      activeSyncedMaterialKey = null;
      return;
    }
    if (activeSourceKind === "saved-run") return;
    if (typeof kernelApi.model?.scene !== "function") return;
    if (dispersionModuleStore.get().userEditedMaterial) return;

    const apiBaseUrl =
      typeof kernelApi.getBaseUrl === "function" ? kernelApi.getBaseUrl() : "";
    const materialKey = `${apiBaseUrl}::${activeSessionId ?? ""}::${activeSessionScopeKey ?? ""}::${activeSourceId ?? "__current_session__"}`;
    if (activeSyncedMaterialKey === materialKey) return;

    const sceneController = new AbortController();
    let alive = true;

    void kernelApi.model
      .scene({ signal: sceneController.signal })
      .then((scene) => {
        if (!alive || sceneController.signal.aborted) return;
        if ((analysisContext.get().activeSource?.id ?? null) !== activeSourceId) return;
        if (
          typeof kernelApi.getActiveSessionId === "function" &&
          (kernelApi.getActiveSessionId() ?? null) !== activeSessionId
        ) {
          return;
        }
        if (
          typeof kernelApi.getSessionScopeKey === "function" &&
          (kernelApi.getSessionScopeKey() ?? null) !== activeSessionScopeKey
        ) {
          return;
        }
        if (dispersionModuleStore.get().userEditedMaterial) return;
        activeSyncedMaterialKey = materialKey;
        const sceneDoc =
          scene &&
          typeof scene === "object" &&
          "scene_document" in scene &&
          (scene as Record<string, unknown>).scene_document &&
          typeof (scene as Record<string, unknown>).scene_document === "object"
            ? (scene as Record<string, unknown>).scene_document
            : scene;
        const fromDispersion = extractDispersionMaterialFromScene(sceneDoc);
        const fromPhysics = extractScenePhysicsMaterialPatch(scene);
        const mergedPatch: Partial<DispersionMaterialConfig> = {
          ...(fromDispersion?.patch ?? {}),
          ...(fromPhysics ?? {}),
        };
        if (Object.keys(mergedPatch).length > 0) {
          const summary =
            fromDispersion?.summary ||
            [
              mergedPatch.Ms != null ? `${Math.round(mergedPatch.Ms / 1e3)} kA/m` : null,
              mergedPatch.Aex != null ? `${Number((mergedPatch.Aex * 1e12).toFixed(2))} pJ/m` : null,
              mergedPatch.H0_mT != null ? `${Number(mergedPatch.H0_mT.toFixed(1))} mT` : null,
              mergedPatch.d_nm != null ? `d=${Number(mergedPatch.d_nm.toFixed(1))} nm` : null,
            ]
              .filter(Boolean)
              .join(" · ");
          dispersionModuleStore.syncMaterialFromStudy(
            { model: "ks_diagonal", ...mergedPatch },
            summary || "Active study",
            false,
          );
        }
      })
      .catch(() => {
        // Keep existing analytic parameters when scene endpoint is unavailable.
      });

    return () => {
      alive = false;
      sceneController.abort();
    };
  }, [
    activeSessionId,
    activeSessionScopeKey,
    activeSourceId,
    activeSourceKind,
    analysisContext,
    kernelApi,
  ]);

  useEffect(() => {
    if (!kernelApi) {
      dispersionModuleStore.clearFourierSpectrumSync();
      return;
    }

    const apiBaseUrl =
      typeof kernelApi.getBaseUrl === "function" ? kernelApi.getBaseUrl() : "";
    const recoveryStateKey = `${activeCatalogRunLifecycle}:${activeCatalogRunRecoveryStatus}:${activeCatalogRunRecoveredGenId}`;
    const sourceKey = `${apiBaseUrl}::${activeSessionId ?? ""}::${activeSessionScopeKey ?? ""}::${activeSourceId ?? "__current_session__"}::${activeSourceRunId ?? ""}::${requestedRun ?? ""}::${activeSourceFolderPath ?? ""}::${activeSourceProjectId ?? ""}::${recoveryStateKey}`;
    const fetchHandle = dispersionModuleStore.beginFourierSpectrumFetch(sourceKey);
    if (!fetchHandle) {
      return;
    }
    const { requestId, controller } = fetchHandle;

    const isCurrentScope = (): boolean => {
      if ((analysisContext.get().activeSource?.id ?? null) !== activeSourceId) {
        return false;
      }
      if (
        typeof kernelApi.getActiveSessionId === "function" &&
        (kernelApi.getActiveSessionId() ?? null) !== activeSessionId
      ) {
        return false;
      }
      if (
        typeof kernelApi.getSessionScopeKey === "function" &&
        (kernelApi.getSessionScopeKey() ?? null) !== activeSessionScopeKey
      ) {
        return false;
      }
      return true;
    };

    const loadFourierSpectrum = async () => {
      if (activeSourceKind && activeSourceKind !== "saved-run" && activeSourceKind !== "active-study") return null;
      const useRunScoped =
        activeSourceKind === "saved-run" &&
        activeSourceRunId &&
        activeSourceRunId !== "current" &&
        activeSourceRunId !== "run:current";
      const fetchRunV2ThenV1 = async (
        runId: string,
        query: { folder_path?: string; project_id?: string } | undefined,
      ) => {
        try {
          const v2 = await fetchRunScopedFourierSpectrumV2(
            runId,
            query,
            { api: kernelApi, sessionless: true },
            { signal: controller.signal },
          );
          if (v2?.status === "ready" && v2.payload) {
            return v2;
          }
        } catch {
          // Legacy runs may only publish v1; fall back cleanly.
        }
        return fetchRunScopedFourierSpectrumV1(
          runId,
          query,
          { api: kernelApi, sessionless: true },
          { signal: controller.signal },
        );
      };
      if (useRunScoped) {
        const query =
          activeSourceFolderPath || activeSourceProjectId
            ? {
                ...(activeSourceFolderPath ? { folder_path: activeSourceFolderPath } : {}),
                ...(activeSourceProjectId ? { project_id: activeSourceProjectId } : {}),
              }
            : undefined;
        return fetchRunV2ThenV1(activeSourceRunId, query);
      }
      if (typeof kernelApi.analysis?.frequencyDomain?.eigenFourierSpectrumV2 === "function") {
        try {
          const liveV2 = await kernelApi.analysis.frequencyDomain.eigenFourierSpectrumV2({
            signal: controller.signal,
          });
          if (liveV2?.status === "ready" && liveV2.payload) {
            return liveV2;
          }
        } catch {
          // Fall through to live v1 or run-scoped v2/v1.
        }
      }
      if (typeof kernelApi.analysis?.frequencyDomain?.eigenFourierSpectrumV1 === "function") {
        try {
          const liveRes = await kernelApi.analysis.frequencyDomain.eigenFourierSpectrumV1({
            signal: controller.signal,
          });
          if (liveRes?.status === "ready" && liveRes.payload) {
            return liveRes;
          }
        } catch {
          // Fall through to run-scoped lookup if live session route returns 404.
        }
      }
      if (activeSourceRunId && activeSourceRunId !== "current" && activeSourceRunId !== "run:current") {
        return fetchRunV2ThenV1(activeSourceRunId, undefined);
      }
      return null;
    };

    const loadBlochDispersion = async () => {
      if (!activeSource || (activeSource.kind !== "saved-run" && activeSource.kind !== "active-study")) {
        return null;
      }
      return loadNativeBlochDispersionForSource(
        activeSource,
        {
          clientOptions: {
            api: kernelApi,
            ...(activeSessionScopeKey ? { sessionScopeKey: activeSessionScopeKey } : {}),
            sessionless: true,
          },
        },
        controller.signal,
      );
    };

    void loadFourierSpectrum()
      .then(async (resource) => {
        if (controller.signal.aborted) return;
        if (!isCurrentScope()) {
          dispersionModuleStore.discardFourierSpectrumFetch(requestId);
          return;
        }
        const resourceMeta = resource as
          | { readonly generation_id?: string | null; readonly run_id?: string | null }
          | null
          | undefined;
        const parsedFourier =
          resource?.status === "ready" &&
          (!requestedRun || !resourceMeta?.run_id || requestedRun === resourceMeta.run_id)
            ? parseNativeFourierSpectrumPayload(resource.payload, {
                ...(activeSourceRunId ? { runId: activeSourceRunId } : {}),
                ...(typeof resourceMeta?.run_id === "string" && resourceMeta.run_id
                  ? { runId: resourceMeta.run_id }
                  : {}),
                ...(typeof resourceMeta?.generation_id === "string" && resourceMeta.generation_id
                  ? { generationId: resourceMeta.generation_id }
                  : {}),
              })
            : null;
        if (parsedFourier) {
          dispersionModuleStore.finishFourierSpectrumFetch(
            requestId,
            sourceKey,
            parsedFourier,
            true,
            null,
          );
          return;
        }
        const parsedBloch = await loadBlochDispersion().catch(() => null);
        if (controller.signal.aborted) return;
        if (!isCurrentScope()) {
          dispersionModuleStore.discardFourierSpectrumFetch(requestId);
          return;
        }
        dispersionModuleStore.finishFourierSpectrumFetch(
          requestId,
          sourceKey,
          null,
          true,
          parsedBloch,
        );
      })
      .catch(async () => {
        if (controller.signal.aborted) return;
        if (!isCurrentScope()) {
          dispersionModuleStore.discardFourierSpectrumFetch(requestId);
          return;
        }
        const parsedBloch = await loadBlochDispersion().catch(() => null);
        if (controller.signal.aborted) return;
        if (!isCurrentScope()) {
          dispersionModuleStore.discardFourierSpectrumFetch(requestId);
          return;
        }
        dispersionModuleStore.finishFourierSpectrumFetch(
          requestId,
          sourceKey,
          null,
          parsedBloch !== null,
          parsedBloch,
        );
      });
  }, [
    activeCatalogRunLifecycle,
    activeCatalogRunRecoveredGenId,
    activeCatalogRunRecoveryStatus,
    activeSessionId,
    activeSessionScopeKey,
    activeSource,
    activeSourceFolderPath,
    activeSourceId,
    activeSourceKind,
    activeSourceProjectId,
    activeSourceRunId,
    analysisContext,
    requestedRun,
    kernelApi,
  ]);

  useEffect(() => {
    const isNonModalExternalSource = Boolean(
      activeSource &&
        activeSourceKind !== "saved-run" &&
        activeSourceKind !== "active-study",
    );
    const isActiveSessionStudy = Boolean(
      !activeSource ||
        activeSourceKind === "active-study" ||
        activeCatalogRun?.is_active_session_run,
    );
    if (!kernelApi || isNonModalExternalSource || (!activeSource && !activeCatalogRun)) {
      dispersionModuleStore.patchState({
        windowDiagnostics: INITIAL_DISPERSION_WINDOW_DIAGNOSTICS_STATE,
      });
      return;
    }

    const apiBaseUrl =
      typeof kernelApi.getBaseUrl === "function" ? kernelApi.getBaseUrl() : "";
    const diagBaseKey = `${apiBaseUrl}::${activeSessionScopeKey ?? ""}::${activeSourceId ?? "__current_session__"}::${activeSourceRunId ?? ""}`;
    const diagSourceKey = `${diagBaseKey}::r${catalogRevision}`;
    const prevDiag = dispersionModuleStore.get().windowDiagnostics;
    if (prevDiag.sourceKey === diagSourceKey) {
      return;
    }
    if (!prevDiag.sourceKey || !prevDiag.sourceKey.startsWith(`${diagBaseKey}::r`)) {
      dispersionModuleStore.patchState({
        windowDiagnostics: INITIAL_DISPERSION_WINDOW_DIAGNOSTICS_STATE,
      });
    }

    const controller = new AbortController();
    let alive = true;
    const query =
      activeSourceKind === "saved-run" && (activeSourceFolderPath || activeSourceProjectId)
        ? {
            ...(activeSourceFolderPath ? { folder_path: activeSourceFolderPath } : {}),
            ...(activeSourceProjectId ? { project_id: activeSourceProjectId } : {}),
          }
        : undefined;

    void fetchModalWindowCompletenessForSource({
      api: kernelApi,
      runId: activeSourceRunId ?? activeCatalogRun?.run_id ?? null,
      isActiveSessionStudy,
      query,
      fallbackModeCount: activeCatalogRun?.mode_count ?? null,
      signal: controller.signal,
    })
      .then((res) => {
        if (!alive || controller.signal.aborted) return;
        dispersionModuleStore.patchState({
          windowDiagnostics: {
            sourceKey: diagSourceKey,
            completeness: res.completeness,
          },
        });
      })
      .catch(() => undefined);

    return () => {
      alive = false;
      controller.abort();
    };
  }, [
    activeCatalogRun,
    activeSessionScopeKey,
    activeSource,
    activeSourceFolderPath,
    activeSourceId,
    activeSourceKind,
    activeSourceProjectId,
    activeSourceRunId,
    catalogRevision,
    kernelApi,
  ]);
}
